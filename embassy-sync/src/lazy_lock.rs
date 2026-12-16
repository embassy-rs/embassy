//! Synchronization primitive for initializing a value once, allowing others to get a reference to the value.

use core::cell::UnsafeCell;
use core::mem::ManuallyDrop;
#[cfg(not(feature = "portable-atomic"))]
use core::sync::atomic::{AtomicU8, Ordering};

#[cfg(feature = "portable-atomic")]
use portable_atomic::{AtomicU8, Ordering};

/// `data.f` is valid.
const UNINIT: u8 = 0;
/// The init function is running. Neither field of `data` is valid.
const RUNNING: u8 = 1;
/// `data.value` is valid.
const INIT: u8 = 2;
/// The init function panicked. Neither field of `data` is valid.
const POISONED: u8 = 3;

/// The `LazyLock` is a synchronization primitive that allows for
/// initializing a value once, and allowing others to obtain a
/// reference to the value. This is useful for lazy initialization of
/// a static value.
///
/// # Example
/// ```
/// use futures_executor::block_on;
/// use embassy_sync::lazy_lock::LazyLock;
///
/// // Define a static value that will be lazily initialized
/// // at runtime at the first access.
/// static VALUE: LazyLock<u32> = LazyLock::new(|| 20);
///
/// let reference = VALUE.get();
/// assert_eq!(reference, &20);
/// ```
///
/// # Panics
///
/// Getting the value panics if the initialization function accesses the same `LazyLock`, or if it
/// panicked before.
#[derive(Debug)]
pub struct LazyLock<T, F = fn() -> T> {
    state: AtomicU8,
    data: UnsafeCell<Data<T, F>>,
}

union Data<T, F> {
    value: ManuallyDrop<T>,
    f: ManuallyDrop<F>,
}

// `get()` runs `F` and creates `T` on the calling thread, so they must be `Send`.
unsafe impl<T, F> Sync for LazyLock<T, F>
where
    T: Sync + Send,
    F: Send,
{
}

impl<T, F: FnOnce() -> T> LazyLock<T, F> {
    /// Create a new uninitialized `StaticLock`.
    pub const fn new(init_fn: F) -> Self {
        Self {
            state: AtomicU8::new(UNINIT),
            data: UnsafeCell::new(Data {
                f: ManuallyDrop::new(init_fn),
            }),
        }
    }

    /// Get a reference to the underlying value, initializing it if it
    /// has not been done already.
    #[inline]
    pub fn get(&self) -> &T {
        self.ensure_init_fast();
        unsafe { &(*self.data.get()).value }
    }

    /// Get a mutable reference to the underlying value, initializing it if it
    /// has not been done already.
    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        self.ensure_init_fast();
        unsafe { &mut (*self.data.get()).value }
    }

    /// Consume the `LazyLock`, returning the underlying value. The
    /// initialization function will be called if it has not been
    /// already.
    #[inline]
    pub fn into_inner(self) -> T {
        self.ensure_init_fast();
        let this = ManuallyDrop::new(self);
        let data = unsafe { core::ptr::read(&this.data) }.into_inner();

        ManuallyDrop::into_inner(unsafe { data.value })
    }

    /// Initialize the `LazyLock` if it has not been initialized yet.
    /// This function is a fast track to [`Self::ensure_init`]
    /// which does not require a critical section in most cases when
    /// the value has been initialized already.
    /// When this function returns, `self.data` is guaranteed to be
    /// initialized and visible on the current core.
    #[inline]
    fn ensure_init_fast(&self) {
        if self.state.load(Ordering::Acquire) != INIT {
            self.ensure_init();
        }
    }

    /// Initialize the `LazyLock` if it has not been initialized yet.
    /// When this function returns, `self.data` is guaranteed to be
    /// initialized and visible on the current core.
    fn ensure_init(&self) {
        critical_section::with(|_| match self.state.load(Ordering::Acquire) {
            INIT => {}
            RUNNING => panic!("LazyLock initialization function accessed the LazyLock"),
            POISONED => panic!("LazyLock initialization function panicked"),
            _ => {
                // Mark it running before taking `f`, so that a reentrant call doesn't take it again.
                self.state.store(RUNNING, Ordering::Relaxed);
                let f = unsafe { ManuallyDrop::take(&mut (*self.data.get()).f) };

                // If `f` panics, it has been consumed, so `Drop` must not drop it again.
                struct Poison<'a>(&'a AtomicU8);
                impl Drop for Poison<'_> {
                    fn drop(&mut self) {
                        self.0.store(POISONED, Ordering::Relaxed);
                    }
                }
                let poison = Poison(&self.state);
                let value = f();
                core::mem::forget(poison);

                unsafe { (*self.data.get()).value = ManuallyDrop::new(value) };
                self.state.store(INIT, Ordering::Release);
            }
        });
    }
}

impl<T, F> Drop for LazyLock<T, F> {
    fn drop(&mut self) {
        match *self.state.get_mut() {
            INIT => unsafe { ManuallyDrop::drop(&mut self.data.get_mut().value) },
            UNINIT => unsafe { ManuallyDrop::drop(&mut self.data.get_mut().f) },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn test_lazy_lock() {
        static VALUE: LazyLock<u32> = LazyLock::new(|| 20);
        let reference = VALUE.get();
        assert_eq!(reference, &20);
    }
    #[test]
    fn test_lazy_lock_mutation() {
        let mut value: LazyLock<u32> = LazyLock::new(|| 20);
        *value.get_mut() = 21;
        let reference = value.get();
        assert_eq!(reference, &21);
    }
    #[test]
    fn test_lazy_lock_into_inner() {
        let lazy: LazyLock<u32> = LazyLock::new(|| 20);
        let value = lazy.into_inner();
        assert_eq!(value, 20);
    }

    #[test]
    #[should_panic(expected = "LazyLock initialization function accessed the LazyLock")]
    fn test_lazy_lock_reentrant() {
        static VALUE: LazyLock<u32> = LazyLock::new(|| *VALUE.get() + 1);
        VALUE.get();
    }

    static DROP_CHECKER: AtomicU32 = AtomicU32::new(0);
    #[derive(Debug)]
    struct DropCheck;

    impl Drop for DropCheck {
        fn drop(&mut self) {
            DROP_CHECKER.fetch_add(1, Ordering::Acquire);
        }
    }

    #[test]
    fn test_lazy_drop() {
        let lazy: LazyLock<DropCheck> = LazyLock::new(|| DropCheck);
        assert_eq!(DROP_CHECKER.load(Ordering::Acquire), 0);
        lazy.get();
        drop(lazy);
        assert_eq!(DROP_CHECKER.load(Ordering::Acquire), 1);

        let dropper = DropCheck;
        let lazy_fn: LazyLock<u32, _> = LazyLock::new(move || {
            let _a = dropper;
            20
        });
        assert_eq!(DROP_CHECKER.load(Ordering::Acquire), 1);
        drop(lazy_fn);
        assert_eq!(DROP_CHECKER.load(Ordering::Acquire), 2);
    }
}
