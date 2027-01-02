#![cfg_attr(not(feature = "std"), no_std)]
#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

#[cfg(all(target_arch = "arm", target_has_atomic = "ptr"))]
#[doc(hidden)]
pub mod dwt;
pub mod time;

use time::Hertz;

/// Register the cycle counter of the Cortex-M3 and newer (`DWT_CYCCNT`) as the global [`Driver`].
///
/// It needs a `fn() -> Hertz`, which returns the clock frequency of the CPU:
///
/// ```rust,ignore
/// use embassy_tick_counter::time::Hertz;
///
/// fn cpu_frequency() -> Hertz {
///     Hertz::mhz(64)
/// }
///
/// embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
/// ```
///
/// The Cortex-M0 and M0+ don't have this counter: it is a compile error there. Neither do the
/// Cortex-M23, Cortex-A and Cortex-R, but there it compiles, and doesn't work.
#[cfg(all(target_arch = "arm", target_has_atomic = "ptr"))]
#[macro_export]
macro_rules! dwt_tick_counter_impl {
    ($cpu_frequency:path) => {
        struct DwtTickCounter;

        impl $crate::Driver for DwtTickCounter {
            fn enable() {
                $crate::dwt::enable()
            }

            fn disable() {
                $crate::dwt::disable()
            }

            #[inline(always)]
            fn now() -> $crate::Ticks {
                $crate::Ticks($crate::dwt::now())
            }

            #[inline(always)]
            fn max() -> $crate::Ticks {
                $crate::Ticks(u32::MAX)
            }

            fn frequency() -> $crate::time::Hertz {
                $cpu_frequency()
            }
        }

        $crate::tick_counter_impl!(DwtTickCounter);
    };
}

/// Register the cycle counter of the CPU as the global [`Driver`]. This CPU has none.
#[cfg(not(all(target_arch = "arm", target_has_atomic = "ptr")))]
#[macro_export]
macro_rules! dwt_tick_counter_impl {
    ($cpu_frequency:path) => {
        compile_error!("This CPU has no cycle counter (DWT). The Cortex-M0 and M0+ don't have one.");
    };
}

/// A value of the [`TickCounter`].
///
/// It has no order, because the counter wraps around: use [`since()`](Self::since).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[repr(transparent)]
pub struct Ticks(pub u32);

impl Ticks {
    /// The present value of the [`TickCounter`], same as [`TickCounter::now()`].
    #[inline]
    pub fn now() -> Self {
        TickCounter::now()
    }

    /// The number of ticks from `earlier` to this value.
    ///
    /// This is right if the counter wrapped around once in between, but not if it made a full turn.
    #[inline]
    pub fn since(self, earlier: Self) -> u32 {
        difference(earlier, self, TickCounter::max())
    }
}

/// Works because `max` is a power of two minus 1.
#[inline(always)]
const fn difference(earlier: Ticks, later: Ticks, max: Ticks) -> u32 {
    later.0.wrapping_sub(earlier.0) & max.0
}

unitrait::unitrait! {
    /// The counter of a platform.
    #[symbol_prefix = "_embassy_tick_counter"]
    pub trait Driver {
        /// Start the counter, on the current core. It goes on from its present value.
        fn enable();

        /// Stop the counter, on the current core.
        ///
        /// Does nothing on platforms whose counter can't be stopped.
        fn disable();

        /// The present value. After [`max()`](Self::max) it wraps around to 0.
        fn now() -> Ticks;

        /// The highest value of the counter. Must be a power of two minus 1.
        fn max() -> Ticks;

        /// The frequency of the counter, on the current core.
        ///
        /// Call this after the HAL's `init()`: the frequency isn't known before, and this may
        /// panic or return 0 Hz.
        fn frequency() -> Hertz;
    }

    /// The tick counter of the platform, see the [crate documentation](crate).
    pub struct TickCounter;

    /// Register a type as the global [`Driver`].
    ///
    /// This must be done exactly once in the crate tree, usually by the HAL.
    macro tick_counter_impl(path = $crate);
}

// After the macro, which it uses.
#[cfg(feature = "std")]
mod std_driver;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difference_wraps_around() {
        for max in [u32::MAX, u32::MAX / 64, 0xffff] {
            assert_eq!(difference(Ticks(5), Ticks(5), Ticks(max)), 0);
            assert_eq!(difference(Ticks(5), Ticks(20), Ticks(max)), 15);
            assert_eq!(difference(Ticks(max), Ticks(0), Ticks(max)), 1);
            assert_eq!(difference(Ticks(max - 9), Ticks(5), Ticks(max)), 15);
            assert_eq!(difference(Ticks(1), Ticks(0), Ticks(max)), max);
        }
    }
}
