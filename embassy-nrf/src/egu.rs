//! EGU driver.
//!
//! The event generator driver provides a higher level API for task triggering
//! and events to use with PPI.

#![macro_use]

use core::future::{Future, poll_fn};
use core::marker::PhantomData;
use core::task::Poll;

use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;

use crate::interrupt::typelevel::{Binding, Handler, Interrupt};
use crate::mode::{Async, Blocking, Mode};
use crate::pac;
use crate::ppi::{Event, Task};

/// Per-channel EGU interrupt handler.
pub struct InterruptHandler<C: Channel> {
    _phantom: PhantomData<C>,
}

impl<C: Channel> Handler<C::Interrupt> for InterruptHandler<C> {
    unsafe fn on_interrupt() {
        let r = C::regs();
        if r.events_triggered(C::NUMBER).read() != 0 && r.inten().read().triggered(C::NUMBER) {
            r.intenclr().write(|w| w.set_triggered(C::NUMBER, true));
            C::waker().wake();
        }
    }
}

/// Represents an EGU channel.
pub struct Egu<'d, M: Mode = Blocking> {
    ch: ChannelNumber,
    waker: M::IfAsync<&'static AtomicWaker>,
    _phantom: PhantomData<(&'d mut (), M)>,
}

impl<'d> Egu<'d, Blocking> {
    /// Create a new EGU channel instance in blocking mode.
    pub fn new<C: Channel>(ch: Peri<'d, C>) -> Self {
        Self {
            ch: ChannelNumber::new(ch),
            waker: (),
            _phantom: PhantomData,
        }
    }

    /// Enable interrupts for this channel.
    pub fn enable_interrupt(&mut self) {
        self.ch
            .regs()
            .intenset()
            .write(|w| w.set_triggered(self.ch.number(), true));
    }

    /// Disable interrupts for this channel.
    pub fn disable_interrupt(&mut self) {
        self.ch
            .regs()
            .intenclr()
            .write(|w| w.set_triggered(self.ch.number(), true));
    }
}

impl<'d> Egu<'d, Async> {
    /// Create a new EGU channel instance in async mode.
    pub fn new_async<C: Channel>(ch: Peri<'d, C>, _irq: impl Binding<C::Interrupt, InterruptHandler<C>> + 'd) -> Self {
        unsafe { C::Interrupt::enable() };
        Self {
            ch: ChannelNumber::new(ch),
            waker: C::waker(),
            _phantom: PhantomData,
        }
    }

    /// Wait for the triggered event.
    ///
    /// Event is cleared when the future is created.
    pub fn wait(&mut self) -> impl Future<Output = ()> {
        let r = self.ch.regs();
        let num = self.ch.number();
        let waker = self.waker;

        r.events_triggered(num).write_value(0);
        r.intenset().write(|w| w.set_triggered(num, true));

        poll_fn(move |cx| {
            waker.register(cx.waker());

            if r.events_triggered(num).read() != 0 {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
    }
}

impl<'d, M: Mode> Egu<'d, M> {
    /// Get task for this channel to use with PPI.
    pub fn task(&self) -> Task<'d> {
        Task::from_reg(self.ch.regs().tasks_trigger(self.ch.number()))
    }

    /// Get event for this channel to use with PPI.
    pub fn event(&self) -> Event<'d> {
        Event::from_reg(self.ch.regs().events_triggered(self.ch.number()))
    }

    /// Manually trigger the channel.
    pub fn trigger(&mut self) {
        self.ch.regs().tasks_trigger(self.ch.number()).write_value(1);
    }
}

impl<'d, M: Mode> Drop for Egu<'d, M> {
    fn drop(&mut self) {
        self.ch
            .regs()
            .intenclr()
            .write(|w| w.set_triggered(self.ch.number(), true));
    }
}

// =======================

pub(crate) trait SealedChannel {
    const NUMBER: usize;

    fn regs() -> pac::egu::Egu;

    fn waker() -> &'static AtomicWaker;
}

/// Interface for EGU channels.
#[allow(private_bounds)]
pub trait Channel: PeripheralType + SealedChannel + Sized + 'static {
    /// Interrupt of the EGU instance this channel belongs to.
    type Interrupt: Interrupt;

    /// Get the channel number.
    fn number(&self) -> usize {
        Self::NUMBER
    }
}

#[derive(Clone, Copy)]
struct ChannelNumber {
    number: u8,
    regs: pac::egu::Egu,
}

impl ChannelNumber {
    fn new<C: Channel>(_ch: Peri<'_, C>) -> Self {
        Self {
            number: C::NUMBER as u8,
            regs: C::regs(),
        }
    }

    fn number(self) -> usize {
        self.number as usize
    }

    fn regs(self) -> pac::egu::Egu {
        self.regs
    }
}

macro_rules! impl_egu_channel {
    ($type:ident, $inst:ident, $number:expr, $irq:ident) => {
        impl crate::egu::SealedChannel for peripherals::$type {
            const NUMBER: usize = $number;

            fn regs() -> pac::egu::Egu {
                pac::$inst
            }

            fn waker() -> &'static embassy_sync::waitqueue::AtomicWaker {
                static WAKER: embassy_sync::waitqueue::AtomicWaker = embassy_sync::waitqueue::AtomicWaker::new();
                &WAKER
            }
        }
        impl crate::egu::Channel for peripherals::$type {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
}
