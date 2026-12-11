// A wake from another hart does not end the executor's `WFI`, so the thread
// executor only works if the program runs on a single core.
#[cfg(all(feature = "executor-thread", not(feature = "unsafe-assume-single-core")))]
compile_error!("`executor-thread` on RISC-V requires the `unsafe-assume-single-core` feature.");

#[cfg(feature = "executor-interrupt")]
compile_error!("`executor-interrupt` is not supported on RISC-V.");

#[cfg(feature = "executor-thread")]
pub use thread::*;
#[cfg(feature = "executor-thread")]
mod thread {
    use core::marker::PhantomData;
    use core::sync::atomic::{AtomicBool, Ordering};

    pub use embassy_executor_macros::main_riscv as main;

    use crate::{Spawner, raw};

    /// global atomic used to keep track of whether there is work to do since sev() is not available on RISCV
    static SIGNAL_WORK_THREAD_MODE: AtomicBool = AtomicBool::new(false);

    struct RiscvPender;

    impl crate::pender::Pender for RiscvPender {
        fn pend(_context: *mut ()) {
            // Relaxed ordering is sufficient because interrupts are disabled when the executor reads
            // this variable.
            SIGNAL_WORK_THREAD_MODE.store(true, Ordering::Relaxed);
        }
    }

    pender_impl!(RiscvPender);

    /// RISC-V Executor
    pub struct Executor {
        inner: raw::Executor,
        not_send: PhantomData<*mut ()>,
    }

    impl Executor {
        /// Create a new Executor.
        pub fn new() -> Self {
            Self {
                inner: raw::Executor::new(core::ptr::null_mut()),
                not_send: PhantomData,
            }
        }

        /// Run the executor.
        ///
        /// The `init` closure is called with a [`Spawner`] that spawns tasks on
        /// this executor. Use it to spawn the initial task(s). After `init` returns,
        /// the executor starts running the tasks.
        ///
        /// To spawn more tasks later, you may keep copies of the [`Spawner`] (it is `Copy`),
        /// for example by passing it as an argument to the initial tasks.
        ///
        /// This function requires `&'static mut self`. This means you have to store the
        /// Executor instance in a place where it'll live forever and grants you mutable
        /// access. There's a few ways to do this:
        ///
        /// - a [StaticCell](https://docs.rs/static_cell/latest/static_cell/) (safe)
        /// - a `static mut` (unsafe)
        /// - a local variable in a function you know never returns (like `fn main() -> !`), upgrading its lifetime with `transmute`. (unsafe)
        ///
        /// This function never returns.
        pub fn run(&'static mut self, init: impl FnOnce(Spawner)) -> ! {
            init(self.inner.spawner());

            loop {
                unsafe {
                    self.inner.poll();
                    // we do not care about race conditions between the load and store operations,
                    // interrupts will only set this value to true.
                    critical_section::with(|_| {
                        // if there is work to do, loop back to polling. otherwise wait for interrupt
                        if SIGNAL_WORK_THREAD_MODE.load(Ordering::Relaxed) {
                            SIGNAL_WORK_THREAD_MODE.store(false, Ordering::Relaxed);
                        } else {
                            // It is okay to call WFI while interrupts are globally disabled.
                            // See: https://docs.riscv.org/reference/isa/v20260120/priv/machine.html
                            //
                            // Calling this inside the CS also prevents the corner case that an
                            // interrupt fires between exiting the CS and then calling WFI outside of it.
                            crate::trace_idle();
                            core::arch::asm!("wfi");
                        }
                    });
                    // if an interrupt occurred while waiting, it will be serviced here
                }
            }
        }
    }
}
