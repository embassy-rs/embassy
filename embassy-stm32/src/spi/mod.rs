//! Serial Peripheral Interface (SPI)
#![macro_use]

mod ringbuffered;
#[cfg(all(any(spi_v4, spi_v5, spi_v6), any(gpdma, lpdma)))]
pub mod triggered;
#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
use core::future::poll_fn;
use core::marker::PhantomData;
use core::pin::pin;
use core::ptr;
use core::sync::atomic::{Ordering, fence};
#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
use core::task::Poll;

use embassy_embedded_hal::SetConfig;
use embassy_futures::join::join;
use embassy_futures::select::{Either, select};
#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
use embassy_sync::waitqueue::AtomicWaker;
pub use embedded_hal_02::spi::{MODE_0, MODE_1, MODE_2, MODE_3, Mode, Phase, Polarity};
pub use ringbuffered::RingBufferedSpiRx;

use crate::Peri;
use crate::dma::{ChannelAndRequest, word};
use crate::exti::{self, ExtiInput};
use crate::gpio::{AfType, ExtiPin, Flex, OutputType, Pull, Speed};
#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
use crate::interrupt::typelevel::Interrupt;
use crate::mode::{Async, Blocking, Mode as PeriMode};
use crate::pac::spi::{Spi as Regs, regs, vals};
use crate::time::Hertz;

/// SPI configuration error.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum ConfigError {
    /// The requested frequency is higher than the peripheral's kernel clock can divide down to.
    ///
    /// No longer returned by the clock selection: a request at or above half the kernel clock
    /// gets the fastest SCK, half the kernel clock, which does not exceed it.
    FrequencyTooHigh,
    /// The requested frequency is lower than the slowest SCK the kernel clock can be divided
    /// down to (the kernel clock divided by 256).
    FrequencyTooLow,
}

/// SPI error.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// Invalid framing.
    Framing,
    /// CRC error (only if hardware CRC checking is enabled).
    Crc,
    /// Mode fault
    ModeFault,
    /// Overrun.
    Overrun,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let message = match self {
            Self::Framing => "Invalid Framing",
            Self::Crc => "Hardware CRC Check Failed",
            Self::ModeFault => "Mode Fault",
            Self::Overrun => "Buffer Overrun",
        };

        write!(f, "{}", message)
    }
}

impl core::error::Error for Error {}

impl embedded_io::Error for Error {
    fn kind(&self) -> embedded_io::ErrorKind {
        embedded_io::ErrorKind::Other
    }
}

/// SPI bit order
#[derive(Copy, Clone)]
pub enum BitOrder {
    /// Least significant bit first.
    LsbFirst,
    /// Most significant bit first.
    MsbFirst,
}

/// SPI Direction.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Direction {
    /// Transmit
    Transmit,
    /// Receive
    Receive,
}

/// Slave Select (SS) pin polarity.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SlaveSelectPolarity {
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    /// SS active high
    ActiveHigh,
    /// SS active low
    ActiveLow,
}

impl SlaveSelectPolarity {
    fn from_regs(_regs: Regs) -> Self {
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        match _regs.cfg2().read().ssiop() {
            vals::Ssiop::ActiveLow => SlaveSelectPolarity::ActiveLow,
            vals::Ssiop::ActiveHigh => SlaveSelectPolarity::ActiveHigh,
        }

        #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
        SlaveSelectPolarity::ActiveLow
    }
}

/// CRC configuration.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Default)]
pub enum CrcConfig {
    /// Hardware CRC disabled.
    #[default]
    Disabled,
    /// Hardware CRC enabled with 8-bit polynomial.
    Crc8 {
        /// The polynomial
        polynomial: u8,
    },
    /// Hardware CRC enabled with 16-bit polynomial.
    Crc16 {
        /// The polynomial
        polynomial: u16,
    },
}

/// CRC initial value.
#[cfg(any(spi_v4, spi_v5, spi_v6))]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CrcInit {
    /// All zeros.
    #[default]
    Zeros,
    /// All ones (e.g. CRC-16/CCITT-FALSE, MODBUS).
    Ones,
}

/// SPI configuration.
#[non_exhaustive]
#[derive(Copy, Clone)]
pub struct Config {
    /// SPI mode.
    pub mode: Mode,
    /// Bit order.
    pub bit_order: BitOrder,
    /// Clock frequency: the highest SCK frequency the bus may run at.
    ///
    /// The driver selects the fastest SCK that does not exceed it, the kernel clock divided by
    /// 2, 4, ..., 256. A frequency below the kernel clock divided by 256 cannot be met: `set_config`
    /// returns [`ConfigError::FrequencyTooLow`] and leaves the driver unchanged, the constructors
    /// panic.
    ///
    /// The master's SCK clocks a slave, which never uses the divider, so a slave takes any
    /// frequency: below the kernel clock divided by 256 it gets the divider of 256.
    pub frequency: Hertz,
    /// Enable internal pullup on input pin.
    ///
    /// There are some ICs that require a pull-up on the input pin for some applications.
    /// If you are unsure, you probably don't need this.
    pub input_pull: Pull,
    /// Enable internal pullup on the NSS input pin when SPI is in slave mode.
    ///
    /// If you are unsure, you probably don't need this.
    pub nss_pull: Pull,
    /// signal rise/fall speed (slew rate) - defaults to `VeryHigh`.
    /// Increase for high SPI speeds. Change to `Low` to reduce ringing.
    pub gpio_speed: Speed,
    /// If True sets SSOE to zero even if SPI is in Master Mode.
    /// NSS output enabled (SSM = 0, SSOE = 1): The NSS signal is driven low when the master starts the communication and is kept low until the SPI is disabled.
    /// NSS output disabled (SSM = 0, SSOE = 0): For devices set as slave, the NSS pin acts as a classical NSS input: the slave is selected when NSS is low and deselected when NSS high.
    pub nss_output_disable: bool,
    /// Hardware CRC configuration.
    ///
    /// The polynomial is given without its top bit, e.g. `0x1021`.
    pub crc: CrcConfig,
    /// CRC initial value.
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    pub crc_init: CrcInit,
    /// Slave Select (SS) pin polarity.
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    pub nss_polarity: SlaveSelectPolarity,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: MODE_0,
            bit_order: BitOrder::MsbFirst,
            frequency: Hertz(1_000_000),
            input_pull: Pull::None,
            nss_pull: Pull::None,
            gpio_speed: Speed::VeryHigh,
            nss_output_disable: false,
            crc: CrcConfig::default(),
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            crc_init: CrcInit::default(),
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            nss_polarity: SlaveSelectPolarity::ActiveLow,
        }
    }
}

impl Config {
    fn raw_phase(&self) -> vals::Cpha {
        match self.mode.phase {
            Phase::CaptureOnSecondTransition => vals::Cpha::SecondEdge,
            Phase::CaptureOnFirstTransition => vals::Cpha::FirstEdge,
        }
    }

    fn raw_polarity(&self) -> vals::Cpol {
        match self.mode.polarity {
            Polarity::IdleHigh => vals::Cpol::IdleHigh,
            Polarity::IdleLow => vals::Cpol::IdleLow,
        }
    }

    fn raw_byte_order(&self) -> vals::Lsbfirst {
        match self.bit_order {
            BitOrder::LsbFirst => vals::Lsbfirst::LsbFirst,
            BitOrder::MsbFirst => vals::Lsbfirst::MsbFirst,
        }
    }

    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    fn raw_nss_polarity(&self) -> vals::Ssiop {
        match self.nss_polarity {
            SlaveSelectPolarity::ActiveHigh => vals::Ssiop::ActiveHigh,
            SlaveSelectPolarity::ActiveLow => vals::Ssiop::ActiveLow,
        }
    }

    #[cfg(gpio_v1)]
    fn sck_af(&self) -> AfType {
        AfType::output(OutputType::PushPull, self.gpio_speed)
    }

    #[cfg(gpio_v2)]
    fn sck_af(&self) -> AfType {
        AfType::output_pull(
            OutputType::PushPull,
            self.gpio_speed,
            match self.mode.polarity {
                Polarity::IdleLow => Pull::Down,
                Polarity::IdleHigh => Pull::Up,
            },
        )
    }
}

/// SPI communication mode
pub mod mode {
    use stm32_metapac::spi::vals;

    trait SealedMode {}

    /// Trait for SPI communication mode operations.
    #[allow(private_bounds)]
    pub trait CommunicationMode: SealedMode {
        /// Spi communication mode
        #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
        const MASTER: vals::Mstr;
        /// Spi communication mode
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        const MASTER: vals::Master;
    }

    /// Mode allowing for SPI master operations.
    pub struct Master;
    /// Mode allowing for SPI slave operations.
    pub struct Slave;

    impl SealedMode for Master {}
    impl CommunicationMode for Master {
        #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
        const MASTER: vals::Mstr = vals::Mstr::Master;
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        const MASTER: vals::Master = vals::Master::Master;
    }

    impl SealedMode for Slave {}
    impl CommunicationMode for Slave {
        #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
        const MASTER: vals::Mstr = vals::Mstr::Slave;
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        const MASTER: vals::Master = vals::Master::Slave;
    }
}
use mode::{CommunicationMode, Master, Slave};

enum CsPinType<'d> {
    #[allow(dead_code)]
    Flex(Flex<'d>),
    Exti(ExtiInput<'d, Async>),
    None,
}

impl<'d> CsPinType<'d> {
    pub fn new_with_exti<
        T: Instance,
        #[cfg(not(afio))] C: CsPin<T> + ExtiPin,
        #[cfg(afio)] C: CsPin<T, A> + ExtiPin,
        #[cfg(afio)] A,
    >(
        pin: Peri<'d, C>,
        irq: impl crate::interrupt::typelevel::Binding<
            <<C as ExtiPin>::ExtiChannel as exti::Channel>::IRQ,
            exti::InterruptHandler<<C as ExtiPin>::ExtiChannel>,
        >,
        exti: Option<Peri<'d, C::ExtiChannel>>,
        af_type: AfType,
    ) -> Self {
        let pin = set_as_af!(pin, af_type);

        match exti {
            // SAFETY: `ch` is the EXTI channel of `pin`.
            Some(ch) => Self::Exti(unsafe { ExtiInput::from_flex(pin, ch, irq) }),
            None => Self::Flex(pin),
        }
    }

    pub async fn wait_for_edge(&mut self, _polarity: SlaveSelectPolarity) {
        match self {
            Self::Exti(exti) => match _polarity {
                #[cfg(any(spi_v4, spi_v5, spi_v6))]
                SlaveSelectPolarity::ActiveHigh => exti.wait_for_falling_edge().await,
                SlaveSelectPolarity::ActiveLow => exti.wait_for_rising_edge().await,
            },
            Self::Flex(_) | Self::None => core::future::pending().await,
        }
    }

    /// Returns true if the NSS pin is currently at its active (selected) level.
    pub fn is_active(&self, polarity: SlaveSelectPolarity) -> bool {
        let high = match self {
            Self::Exti(exti) => exti.is_high(),
            Self::Flex(flex) => flex.is_high(),
            Self::None => false,
        };
        match polarity {
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            SlaveSelectPolarity::ActiveHigh => high,
            SlaveSelectPolarity::ActiveLow => !high,
        }
    }

    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Whether [`Self::wait_for_edge`] can see the deselect. Without EXTI it never completes.
    pub const fn tracks_deselect(&self) -> bool {
        match self {
            Self::Exti(_) => true,
            Self::Flex(_) | Self::None => false,
        }
    }

    pub const unsafe fn clone_unchecked(&self) -> Self {
        match self {
            Self::Exti(exti) => Self::Exti(exti.clone_unchecked()),
            Self::Flex(flex) => Self::Flex(flex.clone_unchecked()),
            Self::None => Self::None,
        }
    }
}

/// SPI driver.
pub struct Spi<'d, M: PeriMode, CM: CommunicationMode> {
    pub(crate) info: &'static Info,
    kernel_clock: Hertz,
    #[cfg(feature = "low-power")]
    #[allow(dead_code)]
    kernel_clock_survives_stop: fn() -> bool,
    _sck: Option<Flex<'d>>,
    _mosi: Option<Flex<'d>>,
    _miso: Option<Flex<'d>>,
    nss: CsPinType<'d>,
    tx_dma: M::IfAsync<Option<ChannelAndRequest<'d>>>,
    rx_dma: M::IfAsync<Option<ChannelAndRequest<'d>>>,
    _marker: PhantomData<(M, CM)>,
    current_word_size: word_impl::Config,
    input_pull: Pull,
    nss_pull: Pull,
    gpio_speed: Speed,
    crc_enabled: bool,
    /// Hardware NSS per transfer (`new_with_nss`).
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    nss_per_transfer: bool,
}

impl<'d, M: PeriMode, CM: CommunicationMode> Spi<'d, M, CM> {
    fn new_inner<T: Instance>(
        _peri: Peri<'d, T>,
        sck: Option<Flex<'d>>,
        mosi: Option<Flex<'d>>,
        miso: Option<Flex<'d>>,
        nss: CsPinType<'d>,
        tx_dma: M::IfAsync<Option<ChannelAndRequest<'d>>>,
        rx_dma: M::IfAsync<Option<ChannelAndRequest<'d>>>,
        config: Config,
    ) -> Self {
        let mut this = Self {
            info: T::info(),
            kernel_clock: T::frequency(),
            #[cfg(feature = "low-power")]
            kernel_clock_survives_stop: T::kernel_clock_survives_stop,
            _sck: sck,
            _mosi: mosi,
            _miso: miso,
            nss,
            tx_dma,
            rx_dma,
            current_word_size: <u8 as SealedWord>::CONFIG,
            _marker: PhantomData,
            input_pull: config.input_pull,
            nss_pull: config.nss_pull,
            gpio_speed: config.gpio_speed,
            crc_enabled: !matches!(config.crc, CrcConfig::Disabled),
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            nss_per_transfer: false,
        };
        this.enable_and_init(config);
        this
    }

    fn enable_and_init(&mut self, config: Config) {
        let br = unwrap!(baud_rate::<CM>(self.kernel_clock, config.frequency));
        let cpha = config.raw_phase();
        let cpol = config.raw_polarity();
        let lsbfirst = config.raw_byte_order();

        self.info.rcc.enable_and_reset();

        /*
        - Software NSS management (SSM = 1)
        The slave select information is driven internally by the value of the SSI bit in the
        SPI_CR1 register. The external NSS pin remains free for other application uses.

        - Hardware NSS management (SSM = 0)
        Two configurations are possible depending on the NSS output configuration (SSOE bit
        in register SPI_CR1).

        -- NSS output enabled (SSM = 0, SSOE = 1)
          This configuration is used only when the device operates in master mode. The
          NSS signal is driven low when the master starts the communication and is kept
          low until the SPI is disabled.

        -- NSS output disabled (SSM = 0, SSOE = 0)
            This configuration allows multimaster capability for devices operating in master
            mode. For devices set as slave, the NSS pin acts as a classical NSS input: the
            slave is selected when NSS is low and deselected when NSS high
         */
        let ssm = self.nss.is_none();
        #[cfg(any(spi_v1, spi_v2))]
        let has_rx_dma = M::if_async_ref(&self.rx_dma).is_some_and(Option::is_some);
        #[cfg(any(spi_v1, spi_v2))]
        let has_tx_dma = M::if_async_ref(&self.tx_dma).is_some_and(Option::is_some);

        let regs = self.info.regs;
        #[cfg(any(spi_v1, spi_v2))]
        {
            let ssoe = CM::MASTER == vals::Mstr::Master && !config.nss_output_disable;
            regs.cr2().modify(|w| {
                w.set_ssoe(ssoe);
            });
            regs.cr1().modify(|w| {
                w.set_cpha(cpha);
                w.set_cpol(cpol);

                w.set_mstr(CM::MASTER);
                w.set_br(br);
                w.set_spe(true);
                w.set_lsbfirst(lsbfirst);
                w.set_ssi(CM::MASTER == vals::Mstr::Master);
                w.set_ssm(ssm);
                w.set_crcen(self.crc_enabled);
                w.set_bidimode(vals::Bidimode::Unidirectional);
                w.set_rxonly(match (has_rx_dma, has_tx_dma) {
                    (true, false) => vals::Rxonly::OutputDisabled,
                    // we're doing "fake rxonly", by actually writing one
                    // byte to TXDR for each byte we want to receive. if we
                    // set OUTPUTDISABLED here, this hangs.
                    _ => vals::Rxonly::FullDuplex,
                });
                w.set_dff(<u8 as SealedWord>::CONFIG)
            });
            // spi_v1 and spi_v2 (non-I2S) have no CRCL field; CRC is always 8-bit.
            match config.crc {
                CrcConfig::Crc8 { polynomial } => regs.crcpoly().write(|w| w.set_crcpoly(polynomial as u16)),
                CrcConfig::Crc16 { polynomial } => regs.crcpoly().write(|w| w.set_crcpoly(polynomial)),
                CrcConfig::Disabled => {}
            }
        }
        #[cfg(all(any(spi_v2_i2s, spi_v3), not(spi_v2)))]
        {
            let ssoe = CM::MASTER == vals::Mstr::Master && !config.nss_output_disable;
            regs.cr2().modify(|w| {
                let (ds, frxth) = <u8 as SealedWord>::CONFIG;
                w.set_frxth(frxth);
                w.set_ds(ds);
                w.set_ssoe(ssoe);
            });
            regs.cr1().modify(|w| {
                w.set_cpha(cpha);
                w.set_cpol(cpol);

                w.set_mstr(CM::MASTER);
                w.set_br(br);
                w.set_lsbfirst(lsbfirst);
                w.set_ssi(CM::MASTER == vals::Mstr::Master);
                w.set_ssm(ssm);
                w.set_crcen(self.crc_enabled);
                if self.crc_enabled {
                    match config.crc {
                        CrcConfig::Crc8 { .. } => w.set_crcl(vals::Crcl::Bits8),
                        CrcConfig::Crc16 { .. } => w.set_crcl(vals::Crcl::Bits16),
                        CrcConfig::Disabled => {}
                    };
                }
                w.set_bidimode(vals::Bidimode::Unidirectional);
                w.set_spe(true);
            });
            match config.crc {
                CrcConfig::Crc8 { polynomial } => regs.crcpoly().write(|w| w.set_crcpoly(polynomial as u16)),
                CrcConfig::Crc16 { polynomial } => regs.crcpoly().write(|w| w.set_crcpoly(polynomial)),
                CrcConfig::Disabled => {}
            }
        }
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        {
            let ssoe = CM::MASTER == vals::Master::Master && !config.nss_output_disable;
            let ssiop = config.raw_nss_polarity();
            regs.ifcr().write(|w| w.0 = 0xffff_ffff);
            regs.cfg2().modify(|w| {
                w.set_ssoe(ssoe);
                w.set_cpha(cpha);
                w.set_cpol(cpol);
                w.set_lsbfirst(lsbfirst);
                w.set_ssm(ssm);
                w.set_master(CM::MASTER);
                w.set_comm(vals::Comm::FullDuplex);
                w.set_ssom(vals::Ssom::Asserted);
                w.set_midi(0);
                w.set_mssi(0);
                w.set_afcntr(true);
                w.set_ssiop(ssiop);
            });
            regs.cfg1().modify(|w| {
                w.set_mbr(br);
                w.set_dsize(<u8 as SealedWord>::CONFIG);
                w.set_fthlv(vals::Fthlv::OneFrame);
            });
            regs.cr2().modify(|w| {
                w.set_tsize(0);
            });
            write_crc(regs, config.crc, config.crc_init);
            regs.cr1().modify(|w| {
                w.set_ssi(false);
                w.set_spe(true);
            });
        }
    }

    /// Reconfigures it with the supplied config.
    ///
    /// A config that is rejected leaves the driver unchanged.
    pub fn set_config(&mut self, config: &Config) -> Result<(), ConfigError> {
        baud_rate::<CM>(self.kernel_clock, config.frequency)?;
        self.gpio_speed = config.gpio_speed;
        self.crc_enabled = !matches!(config.crc, CrcConfig::Disabled);
        #[cfg(gpio_v2)]
        set_speed(&mut self._sck, &mut self._mosi, config.gpio_speed);
        reconfigure::<CM>(self.info, self.kernel_clock, config)
    }

    /// Enable or disable hardware CRC calculation.
    pub fn set_crc(&mut self, config: CrcConfig) {
        let regs = self.info.regs;
        self.crc_enabled = !matches!(config, CrcConfig::Disabled);

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        regs.cr1().modify(|w| w.set_spe(false));
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        regs.cr1().modify(|w| w.set_spe(false));

        #[cfg(spi_v3)]
        regs.cr1().modify(|w| {
            w.set_crcen(self.crc_enabled);
            if self.crc_enabled {
                match config {
                    CrcConfig::Crc8 { .. } => w.set_crcl(vals::Crcl::Bits8),
                    CrcConfig::Crc16 { .. } => w.set_crcl(vals::Crcl::Bits16),
                    CrcConfig::Disabled => {}
                };
            }
        });

        #[cfg(spi_v3)]
        regs.cr1().modify(|w| w.set_crcen(self.crc_enabled));

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        write_crc(regs, config, read_crc_init(regs));

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        match config {
            CrcConfig::Crc8 { polynomial } => regs.crcpoly().write(|w| w.set_crcpoly(polynomial as u16)),
            CrcConfig::Crc16 { polynomial } => regs.crcpoly().write(|w| w.set_crcpoly(polynomial)),
            CrcConfig::Disabled => {}
        }

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        regs.cr1().modify(|w| w.set_spe(true));
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        regs.cr1().modify(|w| w.set_spe(true));
    }

    /// Read the TX CRC register value.
    #[cfg(any(spi_v1, spi_v2, spi_v3))]
    pub fn crc_value(&self) -> u16 {
        self.info.regs.txcrc().read().txcrc() as u16
    }

    /// Read the TX CRC register value.
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    pub fn crc_value(&self) -> u16 {
        self.info.regs.txcrc().read().txcrc() as u16
    }

    /// Read the RX CRC register value.
    #[cfg(any(spi_v1, spi_v2, spi_v3))]
    pub fn rx_crc_value(&self) -> u16 {
        self.info.regs.rxcrc().read().rxcrc() as u16
    }

    /// Read the TX CRC register value.
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    pub fn rx_crc_value(&self) -> u16 {
        self.info.regs.rxcrc().read().rxcrc() as u16
    }

    /// With NSS per transfer: set `TSIZE` to `len` and clear EOT and TXTF, which would block the
    /// next transfer. Call with SPE clear.
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    fn set_transfer_size(&self, len: usize) {
        if !self.nss_per_transfer {
            return;
        }

        let Ok(tsize) = u16::try_from(len) else {
            panic!("with NSS per transfer, a transfer is at most 65535 words");
        };
        let regs = self.info.regs;
        regs.cr2().modify(|w| w.set_tsize(tsize));
        regs.ifcr().write(|w| {
            w.set_eotc(true);
            w.set_txtfc(true);
        });
    }

    /// Check if a CRC error occurred.
    fn check_transfer_crc(&self) -> Result<(), Error> {
        if !self.crc_enabled {
            return Ok(());
        }

        let regs = self.info.regs;

        // Read CRC from data register to clear RXNE.
        #[cfg(any(spi_v1, spi_v2))]
        {
            let _ = regs.dr().read();
        }
        #[cfg(spi_v3)]
        {
            let _ = regs.dr16().read();
        }
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        {
            let _ = regs.rxdr32().read();
        }

        // Check for CRC mismatch.
        let sr = regs.sr().read();
        #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
        if sr.crcerr() {
            return Err(Error::Crc);
        }
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        if sr.crce() {
            return Err(Error::Crc);
        }

        Ok(())
    }

    /// Set SPI direction for bidirectional mode.
    ///
    /// This properly handles the STM32 requirement that BIDIOE cannot be changed
    /// while the SPI peripheral is enabled (SPE=1). Per the STM32 reference manual,
    /// we must wait for TXE=1 and BSY=0 before disabling SPE to ensure any ongoing
    /// transfer completes cleanly.
    ///
    /// The SPE state is preserved: if SPI was enabled before this call, it will
    /// be re-enabled after; if it was disabled, it remains disabled.
    #[cfg(any(spi_v1, spi_v2, spi_v3))]
    pub fn set_direction(&mut self, dir: Option<Direction>) {
        let (bidimode, bidioe) = match dir {
            Some(Direction::Transmit) => (vals::Bidimode::Bidirectional, vals::Bidioe::Transmit),
            Some(Direction::Receive) => (vals::Bidimode::Bidirectional, vals::Bidioe::Receive),
            None => (vals::Bidimode::Unidirectional, vals::Bidioe::Transmit),
        };

        let was_enabled = self.info.regs.cr1().read().spe();

        // If SPE is currently enabled, wait for any ongoing transfer to complete.
        // Per STM32 reference manual: wait for TXE=1 then BSY=0 before disabling SPE.
        if was_enabled {
            while !self.info.regs.sr().read().txe() {}
            while self.info.regs.sr().read().bsy() {}
        }

        // BIDIOE cannot be changed while SPE=1, so disable first
        self.info.regs.cr1().modify(|w| {
            w.set_spe(false);
        });
        self.info.regs.cr1().modify(|w| {
            w.set_bidimode(bidimode);
            w.set_bidioe(bidioe);
        });

        // Restore previous SPE state
        if was_enabled {
            self.info.regs.cr1().modify(|w| {
                w.set_spe(true);
            });
        }
    }

    /// Get current SPI configuration.
    pub fn get_current_config(&self) -> Config {
        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        let cfg = self.info.regs.cr1().read();
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let cfg = self.info.regs.cfg2().read();
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let cfg1 = self.info.regs.cfg1().read();

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        let ssoe = self.info.regs.cr2().read().ssoe();
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let ssoe = cfg.ssoe();

        let polarity = if cfg.cpol() == vals::Cpol::IdleLow {
            Polarity::IdleLow
        } else {
            Polarity::IdleHigh
        };
        let phase = if cfg.cpha() == vals::Cpha::FirstEdge {
            Phase::CaptureOnFirstTransition
        } else {
            Phase::CaptureOnSecondTransition
        };

        let bit_order = if cfg.lsbfirst() == vals::Lsbfirst::LsbFirst {
            BitOrder::LsbFirst
        } else {
            BitOrder::MsbFirst
        };

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        let br = cfg.br();
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let br = cfg1.mbr();

        let frequency = compute_frequency(self.kernel_clock, br);

        // NSS output disabled if SSOE=0 or if SSM=1 software slave management enabled
        let nss_output_disable = !ssoe || cfg.ssm();

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let nss_polarity = if cfg.ssiop() == vals::Ssiop::ActiveLow {
            SlaveSelectPolarity::ActiveLow
        } else {
            SlaveSelectPolarity::ActiveHigh
        };

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        let crc_enabled = cfg.crcen();
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let crc_enabled = cfg1.crcen();

        let crc = if crc_enabled {
            #[cfg(any(spi_v1, spi_v2, spi_v3))]
            let poly = self.info.regs.crcpoly().read().crcpoly() as u16;
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            let (bits, poly) = {
                let bits = u32::from(cfg1.crcsize()) + 1;
                let poly = self.info.regs.crcpoly().read().crcpoly() & !(1u32.checked_shl(bits).unwrap_or(0));
                (bits, poly as u16)
            };

            // spi_v1 and spi_v2 have no CRCL field, the CRC length follows the data frame format.
            #[cfg(any(spi_v1, spi_v2))]
            match cfg.dff() {
                vals::Dff::Bits8 => CrcConfig::Crc8 { polynomial: poly as u8 },
                vals::Dff::Bits16 => CrcConfig::Crc16 { polynomial: poly },
            }
            #[cfg(spi_v3)]
            match cfg.crcl() {
                vals::Crcl::Bits8 => CrcConfig::Crc8 { polynomial: poly as u8 },
                vals::Crcl::Bits16 => CrcConfig::Crc16 { polynomial: poly },
            }
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            {
                if bits <= 8 {
                    CrcConfig::Crc8 { polynomial: poly as u8 }
                } else {
                    CrcConfig::Crc16 { polynomial: poly }
                }
            }
        } else {
            CrcConfig::Disabled
        };

        Config {
            mode: Mode { polarity, phase },
            bit_order,
            frequency,
            input_pull: self.input_pull,
            nss_pull: self.nss_pull,
            gpio_speed: self.gpio_speed,
            nss_output_disable,
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            nss_polarity,
            crc,
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            crc_init: read_crc_init(self.info.regs),
        }
    }

    pub(crate) fn set_word_size(&mut self, word_size: word_impl::Config) {
        if self.current_word_size == word_size {
            return;
        }

        self.info.regs.cr1().modify(|w| {
            w.set_spe(false);
        });

        #[cfg(any(spi_v1, spi_v2))]
        self.info.regs.cr1().modify(|reg| {
            reg.set_dff(word_size);
        });
        #[cfg(spi_v3)]
        self.info.regs.cr2().modify(|w| {
            w.set_frxth(word_size.1);
            w.set_ds(word_size.0);
        });
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cfg1().modify(|w| {
            w.set_dsize(word_size);
        });

        self.current_word_size = word_size;
    }

    /// Blocking write.
    pub fn blocking_write<W: Word>(&mut self, words: &[W]) -> Result<(), Error> {
        // needed in spi_v4+ to avoid overrun causing the SPI RX state machine to get stuck...?
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| w.set_spe(false));
        self.set_word_size(W::CONFIG);
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.set_transfer_size(words.len());
        self.info.regs.cr1().modify(|w| w.set_spe(true));
        flush_rx_fifo(self.info.regs);

        // Memory barrier after flush RX fifo to ensure register writes complete
        fence(Ordering::SeqCst);

        let last_idx = words.len().saturating_sub(1);
        for (i, word) in words.iter().enumerate() {
            if self.crc_enabled && i == last_idx {
                #[cfg(any(spi_v1, spi_v2, spi_v3))]
                self.info.regs.cr1().modify(|w| w.set_crcnext(vals::Crcnext::Crc));
            }

            // this cannot use `transfer_word` because on spi_v3 and higher,
            // the SPI RX state machine hangs if no physical pin is connected to the SCK AF.
            // This is the case when the SPI has been created with `new_(blocking_?)txonly_nosck`.
            // See https://github.com/embassy-rs/embassy/issues/2902
            // This is not documented as an errata by ST, and I've been unable to find anything online...
            #[cfg(not(any(spi_v1, spi_v2)))]
            write_word(self.info.regs, *word)?;

            // if we're doing tx only, after writing the last byte to FIFO we have to wait
            // until it's actually sent. On spi_v1 and spi_v2 you're supposed to use the BSY flag for this
            // but apparently it's broken, it clears too soon. Workaround is to wait for RXNE:
            // when it gets set you know the transfer is done, even if you don't care about rx.
            // Luckily this doesn't affect spi_v3+.
            // See http://efton.sk/STM32/gotcha/g68.html
            // ST doesn't seem to document this in errata sheets (?)
            #[cfg(any(spi_v1, spi_v2))]
            transfer_word(self.info.regs, *word)?;
        }

        // wait until last word is transmitted. (except on spi_v1 and spi_v2, see above)
        #[cfg(not(any(spi_v1, spi_v2, spi_v3)))]
        if self.info.regs.cr2().read().tsize() == 0 {
            while !self.info.regs.sr().read().txc() {}
        } else {
            while !self.info.regs.sr().read().eot() {}
        }
        #[cfg(spi_v3)]
        while self.info.regs.sr().read().bsy() {}

        self.check_transfer_crc()?;

        Ok(())
    }

    /// Blocking read.
    pub fn blocking_read<W: Word>(&mut self, words: &mut [W]) -> Result<(), Error> {
        // needed in spi_v4+ to avoid overrun causing the SPI RX state machine to get stuck...?
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| w.set_spe(false));
        self.set_word_size(W::CONFIG);
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.set_transfer_size(words.len());
        self.info.regs.cr1().modify(|w| w.set_spe(true));
        flush_rx_fifo(self.info.regs);

        // Memory barrier after flush RX fifo to ensure register writes complete
        fence(Ordering::SeqCst);

        transfer_words(self.info.regs, words, &[])?;

        self.check_transfer_crc()?;

        Ok(())
    }

    /// Blocking in-place bidirectional transfer.
    ///
    /// This writes the contents of `data` on MOSI, and puts the received data on MISO in `data`, at the same time.
    pub fn blocking_transfer_in_place<W: Word>(&mut self, words: &mut [W]) -> Result<(), Error> {
        // needed in spi_v4+ to avoid overrun causing the SPI RX state machine to get stuck...?
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| w.set_spe(false));
        self.set_word_size(W::CONFIG);
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.set_transfer_size(words.len());
        self.info.regs.cr1().modify(|w| w.set_spe(true));
        flush_rx_fifo(self.info.regs);

        // Memory barrier after flush RX fifo to ensure register writes complete
        fence(Ordering::SeqCst);

        transfer_words(self.info.regs, words, words)?;

        self.check_transfer_crc()?;

        Ok(())
    }

    /// Blocking bidirectional transfer.
    ///
    /// This transfers both buffers at the same time, so it is NOT equivalent to `write` followed by `read`.
    ///
    /// The transfer runs for `max(read.len(), write.len())` bytes. If `read` is shorter extra bytes are ignored.
    /// If `write` is shorter it is padded with zero bytes.
    pub fn blocking_transfer<W: Word>(&mut self, read: &mut [W], write: &[W]) -> Result<(), Error> {
        // needed in spi_v4+ to avoid overrun causing the SPI RX state machine to get stuck...?
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| w.set_spe(false));
        self.set_word_size(W::CONFIG);
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.set_transfer_size(read.len().max(write.len()));
        self.info.regs.cr1().modify(|w| w.set_spe(true));
        flush_rx_fifo(self.info.regs);

        // Memory barrier after flush RX fifo to ensure register writes complete
        fence(Ordering::SeqCst);

        transfer_words(self.info.regs, read, write)?;

        self.check_transfer_crc()?;

        Ok(())
    }
}

impl<'d> Spi<'d, Blocking, Slave> {
    /// Create a new blocking SPI slave driver.
    pub fn new_blocking_slave<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        miso: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        cs: Peri<'d, if_afio!(impl CsPin<T, A>)>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::input(config.input_pull)),
            new_pin!(miso, AfType::output(OutputType::PushPull, config.gpio_speed)),
            CsPinType::Flex(new_pin!(cs, AfType::input(config.nss_pull)).unwrap()),
            (),
            (),
            config,
        )
    }
}

impl<'d> Spi<'d, Blocking, Master> {
    /// Create a new blocking SPI driver.
    pub fn new_blocking<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        miso: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::output(OutputType::PushPull, config.gpio_speed)),
            new_pin!(miso, AfType::input(config.input_pull)),
            CsPinType::None,
            (),
            (),
            config,
        )
    }

    /// Create a new blocking SPI driver, in RX-only mode (only MISO pin, no MOSI).
    pub fn new_blocking_rxonly<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        miso: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            None,
            new_pin!(miso, AfType::input(config.input_pull)),
            CsPinType::None,
            (),
            (),
            config,
        )
    }

    /// Create a new blocking SPI driver, in TX-only mode (only MOSI pin, no MISO).
    pub fn new_blocking_txonly<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::output(OutputType::PushPull, config.gpio_speed)),
            None,
            CsPinType::None,
            (),
            (),
            config,
        )
    }

    /// Create a new SPI driver, in TX-only mode, without SCK pin.
    ///
    /// This can be useful for bit-banging non-SPI protocols.
    pub fn new_blocking_txonly_nosck<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            None,
            new_pin!(mosi, AfType::output(OutputType::PushPull, config.gpio_speed)),
            None,
            CsPinType::None,
            (),
            (),
            config,
        )
    }

    #[cfg(stm32wl)]
    /// Useful for on chip peripherals like SUBGHZ which are hardwired, in blocking mode.
    pub fn new_subghz_blocking<T: Instance>(peri: Peri<'d, T>) -> Self {
        let pclk3_freq = <crate::peripherals::SUBGHZSPI as crate::rcc::SealedRccPeripheral>::frequency().0;
        let freq = Hertz(core::cmp::min(pclk3_freq / 2, 16_000_000));
        let mut config = Config::default();
        config.mode = MODE_0;
        config.bit_order = BitOrder::MsbFirst;
        config.frequency = freq;

        Self::new_inner(peri, None, None, None, CsPinType::None, (), (), config)
    }
}

impl<'d> Spi<'d, Async, Slave> {
    /// Create a new SPI slave driver.
    pub fn new_slave<
        T: Instance,
        D1: TxDma<T>,
        D2: RxDma<T>,
        #[cfg(not(afio))] C: CsPin<T> + ExtiPin,
        #[cfg(afio)] C: CsPin<T, A> + ExtiPin,
        #[cfg(afio)] A,
    >(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        miso: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        cs: Peri<'d, C>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + crate::interrupt::typelevel::Binding<
            <<C as ExtiPin>::ExtiChannel as exti::Channel>::IRQ,
            exti::InterruptHandler<<C as ExtiPin>::ExtiChannel>,
        > + 'd,
        exti: Option<Peri<'d, C::ExtiChannel>>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::input(config.input_pull)),
            new_pin!(miso, AfType::output(OutputType::PushPull, config.gpio_speed)),
            CsPinType::new_with_exti(cs, irq, exti, AfType::input(config.nss_pull)),
            new_dma!(tx_dma, irq),
            new_dma!(rx_dma, irq),
            config,
        )
    }

    /// Create a new SPI slave driver in RX-only mode (only MOSI pin, no MISO).
    pub fn new_rxonly_slave<
        T: Instance,
        D1: RxDma<T>,
        #[cfg(not(afio))] C: CsPin<T> + ExtiPin,
        #[cfg(afio)] C: CsPin<T, A> + ExtiPin,
        #[cfg(afio)] A,
    >(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        cs: Peri<'d, C>,
        rx_dma: Peri<'d, D1>,
        irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<
            <<C as ExtiPin>::ExtiChannel as exti::Channel>::IRQ,
            exti::InterruptHandler<<C as ExtiPin>::ExtiChannel>,
        > + 'd,
        exti: Option<Peri<'d, C::ExtiChannel>>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::input(config.input_pull)),
            None,
            CsPinType::new_with_exti(cs, irq, exti, AfType::input(config.nss_pull)),
            None,
            new_dma!(rx_dma, irq),
            config,
        )
    }

    /// Create an RX-only slave without DMA for `read_low_power`.
    #[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
    pub fn new_rxonly_slave_low_power<T: Instance, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::input(config.input_pull)),
            None,
            CsPinType::None,
            None,
            None,
            config,
        )
    }

    /// Wait for RX words while keeping the SPI clocked in Stop.
    ///
    /// Only one low-power reader can be active at a time; `T` must be this
    /// driver's SPI instance. Actual wake-up needs a master to clock the bus.
    #[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
    pub async fn read_low_power<T: InterruptInstance, W: Word>(
        &mut self,
        _irq: impl crate::interrupt::typelevel::Binding<T::Interrupt, LowPowerInterruptHandler<T>> + 'd,
        buf: &mut [W],
    ) -> Result<usize, Error> {
        assert!(!buf.is_empty(), "read_low_power needs a non-empty buffer");
        assert!(
            (self.kernel_clock_survives_stop)(),
            "SPI wake from Stop requires a kernel clock that survives Stop (use HSI)"
        );

        self.set_word_size(W::CONFIG);
        self.info.regs.cr1().modify(|w| w.set_spe(true));
        flush_rx_fifo(self.info.regs);
        self.info.rcc.enable_stop_clock();

        let _guard = LowPowerGuard {
            info: self.info,
            kernel_clock_survives_stop: self.kernel_clock_survives_stop,
        };

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        poll_fn(|cx| {
            RX_WAKER.register(cx.waker());
            let sr = self.info.regs.sr().read();
            if sr.rxp() || sr.ovr() {
                return Poll::Ready(());
            }
            self.info.regs.ier().modify(|w| {
                w.set_rxpie(true);
                w.set_ovrie(true);
            });
            let sr = self.info.regs.sr().read();
            if sr.rxp() || sr.ovr() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;

        if self.info.regs.sr().read().ovr() {
            return Err(Error::Overrun);
        }

        let mut n = 0;
        while n < buf.len() && self.info.regs.sr().read().rxp() {
            buf[n] = unsafe { self.info.regs.rx_ptr::<W>().read_volatile() };
            n += 1;
        }
        Ok(n)
    }
}

#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
static RX_WAKER: AtomicWaker = AtomicWaker::new();

#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
struct LowPowerGuard<'a> {
    info: &'a Info,
    kernel_clock_survives_stop: fn() -> bool,
}

#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
impl Drop for LowPowerGuard<'_> {
    fn drop(&mut self) {
        self.info.regs.ier().modify(|w| {
            w.set_rxpie(false);
            w.set_ovrie(false);
        });
        if (self.kernel_clock_survives_stop)() {
            self.info.rcc.disable_stop_clock();
        }
    }
}

/// SPI instance with an interrupt usable by [`Spi::read_low_power`].
#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
pub trait InterruptInstance: Instance {
    /// The SPI interrupt.
    type Interrupt: crate::interrupt::typelevel::Interrupt;
}

foreach_interrupt!(
    ($inst:ident, spi, $block:ident, GLOBAL, $irq:ident) => {
        #[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
        impl InterruptInstance for crate::peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
);

/// Interrupt handler for [`Spi::read_low_power`].
#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
pub struct LowPowerInterruptHandler<T: InterruptInstance> {
    _marker: PhantomData<T>,
}

#[cfg(all(feature = "low-power", any(spi_v4, spi_v5, spi_v6)))]
impl<T: InterruptInstance> crate::interrupt::typelevel::Handler<T::Interrupt> for LowPowerInterruptHandler<T> {
    unsafe fn on_interrupt() {
        let regs = T::regs();
        let sr = regs.sr().read();
        if sr.rxp() || sr.ovr() {
            regs.ier().modify(|w| {
                w.set_rxpie(false);
                w.set_ovrie(false);
            });
            RX_WAKER.wake();
        }
    }
}

impl<'d> Spi<'d, Async, Master> {
    /// Create a new SPI driver.
    pub fn new<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        miso: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::output(OutputType::PushPull, config.gpio_speed)),
            new_pin!(miso, AfType::input(config.input_pull)),
            CsPinType::None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
        )
    }

    /// Create a new SPI driver with hardware NSS, pulsed for each transfer.
    ///
    /// Each transfer (or `embedded-hal` operation) is bounded by `TSIZE`, at most 65535 words, and
    /// gets its own NSS pulse.
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    pub fn new_with_nss<T: Instance, D1: TxDma<T>, D2: RxDma<T>>(
        peri: Peri<'d, T>,
        sck: Peri<'d, impl SckPin<T>>,
        mosi: Peri<'d, impl MosiPin<T>>,
        miso: Peri<'d, impl MisoPin<T>>,
        nss: Peri<'d, impl CsPin<T>>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Self {
        let mut this = Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::output(OutputType::PushPull, config.gpio_speed)),
            new_pin!(miso, AfType::input(config.input_pull)),
            CsPinType::Flex(new_pin!(nss, AfType::output(OutputType::PushPull, config.gpio_speed)).unwrap()),
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
        );
        this.nss_per_transfer = true;
        this
    }

    /// Create a new SPI driver, in RX-only mode (only MISO pin, no MOSI).
    pub fn new_rxonly<T: Instance, #[cfg(any(spi_v1, spi_v2, spi_v3))] D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        miso: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        #[cfg(any(spi_v1, spi_v2, spi_v3))] tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        #[cfg(any(spi_v1, spi_v2, spi_v3))] _irq: impl crate::interrupt::typelevel::Binding<
            D1::Interrupt,
            crate::dma::InterruptHandler<D1>,
        > + crate::interrupt::typelevel::Binding<
            D2::Interrupt,
            crate::dma::InterruptHandler<D2>,
        > + 'd,
        #[cfg(any(spi_v4, spi_v5, spi_v6))] _irq: impl crate::interrupt::typelevel::Binding<
            D2::Interrupt,
            crate::dma::InterruptHandler<D2>,
        > + 'd,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            None,
            new_pin!(miso, AfType::input(config.input_pull)),
            CsPinType::None,
            #[cfg(any(spi_v1, spi_v2, spi_v3))]
            new_dma!(tx_dma, _irq),
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            None,
            new_dma!(rx_dma, _irq),
            config,
        )
    }

    /// Create a new SPI driver, in TX-only mode (only MOSI pin, no MISO).
    pub fn new_txonly<T: Instance, D1: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>> + 'd,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(mosi, AfType::output(OutputType::PushPull, config.gpio_speed)),
            None,
            CsPinType::None,
            new_dma!(tx_dma, _irq),
            None,
            config,
        )
    }

    /// Create a new SPI driver, in bidirectional mode, specifically in transmit mode
    #[cfg(any(spi_v1, spi_v2, spi_v3))]
    pub fn new_bidi<T: Instance, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sck: Peri<'d, if_afio!(impl SckPin<T, A>)>,
        sdio: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        config: Config,
    ) -> Self {
        let mut this = Self::new_inner(
            peri,
            new_pin!(sck, config.sck_af()),
            new_pin!(sdio, AfType::output(OutputType::PushPull, config.gpio_speed)),
            None,
            CsPinType::None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
        );
        this.set_direction(Some(Direction::Transmit));
        this
    }

    /// Create a new SPI driver, in TX-only mode, without SCK pin.
    ///
    /// This can be useful for bit-banging non-SPI protocols.
    pub fn new_txonly_nosck<T: Instance, D1: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        mosi: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        tx_dma: Peri<'d, D1>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>> + 'd,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            None,
            new_pin!(mosi, AfType::output(OutputType::PushPull, config.gpio_speed)),
            None,
            CsPinType::None,
            new_dma!(tx_dma, _irq),
            None,
            config,
        )
    }

    #[cfg(stm32wl)]
    /// Useful for on chip peripherals like SUBGHZ which are hardwired.
    pub fn new_subghz<T: Instance, D1: TxDma<T>, D2: RxDma<T>>(
        peri: Peri<'d, T>,
        tx_dma: Peri<'d, D1>,
        rx_dma: Peri<'d, D2>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
    ) -> Self {
        // see RM0453 rev 1 section 7.2.13 page 291
        // The SUBGHZSPI_SCK frequency is obtained by PCLK3 divided by two.
        // The SUBGHZSPI_SCK clock maximum speed must not exceed 16 MHz.
        let pclk3_freq = <crate::peripherals::SUBGHZSPI as crate::rcc::SealedRccPeripheral>::frequency().0;
        let freq = Hertz(core::cmp::min(pclk3_freq / 2, 16_000_000));
        let mut config = Config::default();
        config.mode = MODE_0;
        config.bit_order = BitOrder::MsbFirst;
        config.frequency = freq;

        Self::new_inner(
            peri,
            None,
            None,
            None,
            CsPinType::None,
            new_dma!(tx_dma, _irq),
            new_dma!(rx_dma, _irq),
            config,
        )
    }

    #[allow(dead_code)]
    pub(crate) fn new_internal<T: Instance>(
        peri: Peri<'d, T>,
        tx_dma: Option<ChannelAndRequest<'d>>,
        rx_dma: Option<ChannelAndRequest<'d>>,
        config: Config,
    ) -> Self {
        Self::new_inner(peri, None, None, None, CsPinType::None, tx_dma, rx_dma, config)
    }
}

impl<'d> Spi<'d, Async, Master> {
    /// SPI write, using DMA.
    pub async fn write<W: Word>(&mut self, data: &[W]) -> Result<(), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();
        if data.is_empty() {
            return Ok(());
        }

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| {
            w.set_spe(false);
        });
        self.set_word_size(W::CONFIG);
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.set_transfer_size(data.len());

        let tx_dst = self.info.regs.tx_ptr();
        let tx_f = unsafe { self.tx_dma.as_mut().unwrap().write(data, tx_dst, Default::default()) };

        set_txdmaen(self.info.regs, true);

        // Memory barrier after DMA setup to ensure register writes complete before command
        fence(Ordering::SeqCst);

        self.info.regs.cr1().modify(|w| {
            w.set_spe(true);
        });
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| {
            w.set_cstart(true);
        });

        tx_f.await;

        finish_dma(self.info.regs);

        self.check_transfer_crc()?;

        Ok(())
    }

    /// SPI read, using DMA.
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    pub async fn read<W: Word>(&mut self, data: &mut [W]) -> Result<(), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();
        if data.is_empty() {
            return Ok(());
        }

        let regs = self.info.regs;

        regs.cr1().modify(|w| {
            w.set_spe(false);
        });

        self.set_word_size(W::CONFIG);

        let comm = {
            let mut w = regs.cfg2().read();
            let prev = w.comm();
            w.set_comm(vals::Comm::Receiver);
            regs.cfg2().write_value(w);
            prev
        };

        #[cfg(spi_v4)]
        let i2scfg = {
            let mut w = regs.i2scfgr().read();
            let r = w.i2smod().then(|| {
                let prev = w.i2scfg();
                w.set_i2scfg(match prev {
                    vals::I2scfg::SlaveRx | vals::I2scfg::SlaveFullDuplex => vals::I2scfg::SlaveRx,
                    vals::I2scfg::MasterRx | vals::I2scfg::MasterFullDuplex => vals::I2scfg::MasterRx,
                    _ => panic!("unsupported configuration"),
                });
                prev
            });
            regs.i2scfgr().write_value(w);
            r
        };

        let rx_src = regs.rx_ptr();

        for chunk in data.chunks_mut(u16::MAX.into()) {
            set_rxdmaen(regs, true);

            let tsize = chunk.len();

            let transfer = unsafe { self.rx_dma.as_mut().unwrap().read(rx_src, chunk, Default::default()) };

            regs.cr2().modify(|w| {
                w.set_tsize(tsize as u16);
            });

            // Memory barrier after DMA setup to ensure register writes complete before command
            fence(Ordering::SeqCst);

            regs.cr1().modify(|w| {
                w.set_spe(true);
            });

            regs.cr1().modify(|w| {
                w.set_cstart(true);
            });

            transfer.await;

            finish_dma(regs);

            self.check_transfer_crc()?;
        }

        regs.cr1().modify(|w| {
            w.set_spe(false);
        });

        regs.cfg2().modify(|w| {
            w.set_comm(comm);
        });

        regs.cr2().modify(|w| {
            w.set_tsize(0);
        });

        #[cfg(spi_v4)]
        if let Some(i2scfg) = i2scfg {
            regs.i2scfgr().modify(|w| {
                w.set_i2scfg(i2scfg);
            });
        }

        // Memory barrier after DMA setup to ensure register writes complete before command
        fence(Ordering::Acquire);

        Ok(())
    }

    /// SPI read, using DMA.
    #[cfg(any(spi_v1, spi_v2, spi_v3))]
    pub async fn read<W: Word>(&mut self, data: &mut [W]) -> Result<(), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();
        if data.is_empty() {
            return Ok(());
        }

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| {
            w.set_spe(false);
        });

        self.set_word_size(W::CONFIG);

        flush_rx_fifo(self.info.regs);

        set_rxdmaen(self.info.regs, true);

        let clock_byte_count = data.len();

        let rx_src = self.info.regs.rx_ptr();
        let rx_f = unsafe { self.rx_dma.as_mut().unwrap().read(rx_src, data, Default::default()) };

        let tx_dst = self.info.regs.tx_ptr();
        let clock_byte = W::default();

        {
            let tx_f = self.tx_dma.as_mut().map(|tx_dma| unsafe {
                tx_dma.write_repeated(&clock_byte, clock_byte_count, tx_dst, Default::default())
            });

            if tx_f.is_some() {
                set_txdmaen(self.info.regs, true);
            }

            // Memory barrier after DMA setup to ensure register writes complete before command
            fence(Ordering::SeqCst);

            self.info.regs.cr1().modify(|w| {
                w.set_spe(true);
            });

            if let Some(tx_f) = tx_f {
                join(tx_f, rx_f).await;

                finish_dma(self.info.regs);
            } else {
                rx_f.await;
                // In receiving mode RXNE flag should be preferred over BSY flag.
                // When using DMA the RXNE flag is cleared after DMA reads data.
                // Since DMA has already finished reading previously specified
                // amount of data, then there is no need to check for RXNE flag.

                // The peripheral automatically disables the DMA stream on completion without error,
                // but it does not clear the RXDMAEN flag in CR2.
                self.info.regs.cr2().modify(|w| {
                    w.set_rxdmaen(false);
                });
            }
        }

        self.check_transfer_crc()?;

        Ok(())
    }

    async fn transfer_inner<W: Word>(&mut self, read: *mut [W], write: *const [W]) -> Result<(), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();
        assert_eq!(read.len(), write.len());
        if read.len() == 0 {
            return Ok(());
        }

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| {
            w.set_spe(false);
        });

        self.set_word_size(W::CONFIG);
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.set_transfer_size(read.len());

        // spi_v4 clears rxfifo on SPE=0
        #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
        flush_rx_fifo(self.info.regs);

        set_rxdmaen(self.info.regs, true);

        let rx_src = self.info.regs.rx_ptr::<W>();
        let rx_f = unsafe { self.rx_dma.as_mut().unwrap().read_raw(rx_src, read, Default::default()) };

        let tx_dst: *mut W = self.info.regs.tx_ptr();
        let tx_f = unsafe {
            self.tx_dma
                .as_mut()
                .unwrap()
                .write_raw(write, tx_dst, Default::default())
        };

        set_txdmaen(self.info.regs, true);

        // Memory barrier after DMA setup to ensure register writes complete before command
        fence(Ordering::SeqCst);

        self.info.regs.cr1().modify(|w| {
            w.set_spe(true);
        });
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.cr1().modify(|w| {
            w.set_cstart(true);
        });

        join(tx_f, rx_f).await;

        finish_dma(self.info.regs);

        self.check_transfer_crc()?;

        Ok(())
    }

    /// Bidirectional transfer, using DMA.
    ///
    /// This transfers both buffers at the same time, so it is NOT equivalent to `write` followed by `read`.
    ///
    /// The transfer runs for `max(read.len(), write.len())` bytes. If `read` is shorter extra bytes are ignored.
    /// If `write` is shorter it is padded with zero bytes.
    pub async fn transfer<W: Word>(&mut self, read: &mut [W], write: &[W]) -> Result<(), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();

        self.transfer_inner(read, write).await
    }

    /// In-place bidirectional transfer, using DMA.
    ///
    /// This writes the contents of `data` on MOSI, and puts the received data on MISO in `data`, at the same time.
    pub async fn transfer_in_place<W: Word>(&mut self, data: &mut [W]) -> Result<(), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();

        self.transfer_inner(data, data).await
    }
}

impl<'d> Spi<'d, Async, Slave> {
    /// SPI slave full-duplex transfer, using DMA.
    ///
    /// This is the core of the slave API, shared by [`transfer`](Self::transfer)
    /// and [`transfer_in_place`](Self::transfer_in_place). Both buffers must be
    /// non-empty and are transferred at the same time; the master clocks
    /// `max(read.len(), write.len())` frames.
    ///
    /// Returns the number of frames transferred in each direction `(n_rx, n_tx)`
    /// once the master deselects the slave, so one call spans one transaction. If
    /// the master deselects the slave before the buffers are exhausted, the number
    /// of frames transferred so far is returned, like `embassy-nrf`'s `Spis`.
    /// Without an EXTI channel on NSS the deselect can't be seen, so the transfer
    /// returns as soon as the buffers are exhausted.
    async fn slave_transfer_inner<W: Word>(
        &mut self,
        read: *mut [W],
        write: *const [W],
    ) -> Result<(usize, usize), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();
        assert!(!read.is_empty() && !write.is_empty());

        let regs = self.info.regs;

        // Cycle SPE (off, then on again once DMA is armed) for every transfer,
        // unless the slave is already selected: restarting the peripheral while
        // NSS is asserted latches an end-of-transaction and the slave then
        // silently ignores the whole transaction (see `slave_abort` below).
        // Empirically on spi_v4+ a restart is also required when not selected:
        // otherwise the RX DMA is never triggered (received frames pile up in
        // the RX FIFO until the deselect, and the transfer returns garbage).
        // The slave must also be armed while NSS is still deasserted: the
        // transaction is captured from the NSS falling edge, which the EXTI
        // wait then tracks for early deselect.
        let selected = self.nss.is_active(SlaveSelectPolarity::from_regs(regs));
        if !selected {
            regs.cr1().modify(|w| {
                w.set_spe(false);
            });
        }

        self.set_word_size(W::CONFIG);

        // spi_v4 clears the rxfifo on SPE=0.
        #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
        flush_rx_fifo(regs);

        set_rxdmaen(regs, true);

        let n_rx_total = read.len();
        let n_tx_total = write.len();

        let res = {
            let rx_src = regs.rx_ptr::<W>();
            let mut rx_f = unsafe { self.rx_dma.as_mut().unwrap().read_raw(rx_src, read, Default::default()) };

            let tx_dst: *mut W = regs.tx_ptr();
            let mut tx_f = unsafe {
                self.tx_dma
                    .as_mut()
                    .unwrap()
                    .write_raw(write, tx_dst, Default::default())
            };

            set_txdmaen(regs, true);

            // Memory barrier after DMA setup to ensure register writes complete before command
            fence(Ordering::SeqCst);

            regs.cr1().modify(|w| {
                w.set_spe(true);
            });
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            regs.cr1().modify(|w| {
                w.set_cstart(true);
            });

            let tracks_deselect = self.nss.tracks_deselect();
            let mut nss_fut = pin!(self.nss.wait_for_edge(SlaveSelectPolarity::from_regs(regs)));
            match select(join(&mut tx_f, &mut rx_f), nss_fut.as_mut()).await {
                Either::First(((), ())) => {
                    finish_slave_dma(regs);
                    // The buffers are exhausted, but the master may still hold NSS. End with
                    // the transaction, like `write`: returning now would leave its deselect
                    // edge to the next transfer, which would then end before its own
                    // transaction starts.
                    if tracks_deselect {
                        nss_fut.await;
                        slave_abort(regs);
                    }
                    (n_rx_total, n_tx_total)
                }
                Either::Second(()) => {
                    // Deselect before the buffers were exhausted: report how much was
                    // transferred, then stop the DMA channels (dropping the futures
                    // resets them) and clean up.
                    let n_tx = n_tx_total - tx_f.get_remaining_transfers() as usize;
                    let n_rx = n_rx_total - rx_f.get_remaining_transfers() as usize;
                    drop(tx_f);
                    drop(rx_f);
                    slave_abort(regs);
                    (n_rx, n_tx)
                }
            }
        };

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        {
            // Clear sticky error flags raised by frames clocked after a DMA buffer
            // filled up (overrun on the shorter buffer, underrun on the empty one).
            regs.ifcr().write(|w| w.0 = 0xffff_ffff);
        }

        self.check_transfer_crc()?;

        Ok(res)
    }

    /// Reads data from the SPI bus, using DMA.
    ///
    /// Clocks out dummy bytes so the master can clock data in. Returns the number
    /// of bytes read once the master deselects the slave, so one call spans one
    /// transaction. If the master deselects the slave before `data` is full, the
    /// number of bytes received so far is returned, like `embassy-nrf`'s `Spis`.
    /// Without an EXTI channel on NSS the deselect can't be seen, so the read
    /// returns as soon as `data` is full.
    pub async fn read<W: Word>(&mut self, data: &mut [W]) -> Result<usize, Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();
        if data.is_empty() {
            return Ok(0);
        }

        let mut total = 0usize;
        let len = data.len();

        for chunk in data.chunks_mut(u16::MAX as usize) {
            let regs = self.info.regs;

            // Cycle SPE for every transfer, like `slave_transfer_inner`: on
            // spi_v4+ the RX DMA is never triggered without the restart. Never
            // restart while selected, though: the slave would ignore the
            // ongoing transaction entirely.
            let selected = self.nss.is_active(SlaveSelectPolarity::from_regs(regs));
            if !selected {
                regs.cr1().modify(|w| {
                    w.set_spe(false);
                });
            }

            self.set_word_size(W::CONFIG);

            // spi_v4 clears the rxfifo on SPE=0.
            #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
            flush_rx_fifo(regs);

            set_rxdmaen(regs, true);

            let n = chunk.len();
            let rx_src = regs.rx_ptr();
            let mut rx_f = unsafe { self.rx_dma.as_mut().unwrap().read(rx_src, chunk, Default::default()) };

            // Clock out dummy bytes so the master can clock data in. On spi_v4+
            // a slave without TX data simply underruns (UDR), which is cleared below.
            let dummy = W::default();
            let mut tx_f = self
                .tx_dma
                .as_mut()
                .map(|tx_dma| unsafe { tx_dma.write_repeated(&dummy, n, regs.tx_ptr(), Default::default()) });
            if tx_f.is_some() {
                set_txdmaen(regs, true);
            }

            // Memory barrier after DMA setup to ensure register writes complete before command
            fence(Ordering::SeqCst);

            regs.cr1().modify(|w| {
                w.set_spe(true);
            });
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            regs.cr1().modify(|w| {
                w.set_cstart(true);
            });

            let tracks_deselect = self.nss.tracks_deselect();
            let last_chunk = total + n == len;
            let mut nss_fut = pin!(self.nss.wait_for_edge(SlaveSelectPolarity::from_regs(regs)));
            let mut deselect_count = None;
            match tx_f.as_mut() {
                Some(tx_f) => {
                    if let Either::Second(()) = select(join(tx_f, &mut rx_f), nss_fut.as_mut()).await {
                        deselect_count = Some(n - rx_f.get_remaining_transfers() as usize);
                    }
                }
                None => {
                    if let Either::Second(()) = select(&mut rx_f, nss_fut.as_mut()).await {
                        deselect_count = Some(n - rx_f.get_remaining_transfers() as usize);
                    }
                }
            }

            if let Some(got) = deselect_count {
                drop(rx_f);
                drop(tx_f);
                slave_abort(regs);
                total += got;
                return Ok(total);
            }
            finish_slave_dma(regs);
            if last_chunk && tracks_deselect {
                // `data` is full; end with the transaction, as `slave_transfer_inner` does.
                nss_fut.await;
                drop(rx_f);
                drop(tx_f);
                slave_abort(regs);
            }
            total += n;
        }

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.ifcr().write(|w| w.0 = 0xffff_ffff);

        self.check_transfer_crc()?;

        Ok(total)
    }

    /// Sends data on the SPI bus, using DMA.
    ///
    /// Any data clocked in from the master is discarded. Blocks until `data` is
    /// fully sent or the slave is deselected.
    /// Returns the number of bytes sent. If the master deselects the slave before
    /// `data` is fully sent, the number of bytes sent so far is returned, like
    /// `embassy-nrf`'s `Spis`.
    pub async fn write<W: Word>(&mut self, data: &[W]) -> Result<usize, Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();
        if data.is_empty() {
            return Ok(0);
        }

        let mut total = 0usize;

        for chunk in data.chunks(u16::MAX as usize) {
            let regs = self.info.regs;

            // Cycle SPE for every transfer, like `slave_transfer_inner`: on
            // spi_v4+ the transfer never starts without the restart. Never
            // restart while selected, though: the slave would ignore the
            // ongoing transaction entirely.
            let selected = self.nss.is_active(SlaveSelectPolarity::from_regs(regs));
            if !selected {
                regs.cr1().modify(|w| {
                    w.set_spe(false);
                });
            }

            self.set_word_size(W::CONFIG);

            let n = chunk.len();

            let tx_dst = regs.tx_ptr();
            let mut tx_f = unsafe { self.tx_dma.as_mut().unwrap().write(chunk, tx_dst, Default::default()) };

            set_txdmaen(regs, true);

            // Memory barrier after DMA setup to ensure register writes complete before command
            fence(Ordering::SeqCst);

            regs.cr1().modify(|w| {
                w.set_spe(true);
            });
            #[cfg(any(spi_v4, spi_v5, spi_v6))]
            regs.cr1().modify(|w| {
                w.set_cstart(true);
            });

            let mut nss_fut = pin!(self.nss.wait_for_edge(SlaveSelectPolarity::from_regs(regs)));
            match select(&mut tx_f, nss_fut.as_mut()).await {
                Either::First(()) => {
                    // The TX DMA is done, which only means every byte reached the
                    // TX FIFO. The frames are clocked out by the external master,
                    // which may be another task on this executor: busy-waiting for
                    // TXC here would starve it and deadlock. Wait for the deselect
                    // edge instead, then count what was actually sent.
                    nss_fut.await;
                }
                Either::Second(()) => {}
            }

            // The transaction is over (deselected). Count the bytes the DMA
            // moved into the TX FIFO. Note this can over-report on early
            // deselect: frames still sitting in the TX FIFO when NSS goes
            // inactive are never clocked out, and the FIFO level is not
            // readable to subtract them.
            let sent = n - tx_f.get_remaining_transfers() as usize;
            drop(tx_f);
            slave_abort(regs);
            total += sent;
            return Ok(total);
        }

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.info.regs.ifcr().write(|w| w.0 = 0xffff_ffff);

        self.check_transfer_crc()?;

        Ok(total)
    }

    /// Simultaneously sends and receives data, using DMA.
    ///
    /// This transfers both buffers at the same time, so it is NOT equivalent to `write` followed by `read`.
    ///
    /// The transfer runs for `max(read.len(), write.len())` bytes. If `read` is shorter extra bytes are ignored.
    /// If `write` is shorter it is padded with zero bytes.
    ///
    /// Returns the number of bytes transferred `(n_rx, n_tx)` once the master
    /// deselects the slave, so one call spans one transaction. If the master
    /// deselects the slave before the longest buffer is exhausted, the number of
    /// bytes transferred so far is returned, like `embassy-nrf`'s `Spis`. Without
    /// an EXTI channel on NSS the deselect can't be seen, so the transfer returns
    /// as soon as the longest buffer is exhausted.
    pub async fn transfer<W: Word>(&mut self, read: &mut [W], write: &[W]) -> Result<(usize, usize), Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();

        if write.is_empty() {
            return self.read(read).await.map(|n| (n, 0));
        }
        if read.is_empty() {
            return self.write(write).await.map(|n| (0, n));
        }

        self.slave_transfer_inner(read, write).await
    }

    /// In-place bidirectional transfer, using DMA.
    ///
    /// This writes the contents of `data` on MOSI, and puts the received data on MISO in `data`, at the same time.
    /// Returns the number of bytes transferred once the master deselects the slave,
    /// or the number transferred so far if it deselects before `data` is exhausted,
    /// like `embassy-nrf`'s `Spis`. Without an EXTI channel on NSS it returns as
    /// soon as `data` is exhausted.
    pub async fn transfer_in_place<W: Word>(&mut self, data: &mut [W]) -> Result<usize, Error> {
        let _scoped_wake_guard = self.info.rcc.wake_guard();

        self.slave_transfer_inner(data, data).await.map(|n| n.0)
    }
}

/// Abort an in-progress slave transfer after the deselect edge was detected.
///
/// Unlike [`abort_dma`], this keeps the peripheral enabled. On spi_v4+,
/// re-enabling the SPI (SPE=0 -> 1) while NSS is asserted latches an
/// end-of-transaction and the slave then silently ignores the whole transaction.
fn slave_abort(regs: Regs) {
    set_txdmaen(regs, false);
    set_rxdmaen(regs, false);

    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    {
        // Clear sticky error flags (OVR/UDR/MODF/CRCE/TIFRE/SUSP) raised by
        // frames clocked around the deselect, and drop stale RX data.
        regs.ifcr().write(|w| w.0 = 0xffff_ffff);
        flush_rx_fifo(regs);
    }
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    abort_dma(regs);
}

impl<'d, M: PeriMode, CM: CommunicationMode> Drop for Spi<'d, M, CM> {
    fn drop(&mut self) {
        self.info.rcc.disable();
    }
}

#[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
use vals::Br;
#[cfg(any(spi_v4, spi_v5, spi_v6))]
use vals::Mbr as Br;

/// The smallest divider (2, 4, ..., 256) whose SCK frequency does not exceed `freq`.
fn compute_baud_rate(kernel_clock: Hertz, freq: Hertz) -> Result<Br, ConfigError> {
    for val in 0..8u8 {
        // kernel_clock / 2^(val + 1) <= freq, without rounding.
        if u64::from(kernel_clock.0) <= u64::from(freq.0) << (val + 1) {
            return Ok(Br::from_bits(val));
        }
    }

    Err(ConfigError::FrequencyTooLow)
}

/// The divider for `freq` on a driver in mode `CM`. The master's SCK clocks a slave, which never
/// uses the divider, so a slave takes any `freq`: below the kernel clock / 256 it gets /256.
fn baud_rate<CM: CommunicationMode>(kernel_clock: Hertz, freq: Hertz) -> Result<Br, ConfigError> {
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    let master = CM::MASTER == vals::Mstr::Master;
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    let master = CM::MASTER == vals::Master::Master;

    match compute_baud_rate(kernel_clock, freq) {
        Err(ConfigError::FrequencyTooLow) if !master => Ok(Br::Div256),
        result => result,
    }
}

fn compute_frequency(kernel_clock: Hertz, br: Br) -> Hertz {
    let div: u16 = match br {
        Br::Div2 => 2,
        Br::Div4 => 4,
        Br::Div8 => 8,
        Br::Div16 => 16,
        Br::Div32 => 32,
        Br::Div64 => 64,
        Br::Div128 => 128,
        Br::Div256 => 256,
    };

    kernel_clock / div
}

#[cfg(gpio_v2)]
fn set_speed(sck: &mut Option<Flex<'_>>, mosi: &mut Option<Flex<'_>>, gpio_speed: Speed) {
    if let Some(sck) = sck.as_mut() {
        sck.set_speed(gpio_speed);
    }
    if let Some(mosi) = mosi.as_mut() {
        mosi.set_speed(gpio_speed);
    }
}

fn reconfigure<CM: CommunicationMode>(info: &Info, kernel_clock: Hertz, config: &Config) -> Result<(), ConfigError> {
    let cpha = config.raw_phase();
    let cpol = config.raw_polarity();

    let lsbfirst = config.raw_byte_order();

    let br = baud_rate::<CM>(kernel_clock, config.frequency)?;

    #[cfg(any(spi_v1, spi_v2, spi_v3))]
    {
        let crc_enabled = !matches!(config.crc, CrcConfig::Disabled);

        info.regs.cr1().modify(|w| {
            w.set_spe(false);
        });
        info.regs.cr1().modify(|w| {
            w.set_cpha(cpha);
            w.set_cpol(cpol);
            w.set_br(br);
            w.set_lsbfirst(lsbfirst);
            w.set_crcen(crc_enabled);
        });
        #[cfg(spi_v3)]
        if crc_enabled {
            info.regs.cr1().modify(|w| {
                match config.crc {
                    CrcConfig::Crc8 { .. } => w.set_crcl(vals::Crcl::Bits8),
                    CrcConfig::Crc16 { .. } => w.set_crcl(vals::Crcl::Bits16),
                    CrcConfig::Disabled => {}
                };
            });
        }
        match config.crc {
            CrcConfig::Crc8 { polynomial } => info.regs.crcpoly().write(|w| w.set_crcpoly(polynomial as u16)),
            CrcConfig::Crc16 { polynomial } => info.regs.crcpoly().write(|w| w.set_crcpoly(polynomial)),
            CrcConfig::Disabled => {}
        }
        info.regs.cr1().modify(|w| {
            w.set_spe(true);
        });
    }

    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    {
        let ssiop = config.raw_nss_polarity();

        info.regs.cr1().modify(|w| {
            w.set_spe(false);
        });

        info.regs.cfg2().modify(|w| {
            w.set_cpha(cpha);
            w.set_cpol(cpol);
            w.set_lsbfirst(lsbfirst);
            w.set_ssiop(ssiop);
        });
        info.regs.cfg1().modify(|w| {
            w.set_mbr(br);
        });
        write_crc(info.regs, config.crc, config.crc_init);

        info.regs.cr1().modify(|w| {
            w.set_spe(true);
        });
    }
    Ok(())
}

/// Program the CRC (length, polynomial, initial value, enable). Call with SPE clear.
///
/// The top bit goes in `CRCPOLY`, or in `CRC33_17` when the CRC is as wide as the register (16
/// bits on limited instances, which are found by reading the bit back). Disabled restores the
/// reset values; the SPI does not clock with other CRC settings left behind.
#[cfg(any(spi_v4, spi_v5, spi_v6))]
pub(crate) fn write_crc(regs: Regs, crc: CrcConfig, init: CrcInit) {
    let (bits, polynomial) = match crc {
        CrcConfig::Disabled => (0, 0),
        CrcConfig::Crc8 { polynomial } => (8u8, u32::from(polynomial)),
        CrcConfig::Crc16 { polynomial } => (16, u32::from(polynomial)),
    };
    let on = bits != 0;

    let full_size = if on {
        let top = 1u32 << bits;
        regs.crcpoly().write(|w| w.set_crcpoly(polynomial | top));
        let full_size = regs.crcpoly().read().crcpoly() & top == 0;
        if full_size {
            regs.crcpoly().write(|w| w.set_crcpoly(polynomial));
        }
        full_size
    } else {
        regs.crcpoly().write(|w| w.set_crcpoly(0x107));
        false
    };

    regs.cfg1().modify(|w| {
        w.set_crcen(on);
        w.set_crcsize(if on { bits - 1 } else { 7 });
    });

    let ones = on && init == CrcInit::Ones;
    regs.cr1().modify(|w| {
        w.set_crc33_17(full_size);
        w.set_tcrcini(if ones {
            vals::Tcrcini::AllOnes
        } else {
            vals::Tcrcini::AllZeros
        });
        w.set_rcrcini(if ones {
            vals::Rcrcini::AllOnes
        } else {
            vals::Rcrcini::AllZeros
        });
    });
}

#[cfg(any(spi_v4, spi_v5, spi_v6))]
fn read_crc_init(regs: Regs) -> CrcInit {
    if regs.cr1().read().tcrcini() == vals::Tcrcini::AllOnes {
        CrcInit::Ones
    } else {
        CrcInit::Zeros
    }
}

pub(crate) trait RegsExt {
    fn tx_ptr<W>(&self) -> *mut W;
    fn rx_ptr<W>(&self) -> *mut W;
}

impl RegsExt for Regs {
    fn tx_ptr<W>(&self) -> *mut W {
        #[cfg(any(spi_v1, spi_v2))]
        let dr = self.dr();
        #[cfg(spi_v3)]
        let dr = self.dr16();
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let dr = self.txdr32();
        dr.as_ptr() as *mut W
    }

    fn rx_ptr<W>(&self) -> *mut W {
        #[cfg(any(spi_v1, spi_v2))]
        let dr = self.dr();
        #[cfg(spi_v3)]
        let dr = self.dr16();
        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let dr = self.rxdr32();
        dr.as_ptr() as *mut W
    }
}

fn check_error_flags(sr: regs::Sr, ovr: bool) -> Result<(), Error> {
    if sr.ovr() && ovr {
        return Err(Error::Overrun);
    }
    #[cfg(any(spi_v2, spi_v3))]
    if sr.fre() {
        return Err(Error::Framing);
    }
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    if sr.tifre() {
        return Err(Error::Framing);
    }
    if sr.modf() {
        return Err(Error::ModeFault);
    }
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    if sr.crcerr() {
        return Err(Error::Crc);
    }
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    if sr.crce() {
        return Err(Error::Crc);
    }

    Ok(())
}

fn check_tx_ready(regs: Regs, ovr: bool) -> Result<bool, Error> {
    let sr = regs.sr().read();

    check_error_flags(sr, ovr)?;

    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    if sr.txe() {
        return Ok(true);
    }
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    if sr.txp() {
        return Ok(true);
    }

    Ok(false)
}

fn spin_until_tx_ready(regs: Regs, ovr: bool) -> Result<(), Error> {
    loop {
        if check_tx_ready(regs, ovr)? {
            return Ok(());
        }
    }
}

fn check_rx_ready(regs: Regs) -> Result<bool, Error> {
    let sr = regs.sr().read();

    check_error_flags(sr, true)?;

    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    if sr.rxne() {
        return Ok(true);
    }
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    if sr.rxp() {
        return Ok(true);
    }

    Ok(false)
}

#[cfg(any(spi_v1, spi_v2))]
fn spin_until_rx_ready(regs: Regs) -> Result<(), Error> {
    loop {
        if check_rx_ready(regs)? {
            return Ok(());
        }
    }
}

pub(crate) fn flush_rx_fifo(regs: Regs) {
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    while regs.sr().read().rxne() {
        #[cfg(not(spi_v3))]
        let _ = regs.dr().read();
        #[cfg(spi_v3)]
        let _ = regs.dr16().read();
    }
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    while regs.sr().read().rxp() {
        let _ = regs.rxdr32().read();
    }
}

pub(crate) fn set_txdmaen(regs: Regs, val: bool) {
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    regs.cr2().modify(|reg| {
        reg.set_txdmaen(val);
    });
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    regs.cfg1().modify(|reg| {
        reg.set_txdmaen(val);
    });
}

pub(crate) fn set_rxdmaen(regs: Regs, val: bool) {
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    regs.cr2().modify(|reg| {
        reg.set_rxdmaen(val);
    });
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    regs.cfg1().modify(|reg| {
        reg.set_rxdmaen(val);
    });
}

/// Ends a slave DMA transfer whose buffers are exhausted. Unlike [`finish_dma`] this doesn't wait
/// for TXC or BSY: the master owns the clock, so they clear only if it keeps clocking.
fn finish_slave_dma(regs: Regs) {
    set_txdmaen(regs, false);
    set_rxdmaen(regs, false);
}

fn finish_dma(regs: Regs) {
    #[cfg(spi_v3)]
    while regs.sr().read().ftlvl().to_bits() > 0 {}

    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    {
        if regs.cr2().read().tsize() == 0 {
            while !regs.sr().read().txc() {}
        } else {
            while !regs.sr().read().eot() {}
        }
    }
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    while regs.sr().read().bsy() {}

    // The peripheral automatically disables the DMA stream on completion without error,
    // but it does not clear the RXDMAEN/TXDMAEN flag in CR2.
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    regs.cr2().modify(|reg| {
        reg.set_txdmaen(false);
        reg.set_rxdmaen(false);
    });
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    regs.cfg1().modify(|reg| {
        reg.set_txdmaen(false);
        reg.set_rxdmaen(false);
    });
}

#[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
/// Abort an in-progress DMA transfer and disable SPI to leave hardware in a safe state.
fn abort_dma(regs: Regs) {
    // Disable DMA requests first so the peripheral stops requesting DMA.
    #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
    regs.cr2().modify(|reg| {
        reg.set_txdmaen(false);
        reg.set_rxdmaen(false);
    });
    #[cfg(any(spi_v4, spi_v5, spi_v6))]
    regs.cfg1().modify(|reg| {
        reg.set_txdmaen(false);
        reg.set_rxdmaen(false);
    });

    // Disable SPI to abort any ongoing transfer.
    regs.cr1().modify(|w| {
        w.set_spe(false);
    });

    // Flush any stale data in RX FIFO.
    flush_rx_fifo(regs);
}

#[inline]
fn transfer_words<W: Word>(regs: Regs, read: *mut [W], write: *const [W]) -> Result<(), Error> {
    unsafe {
        let ndt = read.len().max(write.len());
        let mut read = read.as_mut().unwrap().iter_mut();
        let mut write = write.as_ref().unwrap().iter();

        let mut w = 0usize;
        let mut r = 0usize;

        if ndt == 0 {
            return Ok(());
        }

        spin_until_tx_ready(regs, true)?;

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        while w < ndt && check_tx_ready(regs, true)? {
            if let Some(word_out) = write.next() {
                ptr::write_volatile(regs.tx_ptr(), *word_out);
            } else {
                ptr::write_volatile(regs.tx_ptr(), W::default());
            }

            w += 1;
        }

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        regs.cr1().modify(|reg| reg.set_cstart(true));

        #[cfg(any(spi_v1, spi_v2))]
        let fifo_size = 1;

        #[cfg(spi_v3)]
        let fifo_size = 4 / size_of::<W>();

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        let fifo_size = w;

        while w < ndt || r < ndt {
            if w < ndt && (w - r) < fifo_size && check_tx_ready(regs, true)? {
                if let Some(word_out) = write.next() {
                    ptr::write_volatile(regs.tx_ptr(), *word_out);
                } else {
                    ptr::write_volatile(regs.tx_ptr(), W::default());
                }

                w += 1;
            }

            if r < ndt && r < w && check_rx_ready(regs)? {
                if let Some(word_in) = read.next() {
                    *word_in = ptr::read_volatile(regs.rx_ptr());
                } else {
                    ptr::read_volatile::<W>(regs.rx_ptr());
                }

                r += 1;
            }
        }

        Ok(())
    }
}

#[cfg(any(spi_v1, spi_v2))]
fn transfer_word<W: Word>(regs: Regs, tx_word: W) -> Result<W, Error> {
    spin_until_tx_ready(regs, true)?;

    unsafe {
        ptr::write_volatile(regs.tx_ptr(), tx_word);

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        regs.cr1().modify(|reg| reg.set_cstart(true));
    }

    spin_until_rx_ready(regs)?;

    let rx_word = unsafe { ptr::read_volatile(regs.rx_ptr()) };
    Ok(rx_word)
}

#[cfg(any(spi_v3, spi_v4, spi_v5, spi_v6))]
fn write_word<W: Word>(regs: Regs, tx_word: W) -> Result<(), Error> {
    // for write, we intentionally ignore the rx fifo, which will cause
    // overrun errors that we have to ignore.
    spin_until_tx_ready(regs, false)?;

    unsafe {
        ptr::write_volatile(regs.tx_ptr(), tx_word);

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        regs.cr1().modify(|reg| reg.set_cstart(true));
    }
    Ok(())
}

// Note: It is not possible to impl these traits generically in embedded-hal 0.2 due to a conflict with
// some marker traits. For details, see https://github.com/rust-embedded/embedded-hal/pull/289
macro_rules! impl_blocking {
    ($w:ident) => {
        impl<'d, M: PeriMode, CM: CommunicationMode> embedded_hal_02::blocking::spi::Write<$w> for Spi<'d, M, CM> {
            type Error = Error;

            fn write(&mut self, words: &[$w]) -> Result<(), Self::Error> {
                self.blocking_write(words)
            }
        }

        impl<'d, M: PeriMode, CM: CommunicationMode> embedded_hal_02::blocking::spi::Transfer<$w> for Spi<'d, M, CM> {
            type Error = Error;

            fn transfer<'w>(&mut self, words: &'w mut [$w]) -> Result<&'w [$w], Self::Error> {
                self.blocking_transfer_in_place(words)?;
                Ok(words)
            }
        }
    };
}

impl_blocking!(u8);
impl_blocking!(u16);

impl<'d, M: PeriMode, CM: CommunicationMode> embedded_hal_1::spi::ErrorType for Spi<'d, M, CM> {
    type Error = Error;
}

impl<'d, W: Word, M: PeriMode> embedded_hal_1::spi::SpiBus<W> for Spi<'d, M, Master> {
    fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn read(&mut self, words: &mut [W]) -> Result<(), Self::Error> {
        self.blocking_read(words)
    }

    fn write(&mut self, words: &[W]) -> Result<(), Self::Error> {
        self.blocking_write(words)
    }

    fn transfer(&mut self, read: &mut [W], write: &[W]) -> Result<(), Self::Error> {
        self.blocking_transfer(read, write)
    }

    fn transfer_in_place(&mut self, words: &mut [W]) -> Result<(), Self::Error> {
        self.blocking_transfer_in_place(words)
    }
}

impl embedded_hal_1::spi::Error for Error {
    fn kind(&self) -> embedded_hal_1::spi::ErrorKind {
        match *self {
            Self::Framing => embedded_hal_1::spi::ErrorKind::FrameFormat,
            Self::Crc => embedded_hal_1::spi::ErrorKind::Other,
            Self::ModeFault => embedded_hal_1::spi::ErrorKind::ModeFault,
            Self::Overrun => embedded_hal_1::spi::ErrorKind::Overrun,
        }
    }
}

impl<'d, W: Word> embedded_hal_async::spi::SpiBus<W> for Spi<'d, Async, Master> {
    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn write(&mut self, words: &[W]) -> Result<(), Self::Error> {
        self.write(words).await
    }

    async fn read(&mut self, words: &mut [W]) -> Result<(), Self::Error> {
        self.read(words).await
    }

    async fn transfer(&mut self, read: &mut [W], write: &[W]) -> Result<(), Self::Error> {
        self.transfer(read, write).await
    }

    async fn transfer_in_place(&mut self, words: &mut [W]) -> Result<(), Self::Error> {
        self.transfer_in_place(words).await
    }
}

pub(crate) trait SealedWord {
    const CONFIG: word_impl::Config;
}

/// Word sizes usable for SPI.
#[allow(private_bounds)]
pub trait Word: word::Word + SealedWord + Default {}

macro_rules! impl_word {
    ($T:ty, $config:expr) => {
        impl SealedWord for $T {
            const CONFIG: Config = $config;
        }
        impl Word for $T {}
    };
}

#[cfg(any(spi_v1, spi_v2))]
mod word_impl {
    use super::*;

    pub type Config = vals::Dff;

    impl_word!(u8, vals::Dff::Bits8);
    impl_word!(u16, vals::Dff::Bits16);
}

#[cfg(spi_v3)]
mod word_impl {
    use super::*;

    pub type Config = (vals::Ds, vals::Frxth);

    impl_word!(word::U4, (vals::Ds::Bits4, vals::Frxth::Quarter));
    impl_word!(word::U5, (vals::Ds::Bits5, vals::Frxth::Quarter));
    impl_word!(word::U6, (vals::Ds::Bits6, vals::Frxth::Quarter));
    impl_word!(word::U7, (vals::Ds::Bits7, vals::Frxth::Quarter));
    impl_word!(u8, (vals::Ds::Bits8, vals::Frxth::Quarter));
    impl_word!(word::U9, (vals::Ds::Bits9, vals::Frxth::Half));
    impl_word!(word::U10, (vals::Ds::Bits10, vals::Frxth::Half));
    impl_word!(word::U11, (vals::Ds::Bits11, vals::Frxth::Half));
    impl_word!(word::U12, (vals::Ds::Bits12, vals::Frxth::Half));
    impl_word!(word::U13, (vals::Ds::Bits13, vals::Frxth::Half));
    impl_word!(word::U14, (vals::Ds::Bits14, vals::Frxth::Half));
    impl_word!(word::U15, (vals::Ds::Bits15, vals::Frxth::Half));
    impl_word!(u16, (vals::Ds::Bits16, vals::Frxth::Half));
}

#[cfg(any(spi_v4, spi_v5, spi_v6))]
mod word_impl {
    use super::*;

    pub type Config = u8;

    impl_word!(word::U4, 4 - 1);
    impl_word!(word::U5, 5 - 1);
    impl_word!(word::U6, 6 - 1);
    impl_word!(word::U7, 7 - 1);
    impl_word!(u8, 8 - 1);
    impl_word!(word::U9, 9 - 1);
    impl_word!(word::U10, 10 - 1);
    impl_word!(word::U11, 11 - 1);
    impl_word!(word::U12, 12 - 1);
    impl_word!(word::U13, 13 - 1);
    impl_word!(word::U14, 14 - 1);
    impl_word!(word::U15, 15 - 1);
    impl_word!(u16, 16 - 1);
    impl_word!(word::U17, 17 - 1);
    impl_word!(word::U18, 18 - 1);
    impl_word!(word::U19, 19 - 1);
    impl_word!(word::U20, 20 - 1);
    impl_word!(word::U21, 21 - 1);
    impl_word!(word::U22, 22 - 1);
    impl_word!(word::U23, 23 - 1);
    impl_word!(word::U24, 24 - 1);
    impl_word!(word::U25, 25 - 1);
    impl_word!(word::U26, 26 - 1);
    impl_word!(word::U27, 27 - 1);
    impl_word!(word::U28, 28 - 1);
    impl_word!(word::U29, 29 - 1);
    impl_word!(word::U30, 30 - 1);
    impl_word!(word::U31, 31 - 1);
    impl_word!(u32, 32 - 1);
}

struct State {
    #[cfg(all(any(spi_v4, spi_v5, spi_v6), any(gpdma, lpdma)))]
    triggered: triggered::State,
}

impl State {
    #[allow(unused)]
    const fn new() -> Self {
        Self {
            #[cfg(all(any(spi_v4, spi_v5, spi_v6), any(gpdma, lpdma)))]
            triggered: triggered::State::new(),
        }
    }
}

peri_trait!();

pin_trait!(SdExtPin, Instance);
pin_trait!(SckPin, Instance, @A);
pin_trait!(MosiPin, Instance, @A);
pin_trait!(MisoPin, Instance, @A);
pin_trait!(CsPin, Instance, @A);
pin_trait!(MckPin, Instance, @A);
pin_trait!(CkPin, Instance, @A);
pin_trait!(WsPin, Instance, @A);
pin_trait!(I2sSdPin, Instance, @A);
dma_trait!(RxDma, Instance);
dma_trait!(TxDma, Instance);
dma_trait!(RxDmaExt, Instance);

foreach_peripheral!(
    (spi, $inst:ident) => {
        peri_trait_impl!($inst);
    };
);

impl<'d, M: PeriMode, CM: CommunicationMode> SetConfig for Spi<'d, M, CM> {
    type Config = Config;
    type ConfigError = ConfigError;
    fn set_config(&mut self, config: &Self::Config) -> Result<(), Self::ConfigError> {
        self.set_config(config)
    }
}
