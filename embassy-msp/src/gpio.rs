#![macro_use]

use core::convert::Infallible;
use core::future::{Future, poll_fn};
use core::hint::unreachable_unchecked;
use core::marker::PhantomData;
use core::task::Poll;

use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;
use msp_metapac::iomux::regs::Pincm;

use crate::interrupt;
use crate::interrupt::typelevel::Handler;
use crate::mode::{Async, Blocking, Mode};
use crate::pac::gpio::vals::*;
use crate::pac::gpio::{self};
use crate::pac::{self};

pub struct InterruptHandler<T: Pin> {
    _marker: PhantomData<T>,
}

impl<T: Pin> Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        // TODO: This code is not optimal for multiple bindings. For example binding PA0 and PA1 would
        // result in 2 reads of MIS and 2 modifications of IMASK.
        let info = T::info();
        let state = T::state();
        let block = info.block();

        let mis = block.cpu_int().mis().read();

        if mis.dio(info.pin()) {
            // Notify the future that an edge event has occurred by masking the interrupt for this pin.
            //
            // This needs to be performed before waking and in a critical section because the thread the
            // waker wakes may be higher priority than this interrupt handler.
            critical_section::with(|_cs| {
                block.cpu_int().imask().modify(|w| {
                    w.set_dio(info.pin(), false);
                });
            });

            state.waker.wake();
        }
    }
}

/// Represents a digital input or output level.
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Level {
    /// Logical low.
    Low,
    /// Logical high.
    High,
}

impl From<bool> for Level {
    fn from(val: bool) -> Self {
        match val {
            true => Self::High,
            false => Self::Low,
        }
    }
}

impl From<Level> for bool {
    fn from(level: Level) -> bool {
        match level {
            Level::Low => false,
            Level::High => true,
        }
    }
}

/// Represents a pull setting for an input.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Pull {
    /// No pull.
    None,
    /// Internal pull-up resistor.
    Up,
    /// Internal pull-down resistor.
    Down,
}

/// A GPIO bank with up to 32 pins.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Port {
    /// Port A.
    PortA = 0,

    /// Port B.
    #[cfg(gpio_pb)]
    PortB = 1,

    /// Port C.
    #[cfg(gpio_pc)]
    PortC = 2,
}

/// GPIO flexible pin.
///
/// This pin can either be a disconnected, input, or output pin, or both. The level register bit will remain
/// set while not in output mode, so the pin's level will be 'remembered' when it is not in output
/// mode.
pub struct Flex<'d, M: Mode = Blocking> {
    info: Info,
    state: M::IfAsync<&'static State>,
    _marker: PhantomData<&'d M>,
}

impl<'d, M: Mode> Flex<'d, M> {
    /// Set the pin's pull.
    #[inline]
    pub fn set_pull(&mut self, pull: Pull) {
        let pincm = pac::IOMUX.pincm(self.info.pincm_index());

        pincm.modify(|w| {
            w.set_pipd(matches!(pull, Pull::Down));
            w.set_pipu(matches!(pull, Pull::Up));
        });
    }

    /// Put the pin into input mode.
    ///
    /// The pull setting is left unchanged.
    #[inline]
    pub fn set_as_input(&mut self) {
        let pincm = pac::IOMUX.pincm(self.info.pincm_index());

        pincm.modify(|w| {
            w.set_pf(GPIO_PF);
            w.set_hiz1(false);
            w.set_pc(true);
            w.set_inena(true);
        });

        self.info.block().doeclr31_0().write(|w| {
            w.set_dio(self.info.pin(), true);
        });
    }

    /// Put the pin into output mode.
    ///
    /// The pin level will be whatever was set before (or low by default). If you want it to begin
    /// at a specific level, call `set_high`/`set_low` on the pin first.
    #[inline]
    pub fn set_as_output(&mut self) {
        let pincm = pac::IOMUX.pincm(self.info.pincm_index());

        pincm.modify(|w| {
            w.set_pf(GPIO_PF);
            w.set_hiz1(false);
            w.set_pc(true);
            w.set_inena(false);
        });

        self.info.block().doeset31_0().write(|w| {
            w.set_dio(self.info.pin(), true);
        });
    }

    /// Put the pin into input + open-drain output mode.
    ///
    /// The hardware will drive the line low if you set it to low, and will leave it floating if you set
    /// it to high, in which case you can read the input to figure out whether another device
    /// is driving the line low.
    ///
    /// The pin level will be whatever was set before (or low by default). If you want it to begin
    /// at a specific level, call `set_high`/`set_low` on the pin first.
    ///
    /// The internal weak pull-up and pull-down resistors will be disabled.
    #[inline]
    pub fn set_as_input_output(&mut self) {
        let pincm = pac::IOMUX.pincm(self.info.pincm_index());

        pincm.modify(|w| {
            w.set_pf(GPIO_PF);
            w.set_hiz1(true);
            w.set_pc(true);
            w.set_inena(true);
            w.set_pipd(false);
            w.set_pipu(false);
        });

        // Enable output driver (DOE) - required for open-drain to drive low
        self.info.block().doeset31_0().write(|w| {
            w.set_dio(self.info.pin(), true);
        });
    }

    /// Set the pin as "disconnected", ie doing nothing and consuming the lowest
    /// amount of power possible.
    ///
    /// This is currently the same as [`Self::set_as_analog()`] but is semantically different
    /// really. Drivers should `set_as_disconnected()` pins when dropped.
    ///
    /// Note that this also disables the internal weak pull-up and pull-down resistors.
    #[inline]
    pub fn set_as_disconnected(&mut self) {
        let pincm_index = self.info.pincm_index();
        // This will write PF = 0, PC = 0 and disconnect the output.
        //
        // This will also disable other things like pull ups, open drain, etc.
        pac::IOMUX.pincm(pincm_index).write_value(Pincm::default());
    }

    /// Configure the logic inversion of this pin.
    ///
    /// Logic inversion applies to both the input and output path of this pin.
    #[inline]
    pub fn set_inversion(&mut self, invert: bool) {
        let pincm = pac::IOMUX.pincm(self.info.pincm_index());

        pincm.modify(|w| {
            w.set_inv(invert);
        });
    }

    // TODO: drive strength, hysteresis, wakeup enable, wakeup compare

    /// Get the current pin function set for this pin.
    #[inline]
    pub fn pf(&self) -> u8 {
        let pincm_index = self.info.pincm_index();
        pac::IOMUX.pincm(pincm_index).read().pf()
    }

    /// Put the pin into the PF mode, unchecked.
    ///
    /// This puts the pin into the PF mode, with the request number. This is completely unchecked,
    /// it can attach the pin to literally any peripheral, so use with care. In addition the pin
    /// peripheral is connected in the iomux.
    ///
    /// The peripheral attached to the pin depends on the part in use. Consult the datasheet
    /// or technical reference manual for additional details.
    #[inline]
    pub fn set_pf_unchecked(&mut self, pf: u8) {
        // Per SLAU893 and SLAU846B, PF is only 6 bits
        assert_eq!(pf & 0xC0, 0, "PF is out of range");

        let pincm = pac::IOMUX.pincm(self.info.pincm_index());

        pincm.modify(|w| {
            w.set_pf(pf);
            // If the PF is manually set, connect the pin
            w.set_pc(true);
        });
    }

    #[inline]
    pub fn update_config(&mut self, config: PinConfig) {
        let pincm_index = self.info.pincm_index();
        let pf = pac::IOMUX.pincm(pincm_index).read().pf();
        let mut pincm = config.0;
        pincm.set_pf(pf);
        pac::IOMUX.pincm(pincm_index).write_value(pincm);
    }

    /// Get whether the pin input level is high.
    #[inline]
    pub fn is_high(&self) -> bool {
        self.info.block().din31_0().read().dio(self.info.pin())
    }

    /// Get whether the pin input level is low.
    #[inline]
    pub fn is_low(&self) -> bool {
        !self.is_high()
    }

    /// Returns current pin level
    #[inline]
    pub fn get_level(&self) -> Level {
        self.is_high().into()
    }

    /// Set the output as high.
    #[inline]
    pub fn set_high(&mut self) {
        let info = self.info;
        info.block().doutset31_0().write(|w| {
            w.set_dio(info.pin(), true);
        });
    }

    /// Set the output as low.
    #[inline]
    pub fn set_low(&mut self) {
        let info = self.info;
        info.block().doutclr31_0().write(|w| {
            w.set_dio(info.pin(), true);
        });
    }

    /// Toggle pin output
    #[inline]
    pub fn toggle(&mut self) {
        let info = self.info;
        info.block().douttgl31_0().write(|w| {
            w.set_dio(info.pin(), true);
        });
    }

    /// Set the output level.
    #[inline]
    pub fn set_level(&mut self, level: Level) {
        match level {
            Level::Low => self.set_low(),
            Level::High => self.set_high(),
        }
    }

    /// Get the current pin output level.
    #[inline]
    pub fn get_output_level(&self) -> Level {
        self.is_set_high().into()
    }

    /// Is the output level high?
    #[inline]
    pub fn is_set_high(&self) -> bool {
        let info = self.info;
        info.block().dout31_0().read().dio(info.pin())
    }

    /// Is the output level low?
    #[inline]
    pub fn is_set_low(&self) -> bool {
        !self.is_set_high()
    }

    /// Unmask the interrupt bit for this pin and listen for a rising edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`Flex::wait_for_rising_edge`].
    #[inline]
    pub fn listen_for_rising_edge(&mut self) {
        self.listen_inner(Polarity::Rise);
    }

    /// Unmask the interrupt bit for this pin and listen for a falling edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`Flex::wait_for_falling_edge`].
    #[inline]
    pub fn listen_for_falling_edge(&mut self) {
        self.listen_inner(Polarity::Fall);
    }

    /// Unmask the interrupt bit for this pin and listen for a any edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`Flex::wait_for_any_edge`].
    #[inline]
    pub fn listen_for_any_edge(&mut self) {
        self.listen_inner(Polarity::RiseFall);
    }

    /// Clears the interrupt status bit for this pin.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    #[inline]
    pub fn clear_interrupt(&mut self) {
        let info = self.info;
        let block = info.block();

        block.cpu_int().iclr().write(|w| w.set_dio(info.pin(), true));
    }

    /// Returns whether the interrupt status bit for this pin is set and unmasked.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    #[inline]
    pub fn is_interrupt_set(&self) -> bool {
        let info = self.info;
        let block = info.block();

        block.cpu_int().mis().read().dio(self.info.pin())
    }

    /// Stops listening for interrupts for this pin.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    pub fn unlisten(&mut self) {
        let info = self.info;
        let block = info.block();

        critical_section::with(|_cs| {
            block.cpu_int().imask().modify(|w| {
                w.set_dio(info.pin(), false);
            });
        });
    }

    fn listen_inner(&self, polarity: Polarity) {
        let info = self.info;
        let pin = info.pin();
        let block = info.block();

        // Selecting the event to trigger. A RMW operation.
        critical_section::with(|_cs| {
            if pin >= 16 {
                block.polarity31_16().modify(|w| {
                    w.set_dio(pin - 16, polarity);
                });
            } else {
                block.polarity15_0().modify(|w| {
                    w.set_dio(pin, polarity);
                });
            };

            block.cpu_int().imask().modify(|w| {
                w.set_dio(info.pin(), true);
            });
        });
    }
}

impl<'d> Flex<'d, Blocking> {
    /// Wrap the pin in a `Flex`.
    ///
    /// The pin remains disconnected. The initial output level is unspecified, but can be changed
    /// before the pin is put into output mode.
    #[inline]
    pub fn new<T: Pin>(_pin: Peri<'d, T>) -> Self {
        // Pin will be in disconnected state.
        Flex {
            info: *T::info(),
            state: (),
            _marker: PhantomData,
        }
    }

    #[inline]
    pub fn with_config(p: Peri<'d, impl Pin>, pf: u8, config: PinConfig) -> Self {
        let this = Self::new(p);
        let pincm_index = this.info.pincm_index();
        let mut pincm = config.0;
        pincm.set_pf(pf);
        pac::IOMUX.pincm(pincm_index).write_value(pincm);
        this
    }

    /// Unsafely clone (duplicate) a Flex.
    pub const unsafe fn clone_unchecked(&self) -> Flex<'d> {
        Flex {
            info: self.info,
            state: (),
            _marker: PhantomData,
        }
    }
}

impl<'d> Flex<'d, Async> {
    /// Wrap the pin in a `Flex`.
    ///
    /// The pin remains disconnected. The initial output level is unspecified, but can be changed
    /// before the pin is put into output mode.
    #[inline]
    pub fn new_async<T: Pin>(
        _pin: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        // Pin will be in disconnected state.
        Flex {
            info: *T::info(),
            state: T::state(),
            _marker: PhantomData,
        }
    }

    /// Wait until the pin is high. If it is already high, return immediately.
    #[inline]
    pub async fn wait_for_high(&mut self) {
        if self.is_high() {
            return;
        }

        self.wait_for_rising_edge().await
    }

    /// Wait until the pin is low. If it is already low, return immediately.
    #[inline]
    pub async fn wait_for_low(&mut self) {
        if self.is_low() {
            return;
        }

        self.wait_for_falling_edge().await
    }

    /// Wait for the pin to undergo a transition from low to high.
    #[inline]
    pub fn wait_for_rising_edge(&mut self) -> impl Future<Output = ()> {
        // Per https://tweedegolf.nl/en/blog/235/debloat-your-async-rust
        //
        // We match the async pass-through suggestion to reduce async bloat.
        self.wait_inner(Polarity::Rise)
    }

    /// Wait for the pin to undergo a transition from high to low.
    #[inline]
    pub fn wait_for_falling_edge(&mut self) -> impl Future<Output = ()> {
        self.wait_inner(Polarity::Fall)
    }

    /// Wait for the pin to undergo any transition, i.e low to high OR high to low.
    #[inline]
    pub fn wait_for_any_edge(&mut self) -> impl Future<Output = ()> {
        self.wait_inner(Polarity::RiseFall)
    }

    fn wait_inner(&mut self, polarity: Polarity) -> impl Future<Output = ()> {
        let info = self.info;
        let pin = info.pin();
        let state = self.state;
        let block = info.block();

        // Selecting the event to trigger. A RMW operation.
        critical_section::with(|_cs| {
            if pin >= 16 {
                block.polarity31_16().modify(|w| {
                    w.set_dio(pin - 16, polarity);
                });
            } else {
                block.polarity15_0().modify(|w| {
                    w.set_dio(pin, polarity);
                });
            };
        });

        // Clear previous edge events. This is done after setting the event to listen for to avoid a redundant write.
        block.cpu_int().iclr().write(|w| {
            w.set_dio(pin, true);
        });

        // FIXME: Get waker state
        poll_fn(move |cx| {
            // Register waker before checking if event has happened.
            state.waker.register(cx.waker());

            if block.cpu_int().ris().read().dio(pin) {
                return Poll::Ready(());
            }

            // Pin singletons are Send and share the same IMASK register. Therefore enabling the interrupt
            // for this pin must be done in a critical section.
            critical_section::with(|_cs| {
                block.cpu_int().imask().modify(|w| {
                    w.set_dio(pin, true);
                });
            });

            Poll::Pending
        })
    }
}

impl<'d, M: Mode> Drop for Flex<'d, M> {
    #[inline]
    fn drop(&mut self) {
        self.set_as_disconnected();
    }
}

/// GPIO input driver.
pub struct Input<'d, M: Mode = Blocking> {
    pin: Flex<'d, M>,
}

impl<'d, M: Mode> Input<'d, M> {
    /// Get whether the pin input level is high.
    #[inline]
    pub fn is_high(&self) -> bool {
        self.pin.is_high()
    }

    /// Get whether the pin input level is low.
    #[inline]
    pub fn is_low(&self) -> bool {
        self.pin.is_low()
    }

    /// Get the current pin input level.
    #[inline]
    pub fn get_level(&self) -> Level {
        self.pin.get_level()
    }

    /// Configure the logic inversion of this pin.
    ///
    /// Logic inversion applies to the input path of this pin.
    #[inline]
    pub fn set_inversion(&mut self, invert: bool) {
        self.pin.set_inversion(invert)
    }

    /// Unmask the interrupt bit for this pin and listen for a rising edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`Input::wait_for_rising_edge`].
    #[inline]
    pub fn listen_for_rising_edge(&mut self) {
        self.pin.listen_for_rising_edge();
    }

    /// Unmask the interrupt bit for this pin and listen for a falling edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`Input::wait_for_falling_edge`].
    #[inline]
    pub fn listen_for_falling_edge(&mut self) {
        self.pin.listen_for_falling_edge();
    }

    /// Unmask the interrupt bit for this pin and listen for a any edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`Input::wait_for_any_edge`].
    #[inline]
    pub fn listen_for_any_edge(&mut self) {
        self.pin.listen_for_any_edge();
    }

    /// Clears the interrupt status bit for this pin.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    #[inline]
    pub fn clear_interrupt(&mut self) {
        self.pin.clear_interrupt();
    }

    /// Returns whether the interrupt status bit for this pin is set and unmasked.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    #[inline]
    pub fn is_interrupt_set(&self) -> bool {
        self.pin.is_interrupt_set()
    }

    /// Stops listening for interrupts for this pin.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    pub fn unlisten(&mut self) {
        self.pin.unlisten();
    }
}

impl<'d> Input<'d, Blocking> {
    /// Create GPIO input driver for a [Pin] with the provided [Pull] configuration.
    #[inline]
    pub fn new(pin: Peri<'d, impl Pin>, pull: Pull) -> Self {
        let mut pin = Flex::new(pin);
        pin.set_as_input();
        pin.set_pull(pull);
        Input { pin }
    }
}

impl<'d> Input<'d, Async> {
    /// Create GPIO input driver for a [Pin] with the provided [Pull] configuration.
    #[inline]
    pub fn new_async<T: Pin>(
        pin: Peri<'d, T>,
        irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        pull: Pull,
    ) -> Input<'d, Async> {
        let mut pin = Flex::new_async(pin, irq);
        pin.set_as_input();
        pin.set_pull(pull);
        Self { pin }
    }

    /// Wait until the pin is high. If it is already high, return immediately.
    #[inline]
    pub async fn wait_for_high(&mut self) {
        self.pin.wait_for_high().await
    }

    /// Wait until the pin is low. If it is already low, return immediately.
    #[inline]
    pub async fn wait_for_low(&mut self) {
        self.pin.wait_for_low().await
    }

    /// Wait for the pin to undergo a transition from low to high.
    #[inline]
    pub async fn wait_for_rising_edge(&mut self) {
        self.pin.wait_for_rising_edge().await
    }

    /// Wait for the pin to undergo a transition from high to low.
    #[inline]
    pub async fn wait_for_falling_edge(&mut self) {
        self.pin.wait_for_falling_edge().await
    }

    /// Wait for the pin to undergo any transition, i.e low to high OR high to low.
    #[inline]
    pub async fn wait_for_any_edge(&mut self) {
        self.pin.wait_for_any_edge().await
    }
}

/// GPIO output driver.
///
/// Note that pins will **return to their floating state** when `Output` is dropped.
/// If pins should retain their state indefinitely, either keep ownership of the
/// `Output`, or pass it to [`core::mem::forget`].
pub struct Output<'d> {
    pin: Flex<'d, Blocking>,
}

impl<'d> Output<'d> {
    /// Create GPIO output driver for a [Pin] with the provided [Level] configuration.
    #[inline]
    pub fn new(pin: Peri<'d, impl Pin>, initial_output: Level) -> Self {
        let mut pin = Flex::<Blocking>::new(pin);
        pin.set_as_output();
        pin.set_level(initial_output);
        Self { pin }
    }

    /// Set the output as high.
    #[inline]
    pub fn set_high(&mut self) {
        self.pin.set_high();
    }

    /// Set the output as low.
    #[inline]
    pub fn set_low(&mut self) {
        self.pin.set_low();
    }

    /// Set the output level.
    #[inline]
    pub fn set_level(&mut self, level: Level) {
        self.pin.set_level(level)
    }

    /// Is the output pin set as high?
    #[inline]
    pub fn is_set_high(&self) -> bool {
        self.pin.is_set_high()
    }

    /// Is the output pin set as low?
    #[inline]
    pub fn is_set_low(&self) -> bool {
        self.pin.is_set_low()
    }

    /// What level output is set to
    #[inline]
    pub fn get_output_level(&self) -> Level {
        self.pin.get_output_level()
    }

    /// Toggle pin output
    #[inline]
    pub fn toggle(&mut self) {
        self.pin.toggle();
    }

    /// Configure the logic inversion of this pin.
    ///
    /// Logic inversion applies to the input path of this pin.
    #[inline]
    pub fn set_inversion(&mut self, invert: bool) {
        self.pin.set_inversion(invert)
    }
}

/// GPIO output open-drain driver.
///
/// Note that pins will **return to their floating state** when `OutputOpenDrain` is dropped.
/// If pins should retain their state indefinitely, either keep ownership of the
/// `OutputOpenDrain`, or pass it to [`core::mem::forget`].
pub struct OutputOpenDrain<'d, M: Mode = Blocking> {
    pin: Flex<'d, M>,
}

impl<'d, M: Mode> OutputOpenDrain<'d, M> {
    /// Get whether the pin input level is high.
    #[inline]
    pub fn is_high(&self) -> bool {
        !self.pin.is_low()
    }

    /// Get whether the pin input level is low.
    #[inline]
    pub fn is_low(&self) -> bool {
        self.pin.is_low()
    }

    /// Get the current pin input level.
    #[inline]
    pub fn get_level(&self) -> Level {
        self.pin.get_level()
    }

    /// Set the output as high.
    #[inline]
    pub fn set_high(&mut self) {
        self.pin.set_high();
    }

    /// Set the output as low.
    #[inline]
    pub fn set_low(&mut self) {
        self.pin.set_low();
    }

    /// Set the output level.
    #[inline]
    pub fn set_level(&mut self, level: Level) {
        self.pin.set_level(level);
    }

    /// Get whether the output level is set to high.
    #[inline]
    pub fn is_set_high(&self) -> bool {
        self.pin.is_set_high()
    }

    /// Get whether the output level is set to low.
    #[inline]
    pub fn is_set_low(&self) -> bool {
        self.pin.is_set_low()
    }

    /// Get the current output level.
    #[inline]
    pub fn get_output_level(&self) -> Level {
        self.pin.get_output_level()
    }

    /// Toggle pin output
    #[inline]
    pub fn toggle(&mut self) {
        self.pin.toggle()
    }

    /// Configure the logic inversion of this pin.
    ///
    /// Logic inversion applies to the input path of this pin.
    #[inline]
    pub fn set_inversion(&mut self, invert: bool) {
        self.pin.set_inversion(invert)
    }

    /// Unmask the interrupt bit for this pin and listen for a rising edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`OutputOpenDrain::wait_for_rising_edge`].
    #[inline]
    pub fn listen_for_rising_edge(&mut self) {
        self.pin.listen_for_rising_edge();
    }

    /// Unmask the interrupt bit for this pin and listen for a falling edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`OutputOpenDrain::wait_for_falling_edge`].
    #[inline]
    pub fn listen_for_falling_edge(&mut self) {
        self.pin.listen_for_falling_edge();
    }

    /// Unmask the interrupt bit for this pin and listen for a any edge event
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// [`OutputOpenDrain::wait_for_any_edge`].
    #[inline]
    pub fn listen_for_any_edge(&mut self) {
        self.pin.listen_for_any_edge();
    }

    /// Clears the interrupt status bit for this pin.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    #[inline]
    pub fn clear_interrupt(&mut self) {
        self.pin.clear_interrupt();
    }

    /// Returns whether the interrupt status bit for this pin is set and unmasked.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    #[inline]
    pub fn is_interrupt_set(&self) -> bool {
        self.pin.is_interrupt_set()
    }

    /// Stops listening for interrupts for this pin.
    ///
    /// This is intended as a lower level API for use cases such as RTIC support. You may prefer
    /// the `async` functions.
    pub fn unlisten(&mut self) {
        self.pin.unlisten();
    }
}

impl<'d> OutputOpenDrain<'d, Blocking> {
    /// Create a new GPIO open drain output driver for a [Pin] with the provided [Level].
    #[inline]
    pub fn new(pin: Peri<'d, impl Pin>, initial_output: Level) -> OutputOpenDrain<'d, Blocking> {
        let mut pin = Flex::new(pin);
        pin.set_level(initial_output);
        pin.set_as_input_output();
        OutputOpenDrain { pin }
    }
}

impl<'d> OutputOpenDrain<'d, Async> {
    /// Create a new GPIO open drain output driver for a [Pin] with the provided [Level].
    #[inline]
    pub fn new_async<T: Pin>(
        pin: Peri<'d, T>,
        irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        initial_output: Level,
    ) -> Self {
        let mut pin = Flex::new_async(pin, irq);
        pin.set_level(initial_output);
        pin.set_as_input_output();
        Self { pin }
    }

    /// Wait until the pin is high. If it is already high, return immediately.
    #[inline]
    pub async fn wait_for_high(&mut self) {
        self.pin.wait_for_high().await
    }

    /// Wait until the pin is low. If it is already low, return immediately.
    #[inline]
    pub async fn wait_for_low(&mut self) {
        self.pin.wait_for_low().await
    }

    /// Wait for the pin to undergo a transition from low to high.
    #[inline]
    pub async fn wait_for_rising_edge(&mut self) {
        self.pin.wait_for_rising_edge().await
    }

    /// Wait for the pin to undergo a transition from high to low.
    #[inline]
    pub async fn wait_for_falling_edge(&mut self) {
        self.pin.wait_for_falling_edge().await
    }

    /// Wait for the pin to undergo any transition, i.e low to high OR high to low.
    #[inline]
    pub async fn wait_for_any_edge(&mut self) {
        self.pin.wait_for_any_edge().await
    }
}

/// Interface for a Pin that can be configured by an [Input] or [Output] driver.
#[allow(private_bounds)]
pub trait Pin: PeripheralType + SealedPin + Sized + 'static {
    type Interrupt: crate::interrupt::typelevel::Interrupt;

    /// The index of this pin in PINCM (pin control management) registers.
    #[inline]
    fn pin_cm(&self) -> u8 {
        Self::info().pincm_index() as u8
    }
}

impl<'d, M: Mode> embedded_hal::digital::ErrorType for Flex<'d, M> {
    type Error = Infallible;
}

impl<'d, M: Mode> embedded_hal::digital::InputPin for Flex<'d, M> {
    #[inline]
    fn is_high(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_high())
    }

    #[inline]
    fn is_low(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_low())
    }
}

impl<'d, M: Mode> embedded_hal::digital::OutputPin for Flex<'d, M> {
    #[inline]
    fn set_low(&mut self) -> Result<(), Self::Error> {
        Ok(self.set_low())
    }

    #[inline]
    fn set_high(&mut self) -> Result<(), Self::Error> {
        Ok(self.set_high())
    }
}

impl<'d, M: Mode> embedded_hal::digital::StatefulOutputPin for Flex<'d, M> {
    #[inline]
    fn is_set_high(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_set_high())
    }

    #[inline]
    fn is_set_low(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_set_low())
    }
}

impl<'d> embedded_hal_async::digital::Wait for Flex<'d, Async> {
    async fn wait_for_high(&mut self) -> Result<(), Self::Error> {
        self.wait_for_high().await;
        Ok(())
    }

    async fn wait_for_low(&mut self) -> Result<(), Self::Error> {
        self.wait_for_low().await;
        Ok(())
    }

    async fn wait_for_rising_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_rising_edge().await;
        Ok(())
    }

    async fn wait_for_falling_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_falling_edge().await;
        Ok(())
    }

    async fn wait_for_any_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_any_edge().await;
        Ok(())
    }
}

impl<'d, M: Mode> embedded_hal::digital::ErrorType for Input<'d, M> {
    type Error = Infallible;
}

impl<'d, M: Mode> embedded_hal::digital::InputPin for Input<'d, M> {
    #[inline]
    fn is_high(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_high())
    }

    #[inline]
    fn is_low(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_low())
    }
}

impl<'d> embedded_hal_async::digital::Wait for Input<'d, Async> {
    async fn wait_for_high(&mut self) -> Result<(), Self::Error> {
        self.wait_for_high().await;
        Ok(())
    }

    async fn wait_for_low(&mut self) -> Result<(), Self::Error> {
        self.wait_for_low().await;
        Ok(())
    }

    async fn wait_for_rising_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_rising_edge().await;
        Ok(())
    }

    async fn wait_for_falling_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_falling_edge().await;
        Ok(())
    }

    async fn wait_for_any_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_any_edge().await;
        Ok(())
    }
}

impl<'d> embedded_hal::digital::ErrorType for Output<'d> {
    type Error = Infallible;
}

impl<'d> embedded_hal::digital::OutputPin for Output<'d> {
    #[inline]
    fn set_low(&mut self) -> Result<(), Self::Error> {
        Ok(self.set_low())
    }

    #[inline]
    fn set_high(&mut self) -> Result<(), Self::Error> {
        Ok(self.set_high())
    }
}

impl<'d> embedded_hal::digital::StatefulOutputPin for Output<'d> {
    #[inline]
    fn is_set_high(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_set_high())
    }

    #[inline]
    fn is_set_low(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_set_low())
    }
}

impl<'d, M: Mode> embedded_hal::digital::ErrorType for OutputOpenDrain<'d, M> {
    type Error = Infallible;
}

impl<'d, M: Mode> embedded_hal::digital::InputPin for OutputOpenDrain<'d, M> {
    #[inline]
    fn is_high(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_high())
    }

    #[inline]
    fn is_low(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_low())
    }
}

impl<'d, M: Mode> embedded_hal::digital::OutputPin for OutputOpenDrain<'d, M> {
    #[inline]
    fn set_low(&mut self) -> Result<(), Self::Error> {
        Ok(self.set_low())
    }

    #[inline]
    fn set_high(&mut self) -> Result<(), Self::Error> {
        Ok(self.set_high())
    }
}

impl<'d, M: Mode> embedded_hal::digital::StatefulOutputPin for OutputOpenDrain<'d, M> {
    #[inline]
    fn is_set_high(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_set_high())
    }

    #[inline]
    fn is_set_low(&mut self) -> Result<bool, Self::Error> {
        Ok((*self).is_set_low())
    }
}

impl<'d> embedded_hal_async::digital::Wait for OutputOpenDrain<'d, Async> {
    async fn wait_for_high(&mut self) -> Result<(), Self::Error> {
        self.wait_for_high().await;
        Ok(())
    }

    async fn wait_for_low(&mut self) -> Result<(), Self::Error> {
        self.wait_for_low().await;
        Ok(())
    }

    async fn wait_for_rising_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_rising_edge().await;
        Ok(())
    }

    async fn wait_for_falling_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_falling_edge().await;
        Ok(())
    }

    async fn wait_for_any_edge(&mut self) -> Result<(), Self::Error> {
        self.wait_for_any_edge().await;
        Ok(())
    }
}

/// Pin configuration.
///
/// This is a lower level interface to configure a pin.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PinConfig(Pincm);

impl PinConfig {
    #[inline(always)]
    pub const fn default() -> Self {
        Self(Pincm(0))
    }

    pub const fn input(pull: Pull, invert: bool) -> Self {
        Self::default()
            .pc(true)
            .inena(true)
            .pipu(matches!(pull, Pull::Up))
            .pipd(matches!(pull, Pull::Down))
            .inv(invert)
    }

    pub const fn output(pull: Pull, invert: bool) -> Self {
        Self::default()
            .pc(true)
            .inena(false)
            .pipu(matches!(pull, Pull::Up))
            .pipd(matches!(pull, Pull::Down))
            .inv(invert)
    }

    #[inline(always)]
    pub const fn pf(mut self, pf: u8) -> Self {
        self.0.set_pf(pf);
        self
    }

    #[inline(always)]
    pub const fn pc(mut self, pc: bool) -> Self {
        self.0.set_pc(pc);
        self
    }

    #[inline(always)]
    pub const fn pipd(mut self, pipd: bool) -> Self {
        self.0.set_pipd(pipd);
        self
    }

    #[inline(always)]
    pub const fn pipu(mut self, pipu: bool) -> Self {
        self.0.set_pipu(pipu);
        self
    }

    #[inline(always)]
    pub const fn inena(mut self, inena: bool) -> Self {
        self.0.set_inena(inena);
        self
    }

    #[inline(always)]
    pub const fn hysten(mut self, hysten: bool) -> Self {
        self.0.set_hysten(hysten);
        self
    }

    #[inline(always)]
    pub const fn drv(mut self, drv: bool) -> Self {
        self.0.set_drv(drv);
        self
    }

    #[inline(always)]
    pub const fn hiz1(mut self, hiz1: bool) -> Self {
        self.0.set_hiz1(hiz1);
        self
    }

    #[inline(always)]
    pub const fn inv(mut self, inv: bool) -> Self {
        self.0.set_inv(inv);
        self
    }
}

/// The pin function to disconnect peripherals from the pin.
///
/// This is also the pin function used to connect to analog peripherals, such as an ADC.
const DISCONNECT_PF: u8 = 0;

/// The pin function for the GPIO peripheral.
///
/// This is fixed to `1` for every part.
const GPIO_PF: u8 = 1;

macro_rules! impl_pin {
    ($name: ident, $port: ident, $pin_num: expr, $pin_cm: expr) => {
        impl crate::gpio::Pin for crate::peripherals::$name {
            type Interrupt = cfg_select! {
                any(gpioa_interrupt, gpiob_interrupt) => impl_pin!(@interrupt_for $port),
                any(gpioa_group, gpiob_group, gpioc_group) => crate::interrupt::typelevel::GROUP1,
                _ => compile_error!("No GPIO interrupt was picked"),
            };
        }
        impl crate::gpio::SealedPin for crate::peripherals::$name {
            #[inline]
            fn info() -> &'static crate::gpio::Info {
                const INFO: crate::gpio::Info = crate::gpio::Info::new(crate::gpio::Port::$port, $pin_num, $pin_cm);
                &INFO
            }

            #[inline]
            fn state() -> &'static crate::gpio::State {
                static STATE: crate::gpio::State = crate::gpio::State::new();
                &STATE
            }
        }
    };

    (@interrupt_for PortA) => {
        crate::interrupt::typelevel::GPIOA
    };

    (@interrupt_for PortB) => {
        crate::interrupt::typelevel::GPIOB
    };

    (@interrupt_for PortC) => {
        crate::interrupt::typelevel::GPIOC
    };
}

/// GPIO pin info.
#[derive(Clone, Copy)]
pub(crate) struct Info {
    /// The packed pin number and port id.
    pin_port: u8,

    /// The index of the pincm used for this pin.
    ///
    /// Only used if pin number does not match pincm order.
    #[cfg(any(gpio_pb, gpio_pc))]
    pincm_index: u8,
}

impl Info {
    #[inline]
    pub const fn new(port: Port, pin: u8, pincm_index: u8) -> Self {
        core::assert!(pin < 32, "Pin cannot be 32 or greater");
        core::assert!(
            (port as u8) < 8,
            "Port cannot be greater than 8 (implementation assumes 8 GPIO instances at most)"
        );
        let pin_port = (port as u8 * 32) + pin;

        // If GPIOB and GPIOC are not available we can optimize the size of info by
        #[cfg(not(any(gpio_pb, gpio_pc)))]
        {
            core::assert!(
                pin == pincm_index,
                "This part has one GPIO instance but the pin number and pincm registers do not have the same order",
            );
        }

        Self {
            pin_port,
            #[cfg(any(gpio_pb, gpio_pc))]
            pincm_index,
        }
    }

    /// Pin number.
    #[inline]
    pub const fn pin(&self) -> usize {
        (self.pin_port % 32) as usize
    }

    /// Index of the PINCM register for this pin in the [IOMUX](pac::IOMUX).
    #[inline]
    pub const fn pincm_index(&self) -> usize {
        cfg_select! {
            any(gpio_pb, gpio_pc) => self.pincm_index as usize,
            _ => self.pin_port as usize,
        }
    }

    #[inline]
    pub const fn port(&self) -> Port {
        match self.pin_port / 32 {
            0 => Port::PortA,
            #[cfg(gpio_pb)]
            1 => Port::PortB,
            #[cfg(gpio_pc)]
            2 => Port::PortC,
            // SAFETY: Info::new and the device configuration ensure the port is valid.
            _ => unsafe { unreachable_unchecked() },
        }
    }

    #[inline]
    pub const fn block(&self) -> gpio::Gpio {
        match self.port() {
            Port::PortA => pac::GPIOA,
            #[cfg(gpio_pb)]
            Port::PortB => pac::GPIOB,
            #[cfg(gpio_pc)]
            Port::PortC => pac::GPIOC,
        }
    }
}

pub(crate) struct State {
    waker: AtomicWaker,
}

impl State {
    #[inline(always)]
    pub const fn new() -> Self {
        Self {
            waker: AtomicWaker::new(),
        }
    }
}

pub(crate) trait SealedPin {
    fn info() -> &'static Info;

    fn state() -> &'static State;

    #[inline]
    fn set_as_analog(&self) {
        let pincm = pac::IOMUX.pincm(Self::info().pincm_index());

        pincm.write(|w| {
            w.set_pf(DISCONNECT_PF);
            w.set_pipu(false);
            w.set_pipd(false);
        });
    }
}

pub(crate) fn init(gpio: gpio::Gpio) {
    gpio.gprcm().rstctl().write(|w| {
        w.set_resetstkyclr(true);
        w.set_resetassert(true);
        w.set_key(ResetKey::Key);
    });

    gpio.gprcm().pwren().write(|w| {
        w.set_enable(true);
        w.set_key(PwrenKey::Key);
    });

    gpio.evt_mode().modify(|w| {
        // The CPU will clear it's own interrupts
        w.set_cpu_cfg(EvtCfg::Software);
    });
}

#[cfg(all(gpioa_interrupt, gpioa_group))]
compile_error!("gpioa_interrupt and gpioa_group are mutually exclusive cfgs");
#[cfg(all(gpiob_interrupt, gpiob_group))]
compile_error!("gpiob_interrupt and gpiob_group are mutually exclusive cfgs");
