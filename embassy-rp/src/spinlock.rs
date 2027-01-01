use core::sync::atomic::{Ordering, fence};

use crate::pac;

pub struct Spinlock<const N: usize>(core::marker::PhantomData<()>)
where
    Spinlock<N>: SpinlockValid;

impl<const N: usize> Spinlock<N>
where
    Spinlock<N>: SpinlockValid,
{
    /// Try to claim the spinlock. Will return `Some(Self)` if the lock is obtained, and `None` if the lock is
    /// already in use somewhere else.
    ///
    /// On success this acts as an acquire barrier.
    pub fn try_claim() -> Option<Self> {
        let lock = pac::SIO.spinlock(N).read();
        if lock > 0 {
            // Only on success. We do not care about ordering of failed acquisitions.
            fence(Ordering::Acquire);
            Some(Self(core::marker::PhantomData))
        } else {
            None
        }
    }

    /// Clear a locked spin-lock.
    ///
    /// This acts as a release barrier.
    ///
    /// # Safety
    ///
    /// Only call this function if you hold the spin-lock.
    pub unsafe fn release() {
        fence(Ordering::Release);
        // Write (any value): release the lock
        pac::SIO.spinlock(N).write_value(1);
    }
}

impl<const N: usize> Drop for Spinlock<N>
where
    Spinlock<N>: SpinlockValid,
{
    fn drop(&mut self) {
        // This is safe because we own the object, and hence hold the lock.
        unsafe { Self::release() }
    }
}

/// Whether a Spinlock is valid (exists and works) on the current chip.
///
/// On the RP235x steppings A2-A4 erratum RP2350-E2 applies. (so on all public releases)
/// The registers for these spinlocks can be written (which release the spinlock) when issuing a write to Doorbells,
/// the PERI_NONSEC register, the RISC-V soft IRQ register, the RISC-V MTIME registers, and the TMDS encoder.
///
/// Enable the feature `ignore-rp235x-e2-erratum` if you want to use these spinlocks anyway.
pub trait SpinlockValid {}

#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<0> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<1> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<2> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<3> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<4> {}
impl SpinlockValid for Spinlock<5> {}
impl SpinlockValid for Spinlock<6> {}
impl SpinlockValid for Spinlock<7> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<8> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<9> {}
impl SpinlockValid for Spinlock<10> {}
impl SpinlockValid for Spinlock<11> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<12> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<13> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<14> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<15> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<16> {}
#[cfg(any(not(feature = "_rp235x"), feature = "ignore-rp235x-e2-erratum"))]
impl SpinlockValid for Spinlock<17> {}
impl SpinlockValid for Spinlock<18> {}
impl SpinlockValid for Spinlock<19> {}
impl SpinlockValid for Spinlock<20> {}
impl SpinlockValid for Spinlock<21> {}
impl SpinlockValid for Spinlock<22> {}
impl SpinlockValid for Spinlock<23> {}
impl SpinlockValid for Spinlock<24> {}
impl SpinlockValid for Spinlock<25> {}
impl SpinlockValid for Spinlock<26> {}
impl SpinlockValid for Spinlock<27> {}
impl SpinlockValid for Spinlock<28> {}
impl SpinlockValid for Spinlock<29> {}
impl SpinlockValid for Spinlock<30> {}
impl SpinlockValid for Spinlock<31> {}
