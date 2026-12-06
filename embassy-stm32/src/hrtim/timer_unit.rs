//! TimingUnit

use core::marker::PhantomData;

use super::{Instance, Prescaler};
use crate::gpio::Flex;
use crate::hrtim::hrtim::FAULT_COUNT;
use crate::hrtim::{
    Common, CompareRegister, FaultPolarity, HrPin1, HrPin2, Output, SubTimer, TimerId, TimingUnitInstance,
    TriggerSource,
};
use crate::time::Hertz;
use crate::timer::low_level::OutputPolarity;

/// Timer config
#[non_exhaustive]
pub struct Config {
    /// Prescaler factor
    ///
    /// The resulting counting clock will be
    ///     f_cnt = 32 * f_HRTIM / prescaler
    ///
    /// Assuming a regular PWM form, the switching frequency will be
    ///     f_sw = f_cnt / period
    ///
    pub prescaler: Prescaler,
    /// Polarity when output1 is enabled
    pub polarity_out1: OutputPolarity,
    /// Polarity when output2 is enabled
    pub polarity_out2: OutputPolarity,
    /// Polarity when output1 is idle
    ///
    /// ActiveHigh: output is low when idle
    pub idle_polarity_out1: OutputPolarity,
    /// Polarity when output2 is idle
    ///
    /// ActiveHigh: output is low when idle
    pub idle_polarity_out2: OutputPolarity,
    /// Output1 state after a fault
    pub fault_polarity_out1: FaultPolarity,
    /// Output2 state after a fault
    pub fault_polarity_out2: FaultPolarity,
    /// Fault to listen to
    ///
    /// This corresponds to the faults configured in [super::hrtim::Config::fault_configs]
    pub faults_enabled: [bool; FAULT_COUNT],
    /// Lock fault configuration for this timing unit
    pub fault_lock: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            prescaler: Prescaler::Div32,
            polarity_out1: OutputPolarity::ActiveHigh,
            polarity_out2: OutputPolarity::ActiveHigh,
            idle_polarity_out1: OutputPolarity::ActiveHigh,
            idle_polarity_out2: OutputPolarity::ActiveHigh,
            fault_polarity_out1: FaultPolarity::NoAction,
            fault_polarity_out2: FaultPolarity::NoAction,
            faults_enabled: [false; _],
            fault_lock: true,
        }
    }
}

/// State of output
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum OutputState {
    /// Idle state
    Idle,
    /// Fault state
    Fault,
    /// Normal Run state
    ///
    /// This is the normal "enabled" state
    Run,
}

/// Advanced timing unit
pub struct TimingUnit<'d, H: Instance> {
    _inner: PhantomData<&'d H>,
    tim: TimerId,
    _pin1: Option<Flex<'d>>,
    _pin2: Option<Flex<'d>>,
}

impl<'d, H: Instance> Drop for TimingUnit<'d, H> {
    fn drop(&mut self) {
        H::regs().odisr().write(|w| {
            w.set_t1odis(self.index(), true);
            w.set_t2odis(self.index(), true);
        });
    }
}

#[allow(private_bounds)]
impl<'d, H: Instance> TimingUnit<'d, H> {
    /// Create a new HRTIM timing unit driver.
    pub fn new<T: TimingUnitInstance, #[cfg(afio)] A>(
        _tim: SubTimer<'d, H, T>,
        pin1: Option<if_afio!(HrPin1<'d, H, T, A>)>,
        pin2: Option<if_afio!(HrPin2<'d, H, T, A>)>,
        config: Config,
    ) -> Self {
        H::regs().tim(T::INDEX as _).outr().modify(|w| {
            w.set_fault(0, config.fault_polarity_out1.into());
            w.set_fault(1, config.fault_polarity_out2.into());
            w.set_idles(0, config.idle_polarity_out1 == OutputPolarity::ActiveLow);
            w.set_idles(1, config.idle_polarity_out2 == OutputPolarity::ActiveLow);
        });

        H::regs().tim(T::INDEX as _).flt().modify(|w| {
            for (n, f) in config.faults_enabled.into_iter().enumerate() {
                w.set_flten(n, f);
            }
            w.set_fltlck(config.fault_lock);
        });

        // Connect outputs after idle polarity is setup to prevent glitches on the outputs
        let pin1 = pin1.map(HrPin1::connect);
        let pin2 = pin2.map(HrPin2::connect);

        let mut s = Self {
            _inner: PhantomData,
            tim: T::INDEX,
            _pin1: pin1,
            _pin2: pin2,
        };

        // TODO: Set preloads etc
        s.set_polarity(config.polarity_out1, config.polarity_out2);
        s.set_prescaler(config.prescaler);

        s
    }

    /// Timing unit index
    pub fn index(&self) -> usize {
        self.tim.index()
    }

    /// Set timing unit prescaler
    pub fn set_prescaler(&mut self, ckpsc: Prescaler) {
        // Prescaler can only be changed before timer is enabled
        assert!(!H::regs().mcr().read().tcen(self.index()));

        // Prescaler faster than Div32 require the DLL to be enabled on f334
        #[cfg(stm32f334)]
        assert!(H::regs().isr().read().dllrdy() || ckpsc as u8 >= Prescaler::Div32 as u8);

        H::regs().tim(self.index()).cr().modify(|w| w.set_ckpsc(ckpsc.into()))
    }

    /// Set output polarity
    ///
    /// PANIC: Can only be used when the timing unit is disabled
    pub fn set_polarity(&mut self, out1: OutputPolarity, out2: OutputPolarity) {
        // Can only be changed before timer is enabled
        assert!(!H::regs().mcr().read().tcen(self.index()));
        H::regs().tim(self.index()).outr().modify(|w| {
            w.set_pol(0, out1.into());
            w.set_pol(1, out2.into());
        });
    }

    /// Set timing unit period
    pub fn set_period(&mut self, per: u16) {
        H::regs().tim(self.index()).per().modify(|w| w.set_per(per));
    }

    /// Set frequency
    ///
    /// Dont use after timer has been started
    pub fn set_frequency(&mut self, frequency: Hertz) {
        let f = frequency.0;

        // TODO: wire up HRTIM to the RCC mux infra.
        //#[cfg(stm32f334)]
        //let timer_f = unsafe { crate::rcc::get_freqs() }.hrtim.unwrap_or(H::frequency()).0;
        //#[cfg(not(stm32f334))]
        let timer_f = H::frequency().0;

        let psc_min = (timer_f / f) / (u16::MAX as u32 / 32);
        let psc = compute_min_prescaler::<H>(psc_min);

        let timer_f = 32 * (timer_f as u64 / psc as u64);
        let per: u16 = (timer_f / f as u64) as u16;

        self.set_prescaler(psc);
        self.set_period(per);
    }

    /// Set the dead time as a proportion of max_duty
    pub fn set_dead_time(&mut self, dead_time: u16) {
        let regs = H::regs();

        let tim_psc: Prescaler = regs.tim(self.index()).cr().read().ckpsc().into();

        // The dead-time base clock runs 4 times slower than the hrtim base clock
        // u9::MAX = 511
        let psc_min = (tim_psc as u32 * dead_time as u32) / (4 * 511);
        let psc = compute_min_prescaler::<H>(psc_min);

        let dt_val = (psc as u32 * dead_time as u32) / (4 * tim_psc as u32);

        regs.tim(self.index()).dt().modify(|w| {
            w.set_dtprsc(psc.into());
            w.set_dtf(dt_val as u16);
            w.set_dtr(dt_val as u16);
        });
    }

    /// Enable set source for output
    ///
    /// The output will be set to active level if the source triggers
    pub fn enable_set_src(&mut self, output: Output, src: TriggerSource) {
        H::regs().tim(self.index()).setr(output as usize).modify(|w| match src {
            TriggerSource::Period => w.set_per(true),
            TriggerSource::Cmp1 => w.set_cmp(0, true),
            TriggerSource::Cmp2 => w.set_cmp(1, true),
            TriggerSource::Cmp3 => w.set_cmp(2, true),
            TriggerSource::Cmp4 => w.set_cmp(3, true),
        });
    }

    /// Enable reset source for output
    ///
    /// The output will be set to inactive level if the source triggers
    pub fn enable_rst_src(&mut self, output: Output, src: TriggerSource) {
        H::regs().tim(self.index()).rstr(output as usize).modify(|w| match src {
            TriggerSource::Period => w.set_per(true),
            TriggerSource::Cmp1 => w.set_cmp(0, true),
            TriggerSource::Cmp2 => w.set_cmp(1, true),
            TriggerSource::Cmp3 => w.set_cmp(2, true),
            TriggerSource::Cmp4 => w.set_cmp(3, true),
        });
    }

    /// Set compare register value
    pub fn set_compare(&mut self, cmp_idx: CompareRegister, value: u16) {
        // TODO: Add debug check to check for value too close to 0 or period.
        // See "Table 420. Period and compare registers min and max values" in RM0514 Rev 1
        H::regs()
            .tim(self.index())
            .cmp(cmp_idx as usize)
            .write(|w| w.set_cmp(value));
    }

    /// Get the maximum compare value of a duty cycle
    pub fn get_max_compare_value(&mut self) -> u16 {
        H::regs().tim(self.index()).per().read().per()
    }

    /// Start timer
    ///
    /// NOTE: prescaler can not be changes once the timer has been started
    pub fn start(&self, _common: &mut Common) {
        H::regs().mcr().modify(|w| w.set_tcen(self.index(), true));
    }

    /// Enable output
    ///
    /// Clears any faults status if the underlaying fault is no longer active
    pub fn enable_output(&mut self, output: Output) {
        // Write only register
        H::regs().oenr().write(|w| match output {
            Output::One => w.set_t1oen(self.index(), true),
            Output::Two => w.set_t2oen(self.index(), true),
        });
    }

    /// Enable both outputs
    ///
    /// Clears any faults status if the underlaying fault is no longer active
    pub fn enable_outputs(&mut self) {
        // Write only register
        H::regs().oenr().write(|w| {
            w.set_t1oen(self.index(), true);
            w.set_t2oen(self.index(), true);
        });
    }

    /// Disable output
    ///
    /// Clears any faults status if the underlaying fault is no longer active
    pub fn disable_output(&mut self, output: Output) {
        // Write only register
        H::regs().odisr().write(|w| match output {
            Output::One => w.set_t1odis(self.index(), true),
            Output::Two => w.set_t2odis(self.index(), true),
        });
    }

    /// Disable both outputs
    ///
    /// Clears any faults status if the underlaying fault is no longer active
    pub fn disable_outputs(&mut self) {
        // Write only register
        H::regs().odisr().write(|w| {
            w.set_t1odis(self.index(), true);
            w.set_t2odis(self.index(), true);
        });
    }

    /// Get output states
    pub fn get_output_states(&self) -> (OutputState, OutputState) {
        let oenr = H::regs().oenr().read();
        let odsr = H::regs().odsr().read();

        let en1 = oenr.t1oen(self.index());
        let dis1 = odsr.t1odis(self.index());

        let en2 = oenr.t2oen(self.index());
        let dis2 = odsr.t2odis(self.index());

        // For G5 see RM0514 Rev 1 Table 438. Output state programming
        let mode = |en, dis| match (en, dis) {
            (true, _) => OutputState::Run,
            (false, false) => OutputState::Idle,
            (false, true) => OutputState::Fault,
        };

        (mode(en1, dis1), mode(en2, dis2))
    }
}

fn compute_min_prescaler<H: Instance>(psc_min: u32) -> Prescaler {
    #[cfg(not(stm32h7))]
    if H::regs().isr().read().dllrdy() {
        Prescaler::compute_min_high_res(psc_min)
    } else {
        Prescaler::compute_min_low_res(psc_min)
    }

    #[cfg(stm32h7)]
    Prescaler::compute_min_low_res(psc_min)
}

#[allow(unused)]
trait SealedAdvancedChannelMaster<H: Instance> {}

/// Advanced channel instance trait.
#[allow(private_bounds)]
#[allow(unused)]
pub trait AdvancedChannelMaster<H: Instance>: SealedAdvancedChannelMaster<H> {
    /// Set master frequency
    fn set_master_frequency(&mut self, frequency: Hertz) {
        let f = frequency.0;

        // TODO: wire up HRTIM to the RCC mux infra.
        //#[cfg(stm32f334)]
        //let timer_f = unsafe { crate::rcc::get_freqs() }.hrtim.unwrap_or(H::frequency()).0;
        //#[cfg(not(stm32f334))]
        let timer_f = H::frequency().0;

        let psc_min = (timer_f / f) / (u16::MAX as u32 / 32);
        let psc = compute_min_prescaler::<H>(psc_min);

        let timer_f = 32 * (timer_f as u64 / psc as u64);
        let per: u16 = (timer_f / f as u64) as u16;

        let regs = H::regs();

        regs.mcr().modify(|w| w.set_ckpsc(psc.into()));
        regs.mper().modify(|w| w.set_mper(per));
    }
}
