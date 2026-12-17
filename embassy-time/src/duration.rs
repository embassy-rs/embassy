use core::fmt;
use core::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Sub, SubAssign};

use super::{
    GCD_1G, GCD_1K, GCD_1M, TICK_HZ, checked_mul_div_ceil, checked_mul_div_floor, mul_div_ceil, mul_div_floor,
};

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Represents the difference between two [Instant](struct.Instant.html)s
pub struct Duration {
    pub(crate) ticks: u64,
}

impl Duration {
    /// The smallest value that can be represented by the `Duration` type.
    pub const MIN: Duration = Duration { ticks: u64::MIN };
    /// The largest value that can be represented by the `Duration` type.
    pub const MAX: Duration = Duration { ticks: u64::MAX };

    /// Tick count of the `Duration`.
    pub const fn as_ticks(&self) -> u64 {
        self.ticks
    }

    /// Convert the `Duration` to seconds, rounding down.
    pub const fn as_secs(&self) -> u64 {
        self.ticks / TICK_HZ
    }

    /// Convert the `Duration` to milliseconds, rounding down.
    pub const fn as_millis(&self) -> u64 {
        mul_div_floor(self.ticks, 1000 / GCD_1K, TICK_HZ / GCD_1K)
    }

    /// Convert the `Duration` to microseconds, rounding down.
    pub const fn as_micros(&self) -> u64 {
        mul_div_floor(self.ticks, 1_000_000 / GCD_1M, TICK_HZ / GCD_1M)
    }

    /// Convert the `Duration` to nanoseconds, rounding down.
    pub const fn as_nanos(&self) -> u64 {
        mul_div_floor(self.ticks, 1_000_000_000 / GCD_1G, TICK_HZ / GCD_1G)
    }

    /// Creates a duration from the specified number of clock ticks
    pub const fn from_ticks(ticks: u64) -> Duration {
        Duration { ticks }
    }

    /// Creates a duration from the specified number of seconds, rounding up.
    pub const fn from_secs(secs: u64) -> Duration {
        Duration { ticks: secs * TICK_HZ }
    }

    /// Creates a duration from the specified number of milliseconds, rounding up.
    pub const fn from_millis(millis: u64) -> Duration {
        Duration {
            ticks: mul_div_ceil(millis, TICK_HZ / GCD_1K, 1000 / GCD_1K),
        }
    }

    /// Creates a duration from the specified number of microseconds, rounding up.
    /// NOTE: Delays this small may be inaccurate.
    pub const fn from_micros(micros: u64) -> Duration {
        Duration {
            ticks: mul_div_ceil(micros, TICK_HZ / GCD_1M, 1_000_000 / GCD_1M),
        }
    }

    /// Creates a duration from the specified number of nanoseconds, rounding up.
    /// NOTE: Delays this small may be inaccurate.
    pub const fn from_nanos(nanoseconds: u64) -> Duration {
        Duration {
            ticks: mul_div_ceil(nanoseconds, TICK_HZ / GCD_1G, 1_000_000_000 / GCD_1G),
        }
    }

    /// Creates a duration from the specified number of seconds, rounding down.
    pub const fn from_secs_floor(secs: u64) -> Duration {
        Duration { ticks: secs * TICK_HZ }
    }

    /// Creates a duration from the specified number of milliseconds, rounding down.
    pub const fn from_millis_floor(millis: u64) -> Duration {
        Duration {
            ticks: mul_div_floor(millis, TICK_HZ / GCD_1K, 1000 / GCD_1K),
        }
    }

    /// Creates a duration from the specified number of microseconds, rounding down.
    /// NOTE: Delays this small may be inaccurate.
    pub const fn from_micros_floor(micros: u64) -> Duration {
        Duration {
            ticks: mul_div_floor(micros, TICK_HZ / GCD_1M, 1_000_000 / GCD_1M),
        }
    }

    /// Try to create a duration from the specified number of seconds, rounding up.
    /// Fails if the number of seconds is too large.
    pub const fn try_from_secs(secs: u64) -> Option<Duration> {
        let Some(ticks) = secs.checked_mul(TICK_HZ) else {
            return None;
        };
        Some(Duration { ticks })
    }

    /// Try to create a duration from the specified number of milliseconds, rounding up.
    /// Fails if the number of milliseconds is too large.
    pub const fn try_from_millis(millis: u64) -> Option<Duration> {
        let Some(ticks) = checked_mul_div_ceil(millis, TICK_HZ / GCD_1K, 1000 / GCD_1K) else {
            return None;
        };
        Some(Duration { ticks })
    }

    /// Try to create a duration from the specified number of microseconds, rounding up.
    /// Fails if the number of microseconds is too large.
    /// NOTE: Delays this small may be inaccurate.
    pub const fn try_from_micros(micros: u64) -> Option<Duration> {
        let Some(ticks) = checked_mul_div_ceil(micros, TICK_HZ / GCD_1M, 1_000_000 / GCD_1M) else {
            return None;
        };
        Some(Duration { ticks })
    }

    /// Try to create a duration from the specified number of nanoseconds, rounding up.
    /// Fails if the number of nanoseconds is too large.
    /// NOTE: Delays this small may be inaccurate.
    pub const fn try_from_nanos(nanoseconds: u64) -> Option<Duration> {
        let Some(ticks) = checked_mul_div_ceil(nanoseconds, TICK_HZ / GCD_1G, 1_000_000_000 / GCD_1G) else {
            return None;
        };
        Some(Duration { ticks })
    }

    /// Try to create a duration from the specified number of seconds, rounding down.
    /// Fails if the number of seconds is too large.
    pub const fn try_from_secs_floor(secs: u64) -> Option<Duration> {
        let Some(ticks) = secs.checked_mul(TICK_HZ) else {
            return None;
        };
        Some(Duration { ticks })
    }

    /// Try to create a duration from the specified number of milliseconds, rounding down.
    /// Fails if the number of milliseconds is too large.
    pub const fn try_from_millis_floor(millis: u64) -> Option<Duration> {
        let Some(ticks) = checked_mul_div_floor(millis, TICK_HZ / GCD_1K, 1000 / GCD_1K) else {
            return None;
        };
        Some(Duration { ticks })
    }

    /// Try to create a duration from the specified number of microseconds, rounding down.
    /// Fails if the number of microseconds is too large.
    /// NOTE: Delays this small may be inaccurate.
    pub const fn try_from_micros_floor(micros: u64) -> Option<Duration> {
        let Some(ticks) = checked_mul_div_floor(micros, TICK_HZ / GCD_1M, 1_000_000 / GCD_1M) else {
            return None;
        };
        Some(Duration { ticks })
    }

    /// Creates a duration corresponding to the specified Hz.
    /// NOTE: Giving this function a hz >= the TICK_HZ of your platform will clamp the Duration to 1
    /// tick. Doing so will not deadlock, but will certainly not produce the desired output.
    ///
    /// ## Panics
    ///
    /// Panics if `hz` is zero.
    pub const fn from_hz(hz: u64) -> Duration {
        let ticks = { if hz >= TICK_HZ { 1 } else { (TICK_HZ + hz / 2) / hz } };
        Duration { ticks }
    }

    /// Adds one `Duration` to another, returning a new `Duration` or `None` in the event of an overflow.
    pub fn checked_add(self, rhs: Duration) -> Option<Duration> {
        self.ticks.checked_add(rhs.ticks).map(|ticks| Duration { ticks })
    }

    /// Subtracts one `Duration` from another, returning a new `Duration` or `None` in the event of an overflow.
    pub fn checked_sub(self, rhs: Duration) -> Option<Duration> {
        self.ticks.checked_sub(rhs.ticks).map(|ticks| Duration { ticks })
    }

    /// Multiplies one `Duration` by a scalar `u32`, returning a new `Duration` or `None` in the event of an overflow.
    pub fn checked_mul(self, rhs: u32) -> Option<Duration> {
        self.ticks.checked_mul(rhs as _).map(|ticks| Duration { ticks })
    }

    /// Divides one `Duration` by a scalar `u32`, returning a new `Duration` or `None` in the event of an overflow.
    pub fn checked_div(self, rhs: u32) -> Option<Duration> {
        self.ticks.checked_div(rhs as _).map(|ticks| Duration { ticks })
    }
}

impl Add for Duration {
    type Output = Duration;

    /// Computes `Duration + Duration`. [Read more](Add)
    ///
    /// ## Panics
    ///
    /// Panics if the computed duration overflows.
    fn add(self, rhs: Duration) -> Duration {
        self.checked_add(rhs).expect("overflow when adding durations")
    }
}

impl AddAssign for Duration {
    /// Computes `Duration += Duration`. [Read more](AddAssign)
    ///
    /// ## Panics
    ///
    /// Panics if the computed duration overflows.
    fn add_assign(&mut self, rhs: Duration) {
        *self = *self + rhs;
    }
}

impl Sub for Duration {
    type Output = Duration;

    /// Computes `Duration - Duration`. [Read more](Sub)
    ///
    /// ## Panics
    ///
    /// Panics if the computed duration overflows.
    fn sub(self, rhs: Duration) -> Duration {
        self.checked_sub(rhs).expect("overflow when subtracting durations")
    }
}

impl SubAssign for Duration {
    /// Computes `Duration -= Duration`. [Read more](SubAssign)
    ///
    /// ## Panics
    ///
    /// Panics if the computed duration overflows.
    fn sub_assign(&mut self, rhs: Duration) {
        *self = *self - rhs;
    }
}

impl Mul<u32> for Duration {
    type Output = Duration;

    /// Computes `Duration * u32`. [Read more](Mul)
    ///
    /// ## Panics
    ///
    /// Panics if the computed duration overflows.
    fn mul(self, rhs: u32) -> Duration {
        self.checked_mul(rhs)
            .expect("overflow when multiplying duration by scalar")
    }
}

impl Mul<Duration> for u32 {
    type Output = Duration;

    /// Computes `u32 * Duration`. [Read more](Mul)
    ///
    /// ## Panics
    ///
    /// Panics if the computed duration overflows.
    fn mul(self, rhs: Duration) -> Duration {
        rhs * self
    }
}

impl MulAssign<u32> for Duration {
    /// Computes `Duration *= u32`. [Read more](MulAssign)
    ///
    /// ## Panics
    ///
    /// Panics if the computed duration overflows.
    fn mul_assign(&mut self, rhs: u32) {
        *self = *self * rhs;
    }
}

impl Div<u32> for Duration {
    type Output = Duration;

    /// Computes `Duration / u32`. [Read more](Div)
    ///
    /// ## Panics
    ///
    /// Panics if dividing by zero.
    fn div(self, rhs: u32) -> Duration {
        self.checked_div(rhs)
            .expect("divide by zero error when dividing duration by scalar")
    }
}

impl DivAssign<u32> for Duration {
    /// Computes `Duration /= u32`. [Read more](DivAssign)
    ///
    /// ## Panics
    ///
    /// Panics if dividing by zero.
    fn div_assign(&mut self, rhs: u32) {
        *self = *self / rhs;
    }
}

impl<'a> fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} ticks", self.ticks)
    }
}

impl TryFrom<core::time::Duration> for Duration {
    type Error = <u64 as TryFrom<u128>>::Error;

    /// Converts using [`Duration::from_micros`]. Fails if value can not be represented as u64.
    fn try_from(value: core::time::Duration) -> Result<Self, Self::Error> {
        Ok(Self::from_micros(value.as_micros().try_into()?))
    }
}

impl From<Duration> for core::time::Duration {
    /// Converts using [`Duration::as_micros`].
    fn from(value: Duration) -> Self {
        core::time::Duration::from_micros(value.as_micros())
    }
}

impl core::iter::Sum for Duration {
    fn sum<I>(iter: I) -> Self
    where
        I: Iterator<Item = Duration>,
    {
        Duration::from_ticks(iter.map(|d| d.as_ticks()).sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Instant;

    #[test]
    fn no_intermediate_overflow_in_conversions() {
        // 3 years in various units: exercises intermediate u64 overflow on tick-hz-16_777_216
        // and other frequencies where numerator/divisor are both > 1.
        let secs = 3 * 365 * 24 * 60 * 60_u64;
        let millis = secs * 1_000;
        let micros = secs * 1_000_000;
        let expected_ticks = secs * TICK_HZ;

        assert_eq!(Duration::from_millis(millis).as_ticks(), expected_ticks);
        assert_eq!(Duration::from_micros(micros).as_ticks(), expected_ticks);
        assert_eq!(Duration::from_millis_floor(millis).as_ticks(), expected_ticks);
        assert_eq!(Duration::from_micros_floor(micros).as_ticks(), expected_ticks);

        assert_eq!(
            Duration::try_from_millis(millis),
            Some(Duration::from_ticks(expected_ticks))
        );
        assert_eq!(
            Duration::try_from_micros(micros),
            Some(Duration::from_ticks(expected_ticks))
        );
        assert_eq!(
            Duration::try_from_millis_floor(millis),
            Some(Duration::from_ticks(expected_ticks))
        );
        assert_eq!(
            Duration::try_from_micros_floor(micros),
            Some(Duration::from_ticks(expected_ticks))
        );

        let d = Duration::from_ticks(expected_ticks);
        assert_eq!(d.as_millis(), millis);
        assert_eq!(d.as_micros(), micros);

        // Nanoseconds: 100 days fits in u64 nanos (~8.64e15) and overflows intermediate product on many TICK_HZ.
        let nanos = 100 * 24 * 60 * 60 * 1_000_000_000_u64;
        let expected_ns_ticks = 100 * 24 * 60 * 60 * TICK_HZ;
        assert_eq!(Duration::from_nanos(nanos).as_ticks(), expected_ns_ticks);
        assert_eq!(
            Duration::try_from_nanos(nanos),
            Some(Duration::from_ticks(expected_ns_ticks))
        );
        assert_eq!(Duration::from_ticks(expected_ns_ticks).as_nanos(), nanos);

        // Instant conversions
        assert_eq!(Instant::from_millis(millis).as_ticks(), expected_ticks);
        assert_eq!(Instant::from_micros(micros).as_ticks(), expected_ticks);
        assert_eq!(Instant::from_nanos(nanos).as_ticks(), expected_ns_ticks);
        assert_eq!(
            Instant::try_from_millis(millis),
            Some(Instant::from_ticks(expected_ticks))
        );
        assert_eq!(
            Instant::try_from_micros(micros),
            Some(Instant::from_ticks(expected_ticks))
        );
        assert_eq!(
            Instant::try_from_nanos(nanos),
            Some(Instant::from_ticks(expected_ns_ticks))
        );
        assert_eq!(Instant::from_ticks(expected_ticks).as_millis(), millis);
        assert_eq!(Instant::from_ticks(expected_ticks).as_micros(), micros);
        assert_eq!(Instant::from_ticks(expected_ns_ticks).as_nanos(), nanos);
    }

    #[test]
    fn try_from_reports_real_overflow() {
        // When TICK_HZ > 1000, u64::MAX millis genuinely overflows u64 ticks.
        if TICK_HZ > 1_000 {
            assert_eq!(Duration::try_from_millis(u64::MAX), None);
            assert_eq!(Duration::try_from_millis_floor(u64::MAX), None);
            assert_eq!(Instant::try_from_millis(u64::MAX), None);
        }
        if TICK_HZ > 1_000_000 {
            assert_eq!(Duration::try_from_micros(u64::MAX), None);
            assert_eq!(Duration::try_from_micros_floor(u64::MAX), None);
            assert_eq!(Instant::try_from_micros(u64::MAX), None);
        }
        if TICK_HZ > 1_000_000_000 {
            assert_eq!(Duration::try_from_nanos(u64::MAX), None);
            assert_eq!(Instant::try_from_nanos(u64::MAX), None);
        }
        // When TICK_HZ <= 1_000_000_000, u64::MAX nanos always fits in u64 ticks.
        if TICK_HZ <= 1_000_000_000 {
            let expected = u128::div_ceil(u64::MAX as u128 * TICK_HZ as u128, 1_000_000_000) as u64;
            assert_eq!(Duration::try_from_nanos(u64::MAX), Some(Duration::from_ticks(expected)));
        }
    }
}
