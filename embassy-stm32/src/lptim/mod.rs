//! Low-power timer (LPTIM)

pub mod pwm;
pub mod timer;

use crate::rcc::RccPeripheral;

/// Timer channel.
#[cfg(any(lptim_v2a, lptim_v2b))]
mod channel;
#[cfg(any(lptim_v2a, lptim_v2b))]
pub use channel::Channel;
use embassy_hal_internal::PeripheralType;

use crate::interrupt;

pin_trait!(OutputPin, BasicInstance);
pin_trait!(Channel1Pin, BasicInstance);
pin_trait!(Channel2Pin, BasicInstance);
#[cfg(lptim_triggers)]
trigger_mod!(lptim);

pub(crate) trait SealedInstance: RccPeripheral {
    fn regs() -> crate::pac::lptim::Lptim;
}

pub(crate) trait SealedBasicInstance: RccPeripheral {
    type GlobalInterrupt: interrupt::typelevel::Interrupt;
}

/// LPTIM basic instance trait.
#[allow(private_bounds)]
pub trait BasicInstance: PeripheralType + SealedBasicInstance + 'static {}

/// LPTIM instance trait.
#[allow(private_bounds)]
pub trait Instance: BasicInstance + SealedInstance + 'static {
    /// Sources that can start the timer.
    type ExternalTrigger: Into<u8>;
}

foreach_interrupt! {
    ($inst:ident, lptim, LPTIM, GLOBAL, $irq:ident) => {
        impl SealedInstance for crate::peripherals::$inst {
            fn regs() -> crate::pac::lptim::Lptim {
                crate::pac::$inst
            }
        }
        impl SealedBasicInstance for crate::peripherals::$inst {
            type GlobalInterrupt = crate::interrupt::typelevel::$irq;
        }
        impl BasicInstance for crate::peripherals::$inst {}
        impl Instance for crate::peripherals::$inst {
            type ExternalTrigger = crate::_generated::peripheral_triggers::$inst::EXT_TRG;
        }
    };
    ($inst:ident, lptim, LPTIM_BASIC, GLOBAL, $irq:ident) => {
        impl SealedBasicInstance for crate::peripherals::$inst {
            type GlobalInterrupt = crate::interrupt::typelevel::$irq;
        }
        impl BasicInstance for crate::peripherals::$inst {}
    };
}
