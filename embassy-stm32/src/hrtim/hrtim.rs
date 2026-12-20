//! Hrtim

use core::marker::PhantomData;

use embassy_hal_internal::Peri;
use stm32_metapac::hrtim::regs::{HrtimOdisr, HrtimOenr};

#[cfg(any(hrtim_v2, hrtim_g5))]
use super::TimF;
use super::{Instance, TimA, TimB, TimC, TimD, TimE};
#[cfg(not(hrtim_v1))]
use crate::hrtim::adc_triggers::{AdcEvenEvent, AdcOddEvent, AdcPostscaler};
use crate::hrtim::adc_triggers::{AdcEvenEvents, AdcOddEvents};
use crate::hrtim::{Master, SubTimer};
use crate::rcc;
use crate::timer::low_level::OutputPolarity;

#[cfg(hrtim_v1)]
pub(crate) const FAULT_COUNT: usize = 5;

#[cfg(hrtim_v2)]
pub(crate) const FAULT_COUNT: usize = 6;

#[cfg(hrtim_g5)]
pub(crate) const FAULT_COUNT: usize = 8;

#[cfg(hrtim_v1)]
const TIMER_COUNT: usize = 5;

#[cfg(not(hrtim_v1))]
const TIMER_COUNT: usize = 6;

/// Fault sampling div
///
/// Division ratio between the timer clock frequency (fHRTIM) and the fault
/// signal sampling clock (fFLTS) used by the digital filters.
pub enum FaultSamplingDiv {
    /// fFLTS=fHRTIM
    Div1,
    /// fFLTS=fHRTIM / 2
    Div2,
    /// fFLTS=fHRTIM / 4
    Div4,
    /// fFLTS=fHRTIM / 8
    Div8,
}

impl From<FaultSamplingDiv> for stm32_metapac::hrtim::vals::Samplingdiv {
    fn from(value: FaultSamplingDiv) -> Self {
        use stm32_metapac::hrtim::vals::Samplingdiv;

        match value {
            FaultSamplingDiv::Div1 => Samplingdiv::Div1,
            FaultSamplingDiv::Div2 => Samplingdiv::Div2,
            FaultSamplingDiv::Div4 => Samplingdiv::Div4,
            FaultSamplingDiv::Div8 => Samplingdiv::Div8,
        }
    }
}

/// Config for the HRTIM block
#[non_exhaustive]
pub struct Config {
    /// ADC trigger 1 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger1_postscaler: AdcPostscaler,
    /// ADC trigger 2 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger2_postscaler: AdcPostscaler,
    /// ADC trigger 3 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger3_postscaler: AdcPostscaler,
    /// ADC trigger 4 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger4_postscaler: AdcPostscaler,
    /// ADC trigger 5 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger5_postscaler: AdcPostscaler,
    /// ADC trigger 6 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger6_postscaler: AdcPostscaler,
    /// ADC trigger 7 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger7_postscaler: AdcPostscaler,
    /// ADC trigger 8 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger8_postscaler: AdcPostscaler,
    /// ADC trigger 9 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger9_postscaler: AdcPostscaler,
    /// ADC trigger 10 post scaler
    #[cfg(not(hrtim_v1))]
    pub adc_trigger10_postscaler: AdcPostscaler,

    /// ADC trigger 1 event sources
    pub adc_trigger1_sources: AdcOddEvents,
    /// ADC trigger 2 event sources
    pub adc_trigger2_sources: AdcEvenEvents,
    /// ADC trigger 3 event sources
    pub adc_trigger3_sources: AdcOddEvents,
    /// ADC trigger 4 event sources
    pub adc_trigger4_sources: AdcEvenEvents,
    /// ADC trigger 5 event source
    #[cfg(not(hrtim_v1))]
    pub adc_trigger5_source: AdcOddEvent,
    /// ADC trigger 6 event source
    #[cfg(not(hrtim_v1))]
    pub adc_trigger6_source: AdcEvenEvent,
    /// ADC trigger 7 event source
    #[cfg(not(hrtim_v1))]
    pub adc_trigger7_source: AdcOddEvent,
    /// ADC trigger 8 event source
    #[cfg(not(hrtim_v1))]
    pub adc_trigger8_source: AdcEvenEvent,
    /// ADC trigger 9 event source
    #[cfg(not(hrtim_v1))]
    pub adc_trigger9_source: AdcOddEvent,
    /// ADC trigger 10 event source
    #[cfg(not(hrtim_v1))]
    pub adc_trigger10_source: AdcEvenEvent,

    /// Fault sampling prescaler
    pub fault_sampling_div: FaultSamplingDiv,
    /// Config for each fault
    pub fault_configs: [Option<FaultConfig>; FAULT_COUNT],
    /// Fault when the core is halted
    pub fault_when_halted: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            #[cfg(not(hrtim_v1))]
            adc_trigger1_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger2_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger3_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger4_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger5_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger6_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger7_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger8_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger9_postscaler: AdcPostscaler::Div1,
            #[cfg(not(hrtim_v1))]
            adc_trigger10_postscaler: AdcPostscaler::Div1,

            adc_trigger1_sources: AdcOddEvents::empty(),
            adc_trigger2_sources: AdcEvenEvents::empty(),
            adc_trigger3_sources: AdcOddEvents::empty(),
            adc_trigger4_sources: AdcEvenEvents::empty(),
            #[cfg(not(hrtim_v1))]
            adc_trigger5_source: AdcOddEvent::MasterCmp1,
            #[cfg(not(hrtim_v1))]
            adc_trigger6_source: AdcEvenEvent::MasterCmp1,
            #[cfg(not(hrtim_v1))]
            adc_trigger7_source: AdcOddEvent::MasterCmp1,
            #[cfg(not(hrtim_v1))]
            adc_trigger8_source: AdcEvenEvent::MasterCmp1,
            #[cfg(not(hrtim_v1))]
            adc_trigger9_source: AdcOddEvent::MasterCmp1,
            #[cfg(not(hrtim_v1))]
            adc_trigger10_source: AdcEvenEvent::MasterCmp1,
            fault_sampling_div: FaultSamplingDiv::Div1,
            fault_configs: [const { None }; _],
            fault_when_halted: false,
        }
    }
}

/// Fault configuration
pub struct FaultConfig {
    /// Fault source
    pub src: FaultSource,
    /// Fault filter
    pub filter: FaultFilter,
    /// Faulter polarity
    pub polarity: OutputPolarity,
    /// Blanking source
    #[cfg(not(hrtim_v1))]
    pub blanking_source: Option<FaultBlankingSource>,

    /// Lock filter configuration
    pub lock: bool,
}

/// Fault input source
///
/// For G5, see: RM0514 Rev 1 Table 416. Fault inputs
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FaultSource {
    /// External pin as fault source
    Pin = 0b00,
    /// Internal comparator as fault source
    Comp = 0b01,
    #[cfg(not(hrtim_v1))]
    /// Eev as fault source
    Eev = 0b10,
    /// PLAY output as fault source
    #[cfg(not(hrtim_v1))]
    Play = 0b11,
}

/// Fault filter
///
/// Defines the frequency used to sample the fault input and the length of the digital filter.
/// The digital filter is made of an event counter in which N events are needed to
/// validate a transition on the output
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FaultFilter {
    /// Filter disabled
    Disabled = 0x0,
    /// f_SAMPLING = f_HRTIM, N=2
    FhrtimN2 = 0x01,
    /// f_SAMPLING = f_HRTIM, N=4
    FhrtimN4 = 0x02,
    /// f_SAMPLING = f_HRTIM, N=8
    FhrtimN8 = 0x03,
    /// f_SAMPLING = f_FLTS/2, N=6
    Div2n6 = 0x04,
    /// f_SAMPLING = f_FLTS/2, N=8
    Div2n8 = 0x05,
    /// f_SAMPLING = f_FLTS/4, N=6
    Div4n6 = 0x06,
    /// f_SAMPLING = f_FLTS/4, N=8
    Div4n8 = 0x07,
    /// f_SAMPLING = f_FLTS/8, N=6
    Div8n6 = 0x08,
    /// f_SAMPLING = f_FLTS/8, N=8
    Div8n8 = 0x09,
    /// f_SAMPLING = f_FLTS/16, N=5
    Div16n5 = 0x0a,
    /// f_SAMPLING = f_FLTS/16, N=6
    Div16n6 = 0x0b,
    /// f_SAMPLING = f_FLTS/16, N=8
    Div16n8 = 0x0c,
    /// f_SAMPLING = f_FLTS/32, N=5
    Div32n5 = 0x0d,
    /// f_SAMPLING = f_FLTS/32, N=6
    Div32n6 = 0x0e,
    /// f_SAMPLING = f_FLTS/32, N=8
    Div32n8 = 0x0f,
}

impl From<FaultFilter> for stm32_metapac::hrtim::vals::Filter {
    fn from(value: FaultFilter) -> Self {
        use stm32_metapac::hrtim::vals::Filter;

        match value {
            FaultFilter::Disabled => Filter::Disabled,
            FaultFilter::FhrtimN2 => Filter::FhrtimN2,
            FaultFilter::FhrtimN4 => Filter::FhrtimN4,
            FaultFilter::FhrtimN8 => Filter::FhrtimN8,
            FaultFilter::Div2n6 => Filter::Div2n6,
            FaultFilter::Div2n8 => Filter::Div2n8,
            FaultFilter::Div4n6 => Filter::Div4n6,
            FaultFilter::Div4n8 => Filter::Div4n8,
            FaultFilter::Div8n6 => Filter::Div8n6,
            FaultFilter::Div8n8 => Filter::Div8n8,
            FaultFilter::Div16n5 => Filter::Div16n5,
            FaultFilter::Div16n6 => Filter::Div16n6,
            FaultFilter::Div16n8 => Filter::Div16n8,
            FaultFilter::Div32n5 => Filter::Div32n5,
            FaultFilter::Div32n6 => Filter::Div32n6,
            FaultFilter::Div32n8 => Filter::Div32n8,
        }
    }
}

/// Fault blanking mode
#[cfg(not(hrtim_v1))]
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FaultBlankingSource {
    /// Reset aligned
    ///
    /// Window from timer reset/roll-over to compare event as specified for G5 in
    /// RM0514 Rev 1 Table 441. Fault input blanking events
    ResetAligned,
    /// Reset aligned
    ///
    /// Window between two compare events as specified for G5 in
    /// RM0514 Rev 1 Table 441. Fault input blanking events
    MovingWindow,
}

/// Struct used to divide a high resolution timer into multiple timing units
pub struct Hrtim<'d, H: Instance> {
    /// Common resources
    ///
    /// Needed when starting/stopping timers etc
    pub common: Common<'d, H>,
    /// Master timer
    pub master: SubTimer<'d, H, Master>,
    /// Timer A
    pub tima: SubTimer<'d, H, TimA>,
    /// Timer B
    pub timb: SubTimer<'d, H, TimB>,
    /// Timer C
    pub timc: SubTimer<'d, H, TimC>,
    /// Timer D
    pub timd: SubTimer<'d, H, TimD>,
    /// Timer E
    pub time: SubTimer<'d, H, TimE>,

    /// Timer F
    #[cfg(any(hrtim_v2, hrtim_g5))]
    pub timf: SubTimer<'d, H, TimF>,
}

impl<'d, H: Instance> Hrtim<'d, H> {
    /// Create a new HRTIM driver.
    ///
    /// This splits the HRTIM into its constituent parts, which you can then use individually.
    pub fn new(tim: Peri<'d, H>) -> Self {
        Self::new_with_config(tim, Config::default())
    }

    /// Create a new HRTIM driver with configuration.
    ///
    /// This splits the HRTIM into its constituent parts, which you can then use individually.
    pub fn new_with_config(_: Peri<'d, H>, config: Config) -> Self {
        rcc::enable_and_reset::<H>();

        #[cfg(not(stm32h7))]
        critical_section::with(|_| {
            crate::pac::DBGMCU
                .apb2fzr()
                .modify(|w| w.set_hrtim1(config.fault_when_halted));
        });
        #[cfg(stm32h7)]
        critical_section::with(|_| {
            crate::pac::DBGMCU
                .apb2fzr1()
                .modify(|w| w.set_hrtim1(config.fault_when_halted));
        });

        // Unused on H7, which has no DLL to calibrate
        #[allow(unused_mut, unused_variables)]
        let mut tim = Self {
            common: Common { _p: PhantomData },
            master: SubTimer { _p: PhantomData },
            tima: SubTimer { _p: PhantomData },
            timb: SubTimer { _p: PhantomData },
            timc: SubTimer { _p: PhantomData },
            timd: SubTimer { _p: PhantomData },
            time: SubTimer { _p: PhantomData },
            #[cfg(any(hrtim_v2, hrtim_g5))]
            timf: SubTimer { _p: PhantomData },
        };

        #[cfg(stm32f334)]
        if crate::pac::RCC.cfgr3().read().hrtim1sw() == crate::pac::rcc::vals::Timsw::Pll1PMul2 {
            tim.calibrate();
        }

        // H7 has no DLL to calibrate
        #[cfg(not(any(stm32f334, stm32h7)))]
        tim.calibrate();

        H::regs()
            .fltinr2()
            .modify(|w| w.set_fltsd(config.fault_sampling_div.into()));

        for (n, cfg) in config.fault_configs.into_iter().enumerate() {
            if let Some(cfg) = cfg {
                Self::setup_fault(n, cfg);
            }
        }

        #[cfg(not(hrtim_v1))]
        H::regs().adcps1().modify(|w| {
            w.set_adc1psc(config.adc_trigger1_postscaler.into());
            w.set_adc2psc(config.adc_trigger2_postscaler.into());
            w.set_adc3psc(config.adc_trigger3_postscaler.into());
            w.set_adc4psc(config.adc_trigger4_postscaler.into());
            w.set_adc5psc(config.adc_trigger5_postscaler.into());
        });
        #[cfg(not(hrtim_v1))]
        H::regs().adcps2().modify(|w| {
            w.set_adc6psc(config.adc_trigger6_postscaler.into());
            w.set_adc7psc(config.adc_trigger7_postscaler.into());
            w.set_adc8psc(config.adc_trigger8_postscaler.into());
            w.set_adc9psc(config.adc_trigger9_postscaler.into());
            w.set_adc10psc(config.adc_trigger10_postscaler.into());
        });

        H::regs().adc1r(0).write_value(stm32_metapac::hrtim::regs::HrtimAdc1r(
            config.adc_trigger1_sources.bits(),
        ));
        H::regs().adc2r(0).write_value(stm32_metapac::hrtim::regs::HrtimAdc2r(
            config.adc_trigger2_sources.bits(),
        ));
        H::regs().adc1r(1).write_value(stm32_metapac::hrtim::regs::HrtimAdc1r(
            config.adc_trigger3_sources.bits(),
        ));
        H::regs().adc2r(1).write_value(stm32_metapac::hrtim::regs::HrtimAdc2r(
            config.adc_trigger4_sources.bits(),
        ));

        #[cfg(not(hrtim_v1))]
        H::regs().adcer().modify(|w| {
            w.set_adc5trg(config.adc_trigger5_source.into());
            w.set_adc6trg(config.adc_trigger6_source.into());
            w.set_adc7trg(config.adc_trigger7_source.into());
            w.set_adc8trg(config.adc_trigger8_source.into());
            w.set_adc9trg(config.adc_trigger9_source.into());
            w.set_adc10trg(config.adc_trigger10_source.into());
        });

        tim
    }

    /// Calibrate the HRTIM DLL
    #[cfg(not(stm32h7))]
    pub fn calibrate(&mut self) {
        // HRTIM's DLL needs a minimum kernel clock speed to be able to lock
        {
            #[cfg(stm32f334)]
            let f_min = crate::time::Hertz(128_000_000);
            #[cfg(stm32g4)]
            let f_min = crate::time::Hertz(100_000_000);
            #[cfg(stm32g5)]
            let f_min = crate::time::Hertz(150_000_000);
            assert!(rcc::frequency::<H>() >= f_min);
        }

        let regs = H::regs();

        // Enable and and stabilize the DLL
        regs.dllcr().modify(|w| {
            w.set_cal(true);
        });

        trace!("hrtim: wait for dll calibration");
        while !regs.isr().read().dllrdy() {}

        trace!("hrtim: dll calibration complete");

        self.set_periodic_calibration();
    }

    /// Enable and set periodic calibration
    #[cfg(not(stm32h7))]
    pub fn set_periodic_calibration(&mut self) {
        let regs = H::regs();

        // Cal must be disabled before we can enable it
        regs.dllcr().modify(|w| {
            w.set_cal(false);
        });

        regs.dllcr().modify(|w| {
            w.set_calen(true);
            w.set_calrte(crate::pac::hrtim::vals::Calrte::Cycles2048);
        });
    }

    fn setup_fault(n: usize, cfg: FaultConfig) {
        let src = cfg.src as u8;
        let src_bit0 = (src & 0b01) != 0;

        #[cfg(not(hrtim_v1))]
        {
            let src_bit1 = (src & 0b10) != 0;
            H::regs().fltinr2().modify(|w| {
                w.set_fltsrc_1(n, src_bit1);
            });
        }

        match n {
            0..=3 => H::regs().fltinr1().modify(|w| {
                w.set_flte(n, true);
                w.set_fltf(n, cfg.filter.into());
                w.set_fltp(n, cfg.polarity == OutputPolarity::ActiveHigh);
                w.set_fltsrc(n, src_bit0);
                w.set_fltlck(n, cfg.lock);
            }),
            4..=5 => H::regs().fltinr2().modify(|w| {
                let n = n - 4;
                w.set_flte(n, true);
                w.set_fltf(n, cfg.filter.into());
                w.set_fltp(n, cfg.polarity == OutputPolarity::ActiveHigh);
                w.set_fltsrc(n, src_bit0);
                w.set_fltlck(n, cfg.lock);
            }),
            #[cfg(hrtim_g5)]
            6..=7 => H::regs().fltinr5().modify(|w| {
                let n = n - 6;
                w.set_flte(n, true);
                w.set_fltf(n, cfg.filter.into());
                w.set_fltp(n, cfg.polarity == OutputPolarity::ActiveHigh);
                w.set_fltsrc(n, src_bit0);
                w.set_fltlck(n, cfg.lock);
            }),
            _ => unreachable!(),
        }

        #[cfg(not(hrtim_v1))]
        match n {
            0..=3 => H::regs().fltinr3().modify(|w| {
                w.set_fltblke(n, cfg.blanking_source.is_some());
                if let Some(src) = cfg.blanking_source {
                    w.set_fltblks(n, src == FaultBlankingSource::MovingWindow);
                }
                w.set_fltrstm(n, false);
            }),
            4..FAULT_COUNT => H::regs().fltinr4().modify(|w| {
                let n = n - 4;
                w.set_fltblke(n, cfg.blanking_source.is_some());
                if let Some(src) = cfg.blanking_source {
                    w.set_fltblks(n, src == FaultBlankingSource::MovingWindow);
                }
                w.set_fltrstm(n, false);
            }),
            _ => unreachable!(),
        }
    }
}

bitflags::bitflags! {
    /// Set of faults
    ///
    /// This is used for for methods like [Common::get_fault_flags]
    /// which may indicate multiple active faults
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct Faults: u16 {
        /// Fault 1
        const FAULT1 = 1 << 0;
        /// Fault 2
        const FAULT2 = 1 << 1;
        /// Fault 3
        const FAULT3 = 1 << 2;
        /// Fault 4
        const FAULT4 = 1 << 3;
        /// Fault 5
        const FAULT5 = 1 << 4;
        /// Fault 6
        #[cfg(not(hrtim_v1))]
        const FAULT6 = 1 << 5;
        /// Fault 7
        #[cfg(hrtim_g5)]
        const FAULT7 = 1 << 6;
        /// Fault 8
        #[cfg(hrtim_g5)]
        const FAULT8 = 1 << 7;
        /// System fault
        ///
        /// Can be triggered due to a halted core etc if
        /// [Config::fault_when_halted] has been set
        const SYSFAULT = 1 << 15;
    }

    /// Set of timing units
    ///
    /// This is used for methods like [Common::start_timers]
    /// to select what set of timing units to start
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct TimerIds: u8 {
        /// Timing unit A
        const TIMA = 1 << 0;
        /// Timing unit B
        const TIMB = 1 << 1;
        /// Timing unit C
        const TIMC = 1 << 2;
        /// Timing unit D
        const TIMD = 1 << 3;
        /// Timing unit E
        const TIME = 1 << 4;
        /// Timing unit F
        #[cfg(not(hrtim_v1))]
        const TIMF = 1 << 5;

        /// Master timer
        const MASTER = 1 << 7;
    }

    /// Set of timer outputs
    ///
    /// This is used for methods like [Common::enable_outputs]
    // Matches the bits for HRTIM_OENR/HRTIM_ODISR
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct TimerOutputs: u32 {
        /// Timing unit A CH1
        const TIMA_CH1 = 1 << 0;
        /// Timing unit A CH2
        const TIMA_CH2 = 1 << 1;

        /// Timing unit B CH1
        const TIMB_CH1 = 1 << 2;
        /// Timing unit B CH2
        const TIMB_CH2 = 1 << 3;

        /// Timing unit C CH1
        const TIMC_CH1 = 1 << 4;
        /// Timing unit C CH2
        const TIMC_CH2 = 1 << 5;

        /// Timing unit D CH1
        const TIMD_CH1 = 1 << 6;
        /// Timing unit D CH2
        const TIMD_CH2 = 1 << 7;

        /// Timing unit E CH1
        const TIME_CH1 = 1 << 8;
        /// Timing unit E CH2
        const TIME_CH2 = 1 << 9;

        /// Timing unit F CH1
        #[cfg(not(hrtim_v1))]
        const TIMF_CH1 = 1 << 10;
        /// Timing unit F CH2
        #[cfg(not(hrtim_v1))]
        const TIMF_CH2 = 1 << 11;
    }
}

impl Faults {
    /// 0: Fault1
    fn from_fault_idx(idx: usize) -> Self {
        assert!(idx < FAULT_COUNT);
        Faults::from_bits_retain(1 << idx)
    }

    /// Iterator over FLT1, FLT2, ... etc but not SYSFLT
    ///
    /// Each item is a typle with a zero based index and bool for indicating if the fault is set
    pub(crate) fn numeric_faults(&self) -> impl Iterator<Item = (usize, bool)> {
        (0..FAULT_COUNT).map(|n| (n, self.contains(Faults::from_fault_idx(n))))
    }
}

impl TimerIds {
    /// 0: TIMA
    pub(crate) fn from_idx(idx: usize) -> Self {
        assert!(idx < TIMER_COUNT);
        TimerIds::from_bits_retain(1 << idx)
    }
}

/// Common token
///
/// Needed when starting/stopping timers etc
#[non_exhaustive]
pub struct Common<'d, H: Instance> {
    _p: PhantomData<&'d H>,
}

impl<'d, H: Instance> Common<'d, H> {
    /// Get active fault flags
    pub fn get_fault_flags(&self) -> Faults {
        let isr = H::regs().isr().read();

        let mut faults = Faults::empty();
        for n in 0..FAULT_COUNT {
            if isr.flt(n) {
                faults.insert(Faults::from_fault_idx(n));
            }
        }

        if isr.sysflt() {
            faults.insert(Faults::SYSFAULT);
        }

        faults
    }

    /// Clear fault flag
    ///
    /// NOTE: This does *not* re-enable the faulted outputs.
    pub fn clear_fault_flags(&self, faults_to_clear: Faults) {
        // Write only register
        H::regs().icr().write(|w| {
            for (n, should_clear) in faults_to_clear.numeric_faults() {
                w.set_flt(n, should_clear);
            }

            w.set_sysflt(faults_to_clear.contains(Faults::SYSFAULT));
        });
    }

    /// Enable fault interrupts
    pub fn enable_fault_interrupts(&mut self, faults_to_enable: Faults) {
        H::regs().ier().modify(|w| {
            for (n, should_enable) in faults_to_enable.numeric_faults() {
                if should_enable {
                    w.set_flt(n, true);
                }
            }

            if faults_to_enable.contains(Faults::SYSFAULT) {
                w.set_sysflt(true);
            }
        });
    }

    /// Disable fault interrupts
    pub fn disable_fault_interrupts(&mut self, faults_to_disable: Faults) {
        H::regs().ier().modify(|w| {
            for (n, should_disable) in faults_to_disable.numeric_faults() {
                if should_disable {
                    w.set_flt(n, false);
                }
            }

            if faults_to_disable.contains(Faults::SYSFAULT) {
                w.set_sysflt(false);
            }
        });
    }

    /// Disable update events generation temporarily on selected timers
    ///
    /// This allows to temporarily disable the transfer from preload to
    /// active registers, whatever the selected update event. This allows
    /// to modify several registers in multiple timers. The register
    /// update event takes place once on the first update event after
    /// [Self::reenable_update_events] has been called.
    pub fn disable_update_events(&mut self, timers: TimerIds) {
        H::regs().cr1().modify(|w| {
            for n in 0..TIMER_COUNT {
                if timers.contains(TimerIds::from_idx(n)) {
                    w.set_tudis(n, true);
                }
            }
            if timers.contains(TimerIds::MASTER) {
                w.set_mudis(true);
            }
        });
    }

    /// Re-enable update events generation on selected timers
    ///
    /// See [Self::disable_update_events]
    pub fn reenable_update_events(&mut self, timers: TimerIds) {
        H::regs().cr1().modify(|w| {
            for n in 0..TIMER_COUNT {
                if timers.contains(TimerIds::from_idx(n)) {
                    w.set_tudis(n, false);
                }
            }
            if timers.contains(TimerIds::MASTER) {
                w.set_mudis(false);
            }
        });
    }

    /// Force transfer from preload registers to active registers *now* on selected timers
    pub fn force_update_event(&mut self, timers: TimerIds) {
        H::regs().cr2().modify(|w| {
            for n in 0..TIMER_COUNT {
                if timers.contains(TimerIds::from_idx(n)) {
                    w.set_tswu(n, true)
                }
            }
            if timers.contains(TimerIds::MASTER) {
                w.set_mswu(true);
            }
        });
    }

    /// Start multiple timers at the exact same time
    ///
    /// NOTE: the timers prescalers can not be changed once they have been started
    pub fn start_timers(&mut self, timers: TimerIds) {
        H::regs().mcr().modify(|w| {
            for n in 0..TIMER_COUNT {
                if timers.contains(TimerIds::from_idx(n)) {
                    w.set_tcen(n, true);
                }
            }
            if timers.contains(TimerIds::MASTER) {
                w.set_mcen(true);
            }
        });
    }

    /// Stop multiple timers at the exact same time
    pub fn stop_timers(&mut self, timers: TimerIds) {
        H::regs().mcr().modify(|w| {
            for n in 0..TIMER_COUNT {
                if timers.contains(TimerIds::from_idx(n)) {
                    w.set_tcen(n, false);
                }
            }
            if timers.contains(TimerIds::MASTER) {
                w.set_mcen(false);
            }
        });
    }

    /// Enable multiple timer outputs at the exact same time
    pub fn enable_outputs(&self, outputs: TimerOutputs) {
        H::regs().oenr().write_value(HrtimOenr(outputs.bits()));
    }

    /// Disable multiple timer outputs at the exact same time
    pub fn disable_outputs(&self, outputs: TimerOutputs) {
        H::regs().odisr().write_value(HrtimOdisr(outputs.bits()));
    }

    /// Read enable/disable status of multiple timer outputs at the exact same time
    pub fn enabled_outputs(&self) -> TimerOutputs {
        TimerOutputs::from_bits_truncate(H::regs().oenr().read().0)
    }
}
