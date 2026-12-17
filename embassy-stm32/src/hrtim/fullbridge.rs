//! Fixed-frequency bridge converter driver.

use super::{Instance, TimingUnit};
use crate::hrtim::hrtim::{Common, TimerIds};
use crate::hrtim::timing_unit::{
    CountingMode, DeadtimeConfig, MasterTimer, MasterUpdateSource, OperatingMode, UpdateSource,
};
use crate::hrtim::{
    CompareRegister, CrossbarTriggerSource, HrPin1, HrPin2, Master, Output, SubTimer, TimingUnitInstance, timing_unit,
};
use crate::time::Hertz;
use crate::timer::low_level::OutputPolarity;

/// Fixed-frequency full-bridge converter driver.
pub struct FullBridgeConverter<'d, H: Instance> {
    master: MasterTimer<'d, H>,
    ch1: TimingUnit<'d, H>,
    ch2: TimingUnit<'d, H>,
    dead_time: u16,
    duty: u16,
    minimum_duty: u16,
}

impl<'d, H: Instance> FullBridgeConverter<'d, H> {
    /// Create a new HRTIM bridge converter driver.
    pub fn new<CH1: TimingUnitInstance, CH2: TimingUnitInstance>(
        master: SubTimer<'d, H, Master>,
        ch1: SubTimer<'d, H, CH1>,
        ch2: SubTimer<'d, H, CH2>,
        ch1_pin1: Option<HrPin1<'d, H, CH1>>,
        ch1_pin2: Option<HrPin2<'d, H, CH1>>,
        ch2_pin1: Option<HrPin1<'d, H, CH2>>,
        ch2_pin2: Option<HrPin2<'d, H, CH2>>,
        frequency: Hertz,
    ) -> Self {
        let config = {
            let mut cfg = timing_unit::Config::default();
            cfg.counting_mode = CountingMode::Up;
            cfg.operating_mode = OperatingMode::Continuous;
            cfg.update_source = UpdateSource::RepetitionCounter;
            cfg.idle_polarity_out1 = OutputPolarity::ActiveHigh;
            cfg.idle_polarity_out2 = OutputPolarity::ActiveLow;
            cfg.deadtime = Some(DeadtimeConfig { ticks: 0 });
            cfg
        };

        let master_config = {
            let mut cfg = timing_unit::MasterConfig::default();
            cfg.operating_mode = OperatingMode::Continuous;
            cfg.update_source = MasterUpdateSource::RepetitionCounter;
            cfg
        };

        let mut master = TimingUnit::new_master(master, master_config);
        let mut ch1 = TimingUnit::new(ch1, ch1_pin1, ch1_pin2, config);
        let mut ch2 = TimingUnit::new(ch2, ch2_pin1, ch2_pin2, config);

        master.set_frequency(frequency);
        ch1.set_frequency(frequency);
        ch2.set_frequency(frequency);

        // Enable timer outputs
        ch1.enable_output(Output::One);
        ch1.enable_output(Output::Two);

        ch2.enable_output(Output::One);
        ch2.enable_output(Output::Two);

        // Set ch1 output to active on a period event
        ch1.enable_set_src(Output::One, CrossbarTriggerSource::MasterPeriod);
        // Set ch1 output to inactive on a cmp event
        ch1.enable_rst_src(Output::One, CrossbarTriggerSource::MasterCmp1);

        // Set ch2 output to inactive on a period event
        ch2.enable_rst_src(Output::One, CrossbarTriggerSource::MasterPeriod);
        // Set ch2 output to active on a cmp event
        ch2.enable_set_src(Output::One, CrossbarTriggerSource::MasterCmp1);

        // Reset timing units on master period event
        ch1.enable_counter_reset_src(super::CounterTriggerSource::MasterPeriod);
        ch2.enable_counter_reset_src(super::CounterTriggerSource::MasterPeriod);

        Self {
            master,
            ch1,
            ch2,
            dead_time: 0,
            duty: 0,
            minimum_duty: 0,
        }
    }

    /// Start HRTIM.
    pub fn start(&mut self, common: &mut Common<'d, H>) {
        let ch1: TimerIds = self.ch1.id().into();
        let ch2: TimerIds = self.ch2.id().into();
        common.start_timers(TimerIds::MASTER | ch1 | ch2);
    }

    /// Stop HRTIM.
    pub fn stop(&mut self, common: &mut Common<'d, H>) {
        let ch1: TimerIds = self.ch1.id().into();
        let ch2: TimerIds = self.ch2.id().into();
        common.stop_timers(TimerIds::MASTER | ch1 | ch2);
    }

    /// Set duty
    fn set_duty_inner(&mut self) {
        self.master.set_compare(CompareRegister::Cmp1, self.duty);
        self.ch1.set_compare(CompareRegister::Cmp1, self.duty);
        self.ch2.set_compare(CompareRegister::Cmp1, self.duty);
    }

    /// Get the maximum compare value of a duty cycle
    pub fn get_max_compare_value_master(&mut self) -> u16 {
        self.master.get_max_compare_value()
    }

    /// Get the maximum compare value of a duty cycle
    pub fn get_max_compare_value_ch1(&mut self) -> u16 {
        self.ch1.get_max_compare_value()
    }

    /// Get the maximum compare value of a duty cycle
    pub fn get_max_compare_value_ch2(&mut self) -> u16 {
        self.ch2.get_max_compare_value()
    }

    /// Set the dead time as a proportion of the maximum compare value
    pub fn set_dead_time(&mut self, value: u16) {
        self.dead_time = value;
        self.ch1.set_dead_time(value);
        self.ch2.set_dead_time(value);
    }

    /// The duty is the period in which the primary switch is active
    pub fn set_duty(&mut self, requested_duty: u16) {
        let fet_sound_duty = requested_duty
            .max(self.dead_time + self.minimum_duty)
            .min(self.get_max_compare_value_master() - (self.dead_time + self.minimum_duty));

        // TODO Use the Prescaler setting to compute the minimum
        let psc = self.master.prescaler();

        let fhrtim_3_clock_cycles = 0x60 / psc as u16;
        let hrtim_sound_duty = fet_sound_duty
            .max(fhrtim_3_clock_cycles)
            .min(self.get_max_compare_value_master() - fhrtim_3_clock_cycles);

        self.duty = hrtim_sound_duty;
        self.set_duty_inner();
    }

    /// The duty is the period in which the primary switch is active
    pub fn enable_outputs(&mut self) {
        // Enable timer outputs
        self.ch1.enable_outputs();
        self.ch2.enable_outputs();
    }

    /// The duty is the period in which the primary switch is active
    pub fn disable_outputs(&mut self) {
        // Disable timer outputs.
        self.ch1.disable_outputs();
        self.ch2.disable_outputs();
    }

    /// Set minimum FET pulse width in counts
    pub fn set_minimum_duty(&mut self, duty: u16) {
        self.minimum_duty = duty;
    }
}
