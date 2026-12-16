use core::cell::Cell;
use core::task::Waker;

/// Utility struct to register and wake a waker.
///
/// Holds a single waker, protected by a critical section. Intended to wake a
/// single task from an interrupt handler.
///
/// If a waker is registered, registering a different waker replaces the
/// previous one and wakes it, giving the displaced task a chance to
/// re-register itself. This matches the semantics of
/// [`WakerRegistration`](super::WakerRegistration).
pub struct AtomicWaker {
    waker: critical_section::Mutex<Cell<Option<Waker>>>,
}

impl AtomicWaker {
    /// Create a new `AtomicWaker`.
    pub const fn new() -> Self {
        Self {
            waker: critical_section::Mutex::new(Cell::new(None)),
        }
    }

    /// Register a waker.
    ///
    /// If a different waker was previously registered, it is replaced and
    /// woken so the displaced task can re-register itself if it is still
    /// interested.
    pub fn register(&self, w: &Waker) {
        let evicted = critical_section::with(|cs| {
            let cell = self.waker.borrow(cs);
            match cell.take() {
                Some(old) if old.will_wake(w) => {
                    cell.set(Some(old));
                    None
                }
                old => {
                    cell.set(Some(w.clone()));
                    old
                }
            }
        });
        if let Some(w) = evicted {
            w.wake();
        }
    }

    /// Wake the registered waker, if any.
    ///
    /// The waker stays registered.
    pub fn wake(&self) {
        critical_section::with(|cs| {
            let cell = self.waker.borrow(cs);
            if let Some(w) = cell.take() {
                w.wake_by_ref();
                cell.set(Some(w));
            }
        })
    }
}

impl Default for AtomicWaker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Wake, Waker};

    use super::AtomicWaker;

    /// Test waker that counts how many times it was woken (via either
    /// `wake` or `wake_by_ref`).
    struct CountingWaker {
        count: AtomicUsize,
    }

    impl CountingWaker {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                count: AtomicUsize::new(0),
            })
        }

        fn count(&self) -> usize {
            self.count.load(Ordering::SeqCst)
        }

        fn waker(self: &Arc<Self>) -> Waker {
            Waker::from(self.clone())
        }
    }

    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn register_with_distinct_waker_wakes_evicted() {
        let aw = AtomicWaker::new();
        let a = CountingWaker::new();
        let b = CountingWaker::new();

        aw.register(&a.waker());
        aw.register(&b.waker());

        assert_eq!(a.count(), 1, "evicted waker should be woken on eviction");
        assert_eq!(b.count(), 0, "newly-registered waker must not be woken by register");
    }

    #[test]
    fn register_same_waker_no_spurious_wakes() {
        let aw = AtomicWaker::new();
        let a = CountingWaker::new();
        let w = a.waker();

        aw.register(&w);
        aw.register(&w);

        // `Waker::will_wake` is best-effort and may return `false` for two
        // copies of the same waker, which then counts as an eviction.
        assert!(a.count() <= 1);
    }

    #[test]
    fn wake_after_register_wakes_registered() {
        let aw = AtomicWaker::new();
        let a = CountingWaker::new();

        aw.register(&a.waker());
        aw.wake();
        aw.wake();

        assert_eq!(a.count(), 2, "the waker stays registered after a wake");
    }

    #[test]
    fn wake_with_no_registered_waker_is_noop() {
        let aw = AtomicWaker::new();
        aw.wake();
    }

    /// A waker whose wake registers it again on the same `AtomicWaker`, as a
    /// task does when an executor that preempts the waking interrupt polls
    /// it before `wake()` has returned. Built by hand on a `static` vtable
    /// and a `static` context, so `will_wake` holds between all its copies.
    mod reregistering {
        use core::sync::atomic::{AtomicUsize, Ordering};
        use core::task::{RawWaker, RawWakerVTable, Waker};

        use super::AtomicWaker;

        pub static AW: AtomicWaker = AtomicWaker::new();
        pub static WAKES: AtomicUsize = AtomicUsize::new(0);
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake, drop);

        pub fn waker() -> Waker {
            // SAFETY: the vtable functions touch nothing but the statics.
            unsafe { Waker::from_raw(RawWaker::new(&WAKES as *const AtomicUsize as *const (), &VTABLE)) }
        }

        fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(&WAKES as *const AtomicUsize as *const (), &VTABLE)
        }

        fn wake(_: *const ()) {
            // Bounded, so a regression fails the assertion instead of
            // recursing without end.
            if WAKES.fetch_add(1, Ordering::SeqCst) < 10 {
                AW.register(&waker());
            }
        }

        fn drop(_: *const ()) {}
    }

    #[test]
    fn register_from_within_wake_is_not_woken_again() {
        use reregistering::{AW, WAKES, waker};

        AW.register(&waker());
        AW.wake();

        assert_eq!(WAKES.load(Ordering::SeqCst), 1);
        AW.wake();
        assert_eq!(WAKES.load(Ordering::SeqCst), 2, "the waker stays registered");
    }

    /// One thread waits for a counter to change, the other bumps it and
    /// wakes. A lost wake leaves the waiting thread parked until the timeout.
    #[test]
    fn threads_ping_pong() {
        use std::thread;
        use std::time::{Duration, Instant};

        const ITERS: usize = if cfg!(miri) { 50 } else { 100_000 };

        struct Unpark(thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }

        let aw = Arc::new(AtomicWaker::new());
        let seq = Arc::new(AtomicUsize::new(0));
        let ack = Arc::new(AtomicUsize::new(0));

        let waiter = {
            let (aw, seq, ack) = (aw.clone(), seq.clone(), ack.clone());
            thread::spawn(move || {
                let waker = Waker::from(Arc::new(Unpark(thread::current())));
                for i in 1..=ITERS {
                    loop {
                        aw.register(&waker);
                        if seq.load(Ordering::SeqCst) == i {
                            break;
                        }
                        let start = Instant::now();
                        thread::park_timeout(Duration::from_secs(5));
                        assert!(start.elapsed() < Duration::from_secs(4), "lost wake");
                    }
                    ack.store(i, Ordering::SeqCst);
                }
            })
        };

        for i in 1..=ITERS {
            seq.store(i, Ordering::SeqCst);
            aw.wake();
            while ack.load(Ordering::SeqCst) != i {
                std::hint::spin_loop();
                if cfg!(miri) {
                    thread::yield_now();
                }
            }
        }
        waiter.join().unwrap();
    }
}
