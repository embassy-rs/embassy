//! Direct Memory Access (DMA)
#![macro_use]

#[cfg(any(bdma, dma, mdma))]
mod dma_bdma;

#[cfg(any(bdma, dma, mdma))]
pub use dma_bdma::*;

#[cfg(any(gpdma, lpdma))]
pub(crate) mod gpdma;
#[cfg(any(gpdma, lpdma))]
pub use gpdma::linked_list::{Item, ItemConfig, LinearItem, LinearItemConfig, LinkedListItem, RunMode, Table};
#[cfg(any(gpdma, lpdma))]
pub use gpdma::ringbuffered::*;
#[cfg(gpdma2d)]
pub use gpdma::two_d::{TwoDConfig, TwoDItem};
#[cfg(any(gpdma, lpdma))]
pub use gpdma::*;

#[cfg(dmamux)]
mod dmamux;
#[cfg(dmamux)]
pub(crate) use dmamux::*;

mod util;
pub(crate) use util::*;

pub(crate) mod ringbuffer;
pub mod word;

use core::marker::PhantomData;

use embassy_hal_internal::{Peri, PeripheralType};

use crate::_generated::DmaChannel;
use crate::interrupt;

/// The direction of a DMA transfer.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Dir {
    /// Transfer from memory to a peripheral.
    MemoryToPeripheral,
    /// Transfer from a peripheral to memory.
    PeripheralToMemory,
    /// Transfer from memory to another memory address.
    MemoryToMemory,
}

/// Which pointer in the transfer to increment.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Increment {
    /// DMA will not increment either of the addresses.
    None,
    /// DMA will increment the peripheral address.
    Peripheral,
    /// DMA will increment the memory address.
    Memory,
    /// DMA will increment both peripheral and memory addresses simultaneously.
    Both,
}

/// DMA request type alias. (also known as DMA channel number in some chips)
#[cfg(any(dma_v2, bdma_v2, gpdma, dmamux, lpdma))]
pub type Request = u8;
/// DMA request type alias. (also known as DMA channel number in some chips)
#[cfg(not(any(dma_v2, bdma_v2, gpdma, dmamux, lpdma)))]
pub type Request = ();

/// Ring buffer error.
#[derive(Debug, Eq, PartialEq, Copy, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum RingBufferError {
    /// Overrun error
    Overrun,
}

impl From<ringbuffer::Error> for RingBufferError {
    fn from(e: ringbuffer::Error) -> Self {
        if e == ringbuffer::Error::DmaUnsynced {
            error!("Ring buffer broken invariants detected!");
        }
        Self::Overrun
    }
}

/// DMA channel driver
pub struct Channel<'d> {
    pub(crate) channel: DmaChannel,
    /// Trigger source (`TRIGSEL`).
    #[cfg(any(gpdma, lpdma))]
    trigger: Option<u8>,
    phantom: PhantomData<&'d ()>,
}

impl<'d> Channel<'d> {
    /// Create a new DMA channel driver.
    pub fn new<T: ChannelInstance>(
        _ch: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, crate::dma::InterruptHandler<T>> + 'd,
    ) -> Self {
        Self {
            channel: T::CHANNEL,
            #[cfg(any(gpdma, lpdma))]
            trigger: None,
            phantom: PhantomData,
        }
    }

    /// Create a new DMA channel driver, with a hardware trigger source.
    ///
    /// The source is one of the `triggers` of the channel's DMA controller. Transfers only wait
    /// for it if their [`TransferOptions::trigger`] or [`ItemConfig::trigger`] says so.
    #[cfg(any(gpdma, lpdma))]
    pub fn new_triggered<T: ChannelInstance>(
        ch: Peri<'d, T>,
        irq: impl interrupt::typelevel::Binding<T::Interrupt, crate::dma::InterruptHandler<T>> + 'd,
        trigger: T::Trigger,
    ) -> Self {
        let mut this = Self::new(ch, irq);
        this.trigger = Some(trigger.into());
        this
    }

    /// Reborrow the channel, allowing it to be used in multiple places.
    pub fn reborrow(&mut self) -> Channel<'_> {
        Channel {
            channel: self.channel,
            #[cfg(any(gpdma, lpdma))]
            trigger: self.trigger,
            phantom: PhantomData,
        }
    }

    pub(crate) unsafe fn clone_unchecked(&self) -> Channel<'d> {
        Channel {
            channel: self.channel,
            #[cfg(any(gpdma, lpdma))]
            trigger: self.trigger,
            phantom: PhantomData,
        }
    }
}

pub(crate) trait SealedChannelInstance {
    const CHANNEL: DmaChannel;
}

/// DMA channel.
#[allow(private_bounds)]
pub trait ChannelInstance: SealedChannelInstance + PeripheralType + 'static {
    /// The interrupt type for this DMA channel.
    type Interrupt: interrupt::typelevel::Interrupt;
    /// Sources that can trigger the transfers of this DMA channel.
    #[cfg(any(gpdma, lpdma))]
    type Trigger: Into<u8>;
}

#[cfg(gpdma2d)]
pub(crate) trait SealedTwoDChannelInstance {}

/// DMA channel with 2D addressing capability (block repeat with address offsets).
///
/// This trait is only implemented for GPDMA channels that support 2D transfers.
/// Use it as a bound to require a 2D-capable channel at compile time.
#[cfg(gpdma2d)]
#[allow(private_bounds)]
pub trait TwoDChannelInstance: ChannelInstance + SealedTwoDChannelInstance {}

/// DMA interrupt handler.
#[allow(private_bounds)]
pub struct InterruptHandler<T: ChannelInstance> {
    _marker: PhantomData<T>,
}

impl<T: ChannelInstance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        on_irq(T::CHANNEL)
    }
}

macro_rules! dma_channel_impl {
    ($channel_peri:ident, $irq:ty $(, $trigger:ty)?) => {
        impl crate::dma::SealedChannelInstance for crate::peripherals::$channel_peri {
            const CHANNEL: crate::_generated::DmaChannel = crate::_generated::DmaChannel::$channel_peri;
        }

        impl crate::dma::ChannelInstance for crate::peripherals::$channel_peri {
            type Interrupt = $irq;
            $(type Trigger = $trigger;)?
        }
    };
}

#[cfg(gpdma2d)]
macro_rules! dma_channel_2d_impl {
    ($channel_peri:ident) => {
        impl crate::dma::SealedTwoDChannelInstance for crate::peripherals::$channel_peri {}
        impl crate::dma::TwoDChannelInstance for crate::peripherals::$channel_peri {}
    };
}

const CHANNEL_COUNT: usize = crate::_generated::DMA_CHANNELS.len();
static STATE: [ChannelState; CHANNEL_COUNT] = [ChannelState::NEW; CHANNEL_COUNT];

pub(crate) fn info(channel: DmaChannel) -> &'static ChannelInfo {
    &crate::_generated::DMA_CHANNELS[channel as usize]
}

// safety: must be called only once at startup
pub(crate) unsafe fn init(
    cs: critical_section::CriticalSection,
    #[cfg(bdma)] bdma_priority: interrupt::Priority,
    #[cfg(dma)] dma_priority: interrupt::Priority,
    #[cfg(any(gpdma, lpdma))] gpdma_priority: interrupt::Priority,
    #[cfg(mdma)] mdma_priority: interrupt::Priority,
) {
    #[cfg(any(dma, bdma))]
    dma_bdma::init(
        cs,
        #[cfg(dma)]
        dma_priority,
        #[cfg(bdma)]
        bdma_priority,
        #[cfg(mdma)]
        mdma_priority,
    );
    #[cfg(any(gpdma, lpdma))]
    gpdma::init(cs, gpdma_priority);
    #[cfg(dmamux)]
    dmamux::init(cs);
}
