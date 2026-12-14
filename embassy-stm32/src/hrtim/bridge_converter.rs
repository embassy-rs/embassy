//! Fixed-frequency bridge converter driver.

use super::{Instance, TimingUnit};
use crate::hrtim::hrtim::Common;
use crate::hrtim::timing_unit::{self, CountingMode, OperatingMode, UpdateSource};
use crate::hrtim::{CompareRegister, CrossbarTriggerSource, HrPin1, HrPin2, Output, SubTimer, TimingUnitInstance};
use crate::time::Hertz;

/// Fixed-frequency bridge converter driver.
///
/// Our implementation of the bridge converter uses a single channel and three compare registers,
/// allowing implementation of a synchronous buck or boost converter in continuous or discontinuous
/// conduction mode.
///
/// It is important to remember that in synchronous topologies, energy can flow in reverse during
/// light loading conditions, and that the low-side switch must be active for a short time to drive
/// a bootstrapped high-side switch.
pub struct BridgeConverter<'d, H: Instance> {
    ch: TimingUnit<'d, H>,
    dead_time: u16,
    primary_duty: u16,
    min_secondary_duty: u16,
    max_secondary_duty: u16,
}

impl<'d, H: Instance> BridgeConverter<'d, H> {
    /// Create a new HRTIM bridge converter driver.
    pub fn new<T: TimingUnitInstance>(
        ch: SubTimer<'d, H, T>,
        pin1: Option<HrPin1<'d, H, T>>,
        pin2: Option<HrPin2<'d, H, T>>,
        frequency: Hertz,
    ) -> Self {
        let config = {
            let mut cfg = timing_unit::Config::default();
            cfg.counting_mode = CountingMode::Up;
            cfg.operating_mode = OperatingMode::Continuous;
            cfg.update_source = UpdateSource::RepetitionCounter;
            cfg
        };
        let mut ch = TimingUnit::new(ch, pin1, pin2, config);

        // Enable timer outputs
        ch.set_frequency(frequency);
        ch.enable_outputs();

        // The dead-time generation unit cannot be used because it forces the other output
        // to be completely complementary to the first output, which restricts certain waveforms
        // Therefore, software-implemented dead time must be used when setting the duty cycles

        // Set output 1 to active on a period event
        ch.enable_set_src(Output::One, CrossbarTriggerSource::Period);

        // Set output 1 to inactive on a compare 1 event
        ch.enable_rst_src(Output::One, CrossbarTriggerSource::Cmp1);

        // Set output 2 to active on a compare 2 event
        ch.enable_set_src(Output::Two, CrossbarTriggerSource::Cmp2);

        // Set output 2 to inactive on a compare 3 event
        ch.enable_rst_src(Output::Two, CrossbarTriggerSource::Cmp3);

        Self {
            ch,
            dead_time: 0,
            primary_duty: 0,
            min_secondary_duty: 0,
            max_secondary_duty: 0,
        }
    }

    /// Start HRTIM.
    pub fn start(&mut self, common: &mut Common<'d, H>) {
        self.ch.start(common);
    }

    /// Stop HRTIM.
    pub fn stop(&mut self, common: &mut Common<'d, H>) {
        self.ch.stop(common);
    }

    /// Enable burst mode.
    pub fn enable_burst_mode(&mut self) {
        let n = self.ch.id().unwrap_timing_unit().index();
        H::regs().tim(n).outr().modify(|w| {
            // Enable Burst Mode
            w.set_idlem(0, true);
            w.set_idlem(1, true);

            // Set output to active during the burst
            w.set_idles(0, true);
            w.set_idles(1, true);
        })
    }

    /// Disable burst mode.
    pub fn disable_burst_mode(&mut self) {
        let n = self.ch.id().unwrap_timing_unit().index();
        H::regs().tim(n).outr().modify(|w| {
            // Disable Burst Mode
            w.set_idlem(0, false);
            w.set_idlem(1, false);
        })
    }

    fn update_primary_duty_or_dead_time(&mut self) {
        self.min_secondary_duty = self.primary_duty + self.dead_time;

        self.ch.set_compare(CompareRegister::Cmp1, self.primary_duty);
        self.ch.set_compare(CompareRegister::Cmp2, self.min_secondary_duty);
    }

    /// Set the dead time as a proportion of the maximum compare value
    pub fn set_dead_time(&mut self, dead_time: u16) {
        self.dead_time = dead_time;
        self.max_secondary_duty = self.get_max_compare_value() - dead_time;
        self.update_primary_duty_or_dead_time();
    }

    /// Get the maximum compare value of a duty cycle
    pub fn get_max_compare_value(&mut self) -> u16 {
        self.ch.get_max_compare_value()
    }

    /// The primary duty is the period in which the primary switch is active
    ///
    /// In the case of a buck converter, this is the high-side switch
    /// In the case of a boost converter, this is the low-side switch
    pub fn set_primary_duty(&mut self, primary_duty: u16) {
        self.primary_duty = primary_duty;
        self.update_primary_duty_or_dead_time();
    }

    /// The secondary duty is the period in any switch is active
    ///
    /// If less than or equal to the primary duty, the secondary switch will be active for one tick
    /// If a fully complementary output is desired, the secondary duty can be set to the max compare
    pub fn set_secondary_duty(&mut self, secondary_duty: u16) {
        let secondary_duty = if secondary_duty > self.max_secondary_duty {
            self.max_secondary_duty
        } else if secondary_duty <= self.min_secondary_duty {
            self.min_secondary_duty + 1
        } else {
            secondary_duty
        };

        self.ch.set_compare(CompareRegister::Cmp3, secondary_duty);
    }
}
