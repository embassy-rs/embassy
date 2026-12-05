//! Universal Synchronous/Asynchronous Receiver Transmitter (USART, UART, LPUART)
#![macro_use]
#![warn(missing_docs)]

use core::future::poll_fn;
use core::marker::PhantomData;
use core::mem::DropGuard;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering, compiler_fence};
use core::task::Poll;

use embassy_embedded_hal::SetConfig;
use embassy_futures::select::{Either, select};
use embassy_hal_internal::PeripheralType;
use embassy_sync::waitqueue::AtomicWaker;
pub use embedded_hal_02::spi::{Phase, Polarity};

use crate::Peri;
use crate::atomic::{AtomicClear, AtomicDecrement, AtomicIncrement, AtomicModify};
use crate::dma::ChannelAndRequest;
use crate::dma::word::Word;
use crate::gpio::{AfType, Flex, OutputType, Pull, Speed};
use crate::interrupt::typelevel::Interrupt as _;
use crate::interrupt::{self, Interrupt, InterruptExt};
use crate::mode::{Async, Blocking, Mode as PeriMode};
#[cfg(not(any(usart_v1, usart_v2)))]
use crate::pac::usart::Lpuart as Regs;
#[cfg(any(usart_v1, usart_v2))]
use crate::pac::usart::Usart as Regs;
use crate::pac::usart::{regs, vals};
use crate::rcc::{RccInfo, SealedRccPeripheral, WakeGuard};
use crate::time::Hertz;

/// Interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        on_interrupt(T::info().regs, T::state())
    }
}

unsafe fn on_interrupt(r: Regs, s: &'static State) {
    let (sr, cr1, cr3) = (sr(r).read(), r.cr1().read(), r.cr3().read());

    let has_errors = (sr.pe() && cr1.peie()) || ((sr.fe() || sr.ne() || sr.ore()) && cr3.eie());
    if has_errors {
        // clear all interrupts and DMA Rx Request
        r.cr1().modify(|w| {
            // disable RXNE interrupt
            w.set_rxneie(false);
            // disable parity interrupt
            w.set_peie(false);
            // disable idle line interrupt
            w.set_idleie(false);
        });
        r.cr3().modify(|w| {
            // disable Error Interrupt: (Frame error, Noise error, Overrun error)
            w.set_eie(false);
            // disable DMA Rx Request
            w.set_dmar(false);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_wufie(false);
        });
        #[cfg(any(usart_v3, usart_v4))]
        r.icr().write(|w| w.set_wuf(true));
    } else if cr1.idleie() && sr.idle() {
        // IDLE detected: no more data will come
        r.cr1().modify(|w| {
            // disable idle line detection
            w.set_idleie(false);
        });
    } else if cr1.tcie() && sr.tc() {
        // Transmission complete detected
        r.cr1().modify(|w| {
            // disable Transmission complete interrupt
            w.set_tcie(false);
        });
    } else {
        #[cfg(any(usart_v3, usart_v4))]
        if cr3.wufie() && sr.wuf() {
            r.icr().write(|w| w.set_wuf(true));
            r.cr3().modify(|w| w.set_wufie(false));
            r.cr1().modify(|w| w.set_rxneie(false));
        } else if cr1.rxneie() {
            if !cr3.dmar() {
                r.cr1().modify(|w| w.set_rxneie(false));
                r.cr3().modify(|w| w.set_wufie(false));
            }
            // When DMAR is set, RXNE is auto-cleared by the DMA controller and the
            // listener decides whether to disable RXNE detection (e.g. RingBufferedUartRx).
        } else {
            return;
        }

        #[cfg(not(any(usart_v3, usart_v4)))]
        if cr1.rxneie() {
            // We cannot check the RXNE flag as it is auto-cleared by the DMA controller

            // It is up to the listener to determine if this in fact was a RX event and disable the RXNE detection
        } else {
            return;
        }
    }

    compiler_fence(Ordering::SeqCst);
    s.rx_waker.wake();
    s.tx_waker.wake();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Number of data bits
pub enum DataBits {
    /// 7 Data Bits
    DataBits7,
    /// 8 Data Bits
    DataBits8,
    /// 9 Data Bits
    DataBits9,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Parity
pub enum Parity {
    /// No parity
    ParityNone,
    /// Even Parity
    ParityEven,
    /// Odd Parity
    ParityOdd,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Number of stop bits
pub enum StopBits {
    #[doc = "1 stop bit"]
    STOP1,
    #[doc = "0.5 stop bits"]
    STOP0P5,
    #[doc = "2 stop bits"]
    STOP2,
    #[doc = "1.5 stop bits"]
    STOP1P5,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Enables or disables receiver so written data are read back in half-duplex mode
pub enum HalfDuplexReadback {
    /// Disables receiver so written data are not read back
    NoReadback,
    /// Enables receiver so written data are read back
    Readback,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Half duplex IO mode
pub enum OutputConfig {
    /// Push pull allows for faster baudrates, no internal pullup
    PushPull,
    #[cfg(not(gpio_v1))]
    /// Push pull output with internal pull down resistor (half-duplex idle low)
    PushPullPullDown,
    #[cfg(not(gpio_v1))]
    /// Push pull output with internal pull up resistor (half-duplex idle high)
    PushPullPullUp,
    /// Open drain output (external pull up needed)
    OpenDrain,
    #[cfg(not(gpio_v1))]
    /// Open drain output with internal pull up resistor
    OpenDrainPullUp,
}

impl OutputConfig {
    const fn af_type(self) -> AfType {
        match self {
            OutputConfig::PushPull => AfType::output(OutputType::PushPull, Speed::Medium),
            #[cfg(not(gpio_v1))]
            OutputConfig::PushPullPullDown => AfType::output_pull(OutputType::PushPull, Speed::Medium, Pull::Down),
            #[cfg(not(gpio_v1))]
            OutputConfig::PushPullPullUp => AfType::output_pull(OutputType::PushPull, Speed::Medium, Pull::Up),
            OutputConfig::OpenDrain => AfType::output(OutputType::OpenDrain, Speed::Medium),
            #[cfg(not(gpio_v1))]
            OutputConfig::OpenDrainPullUp => AfType::output_pull(OutputType::OpenDrain, Speed::Medium, Pull::Up),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Duplex mode
pub enum Duplex {
    /// Full duplex
    Full,
    /// Half duplex with possibility to read back written data
    Half(HalfDuplexReadback),
}

impl Duplex {
    /// Returns true if half-duplex
    fn is_half(&self) -> bool {
        matches!(self, Duplex::Half(_))
    }
}

/// USART synchronous mode
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    /// Clock polarity
    pub polarity: Polarity,
    /// Clock phase
    pub phase: Phase,
    /// Output a clock pulse on the last bit if this flag is set to `true`
    pub last_bit: bool,
}

#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// Config Error
pub enum ConfigError {
    /// Baudrate too low
    BaudrateTooLow,
    /// Baudrate too high
    BaudrateTooHigh,
    /// Rx or Tx not enabled
    RxOrTxNotEnabled,
    /// Data bits and parity combination not supported
    DataParityNotSupported,
    /// DE assertion time too high
    #[cfg(not(any(usart_v1, usart_v2)))]
    DeAssertionTimeTooHigh,
    /// DE deassertion time too high
    #[cfg(not(any(usart_v1, usart_v2)))]
    DeDeassertionTimeTooHigh,
    /// IrDA not compatible with half duplex
    IrDAHalfDuplexInvalid,
}

#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq)]
/// Config
pub struct Config {
    /// Baud rate
    pub baudrate: u32,
    /// Number of data bits
    pub data_bits: DataBits,
    /// Number of stop bits
    pub stop_bits: StopBits,
    /// Parity type
    pub parity: Parity,

    /// Clock mode (when the USART is used in synchronous mode)
    pub mode: Mode,

    /// If true: on a read-like method, if there is a latent error pending,
    /// the read will abort and the error will be reported and cleared
    ///
    /// If false: the error is ignored and cleared
    pub detect_previous_overrun: bool,

    /// If `None` (the default) then read-like calls on `BufferedUartRx` and `RingBufferedUartRx`
    /// typically only wake/return after line idle or after the buffer is at least half full
    /// (for `BufferedUartRx`) or the DMA buffer is written at the half or full positions
    /// (for `RingBufferedUartRx`), though it may also wake/return earlier in some circumstances.
    ///
    /// If `Some(n)` then such reads are also woken/return as soon as at least `n` words are
    /// available in the buffer, in addition to waking/returning when the conditions described
    /// above are met. `Some(0)` is treated as `None`. Setting this for `RingBufferedUartRx`
    /// will trigger an interrupt for every received word to check the buffer level, which may
    /// impact performance at high data rates.
    ///
    /// Has no effect on plain `Uart` or `UartRx` reads, which are specified to either
    /// return a single word, a full buffer, or after line idle.
    pub eager_reads: Option<usize>,

    /// Set this to true if the line is considered noise free.
    /// This will increase the receiver’s tolerance to clock deviations,
    /// but will effectively disable noise detection.
    #[cfg(not(usart_v1))]
    pub assume_noise_free: bool,

    /// Set this to true to swap the RX and TX pins.
    #[cfg(any(usart_v3, usart_v4))]
    pub swap_rx_tx: bool,

    /// Set this to true to invert TX pin signal values (V<sub>DD</sub> = 0/mark, Gnd = 1/idle).
    #[cfg(any(usart_v3, usart_v4))]
    pub invert_tx: bool,

    /// Set this to true to invert RX pin signal values (V<sub>DD</sub> = 0/mark, Gnd = 1/idle).
    #[cfg(any(usart_v3, usart_v4))]
    pub invert_rx: bool,

    /// Set this to true to enable the IrDA mode register
    pub irda_enable: bool,

    /// Set the pull configuration for the CK pin (if in synchronous slave mode).
    #[cfg(usart_v4)]
    pub ck_pull: Pull,

    /// Set the pull configuration for the RX pin.
    pub rx_pull: Pull,

    /// Set the pull configuration for the CTS pin.
    pub cts_pull: Pull,

    /// Set the pin configuration for the CK pin (if in synchronous master mode).
    pub ck_config: OutputConfig,

    /// Set the pin configuration for the TX pin.
    pub tx_config: OutputConfig,

    /// Set the pin configuration for the RTS pin.
    pub rts_config: OutputConfig,

    /// Set the pin configuration for the DE pin.
    pub de_config: OutputConfig,

    /// Set DE assertion time before the first start bit, 0-31 16ths of a bit period.
    #[cfg(not(any(usart_v1, usart_v2)))]
    pub de_assertion_time: u8,

    /// Set DE deassertion time after the last stop bit, 0-31 16ths of a bit period.
    #[cfg(not(any(usart_v1, usart_v2)))]
    pub de_deassertion_time: u8,

    #[cfg(usart_v4)]
    /// Transmit FIFO threshold: number of bytes that must be free for the buffered irq handler to run.
    pub tx_fifo_threshold: u8,

    #[cfg(usart_v4)]
    /// Receive FIFO threshold: number of bytes that must be available for the buffered irq handler to run.
    pub rx_fifo_threshold: u8,

    // private: set by new_half_duplex, not by the user.
    duplex: Duplex,
}

impl Config {
    fn tx_af(&self) -> AfType {
        #[cfg(any(usart_v3, usart_v4))]
        if self.swap_rx_tx {
            return AfType::input(self.rx_pull);
        };
        self.tx_config.af_type()
    }

    fn rx_af(&self) -> AfType {
        #[cfg(any(usart_v3, usart_v4))]
        if self.swap_rx_tx {
            return self.tx_config.af_type();
        };
        AfType::input(self.rx_pull)
    }

    fn raw_polarity(&self) -> vals::Cpol {
        match self.mode.polarity {
            Polarity::IdleHigh => vals::Cpol::High,
            Polarity::IdleLow => vals::Cpol::Low,
        }
    }

    fn raw_phase(&self) -> vals::Cpha {
        match self.mode.phase {
            Phase::CaptureOnSecondTransition => vals::Cpha::Second,
            Phase::CaptureOnFirstTransition => vals::Cpha::First,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            baudrate: 115200,
            data_bits: DataBits::DataBits8,
            stop_bits: StopBits::STOP1,
            parity: Parity::ParityNone,
            mode: Mode {
                polarity: Polarity::IdleLow,
                phase: Phase::CaptureOnFirstTransition,
                last_bit: false,
            },
            // historical behavior
            detect_previous_overrun: false,
            eager_reads: None,
            #[cfg(not(usart_v1))]
            assume_noise_free: false,
            #[cfg(any(usart_v3, usart_v4))]
            swap_rx_tx: false,
            #[cfg(any(usart_v3, usart_v4))]
            invert_tx: false,
            #[cfg(any(usart_v3, usart_v4))]
            invert_rx: false,
            irda_enable: false,
            #[cfg(usart_v4)]
            ck_pull: Pull::None,
            rx_pull: Pull::None,
            cts_pull: Pull::None,
            ck_config: OutputConfig::PushPull,
            tx_config: OutputConfig::PushPull,
            rts_config: OutputConfig::PushPull,
            de_config: OutputConfig::PushPull,
            #[cfg(not(any(usart_v1, usart_v2)))]
            de_assertion_time: 0,
            #[cfg(not(any(usart_v1, usart_v2)))]
            de_deassertion_time: 0,
            #[cfg(usart_v4)]
            tx_fifo_threshold: 6,
            #[cfg(usart_v4)]
            rx_fifo_threshold: 4,
            duplex: Duplex::Full,
        }
    }
}

/// Serial error
#[derive(Debug, Eq, PartialEq, Copy, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// Framing error
    Framing,
    /// Noise error
    Noise,
    /// RX buffer overrun
    Overrun,
    /// Parity check error
    Parity,
    /// Buffer too large for DMA
    BufferTooLong,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let message = match self {
            Self::Framing => "Framing Error",
            Self::Noise => "Noise Error",
            Self::Overrun => "RX Buffer Overrun",
            Self::Parity => "Parity Check Error",
            Self::BufferTooLong => "Buffer too large for DMA",
        };

        write!(f, "{}", message)
    }
}

impl core::error::Error for Error {}

enum ReadCompletionEvent {
    // DMA Read transfer completed first
    DmaCompleted,
    // Idle line detected first
    Idle(usize),
}

/// Bidirectional UART Driver, which acts as a combination of [`UartTx`] and [`UartRx`].
///
/// ### Notes on [`embedded_io::Read`]
///
/// `embedded_io::Read` requires guarantees that the base [`UartRx`] cannot provide.
///
/// See [`UartRx`] for more details, and see [`BufferedUart`] and [`RingBufferedUartRx`]
/// as alternatives that do provide the necessary guarantees for `embedded_io::Read`.
#[doc(alias = "USART")]
pub struct Uart<'d, M: PeriMode> {
    tx: UartTx<'d, M>,
    rx: UartRx<'d, M>,
}

impl<'d, M: PeriMode> SetConfig for Uart<'d, M> {
    type Config = Config;
    type ConfigError = ConfigError;

    fn set_config(&mut self, config: &Self::Config) -> Result<(), Self::ConfigError> {
        self.tx.set_config(config)?;
        self.rx.set_config(config)
    }
}

/// Tx-only UART Driver.
///
/// Can be obtained from [`Uart::split`], or can be constructed independently,
/// if you do not need the receiving half of the driver.
pub struct UartTx<'d, M: PeriMode> {
    info: &'static Info,
    state: &'static State,
    kernel_clock: Hertz,
    _ck: Option<Flex<'d>>,
    _tx: Option<Flex<'d>>,
    cts: Option<Flex<'d>>,
    _de: Option<Flex<'d>>,
    tx_dma: Option<ChannelAndRequest<'d>>,
    duplex: Duplex,
    _marker: PhantomData<M>,
}

impl<'d, M: PeriMode> SetConfig for UartTx<'d, M> {
    type Config = Config;
    type ConfigError = ConfigError;

    fn set_config(&mut self, config: &Self::Config) -> Result<(), Self::ConfigError> {
        self.set_config(config)
    }
}

/// Rx-only UART Driver.
///
/// Can be obtained from [`Uart::split`], or can be constructed independently,
/// if you do not need the transmitting half of the driver.
///
/// ### Notes on [`embedded_io::Read`]
///
/// `embedded_io::Read` requires guarantees that this struct cannot provide:
///
/// - Any data received between calls to [`UartRx::read`] or [`UartRx::blocking_read`]
///   will be thrown away, as `UartRx` is unbuffered.
///   Users of `embedded_io::Read` are likely to not expect this behavior
///   (for instance if they read multiple small chunks in a row).
/// - [`UartRx::read`] and [`UartRx::blocking_read`] only return once the entire buffer has been
///   filled, whereas `embedded_io::Read` requires us to fill the buffer with what we already
///   received, and only block/wait until the first byte arrived.
///   <br />
///   While [`UartRx::read_until_idle`] does return early, it will still eagerly wait for data until
///   the buffer is full or no data has been transmitted in a while,
///   which may not be what users of `embedded_io::Read` expect.
///
/// [`UartRx::into_ring_buffered`] can be called to equip `UartRx` with a buffer,
/// that it can then use to store data received between calls to `read`,
/// provided you are using DMA already.
///
/// Alternatively, you can use [`BufferedUartRx`], which is interrupt-based and which can also
/// store data received between calls.
///
/// Also see [this github comment](https://github.com/embassy-rs/embassy/pull/2185#issuecomment-1810047043).
pub struct UartRx<'d, M: PeriMode> {
    info: &'static Info,
    state: &'static State,
    kernel_clock: Hertz,
    _ck: Option<Flex<'d>>,
    rx: Option<Flex<'d>>,
    rts: Option<Flex<'d>>,
    rx_dma: Option<ChannelAndRequest<'d>>,
    detect_previous_overrun: bool,
    #[cfg(any(usart_v1, usart_v2))]
    buffered_sr: regs::Sr,
    _marker: PhantomData<M>,
}

impl<'d, M: PeriMode> SetConfig for UartRx<'d, M> {
    type Config = Config;
    type ConfigError = ConfigError;

    fn set_config(&mut self, config: &Self::Config) -> Result<(), Self::ConfigError> {
        self.set_config(config)
    }
}

impl<'d> UartTx<'d, Async> {
    /// Useful if you only want Uart Tx. It saves 1 pin and consumes a little less power.
    pub fn new<T: Instance, D: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        tx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(tx, config.tx_af()),
            None,
            new_dma!(tx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new tx-only UART with a clear-to-send pin
    pub fn new_with_cts<T: Instance, D: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        tx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(tx, config.tx_af()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            new_dma!(tx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new tx-only USART in synchronous master mode.
    pub fn new_master<T: Instance, D: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        tx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(tx, config.tx_af()),
            None,
            new_dma!(tx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new tx-only USART with a clear-to-send pin in synchronous master mode.
    pub fn new_master_with_cts<T: Instance, D: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        tx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(tx, config.tx_af()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            new_dma!(tx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    async fn write_helper<W: UsartWord>(&mut self, buffer: &[W]) -> Result<(), Error> {
        // Some instances work in Stop, but only with UESM set and a kernel clock that runs in
        // Stop. The driver sets up neither, so a transfer keeps the chip out of Stop.
        let _scoped_wake_guard = WakeGuard::no_stop();

        let r = self.info.regs;
        let half_duplex = r.cr3().read().hdsel();

        half_duplex_set_rx_tx_before_write(&r, self.duplex == Duplex::Half(HalfDuplexReadback::Readback));

        // Discard any TC completion latched from a *previous* transmission
        // (e.g. by the ring-buffered receiver's idle polling, which clears the
        // ISR and latches TC into `tc_flag`). A stale latch here would make a
        // subsequent `flush()` return while this transmission is still in
        // flight — in half-duplex mode that re-enables the receiver mid-write
        // and echoes the transmitted data.
        self.state.tc_flag.clear();

        let ch = self.tx_dma.as_mut().unwrap();
        r.cr3().set_bits(|reg| {
            reg.set_dmat(true);
        });
        // ST errata ES0565 / ES0499 (`USART_DMAREQUESTS_SW_WA`): clearing and re-setting `DMAT`
        // without toggling `UE` can stop the peripheral from generating TX DMA requests.
        #[cfg(not(any(
            stm32h503, stm32h523, stm32h533, stm32h562, stm32h563, stm32h573, stm32u575, stm32u585
        )))]
        let clear_dmat = DropGuard::new((), move |()| {
            r.cr3().clear_bits(|reg| {
                reg.set_dmat(false);
            });
        });
        // If we don't assign future to a variable, the data register pointer
        // is held across an await and makes the future non-Send.
        let transfer = unsafe { ch.write(buffer, W::tdr_ptr(r), Default::default()) };
        transfer.await;
        #[cfg(not(any(
            stm32h503, stm32h523, stm32h533, stm32h562, stm32h563, stm32h573, stm32u575, stm32u585
        )))]
        drop(clear_dmat);

        if half_duplex {
            // A concurrently running reader (e.g. a long-lived task parked in
            // `RingBufferedUartRx::wait_for_data_or_idle`) has no way to
            // notice that `RE` was just cleared for this write: the receiver
            // only gets re-enabled at the top of a *new* `read()` call, and a
            // task already parked inside one will never make it. Restore the
            // receiver here instead of leaving it to the other side. Flush
            // first so the last byte(s) have actually left the shift register
            // before RE comes back, otherwise the tail of this transmission
            // gets read back as incoming data.
            flush(self.info, self.state).await?;
            r.cr1().modify(|reg| {
                reg.set_re(true);
                reg.set_te(false);
            });
        }

        Ok(())
    }

    /// Initiate an asynchronous UART write
    pub async fn write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.write_helper(buffer).await
    }

    /// Initiate an asynchronous UART write of 16 bit words
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the peripheral
    /// transmits only the low-order bits of each word.
    pub async fn write_u16(&mut self, buffer: &[u16]) -> Result<(), Error> {
        self.write_helper(buffer).await
    }

    /// Wait until transmission complete
    pub async fn flush(&mut self) -> Result<(), Error> {
        let _scoped_wake_guard = WakeGuard::no_stop();

        flush(self.info, self.state).await
    }
}

impl<'d> UartTx<'d, Blocking> {
    /// Create a new blocking tx-only UART with no hardware flow control.
    ///
    /// Useful if you only want Uart Tx. It saves 1 pin and consumes a little less power.
    pub fn new_blocking<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(tx, config.tx_af()),
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new blocking tx-only UART with a clear-to-send pin
    pub fn new_blocking_with_cts<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(tx, config.tx_af()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new blocking tx-only USART in synchronous master mode.
    pub fn new_blocking_master<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.tx_config.af_type()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new blocking tx-only USART with a clear-to-send pin in synchronous master mode.
    pub fn new_blocking_master_with_cts<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.tx_config.af_type()),
            new_pin!(tx, config.tx_af()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }
}

impl<'d, M: PeriMode> UartTx<'d, M> {
    fn new_inner<T: Instance>(
        _peri: Peri<'d, T>,
        ck: Option<Flex<'d>>,
        tx: Option<Flex<'d>>,
        cts: Option<Flex<'d>>,
        tx_dma: Option<ChannelAndRequest<'d>>,
        config: Config,
        #[cfg(usart_v4)] slave: bool,
    ) -> Result<Self, ConfigError> {
        let mut this = Self {
            info: T::info(),
            state: T::state(),
            kernel_clock: T::frequency(),
            _ck: ck,
            _tx: tx,
            cts,
            _de: None,
            tx_dma,
            duplex: config.duplex,
            _marker: PhantomData,
        };
        this.enable_and_configure(
            &config,
            #[cfg(usart_v4)]
            slave,
        )?;
        Ok(this)
    }

    fn enable_and_configure(&mut self, config: &Config, #[cfg(usart_v4)] slave: bool) -> Result<(), ConfigError> {
        let info = self.info;
        let state = self.state;
        state.tx_rx_refcount.store(1, Ordering::Relaxed);

        info.rcc.enable_and_reset();

        info.regs.cr3().modify(|w| {
            w.set_ctse(self.cts.is_some());
        });
        configure(
            info,
            self.kernel_clock,
            config,
            self._ck.is_some(),
            false,
            true,
            #[cfg(usart_v4)]
            slave,
        )?;

        Ok(())
    }

    /// Reconfigure the driver
    pub fn set_config(&mut self, config: &Config) -> Result<(), ConfigError> {
        reconfigure(self.info, self.kernel_clock, config)
    }

    fn blocking_write_helper<W: UsartWord>(&mut self, buffer: &[W]) -> Result<(), Error> {
        let r = self.info.regs;
        let half_duplex = r.cr3().read().hdsel();

        half_duplex_set_rx_tx_before_write(&r, self.duplex == Duplex::Half(HalfDuplexReadback::Readback));

        // See `write`: discard a TC latch left over from a previous transmission.
        self.state.tc_flag.clear();

        for &b in buffer {
            while !sr(r).read().txe() {}
            unsafe { W::tdr_ptr(r).write_volatile(b) };
        }

        if half_duplex {
            // See `write`: restore the receiver ourselves rather than leaving
            // it to a reader that may already be parked waiting for data.
            blocking_flush(self.info)?;
            r.cr1().modify(|reg| {
                reg.set_re(true);
                reg.set_te(false);
            });
        }

        Ok(())
    }

    /// Perform a blocking UART write
    pub fn blocking_write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.blocking_write_helper(buffer)
    }

    /// Perform a blocking UART write of 16 bit words
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the peripheral
    /// transmits only the low-order bits of each word.
    pub fn blocking_write_u16(&mut self, buffer: &[u16]) -> Result<(), Error> {
        self.blocking_write_helper(buffer)
    }

    /// Block until transmission complete
    pub fn blocking_flush(&mut self) -> Result<(), Error> {
        blocking_flush(self.info)
    }

    /// Send break character
    pub fn send_break(&self) {
        send_break(&self.info.regs);
    }

    /// Set baudrate
    pub fn set_baudrate(&self, baudrate: u32) -> Result<(), ConfigError> {
        set_baudrate(self.info, self.kernel_clock, baudrate)
    }
}

/// Wait until transmission complete
async fn flush(info: &Info, state: &State) -> Result<(), Error> {
    let r = info.regs;
    if r.cr1().read().te() && !sr(r).read().tc() {
        r.cr1().set_bits(|w| {
            // enable Transmission Complete interrupt
            w.set_tcie(true);
        });

        compiler_fence(Ordering::SeqCst);

        // future which completes when Transmission complete is detected
        let abort = poll_fn(move |cx| {
            state.tx_waker.register(cx.waker());

            let sr = sr(r).read();
            if sr.tc() || state.tc_flag.clear() {
                // Transmission complete detected
                return Poll::Ready(());
            }

            Poll::Pending
        });

        abort.await;
    }

    Ok(())
}

fn blocking_flush(info: &Info) -> Result<(), Error> {
    let r = info.regs;
    if r.cr1().read().te() {
        while !sr(r).read().tc() {}
    }

    Ok(())
}

/// Send break character
pub fn send_break(regs: &Regs) {
    // Busy wait until previous break has been sent
    #[cfg(any(usart_v1, usart_v2))]
    while regs.cr1().read().sbk() {}
    #[cfg(any(usart_v3, usart_v4))]
    while regs.isr().read().sbkf() {}

    // Send break right after completing the current character transmission
    #[cfg(any(usart_v1, usart_v2))]
    regs.cr1().set_bits(|w| w.set_sbk(true));
    #[cfg(any(usart_v3, usart_v4))]
    regs.rqr().write(|w| w.set_sbkrq(true));
}

/// Enable Transmitter and disable Receiver for Half-Duplex mode
/// In case of readback, keep Receiver enabled
fn half_duplex_set_rx_tx_before_write(r: &Regs, enable_readback: bool) {
    let mut cr1 = r.cr1().read();
    if r.cr3().read().hdsel() {
        cr1.set_te(true);
        cr1.set_re(enable_readback);
        r.cr1().write_value(cr1);
    }
}

impl<'d> UartRx<'d, Async> {
    /// Create a new rx-only UART with no hardware flow control.
    ///
    /// Useful if you only want Uart Rx. It saves 1 pin and consumes a little less power.
    pub fn new<T: Instance, D: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            None,
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new rx-only UART with a request-to-send pin
    pub fn new_with_rts<T: Instance, D: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        rx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new rx-only USART in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_slave<T: Instance, D: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            None,
            new_dma!(rx_dma, _irq),
            config,
            true,
        )
    }

    /// Create a new rx-only USART with a request-to-send pin in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_slave_with_rts<T: Instance, D: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        rx_dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_dma!(rx_dma, _irq),
            config,
            true,
        )
    }

    fn can_stop(&self) -> bool {
        #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
        {
            (self.info.kernel_clock_survives_stop)() && self.info.rcc.has_stop_clock()
        }
        #[cfg(not(all(feature = "low-power", any(usart_v3, usart_v4))))]
        {
            false
        }
    }

    /// Initiate an asynchronous UART read
    pub async fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        let _scoped_wake_guard = (!self.can_stop()).then(WakeGuard::no_stop);

        self.inner_read(buffer, false).await?;

        Ok(())
    }

    /// Initiate an asynchronous UART read of 16 bit words
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the high-order
    /// bits of each received word are zero.
    pub async fn read_u16(&mut self, buffer: &mut [u16]) -> Result<(), Error> {
        let _scoped_wake_guard = (!self.can_stop()).then(WakeGuard::no_stop);

        self.inner_read(buffer, false).await?;

        Ok(())
    }

    /// Initiate an asynchronous read with idle line detection enabled.
    ///
    /// **WARNING:** In synchronous mode, idle detection does not work, and this behaves
    /// as if you had called [`read(buffer)`](Self::read) instead!
    pub async fn read_until_idle(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        let _scoped_wake_guard = (!self.can_stop()).then(WakeGuard::no_stop);

        self.inner_read(buffer, true).await
    }

    /// Initiate an asynchronous read of 16 bit words with idle line detection enabled.
    ///
    /// Returns the number of words received.
    ///
    /// **WARNING:** In synchronous mode, idle detection does not work, and this behaves
    /// as if you had called [`read_u16(buffer)`](Self::read_u16) instead!
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the high-order
    /// bits of each received word are zero.
    pub async fn read_until_idle_u16(&mut self, buffer: &mut [u16]) -> Result<usize, Error> {
        let _scoped_wake_guard = (!self.can_stop()).then(WakeGuard::no_stop);

        self.inner_read(buffer, true).await
    }

    async fn inner_read_run<W: UsartWord>(
        &mut self,
        buffer: &mut [W],
        enable_idle_line_detection: bool,
    ) -> Result<ReadCompletionEvent, Error> {
        let r = self.info.regs;

        // Call flush for Half-Duplex mode if some bytes were written and flush was not called.
        // It prevents reading of bytes which have just been written.
        if r.cr3().read().hdsel() && r.cr1().read().te() {
            flush(self.info, self.state).await?;

            // Disable Transmitter and enable Receiver after flush
            r.cr1().set_bits(|reg| {
                reg.set_re(true);
            });

            r.cr1().clear_bits(|reg| {
                reg.set_te(false);
            });
        }

        // make sure USART state is restored to neutral state when this future is dropped
        let on_drop = DropGuard::new((), move |()| {
            // clear all interrupts and DMA Rx Request
            r.cr1().clear_bits(|w| {
                // disable RXNE interrupt
                w.set_rxneie(false);
                // disable parity interrupt
                w.set_peie(false);
                // disable idle line interrupt
                w.set_idleie(false);
                #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
                w.set_uesm(false);
            });
            r.cr3().clear_bits(|w| {
                // disable Error Interrupt: (Frame error, Noise error, Overrun error)
                w.set_eie(false);
                // disable DMA Rx Request
                w.set_dmar(false);
                #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
                w.set_wufie(false);
            });
        });

        let buffer_len = buffer.len();

        r.cr1().clear_bits(|w| {
            // disable RXNE interrupt
            w.set_rxneie(false);
        });

        let pce = r.cr1().read().pce();
        r.cr1().set_bits(|w| {
            // enable parity interrupt if not ParityNone
            w.set_peie(pce);
        });

        // A frame that already ended: what it left waiting is this read's whole result.
        let idle_pending = enable_idle_line_detection && sr(r).read().idle();
        // Bytes received before DMAR is set raise no DMA request (#1426), so they can't be left for
        // the DMA. Take them into the front of the buffer, rather than drop them, and DMA the rest.
        // Clear ORE just before enabling the DMA request too: it can be mandatory for the second
        // transfer.
        let taken = take_received(r, buffer, !self.detect_previous_overrun);
        if taken == buffer_len {
            return Ok(ReadCompletionEvent::DmaCompleted);
        }
        if idle_pending && taken > 0 {
            return Ok(ReadCompletionEvent::Idle(taken));
        }

        #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
        let mut taken = taken;
        #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
        let mut _burst_wake_guard = None;
        #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
        if self.can_stop() {
            let cur_sr = sr(r).read();
            let has_err = cur_sr.pe() || cur_sr.fe() || cur_sr.ne() || cur_sr.ore();
            if taken == 0 && !idle_pending && !has_err {
                // Allow Stop mode while waiting for the first byte, then block Stop
                // once DMA takes over until IDLE or buffer completion.
                r.icr().write(|w| w.set_wuf(true));
                r.cr3().set_bits(|w| {
                    w.set_eie(true);
                    w.set_wufie(true);
                });
                // Keep the peripheral clock available in Stop so WUF/RXNE can wake us.
                let info = self.info;
                let _stop_clock_guard = DropGuard::new((), move |()| info.rcc.disable_stop_clock());
                self.info.rcc.enable_stop_clock();
                r.cr1().set_bits(|w| {
                    w.set_uesm(true);
                    w.set_rxneie(true);
                });
                compiler_fence(Ordering::SeqCst);

                let s = self.state;
                poll_fn(|cx| {
                    s.rx_waker.register(cx.waker());
                    let cur_sr = sr(r).read();
                    if cur_sr.rxne()
                        || cur_sr.wuf()
                        || cur_sr.pe()
                        || cur_sr.fe()
                        || cur_sr.ne()
                        || cur_sr.ore()
                        || (enable_idle_line_detection && cur_sr.idle())
                        || !r.cr1().read().rxneie()
                    {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;

                r.cr1().clear_bits(|w| {
                    w.set_rxneie(false);
                    w.set_uesm(false);
                });
                r.cr3().clear_bits(|w| {
                    w.set_wufie(false);
                });

                _burst_wake_guard = Some(WakeGuard::no_stop());
                let idle_after_wake = enable_idle_line_detection && sr(r).read().idle();
                taken = take_received(r, buffer, !self.detect_previous_overrun);
                if taken == buffer_len {
                    return Ok(ReadCompletionEvent::DmaCompleted);
                }
                if idle_after_wake && taken > 0 {
                    return Ok(ReadCompletionEvent::Idle(taken));
                }
            } else {
                _burst_wake_guard = Some(WakeGuard::no_stop());
            }
        }

        let ch = self.rx_dma.as_mut().unwrap();

        // Start USART DMA
        // will not do anything yet because DMAR is not yet set
        // future which will complete when DMA Read request completes
        let transfer = unsafe { ch.read(W::rdr_ptr(r), &mut buffer[taken..], Default::default()) };

        r.cr3().set_bits(|w| {
            // enable Error Interrupt: (Frame error, Noise error, Overrun error)
            w.set_eie(true);
            // enable DMA Rx Request
            w.set_dmar(true);
        });

        compiler_fence(Ordering::SeqCst);

        // In case of errors already pending when reception started, interrupts may have already been raised
        // and lead to reception abortion (Overrun error for instance). In such a case, all interrupts
        // have been disabled in interrupt handler and DMA Rx Request has been disabled.

        let cr3 = r.cr3().read();

        if !cr3.dmar() {
            // something went wrong
            // because the only way to get this flag cleared is to have an interrupt

            // DMA will be stopped when transfer is dropped

            let sr = sr(r).read();
            clear_rx_flags(r, sr);

            if sr.pe() {
                return Err(Error::Parity);
            }
            if sr.fe() {
                return Err(Error::Framing);
            }
            if sr.ne() {
                return Err(Error::Noise);
            }
            if sr.ore() {
                return Err(Error::Overrun);
            }

            unreachable!();
        }

        if enable_idle_line_detection {
            // clear idle flag
            let sr = sr(r).read();
            clear_rx_flags(r, sr);

            // enable idle interrupt
            r.cr1().set_bits(|w| {
                w.set_idleie(true);
            });
        }

        compiler_fence(Ordering::SeqCst);

        // future which completes when idle line or error is detected
        let s = self.state;
        let abort = poll_fn(move |cx| {
            s.rx_waker.register(cx.waker());

            let sr = sr(r).read();

            clear_rx_flags(r, sr);

            if enable_idle_line_detection {
                // enable idle interrupt
                r.cr1().set_bits(|w| {
                    w.set_idleie(true);
                });
            }

            compiler_fence(Ordering::SeqCst);

            let has_errors = sr.pe() || sr.fe() || sr.ne() || sr.ore();

            if has_errors {
                // all Rx interrupts and Rx DMA Request have already been cleared in interrupt handler

                if sr.pe() {
                    return Poll::Ready(Err(Error::Parity));
                }
                if sr.fe() {
                    return Poll::Ready(Err(Error::Framing));
                }
                if sr.ne() {
                    return Poll::Ready(Err(Error::Noise));
                }
                if sr.ore() {
                    return Poll::Ready(Err(Error::Overrun));
                }
            }

            if enable_idle_line_detection && sr.idle() {
                // Idle line detected
                return Poll::Ready(Ok(()));
            }

            Poll::Pending
        });

        // wait for the first of DMA request or idle line detected to completes
        let mut transfer = transfer;
        let r = match select(&mut transfer, abort).await {
            // DMA transfer completed first
            Either::First(()) => Ok(ReadCompletionEvent::DmaCompleted),

            // Idle line detected first
            Either::Second(Ok(())) => Ok(ReadCompletionEvent::Idle(
                buffer_len - transfer.get_remaining_transfers() as usize,
            )),

            // error occurred
            Either::Second(Err(e)) => Err(e),
        };

        // when transfer is dropped, it will stop the DMA request
        drop(transfer);
        drop(on_drop);

        r
    }

    async fn inner_read<W: UsartWord>(
        &mut self,
        buffer: &mut [W],
        enable_idle_line_detection: bool,
    ) -> Result<usize, Error> {
        if buffer.is_empty() {
            return Ok(0);
        } else if buffer.len() > 0xFFFF {
            return Err(Error::BufferTooLong);
        }

        let buffer_len = buffer.len();

        // wait for DMA to complete or IDLE line detection if requested
        let res = self.inner_read_run(buffer, enable_idle_line_detection).await;

        match res {
            Ok(ReadCompletionEvent::DmaCompleted) => Ok(buffer_len),
            Ok(ReadCompletionEvent::Idle(n)) => Ok(n),
            Err(e) => Err(e),
        }
    }
}

impl<'d> UartRx<'d, Blocking> {
    /// Create a new rx-only UART with no hardware flow control.
    ///
    /// Useful if you only want Uart Rx. It saves 1 pin and consumes a little less power.
    pub fn new_blocking<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new rx-only UART with a request-to-send pin
    pub fn new_blocking_with_rts<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new rx-only USART in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_blocking_slave<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            None,
            None,
            config,
            true,
        )
    }

    /// Create a new rx-only USART with a request-to-send pin in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_blocking_slave_with_rts<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            None,
            config,
            true,
        )
    }
}

impl<'d, M: PeriMode> UartRx<'d, M> {
    fn new_inner<T: Instance>(
        _peri: Peri<'d, T>,
        ck: Option<Flex<'d>>,
        rx: Option<Flex<'d>>,
        rts: Option<Flex<'d>>,
        rx_dma: Option<ChannelAndRequest<'d>>,
        config: Config,
        #[cfg(usart_v4)] slave: bool,
    ) -> Result<Self, ConfigError> {
        let mut this = Self {
            _marker: PhantomData,
            info: T::info(),
            state: T::state(),
            kernel_clock: T::frequency(),
            _ck: ck,
            rx,
            rts,
            rx_dma,
            detect_previous_overrun: config.detect_previous_overrun,
            #[cfg(any(usart_v1, usart_v2))]
            buffered_sr: regs::Sr(0),
        };
        this.enable_and_configure(
            &config,
            #[cfg(usart_v4)]
            slave,
        )?;
        Ok(this)
    }

    fn enable_and_configure(&mut self, config: &Config, #[cfg(usart_v4)] slave: bool) -> Result<(), ConfigError> {
        let info = self.info;
        let state = self.state;
        state.tx_rx_refcount.store(1, Ordering::Relaxed);
        state
            .eager_reads
            .store(config.eager_reads.unwrap_or(0), Ordering::Relaxed);

        info.rcc.enable_and_reset();

        info.regs.cr3().write(|w| {
            w.set_rtse(self.rts.is_some());
        });

        configure(
            info,
            self.kernel_clock,
            config,
            self._ck.is_some(),
            true,
            false,
            #[cfg(usart_v4)]
            slave,
        )?;

        info.interrupt.unpend();
        unsafe { info.interrupt.enable() };

        Ok(())
    }

    /// Reconfigure the driver
    pub fn set_config(&mut self, config: &Config) -> Result<(), ConfigError> {
        self.state
            .eager_reads
            .store(config.eager_reads.unwrap_or(0), Ordering::Relaxed);
        reconfigure(self.info, self.kernel_clock, config)
    }

    #[cfg(any(usart_v1, usart_v2))]
    fn check_rx_flags(&mut self) -> Result<bool, Error> {
        let r = self.info.regs;
        loop {
            // Handle all buffered error flags.
            if self.buffered_sr.pe() {
                self.buffered_sr.set_pe(false);
                return Err(Error::Parity);
            } else if self.buffered_sr.fe() {
                self.buffered_sr.set_fe(false);
                return Err(Error::Framing);
            } else if self.buffered_sr.ne() {
                self.buffered_sr.set_ne(false);
                return Err(Error::Noise);
            } else if self.buffered_sr.ore() {
                self.buffered_sr.set_ore(false);
                return Err(Error::Overrun);
            } else if self.buffered_sr.rxne() {
                self.buffered_sr.set_rxne(false);
                return Ok(true);
            } else {
                // No error flags from previous iterations were set: Check the actual status register
                let sr = r.sr().read();
                if !sr.rxne() {
                    return Ok(false);
                }

                // Buffer the status register and let the loop handle the error flags.
                self.buffered_sr = sr;
            }
        }
    }

    #[cfg(any(usart_v3, usart_v4))]
    fn check_rx_flags(&mut self) -> Result<bool, Error> {
        let r = self.info.regs;
        let sr = r.isr().read();
        if sr.pe() {
            r.icr().write(|w| w.set_pe(true));
            return Err(Error::Parity);
        } else if sr.fe() {
            r.icr().write(|w| w.set_fe(true));
            return Err(Error::Framing);
        } else if sr.ne() {
            r.icr().write(|w| w.set_ne(true));
            return Err(Error::Noise);
        } else if sr.ore() {
            r.icr().write(|w| w.set_ore(true));
            return Err(Error::Overrun);
        }
        Ok(sr.rxne())
    }

    fn blocking_read_helper<W: UsartWord>(&mut self, buffer: &mut [W]) -> Result<(), Error> {
        let r = self.info.regs;

        // Call flush for Half-Duplex mode if some bytes were written and flush was not called.
        // It prevents reading of bytes which have just been written.
        if r.cr3().read().hdsel() && r.cr1().read().te() {
            blocking_flush(self.info)?;

            // Disable Transmitter and enable Receiver after flush
            r.cr1().set_bits(|reg| {
                reg.set_re(true);
            });

            r.cr1().clear_bits(|reg| {
                reg.set_te(false);
            });
        }

        for b in buffer {
            while !self.check_rx_flags()? {}
            unsafe { *b = W::rdr_ptr(r).read_volatile() }
        }
        Ok(())
    }

    /// Perform a blocking read into `buffer`
    pub fn blocking_read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.blocking_read_helper(buffer)
    }

    /// Perform a blocking read of 16 bit words into `buffer`
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the high-order
    /// bits of each received word are zero.
    pub fn blocking_read_u16(&mut self, buffer: &mut [u16]) -> Result<(), Error> {
        self.blocking_read_helper(buffer)
    }

    /// Set baudrate
    pub fn set_baudrate(&self, baudrate: u32) -> Result<(), ConfigError> {
        set_baudrate(self.info, self.kernel_clock, baudrate)
    }
}

impl<'d, M: PeriMode> UartTx<'d, M> {
    /// Borrow the transmitter, yielding an owned half valid for the borrow.
    ///
    /// The pins stay with `self`; the borrowed half only needs the register
    /// block, the shared state and the DMA channel.
    fn reborrow(&mut self) -> UartTx<'_, M> {
        self.state.tx_rx_refcount.increment();
        UartTx {
            info: self.info,
            state: self.state,
            kernel_clock: self.kernel_clock,
            _ck: None,
            _tx: None,
            cts: None,
            _de: None,
            tx_dma: self.tx_dma.as_mut().map(|dma| dma.reborrow()),
            duplex: self.duplex,
            _marker: PhantomData,
        }
    }
}

impl<'d, M: PeriMode> UartRx<'d, M> {
    /// Borrow the receiver, yielding an owned half valid for the borrow.
    ///
    /// The pins stay with `self`; the borrowed half only needs the register
    /// block, the shared state and the DMA channel.
    fn reborrow(&mut self) -> UartRx<'_, M> {
        self.state.tx_rx_refcount.increment();
        UartRx {
            info: self.info,
            state: self.state,
            kernel_clock: self.kernel_clock,
            _ck: None,
            rx: None,
            rts: None,
            rx_dma: self.rx_dma.as_mut().map(|dma| dma.reborrow()),
            detect_previous_overrun: self.detect_previous_overrun,
            #[cfg(any(usart_v1, usart_v2))]
            buffered_sr: self.buffered_sr,
            _marker: PhantomData,
        }
    }
}

impl<'d, M: PeriMode> Drop for UartTx<'d, M> {
    fn drop(&mut self) {
        drop_tx_rx(self.info, self.state);
    }
}

impl<'d, M: PeriMode> Drop for UartRx<'d, M> {
    fn drop(&mut self) {
        drop_tx_rx(self.info, self.state);
    }
}

fn drop_tx_rx(info: &Info, state: &State) {
    if state.tx_rx_refcount.decrement() == 1 {
        let r = info.regs;
        r.cr1().modify(|w| {
            w.set_rxneie(false);
            w.set_peie(false);
            w.set_idleie(false);
            w.set_tcie(false);
            w.set_txeie(false);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_uesm(false);
        });
        r.cr3().modify(|w| {
            w.set_eie(false);
            w.set_dmar(false);
            w.set_dmat(false);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_wufie(false);
            #[cfg(usart_v4)]
            {
                w.set_rxftie(false);
                w.set_txftie(false);
            }
        });
        #[cfg(any(usart_v3, usart_v4))]
        clear_interrupt_flags(r, sr(r).read());
        info.interrupt.unpend();
        info.rcc.disable();
    }
}

impl<'d> Uart<'d, Async> {
    /// Create a new bidirectional UART
    pub fn new<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new bidirectional UART with request-to-send and clear-to-send pins
    pub fn new_with_rtscts<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    #[cfg(not(any(usart_v1, usart_v2)))]
    /// Create a new bidirectional UART with a driver-enable pin
    pub fn new_with_de<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        de: Peri<'d, if_afio!(impl DePin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            new_pin!(de, config.de_config.af_type()),
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a single-wire half-duplex Uart transceiver on a single Tx pin.
    ///
    /// See [`new_half_duplex_on_rx`][`Self::new_half_duplex_on_rx`] if you would prefer to use an Rx pin
    /// (when it is available for your chip). There is no functional difference between these methods, as both
    /// allow bidirectional communication.
    ///
    /// The TX pin is always released when no data is transmitted. Thus, it acts as a standard
    /// I/O in idle or in reception. It means that the I/O must be configured so that TX is
    /// configured as alternate function open-drain with an external pull-up
    /// Apart from this, the communication protocol is similar to normal USART mode. Any conflict
    /// on the line must be managed by software (for instance by using a centralized arbiter).
    #[doc(alias("HDSEL"))]
    pub fn new_half_duplex<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        mut config: Config,
        readback: HalfDuplexReadback,
    ) -> Result<Self, ConfigError> {
        #[cfg(not(any(usart_v1, usart_v2)))]
        {
            config.swap_rx_tx = false;
        }
        config.duplex = Duplex::Half(readback);

        Self::new_inner(
            peri,
            None,
            None,
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a single-wire half-duplex Uart transceiver on a single Rx pin.
    ///
    /// See [`new_half_duplex`][`Self::new_half_duplex`] if you would prefer to use an Tx pin.
    /// There is no functional difference between these methods, as both allow bidirectional communication.
    ///
    /// The pin is always released when no data is transmitted. Thus, it acts as a standard
    /// I/O in idle or in reception.
    /// Apart from this, the communication protocol is similar to normal USART mode. Any conflict
    /// on the line must be managed by software (for instance by using a centralized arbiter).
    #[cfg(not(any(usart_v1, usart_v2)))]
    #[doc(alias("HDSEL"))]
    pub fn new_half_duplex_on_rx<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        mut config: Config,
        readback: HalfDuplexReadback,
    ) -> Result<Self, ConfigError> {
        config.swap_rx_tx = true;
        config.duplex = Duplex::Half(readback);

        Self::new_inner(
            peri,
            None,
            None,
            None,
            new_pin!(rx, config.rx_af()),
            None,
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new bidirectional USART in synchronous master mode
    pub fn new_master<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new bidirectional USART with request-to-send and clear-to-send pins in synchronous master mode
    pub fn new_master_with_rtscts<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    #[cfg(not(any(usart_v1, usart_v2)))]
    /// Create a new bidirectional USART with a driver-enable pin in synchronous master mode
    pub fn new_master_with_de<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        de: Peri<'d, if_afio!(impl DePin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            new_pin!(de, config.de_config.af_type()),
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new bidirectional USART in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_slave<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            true,
        )
    }

    /// Create a new bidirectional USART with request-to-send and clear-to-send pins in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_slave_with_rtscts<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
            true,
        )
    }

    /// Perform an asynchronous write
    pub async fn write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.tx.write(buffer).await
    }

    /// Perform an asynchronous write of 16 bit words
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the peripheral
    /// transmits only the low-order bits of each word.
    pub async fn write_u16(&mut self, buffer: &[u16]) -> Result<(), Error> {
        self.tx.write_u16(buffer).await
    }

    /// Wait until transmission complete
    pub async fn flush(&mut self) -> Result<(), Error> {
        self.tx.flush().await
    }

    /// Perform an asynchronous read into `buffer`
    pub async fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.rx.read(buffer).await
    }

    /// Perform an asynchronous read into `buffer` using 16 bit words
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the high-order
    /// bits of each received word are zero.
    pub async fn read_u16(&mut self, buffer: &mut [u16]) -> Result<(), Error> {
        self.rx.read_u16(buffer).await
    }

    /// Perform an an asynchronous read with idle line detection enabled.
    ///
    /// **WARNING:** In synchronous mode, idle detection does not work, and this behaves
    /// as if you had called [`read(buffer)`](Self::read) instead!
    pub async fn read_until_idle(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        self.rx.read_until_idle(buffer).await
    }

    /// Perform an asynchronous read with idle line detection enabled using 16 bit words.
    ///
    /// **WARNING:** In synchronous mode, idle detection does not work, and this behaves
    /// as if you had called [`read_u16(buffer)`](Self::read_u16) instead!
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the high-order
    /// bits of each received word are zero.
    pub async fn read_until_idle_u16(&mut self, buffer: &mut [u16]) -> Result<usize, Error> {
        self.rx.read_until_idle_u16(buffer).await
    }
}

impl<'d> Uart<'d, Blocking> {
    /// Create a new blocking bidirectional UART.
    pub fn new_blocking<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new bidirectional UART with request-to-send and clear-to-send pins
    pub fn new_blocking_with_rtscts<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    #[cfg(not(any(usart_v1, usart_v2)))]
    /// Create a new bidirectional UART with a driver-enable pin
    pub fn new_blocking_with_de<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        de: Peri<'d, if_afio!(impl DePin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            None,
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            new_pin!(de, config.de_config.af_type()),
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a single-wire half-duplex Uart transceiver on a single Tx pin.
    ///
    /// See [`new_half_duplex_on_rx`][`Self::new_half_duplex_on_rx`] if you would prefer to use an Rx pin
    /// (when it is available for your chip). There is no functional difference between these methods, as both
    /// allow bidirectional communication.
    ///
    /// The pin is always released when no data is transmitted. Thus, it acts as a standard
    /// I/O in idle or in reception.
    /// Apart from this, the communication protocol is similar to normal USART mode. Any conflict
    /// on the line must be managed by software (for instance by using a centralized arbiter).
    #[doc(alias("HDSEL"))]
    pub fn new_blocking_half_duplex<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        mut config: Config,
        readback: HalfDuplexReadback,
    ) -> Result<Self, ConfigError> {
        #[cfg(not(any(usart_v1, usart_v2)))]
        {
            config.swap_rx_tx = false;
        }
        config.duplex = Duplex::Half(readback);

        Self::new_inner(
            peri,
            None,
            None,
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a single-wire half-duplex Uart transceiver on a single Rx pin.
    ///
    /// See [`new_half_duplex`][`Self::new_half_duplex`] if you would prefer to use an Tx pin.
    /// There is no functional difference between these methods, as both allow bidirectional communication.
    ///
    /// The pin is always released when no data is transmitted. Thus, it acts as a standard
    /// I/O in idle or in reception.
    /// Apart from this, the communication protocol is similar to normal USART mode. Any conflict
    /// on the line must be managed by software (for instance by using a centralized arbiter).
    #[cfg(not(any(usart_v1, usart_v2)))]
    #[doc(alias("HDSEL"))]
    pub fn new_blocking_half_duplex_on_rx<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        mut config: Config,
        readback: HalfDuplexReadback,
    ) -> Result<Self, ConfigError> {
        config.swap_rx_tx = true;
        config.duplex = Duplex::Half(readback);

        Self::new_inner(
            peri,
            None,
            None,
            None,
            new_pin!(rx, config.rx_af()),
            None,
            None,
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new blocking bidirectional USART in synchronous master mode
    pub fn new_blocking_master<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new bidirectional USART with request-to-send and clear-to-send pins in synchronous master mode
    pub fn new_blocking_master_with_rtscts<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    #[cfg(not(any(usart_v1, usart_v2)))]
    /// Create a new bidirectional USART with a driver-enable pin in synchronous master mode
    pub fn new_blocking_master_with_de<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        de: Peri<'d, if_afio!(impl DePin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, config.ck_config.af_type()),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            new_pin!(de, config.de_config.af_type()),
            None,
            None,
            config,
            #[cfg(usart_v4)]
            false,
        )
    }

    /// Create a new blocking bidirectional USART in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_blocking_slave<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            None,
            None,
            None,
            None,
            None,
            config,
            true,
        )
    }

    /// Create a new bidirectional USART with request-to-send and clear-to-send pins in synchronous slave mode
    #[cfg(usart_v4)]
    pub fn new_blocking_slave_with_rtscts<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        tx: Peri<'d, if_afio!(impl TxPin<T, A>)>,
        rx: Peri<'d, if_afio!(impl RxPin<T, A>)>,
        rts: Peri<'d, if_afio!(impl RtsPin<T, A>)>,
        cts: Peri<'d, if_afio!(impl CtsPin<T, A>)>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            peri,
            new_pin!(ck, AfType::input(config.ck_pull)),
            new_pin!(rx, config.rx_af()),
            new_pin!(tx, config.tx_af()),
            new_pin!(rts, config.rts_config.af_type()),
            new_pin!(cts, AfType::input(config.cts_pull)),
            None,
            None,
            None,
            config,
            true,
        )
    }
}

impl<'d, M: PeriMode> Uart<'d, M> {
    fn new_inner<T: Instance>(
        _peri: Peri<'d, T>,
        ck: Option<Flex<'d>>,
        rx: Option<Flex<'d>>,
        tx: Option<Flex<'d>>,
        rts: Option<Flex<'d>>,
        cts: Option<Flex<'d>>,
        de: Option<Flex<'d>>,
        tx_dma: Option<ChannelAndRequest<'d>>,
        rx_dma: Option<ChannelAndRequest<'d>>,
        config: Config,
        #[cfg(usart_v4)] slave: bool,
    ) -> Result<Self, ConfigError> {
        let info = T::info();
        let state = T::state();
        let kernel_clock = T::frequency();

        // Make sure we assign the correct pins to the correct instance.
        // Otherwise, the USART stops working if we drop one half of the
        // tuple returned by self.split().
        #[cfg(any(usart_v3, usart_v4))]
        let (rx, tx) = if config.swap_rx_tx { (tx, rx) } else { (rx, tx) };

        let mut this = Self {
            tx: UartTx {
                _marker: PhantomData,
                info,
                state,
                kernel_clock,
                _ck: ck,
                _tx: tx,
                cts,
                _de: de,
                tx_dma,
                duplex: config.duplex,
            },
            rx: UartRx {
                _marker: PhantomData,
                info,
                state,
                kernel_clock,
                _ck: None,
                rx,
                rts,
                rx_dma,
                detect_previous_overrun: config.detect_previous_overrun,
                #[cfg(any(usart_v1, usart_v2))]
                buffered_sr: regs::Sr(0),
            },
        };
        this.enable_and_configure(
            &config,
            #[cfg(usart_v4)]
            slave,
        )?;
        Ok(this)
    }

    fn enable_and_configure(&mut self, config: &Config, #[cfg(usart_v4)] slave: bool) -> Result<(), ConfigError> {
        let info = self.rx.info;
        let state = self.rx.state;
        state.tx_rx_refcount.store(2, Ordering::Relaxed);
        state
            .eager_reads
            .store(config.eager_reads.unwrap_or(0), Ordering::Relaxed);

        info.rcc.enable_and_reset();

        info.regs.cr3().write(|w| {
            w.set_rtse(self.rx.rts.is_some());
            w.set_ctse(self.tx.cts.is_some());
            #[cfg(not(any(usart_v1, usart_v2)))]
            w.set_dem(self.tx._de.is_some());
        });

        configure(
            info,
            self.rx.kernel_clock,
            config,
            self.tx._ck.is_some(),
            true,
            true,
            #[cfg(usart_v4)]
            slave,
        )?;

        info.interrupt.unpend();
        unsafe { info.interrupt.enable() };

        Ok(())
    }

    /// Perform a blocking write
    pub fn blocking_write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        self.tx.blocking_write(buffer)
    }

    /// Perform a blocking write of 16 bit words
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the peripheral
    /// transmits only the low-order bits of each word.
    pub fn blocking_write_u16(&mut self, buffer: &[u16]) -> Result<(), Error> {
        self.tx.blocking_write_u16(buffer)
    }

    /// Block until transmission complete
    pub fn blocking_flush(&mut self) -> Result<(), Error> {
        self.tx.blocking_flush()
    }

    /// Perform a blocking read into `buffer`
    pub fn blocking_read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        self.rx.blocking_read(buffer)
    }

    /// Perform a blocking read of 16 bit words into `buffer`
    ///
    /// Requires [`DataBits::DataBits9`]; with a narrower word size the high-order
    /// bits of each received word are zero.
    pub fn blocking_read_u16(&mut self, buffer: &mut [u16]) -> Result<(), Error> {
        self.rx.blocking_read_u16(buffer)
    }

    /// Split the Uart into a transmitter and receiver, which is
    /// particularly useful when having two tasks correlating to
    /// transmitting and receiving.
    pub fn split(self) -> (UartTx<'d, M>, UartRx<'d, M>) {
        (self.tx, self.rx)
    }

    /// Split the Uart into a transmitter and receiver by mutable reference,
    /// which is particularly useful when having two tasks correlating to
    /// transmitting and receiving.
    pub fn split_ref(&mut self) -> (UartTx<'_, M>, UartRx<'_, M>) {
        (self.tx.reborrow(), self.rx.reborrow())
    }

    /// Send break character
    pub fn send_break(&self) {
        self.tx.send_break();
    }

    /// Set baudrate
    pub fn set_baudrate(&self, baudrate: u32) -> Result<(), ConfigError> {
        self.tx.set_baudrate(baudrate)?;
        self.rx.set_baudrate(baudrate)?;
        Ok(())
    }
}

fn reconfigure(info: &Info, kernel_clock: Hertz, config: &Config) -> Result<(), ConfigError> {
    info.interrupt.disable();
    let r = info.regs;

    let cr1 = r.cr1().read();
    let cr2 = r.cr2().read();
    #[cfg(not(usart_v4))]
    let clken = cr2.clken();
    #[cfg(usart_v4)]
    let slave = cr2.slven();
    #[cfg(usart_v4)]
    let clken = slave || cr2.clken();
    configure(
        info,
        kernel_clock,
        config,
        clken,
        cr1.re(),
        cr1.te(),
        #[cfg(usart_v4)]
        slave,
    )?;

    info.interrupt.unpend();
    unsafe { info.interrupt.enable() };

    Ok(())
}

fn calculate_brr(baud: u32, pclk: u32, presc: u32, mul: u32) -> u32 {
    // The calculation to be done to get the BRR is `mul * pclk / presc / baud`
    // To do this in 32-bit only we can't multiply `mul` and `pclk`
    let clock = pclk / presc;

    // The mul is applied as the last operation to prevent overflow
    let brr = clock / baud * mul;

    // The BRR calculation will be a bit off because of integer rounding.
    // Because we multiplied our inaccuracy with mul, our rounding now needs to be in proportion to mul.
    let rounding = ((clock % baud) * mul + (baud / 2)) / baud;

    brr + rounding
}

fn set_baudrate(info: &Info, kernel_clock: Hertz, baudrate: u32) -> Result<(), ConfigError> {
    info.interrupt.disable();

    set_usart_baudrate(info, kernel_clock, baudrate)?;

    info.interrupt.unpend();
    unsafe { info.interrupt.enable() };

    Ok(())
}

fn find_and_set_brr(r: Regs, kind: Kind, kernel_clock: Hertz, baudrate: u32) -> Result<bool, ConfigError> {
    #[cfg(not(usart_v4))]
    static DIVS: [(u16, ()); 1] = [(1, ())];

    #[cfg(usart_v4)]
    static DIVS: [(u16, vals::Presc); 12] = [
        (1, vals::Presc::Div1),
        (2, vals::Presc::Div2),
        (4, vals::Presc::Div4),
        (6, vals::Presc::Div6),
        (8, vals::Presc::Div8),
        (10, vals::Presc::Div10),
        (12, vals::Presc::Div12),
        (16, vals::Presc::Div16),
        (32, vals::Presc::Div32),
        (64, vals::Presc::Div64),
        (128, vals::Presc::Div128),
        (256, vals::Presc::Div256),
    ];

    let (mul, brr_min, brr_max) = match kind {
        #[cfg(any(usart_v3, usart_v4))]
        Kind::Lpuart => {
            trace!("USART: Kind::Lpuart");
            (256, 0x300, 0x10_0000)
        }
        Kind::Uart => {
            trace!("USART: Kind::Uart");
            (1, 0x10, 0x1_0000)
        }
    };

    let mut found_brr = None;
    #[cfg(not(usart_v1))]
    let mut over8 = false;
    #[cfg(usart_v1)]
    let over8 = false;

    for &(presc, _presc_val) in &DIVS {
        let brr = calculate_brr(baudrate, kernel_clock.0, presc as u32, mul);
        trace!(
            "USART: presc={}, div=0x{:08x} (mantissa = {}, fraction = {})",
            presc,
            brr,
            brr >> 4,
            brr & 0x0F
        );

        if brr < brr_min {
            #[cfg(not(usart_v1))]
            if brr * 2 >= brr_min && kind == Kind::Uart && !cfg!(usart_v1) {
                over8 = true;
                r.brr().write_value(regs::Brr(((brr << 1) & !0xF) | (brr & 0x07)));
                #[cfg(usart_v4)]
                r.presc().write(|w| w.set_prescaler(_presc_val));
                found_brr = Some(brr);
                break;
            }
            return Err(ConfigError::BaudrateTooHigh);
        }

        if brr < brr_max {
            r.brr().write_value(regs::Brr(brr));
            #[cfg(usart_v4)]
            r.presc().write(|w| w.set_prescaler(_presc_val));
            found_brr = Some(brr);
            break;
        }
    }

    match found_brr {
        Some(brr) => {
            #[cfg(not(usart_v1))]
            let oversampling = if over8 { "8 bit" } else { "16 bit" };
            #[cfg(usart_v1)]
            let oversampling = "default";
            trace!(
                "Using {} oversampling, desired baudrate: {}, actual baudrate: {}",
                oversampling,
                baudrate,
                kernel_clock.0 / brr * mul
            );
            Ok(over8)
        }
        None => Err(ConfigError::BaudrateTooLow),
    }
}

fn set_usart_baudrate(info: &Info, kernel_clock: Hertz, baudrate: u32) -> Result<(), ConfigError> {
    let r = info.regs;
    r.cr1().modify(|w| {
        // disable uart
        w.set_ue(false);
    });

    #[cfg(not(usart_v1))]
    let over8 = find_and_set_brr(r, info.kind, kernel_clock, baudrate)?;
    #[cfg(usart_v1)]
    let _over8 = find_and_set_brr(r, info.kind, kernel_clock, baudrate)?;

    r.cr1().modify(|w| {
        // enable uart
        w.set_ue(true);

        #[cfg(not(usart_v1))]
        w.set_over8(vals::Over8::from_bits(over8 as _));
    });

    Ok(())
}

fn configure(
    info: &Info,
    kernel_clock: Hertz,
    config: &Config,
    enable_ck: bool,
    enable_rx: bool,
    enable_tx: bool,
    #[cfg(usart_v4)] slave: bool,
) -> Result<(), ConfigError> {
    let r = info.regs;
    let kind = info.kind;

    if !enable_rx && !enable_tx {
        return Err(ConfigError::RxOrTxNotEnabled);
    }

    // The `duplex` config field is private and defaults to `Full`, so a user-supplied
    // `Config` passed to `set_config`/`reconfigure` cannot express half-duplex. Combine
    // the requested config with the current hardware HDSEL state so that reconfiguring a
    // half-duplex peripheral (e.g. to change baudrate) does not silently revert it to
    // full-duplex. On initial setup the peripheral has just been reset, so HDSEL is clear
    // and the config value alone decides.
    let half_duplex = config.duplex.is_half() || r.cr3().read().hdsel();

    if config.irda_enable && half_duplex {
        return Err(ConfigError::IrDAHalfDuplexInvalid);
    }

    #[cfg(not(any(usart_v1, usart_v2)))]
    let dem = r.cr3().read().dem();

    #[cfg(not(any(usart_v1, usart_v2)))]
    if config.de_assertion_time > 31 {
        return Err(ConfigError::DeAssertionTimeTooHigh);
    } else if config.de_deassertion_time > 31 {
        return Err(ConfigError::DeDeassertionTimeTooHigh);
    }

    // UART must be disabled during configuration.
    r.cr1().modify(|w| {
        w.set_ue(false);
    });

    #[cfg(not(usart_v1))]
    let over8 = find_and_set_brr(r, kind, kernel_clock, config.baudrate)?;
    #[cfg(usart_v1)]
    let _over8 = find_and_set_brr(r, kind, kernel_clock, config.baudrate)?;

    r.cr2().write(|w| {
        w.set_stop(match config.stop_bits {
            StopBits::STOP0P5 => vals::Stop::Stop0_5,
            StopBits::STOP1 => vals::Stop::Stop1,
            StopBits::STOP1P5 => vals::Stop::Stop1_5,
            StopBits::STOP2 => vals::Stop::Stop2,
        });

        if config.irda_enable {
            w.set_clken(false);
            w.set_linen(false);
        } else if enable_ck {
            w.set_clken(true);
            w.set_cpol(config.raw_polarity());
            w.set_cpha(config.raw_phase());
            w.set_lbcl(config.mode.last_bit);
            #[cfg(usart_v4)]
            if slave {
                w.set_clken(false);
                w.set_slven(true);
            }
        }

        #[cfg(any(usart_v3, usart_v4))]
        {
            w.set_txinv(config.invert_tx);
            w.set_rxinv(config.invert_rx);
            w.set_swap(config.swap_rx_tx);
        }
    });

    r.cr3().modify(|w| {
        #[cfg(not(usart_v1))]
        w.set_onebit(config.assume_noise_free);
        w.set_hdsel(half_duplex);
        #[cfg(any(usart_v3, usart_v4))]
        w.set_wus(vals::Wus::Rxne);

        if config.irda_enable {
            w.set_scen(false);
            w.set_iren(true);
        }
    });

    #[cfg(any(usart_v3, usart_v4))]
    let uesm = r.cr1().read().uesm();
    let mut w: crate::pac::usart::regs::Cr1 = Default::default();
    // enable uart
    w.set_ue(true);
    #[cfg(any(usart_v3, usart_v4))]
    w.set_uesm(uesm);

    if half_duplex {
        // The te and re bits will be set by write, read and flush methods.
        // Receiver should be enabled by default for Half-Duplex.
        w.set_te(false);
        w.set_re(true);
    } else {
        // enable transceiver
        w.set_te(enable_tx);
        // enable receiver
        w.set_re(enable_rx);
    }

    #[cfg(not(any(usart_v1, usart_v2)))]
    if dem {
        w.set_deat(if over8 {
            config.de_assertion_time / 2
        } else {
            config.de_assertion_time
        });
        w.set_dedt(if over8 {
            config.de_deassertion_time / 2
        } else {
            config.de_deassertion_time
        });
    }

    // configure word size and parity, since the parity bit is inserted into the MSB position,
    // it increases the effective word size
    match (config.parity, config.data_bits) {
        (Parity::ParityNone, DataBits::DataBits8) => {
            trace!("USART: m0: 8 data bits, no parity");
            w.set_m0(vals::M0::Bit8);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_m1(vals::M1::M0);
            w.set_pce(false);
        }
        (Parity::ParityNone, DataBits::DataBits9) => {
            trace!("USART: m0: 9 data bits, no parity");
            w.set_m0(vals::M0::Bit9);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_m1(vals::M1::M0);
            w.set_pce(false);
        }
        #[cfg(any(usart_v3, usart_v4))]
        (Parity::ParityNone, DataBits::DataBits7) => {
            trace!("USART: m0: 7 data bits, no parity");
            w.set_m0(vals::M0::Bit8);
            w.set_m1(vals::M1::Bit7);
            w.set_pce(false);
        }
        (Parity::ParityEven, DataBits::DataBits8) => {
            trace!("USART: m0: 8 data bits, even parity");
            w.set_m0(vals::M0::Bit9);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_m1(vals::M1::M0);
            w.set_pce(true);
            w.set_ps(vals::Ps::Even);
        }
        (Parity::ParityEven, DataBits::DataBits7) => {
            trace!("USART: m0: 7 data bits, even parity");
            w.set_m0(vals::M0::Bit8);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_m1(vals::M1::M0);
            w.set_pce(true);
            w.set_ps(vals::Ps::Even);
        }
        (Parity::ParityOdd, DataBits::DataBits8) => {
            trace!("USART: m0: 8 data bits, odd parity");
            w.set_m0(vals::M0::Bit9);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_m1(vals::M1::M0);
            w.set_pce(true);
            w.set_ps(vals::Ps::Odd);
        }
        (Parity::ParityOdd, DataBits::DataBits7) => {
            trace!("USART: m0: 7 data bits, odd parity");
            w.set_m0(vals::M0::Bit8);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_m1(vals::M1::M0);
            w.set_pce(true);
            w.set_ps(vals::Ps::Odd);
        }
        _ => {
            return Err(ConfigError::DataParityNotSupported);
        }
    }
    #[cfg(not(usart_v1))]
    w.set_over8(vals::Over8::from_bits(over8 as _));
    #[cfg(usart_v4)]
    {
        trace!("USART: set_fifoen: true (usart_v4)");
        w.set_fifoen(true);
    }

    r.cr1().write_value(w);

    Ok(())
}

impl<'d, M: PeriMode> embedded_hal_02::blocking::serial::Write<u8> for UartTx<'d, M> {
    type Error = Error;
    fn bwrite_all(&mut self, buffer: &[u8]) -> Result<(), Self::Error> {
        self.blocking_write(buffer)
    }
    fn bflush(&mut self) -> Result<(), Self::Error> {
        self.blocking_flush()
    }
}

impl<'d, M: PeriMode> embedded_hal_02::blocking::serial::Write<u8> for Uart<'d, M> {
    type Error = Error;
    fn bwrite_all(&mut self, buffer: &[u8]) -> Result<(), Self::Error> {
        self.blocking_write(buffer)
    }
    fn bflush(&mut self) -> Result<(), Self::Error> {
        self.blocking_flush()
    }
}

impl embedded_io::Error for Error {
    fn kind(&self) -> embedded_io::ErrorKind {
        embedded_io::ErrorKind::Other
    }
}

impl<M: PeriMode> embedded_io::ErrorType for Uart<'_, M> {
    type Error = Error;
}

impl<M: PeriMode> embedded_io::ErrorType for UartTx<'_, M> {
    type Error = Error;
}

impl<M: PeriMode> embedded_io::Write for Uart<'_, M> {
    fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        self.blocking_write(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.blocking_flush()
    }
}

impl<M: PeriMode> embedded_io::Write for UartTx<'_, M> {
    fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        self.blocking_write(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.blocking_flush()
    }
}

impl embedded_io_async::Write for Uart<'_, Async> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        self.write(buf).await?;
        Ok(buf.len())
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.flush().await
    }
}

impl embedded_io_async::Write for UartTx<'_, Async> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        self.write(buf).await?;
        Ok(buf.len())
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.flush().await
    }
}

pub use buffered::*;

pub use crate::usart::buffered::InterruptHandler as BufferedInterruptHandler;
mod buffered;

mod ringbuffered;
pub use ringbuffered::RingBufferedUartRx;

pub(crate) trait SealedUsartWord {
    /// Transmit data register, accessed at this word's width.
    fn tdr_ptr(r: Regs) -> *mut Self;

    /// Receive data register, accessed at this word's width.
    fn rdr_ptr(r: Regs) -> *mut Self;
}

/// The word sizes the USART data register can carry.
///
/// Selects the width used to access the data register, so that a 9 bit frame is
/// read and written as a `u16` while an 8 bit frame stays a `u8`.
///
/// Implemented for `u8` and `u16`; this trait is sealed.
#[allow(private_bounds)]
pub trait UsartWord: Word + SealedUsartWord {}

impl SealedUsartWord for u8 {
    fn tdr_ptr(r: Regs) -> *mut u8 {
        tdr(r)
    }

    fn rdr_ptr(r: Regs) -> *mut u8 {
        rdr(r)
    }
}

impl UsartWord for u8 {}

impl SealedUsartWord for u16 {
    fn tdr_ptr(r: Regs) -> *mut u16 {
        tdr(r).cast()
    }

    fn rdr_ptr(r: Regs) -> *mut u16 {
        rdr(r).cast()
    }
}

impl UsartWord for u16 {}

#[cfg(any(usart_v1, usart_v2))]
fn tdr(r: crate::pac::usart::Usart) -> *mut u8 {
    r.dr().as_ptr() as _
}

#[cfg(any(usart_v1, usart_v2))]
fn rdr(r: crate::pac::usart::Usart) -> *mut u8 {
    r.dr().as_ptr() as _
}

#[cfg(any(usart_v1, usart_v2))]
fn sr(r: crate::pac::usart::Usart) -> crate::pac::common::Reg<regs::Sr, crate::pac::common::RW> {
    r.sr()
}

#[cfg(any(usart_v1, usart_v2))]
#[allow(unused)]
fn clear_interrupt_flags(_r: Regs, _sr: regs::Sr) {
    // On v1 the flags are cleared implicitly by reads and writes to DR.
}

/// Clears the receiver's error and idle flags after `sr` was read, while its DMA may be running.
///
/// On v1 that takes a read of DR, which also consumes a byte waiting there; TC needs a write to
/// DR, so it stays.
#[cfg(any(usart_v1, usart_v2))]
fn clear_rx_flags(r: Regs, _sr: regs::Sr) {
    unsafe { rdr(r).read_volatile() };
}

/// Before a one-shot DMA read: moves the byte already received into `buffer[0]`, and clears the
/// receiver's flags if `clear`. Returns the bytes taken.
///
/// v1 has no FIFO, so at most one byte waits. Reading DR after SR is what clears the flags anyway;
/// a byte read that way is kept rather than dropped. Without `clear`, ORE must survive for the read
/// to report, and taking the byte would clear it, so nothing is touched.
#[cfg(any(usart_v1, usart_v2))]
fn take_received<W: UsartWord>(r: Regs, buffer: &mut [W], clear: bool) -> usize {
    if !clear {
        return 0;
    }
    let received = sr(r).read().rxne();
    let byte = unsafe { W::rdr_ptr(r).read_volatile() };
    if received {
        buffer[0] = byte;
        1
    } else {
        0
    }
}

#[cfg(any(usart_v3, usart_v4))]
fn tdr(r: Regs) -> *mut u8 {
    r.tdr().as_ptr() as _
}

#[cfg(any(usart_v3, usart_v4))]
fn rdr(r: Regs) -> *mut u8 {
    r.rdr().as_ptr() as _
}

#[cfg(any(usart_v3, usart_v4))]
fn sr(r: Regs) -> crate::pac::common::Reg<regs::Isr, crate::pac::common::R> {
    r.isr()
}

#[cfg(any(usart_v3, usart_v4))]
#[allow(unused)]
fn clear_interrupt_flags(r: Regs, sr: regs::Isr) {
    r.icr().write(|w| *w = regs::Icr(sr.0));
}

/// Clears the receiver's error and idle flags after `sr` was read, while its DMA may be running.
///
/// The clear register does it alone, so RDR is not read: a byte the running DMA has yet to take is
/// not stolen from it. TC belongs to the transmitter and stays set: a one-shot read runs alongside
/// writes, and clearing it swallows the transmission complete a concurrent `flush()` waits for,
/// whose interrupt has already fired and woken this read's poll.
#[cfg(any(usart_v3, usart_v4))]
fn clear_rx_flags(r: Regs, sr: regs::Isr) {
    let mut icr = regs::Icr(sr.0);
    icr.set_tc(false);
    r.icr().write_value(icr);
}

/// Before a one-shot DMA read: moves the bytes already received (the FIFO's, if it is on) into the
/// front of `buffer`, as many as fit, and clears the receiver's flags if `clear`. Returns the bytes
/// taken.
///
/// Without `clear` an error flagged before the read is the read's to report, for the bytes it came
/// with, so nothing is taken while one is set.
#[cfg(any(usart_v3, usart_v4))]
fn take_received<W: UsartWord>(r: Regs, buffer: &mut [W], clear: bool) -> usize {
    let isr = sr(r).read();
    if !clear && (isr.pe() || isr.fe() || isr.ne() || isr.ore()) {
        return 0;
    }
    let mut taken = 0;
    while taken < buffer.len() && sr(r).read().rxne() {
        buffer[taken] = unsafe { W::rdr_ptr(r).read_volatile() };
        taken += 1;
    }
    if clear {
        clear_rx_flags(r, sr(r).read());
    }
    taken
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Uart,
    #[cfg(any(usart_v3, usart_v4))]
    #[allow(unused)]
    Lpuart,
}

struct State {
    rx_waker: AtomicWaker,
    tx_waker: AtomicWaker,
    tc_flag: AtomicBool,
    tx_rx_refcount: AtomicU8,
    eager_reads: AtomicUsize,
}

impl State {
    const fn new() -> Self {
        Self {
            rx_waker: AtomicWaker::new(),
            tx_waker: AtomicWaker::new(),
            tc_flag: AtomicBool::new(false),
            tx_rx_refcount: AtomicU8::new(0),
            eager_reads: AtomicUsize::new(0),
        }
    }
}

struct Info {
    regs: Regs,
    rcc: RccInfo,
    interrupt: Interrupt,
    kind: Kind,
    #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
    kernel_clock_survives_stop: fn() -> bool,
}

#[allow(private_interfaces)]
pub(crate) trait SealedInstance: crate::rcc::RccPeripheral {
    fn info() -> &'static Info;
    fn state() -> &'static State;
    fn buffered_state() -> &'static buffered::State;
}

/// USART peripheral instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + 'static + Send {
    /// Interrupt for this peripheral.
    type Interrupt: interrupt::typelevel::Interrupt;
}

pin_trait!(RxPin, Instance, @A);
pin_trait!(TxPin, Instance, @A);
pin_trait!(CtsPin, Instance, @A);
pin_trait!(RtsPin, Instance, @A);
pin_trait!(CkPin, Instance, @A);
pin_trait!(DePin, Instance, @A);

dma_trait!(TxDma, Instance);
dma_trait!(RxDma, Instance);

macro_rules! impl_usart {
    ($inst:ident, $irq:ident, $kind:expr) => {
        #[allow(private_interfaces)]
        impl SealedInstance for crate::peripherals::$inst {
            fn info() -> &'static Info {
                static INFO: Info = Info {
                    regs: unsafe { Regs::from_ptr(crate::pac::$inst.as_ptr()) },
                    rcc: crate::peripherals::$inst::RCC_INFO,
                    interrupt: crate::interrupt::typelevel::$irq::IRQ,
                    kind: $kind,
                    #[cfg(all(feature = "low-power", any(usart_v3, usart_v4)))]
                    kernel_clock_survives_stop: crate::peripherals::$inst::kernel_clock_survives_stop,
                };
                &INFO
            }

            fn state() -> &'static State {
                static STATE: State = State::new();
                &STATE
            }

            fn buffered_state() -> &'static buffered::State {
                static BUFFERED_STATE: buffered::State = buffered::State::new();
                &BUFFERED_STATE
            }
        }

        impl Instance for crate::peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
}

foreach_interrupt!(
    ($inst:ident, usart, LPUART, $signal_name:ident, $irq:ident) => {
        impl_usart!($inst, $irq, Kind::Lpuart);
    };
    ($inst:ident, usart, $block:ident, $signal_name:ident, $irq:ident) => {
        impl_usart!($inst, $irq, Kind::Uart);
    };
);
