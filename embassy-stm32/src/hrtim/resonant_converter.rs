//! Variable-frequency resonant converter driver.

use super::{Instance, TimingUnit};
use crate::hrtim::timing_unit::{self, CountingMode, DeadtimeConfig, InterleavedMode, OperatingMode, UpdateSource};
use crate::hrtim::{HrPin1, HrPin2, SubTimer, TimingUnitInstance};
use crate::time::Hertz;

/// Variable-frequency resonant converter driver.
///
/// This implementation of a resonsant converter is appropriate for a half or full bridge,
/// but does not include secondary rectification, which is appropriate for applications
/// with a low-voltage on the secondary side.
pub struct ResonantConverter<'d, T: Instance> {
    ch: TimingUnit<'d, T>,
    min_period: u16,
    max_period: u16,
}

impl<'d, H: Instance> ResonantConverter<'d, H> {
    /// Create a new variable-frequency resonant converter driver.
    pub fn new<T: TimingUnitInstance>(
        ch: SubTimer<'d, H, T>,
        pin1: Option<HrPin1<'d, H, T>>,
        pin2: Option<HrPin2<'d, H, T>>,
        min_frequency: Hertz,
        max_frequency: Hertz,
    ) -> Self {
        let config = {
            let mut cfg = timing_unit::Config::default();
            cfg.counting_mode = CountingMode::Up;
            cfg.operating_mode = OperatingMode::Continuous;
            cfg.interleaved_mode = InterleavedMode::Dual;
            cfg.update_source = UpdateSource::RepetitionCounter;
            // Dead-time generator can be used in this case because the primary fets
            // of a resonant converter are always complementary
            cfg.deadtime = Some(DeadtimeConfig { ticks: 0 });
            cfg
        };
        let mut ch = TimingUnit::new(ch, pin1, pin2, config);
        ch.set_frequency(min_frequency);

        // Enable timer outputs
        ch.enable_outputs();

        let max_period = ch.get_max_compare_value();
        let min_period = max_period * (min_frequency.0 / max_frequency.0) as u16;

        Self {
            ch,
            min_period: min_period,
            max_period: max_period,
        }
    }

    /// Set the dead time as a proportion of the maximum compare value
    pub fn set_dead_time(&mut self, value: u16) {
        self.ch.set_dead_time(value);
    }

    /// Set the timer period.
    pub fn set_period(&mut self, period: u16) {
        assert!(period < self.max_period);
        assert!(period > self.min_period);

        self.ch.set_period(period);
    }

    /// Get the minimum compare value of a duty cycle
    pub fn get_min_period(&mut self) -> u16 {
        self.min_period
    }

    /// Get the maximum compare value of a duty cycle
    pub fn get_max_period(&mut self) -> u16 {
        self.max_period
    }
}
