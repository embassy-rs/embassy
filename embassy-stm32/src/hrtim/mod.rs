//! High Resolution Timer (HRTIM)

use embassy_hal_internal::PeripheralType;

mod adc_triggers;
mod bridge_converter;
mod fullbridge;
pub mod hrtim;
mod resonant_converter;
pub mod timing_unit;

use core::marker::PhantomData;

#[cfg(not(hrtim_v1))]
pub use adc_triggers::{AdcEvenEvent, AdcOddEvent};
pub use adc_triggers::{AdcEvenEvents, AdcOddEvents};
pub use bridge_converter::BridgeConverter;
use embassy_hal_internal::Peri;
pub use fullbridge::FullBridgeConverter;
pub use hrtim::{Config, Hrtim};
pub use resonant_converter::ResonantConverter;
pub use timing_unit::TimingUnit;

use crate::gpio::{AfType, Flex, OutputType, Speed};
use crate::hrtim::hrtim::TimerIds;
use crate::rcc::RccPeripheral;
use crate::timer::low_level::OutputPolarity;
use crate::timer::simple_pwm::PwmPinConfig;

/// Timing unit.
#[derive(Clone, Copy)]
pub enum TimerId {
    /// Timing unit A.
    TimA,
    /// Timing unit B.
    TimB,
    /// Timing unit C.
    TimC,
    /// Timing unit D.
    TimD,
    /// Timing unit E.
    TimE,
    #[cfg(any(hrtim_v2, hrtim_g5))]
    /// Timing unit F.
    TimF,
}

impl TimerId {
    fn index(self) -> usize {
        match self {
            TimerId::TimA => 0,
            TimerId::TimB => 1,
            TimerId::TimC => 2,
            TimerId::TimD => 3,
            TimerId::TimE => 4,
            #[cfg(any(hrtim_v2, hrtim_g5))]
            TimerId::TimF => 5,
        }
    }
}

/// Compare register.
#[derive(Clone, Copy)]
pub enum CompareRegister {
    /// Compare register 1.
    Cmp1,
    /// Compare register 2.
    Cmp2,
    /// Compare register 3.
    Cmp3,
    /// Compare register 4.
    Cmp4,
}

/// Timer channel output
#[derive(Clone, Copy)]
pub enum Output {
    /// Output 1
    One,
    /// Output 2
    Two,
}

/// Timer output trigger source
///
/// A timer output can listen to one or several of these
#[derive(Clone, Copy)]
pub enum CrossbarTriggerSource {
    /// Period event
    Period,
    /// Compare match 1
    Cmp1,
    /// Compare match 2
    Cmp2,
    /// Compare match 3
    Cmp3,
    /// Compare match 4
    Cmp4,
    /// Mater timing unit period event
    MasterPeriod,
    /// Mater timing unit compare match 1
    MasterCmp1,
    /// Mater timing unit compare match 2
    MasterCmp2,
    /// Mater timing unit compare match 3
    MasterCmp3,
    /// Mater timing unit compare match 4
    MasterCmp4,
    // TODO: Add all the outer trigger sources
}

/// Timer counter trigger source
///
/// A timer output can listen to one or several of these
#[derive(Clone, Copy)]
pub enum CounterTriggerSource {
    /// Compare match 1
    Cmp1,
    /// Compare match 2
    Cmp2,
    /// Compare match 3
    Cmp3,
    /// Compare match 4
    Cmp4,
    /// Mater timing unit period event
    MasterPeriod,
    /// Mater timing unit compare match 1
    MasterCmp1,
    /// Mater timing unit compare match 2
    MasterCmp2,
    /// Mater timing unit compare match 3
    MasterCmp3,
    /// Mater timing unit compare match 4
    MasterCmp4,
    // TODO: Add all the outer trigger sources
}

/// Burst Controller marker type.
pub enum BurstController {}

/// Master marker type.
#[derive(Copy, Clone)]
pub struct Master;

impl From<Master> for TimerIds {
    fn from(_value: Master) -> Self {
        TimerIds::MASTER
    }
}

/// Counter kind: Master timer vs timing units
///
/// Selects which methods [TimingUnit] has
#[allow(private_bounds)]
pub trait CounterKind: SealedCounterKind {}
impl CounterKind for Master {}
impl CounterKind for TimerId {}

trait SealedCounterKind: Copy + Into<TimerIds> {
    /// Get counter id to identify the counter
    fn counter(self) -> CounterId;
    /// Hook to run on drop
    fn on_drop<H: Instance>(self);
}

impl SealedCounterKind for TimerId {
    fn counter(self) -> CounterId {
        CounterId::Unit(self)
    }
    fn on_drop<H: Instance>(self) {
        H::regs().odisr().write(|w| {
            w.set_t1odis(self.index(), true);
            w.set_t2odis(self.index(), true);
        });
    }
}

impl SealedCounterKind for Master {
    fn counter(self) -> CounterId {
        CounterId::Master
    }
    fn on_drop<H: Instance>(self) {}
}

/// Timing unit or master timer
#[derive(Copy, Clone)]
pub(crate) enum CounterId {
    /// The counter is a master timer
    Master,
    /// The counter is a timing unit
    Unit(TimerId),
}

impl CounterId {
    /// Get access to registers common to Master and the other timing units
    ///
    /// This works since both master timer and the other timing units have
    /// the common registers at the same offsets
    fn regs<H: Instance>(self) -> stm32_metapac::hrtim::HrtimCore {
        let ptr = match self {
            CounterId::Master => H::regs().as_ptr(), // Master timer is at the start of the HRTIM block
            CounterId::Unit(t) => H::regs().tim(t.index()).as_ptr(),
        };
        unsafe { stm32_metapac::hrtim::HrtimCore::from_ptr(ptr) }
    }
}

/// Timing unit A marker type.
pub enum TimA {}
/// Timing unit B marker type.
pub enum TimB {}
/// Timing unit C marker type.
pub enum TimC {}
/// Timing unit D marker type.
pub enum TimD {}
/// Timing unit E marker type.
pub enum TimE {}

#[cfg(any(hrtim_v2, hrtim_g5))]
/// Timing unit F marker type.
pub enum TimF {}

/// Sub timer token
///
/// You get this from [Hrtim], use it with [TimingUnit::new]
pub struct SubTimer<'d, H, T> {
    _p: PhantomData<&'d (H, T)>,
}

/// Timer unit trait.
#[allow(private_bounds)]
pub trait TimingUnitInstance: SealedTimingUnitInstance {
    /// The runtime index.
    const INDEX: TimerId;
}

trait SealedTimingUnitInstance {}

impl TimingUnitInstance for TimA {
    const INDEX: TimerId = TimerId::TimA;
}

impl TimingUnitInstance for TimB {
    const INDEX: TimerId = TimerId::TimB;
}

impl TimingUnitInstance for TimC {
    const INDEX: TimerId = TimerId::TimC;
}

impl TimingUnitInstance for TimD {
    const INDEX: TimerId = TimerId::TimD;
}

impl TimingUnitInstance for TimE {
    const INDEX: TimerId = TimerId::TimE;
}

#[cfg(any(hrtim_v2, hrtim_g5))]
impl TimingUnitInstance for TimF {
    const INDEX: TimerId = TimerId::TimF;
}

impl SealedTimingUnitInstance for TimA {}
impl SealedTimingUnitInstance for TimB {}
impl SealedTimingUnitInstance for TimC {}
impl SealedTimingUnitInstance for TimD {}
impl SealedTimingUnitInstance for TimE {}
#[cfg(any(hrtim_v2, hrtim_g5))]
impl SealedTimingUnitInstance for TimF {}

/// HRTIM pin1 wrapper.
///
/// This wraps a pin for timer output 1 to make it usable with a HRTIM timing unit
pub struct HrPin1<'d, H, T, #[cfg(afio)] A> {
    #[allow(unused)]
    pub(crate) pin: Flex<'d>,
    pub(crate) af_num: u8,
    pub(crate) pin_config: PwmPinConfig,
    phantom: PhantomData<if_afio!((H, T, A))>,
}

impl<'d, H: Instance, T: TimingUnitInstance, #[cfg(afio)] A> if_afio!(HrPin1<'d, H, T, A>) {
    /// Create a new PWM pin instance.
    pub fn new(pin: Peri<'d, if_afio!(impl Out1Pin<H, T, A>)>, output_type: OutputType) -> Self {
        Self::new_with_config(
            pin,
            PwmPinConfig {
                output_type,
                speed: Speed::Medium,
                pull: crate::gpio::Pull::None,
            },
        )
    }

    /// Create a new PWM pin instance with a specific configuration.
    pub fn new_with_config(pin: Peri<'d, if_afio!(impl Out1Pin<H, T, A>)>, pin_config: PwmPinConfig) -> Self {
        let af_num = pin.af_num();
        let pin: Flex = Flex::new(pin);
        Self {
            pin,
            af_num,
            pin_config,
            phantom: PhantomData,
        }
    }

    /// Connect to hrtim peripheral
    ///
    /// Dont call this until the HRTIM timing unit is ready,
    /// Idle states etc should be setup before calling this to prevent glitches on the pins.
    pub(crate) fn connect(self) -> Flex<'d> {
        connect(self.pin, self.pin_config, self.af_num)
    }
}

/// HRTIM pin2 wrapper.
///
/// This wraps a pin for timer output 2 to make it usable with a HRTIM timing unit
pub struct HrPin2<'d, H, T, #[cfg(afio)] A> {
    #[allow(unused)]
    pub(crate) pin: Flex<'d>,
    pub(crate) af_num: u8,
    pub(crate) pin_config: PwmPinConfig,
    phantom: PhantomData<if_afio!((H, T, A))>,
}

impl<'d, H: Instance, T: TimingUnitInstance, #[cfg(afio)] A> if_afio!(HrPin2<'d, H, T, A>) {
    /// Create a new PWM pin instance.
    pub fn new(pin: Peri<'d, if_afio!(impl Out2Pin<H, T, A>)>, output_type: OutputType) -> Self {
        Self::new_with_config(
            pin,
            PwmPinConfig {
                output_type,
                speed: Speed::Medium,
                pull: crate::gpio::Pull::None,
            },
        )
    }

    /// Create a new PWM pin instance with a specific configuration.
    pub fn new_with_config(pin: Peri<'d, if_afio!(impl Out2Pin<H, T, A>)>, pin_config: PwmPinConfig) -> Self {
        let af_num = pin.af_num();
        let pin: Flex = Flex::new(pin);
        Self {
            pin,
            af_num,
            pin_config,
            phantom: PhantomData,
        }
    }

    /// Connect to hrtim peripheral
    ///
    /// Dont call this until the HRTIM timing unit is ready,
    /// Idle states etc should be setup before calling this to prevent glitches on the pins.
    pub(crate) fn connect(self) -> Flex<'d> {
        connect(self.pin, self.pin_config, self.af_num)
    }
}

fn connect(mut pin: Flex, pin_config: PwmPinConfig, af_num: u8) -> Flex {
    #[cfg(gpio_v1)]
    let af_type = AfType::output(pin_config.output_type, pin_config.speed);
    #[cfg(gpio_v2)]
    let af_type = AfType::output_pull(pin_config.output_type, pin_config.speed, pin_config.pull);
    pin.set_as_af_unchecked(af_num, af_type);
    pin
}

pin_trait!(Out1Pin, Instance, TimingUnitInstance, @A);
pin_trait!(Out2Pin, Instance, TimingUnitInstance, @A);

impl From<OutputPolarity> for stm32_metapac::hrtim::vals::Pol {
    fn from(value: OutputPolarity) -> Self {
        match value {
            OutputPolarity::ActiveHigh => stm32_metapac::hrtim::vals::Pol::ActiveHigh,
            OutputPolarity::ActiveLow => stm32_metapac::hrtim::vals::Pol::ActiveLow,
        }
    }
}

/// Output state after a fault
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FaultPolarity {
    /// No action: the output is not affected by the fault input and stays in run mode
    NoAction,
    /// The output is set to its active level
    SetActive,
    /// The output is set to its inactive level
    SetInactive,
    /// The output put into high impedance mode
    SetHighZ,
}

impl From<FaultPolarity> for stm32_metapac::hrtim::vals::Fault {
    fn from(value: FaultPolarity) -> Self {
        match value {
            FaultPolarity::NoAction => stm32_metapac::hrtim::vals::Fault::Disabled,
            FaultPolarity::SetActive => stm32_metapac::hrtim::vals::Fault::SetActive,
            FaultPolarity::SetInactive => stm32_metapac::hrtim::vals::Fault::SetInactive,
            FaultPolarity::SetHighZ => stm32_metapac::hrtim::vals::Fault::SetHighZ,
        }
    }
}

/// Prescaler
#[repr(u8)]
#[derive(Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Prescaler {
    /// Prescaler ratio 1
    #[cfg(not(stm32h7))]
    Div1 = 1,
    /// Prescaler ratio 2
    #[cfg(not(stm32h7))]
    Div2 = 2,
    /// Prescaler ratio 4
    #[cfg(not(stm32h7))]
    Div4 = 4,
    /// Prescaler ratio 8
    #[cfg(not(stm32h7))]
    Div8 = 8,
    /// Prescaler ratio 16
    #[cfg(not(stm32h7))]
    Div16 = 16,
    /// Prescaler ratio 32
    ///
    /// NOTE: For H7, RM0433 calls this /1
    Div32 = 32,
    /// Prescaler ratio 64
    ///
    /// NOTE: For H7, RM0433 calls this /2
    Div64 = 64,
    /// Prescaler ratio 128
    ///
    /// NOTE: For H7, RM0433 calls this /4
    Div128 = 128,
}

impl From<Prescaler> for u8 {
    fn from(val: Prescaler) -> Self {
        match val {
            #[cfg(not(stm32h7))]
            Prescaler::Div1 => 0b000,
            #[cfg(not(stm32h7))]
            Prescaler::Div2 => 0b001,
            #[cfg(not(stm32h7))]
            Prescaler::Div4 => 0b010,
            #[cfg(not(stm32h7))]
            Prescaler::Div8 => 0b011,
            #[cfg(not(stm32h7))]
            Prescaler::Div16 => 0b100,
            Prescaler::Div32 => 0b101,
            Prescaler::Div64 => 0b110,
            Prescaler::Div128 => 0b111,
        }
    }
}

impl From<u8> for Prescaler {
    fn from(val: u8) -> Self {
        match val {
            #[cfg(not(stm32h7))]
            0b000 => Prescaler::Div1,
            #[cfg(not(stm32h7))]
            0b001 => Prescaler::Div2,
            #[cfg(not(stm32h7))]
            0b010 => Prescaler::Div4,
            #[cfg(not(stm32h7))]
            0b011 => Prescaler::Div8,
            #[cfg(not(stm32h7))]
            0b100 => Prescaler::Div16,
            0b101 => Prescaler::Div32,
            0b110 => Prescaler::Div64,
            0b111 => Prescaler::Div128,
            _ => unreachable!(),
        }
    }
}

impl Prescaler {
    /// Computer the minimum prescaler for high resolution
    #[cfg(not(stm32h7))]
    pub fn compute_min_high_res(val: u32) -> Self {
        *[
            Prescaler::Div1,
            Prescaler::Div2,
            Prescaler::Div4,
            Prescaler::Div8,
            Prescaler::Div16,
            Prescaler::Div32,
            Prescaler::Div64,
            Prescaler::Div128,
        ]
        .iter()
        .find(|psc| **psc as u32 >= val)
        .unwrap()
    }

    /// Compute the minimum prescaler for low resolution
    pub fn compute_min_low_res(val: u32) -> Self {
        *[Prescaler::Div32, Prescaler::Div64, Prescaler::Div128]
            .iter()
            .find(|psc| **psc as u32 >= val)
            .unwrap()
    }
}

pub(crate) trait SealedInstance: RccPeripheral {
    fn regs() -> crate::pac::hrtim::Hrtim;
}

/// HRTIM instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + 'static {}

foreach_interrupt! {
    ($inst:ident, hrtim, HRTIM, MASTER, $irq:ident) => {
        impl SealedInstance for crate::peripherals::$inst {
            fn regs() -> crate::pac::hrtim::Hrtim {
                crate::pac::$inst
            }
        }

        impl Instance for crate::peripherals::$inst {

        }
    };
}
