//! Analog Comparator (COMP)
//!
//! This driver supports chips with the comp_u5 peripheral version
//! (STM32WBA and STM32U5 series), comp_v1 (STM32G0 series), comp_v2
//! (STM32G4 series), comp_u0 (STM32U0 series) and comp_g5 (STM32G5 series)
#![macro_use]

use core::future::poll_fn;
use core::marker::PhantomData;
use core::task::Poll;

use embassy_hal_internal::PeripheralType;
use embassy_sync::waitqueue::AtomicWaker;
use stm32_metapac::comp::vals;

use crate::gpio::{AfType, Flex, OutputType, Speed};
use crate::interrupt::typelevel::{Binding, Interrupt};
use crate::mode::{Async, Blocking, Mode};
use crate::rcc::RccInfo;
use crate::{Peri, interrupt};

/// Power mode for the comparator.
#[cfg(not(comp_g5))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PowerMode {
    /// High speed / full power.
    HighSpeed,
    /// Medium speed / medium power.
    MediumSpeed,
    /// Ultra-low power / very low speed.
    #[cfg(any(comp_u5, comp_v2))]
    UltraLowPower,
}

/// Hysteresis level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[cfg(any(comp_u5, comp_v1, comp_u0))]
pub enum Hysteresis {
    /// No hysteresis.
    None,
    /// Low hysteresis.
    Low,
    /// Medium hysteresis.
    Medium,
    /// High hysteresis.
    High,
}

/// Hysteresis level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[cfg(any(comp_v2, comp_g5))]
pub enum Hysteresis {
    /// No hysteresis.
    None,
    /// 10mV hysteresis.
    Hyst10M,
    /// 20mV hysteresis.
    Hyst20M,
    /// 30mV hysteresis.
    Hyst30M,
    /// 40mV hysteresis.
    Hyst40M,
    /// 50mV hysteresis.
    Hyst50M,

    /// 60mV hysteresis.
    #[cfg(comp_v2)]
    Hyst60M,
    /// 70mV hysteresis.
    #[cfg(comp_v2)]
    Hyst70M,

    /// 73mV hysteresis.
    #[cfg(comp_g5)]
    Hyst73M,
    /// 95mV hysteresis.
    #[cfg(comp_g5)]
    Hyst95M,
}

/// Output polarity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum OutputPolarity {
    /// Output is not inverted.
    NotInverted,
    /// Output is inverted.
    Inverted,
}

/// Inverting input selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum InvertingInput {
    /// 1/4 of VrefInt.
    OneQuarterVref,
    /// 1/2 of VrefInt.
    HalfVref,
    /// 3/4 of VrefInt.
    ThreeQuarterVref,
    /// VrefInt.
    Vref,
    /// DAC channel 1 output.
    Dac1,
    /// DAC channel 2 output.
    #[cfg(any(comp_u5, comp_v2, comp_g5))]
    Dac2,
    /// DAC channel 3 output.
    #[cfg(comp_g5)]
    Dac3,
    /// External IO pin (INM1).
    InputPin,
    /// External IO pin (INM2).
    #[cfg(any(comp_v1, comp_v2, comp_u0, comp_g5))]
    InputPin2,
    /// Extern IO pin (INM3).
    #[cfg(any(comp_v1, comp_u0))]
    InputPin3,
    /// Extern IO pin (INM4).
    #[cfg(comp_u0)]
    InputPin4,
    /// Extern IO pin (INM5).
    #[cfg(comp_u0)]
    InputPin5,
    /// INM of the paired comparator
    #[cfg(comp_g5)]
    OtherInm,
}

/// Blanking source selection.
///
/// Blanking allows masking the comparator output during specific timer events
/// to avoid false triggering during switching noise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BlankingSource {
    /// No blanking.
    #[default]
    None,
    /// Timer blanking source 1 (check datasheet for specific timer mapping).
    Blank1,
    /// Timer blanking source 2 (check datasheet for specific timer mapping).
    Blank2,
    /// Timer blanking source 3 (check datasheet for specific timer mapping).
    Blank3,
    /// Timer blanking source 4 (check datasheet for specific timer mapping).
    #[cfg(any(comp_v1, comp_v2, comp_u0, comp_g5))]
    Blank4,
    /// Timer blanking source 5 (check datasheet for specific timer mapping).
    #[cfg(any(comp_v1, comp_v2, comp_u0, comp_g5))]
    Blank5,
    /// Timer blanking source 6 (check datasheet for specific timer mapping).
    #[cfg(any(comp_v2, comp_g5))]
    Blank6,
    /// Timer blanking source 7 (check datasheet for specific timer mapping).
    #[cfg(any(comp_v2, comp_g5))]
    Blank7,
    /// Timer blanking source 8 (check datasheet for specific timer mapping).
    #[cfg(comp_g5)]
    Blank8,
    /// Timer blanking source 9 (check datasheet for specific timer mapping).
    #[cfg(comp_g5)]
    Blank9,
    /// Timer blanking source 10 (check datasheet for specific timer mapping).
    #[cfg(comp_g5)]
    Blank10,
    /// Timer blanking source 11 (check datasheet for specific timer mapping).
    #[cfg(comp_g5)]
    Blank11,
    /// Timer blanking source 12 (check datasheet for specific timer mapping).
    #[cfg(comp_g5)]
    Blank12,
    // Blank13 is reserved on all G5's COMPs
    /// Timer blanking source 14 (check datasheet for specific timer mapping).
    #[cfg(comp_g5)]
    Blank14,
    /// Timer blanking source 15 (check datasheet for specific timer mapping).
    #[cfg(comp_g5)]
    Blank15,
}

impl From<BlankingSource> for vals::Blanking {
    fn from(value: BlankingSource) -> Self {
        match value {
            BlankingSource::None => vals::Blanking::NoBlanking,
            BlankingSource::Blank1 => vals::Blanking::Blank1,
            BlankingSource::Blank2 => vals::Blanking::Blank2,
            BlankingSource::Blank3 => vals::Blanking::Blank3,
            #[cfg(any(comp_v1, comp_v2, comp_u0, comp_g5))]
            BlankingSource::Blank4 => vals::Blanking::Blank4,
            #[cfg(any(comp_v1, comp_v2, comp_u0, comp_g5))]
            BlankingSource::Blank5 => vals::Blanking::Blank5,
            #[cfg(any(comp_v2, comp_g5))]
            BlankingSource::Blank6 => vals::Blanking::Blank6,
            #[cfg(any(comp_v2, comp_g5))]
            BlankingSource::Blank7 => vals::Blanking::Blank7,
            #[cfg(comp_g5)]
            BlankingSource::Blank8 => vals::Blanking::Blank8,
            #[cfg(comp_g5)]
            BlankingSource::Blank9 => vals::Blanking::Blank9,
            #[cfg(comp_g5)]
            BlankingSource::Blank10 => vals::Blanking::Blank10,
            #[cfg(comp_g5)]
            BlankingSource::Blank11 => vals::Blanking::Blank11,
            #[cfg(comp_g5)]
            BlankingSource::Blank12 => vals::Blanking::Blank12,
            #[cfg(comp_g5)]
            BlankingSource::Blank14 => vals::Blanking::Blank14,
            #[cfg(comp_g5)]
            BlankingSource::Blank15 => vals::Blanking::Blank15,
        }
    }
}

/// Window mode configuration.
///
/// Window mode allows two comparators to work together to detect if a signal
/// is within a voltage window defined by the two comparators' thresholds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WindowMode {
    /// Window mode disabled. Each comparator works independently.
    #[default]
    Disabled,
    /// Window mode enabled. This comparator uses the non-inverting input
    /// from the other comparator in the pair (COMP1/COMP2).
    Enabled,
}

/// Window output mode for window comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WindowOutput {
    /// Output is the comparator's own value.
    #[default]
    OwnValue,
    /// Output is XOR of both comparators in the pair (for window detection).
    XorValue,
}

/// Configuration for the comparator.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config {
    /// Power mode.
    #[cfg(not(comp_g5))]
    pub power_mode: PowerMode,
    /// Hysteresis level.
    pub hysteresis: Hysteresis,
    /// Output polarity.
    pub output_polarity: OutputPolarity,
    /// Inverting input selection.
    pub inverting_input: InvertingInput,
    /// Blanking source selection.
    pub blanking_source: BlankingSource,
    /// Window mode configuration.
    pub window_mode: WindowMode,
    /// Window output mode.
    pub window_output: WindowOutput,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            #[cfg(not(comp_g5))]
            power_mode: PowerMode::HighSpeed,
            hysteresis: Hysteresis::None,
            output_polarity: OutputPolarity::NotInverted,
            inverting_input: InvertingInput::HalfVref,
            blanking_source: BlankingSource::None,
            window_mode: WindowMode::Disabled,
            window_output: WindowOutput::OwnValue,
        }
    }
}

/// Comparator state for async operations.
pub struct State {
    waker: AtomicWaker,
}

impl State {
    /// Create a new state.
    pub const fn new() -> Self {
        Self {
            waker: AtomicWaker::new(),
        }
    }
}

/// Interrupt handler for COMP.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        // The COMP interrupt is triggered on output transition.
        // We disable the EXTI interrupt and wake the waker.
        // The async code will re-enable the interrupt when needed.
        T::disable_exti_interrupt();
        T::state().waker.wake();
        T::clear_exti_pending();
    }
}

/// Comparator driver.
pub struct Comp<'d, T: Instance, M: Mode> {
    _peri: Peri<'d, T>,
    _output: Option<Flex<'d>>,
    _phantom: PhantomData<M>,
}

impl<'d, T: Instance> Comp<'d, T, Async> {
    /// Create a new comparator driver.
    ///
    /// The comparator is configured but not enabled. Use [`enable`](Self::enable) to enable it.
    ///
    /// The non-inverting input is connected to the provided pin. The inverting input
    /// is configured via the `config.inverting_input` parameter.
    pub fn new(
        peri: Peri<'d, T>,
        inp: Peri<'_, impl NonInvertingPin<T>>,
        _irq: impl Binding<T::Interrupt, InterruptHandler<T>>,
        config: Config,
    ) -> Self {
        T::info().rcc.enable_and_reset();
        inp.pin_number().set_as_analog();

        Self::configure(inp.channel(), config);

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        Self {
            _peri: peri,
            _output: None,
            _phantom: PhantomData::default(),
        }
    }

    /// Create a new comparator driver.
    ///
    /// The comparator is configured but not enabled. Use [`enable`](Self::enable) to enable it.
    ///
    /// The non-inverting input is connected to the provided pin. The inverting input
    /// is configured via the `config.inverting_input` parameter.
    pub fn new_with_output(
        peri: Peri<'d, T>,
        inp: Peri<'_, impl NonInvertingPin<T>>,
        out: Peri<'d, impl OutputPin<T>>,
        _irq: impl Binding<T::Interrupt, InterruptHandler<T>>,
        config: Config,
    ) -> Self {
        T::info().rcc.enable_and_reset();
        inp.pin_number().set_as_analog();

        Self::configure(inp.channel(), config);

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        Self {
            _peri: peri,
            _output: new_pin!(out, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            _phantom: PhantomData::default(),
        }
    }

    /// Create a new comparator driver with an external inverting input pin.
    ///
    /// The comparator is configured but not enabled. Use [`enable`](Self::enable) to enable it.
    ///
    /// Both non-inverting and inverting inputs are connected to the provided pins.
    /// The `config.inverting_input` parameter is ignored; the pin determines the input.
    pub fn new_with_input_minus_pin(
        peri: Peri<'d, T>,
        inp: Peri<'_, impl NonInvertingPin<T>>,
        inm: Peri<'_, impl InvertingPin<T>>,
        _irq: impl Binding<T::Interrupt, InterruptHandler<T>>,
        config: Config,
    ) -> Self {
        T::info().rcc.enable_and_reset();
        inp.pin_number().set_as_analog();
        inm.pin_number().set_as_analog();

        // Configure with the pin's channel
        Self::configure_with_input_minus_pin(inp.channel(), inm.channel(), config);

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        Self {
            _peri: peri,
            _output: None,
            _phantom: PhantomData::default(),
        }
    }

    /// Create a new comparator driver with an external inverting input pin.
    ///
    /// The comparator is configured but not enabled. Use [`enable`](Self::enable) to enable it.
    ///
    /// Both non-inverting and inverting inputs are connected to the provided pins.
    /// The `config.inverting_input` parameter is ignored; the pin determines the input.
    pub fn new_with_input_minus_pin_and_output(
        peri: Peri<'d, T>,
        inp: Peri<'_, impl NonInvertingPin<T>>,
        inm: Peri<'_, impl InvertingPin<T>>,
        out: Peri<'d, impl OutputPin<T>>,
        _irq: impl Binding<T::Interrupt, InterruptHandler<T>>,
        config: Config,
    ) -> Self {
        T::info().rcc.enable_and_reset();
        inp.pin_number().set_as_analog();
        inm.pin_number().set_as_analog();

        // Configure with the pin's channel
        Self::configure_with_input_minus_pin(inp.channel(), inm.channel(), config);

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        Self {
            _peri: peri,
            _output: new_pin!(out, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            _phantom: PhantomData::default(),
        }
    }

    /// Wait for the comparator output to go high.
    ///
    /// This method enables the comparator if it's not already enabled,
    /// then waits asynchronously for the output to transition high.
    /// If the output is already high, it returns immediately.
    pub async fn wait_for_high(&mut self) {
        self.enable();

        if self.output_level() {
            return;
        }

        self.wait_for_rising_edge().await;
    }

    /// Wait for the comparator output to go low.
    ///
    /// This method enables the comparator if it's not already enabled,
    /// then waits asynchronously for the output to transition low.
    /// If the output is already low, it returns immediately.
    pub async fn wait_for_low(&mut self) {
        self.enable();

        if !self.output_level() {
            return;
        }

        self.wait_for_falling_edge().await;
    }

    /// Wait for a rising edge on the comparator output.
    ///
    /// This method waits asynchronously for the output to transition from low to high.
    pub async fn wait_for_rising_edge(&mut self) {
        self.enable();

        // Configure EXTI for rising edge
        T::configure_exti(true, false);

        poll_fn(|cx| {
            T::state().waker.register(cx.waker());

            // Check if interrupt already fired (IMR was cleared by handler)
            if !T::is_exti_interrupt_enabled() {
                return Poll::Ready(());
            }

            Poll::Pending
        })
        .await;
    }

    /// Wait for a falling edge on the comparator output.
    ///
    /// This method waits asynchronously for the output to transition from high to low.
    pub async fn wait_for_falling_edge(&mut self) {
        self.enable();

        // Configure EXTI for falling edge
        T::configure_exti(false, true);

        poll_fn(|cx| {
            T::state().waker.register(cx.waker());

            // Check if interrupt already fired (IMR was cleared by handler)
            if !T::is_exti_interrupt_enabled() {
                return Poll::Ready(());
            }

            Poll::Pending
        })
        .await;
    }

    /// Wait for any edge (rising or falling) on the comparator output.
    ///
    /// This method waits asynchronously for any output transition.
    pub async fn wait_for_any_edge(&mut self) {
        self.enable();

        // Configure EXTI for both edges
        T::configure_exti(true, true);

        poll_fn(|cx| {
            T::state().waker.register(cx.waker());

            // Check if interrupt already fired (IMR was cleared by handler)
            if !T::is_exti_interrupt_enabled() {
                return Poll::Ready(());
            }

            Poll::Pending
        })
        .await;
    }
}

impl<'d, T: Instance> Comp<'d, T, Blocking> {
    /// Create a new (blocking) comparator driver.
    ///
    /// The comparator is configured but not enabled. Use [`enable`](Self::enable) to enable it.
    ///
    /// The non-inverting input is connected to the provided pin. The inverting input
    /// is configured via the `config.inverting_input` parameter.
    pub fn new_blocking(
        peri: Peri<'d, T>,
        inp: Peri<'_, impl NonInvertingPin<T> + crate::gpio::Pin>,
        config: Config,
    ) -> Self {
        T::info().rcc.enable_and_reset();
        inp.pin_number().set_as_analog();

        Self::configure(inp.channel(), config);

        Self {
            _peri: peri,
            _output: None,
            _phantom: PhantomData::default(),
        }
    }

    /// Clear any pending interrupts for this comparator
    pub fn clear_pending(&self) {
        T::clear_exti_pending();
    }

    /// Configure interrupt generation on the output from the comparator:
    /// rising, falling, both or neither.
    pub fn configure_interrupt(&self, rising: bool, falling: bool) {
        T::Interrupt::unpend();
        if rising || falling {
            unsafe { T::Interrupt::enable() };
        } else {
            T::Interrupt::disable();
        }
        T::configure_exti(rising, falling);
    }
}

impl<'d, T: Instance, M: Mode> Comp<'d, T, M> {
    fn configure_raw(
        inp_channel: u8,
        #[cfg(any(comp_u5, comp_v2, comp_v1, comp_u0, comp_g5))] inmsel: vals::Inm,
        config: Config,
    ) {
        #[cfg(comp_u5)]
        let pwrmode = match config.power_mode {
            PowerMode::HighSpeed => vals::PowerMode::HighSpeed,
            PowerMode::MediumSpeed => vals::PowerMode::MediumSpeed,
            PowerMode::UltraLowPower => vals::PowerMode::UltraLow,
        };

        #[cfg(any(comp_u0, comp_v1))]
        let pwrmode = match config.power_mode {
            PowerMode::HighSpeed => vals::PowerMode::HighSpeed,
            PowerMode::MediumSpeed => vals::PowerMode::MediumSpeed,
        };

        #[cfg(any(comp_v2, comp_g5))]
        let hyst = match config.hysteresis {
            Hysteresis::None => vals::Hysteresis::None,
            Hysteresis::Hyst10M => vals::Hysteresis::Hyst10m,
            Hysteresis::Hyst20M => vals::Hysteresis::Hyst20m,
            Hysteresis::Hyst30M => vals::Hysteresis::Hyst30m,
            Hysteresis::Hyst40M => vals::Hysteresis::Hyst40m,
            Hysteresis::Hyst50M => vals::Hysteresis::Hyst50m,
            #[cfg(comp_g5)]
            Hysteresis::Hyst73M => vals::Hysteresis::Hyst60m,
            #[cfg(comp_g5)]
            Hysteresis::Hyst95M => vals::Hysteresis::Hyst70m,
            #[cfg(not(comp_g5))]
            Hysteresis::Hyst60M => vals::Hysteresis::Hyst60m,
            #[cfg(not(comp_g5))]
            Hysteresis::Hyst70M => vals::Hysteresis::Hyst70m,
        };

        #[cfg(any(comp_u5, comp_v1, comp_u0))]
        let hyst = match config.hysteresis {
            Hysteresis::None => vals::Hysteresis::None,
            Hysteresis::Low => vals::Hysteresis::Low,
            Hysteresis::Medium => vals::Hysteresis::Medium,
            Hysteresis::High => vals::Hysteresis::High,
        };

        let polarity = match config.output_polarity {
            OutputPolarity::NotInverted => vals::Polarity::NotInverted,
            OutputPolarity::Inverted => vals::Polarity::Inverted,
        };

        #[cfg(any(comp_u5, comp_u0, comp_v1))]
        let winmode = match config.window_mode {
            WindowMode::Disabled => vals::WindowMode::ThisInpsel,
            WindowMode::Enabled => vals::WindowMode::OtherInpsel,
        };

        #[cfg(any(comp_u5, comp_u0, comp_v1, comp_g5))]
        let winout = match config.window_output {
            WindowOutput::OwnValue => vals::WindowOut::OwnValue,
            WindowOutput::XorValue => vals::WindowOut::XorValue,
        };

        #[cfg(comp_v2)]
        let inp_channel = inp_channel != 0;

        // CubeMX2 pin channels are 1-based: INP1 => INPSEL 0
        #[cfg(comp_g5)]
        let inp_channel = inp_channel - 1;

        T::regs().csr().modify(|w| {
            w.set_inpsel(inp_channel);
            #[cfg(any(comp_u5, comp_v2, comp_u0, comp_v1, comp_g5))]
            w.set_inmsel(inmsel);
            #[cfg(any(comp_u5, comp_v2, comp_u0, comp_v1, comp_g5))]
            w.set_hyst(hyst);
            w.set_polarity(polarity);
            #[cfg(any(comp_u5, comp_v2, comp_u0, comp_v1, comp_g5))]
            w.set_blanksel(config.blanking_source.into());

            // G4 COMP needs SCALEN/BRGEN bits to enable internal voltage references.
            // SCALEN enables the Vrefint scaler, BRGEN enables the bridge resistor divider.
            #[cfg(any(comp_v2, comp_g5))]
            {
                w.set_scalen(matches!(
                    inmsel,
                    vals::Inm::QuarterVRef | vals::Inm::HalfVRef | vals::Inm::ThreeQuarterVRef | vals::Inm::VRef
                ));
                w.set_brgen(matches!(
                    inmsel,
                    vals::Inm::QuarterVRef | vals::Inm::HalfVRef | vals::Inm::ThreeQuarterVRef
                ));
            }

            w.set_en(true);
            #[cfg(any(comp_u5, comp_u0, comp_v1, comp_g5))]
            w.set_winout(winout);
            #[cfg(any(comp_u5, comp_u0, comp_v1))]
            {
                w.set_pwrmode(pwrmode);
                w.set_winmode(winmode);
            }
        });
    }

    fn configure(inp_channel: u8, config: Config) {
        #[cfg(any(comp_u5, comp_v2, comp_v1, comp_g5))]
        let inmsel = match config.inverting_input {
            InvertingInput::OneQuarterVref => vals::Inm::QuarterVRef,
            InvertingInput::HalfVref => vals::Inm::HalfVRef,
            InvertingInput::ThreeQuarterVref => vals::Inm::ThreeQuarterVRef,
            InvertingInput::Vref => vals::Inm::VRef,
            #[cfg(any(comp_u5, comp_v1))]
            InvertingInput::Dac1 => vals::Inm::Dac1,
            #[cfg(comp_u5)]
            InvertingInput::Dac2 => vals::Inm::Dac2,
            #[cfg(any(comp_v2, comp_g5))]
            InvertingInput::Dac1 => vals::Inm::Daca,
            #[cfg(any(comp_v2, comp_g5))]
            InvertingInput::Dac2 => vals::Inm::Dacb,
            #[cfg(comp_g5)]
            InvertingInput::Dac3 => vals::Inm::Dacc,
            InvertingInput::InputPin => vals::Inm::Inm1,
            #[cfg(any(comp_v1, comp_v2, comp_g5))]
            InvertingInput::InputPin2 => vals::Inm::Inm2,
            #[cfg(comp_v1)]
            InvertingInput::InputPin3 => vals::Inm::Inm3,
            #[cfg(comp_g5)]
            InvertingInput::OtherInm => vals::Inm::OtherInm,
        };

        #[cfg(comp_u0)]
        let inmsel = match config.inverting_input {
            InvertingInput::OneQuarterVref => vals::Inm::QuarterVRef,
            InvertingInput::HalfVref => vals::Inm::HalfVRef,
            InvertingInput::ThreeQuarterVref => vals::Inm::ThreeQuarterVRef,
            InvertingInput::Vref => vals::Inm::VRef,
            InvertingInput::Dac1 => vals::Inm::Dac1,
            InvertingInput::InputPin => vals::Inm::Inm1,
            InvertingInput::InputPin2 => vals::Inm::Inm2,
            InvertingInput::InputPin3 => vals::Inm::Inm3,
            InvertingInput::InputPin4 => vals::Inm::Inm4,
            InvertingInput::InputPin5 => vals::Inm::Inm5,
        };

        #[cfg(any(comp_u5, comp_v2, comp_u0, comp_v1, comp_g5))]
        Self::configure_raw(inp_channel, inmsel, config);
    }

    fn configure_with_input_minus_pin(inp_channel: u8, inm_channel: u8, config: Config) {
        // Map the channel to the INM enum value
        // Values from original CubeMX parts are 0-indexed
        // INM1 = 0x06+0=0x06, INM2 = 0x06+1=0x07
        #[cfg(any(comp_u5, comp_v2, comp_v1))]
        let inmsel = vals::Inm::from_bits(0x06 + inm_channel);
        // CubeMX2 pin channels are 1-based: INM1 => INMSEL 7
        // INM1 = 0x07+1-1=0x07, INM2 = 0x07+2-1=0x08
        #[cfg(comp_g5)]
        let inmsel = vals::Inm::from_bits(0x07 + inm_channel - 1);
        // On U0 the input pins start at INMSEL 0b0101, after the VREFINT
        // dividers and DAC1 (RM0503 Table 90).
        #[cfg(comp_u0)]
        let inmsel = vals::Inm::from_bits(0x05 + inm_channel);
        #[cfg(any(comp_u5, comp_v2, comp_u0, comp_v1, comp_g5))]
        Self::configure_raw(inp_channel, inmsel, config)
    }

    /// Enable the comparator.
    pub fn enable(&mut self) {
        T::regs().csr().modify(|w| {
            w.set_en(true);
        });
    }

    /// Disable the comparator.
    pub fn disable(&mut self) {
        T::regs().csr().modify(|w| {
            w.set_en(false);
        });
    }

    /// Check if the comparator is enabled.
    pub fn is_enabled(&self) -> bool {
        T::regs().csr().read().en()
    }

    /// Get the current output level.
    ///
    /// Returns `true` if the non-inverting input is higher than the inverting input
    /// (or the opposite if polarity is inverted).
    pub fn output_level(&self) -> bool {
        T::regs().csr().read().value()
    }

    /// Set the blanking source.
    pub fn set_blanking_source(&mut self, source: BlankingSource) {
        T::regs().csr().modify(|w| {
            w.set_blanksel(source.into());
        });
    }
}

impl<'d, T: Instance, M: Mode> Drop for Comp<'d, T, M> {
    fn drop(&mut self) {
        T::regs().csr().modify(|w| {
            w.set_en(false);
        });
        T::disable_exti_interrupt();
        T::info().rcc.disable();
    }
}

pub(crate) struct Info {
    rcc: RccInfo,
}

pub(crate) trait SealedInstance {
    fn info() -> &'static Info;
    fn regs() -> crate::pac::comp::Comp;
    fn state() -> &'static State;
    fn exti_line() -> u8;
    fn configure_exti(rising: bool, falling: bool);
    fn enable_exti_interrupt();
    fn disable_exti_interrupt();
    fn is_exti_interrupt_enabled() -> bool;
    fn clear_exti_pending();
}

/// Comparator instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + 'static {
    /// Interrupt type for this instance.
    type Interrupt: Interrupt;
}

pin_trait!(OutputPin, Instance);

macro_rules! impl_comp {
    ($inst:ident, $exti_line:expr) => {
        impl SealedInstance for crate::peripherals::$inst {
            fn info() -> &'static Info {
                use crate::rcc::SealedRccPeripheral;
                static INFO: Info = Info {
                    rcc: crate::peripherals::$inst::RCC_INFO,
                };
                &INFO
            }

            fn regs() -> crate::pac::comp::Comp {
                crate::pac::$inst
            }

            fn state() -> &'static State {
                static STATE: State = State::new();
                &STATE
            }

            fn exti_line() -> u8 {
                $exti_line
            }

            fn configure_exti(rising: bool, falling: bool) {
                use crate::pac::EXTI;

                let line = Self::exti_line() as usize % 32;
                let index = $exti_line / 32;

                critical_section::with(|_| {
                    // Configure rising/falling edge triggers
                    EXTI.rtsr(index).modify(|w| w.set_line(line, rising));
                    EXTI.ftsr(index).modify(|w| w.set_line(line, falling));

                    // Clear any pending interrupt
                    Self::clear_exti_pending();

                    // Enable the interrupt
                    Self::enable_exti_interrupt();
                });
            }

            fn enable_exti_interrupt() {
                use crate::pac::EXTI;
                let line = Self::exti_line() as usize % 32;
                let index = $exti_line / 32;

                #[cfg(any(exti_c0, exti_g0, exti_u0, exti_u5, exti_u3, exti_h5, exti_h50))]
                EXTI.imr(index).modify(|w| w.set_line(line, true));

                #[cfg(not(any(exti_c0, exti_g0, exti_u0, exti_u5, exti_u3, exti_h5, exti_h50)))]
                EXTI.imr(index).modify(|w| w.set_line(line, true));
            }

            fn disable_exti_interrupt() {
                use crate::pac::EXTI;
                let line = Self::exti_line() as usize % 32;
                let index = $exti_line / 32;
                EXTI.imr(index).modify(|w| w.set_line(line, false));
            }

            fn is_exti_interrupt_enabled() -> bool {
                use crate::pac::EXTI;
                let line = Self::exti_line() as usize % 32;
                let index = $exti_line / 32;
                EXTI.imr(index).read().line(line)
            }

            fn clear_exti_pending() {
                use crate::pac::EXTI;
                let line = Self::exti_line() as usize % 32;
                let index = $exti_line / 32;

                #[cfg(not(any(exti_c0, exti_g0, exti_u0, exti_u5, exti_u3, exti_h5, exti_h50)))]
                EXTI.pr(index).write(|w| w.set_line(line, true));

                #[cfg(any(exti_c0, exti_g0, exti_u0, exti_u5, exti_u3, exti_h5, exti_h50))]
                {
                    EXTI.rpr(index).write(|w| w.set_line(line, true));
                    EXTI.fpr(index).write(|w| w.set_line(line, true));
                }
            }
        }

        impl Instance for crate::peripherals::$inst {
            type Interrupt = crate::_generated::peripheral_interrupts::$inst::WKUP;
        }
    };
}

#[cfg(comp_u5)]
foreach_peripheral! {
    (comp, COMP1) => {
        impl_comp!(COMP1, 17);
    };
    (comp, COMP2) => {
        impl_comp!(COMP2, 18);
    };
}

#[cfg(comp_v1)]
foreach_peripheral! {
    (comp, COMP1) => {
        impl_comp!(COMP1, 17);
    };
    (comp, COMP2) => {
        impl_comp!(COMP2, 18);
    };
    (comp, COMP3) => {
        impl_comp!(COMP3, 20);
    };
}

#[cfg(comp_v2)]
foreach_peripheral! {
    (comp, COMP1) => {
        impl_comp!(COMP1, 21);
    };
    (comp, COMP2) => {
        impl_comp!(COMP2, 22);
    };
    (comp, COMP3) => {
        impl_comp!(COMP3, 29);
    };
    (comp, COMP4) => {
        impl_comp!(COMP4, 30);
    };
    (comp, COMP5) => {
        impl_comp!(COMP5, 31);
    };
    (comp, COMP6) => {
        impl_comp!(COMP6, 32);
    };
    (comp, COMP7) => {
        impl_comp!(COMP7, 33);
    };
}

#[cfg(comp_g5)]
foreach_peripheral! {
    (comp, COMP1) => {
        impl_comp!(COMP1, 33);
    };
    (comp, COMP2) => {
        impl_comp!(COMP2, 34);
    };
    (comp, COMP3) => {
        impl_comp!(COMP3, 35);
    };
    (comp, COMP4) => {
        impl_comp!(COMP4, 36);
    };
    (comp, COMP5) => {
        impl_comp!(COMP5, 54);
    };
    (comp, COMP6) => {
        impl_comp!(COMP6, 55);
    };
    (comp, COMP7) => {
        impl_comp!(COMP7, 56);
    };
    (comp, COMP8) => {
        impl_comp!(COMP8, 57);
    };
}

analog_pin_trait!(NonInvertingPin, Instance);
analog_pin_trait!(InvertingPin, Instance);

#[cfg(comp_u0)]
foreach_peripheral! {
    (comp, COMP1) => {
        impl_comp!(COMP1, 17);
    };
    (comp, COMP2) => {
        impl_comp!(COMP2, 18);
    };
}

#[allow(unused_macros)]
macro_rules! impl_comp_inp_pin {
    ($inst:ident, $pin:ident, $ch:expr) => {
        impl crate::comp::NonInvertingPin<crate::peripherals::$inst> for crate::peripherals::$pin {
            fn channel(&self) -> u8 {
                $ch
            }
        }
    };
}

#[allow(unused_macros)]
macro_rules! impl_comp_inm_pin {
    ($inst:ident, $pin:ident, $ch:expr) => {
        impl crate::comp::InvertingPin<crate::peripherals::$inst> for crate::peripherals::$pin {
            fn channel(&self) -> u8 {
                $ch
            }
        }
    };
}

// COMP pin implementations are generated by build.rs from stm32-data.
// Channel numbers (INP0/INP1, INM0/INM1) come from data/extra/STM32G4.yaml
// in the stm32-data repository.
