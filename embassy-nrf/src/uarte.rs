//! Universal Asynchronous Receiver Transmitter (UART) driver.
//!
//! The UART driver is provided in two flavors - this one and also [crate::buffered_uarte::BufferedUarte].
//! The [Uarte] here is useful for those use-cases where reading the UARTE peripheral is
//! exclusively awaited on. If the [Uarte] is required to be awaited on with some other future,
//! for example when using `futures_util::future::select`, then you should consider
//! [crate::buffered_uarte::BufferedUarte] so that reads may continue while processing these
//! other futures. If you do not then you may lose data between reads.
//!
//! An advantage of the [Uarte] has over [crate::buffered_uarte::BufferedUarte] is that less
//! memory may be used given that buffers are passed in directly to its read and write
//! methods.

#![macro_use]

use core::future::poll_fn;
use core::marker::PhantomData;
use core::mem::DropGuard;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering, compiler_fence};
use core::task::Poll;

use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;
// Re-export SVD variants to allow user to directly set values.
#[cfg(not(feature = "nrf52832"))]
pub use pac::uarte::vals::ConfigStop as StopBits;

use crate::chip::FORCE_COPY_BUFFER_SIZE;
use crate::gpio::{self, DISCONNECTED, Flex, OutputDrive, PselBits, convert_drive};
use crate::interrupt::typelevel::Interrupt;
use crate::mode::{Async, Blocking, Mode};
use crate::pac::gpio::vals as gpiovals;
use crate::pac::uarte::regs::RxMaxcnt;
use crate::pac::uarte::vals;
use crate::ppi::{ConfigurableChannel, Event, Ppi, Task};
use crate::timer::{Frequency, Instance as TimerInstance, Timer};
use crate::util::slice_in_ram_or;
use crate::{interrupt, pac};

/// The maximum buffer size (in bytes) that the UARTE EasyDMA can transfer in one operation.
pub const DMA_SIZE: usize = crate::util::easy_dma_max!(RxMaxcnt, set_maxcnt, maxcnt);

/// Idle time, in bits, that ends [`UarteRx::read_until_idle`]: two bytes' worth (a start bit,
/// 8 data bits, and a stop bit), the same as [`UarteRxWithIdle::read_until_idle`].
#[cfg(feature = "_nrf54l")]
pub const IDLE_TIMEOUT_BITS: u16 = 20;

/// UARTE config.
#[derive(Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Config {
    /// Parity bit.
    pub parity: Parity,
    /// Baud rate, in bits per second.
    ///
    /// The UARTE divides its clock by an integer to get the bit time, so the actual baud rate
    /// is the closest one the hardware can produce. Most UARTEs are clocked at 16 MHz and
    /// support up to 1 Mbaud. On nRF54L, UARTE00 is clocked at the CPU frequency and supports
    /// up to 4 Mbaud.
    pub baudrate: u32,
    /// Number of stop bits.
    #[cfg(not(feature = "nrf52832"))]
    pub stop_bits: StopBits,
    /// Number of data bits.
    #[cfg(feature = "_nrf54l")]
    pub data_bits: DataBits,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            parity: Parity::ParityNone,
            baudrate: 115_200,
            #[cfg(not(feature = "nrf52832"))]
            stop_bits: StopBits::One,
            #[cfg(feature = "_nrf54l")]
            data_bits: DataBits::Eight,
        }
    }
}

/// Parity bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Parity {
    /// No parity.
    ParityNone,
    /// Even parity.
    ParityEven,
    /// Odd parity.
    #[cfg(any(
        feature = "nrf52820",
        feature = "nrf52833",
        feature = "_nrf5340",
        feature = "_nrf54l"
    ))]
    ParityOdd,
}

/// Number of data bits in a frame.
///
/// FRAMESIZE's 9-bit mode is not supported: it is the UARTE's address (multidrop) mode, and the
/// driver's byte buffers can't hold a ninth data bit.
#[cfg(feature = "_nrf54l")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum DataBits {
    /// 4 data bits.
    Four,
    /// 5 data bits.
    Five,
    /// 6 data bits.
    Six,
    /// 7 data bits.
    Seven,
    /// 8 data bits.
    Eight,
}

#[cfg(feature = "_nrf54l")]
impl DataBits {
    fn framesize(self) -> vals::Framesize {
        match self {
            Self::Four => vals::Framesize::_4bit,
            Self::Five => vals::Framesize::_5bit,
            Self::Six => vals::Framesize::_6bit,
            Self::Seven => vals::Framesize::_7bit,
            Self::Eight => vals::Framesize::_8bit,
        }
    }
}

bitflags::bitflags! {
    /// Error source flags
    pub(crate) struct ErrorSource: u32 {
        /// Buffer overrun
        const OVERRUN = 0x01;
        /// Parity error
        const PARITY = 0x02;
        /// Framing error
        const FRAMING = 0x04;
        /// Break condition
        const BREAK = 0x08;
    }
}

impl ErrorSource {
    #[inline]
    fn check(self) -> Result<(), Error> {
        if self.contains(ErrorSource::OVERRUN) {
            Err(Error::Overrun)
        } else if self.contains(ErrorSource::PARITY) {
            Err(Error::Parity)
        } else if self.contains(ErrorSource::FRAMING) {
            Err(Error::Framing)
        } else if self.contains(ErrorSource::BREAK) {
            Err(Error::Break)
        } else {
            Ok(())
        }
    }
}

/// UART error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// Buffer was too long.
    BufferTooLong,
    /// The buffer is not in data RAM. It's most likely in flash, and nRF's DMA cannot access flash.
    BufferNotInRAM,
    /// Framing Error
    Framing,
    /// Parity Error
    Parity,
    /// Buffer Overrun
    Overrun,
    /// Break condition
    Break,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BufferTooLong => f.write_str("buffer was too long"),
            Self::BufferNotInRAM => {
                f.write_str("buffer not in RAM: buffer is likely in flash which nRF DMA cannot access")
            }
            Self::Framing => f.write_str("framing error"),
            Self::Parity => f.write_str("parity error"),
            Self::Overrun => f.write_str("buffer overrun"),
            Self::Break => f.write_str("break condition"),
        }
    }
}

impl core::error::Error for Error {}

/// UARTE config error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum ConfigError {
    /// The baud rate is below the slowest one the UARTE can produce from its clock.
    BaudrateTooLow,
    /// The baud rate is above the fastest one the UARTE supports.
    BaudrateTooHigh,
}

impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BaudrateTooLow => f.write_str("baud rate too low"),
            Self::BaudrateTooHigh => f.write_str("baud rate too high"),
        }
    }
}

impl core::error::Error for ConfigError {}

/// Interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _phantom: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let r = T::regs();
        let s = T::state();

        let endrx = r.events_dma().rx().end().read();
        let error = r.events_error().read();
        let rxto = r.events_rxto().read();
        if endrx != 0 || error != 0 || rxto != 0 {
            s.rx_waker.wake();
            if endrx != 0 {
                r.intenclr().write(|w| w.set_dmarxend(true));
            }
            if error != 0 {
                r.intenclr().write(|w| w.set_error(true));
            }
            if rxto != 0 {
                r.intenclr().write(|w| w.set_rxto(true));
            }
        }
        if r.events_dma().tx().end().read() != 0 {
            s.tx_waker.wake();
            r.intenclr().write(|w| w.set_dmatxend(true));
        }
    }
}

/// UARTE driver.
pub struct Uarte<'d, M: Mode> {
    tx: UarteTx<'d, M>,
    rx: UarteRx<'d, M>,
}

/// Transmitter part of the UARTE driver.
///
/// This can be obtained via [`Uarte::split`], or created directly.
pub struct UarteTx<'d, M: Mode> {
    r: pac::uarte::Uarte,
    state: &'static State,
    _p: PhantomData<(&'d (), M)>,
}

/// Receiver part of the UARTE driver.
///
/// This can be obtained via [`Uarte::split`], or created directly.
pub struct UarteRx<'d, M: Mode> {
    r: pac::uarte::Uarte,
    state: &'static State,
    clk: u32,
    _p: PhantomData<(&'d (), M)>,
}

impl<'d> Uarte<'d, Async> {
    /// Create a new UARTE without hardware flow control
    pub fn new<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        rxd: Peri<'d, impl RxPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let this = Self::new_inner(uarte, Flex::new(txd), Flex::new(rxd), None, None, config)?;
        enable_irq::<T>();
        Ok(this)
    }

    /// Create a new UARTE with hardware flow control (RTS/CTS)
    pub fn new_with_rtscts<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        rxd: Peri<'d, impl RxPin<T>>,
        cts: Peri<'d, impl CtsPin<T>>,
        rts: Peri<'d, impl RtsPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let this = Self::new_inner(
            uarte,
            Flex::new(txd),
            Flex::new(rxd),
            Some(Flex::new(cts)),
            Some(Flex::new(rts)),
            config,
        )?;
        enable_irq::<T>();
        Ok(this)
    }

    /// Read bytes until the buffer is filled.
    pub async fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.rx.read(buffer).await
    }

    /// Read bytes until the buffer is filled, or the line becomes idle.
    ///
    /// Returns the amount of bytes read.
    #[cfg(feature = "_nrf54l")]
    pub async fn read_until_idle(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        self.rx.read_until_idle(buffer).await
    }

    /// Flush the RX FIFO to RAM without activating the receiver.
    pub async fn flush_rx(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        self.rx.flush_rx(buffer).await
    }

    /// Write all bytes in the buffer.
    pub async fn write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.tx.write(buffer).await
    }

    /// Same as [`write`](Uarte::write) but will fail instead of copying data into RAM. Consult the module level documentation to learn more.
    pub async fn write_from_ram(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.tx.write_from_ram(buffer).await
    }
}

impl<'d> Uarte<'d, Blocking> {
    /// Create a new blocking UARTE without hardware flow control
    pub fn new_blocking<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        rxd: Peri<'d, impl RxPin<T>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(uarte, Flex::new(txd), Flex::new(rxd), None, None, config)
    }

    /// Create a new blocking UARTE with hardware flow control (RTS/CTS)
    pub fn new_blocking_with_rtscts<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        rxd: Peri<'d, impl RxPin<T>>,
        cts: Peri<'d, impl CtsPin<T>>,
        rts: Peri<'d, impl RtsPin<T>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            uarte,
            Flex::new(txd),
            Flex::new(rxd),
            Some(Flex::new(cts)),
            Some(Flex::new(rts)),
            config,
        )
    }
}

impl<'d, M: Mode> Uarte<'d, M> {
    fn new_inner<T: Instance>(
        _uarte: Peri<'d, T>,
        txd: Flex<'d>,
        rxd: Flex<'d>,
        cts: Option<Flex<'d>>,
        rts: Option<Flex<'d>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let r = T::regs();
        let clk = T::clk();

        let hardware_flow_control = match (rts.is_some(), cts.is_some()) {
            (false, false) => false,
            (true, true) => true,
            _ => panic!("RTS and CTS pins must be either both set or none set."),
        };
        configure(r, config, hardware_flow_control, clk)?;
        configure_rx_pins(r, rxd, rts);
        configure_tx_pins(r, txd, cts);

        r.enable().write(|w| w.set_enable(vals::Enable::Enabled));

        let s = T::state();
        s.tx_rx_refcount.store(2, Ordering::Relaxed);
        s.rx_on.store(false, Ordering::Relaxed);

        Ok(Self {
            tx: UarteTx {
                r: T::regs(),
                state: T::state(),
                _p: PhantomData,
            },
            rx: UarteRx {
                r: T::regs(),
                state: T::state(),
                clk,
                _p: PhantomData,
            },
        })
    }

    /// Split the Uarte into the transmitter and receiver parts.
    ///
    /// This is useful to concurrently transmit and receive from independent tasks.
    pub fn split(self) -> (UarteTx<'d, M>, UarteRx<'d, M>) {
        (self.tx, self.rx)
    }

    /// Split the UART in transmitter and receiver parts, by reference.
    ///
    /// The returned halves borrow from `self`, so you can drop them and go back to using
    /// the "un-split" `self`. This allows temporarily splitting the UART.
    pub fn split_ref(&mut self) -> (UarteTx<'_, M>, UarteRx<'_, M>) {
        (self.tx.reborrow(), self.rx.reborrow())
    }

    /// Split the Uarte into the transmitter and receiver with idle support parts.
    ///
    /// This is useful to concurrently transmit and receive from independent tasks.
    pub fn split_with_idle<U: TimerInstance>(
        self,
        timer: Peri<'d, U>,
        ppi_ch1: Peri<'d, impl ConfigurableChannel + 'd>,
        ppi_ch2: Peri<'d, impl ConfigurableChannel + 'd>,
    ) -> (UarteTx<'d, M>, UarteRxWithIdle<'d, M>) {
        (self.tx, self.rx.with_idle(timer, ppi_ch1, ppi_ch2))
    }

    /// Return the endtx event for use with PPI
    pub fn event_endtx(&self) -> Event<'_> {
        let r = self.tx.r;
        Event::from_reg(r.events_dma().tx().end())
    }

    /// Read bytes until the buffer is filled.
    pub fn blocking_read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.rx.blocking_read(buffer)
    }

    /// Flush the RX FIFO to RAM without activating the receiver.
    pub fn blocking_flush_rx(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        self.rx.blocking_flush_rx(buffer)
    }

    /// Write all bytes in the buffer.
    pub fn blocking_write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.tx.blocking_write(buffer)
    }

    /// Same as [`blocking_write`](Uarte::blocking_write) but will fail instead of copying data into RAM. Consult the module level documentation to learn more.
    pub fn blocking_write_from_ram(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.tx.blocking_write_from_ram(buffer)
    }
}

pub(crate) fn enable_irq<T: Instance>() {
    T::Interrupt::unpend();
    unsafe { T::Interrupt::enable() };
}

pub(crate) fn configure_tx_pins(r: pac::uarte::Uarte, mut txd: Flex<'_>, mut cts: Option<Flex<'_>>) {
    txd.set_high();
    txd.set_as_output(OutputDrive::HighDrive);
    r.psel().txd().write_value(txd.psel_bits());

    if let Some(pin) = &mut cts {
        pin.set_cnf(|w| {
            w.set_dir(gpiovals::Dir::Input);
            w.set_input(gpiovals::Input::Connect);
            convert_drive(w, OutputDrive::HighDrive);
        });
    }
    r.psel().cts().write_value(cts.psel_bits());

    // Disconnected on drop by reading back PSEL.
    txd.persist();
    if let Some(pin) = cts {
        pin.persist();
    }
}

pub(crate) fn configure_rx_pins(r: pac::uarte::Uarte, mut rxd: Flex<'_>, mut rts: Option<Flex<'_>>) {
    rxd.set_cnf(|w| {
        w.set_dir(gpiovals::Dir::Input);
        w.set_input(gpiovals::Input::Connect);
        convert_drive(w, OutputDrive::HighDrive);
    });
    r.psel().rxd().write_value(rxd.psel_bits());

    if let Some(pin) = &mut rts {
        pin.set_high();
        pin.set_as_output(OutputDrive::HighDrive);
    }
    r.psel().rts().write_value(rts.psel_bits());

    // Disconnected on drop by reading back PSEL.
    rxd.persist();
    if let Some(pin) = rts {
        pin.persist();
    }
}

/// The fastest baud rate any UARTE supports (UARTE00 on nRF54L).
const MAX_BAUDRATE: u32 = 4_000_000;

/// The BAUDRATE register value closest to `baudrate` on a UARTE clocked at `clk` Hz.
///
/// The UARTE's bit time is `floor(2^32 / BAUDRATE)` clock cycles, and the hardware does not store
/// the low 12 bits of BAUDRATE. So the bit times it can produce are `floor(2^20 / k)` cycles, with
/// BAUDRATE = `k << 12`. This matches the "actual rate" of every precalculated value in the
/// datasheets, and was measured on UARTE00 at 64 and 128 MHz.
///
/// For high baud rates every integer divider is reachable; for low ones (dividers above 1024),
/// the closest reachable ones are next to `k = 2^20 * baudrate / clk`.
fn baudrate_register(baudrate: u32, clk: u32) -> Result<u32, ConfigError> {
    // 16 clock cycles per bit is the minimum (1 Mbaud at 16 MHz).
    if baudrate > MAX_BAUDRATE.min(clk / 16) {
        return Err(ConfigError::BaudrateTooHigh);
    }
    // The slowest is k = 1: 2^20 clock cycles per bit.
    if ((baudrate as u64) << 20) < clk as u64 {
        return Err(ConfigError::BaudrateTooLow);
    }

    let divider = |k: u32| (1 << 20) / k;
    let error = |k: u32| (clk / divider(k)).abs_diff(baudrate);

    let d = clk / baudrate;
    let mut best = 1;
    for k in [(1 << 20) / d, (1 << 20) / (d + 1)] {
        for k in [k, k + 1] {
            let k = k.clamp(1, (1 << 20) - 1);
            if error(k) < error(best) {
                best = k;
            }
        }
    }
    Ok(best << 12)
}

/// The number of 16 MHz ticks in 20 bits (two bytes with 1 start bit, 8 data bits and 1 stop bit
/// each) for BAUDRATE register value `register_value` on a UARTE clocked at `clk` Hz.
fn idle_timeout(register_value: u32, clk: u32) -> u32 {
    let bit_cycles = (1u64 << 32) / register_value as u64;
    (20 * bit_cycles * 16_000_000 / clk as u64) as u32
}

pub(crate) fn set_baudrate(r: pac::uarte::Uarte, baudrate: u32, clk: u32) -> Result<(), ConfigError> {
    let value = baudrate_register(baudrate, clk)?;
    r.baudrate().write(|w| w.0 = value);
    Ok(())
}

pub(crate) fn configure(
    r: pac::uarte::Uarte,
    config: Config,
    hardware_flow_control: bool,
    clk: u32,
) -> Result<(), ConfigError> {
    set_baudrate(r, config.baudrate, clk)?;

    r.config().write(|w| {
        w.set_hwfc(hardware_flow_control);
        w.set_parity(match config.parity {
            Parity::ParityNone => vals::ConfigParity::Excluded,
            _ => vals::ConfigParity::Included,
        });
        #[cfg(not(feature = "nrf52832"))]
        w.set_stop(config.stop_bits);
        #[cfg(any(
            feature = "nrf52820",
            feature = "nrf52833",
            feature = "_nrf5340",
            feature = "_nrf54l"
        ))]
        w.set_paritytype(match config.parity {
            Parity::ParityOdd => vals::Paritytype::Odd,
            _ => vals::Paritytype::Even,
        });
        #[cfg(feature = "_nrf54l")]
        w.set_framesize(config.data_bits.framesize());
        #[cfg(feature = "_nrf54l")]
        w.set_frametimeout(true);
    });

    // Disable all interrupts
    r.intenclr().write(|w| w.0 = 0xFFFF_FFFF);

    // Reset rxstarted, txstarted. These are used by drop to know whether a transfer was
    // stopped midway or not.
    r.events_dma().rx().ready().write_value(0);
    r.events_dma().tx().ready().write_value(0);

    // reset all pins
    r.psel().txd().write_value(DISCONNECTED);
    r.psel().rxd().write_value(DISCONNECTED);
    r.psel().cts().write_value(DISCONNECTED);
    r.psel().rts().write_value(DISCONNECTED);

    apply_workaround_for_enable_anomaly(r);

    Ok(())
}

impl<'d> UarteTx<'d, Async> {
    /// Create a new tx-only UARTE without hardware flow control
    pub fn new<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let this = Self::new_inner(uarte, Flex::new(txd), None, config)?;
        enable_irq::<T>();
        Ok(this)
    }

    /// Create a new tx-only UARTE with hardware flow control (CTS)
    pub fn new_with_cts<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        cts: Peri<'d, impl CtsPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let this = Self::new_inner(uarte, Flex::new(txd), Some(Flex::new(cts)), config)?;
        enable_irq::<T>();
        Ok(this)
    }

    /// Write all bytes in the buffer.
    pub async fn write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        match self.write_from_ram(buffer).await {
            Ok(_) => Ok(()),
            Err(Error::BufferNotInRAM) => {
                trace!("Copying UARTE tx buffer into RAM for DMA");
                let ram_buf = &mut [0; FORCE_COPY_BUFFER_SIZE][..buffer.len()];
                ram_buf.copy_from_slice(buffer);
                self.write_from_ram(ram_buf).await
            }
            Err(error) => Err(error),
        }
    }

    /// Same as [`write`](Self::write) but will fail instead of copying data into RAM. Consult the module level documentation to learn more.
    pub async fn write_from_ram(&mut self, buffer: &[u8]) -> Result<(), Error> {
        if buffer.is_empty() {
            return Ok(());
        }

        slice_in_ram_or(buffer, Error::BufferNotInRAM)?;
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;
        let s = self.state;

        let drop = DropGuard::new((), move |()| {
            trace!("write drop: stopping");

            r.intenclr().write(|w| w.set_dmatxend(true));
            r.events_txstopped().write_value(0);
            r.tasks_dma().tx().stop().write_value(1);

            // TX is stopped almost instantly, spinning is fine.
            while r.events_dma().tx().end().read() == 0 {}
            trace!("write drop: stopped");
        });

        r.dma().tx().ptr().write_value(ptr as u32);
        r.dma().tx().maxcnt().write(|w| w.set_maxcnt(len as _));

        r.events_dma().tx().end().write_value(0);
        r.intenset().write(|w| w.set_dmatxend(true));

        compiler_fence(Ordering::SeqCst);

        trace!("starttx");
        r.tasks_dma().tx().start().write_value(1);

        poll_fn(|cx| {
            s.tx_waker.register(cx.waker());
            if r.events_dma().tx().end().read() != 0 {
                return Poll::Ready(());
            }
            Poll::Pending
        })
        .await;

        compiler_fence(Ordering::SeqCst);
        r.events_dma().tx().ready().write_value(0);
        DropGuard::dismiss(drop);

        Ok(())
    }
}

impl<'d> UarteTx<'d, Blocking> {
    /// Create a new blocking tx-only UARTE without hardware flow control
    pub fn new_blocking<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(uarte, Flex::new(txd), None, config)
    }

    /// Create a new blocking tx-only UARTE with hardware flow control (CTS)
    pub fn new_blocking_with_cts<T: Instance>(
        uarte: Peri<'d, T>,
        txd: Peri<'d, impl TxPin<T>>,
        cts: Peri<'d, impl CtsPin<T>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(uarte, Flex::new(txd), Some(Flex::new(cts)), config)
    }
}

impl<'d, M: Mode> UarteTx<'d, M> {
    fn new_inner<T: Instance>(
        _uarte: Peri<'d, T>,
        txd: Flex<'d>,
        cts: Option<Flex<'d>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let r = T::regs();

        configure(r, config, cts.is_some(), T::clk())?;
        configure_tx_pins(r, txd, cts);

        r.enable().write(|w| w.set_enable(vals::Enable::Enabled));

        let s = T::state();
        s.tx_rx_refcount.store(1, Ordering::Relaxed);

        Ok(Self {
            r: T::regs(),
            state: T::state(),
            _p: PhantomData,
        })
    }

    /// Borrow the transmitter, yielding an owned half valid for the borrow.
    fn reborrow(&mut self) -> UarteTx<'_, M> {
        self.state.tx_rx_refcount.fetch_add(1, Ordering::Relaxed);
        UarteTx {
            r: self.r,
            state: self.state,
            _p: PhantomData,
        }
    }

    /// Write all bytes in the buffer.
    pub fn blocking_write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        match self.blocking_write_from_ram(buffer) {
            Ok(_) => Ok(()),
            Err(Error::BufferNotInRAM) => {
                trace!("Copying UARTE tx buffer into RAM for DMA");
                let ram_buf = &mut [0; FORCE_COPY_BUFFER_SIZE][..buffer.len()];
                ram_buf.copy_from_slice(buffer);
                self.blocking_write_from_ram(ram_buf)
            }
            Err(error) => Err(error),
        }
    }

    /// Same as [`blocking_write`](Self::blocking_write) but will fail instead of copying data into RAM. Consult the module level documentation to learn more.
    pub fn blocking_write_from_ram(&mut self, buffer: &[u8]) -> Result<(), Error> {
        if buffer.is_empty() {
            return Ok(());
        }

        slice_in_ram_or(buffer, Error::BufferNotInRAM)?;
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;

        r.dma().tx().ptr().write_value(ptr as u32);
        r.dma().tx().maxcnt().write(|w| w.set_maxcnt(len as _));

        r.events_dma().tx().end().write_value(0);
        r.intenclr().write(|w| w.set_dmatxend(true));

        compiler_fence(Ordering::SeqCst);

        trace!("starttx");
        r.tasks_dma().tx().start().write_value(1);

        while r.events_dma().tx().end().read() == 0 {}

        compiler_fence(Ordering::SeqCst);
        r.events_dma().tx().ready().write_value(0);

        Ok(())
    }
}

impl<'d, M: Mode> Drop for UarteTx<'d, M> {
    fn drop(&mut self) {
        trace!("uarte tx drop");

        let r = self.r;

        let did_stoptx = r.events_dma().tx().ready().read() != 0;
        trace!("did_stoptx {}", did_stoptx);

        // Wait for txstopped, if needed.
        while did_stoptx && r.events_txstopped().read() == 0 {}

        let s = self.state;

        drop_tx_rx(r, s);
    }
}

impl<'d> UarteRx<'d, Async> {
    /// Create a new rx-only UARTE without hardware flow control
    pub fn new<T: Instance>(
        uarte: Peri<'d, T>,
        rxd: Peri<'d, impl RxPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let this = Self::new_inner(uarte, Flex::new(rxd), None, config)?;
        enable_irq::<T>();
        Ok(this)
    }

    /// Create a new rx-only UARTE with hardware flow control (RTS)
    pub fn new_with_rts<T: Instance>(
        uarte: Peri<'d, T>,
        rxd: Peri<'d, impl RxPin<T>>,
        rts: Peri<'d, impl RtsPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let this = Self::new_inner(uarte, Flex::new(rxd), Some(Flex::new(rts)), config)?;
        enable_irq::<T>();
        Ok(this)
    }

    /// Read bytes until the buffer is filled.
    pub async fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        if buffer.is_empty() {
            return Ok(());
        }
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;
        let s = self.state;

        let drop = DropGuard::new((), move |()| {
            trace!("read drop: stopping");

            r.intenclr().write(|w| {
                w.set_dmarxend(true);
                w.set_error(true);
            });
            r.events_error().write_value(0);
            r.tasks_dma().rx().stop().write_value(1);

            while r.events_dma().rx().end().read() == 0 {}

            trace!("read drop: stopped");
        });

        r.dma().rx().ptr().write_value(ptr as u32);
        r.dma().rx().maxcnt().write(|w| w.set_maxcnt(len as _));

        s.rx_on.store(true, Ordering::Relaxed);
        r.events_rxto().write_value(0);
        r.events_dma().rx().end().write_value(0);
        r.events_error().write_value(0);
        r.intenset().write(|w| {
            w.set_dmarxend(true);
            w.set_error(true);
        });

        compiler_fence(Ordering::SeqCst);

        trace!("startrx");
        r.tasks_dma().rx().start().write_value(1);

        let result = poll_fn(|cx| {
            s.rx_waker.register(cx.waker());

            if let Err(e) = self.check_and_clear_errors() {
                r.tasks_dma().rx().stop().write_value(1);
                return Poll::Ready(Err(e));
            }
            if r.events_dma().rx().end().read() != 0 {
                return Poll::Ready(Ok(()));
            }
            Poll::Pending
        })
        .await;

        compiler_fence(Ordering::SeqCst);
        r.events_dma().rx().ready().write_value(0);
        DropGuard::dismiss(drop);

        result
    }

    /// Read bytes until the buffer is filled, or the line becomes idle.
    ///
    /// Returns the amount of bytes read.
    ///
    /// This uses the nRF54L UARTE's frame timeout. The FRAMETIMEOUT event stops the RX DMA through
    /// a shortcut, which also flushes any bytes still in flight to RAM. Unlike
    /// [`UarteRxWithIdle::read_until_idle`], no TIMER or PPI channels are needed, so it works on
    /// any UARTE instance, including those in a power domain without a TIMER.
    #[cfg(feature = "_nrf54l")]
    pub async fn read_until_idle(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;
        let s = self.state;

        let drop = DropGuard::new((), move |()| {
            r.intenclr().write(|w| {
                w.set_dmarxend(true);
                w.set_error(true);
            });
            r.events_error().write_value(0);
            r.tasks_dma().rx().stop().write_value(1);

            while r.events_dma().rx().end().read() == 0 {}

            r.shorts().modify(|w| w.set_frametimeout_dma_rx_stop(false));
        });

        r.dma().rx().ptr().write_value(ptr as u32);
        r.dma().rx().maxcnt().write(|w| w.set_maxcnt(len as _));

        // Stop the DMA once the line has been idle for IDLE_TIMEOUT_BITS. CONFIG.FRAMETIMEOUT is
        // enabled by `configure()`.
        r.frametimeout().write(|w| w.set_countertop(IDLE_TIMEOUT_BITS));
        r.events_frametimeout().write_value(0);
        r.shorts().modify(|w| w.set_frametimeout_dma_rx_stop(true));

        s.rx_on.store(true, Ordering::Relaxed);
        r.events_rxto().write_value(0);
        r.events_dma().rx().end().write_value(0);
        r.events_error().write_value(0);
        r.intenset().write(|w| {
            w.set_dmarxend(true);
            w.set_error(true);
        });

        compiler_fence(Ordering::SeqCst);

        r.tasks_dma().rx().start().write_value(1);

        let result = poll_fn(|cx| {
            s.rx_waker.register(cx.waker());

            if let Err(e) = self.check_and_clear_errors() {
                r.tasks_dma().rx().stop().write_value(1);
                return Poll::Ready(Err(e));
            }
            if r.events_dma().rx().end().read() != 0 {
                return Poll::Ready(Ok(()));
            }
            Poll::Pending
        })
        .await;

        compiler_fence(Ordering::SeqCst);
        // The DMA has stopped (idle, buffer full, or error), so the amount is final
        let n = r.dma().rx().amount().read().0 as usize;

        r.shorts().modify(|w| w.set_frametimeout_dma_rx_stop(false));
        r.events_frametimeout().write_value(0);
        r.events_dma().rx().ready().write_value(0);
        DropGuard::dismiss(drop);

        result.map(|_| n)
    }

    /// Stop the receiver.
    ///
    /// This function waits for the receiver to stop (as indicated by a `RXTO` event).
    ///
    /// Note that the receiver may still receive up to 4 bytes while being stopped.
    /// You can use [`Self::flush_rx()`] to remove the data from the internal RX FIFO
    /// without re-activating the receiver.
    pub async fn stop_rx(&mut self) {
        let r = self.r;
        let s = self.state;

        // If the future is dropped, disable the RXTO interrupt.
        let drop = DropGuard::new((), move |()| {
            r.intenclr().write(|w| {
                w.set_rxto(true);
            });
        });

        // Enable the interrupt.
        // NOTE: Do not clear the RXTO bit: we use it as a status bit to see if the receiver is off.
        // We only clear it when we start the receiver.
        r.intenset().write(|w| {
            w.set_rxto(true);
        });

        compiler_fence(Ordering::SeqCst);

        // Trigger the STOPRX task.
        trace!("stop_rx");
        r.tasks_dma().rx().stop().write_value(1);

        // Wait for the RXTO bit.
        poll_fn(|cx| {
            s.rx_waker.register(cx.waker());

            if !s.rx_on.load(Ordering::Relaxed) || r.events_rxto().read() != 0 {
                return Poll::Ready(());
            }
            Poll::Pending
        })
        .await;

        compiler_fence(Ordering::SeqCst);

        // Clear the rx_on flag and disable the interrupt.
        s.rx_on.store(false, Ordering::Relaxed);
        r.intenclr().write(|w| {
            w.set_rxto(true);
        });

        DropGuard::dismiss(drop);
    }

    /// Flush the RX FIFO to RAM without activating the receiver.
    pub async fn flush_rx(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;
        let s = self.state;

        let drop = DropGuard::new((), move |()| {
            trace!("flush_rx drop: stopping");

            r.intenclr().write(|w| {
                w.set_dmarxend(true);
            });
            r.tasks_dma().rx().stop().write_value(1);

            while r.events_dma().rx().end().read() == 0 {}

            trace!("flush_rx drop: stopped");
        });

        r.dma().rx().ptr().write_value(ptr as u32);
        r.dma().rx().maxcnt().write(|w| w.set_maxcnt(len as _));

        r.events_dma().rx().end().write_value(0);
        r.intenset().write(|w| {
            w.set_dmarxend(true);
        });

        compiler_fence(Ordering::SeqCst);

        trace!("flush_rx");
        r.tasks_flushrx().write_value(1);

        poll_fn(|cx| {
            s.rx_waker.register(cx.waker());

            if r.events_dma().rx().end().read() != 0 {
                return Poll::Ready(());
            }
            Poll::Pending
        })
        .await;

        compiler_fence(Ordering::SeqCst);
        r.events_dma().rx().ready().write_value(0);
        let amount = r.dma().rx().amount().read().amount();
        DropGuard::dismiss(drop);

        Ok(amount as usize)
    }
}

impl<'d> UarteRx<'d, Blocking> {
    /// Create a new blocking rx-only UARTE without hardware flow control
    pub fn new_blocking<T: Instance>(
        uarte: Peri<'d, T>,
        rxd: Peri<'d, impl RxPin<T>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(uarte, Flex::new(rxd), None, config)
    }

    /// Create a new blocking rx-only UARTE with hardware flow control (RTS)
    pub fn new_blocking_with_rts<T: Instance>(
        uarte: Peri<'d, T>,
        rxd: Peri<'d, impl RxPin<T>>,
        rts: Peri<'d, impl RtsPin<T>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(uarte, Flex::new(rxd), Some(Flex::new(rts)), config)
    }
}

impl<'d, M: Mode> UarteRx<'d, M> {
    /// Check for errors and clear the error register if an error occurred.
    fn check_and_clear_errors(&mut self) -> Result<(), Error> {
        let r = self.r;
        let err_bits = r.errorsrc().read();
        r.errorsrc().write_value(err_bits);
        ErrorSource::from_bits_truncate(err_bits.0).check()
    }

    fn new_inner<T: Instance>(
        _uarte: Peri<'d, T>,
        rxd: Flex<'d>,
        rts: Option<Flex<'d>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let r = T::regs();
        let clk = T::clk();

        configure(r, config, rts.is_some(), clk)?;
        configure_rx_pins(r, rxd, rts);

        r.enable().write(|w| w.set_enable(vals::Enable::Enabled));

        let s = T::state();
        s.tx_rx_refcount.store(1, Ordering::Relaxed);
        s.rx_on.store(false, Ordering::Relaxed);

        Ok(Self {
            r: T::regs(),
            state: T::state(),
            clk,
            _p: PhantomData,
        })
    }

    /// Borrow the receiver, yielding an owned half valid for the borrow.
    fn reborrow(&mut self) -> UarteRx<'_, M> {
        self.state.tx_rx_refcount.fetch_add(1, Ordering::Relaxed);
        UarteRx {
            r: self.r,
            state: self.state,
            clk: self.clk,
            _p: PhantomData,
        }
    }

    /// Upgrade to an instance that supports idle line detection.
    pub fn with_idle<U: TimerInstance>(
        self,
        timer: Peri<'d, U>,
        ppi_ch1: Peri<'d, impl ConfigurableChannel + 'd>,
        ppi_ch2: Peri<'d, impl ConfigurableChannel + 'd>,
    ) -> UarteRxWithIdle<'d, M> {
        let timer = Timer::new(timer);

        let r = self.r;

        // We want to stop RX if line is idle for 2 bytes worth of time
        let timeout = idle_timeout(r.baudrate().read().0, self.clk);

        timer.set_frequency(Frequency::F16MHz);
        timer.cc(0).write(timeout);
        timer.cc(0).short_compare_clear();
        timer.cc(0).short_compare_stop();

        let mut ppi_ch1 = Ppi::new_one_to_two(
            ppi_ch1,
            Event::from_reg(r.events_rxdrdy()),
            timer.task_clear(),
            timer.task_start(),
        );
        ppi_ch1.enable();

        let mut ppi_ch2 = Ppi::new_one_to_one(
            ppi_ch2,
            timer.cc(0).event_compare(),
            Task::from_reg(r.tasks_dma().rx().stop()),
        );
        ppi_ch2.enable();

        let state = self.state;

        UarteRxWithIdle {
            rx: self,
            timer,
            ppi_ch1,
            _ppi_ch2: ppi_ch2,
            r,
            state,
        }
    }

    /// Read bytes until the buffer is filled.
    pub fn blocking_read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        if buffer.is_empty() {
            return Ok(());
        }
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;

        r.dma().rx().ptr().write_value(ptr as u32);
        r.dma().rx().maxcnt().write(|w| w.set_maxcnt(len as _));

        r.events_dma().rx().end().write_value(0);
        r.events_error().write_value(0);
        r.intenclr().write(|w| {
            w.set_dmarxend(true);
            w.set_error(true);
        });

        compiler_fence(Ordering::SeqCst);

        trace!("startrx");
        r.tasks_dma().rx().start().write_value(1);

        while r.events_dma().rx().end().read() == 0 && r.events_error().read() == 0 {}

        compiler_fence(Ordering::SeqCst);
        r.events_dma().rx().ready().write_value(0);

        self.check_and_clear_errors()
    }

    /// Stop the receiver.
    ///
    /// This function waits for the receiver to stop (as indicated by a `RXTO` event).
    ///
    /// Note that the receiver may still receive up to 4 bytes while being stopped.
    /// You can use [`Self::blocking_flush_rx()`] to remove the data from the internal RX FIFO
    /// without re-activating the receiver.
    pub fn blocking_stop_rx(&mut self) {
        let r = self.r;
        let s = self.state;

        compiler_fence(Ordering::SeqCst);

        // Trigger the STOPRX task.
        // NOTE: Do not clear the RXTO bit: we use it as a status bit to see if the receiver is off.
        // We only clear it when we start the receiver.
        trace!("stop_rx");
        r.tasks_dma().rx().stop().write_value(1);

        // Wait for the RXTO bit.
        while s.rx_on.load(Ordering::Relaxed) && r.events_rxto().read() == 0 {}
        s.rx_on.store(false, Ordering::Relaxed);

        compiler_fence(Ordering::SeqCst);
    }

    /// Flush the RX FIFO to RAM without activating the receiver.
    pub fn blocking_flush_rx(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;

        r.dma().rx().ptr().write_value(ptr as u32);
        r.dma().rx().maxcnt().write(|w| w.set_maxcnt(len as _));

        r.events_dma().rx().end().write_value(0);
        r.intenclr().write(|w| {
            w.set_dmarxend(true);
        });

        compiler_fence(Ordering::SeqCst);

        trace!("flush_rx");
        r.tasks_flushrx().write_value(1);

        while r.events_dma().rx().end().read() == 0 {}

        compiler_fence(Ordering::SeqCst);
        r.events_dma().rx().ready().write_value(0);

        let amount = r.dma().rx().amount().read().amount();
        Ok(amount as usize)
    }
}

impl<'d, M: Mode> Drop for UarteRx<'d, M> {
    fn drop(&mut self) {
        trace!("uarte rx drop");

        let r = self.r;

        let did_stoprx = r.events_dma().rx().ready().read() != 0;
        trace!("did_stoprx {}", did_stoprx);

        // Wait for rxto, if needed.
        while did_stoprx && r.events_rxto().read() == 0 {}

        let s = self.state;

        drop_tx_rx(r, s);
    }
}

/// Receiver part of the UARTE driver, with `read_until_idle` support.
///
/// This can be obtained via [`Uarte::split_with_idle`].
pub struct UarteRxWithIdle<'d, M: Mode> {
    rx: UarteRx<'d, M>,
    timer: Timer<'d>,
    ppi_ch1: Ppi<'d, 1, 2>,
    _ppi_ch2: Ppi<'d, 1, 1>,
    r: pac::uarte::Uarte,
    state: &'static State,
}

impl<'d> UarteRxWithIdle<'d, Async> {
    /// Read bytes until the buffer is filled.
    pub async fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.ppi_ch1.disable();
        self.rx.read(buffer).await
    }

    /// Stop the receiver.
    ///
    /// This function waits for the receiver to stop (as indicated by a `RXTO` event).
    ///
    /// Note that the receiver may still receive up to 4 bytes while being stopped.
    /// You can use [`Self::flush_rx()`] to remove the data from the internal RX FIFO
    /// without re-activating the receiver.
    pub async fn stop_rx(&mut self) {
        self.rx.stop_rx().await
    }

    /// Flush the RX FIFO to RAM without activating the receiver.
    pub async fn flush_rx(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        self.rx.flush_rx(buffer).await
    }

    /// Read bytes until the buffer is filled, or the line becomes idle.
    ///
    /// Returns the amount of bytes read.
    pub async fn read_until_idle(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;
        let s = self.state;

        self.ppi_ch1.enable();

        let drop = DropGuard::new((), |()| {
            self.timer.stop();

            r.intenclr().write(|w| {
                w.set_dmarxend(true);
                w.set_error(true);
            });
            r.events_error().write_value(0);
            r.tasks_dma().rx().stop().write_value(1);

            while r.events_dma().rx().end().read() == 0 {}
        });

        r.dma().rx().ptr().write_value(ptr as u32);
        r.dma().rx().maxcnt().write(|w| w.set_maxcnt(len as _));

        s.rx_on.store(true, Ordering::Relaxed);
        r.events_rxto().write_value(0);
        r.events_dma().rx().end().write_value(0);
        r.events_error().write_value(0);
        r.intenset().write(|w| {
            w.set_dmarxend(true);
            w.set_error(true);
        });

        compiler_fence(Ordering::SeqCst);

        r.tasks_dma().rx().start().write_value(1);

        let result = poll_fn(|cx| {
            s.rx_waker.register(cx.waker());

            if let Err(e) = self.rx.check_and_clear_errors() {
                r.tasks_dma().rx().stop().write_value(1);
                return Poll::Ready(Err(e));
            }
            if r.events_dma().rx().end().read() != 0 {
                return Poll::Ready(Ok(()));
            }

            Poll::Pending
        })
        .await;

        compiler_fence(Ordering::SeqCst);
        let n = r.dma().rx().amount().read().0 as usize;

        self.timer.stop();
        r.events_dma().rx().ready().write_value(0);

        DropGuard::dismiss(drop);

        result.map(|_| n)
    }
}

impl<'d, M: Mode> UarteRxWithIdle<'d, M> {
    /// Read bytes until the buffer is filled.
    pub fn blocking_read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.ppi_ch1.disable();
        self.rx.blocking_read(buffer)
    }

    /// Stop the receiver.
    ///
    /// This function waits for the receiver to stop (as indicated by a `RXTO` event).
    ///
    /// Note that the receiver may still receive up to 4 bytes while being stopped.
    /// You can use [`Self::blocking_flush_rx()`] to remove the data from the internal RX FIFO
    /// without re-activating the receiver.
    pub fn blocking_stop_rx(&mut self) {
        self.rx.blocking_stop_rx()
    }

    /// Flush the RX FIFO to RAM without activating the receiver.
    pub fn blocking_flush_rx(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        self.rx.blocking_flush_rx(buffer)
    }

    /// Read bytes until the buffer is filled, or the line becomes idle.
    ///
    /// Returns the amount of bytes read.
    pub fn blocking_read_until_idle(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if buffer.len() > DMA_SIZE {
            return Err(Error::BufferTooLong);
        }

        let ptr = buffer.as_ptr();
        let len = buffer.len();

        let r = self.r;

        self.ppi_ch1.enable();

        r.dma().rx().ptr().write_value(ptr as u32);
        r.dma().rx().maxcnt().write(|w| w.set_maxcnt(len as _));

        self.state.rx_on.store(true, Ordering::Relaxed);
        r.events_rxto().write_value(0);
        r.events_dma().rx().end().write_value(0);
        r.events_error().write_value(0);
        r.intenclr().write(|w| {
            w.set_dmarxend(true);
            w.set_error(true);
        });

        compiler_fence(Ordering::SeqCst);

        r.tasks_dma().rx().start().write_value(1);

        while r.events_dma().rx().end().read() == 0 && r.events_error().read() == 0 {}

        compiler_fence(Ordering::SeqCst);
        let n = r.dma().rx().amount().read().0 as usize;

        self.timer.stop();
        r.events_dma().rx().ready().write_value(0);

        self.rx.check_and_clear_errors().map(|_| n)
    }
}

#[cfg(not(any(feature = "_nrf9160", feature = "_nrf5340")))]
pub(crate) fn apply_workaround_for_enable_anomaly(_r: pac::uarte::Uarte) {
    // Do nothing
}

#[cfg(any(feature = "_nrf9160", feature = "_nrf5340"))]
pub(crate) fn apply_workaround_for_enable_anomaly(r: pac::uarte::Uarte) {
    // Apply workaround for anomalies:
    // - nRF9160 - anomaly 23
    // - nRF5340 - anomaly 44
    let rp = r.as_ptr() as *mut u32;
    let rxenable_reg = unsafe { rp.add(0x564 / 4) };
    let txenable_reg = unsafe { rp.add(0x568 / 4) };

    // NB Safety: This is taken from Nordic's driver -
    // https://github.com/NordicSemiconductor/nrfx/blob/master/drivers/src/nrfx_uarte.c#L197
    if unsafe { core::ptr::read_volatile(txenable_reg) } == 1 {
        r.tasks_dma().tx().stop().write_value(1);
    }

    // NB Safety: This is taken from Nordic's driver -
    // https://github.com/NordicSemiconductor/nrfx/blob/master/drivers/src/nrfx_uarte.c#L197
    if unsafe { core::ptr::read_volatile(rxenable_reg) } == 1 {
        r.enable().write(|w| w.set_enable(vals::Enable::Enabled));
        r.tasks_dma().rx().stop().write_value(1);

        let mut workaround_succeded = false;
        // The UARTE is able to receive up to four bytes after the STOPRX task has been triggered.
        // On lowest supported baud rate (1200 baud), with parity bit and two stop bits configured
        // (resulting in 12 bits per data byte sent), this may take up to 40 ms.
        for _ in 0..40000 {
            // NB Safety: This is taken from Nordic's driver -
            // https://github.com/NordicSemiconductor/nrfx/blob/master/drivers/src/nrfx_uarte.c#L197
            if unsafe { core::ptr::read_volatile(rxenable_reg) } == 0 {
                workaround_succeded = true;
                break;
            } else {
                // Need to sleep for 1us here

                // Get the worst case clock speed
                #[cfg(feature = "_nrf9160")]
                const CLOCK_SPEED: u32 = 64_000_000;
                #[cfg(feature = "_nrf5340")]
                const CLOCK_SPEED: u32 = 128_000_000;

                cortex_m::asm::delay(CLOCK_SPEED / 1_000_000);
            }
        }

        if !workaround_succeded {
            panic!("Failed to apply workaround for UART");
        }

        // write back the bits we just read to clear them
        let errors = r.errorsrc().read();
        r.errorsrc().write_value(errors);
        r.enable().write(|w| w.set_enable(vals::Enable::Disabled));
    }
}

pub(crate) fn drop_tx_rx(r: pac::uarte::Uarte, s: &State) {
    if s.tx_rx_refcount.fetch_sub(1, Ordering::Relaxed) == 1 {
        // Finally we can disable, and we do so for the peripheral
        // i.e. not just rx concerns.
        r.enable().write(|w| w.set_enable(vals::Enable::Disabled));

        gpio::deconfigure_pin(r.psel().rxd().read());
        gpio::deconfigure_pin(r.psel().txd().read());
        gpio::deconfigure_pin(r.psel().rts().read());
        gpio::deconfigure_pin(r.psel().cts().read());

        trace!("uarte tx and rx drop: done");
    }
}

pub(crate) struct State {
    pub(crate) rx_waker: AtomicWaker,
    pub(crate) tx_waker: AtomicWaker,
    pub(crate) tx_rx_refcount: AtomicU8,
    /// Whether the receiver has been started and not stopped since.
    rx_on: AtomicBool,
}
impl State {
    pub(crate) const fn new() -> Self {
        Self {
            rx_waker: AtomicWaker::new(),
            tx_waker: AtomicWaker::new(),
            tx_rx_refcount: AtomicU8::new(0),
            rx_on: AtomicBool::new(false),
        }
    }
}

pub(crate) trait SealedInstance {
    fn regs() -> pac::uarte::Uarte;
    fn state() -> &'static State;
    fn buffered_state() -> &'static crate::buffered_uarte::State;
    /// The UARTE clock in Hz.
    fn clk() -> u32;
}

/// UARTE peripheral instance.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + 'static + Send {
    /// Interrupt for this peripheral.
    type Interrupt: interrupt::typelevel::Interrupt;
}

pin_trait!(
    /// TX pin trait.
    TxPin,
    Instance
);

pin_trait!(
    /// RX pin trait.
    RxPin,
    Instance
);

pin_trait!(
    /// CTS pin trait.
    CtsPin,
    Instance
);

pin_trait!(
    /// RTS pin trait.
    RtsPin,
    Instance
);

macro_rules! impl_uarte {
    ($type:ident, $pac_type:ident, $irq:ident, $clk:expr) => {
        impl crate::uarte::SealedInstance for peripherals::$type {
            fn regs() -> pac::uarte::Uarte {
                pac::$pac_type
            }
            fn state() -> &'static crate::uarte::State {
                static STATE: crate::uarte::State = crate::uarte::State::new();
                &STATE
            }
            fn buffered_state() -> &'static crate::buffered_uarte::State {
                static STATE: crate::buffered_uarte::State = crate::buffered_uarte::State::new();
                &STATE
            }
            fn clk() -> u32 {
                $clk
            }
        }
        impl crate::uarte::Instance for peripherals::$type {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };

    ($type:ident, $pac_type:ident, $irq:ident) => {
        impl_uarte!($type, $pac_type, $irq, 16_000_000);
    };
}

// ====================

mod eh02 {
    use super::*;

    impl<'d, M: Mode> embedded_hal_02::blocking::serial::Write<u8> for Uarte<'d, M> {
        type Error = Error;

        fn bwrite_all(&mut self, buffer: &[u8]) -> Result<(), Self::Error> {
            self.blocking_write(buffer)
        }

        fn bflush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    impl<'d, M: Mode> embedded_hal_02::blocking::serial::Write<u8> for UarteTx<'d, M> {
        type Error = Error;

        fn bwrite_all(&mut self, buffer: &[u8]) -> Result<(), Self::Error> {
            self.blocking_write(buffer)
        }

        fn bflush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }
}

mod _embedded_io {
    use super::*;

    impl embedded_io_async::Error for Error {
        fn kind(&self) -> embedded_io_async::ErrorKind {
            match *self {
                Error::BufferTooLong => embedded_io_async::ErrorKind::InvalidInput,
                Error::BufferNotInRAM => embedded_io_async::ErrorKind::Unsupported,
                Error::Framing => embedded_io_async::ErrorKind::InvalidData,
                Error::Parity => embedded_io_async::ErrorKind::InvalidData,
                Error::Overrun => embedded_io_async::ErrorKind::OutOfMemory,
                Error::Break => embedded_io_async::ErrorKind::ConnectionAborted,
            }
        }
    }

    impl<'d, M: Mode> embedded_io_async::ErrorType for Uarte<'d, M> {
        type Error = Error;
    }

    impl<'d, M: Mode> embedded_io_async::ErrorType for UarteTx<'d, M> {
        type Error = Error;
    }

    impl<'d> embedded_io_async::Write for Uarte<'d, Async> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            self.write(buf).await?;
            Ok(buf.len())
        }
        async fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    impl<'d> embedded_io_async::Write for UarteTx<'d, Async> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            self.write(buf).await?;
            Ok(buf.len())
        }
        async fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    impl<'d, M: Mode> embedded_io::Write for Uarte<'d, M> {
        fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            self.blocking_write(buf)?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    impl<'d, M: Mode> embedded_io::Write for UarteTx<'d, M> {
        fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            self.blocking_write(buf)?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UARTE clock cycles per bit for a BAUDRATE register value.
    fn bit_cycles(baudrate: u32, clk: u32) -> u32 {
        ((1u64 << 32) / baudrate_register(baudrate, clk).unwrap() as u64) as u32
    }

    #[test]
    fn baudrate_matches_datasheet_actual_rates_at_16mhz() {
        // The "actual rate" column of the BAUDRATE register in the datasheets.
        for (baudrate, actual) in [
            (1200, 1205),
            (9600, 9598),
            (14400, 14401),
            (28800, 28777),
            (115200, 115108),
            (230400, 231884),
            (460800, 457143),
            (921600, 941176),
            (1_000_000, 1_000_000),
        ] {
            let cycles = bit_cycles(baudrate, 16_000_000);
            assert_eq!((16_000_000 + cycles / 2) / cycles, actual);
        }
    }

    #[test]
    fn baudrate_at_mcu_clock() {
        // The low 12 bits of BAUDRATE are not stored, so 1200 baud at 128 MHz can only be
        // 1098 (k = 9) or 1220 (k = 10).
        assert_eq!(baudrate_register(1200, 128_000_000), Ok(10 << 12));
        assert_eq!(bit_cycles(115_200, 64_000_000), 556);
        assert_eq!(bit_cycles(115_200, 128_000_000), 1111);
        assert_eq!(bit_cycles(2_000_000, 64_000_000), 32);
        assert_eq!(bit_cycles(3_000_000, 64_000_000), 21);
        assert_eq!(bit_cycles(3_000_000, 128_000_000), 43);
        assert_eq!(bit_cycles(4_000_000, 64_000_000), 16);
        assert_eq!(bit_cycles(4_000_000, 128_000_000), 32);
    }

    #[test]
    fn baudrate_limits() {
        assert_eq!(
            baudrate_register(1_000_001, 16_000_000),
            Err(ConfigError::BaudrateTooHigh)
        );
        assert_eq!(
            baudrate_register(4_000_001, 64_000_000),
            Err(ConfigError::BaudrateTooHigh)
        );
        assert_eq!(
            baudrate_register(4_000_001, 128_000_000),
            Err(ConfigError::BaudrateTooHigh)
        );
        assert_eq!(baudrate_register(15, 16_000_000), Err(ConfigError::BaudrateTooLow));
        assert_eq!(baudrate_register(16, 16_000_000), Ok(1 << 12));
        assert_eq!(baudrate_register(122, 128_000_000), Err(ConfigError::BaudrateTooLow));
        assert_eq!(baudrate_register(123, 128_000_000), Ok(1 << 12));
    }

    #[test]
    fn idle_timeout_is_20_bits_in_16mhz_ticks() {
        let at = |baudrate, clk| idle_timeout(baudrate_register(baudrate, clk).unwrap(), clk);
        // 139 cycles per bit at 16 MHz
        assert_eq!(at(115_200, 16_000_000), 20 * 139);
        // 1111 cycles per bit at 128 MHz
        assert_eq!(at(115_200, 128_000_000), 20 * 1111 / 8);
    }
}
