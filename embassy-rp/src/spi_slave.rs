//! Serial Peripheral Interface in slave mode.
use core::future::poll_fn;
use core::marker::PhantomData;
use core::mem::DropGuard;
use core::task::Poll;

use embassy_embedded_hal::SetConfig;
use embassy_hal_internal::Peri;
use embassy_sync::waitqueue::AtomicWaker;

use crate::dma::{Channel, ChannelInstance};
use crate::gpio::{Flex, Pin as GpioPin};
use crate::interrupt::typelevel::{Handler, Interrupt};
use crate::peripherals::{SPI0, SPI1};
use crate::spi::{Info, RxPin, TxPin, configure_pin_opt};
use crate::{RegExt, dma, interrupt, mode};

// RP2040 exposes the entire transfer-count register as a u32 (we use a conservative limit).
#[cfg(feature = "rp2040")]
const DMA_MAX_COUNT: usize = 0x0fff_ffff;
// Derive the count field's maximum from the PAC without including the mode bits.
#[cfg(feature = "_rp235x")]
const DMA_MAX_COUNT: usize = {
    let mut r = crate::pac::dma::regs::ChTransCount(0);
    r.set_count(u32::MAX);
    r.count() as usize
};

// Re-exports
pub use embedded_hal_02::spi::{Phase, Polarity};

pub use crate::spi::{ClkPin, CsPin};

/// SPI errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// RX FIFO overflowed or more bytes arrived than fit in the non-empty RX buffer.
    ReceiveOverrun,
    /// A buffer exceeds the driver's DMA transfer count limit.
    BufferTooLong,
    /// CS was low or changed before buffers were armed.
    NotReady,
    /// The master started a new transaction before the driver finished processing the previous one.
    ///
    /// The minimum time between transfers depends on the application running on this MCU.
    /// Getting this error means that the master should use a longer delay between transfers.
    Interrupted,
    /// A transfer was issued that is not supported by this driver.
    Unsupported,
}

/// SPI configuration.
///
/// Defaults to mode 1 with [Phase::CaptureOnSecondTransition] and [Polarity::IdleLow].
#[non_exhaustive]
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct Config {
    /// SPI phase.
    ///
    /// Use [Phase::CaptureOnSecondTransition] for multi-word transactions.
    ///
    /// [Phase::CaptureOnFirstTransition] requires CS to rise for each word.
    /// Issuing a transfer with more than one word results in [Error::Unsupported].
    pub phase: Phase,
    /// Polarity.
    pub polarity: Polarity,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            phase: Phase::CaptureOnSecondTransition,
            polarity: Polarity::IdleLow,
        }
    }
}

/// Serial Peripheral Interface in slave mode.
///
/// **Warning**: only a single SPI slave can be on the bus when using the RP2040 as SPI Slave:
/// the MISO TX driver is always-on and not toggled by nCS. (does not apply to RP2350)
pub struct SpiSlave<'d> {
    info: &'static Info,
    waker: &'static AtomicWaker,
    tx_dma: Option<Channel<'d, mode::Async>>,
    rx_dma: Option<Channel<'d, mode::Async>>,
    _pins: [Option<Flex<'d>>; 3],
    cs: SpiSlaveCs<'d>,
    phantom: PhantomData<&'d mut ()>,
}

impl<'d> SpiSlave<'d> {
    fn new_inner<T: Instance, Cs: CsPin<T>>(
        _spi: Peri<'d, T>,
        mut clk: Flex<'d>,
        mut mosi: Flex<'d>,
        mut miso: Option<Flex<'d>>,
        cs: Peri<'d, Cs>,
        tx_dma: Option<Channel<'d, mode::Async>>,
        rx_dma: Option<Channel<'d, mode::Async>>,
        irq: impl interrupt::typelevel::Binding<Cs::Interrupt, InterruptHandler<T, Cs>> + 'd,
        config: Config,
    ) -> Self {
        let p = T::info().regs;

        // Disable before selecting SPI slave mode.
        p.cr1().modify(|w| w.set_sse(false));

        // Clear the FIFOs.
        (T::info().reset_fn)();

        Self::apply_config(T::info(), &config);

        // Always enable DREQ signals -- harmless if DMA is not listening
        p.dmacr().write(|reg| {
            reg.set_rxdmae(true);
            reg.set_txdmae(true);
        });

        configure_pin_opt(Some(&mut clk), false);
        configure_pin_opt(Some(&mut mosi), false);
        configure_pin_opt(miso.as_mut(), true);

        Self {
            info: T::info(),
            waker: T::waker(),
            cs: SpiSlaveCs::new(cs, irq),
            tx_dma,
            rx_dma,
            _pins: [Some(clk), Some(mosi), miso],
            phantom: PhantomData,
        }
    }

    /// Apply SPI configuration (phase and polarity). Can only be applied while the driver is disabled.
    fn apply_config(info: &Info, config: &Config) {
        let p = info.regs;
        p.cr0().write(|w| {
            w.set_dss(0b0111); // 8bit
            w.set_spo(config.polarity == Polarity::IdleHigh);
            w.set_sph(config.phase == Phase::CaptureOnSecondTransition);
        });
        p.cr1().modify(|w| w.set_ms(true));
    }

    /// Disables SPI and clears RX, TX and receive-overrun state, preserving configuration.
    ///
    /// DMA must be stopped before calling.
    fn disable_and_clear_fifos(info: &Info) {
        let p = info.regs;

        p.cr1().modify(|w| w.set_sse(false));

        let saved_cr0 = p.cr0().read();
        let saved_cr1 = p.cr1().read();
        let saved_dmacr = p.dmacr().read();

        // Warning: for input pins Output Disable (OD) has been set.
        // When reset, the MS bit is cleared and these pins are configured as if the SPI is a Master.
        // Meaning without OD set, between the reset and writing cr1.ms, SCK and CS are output driven.

        // Reset clears both FIFOs and overrun state; SSP has no TX FIFO clear register.
        (info.reset_fn)();

        // Restore configuration, leaving SPI disabled.
        p.cr0().write_value(saved_cr0);
        p.cr1().write_value(saved_cr1);
        p.dmacr().write_value(saved_dmacr);
    }
}

impl<'d> SpiSlave<'d> {
    /// Create an SPI slave driver.
    pub fn new<T: Instance, TxDma: ChannelInstance, RxDma: ChannelInstance, Cs: CsPin<T>>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        miso: Peri<'d, impl MisoPin<T> + 'd>,
        cs: Peri<'d, Cs>,
        tx_dma: Peri<'d, TxDma>,
        rx_dma: Peri<'d, RxDma>,
        irq: impl interrupt::typelevel::Binding<TxDma::Interrupt, dma::InterruptHandler<TxDma>>
        + interrupt::typelevel::Binding<RxDma::Interrupt, dma::InterruptHandler<RxDma>>
        + interrupt::typelevel::Binding<Cs::Interrupt, InterruptHandler<T, Cs>>
        + 'd,
        config: Config,
    ) -> Self {
        Self::new_inner(
            spi,
            Flex::new_unconfigured(clk),
            Flex::new_unconfigured(mosi),
            Some(Flex::new_unconfigured(miso)),
            cs,
            Some(Channel::new(tx_dma, irq)),
            Some(Channel::new(rx_dma, irq)),
            irq,
            config,
        )
    }

    /// Create an SPI slave driver supporting reads only (MOSI only).
    pub fn new_rxonly<T: Instance, RxDma: ChannelInstance, Cs: CsPin<T>>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        cs: Peri<'d, Cs>,
        rx_dma: Peri<'d, RxDma>,
        irq: impl interrupt::typelevel::Binding<RxDma::Interrupt, dma::InterruptHandler<RxDma>>
        + interrupt::typelevel::Binding<Cs::Interrupt, InterruptHandler<T, Cs>>
        + 'd,
        config: Config,
    ) -> Self {
        Self::new_inner(
            spi,
            Flex::new_unconfigured(clk),
            Flex::new_unconfigured(mosi),
            None,
            cs,
            None,
            Some(Channel::new(rx_dma, irq)),
            irq,
            config,
        )
    }

    /// Sends data, discarding received data.
    ///
    /// See [Self::transfer] on how it operates and which error conditions apply.
    ///
    /// Does not return number of bytes clocked, as we require a read buffer to determine the number of bytes clocked (reliably).
    pub async fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.transfer(&mut [], data).await.map(|_| ())
    }

    /// Reads data without supplying TX bytes.
    ///
    /// See [Self::transfer] on how it operates and which error conditions apply.
    ///
    /// Waits until CS rises and returns number of bytes clocked.
    pub async fn read(&mut self, data: &mut [u8]) -> Result<usize, Error> {
        self.transfer(data, &[]).await
    }

    /// Simultaneously sends and receives.
    ///
    /// Waits until CS rises and returns the number of bytes received,
    /// or zero if the RX buffer is empty.
    ///
    /// RX and TX buffers do not need to be the same size.
    ///
    /// Returns [Error::BufferTooLong] if a buffer exceeds the driver's DMA transfer count limit.
    ///
    /// Will return an [Error::ReceiveOverrun] if the RX buffer is exceeded (unless the RX buffer is empty).
    ///
    /// Will transmit unspecified bytes if the TX buffer is exceeded (not defined by the peripheral).
    ///
    /// Will return an [Error::NotReady] if the transfer was not fully started,
    /// but the master already started the transaction by pulling CS low.
    ///
    /// Will return an [Error::Interrupted] if the transfer was started,
    /// but the master triggered a subsequent transaction before we finished our bookkeeping.
    ///
    /// Will return an [Error::Unsupported] when passing multibyte buffers to `rx` or `tx` when
    /// the phase [Phase::CaptureOnFirstTransition] is configured as the peripheral does not support it.
    ///
    /// Will return an [Error::Unsupported] when passing a non-empty slice for `tx`
    /// when the driver was constructed as `rxonly`.
    ///
    /// TX bytes will be clocked out regardless of an [Error::ReceiveOverrun].
    ///
    /// This function yields to the scheduler when [Error::NotReady] or [Error::Interrupted] occurs
    /// and a transfer is still ongoing, until the slave peripheral is no longer selected (nCS is high).
    ///
    /// This function is cancel-safe.
    pub async fn transfer(&mut self, rx: &mut [u8], tx: &[u8]) -> Result<usize, Error> {
        // Reject buffers whose lengths cannot be represented by DMA.
        if rx.len() > DMA_MAX_COUNT || tx.len() > DMA_MAX_COUNT {
            return Err(Error::BufferTooLong);
        }

        // Multi-byte transfer for [Phase::CaptureOnFirstTransition] is unsupported by the peripheral.
        if !self.info.regs.cr0().read().sph() && (rx.len() > 1 || tx.len() > 1) {
            return Err(Error::Unsupported);
        }

        // Write on an rxonly driver.
        if !tx.is_empty() && self.tx_dma.is_none() {
            return Err(Error::Unsupported);
        }

        match self.transfer_inner(rx, tx).await {
            Ok(count) => Ok(count),
            Err(e @ (Error::NotReady | Error::Interrupted)) => {
                // After the SPI and DMA have been stopped, wait for any ongoing transfer to clear.
                self.cs.wait_for_inactive().await;
                // Clear all latches so that subsequent calls to `transfer` have a clean slate.
                self.cs.clear_all_latches();
                Err(e)
            }
            Err(e) => Err(e),
        }
    }

    async fn transfer_inner(&mut self, rx: &mut [u8], tx: &[u8]) -> Result<usize, Error> {
        // Note(ordering): no DMA transfers must be running when this is dropped.
        let _cleanup = DropGuard::new((), |()| {
            Self::disable_and_clear_fifos(self.info);
        });

        // Clear whatever is in the FIFOs, if anything.
        Self::disable_and_clear_fifos(self.info);

        // Note(ordering): following block ensures DMA transfers are dropped before `_cleanup` is run.
        {
            // SAFETY: Buffers stay borrowed until both Transfer objects are dropped.
            // Arm RX before the SPI is started.
            let _rx_transfer = self.rx_dma.as_mut().map(|rx_dma| unsafe {
                rx_dma.read(
                    self.info.regs.dr().as_ptr() as *const u8,
                    rx as *mut [u8],
                    self.info.rx_dreq,
                    false,
                )
            });

            // Preflight check if a transfer was not already started.
            let cs_state = self.cs.state();
            if cs_state.falling || cs_state.rising || !cs_state.level {
                return Err(Error::NotReady);
            }

            // Enable IRQs to stop SPI peripheral ASAP.
            self.cs.configure_edge_irqs();

            // Start the SPI peripheral.
            self.info.regs.cr1().modify(|w| w.set_sse(true));

            // SAFETY: TX remains borrowed through DMA shutdown, as for RX above.
            // Arm TX only after the SPI is started.
            let _tx_transfer = self.tx_dma.as_mut().map(|tx_dma| unsafe {
                tx_dma.write(
                    tx as *const [u8],
                    self.info.regs.dr().as_ptr() as *mut u8,
                    self.info.tx_dreq,
                    false,
                )
            });

            // Note(ordering): declared after the transfers so SPI stops before their abort-on-drop
            // cleanup, including on cancellation and early errors.
            let _stop_spi = DropGuard::new((), |()| self.info.regs.cr1().modify(|w| w.set_sse(false)));

            // Final check if a transfer was not already started.
            let cs_state = self.cs.state();
            if cs_state.falling || cs_state.rising || !cs_state.level {
                return Err(Error::NotReady);
            }

            // From now on, a transfer may be started by pulling CS low.

            let mut started = false;
            poll_fn(|cx| {
                self.waker.register(cx.waker());

                if !started {
                    let cs_state = self.cs.state();
                    if cs_state.falling {
                        self.cs.clear_latch(CsLatch::Falling);
                        started = true;
                    }
                }

                if started {
                    let cs_state = self.cs.state(); // Fresh state
                    // If both falling edges shared one latch, CS low after a rise still reveals the next transfer.
                    if cs_state.falling || (cs_state.rising && !cs_state.level) {
                        // It is unclear if our buffers now have been contaminated with bytes from the next transfer.
                        return Poll::Ready(Err(Error::Interrupted));
                    }

                    if cs_state.rising {
                        // Transfer was completed successfully.
                        self.cs.clear_latch(CsLatch::Rising);
                        return Poll::Ready(Ok(()));
                    }
                }

                // Configure IRQ that will wake us.
                self.cs.configure_edge_irqs();

                Poll::Pending
            })
            .await?;

            // SPI and DMA transfers are dropped here.
        }

        let mut count = self
            .rx_dma
            .as_ref()
            .map(|rx_dma| rx_dma.write_addr().wrapping_sub(rx.as_ptr() as u32) as usize)
            .unwrap_or(0);

        // Disabling the SPI also deasserts its DMA requests.
        // If anything is left in the RX fifo, try to move it out.
        while count < rx.len() && self.info.regs.sr().read().rne() {
            rx[count] = self.info.regs.dr().read().data() as u8;
            count += 1;
        }

        // Check for overruns, but only if we have a receive buffer.
        // Bytes are left in the RX fifo, or an actual FIFO overrun.
        if !rx.is_empty() && (self.info.regs.ris().read().rorris() || self.info.regs.sr().read().rne()) {
            return Err(Error::ReceiveOverrun);
        }

        Ok(count)
    }
}

impl Drop for SpiSlave<'_> {
    fn drop(&mut self) {
        self.info.regs.dmacr().write(|w| {
            w.set_rxdmae(false);
            w.set_txdmae(false);
        });
        self.info.regs.cr1().modify(|w| w.set_sse(false));

        let (pin_group, pin_num_in_group) = self.cs.group_idx();
        self.cs.pin.pin_number().int_proc().inte(pin_group).write_clear(|w| {
            w.set_edge_high(pin_num_in_group, true);
            w.set_edge_low(pin_num_in_group, true);
            w.set_level_high(pin_num_in_group, true);
        });
    }
}

impl<'d> SetConfig for SpiSlave<'d> {
    type Config = Config;
    type ConfigError = core::convert::Infallible;
    fn set_config(&mut self, config: &Self::Config) -> Result<(), Self::ConfigError> {
        // Note: sse is guaranteed to be disabled here,
        // as we only enable it for a transfer.
        Self::apply_config(self.info, config);
        Ok(())
    }
}

/// MISO pin.
pub trait MisoPin<T: Instance>: GpioPin {}
/// MOSI pin.
pub trait MosiPin<T: Instance>: GpioPin {}

impl<T, I: Instance> MisoPin<I> for T where T: TxPin<I> {}
impl<T, I: Instance> MosiPin<I> for T where T: RxPin<I> {}

trait SealedInstance: crate::spi::Instance {
    fn waker() -> &'static AtomicWaker;
}

/// SPI slave instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance {}

macro_rules! impl_instance {
    ($inst:ident) => {
        impl SealedInstance for $inst {
            fn waker() -> &'static AtomicWaker {
                static WAKER: AtomicWaker = AtomicWaker::new();
                &WAKER
            }
        }

        impl Instance for $inst {}
    };
}

impl_instance!(SPI0);
impl_instance!(SPI1);

/// Interrupt handler for an SPI [Instance] and the configured [CsPin].
///
/// Binds to the IO interrupt for the configured pin.
///
/// The handler only services its own pin, so the same interrupt can also be
/// bound to [`crate::gpio::InterruptHandler`] for other pins.
///
/// Do not bind it to multiple handlers for the same pin.
pub struct InterruptHandler<I: Instance, T: CsPin<I>> {
    _phantom: PhantomData<(I, T)>,
}

impl<I: Instance, T: CsPin<I>> Handler<T::Interrupt> for InterruptHandler<I, T> {
    unsafe fn on_interrupt() {
        let pin = T::PIN_NUMBER;
        let idx = pin.pin() as usize;
        let pin_group = idx / 8;
        let pin_num_in_group = idx % 8;

        let status = pin.int_proc().ints(pin_group).read();
        let edge_high = status.edge_high(pin_num_in_group);
        let edge_low = status.edge_low(pin_num_in_group);
        let level_high = status.level_high(pin_num_in_group);

        pin.int_proc().inte(pin_group).write_clear(|w| {
            w.set_edge_high(pin_num_in_group, edge_high);
            w.set_edge_low(pin_num_in_group, edge_low);
            w.set_level_high(pin_num_in_group, level_high);
        });

        // When transfer completes stop the SPI peripheral ASAP.
        // This prevents a second SPI master transfer from getting written into our buffer. (it gets ignored instead)
        // Covers an edge-case where a second transfer fully completes before async task gets scheduled.
        if edge_high {
            I::info().regs.cr1().modify(|w| w.set_sse(false));
        }

        if edge_high || edge_low || level_high {
            I::waker().wake();
        }
    }
}

#[derive(Clone, Copy)]
struct CsState {
    /// Latched edge high (rising) interrupt.
    rising: bool,

    /// Latched edge low (falling) interrupt.
    falling: bool,

    /// Unlatched current level.
    level: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum CsLatch {
    Falling,
    Rising,
}

struct SpiSlaveCs<'d> {
    pin: Flex<'d>,
    waker: &'static AtomicWaker,
}

impl<'d> SpiSlaveCs<'d> {
    /// Construct a driver for the Cs pin of a SPI slave.
    ///
    /// The SPI slave peripheral must not yet be enabled when instantiating this driver.
    ///
    /// The pin's interrupt must be bound to [`InterruptHandler`] for this pin. It is enabled in the
    /// NVIC of the core this runs on, so wait on the pin from that core.
    pub fn new<I: Instance, P: CsPin<I>>(
        pin: Peri<'d, P>,
        _irq: impl interrupt::typelevel::Binding<P::Interrupt, InterruptHandler<I, P>> + 'd,
    ) -> Self {
        let mut pin = Flex::new_unconfigured(pin);
        configure_pin_opt(Some(&mut pin), false);

        let res = Self { pin, waker: I::waker() };

        // Clear potentially old state.
        res.clear_latch(CsLatch::Falling);
        res.clear_latch(CsLatch::Rising);

        // Do not configure IRQ until we are preparing a transfer.

        // But enable IRQ globally.
        unsafe { P::Interrupt::enable() };

        res
    }

    fn group_idx(&self) -> (usize, usize) {
        let idx = self.pin.pin_number().pin() as usize;
        let pin_group = idx / 8;
        let pin_num_in_group = idx % 8;
        (pin_group, pin_num_in_group)
    }

    pub fn state(&self) -> CsState {
        let (pin_group, pin_num_in_group) = self.group_idx();
        let intr = self.pin.pin_number().io().intr(pin_group).read();
        CsState {
            rising: intr.edge_high(pin_num_in_group),
            falling: intr.edge_low(pin_num_in_group),
            level: intr.level_high(pin_num_in_group),
        }
    }

    pub fn clear_latch(&self, latch: CsLatch) {
        let (pin_group, pin_num_in_group) = self.group_idx();
        self.pin.pin_number().io().intr(pin_group).write(|w| {
            w.set_edge_high(pin_num_in_group, latch == CsLatch::Rising);
            w.set_edge_low(pin_num_in_group, latch == CsLatch::Falling);
        })
    }

    pub fn clear_all_latches(&self) {
        let (pin_group, pin_num_in_group) = self.group_idx();
        self.pin.pin_number().io().intr(pin_group).write(|w| {
            w.set_edge_high(pin_num_in_group, true);
            w.set_edge_low(pin_num_in_group, true);
        })
    }

    pub fn configure_edge_irqs(&self) {
        let (pin_group, pin_num_in_group) = self.group_idx();
        self.pin.pin_number().int_proc().inte(pin_group).write_set(|w| {
            w.set_edge_high(pin_num_in_group, true);
            w.set_edge_low(pin_num_in_group, true);
        });
    }

    pub fn configure_level_irq(&self) {
        let (pin_group, pin_num_in_group) = self.group_idx();
        self.pin.pin_number().int_proc().inte(pin_group).write_set(|w| {
            w.set_level_high(pin_num_in_group, true);
        });
    }

    /// Wait until no transfer is active, indicated by a high nCS.
    pub async fn wait_for_inactive(&mut self) {
        poll_fn(|cx| {
            self.waker.register(cx.waker());

            let cs_state = self.state();
            if cs_state.level {
                return Poll::Ready(());
            }

            // Configure IRQ that will wake us.
            self.configure_level_irq();

            Poll::Pending
        })
        .await
    }
}
