use embassy_hal_internal::PeripheralType;

use crate::Peri;
use crate::gpio::{AfType, Flex, OutputType, Speed};
#[cfg(not(stm32c5))]
use crate::pac::RCC;
#[cfg(any(
    rcc_c5,
    rcc_f2,
    rcc_f410,
    rcc_f4_f407,
    rcc_f4_f429,
    rcc_f4_f446,
    rcc_f4_f413,
    rcc_f7,
    rcc_g5,
    rcc_h50,
    rcc_h5,
    rcc_h54,
    rcc_h5_ef,
    rcc_h7ab,
    rcc_h7rm0433,
    rcc_h7rm0468,
    rcc_h7,
    rcc_h7rs,
    rcc_n6
))]
pub use crate::pac::rcc::vals::Mco1sel as Mco1Source;
#[cfg(any(
    rcc_c5,
    rcc_f2,
    rcc_f410,
    rcc_f4_f407,
    rcc_f4_f429,
    rcc_f4_f446,
    rcc_f4_f413,
    rcc_f7,
    rcc_g5,
    rcc_h50,
    rcc_h5,
    rcc_h54,
    rcc_h5_ef,
    rcc_h7ab,
    rcc_h7rm0433,
    rcc_h7rm0468,
    rcc_h7,
    rcc_h7rs,
    rcc_n6,
))]
pub use crate::pac::rcc::vals::Mco2sel as Mco2Source;
#[cfg(not(any(stm32f1, rcc_f0v1, rcc_f3v1, rcc_f37)))]
pub use crate::pac::rcc::vals::Mcopre as McoPrescaler;
#[cfg(not(any(
    rcc_c5,
    rcc_f2,
    rcc_f410,
    rcc_f4_f407,
    rcc_f4_f429,
    rcc_f4_f446,
    rcc_f4_f413,
    rcc_f7,
    rcc_g5,
    rcc_h50,
    rcc_h5,
    rcc_h54,
    rcc_h5_ef,
    rcc_h7ab,
    rcc_h7rm0433,
    rcc_h7rm0468,
    rcc_h7,
    rcc_h7rs,
    rcc_n6
)))]
pub use crate::pac::rcc::vals::Mcosel as McoSource;
#[cfg(not(stm32c5))]
use crate::peripherals;

#[cfg(any(stm32f1, rcc_f0v1, rcc_f3v1, rcc_f37))]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub enum McoPrescaler {
    Div1,
}

pub(crate) trait SealedMcoInstance {}

#[allow(private_bounds)]
pub trait McoInstance: PeripheralType + SealedMcoInstance + 'static {
    type Source;

    #[doc(hidden)]
    unsafe fn _apply_clock_settings(source: Self::Source, prescaler: super::McoPrescaler);
}

pin_trait!(McoPin, McoInstance);

#[cfg(not(stm32c5))]
macro_rules! impl_peri {
    ($peri:ident, $source:ident, $set_source:ident, $set_prescaler:ident) => {
        impl SealedMcoInstance for peripherals::$peri {}
        impl McoInstance for peripherals::$peri {
            type Source = $source;

            unsafe fn _apply_clock_settings(source: Self::Source, _prescaler: McoPrescaler) {
                #[cfg(not(any(stm32u3, stm32u5, stm32wba, stm32n6, stm32g5)))]
                let r = RCC.cfgr();
                #[cfg(any(stm32u3, stm32u5, stm32wba, stm32g5))]
                let r = RCC.cfgr1();
                #[cfg(any(stm32n6))]
                let r = RCC.ccipr5();

                r.modify(|w| {
                    w.$set_source(source);
                    #[cfg(not(any(stm32f1, rcc_f0v1, rcc_f3v1, rcc_f37)))]
                    w.$set_prescaler(_prescaler);
                });
            }
        }
    };
}

#[cfg(rcc_u3)]
pub use self::McoSource as Mco2Source;
#[cfg(any(rcc_c0, rcc_c0v2, rcc_g0x0, rcc_g0x1, rcc_u0))]
#[allow(unused_imports)]
use self::{McoSource as Mco1Source, McoSource as Mco2Source};

#[cfg(mco)]
impl_peri!(MCO, McoSource, set_mcosel, set_mcopre);
#[cfg(all(mco1, not(stm32c5)))]
impl_peri!(MCO1, Mco1Source, set_mco1sel, set_mco1pre);
#[cfg(all(mco2, not(stm32c5)))]
impl_peri!(MCO2, Mco2Source, set_mco2sel, set_mco2pre);

pub struct Mco<'d, T: McoInstance> {
    _peri: Peri<'d, T>,
    _pin: Flex<'d>,
}

impl<'d, T: McoInstance> Mco<'d, T> {
    /// Create a new MCO instance.
    pub fn new(peri: Peri<'d, T>, pin: Peri<'d, impl McoPin<T>>, source: T::Source, config: McoConfig) -> Self {
        critical_section::with(|_| unsafe {
            T::_apply_clock_settings(source, config.prescaler);
        });

        Self {
            _peri: peri,
            _pin: new_pin!(pin, AfType::output(OutputType::PushPull, config.speed)).unwrap(),
        }
    }
}

#[non_exhaustive]
pub struct McoConfig {
    /// Master Clock Out prescaler
    pub prescaler: McoPrescaler,
    /// IO Drive Strength
    pub speed: Speed,
}

impl Default for McoConfig {
    fn default() -> Self {
        Self {
            prescaler: McoPrescaler::Div1,
            speed: Speed::VeryHigh,
        }
    }
}
