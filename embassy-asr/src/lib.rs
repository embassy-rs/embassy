#![no_std]
// The generated interrupt type-level trait has an unsafe `enable` method whose
// safety contract is documented by the interrupt module rather than the trait.
#![allow(clippy::missing_safety_doc)]
#![warn(missing_docs)]

//! Embassy support for ASR microcontrollers.
//!
//! This crate provides the shared ownership, interrupt, and initialization
//! infrastructure used by ASR peripheral drivers.

#[cfg(feature = "time-driver-lptim0")]
mod time_driver;

#[cfg(feature = "asr6601")]
mod afec;
#[cfg(feature = "asr6601")]
pub mod rcc;

#[cfg_attr(feature = "asr6601", path = "chip/asr6601.rs")]
mod chip;

#[cfg(feature = "unstable-pac")]
pub use chip::pac;
#[cfg(not(feature = "unstable-pac"))]
pub(crate) use chip::pac;
pub use chip::{Peripherals, peripherals};
pub use embassy_hal_internal::Peri;

pub use crate::chip::interrupt;

/// Operating modes for peripherals.
pub mod mode {
    trait SealedMode {}

    /// Operating mode for a peripheral.
    #[allow(private_bounds)]
    pub trait Mode: SealedMode {}

    /// Blocking mode.
    #[derive(Clone, Copy, Debug)]
    pub struct Blocking;

    /// Asynchronous mode.
    #[derive(Clone, Copy, Debug)]
    pub struct Async;

    impl SealedMode for Blocking {}
    impl Mode for Blocking {}
    impl SealedMode for Async {}
    impl Mode for Async {}
}

/// Bind interrupt vectors to HAL interrupt handlers.
///
/// The generated unit struct proves at compile time that each listed
/// interrupt is bound to the requested handler or handlers.
#[macro_export]
macro_rules! bind_interrupts {
    ($(#[$attr:meta])* $vis:vis struct $name:ident {
        $(
            $(#[cfg($cond_irq:meta)])?
            $irq:ident => $(
                $(#[cfg($cond_handler:meta)])?
                $handler:ty
            ),*;
        )*
    }) => {
        #[derive(Copy, Clone)]
        $(#[$attr])*
        $vis struct $name;

        $(
            #[allow(non_snake_case)]
            #[unsafe(no_mangle)]
            $(#[cfg($cond_irq)])?
            unsafe extern "C" fn $irq() {
                unsafe {
                    $(
                        $(#[cfg($cond_handler)])?
                        <$handler as $crate::interrupt::typelevel::Handler<
                            $crate::interrupt::typelevel::$irq
                        >>::on_interrupt();
                    )*
                }
            }

            $(#[cfg($cond_irq)])?
            $crate::bind_interrupts!(@inner
                $(
                    $(#[cfg($cond_handler)])?
                    unsafe impl $crate::interrupt::typelevel::Binding<
                        $crate::interrupt::typelevel::$irq,
                        $handler
                    > for $name {}
                )*
            );
        )*
    };
    (@inner $($t:tt)*) => {
        $($t)*
    }
}

/// Global HAL configuration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config {
    /// Oscillator and core/bus clock configuration.
    #[cfg(feature = "asr6601")]
    pub rcc: rcc::Config,
    /// Priority of the LPTIM0 time-driver interrupt.
    ///
    /// The driver must not be blocked for a full 16-bit counter period
    /// (~2 seconds), otherwise an overflow can be lost. The default leaves
    /// higher priorities available for latency-sensitive application
    /// interrupts.
    #[cfg(feature = "time-driver-lptim0")]
    pub time_interrupt_priority: crate::interrupt::Priority,
}

impl Config {
    /// Create the default HAL configuration.
    pub const fn new() -> Self {
        Self {
            #[cfg(feature = "asr6601")]
            rcc: rcc::Config::new(),
            #[cfg(feature = "time-driver-lptim0")]
            time_interrupt_priority: crate::interrupt::Priority::P2,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::new()
    }
}

/// Initialize the ASR HAL.
///
/// With `time-driver-lptim0` enabled, this resets and uses LPTIM0 exclusively
/// for Embassy time. Applications must not access LPTIM0 through the raw PAC.
pub fn init(config: Config) -> Peripherals {
    let peripherals = Peripherals::take();

    #[cfg(feature = "asr6601")]
    {
        // Consume RCC into the shared clock tree. Peripheral drivers continue
        // to use crate-private RCC helpers for clock/reset gates.
        rcc::init(unsafe { peripherals.RCC.clone_unchecked() }, config.rcc)
            .expect("embassy-asr: RCC initialization failed");
    }

    #[cfg(not(feature = "asr6601"))]
    let _ = config;

    #[cfg(feature = "time-driver-lptim0")]
    crate::time_driver::init(config.time_interrupt_priority);

    unsafe {
        // The thread-mode Cortex-M executor uses WFE and must not inherit deep
        // sleep state from a bootloader.
        cortex_m::peripheral::Peripherals::steal().SCB.clear_sleepdeep();
        cortex_m::interrupt::enable();
    }

    peripherals
}
