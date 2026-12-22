//! Serial Peripheral Interface
use core::marker::PhantomData;

use embassy_embedded_hal::SetConfig;
use embassy_futures::join::join;
use embassy_hal_internal::{Peri, PeripheralType};
pub use embedded_hal_02::spi::{Phase, Polarity};

use crate::dma::{Channel, ChannelInstance};
use crate::gpio::{Flex, Pin as GpioPin};
use crate::mode::{Async, Blocking, Mode};
use crate::time::Hertz;
use crate::{RegExt, dma, interrupt, mode, pac, peripherals};

/// SPI errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    // No errors for now
}

/// SPI config error.
#[derive(Debug, Eq, PartialEq, Copy, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum ConfigError {
    /// The requested frequency is too low to be represented by the hardware.
    FrequencyTooLow,
    /// The requested frequency is too high to be represented by the hardware.
    FrequencyTooHigh,
}

impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::FrequencyTooLow => write!(f, "frequency too low"),
            Self::FrequencyTooHigh => write!(f, "frequency too high"),
        }
    }
}

impl core::error::Error for ConfigError {}

/// SPI configuration.
#[non_exhaustive]
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct Config {
    /// Frequency.
    pub frequency: Hertz,
    /// Phase.
    pub phase: Phase,
    /// Polarity.
    pub polarity: Polarity,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            frequency: Hertz(1_000_000),
            phase: Phase::CaptureOnFirstTransition,
            polarity: Polarity::IdleLow,
        }
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for Config {
    fn format(&self, f: defmt::Formatter) {
        let phase = match self.phase {
            Phase::CaptureOnFirstTransition => {
                defmt::intern!("CaptureOnFirstTransition")
            }
            Phase::CaptureOnSecondTransition => {
                defmt::intern!("CaptureOnSecondTransition")
            }
        };

        let polarity = match self.polarity {
            Polarity::IdleLow => defmt::intern!("IdleLow"),
            Polarity::IdleHigh => defmt::intern!("IdleHigh"),
        };

        defmt::write!(
            f,
            "Config {{ frequency: {=u32}, phase: {=istr}, polarity: {=istr} }}",
            self.frequency.0,
            phase,
            polarity,
        );
    }
}

/// SPI driver.
pub struct Spi<'d, M: Mode> {
    info: &'static Info,
    tx_dma: M::IfAsync<Channel<'d, mode::Async>>,
    rx_dma: M::IfAsync<Option<Channel<'d, mode::Async>>>,
    _pins: [Option<Flex<'d>>; 4],
    phantom: PhantomData<M>,
}

fn div_roundup(a: u32, b: u32) -> u32 {
    a.div_ceil(b)
}

fn calc_prescs(freq: Hertz) -> Result<(u8, u8), ConfigError> {
    let clk_peri = crate::clocks::clk_peri_freq();

    if freq.0 == 0 {
        return Err(ConfigError::FrequencyTooLow);
    }

    // final SPI frequency: spi_freq = clk_peri / presc / postdiv
    // presc must be in 2..=254, and must be even
    // postdiv must be in 1..=256

    // divide extra by 2, so we get rid of the "presc must be even" requirement
    let ratio = div_roundup(clk_peri, freq.0 * 2);
    if ratio > 127 * 256 {
        return Err(ConfigError::FrequencyTooLow);
    }
    if ratio == 0 {
        return Err(ConfigError::FrequencyTooHigh);
    }

    let presc = div_roundup(ratio, 256);
    let postdiv = if presc == 1 { ratio } else { div_roundup(ratio, presc) };

    Ok(((presc * 2) as u8, (postdiv - 1) as u8))
}

pub(crate) fn configure_pin_opt<M: Mode>(pin: Option<&mut Flex<'_, M>>, output: bool) {
    if let Some(pin) = pin {
        pin.write_pad(|w| {
            #[cfg(feature = "_rp235x")]
            w.set_iso(false);
            w.set_schmitt(true);
            w.set_slewfast(false);
            w.set_ie(true);
            w.set_od(!output);
            w.set_pue(false);
            w.set_pde(false);
        });
        pin.set_function(1);
    }
}

impl<'d, M: Mode> Spi<'d, M> {
    #[allow(clippy::too_many_arguments)]
    fn new_inner<T: Instance>(
        _spi: Peri<'d, T>,
        mut clk: Option<Flex<'d>>,
        mut mosi: Option<Flex<'d>>,
        mut miso: Option<Flex<'d>>,
        mut cs: Option<Flex<'d>>,
        tx_dma: M::IfAsync<Channel<'d, mode::Async>>,
        rx_dma: M::IfAsync<Option<Channel<'d, mode::Async>>>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let p = T::info().regs;

        // Disable (to ensure setting of spi master)
        p.cr1().modify(|w| w.set_sse(false));

        // Clear the FIFO's.
        (T::info().reset_fn)();

        Self::apply_config(T::info(), &config)?;

        // Always enable DREQ signals -- harmless if DMA is not listening
        p.dmacr().write(|reg| {
            reg.set_rxdmae(true);
            reg.set_txdmae(true);
        });

        configure_pin_opt(clk.as_mut(), true);
        configure_pin_opt(mosi.as_mut(), true);
        configure_pin_opt(miso.as_mut(), false);
        configure_pin_opt(cs.as_mut(), true);

        // finally, enable.
        p.cr1().write(|w| w.set_sse(true));

        Ok(Self {
            info: T::info(),
            tx_dma,
            rx_dma,
            _pins: [clk, mosi, miso, cs],
            phantom: PhantomData,
        })
    }

    /// Private function to apply SPI configuration (phase, polarity, frequency) settings.
    ///
    /// Driver should be disabled before making changes and re-enabled after the modifications
    /// are applied.
    fn apply_config(info: &Info, config: &Config) -> Result<(), ConfigError> {
        let p = info.regs;
        let (presc, postdiv) = calc_prescs(config.frequency)?;

        p.cpsr().write(|w| w.set_cpsdvsr(presc));
        p.cr0().write(|w| {
            w.set_dss(0b0111); // 8bit
            w.set_spo(config.polarity == Polarity::IdleHigh);
            w.set_sph(config.phase == Phase::CaptureOnSecondTransition);
            w.set_scr(postdiv);
        });
        p.cr1().modify(|w| w.set_ms(false));
        Ok(())
    }

    /// Write data to SPI blocking execution until done.
    pub fn blocking_write(&mut self, data: &[u8]) -> Result<(), Error> {
        let p = self.info.regs;
        for &b in data {
            while !p.sr().read().tnf() {}
            p.dr().write(|w| w.set_data(b as _));
            while !p.sr().read().rne() {}
            let _ = p.dr().read();
        }
        self.blocking_flush()?;
        Ok(())
    }

    /// Transfer data in place to SPI blocking execution until done.
    pub fn blocking_transfer_in_place(&mut self, data: &mut [u8]) -> Result<(), Error> {
        let p = self.info.regs;
        for b in data {
            while !p.sr().read().tnf() {}
            p.dr().write(|w| w.set_data(*b as _));
            while !p.sr().read().rne() {}
            *b = p.dr().read().data() as u8;
        }
        self.blocking_flush()?;
        Ok(())
    }

    /// Read data from SPI blocking execution until done.
    pub fn blocking_read(&mut self, data: &mut [u8]) -> Result<(), Error> {
        let p = self.info.regs;
        for b in data {
            while !p.sr().read().tnf() {}
            p.dr().write(|w| w.set_data(0));
            while !p.sr().read().rne() {}
            *b = p.dr().read().data() as u8;
        }
        self.blocking_flush()?;
        Ok(())
    }

    /// Transfer data to SPI blocking execution until done.
    pub fn blocking_transfer(&mut self, read: &mut [u8], write: &[u8]) -> Result<(), Error> {
        let p = self.info.regs;
        let len = read.len().max(write.len());
        for i in 0..len {
            let wb = write.get(i).copied().unwrap_or(0);
            while !p.sr().read().tnf() {}
            p.dr().write(|w| w.set_data(wb as _));
            while !p.sr().read().rne() {}
            let rb = p.dr().read().data() as u8;
            if let Some(r) = read.get_mut(i) {
                *r = rb;
            }
        }
        self.blocking_flush()?;
        Ok(())
    }

    /// Block execution until SPI is done.
    pub fn blocking_flush(&mut self) -> Result<(), Error> {
        let p = self.info.regs;
        while p.sr().read().bsy() {}
        Ok(())
    }

    /// Set SPI frequency.
    pub fn set_frequency(&mut self, freq: Hertz) -> Result<(), ConfigError> {
        let (presc, postdiv) = calc_prescs(freq)?;
        let p = self.info.regs;
        // disable
        p.cr1().write(|w| w.set_sse(false));

        // change stuff
        p.cpsr().write(|w| w.set_cpsdvsr(presc));
        p.cr0().modify(|w| {
            w.set_scr(postdiv);
        });

        // enable
        p.cr1().write(|w| w.set_sse(true));
        Ok(())
    }

    /// Set SPI config.
    pub fn set_config(&mut self, config: &Config) -> Result<(), ConfigError> {
        let p = self.info.regs;

        // disable
        p.cr1().write(|w| w.set_sse(false));

        // change stuff
        let res = Self::apply_config(self.info, config);

        // enable
        p.cr1().write(|w| w.set_sse(true));
        res
    }
}

impl<'d> Spi<'d, Blocking> {
    /// Create an SPI driver in blocking mode.
    pub fn new_blocking<T: Instance>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        miso: Peri<'d, impl MisoPin<T> + 'd>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            spi,
            Some(Flex::new_unconfigured(clk)),
            Some(Flex::new_unconfigured(mosi)),
            Some(Flex::new_unconfigured(miso)),
            None,
            (),
            (),
            config,
        )
    }

    /// Create an SPI driver in blocking mode supporting writes only.
    pub fn new_blocking_txonly<T: Instance>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            spi,
            Some(Flex::new_unconfigured(clk)),
            Some(Flex::new_unconfigured(mosi)),
            None,
            None,
            (),
            (),
            config,
        )
    }

    /// Create an SPI driver in blocking mode supporting writes only, without SCK pin.
    pub fn new_blocking_txonly_nosck<T: Instance>(
        spi: Peri<'d, T>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            spi,
            None,
            Some(Flex::new_unconfigured(mosi)),
            None,
            None,
            (),
            (),
            config,
        )
    }

    /// Create an SPI driver in blocking mode supporting reads only.
    pub fn new_blocking_rxonly<T: Instance>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        miso: Peri<'d, impl MisoPin<T> + 'd>,
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            spi,
            Some(Flex::new_unconfigured(clk)),
            None,
            Some(Flex::new_unconfigured(miso)),
            None,
            (),
            (),
            config,
        )
    }
}

impl<'d> Spi<'d, Async> {
    /// Create an SPI driver in async mode supporting DMA operations.
    #[allow(clippy::too_many_arguments)]
    pub fn new<T: Instance, TxDma: ChannelInstance, RxDma: ChannelInstance>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        miso: Peri<'d, impl MisoPin<T> + 'd>,
        tx_dma: Peri<'d, TxDma>,
        rx_dma: Peri<'d, RxDma>,
        irq: impl interrupt::typelevel::Binding<TxDma::Interrupt, dma::InterruptHandler<TxDma>>
        + interrupt::typelevel::Binding<RxDma::Interrupt, dma::InterruptHandler<RxDma>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let tx_dma_ch = dma::Channel::new(tx_dma, irq);
        let rx_dma_ch = dma::Channel::new(rx_dma, irq);
        Self::new_inner(
            spi,
            Some(Flex::new_unconfigured(clk)),
            Some(Flex::new_unconfigured(mosi)),
            Some(Flex::new_unconfigured(miso)),
            None,
            tx_dma_ch,
            Some(rx_dma_ch),
            config,
        )
    }

    /// Create an SPI driver in async mode supporting DMA write operations only.
    pub fn new_txonly<T: Instance, TxDma: ChannelInstance>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        tx_dma: Peri<'d, TxDma>,
        irq: impl interrupt::typelevel::Binding<TxDma::Interrupt, dma::InterruptHandler<TxDma>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let tx_dma_ch = dma::Channel::new(tx_dma, irq);
        Self::new_inner(
            spi,
            Some(Flex::new_unconfigured(clk)),
            Some(Flex::new_unconfigured(mosi)),
            None,
            None,
            tx_dma_ch,
            None,
            config,
        )
    }

    /// Create an SPI driver in async mode supporting DMA write operations only,
    /// without SCK pin.
    pub fn new_txonly_nosck<T: Instance, TxDma: ChannelInstance>(
        spi: Peri<'d, T>,
        mosi: Peri<'d, impl MosiPin<T> + 'd>,
        tx_dma: Peri<'d, TxDma>,
        irq: impl interrupt::typelevel::Binding<TxDma::Interrupt, dma::InterruptHandler<TxDma>> + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let tx_dma_ch = dma::Channel::new(tx_dma, irq);
        Self::new_inner(
            spi,
            None,
            Some(Flex::new_unconfigured(mosi)),
            None,
            None,
            tx_dma_ch,
            None,
            config,
        )
    }

    /// Create an SPI driver in async mode supporting DMA read operations only.
    pub fn new_rxonly<T: Instance, TxDma: ChannelInstance, RxDma: ChannelInstance>(
        spi: Peri<'d, T>,
        clk: Peri<'d, impl ClkPin<T> + 'd>,
        miso: Peri<'d, impl MisoPin<T> + 'd>,
        tx_dma: Peri<'d, TxDma>,
        rx_dma: Peri<'d, RxDma>,
        irq: impl interrupt::typelevel::Binding<TxDma::Interrupt, dma::InterruptHandler<TxDma>>
        + interrupt::typelevel::Binding<RxDma::Interrupt, dma::InterruptHandler<RxDma>>
        + 'd,
        config: Config,
    ) -> Result<Self, ConfigError> {
        let tx_dma_ch = dma::Channel::new(tx_dma, irq);
        let rx_dma_ch = dma::Channel::new(rx_dma, irq);
        Self::new_inner(
            spi,
            Some(Flex::new_unconfigured(clk)),
            None,
            Some(Flex::new_unconfigured(miso)),
            None,
            tx_dma_ch,
            Some(rx_dma_ch),
            config,
        )
    }

    /// Write data to SPI using DMA.
    pub async fn write(&mut self, buffer: &[u8]) -> Result<(), Error> {
        let tx_transfer = unsafe {
            // If we don't assign future to a variable, the data register pointer
            // is held across an await and makes the future non-Send.
            self.tx_dma
                .write(buffer, self.info.regs.dr().as_ptr() as *mut _, self.info.tx_dreq, false)
        };
        tx_transfer.await;

        let p = self.info.regs;
        while p.sr().read().bsy() {}

        // clear RX FIFO contents to prevent stale reads
        while p.sr().read().rne() {
            let _: u16 = p.dr().read().data();
        }
        // clear RX overrun interrupt
        p.icr().write(|w| w.set_roric(true));

        Ok(())
    }

    /// Read data from SPI using DMA.
    pub async fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        // Start RX first. Transfer starts when TX starts, if RX
        // is not started yet we might lose bytes.
        let rx_transfer = unsafe {
            // If we don't assign future to a variable, the data register pointer
            // is held across an await and makes the future non-Send.
            self.rx_dma.as_mut().unwrap().read(
                self.info.regs.dr().as_ptr() as *const _,
                buffer,
                self.info.rx_dreq,
                false,
            )
        };

        let tx_transfer = unsafe {
            // If we don't assign future to a variable, the data register pointer
            // is held across an await and makes the future non-Send.
            self.tx_dma
                .write_zeros(buffer.len(), self.info.regs.dr().as_ptr() as *mut u8, self.info.tx_dreq)
        };
        join(tx_transfer, rx_transfer).await;
        Ok(())
    }

    /// Transfer data to SPI using DMA.
    pub async fn transfer(&mut self, rx_buffer: &mut [u8], tx_buffer: &[u8]) -> Result<(), Error> {
        self.transfer_inner(rx_buffer, tx_buffer).await
    }

    /// Transfer data in place to SPI using DMA.
    pub async fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), Error> {
        self.transfer_inner(words, words).await
    }

    async fn transfer_inner(&mut self, rx: *mut [u8], tx: *const [u8]) -> Result<(), Error> {
        // Start RX first. Transfer starts when TX starts, if RX
        // is not started yet we might lose bytes.
        let rx_transfer = unsafe {
            // If we don't assign future to a variable, the data register pointer
            // is held across an await and makes the future non-Send.
            self.rx_dma
                .as_mut()
                .unwrap()
                .read(self.info.regs.dr().as_ptr() as *const _, rx, self.info.rx_dreq, false)
        };

        let tx_ch = &mut self.tx_dma;
        // If we don't assign future to a variable, the data register pointer
        // is held across an await and makes the future non-Send.
        let tx_transfer = async {
            let p = self.info.regs;
            unsafe {
                tx_ch
                    .write(tx, p.dr().as_ptr() as *mut _, self.info.tx_dreq, false)
                    .await;

                if rx.len() > tx.len() {
                    let write_bytes_len = rx.len() - tx.len();
                    // write dummy data
                    // this will disable incrementation of the buffers
                    tx_ch
                        .write_zeros(write_bytes_len, p.dr().as_ptr() as *mut u8, self.info.tx_dreq)
                        .await
                }
            }
        };
        join(tx_transfer, rx_transfer).await;

        // if tx > rx we should clear any overflow of the FIFO SPI buffer
        if tx.len() > rx.len() {
            let p = self.info.regs;
            while p.sr().read().bsy() {}

            // clear RX FIFO contents to prevent stale reads
            while p.sr().read().rne() {
                let _: u16 = p.dr().read().data();
            }
            // clear RX overrun interrupt
            p.icr().write(|w| w.set_roric(true));
        }

        Ok(())
    }
}

impl<M: Mode> Drop for Spi<'_, M> {
    fn drop(&mut self) {
        self.info.regs.dmacr().write(|w| {
            w.set_rxdmae(false);
            w.set_txdmae(false);
        });
        self.info.regs.cr1().modify(|w| w.set_sse(false));
    }
}

pub(crate) struct Info {
    pub(crate) regs: pac::spi::Spi,
    pub(crate) reset_fn: fn(),
    pub(crate) tx_dreq: pac::dma::vals::TreqSel,
    pub(crate) rx_dreq: pac::dma::vals::TreqSel,
}

pub(crate) trait SealedInstance {
    fn info() -> &'static Info;
}

/// SPI instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType {}

macro_rules! impl_instance {
    ($inst:ident, $name:ident, $reset:ident, $tx_dreq:expr, $rx_dreq:expr) => {
        impl SealedInstance for peripherals::$inst {
            fn info() -> &'static Info {
                static INFO: Info = Info {
                    regs: pac::$inst,
                    reset_fn: || {
                        pac::RESETS.reset().write_set(|w| w.$reset(true));
                        pac::RESETS.reset().write_clear(|w| w.$reset(true));
                        while !pac::RESETS.reset_done().read().$name() {}
                    },
                    tx_dreq: $tx_dreq,
                    rx_dreq: $rx_dreq,
                };
                &INFO
            }
        }
        impl Instance for peripherals::$inst {}
    };
}

impl_instance!(
    SPI0,
    spi0,
    set_spi0,
    pac::dma::vals::TreqSel::Spi0Tx,
    pac::dma::vals::TreqSel::Spi0Rx
);
impl_instance!(
    SPI1,
    spi1,
    set_spi1,
    pac::dma::vals::TreqSel::Spi1Tx,
    pac::dma::vals::TreqSel::Spi1Rx
);

/// CLK pin.
pub trait ClkPin<T: Instance>: GpioPin {}
/// CS pin.
pub trait CsPin<T: Instance>: GpioPin {}
/// TX pin.
pub trait TxPin<T: Instance>: GpioPin {}
/// RX pin.
pub trait RxPin<T: Instance>: GpioPin {}

/// MOSI pin.
pub trait MosiPin<T: Instance>: GpioPin {}
/// MISO pin.
pub trait MisoPin<T: Instance>: GpioPin {}

impl<T, I: Instance> MosiPin<I> for T where T: TxPin<I> {}
impl<T, I: Instance> MisoPin<I> for T where T: RxPin<I> {}

macro_rules! impl_pin {
    ($pin:ident, $instance:ident, $function:ident) => {
        impl $function<peripherals::$instance> for peripherals::$pin {}
    };
}

impl_pin!(PIN_0, SPI0, RxPin);
impl_pin!(PIN_1, SPI0, CsPin);
impl_pin!(PIN_2, SPI0, ClkPin);
impl_pin!(PIN_3, SPI0, TxPin);
impl_pin!(PIN_4, SPI0, RxPin);
impl_pin!(PIN_5, SPI0, CsPin);
impl_pin!(PIN_6, SPI0, ClkPin);
impl_pin!(PIN_7, SPI0, TxPin);
impl_pin!(PIN_8, SPI1, RxPin);
impl_pin!(PIN_9, SPI1, CsPin);
impl_pin!(PIN_10, SPI1, ClkPin);
impl_pin!(PIN_11, SPI1, TxPin);
impl_pin!(PIN_12, SPI1, RxPin);
impl_pin!(PIN_13, SPI1, CsPin);
impl_pin!(PIN_14, SPI1, ClkPin);
impl_pin!(PIN_15, SPI1, TxPin);
impl_pin!(PIN_16, SPI0, RxPin);
impl_pin!(PIN_17, SPI0, CsPin);
impl_pin!(PIN_18, SPI0, ClkPin);
impl_pin!(PIN_19, SPI0, TxPin);
impl_pin!(PIN_20, SPI0, RxPin);
impl_pin!(PIN_21, SPI0, CsPin);
impl_pin!(PIN_22, SPI0, ClkPin);
impl_pin!(PIN_23, SPI0, TxPin);
impl_pin!(PIN_24, SPI1, RxPin);
impl_pin!(PIN_25, SPI1, CsPin);
impl_pin!(PIN_26, SPI1, ClkPin);
impl_pin!(PIN_27, SPI1, TxPin);
impl_pin!(PIN_28, SPI1, RxPin);
impl_pin!(PIN_29, SPI1, CsPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_30, SPI1, ClkPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_31, SPI1, TxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_32, SPI0, RxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_33, SPI0, CsPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_34, SPI0, ClkPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_35, SPI0, TxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_36, SPI0, RxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_37, SPI0, CsPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_38, SPI0, ClkPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_39, SPI0, TxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_40, SPI1, RxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_41, SPI1, CsPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_42, SPI1, ClkPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_43, SPI1, TxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_44, SPI1, RxPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_45, SPI1, CsPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_46, SPI1, ClkPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_47, SPI1, TxPin);

// ====================

impl<'d, M: Mode> embedded_hal_02::blocking::spi::Transfer<u8> for Spi<'d, M> {
    type Error = Error;
    fn transfer<'w>(&mut self, words: &'w mut [u8]) -> Result<&'w [u8], Self::Error> {
        self.blocking_transfer_in_place(words)?;
        Ok(words)
    }
}

impl<'d, M: Mode> embedded_hal_02::blocking::spi::Write<u8> for Spi<'d, M> {
    type Error = Error;

    fn write(&mut self, words: &[u8]) -> Result<(), Self::Error> {
        self.blocking_write(words)
    }
}

impl embedded_hal_1::spi::Error for Error {
    fn kind(&self) -> embedded_hal_1::spi::ErrorKind {
        match *self {}
    }
}

impl<'d, M: Mode> embedded_hal_1::spi::ErrorType for Spi<'d, M> {
    type Error = Error;
}

impl<'d, M: Mode> embedded_hal_1::spi::SpiBus<u8> for Spi<'d, M> {
    fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn read(&mut self, words: &mut [u8]) -> Result<(), Self::Error> {
        self.blocking_transfer(words, &[])
    }

    fn write(&mut self, words: &[u8]) -> Result<(), Self::Error> {
        self.blocking_write(words)
    }

    fn transfer(&mut self, read: &mut [u8], write: &[u8]) -> Result<(), Self::Error> {
        self.blocking_transfer(read, write)
    }

    fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), Self::Error> {
        self.blocking_transfer_in_place(words)
    }
}

impl<'d> embedded_hal_async::spi::SpiBus<u8> for Spi<'d, Async> {
    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn write(&mut self, words: &[u8]) -> Result<(), Self::Error> {
        self.write(words).await
    }

    async fn read(&mut self, words: &mut [u8]) -> Result<(), Self::Error> {
        self.read(words).await
    }

    async fn transfer(&mut self, read: &mut [u8], write: &[u8]) -> Result<(), Self::Error> {
        self.transfer(read, write).await
    }

    async fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), Self::Error> {
        self.transfer_in_place(words).await
    }
}

impl<'d, M: Mode> SetConfig for Spi<'d, M> {
    type Config = Config;
    type ConfigError = ConfigError;
    fn set_config(&mut self, config: &Self::Config) -> Result<(), ConfigError> {
        self.set_config(config)
    }
}
