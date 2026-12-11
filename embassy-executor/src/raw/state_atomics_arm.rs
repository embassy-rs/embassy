//! Task state for Cortex-M.
//!
//! The state is one 32-bit word:
//! - byte 0 is `RUN_QUEUED`
//! - byte 1 is `SPAWNED`
//!
//! This allows doing both
//! - 32-bit exclusive compare-and-swap across both flags
//! - plain byte loads/stores to one flag
//!
//! which is a bit faster than the pure-Rust implementation in `state_atomics.rs` which always
//! has to do 32-bit CAS.
//!
//! Racing accesses of different sizes are UB in the Rust memory model. So the
//! state is only accessed with inline assembly, never with Rust atomics.
//!
//! Mixing atomic widths on ARM-M is well-defined and does what you'd expect.
//!
//! ARMv8-M uses LDAEX/STREX
//! ARMv7-M uses LDREX/STREX + DMB, except if `unsafe-assume-single-core` is enabled the
//! DMB is skipped, which saves a few cycles.

use core::arch::asm;
use core::cell::UnsafeCell;

#[derive(Clone, Copy)]
pub(crate) struct Token(());

/// Creates a token and passes it to the closure.
///
/// This is a no-op replacement for `CriticalSection::with` because we don't need any locking.
pub(crate) fn locked<R>(f: impl FnOnce(Token) -> R) -> R {
    f(Token(()))
}

// The byte offsets below assume a little-endian word.
const _: () = core::assert!(cfg!(target_endian = "little"));

/// Task is in the executor run queue. Byte 0, so that the hot `run_enqueue`/`run_dequeue` can
/// use `ldaexb`/`stlb`, which take no offset.
const STATE_RUN_QUEUED: u32 = 1 << 0;
/// Task is spawned (has a future). Byte 1.
const STATE_SPAWNED: u32 = 1 << 8;

#[repr(C, align(4))]
pub(crate) struct State {
    state: UnsafeCell<u32>,
}

// Safety: all accesses are atomic, done with the inline assembly below.
unsafe impl Sync for State {}

impl State {
    pub const fn new() -> State {
        Self {
            state: UnsafeCell::new(0),
        }
    }

    /// If task is idle, mark it as spawned + run_queued and return true.
    #[inline(always)]
    pub fn spawn(&self) -> bool {
        // If the word is not 0, this leaves the exclusive monitor open, without a `clrex`. That is
        // fine: the next `strex` is always preceded by its own `ldrex`, and exception entry and
        // return clear the monitor.
        unsafe {
            asm!(
                "2:",
                #[cfg(armv8m)]
                "ldaex {tmp}, [{ptr}]",
                #[cfg(not(armv8m))]
                "ldrex {tmp}, [{ptr}]",
                "cmp {tmp}, #0",
                "bne {busy}",
                "strex {tmp}, {new}, [{ptr}]",
                "cmp {tmp}, #0",
                "bne 2b",
                #[cfg(not(any(armv8m, feature = "unsafe-assume-single-core")))]
                "dmb",
                ptr = in(reg) self.state.get(),
                new = in(reg) STATE_SPAWNED | STATE_RUN_QUEUED,
                tmp = out(reg) _,
                busy = label { return false },
                options(nostack),
            );
        }
        true
    }

    /// Unmark the task as spawned.
    #[inline(always)]
    pub fn despawn(&self) {
        unsafe { store_release_zero::<1>(self.state.get()) }
    }

    /// Mark the task as run-queued if it's spawned and isn't already run-queued. Run the given
    /// function if the task was successfully marked.
    #[inline(always)]
    pub fn run_enqueue(&self, f: impl FnOnce(Token)) {
        let old: u32;
        unsafe {
            asm!(
                #[cfg(not(any(armv8m, feature = "unsafe-assume-single-core")))]
                "dmb",
                "2:",
                #[cfg(armv8m)]
                "ldaexb {old}, [{ptr}]",
                #[cfg(armv8m)]
                "stlexb {tmp}, {one}, [{ptr}]",
                #[cfg(not(armv8m))]
                "ldrexb {old}, [{ptr}]",
                #[cfg(not(armv8m))]
                "strexb {tmp}, {one}, [{ptr}]",
                "cmp {tmp}, #0",
                "bne 2b",
                #[cfg(not(any(armv8m, feature = "unsafe-assume-single-core")))]
                "dmb",
                ptr = in(reg) self.state.get(),
                one = in(reg) 1u32,
                old = out(reg) old,
                tmp = out(reg) _,
                options(nostack),
            );
        }

        if old == 0 {
            locked(f);
        }
    }

    /// Unmark the task as run-queued.
    #[inline(always)]
    pub fn run_dequeue(&self) {
        unsafe {
            store_release_zero::<0>(self.state.get());
            #[cfg(not(feature = "unsafe-assume-single-core"))]
            asm!("dmb", options(nostack, preserves_flags));
        }
    }
}

/// Store 0 to byte `OFFSET` of the state word, with release ordering.
#[inline(always)]
unsafe fn store_release_zero<const OFFSET: usize>(state: *mut u32) {
    unsafe {
        // `stlb` has no offset form.
        #[cfg(armv8m)]
        asm!(
            "stlb {zero}, [{ptr}]",
            ptr = in(reg) state.cast::<u8>().add(OFFSET),
            zero = in(reg) 0u32,
            options(nostack, preserves_flags),
        );
        #[cfg(not(armv8m))]
        asm!(
            #[cfg(not(feature = "unsafe-assume-single-core"))]
            "dmb",
            "strb {zero}, [{ptr}, #{offset}]",
            ptr = in(reg) state,
            zero = in(reg) 0u32,
            offset = const OFFSET,
            options(nostack, preserves_flags),
        );
    }
}
