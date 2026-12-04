//! Inter-IC Sound (I2S)

#![macro_use]

use embassy_futures::join::join;
use stm32_metapac::spi::vals;

use crate::Peri;
use crate::dma::{ChannelAndRequest, ReadableRingBuffer, RingBufferError, TransferOptions, WritableRingBuffer};
use crate::gpio::{AfType, Flex, OutputType, Speed};
use crate::mode::Async;
use crate::pac::spi::Spi as Regs;
use crate::spi::mode::Master;
use crate::spi::{Config as SpiConfig, RegsExt as _, *};
use crate::time::Hertz;

/// I2S mode
#[derive(Copy, Clone)]
pub enum Mode {
    /// Master mode
    Master,
    /// Slave mode
    Slave,
}

/// I2S function
#[derive(Copy, Clone)]
#[allow(dead_code)]
enum Function {
    /// Transmit audio data
    Transmit,
    /// Receive audio data
    Receive,
    #[cfg(any(spi_v4, spi_v5))]
    /// Transmit and Receive audio data
    FullDuplex,
}

/// I2C standard
#[derive(Copy, Clone)]
pub enum Standard {
    /// Philips
    Philips,
    /// Most significant bit first.
    MsbFirst,
    /// Least significant bit first.
    LsbFirst,
    /// PCM with long sync.
    PcmLongSync,
    /// PCM with short sync.
    PcmShortSync,
}

/// SAI error
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// `write` called on a SAI in receive mode.
    NotATransmitter,
    /// `read` called on a SAI in transmit mode.
    NotAReceiver,
    /// Overrun
    Overrun,
}

impl From<RingBufferError> for Error {
    fn from(e: RingBufferError) -> Self {
        match e {
            RingBufferError::Overrun => Self::Overrun,
        }
    }
}

impl Standard {
    const fn i2sstd(&self) -> vals::I2sstd {
        match self {
            Standard::Philips => vals::I2sstd::Philips,
            Standard::MsbFirst => vals::I2sstd::Msb,
            Standard::LsbFirst => vals::I2sstd::Lsb,
            Standard::PcmLongSync => vals::I2sstd::Pcm,
            Standard::PcmShortSync => vals::I2sstd::Pcm,
        }
    }

    const fn pcmsync(&self) -> vals::Pcmsync {
        match self {
            Standard::PcmLongSync => vals::Pcmsync::Long,
            _ => vals::Pcmsync::Short,
        }
    }
}

/// I2S data format.
#[derive(Copy, Clone)]
pub enum Format {
    /// 16 bit data length on 16 bit wide channel
    Data16Channel16,
    /// 16 bit data length on 32 bit wide channel
    Data16Channel32,
    /// 24 bit data length on 32 bit wide channel
    Data24Channel32,
    /// 32 bit data length on 32 bit wide channel
    Data32Channel32,
}

impl Format {
    const fn datlen(&self) -> vals::Datlen {
        match self {
            Format::Data16Channel16 => vals::Datlen::Bits16,
            Format::Data16Channel32 => vals::Datlen::Bits16,
            Format::Data24Channel32 => vals::Datlen::Bits24,
            Format::Data32Channel32 => vals::Datlen::Bits32,
        }
    }

    const fn chlen(&self) -> vals::Chlen {
        match self {
            Format::Data16Channel16 => vals::Chlen::Bits16,
            Format::Data16Channel32 => vals::Chlen::Bits32,
            Format::Data24Channel32 => vals::Chlen::Bits32,
            Format::Data32Channel32 => vals::Chlen::Bits32,
        }
    }
}

/// Clock polarity
#[derive(Copy, Clone)]
pub enum ClockPolarity {
    /// Low on idle.
    IdleLow,
    /// High on idle.
    IdleHigh,
}

impl ClockPolarity {
    const fn ckpol(&self) -> vals::Ckpol {
        match self {
            ClockPolarity::IdleHigh => vals::Ckpol::IdleHigh,
            ClockPolarity::IdleLow => vals::Ckpol::IdleLow,
        }
    }
}

/// [`I2S`] configuration.
///
///  - `MS`: `Master` or `Slave`
///  - `TR`: `Transmit` or `Receive`
///  - `STD`: I2S standard, eg `Philips`
///  - `FMT`: Frame Format marker, eg `Data16Channel16`
#[non_exhaustive]
#[derive(Copy, Clone)]
pub struct Config {
    /// Frequency
    pub frequency: Hertz,
    /// GPIO Speed
    pub gpio_speed: Speed,
    /// Mode
    pub mode: Mode,
    /// Which I2S standard to use.
    pub standard: Standard,
    /// Data format.
    pub format: Format,
    /// Clock polarity.
    pub clock_polarity: ClockPolarity,
    /// True to enable master clock output from this instance.
    pub master_clock: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            frequency: Hertz::khz(48),
            gpio_speed: Speed::VeryHigh,
            mode: Mode::Master,
            standard: Standard::Philips,
            format: Format::Data16Channel16,
            clock_polarity: ClockPolarity::IdleLow,
            master_clock: true,
        }
    }
}

/// I2S driver writer. Useful for moving write functionality across tasks.
pub struct Writer<'s, 'd, W: Word>(&'s mut WritableRingBuffer<'d, W>);

impl<'s, 'd, W: Word> Writer<'s, 'd, W> {
    /// Write data to the I2S ringbuffer.
    /// This appends the data to the buffer and returns immediately. The data will be transmitted in the background.
    /// If thfre’s no space in the buffer, this waits until there is.
    pub async fn write(&mut self, data: &[W]) -> Result<(), Error> {
        self.0.write_exact(data).await?;
        Ok(())
    }

    /// Reset the ring buffer to its initial state.
    /// Can be used to recover from overrun.
    /// The ringbuffer will always auto-reset on Overrun in any case.
    ///
    /// NOTE: This only clears the DMA buffer and is not synchronized to WS/LR clock, so the order
    /// of channels may or may not be swapped after this. A full restart is required to ensure
    /// buffer contents and I2S transmissions are in sync.
    pub fn reset(&mut self) {
        self.0.clear();
    }
}

/// I2S driver reader. Useful for moving read functionality across tasks.
pub struct Reader<'s, 'd, W: Word>(&'s mut ReadableRingBuffer<'d, W>);

impl<'s, 'd, W: Word> Reader<'s, 'd, W> {
    /// Read data from the I2S ringbuffer.
    /// SAI is always receiving data in the background. This function pops already-received data from the buffer.
    /// If there’s less than data.len() data in the buffer, this waits until there is.
    pub async fn read(&mut self, data: &mut [W]) -> Result<(), Error> {
        self.0.read_exact(data).await?;
        Ok(())
    }

    /// Reset the ring buffer to its initial state.
    /// Can be used to prevent overrun.
    /// The ringbuffer will always auto-reset on Overrun in any case.
    ///
    /// After reset, the next read will automatically realign to a frame boundary,
    /// discarding any partial frame at the current DMA position.
    pub fn reset(&mut self) {
        self.0.clear();
    }
}

/// I2S driver.
pub struct I2S<'d, W: Word> {
    #[allow(dead_code)]
    mode: Mode,
    spi: Spi<'d, Async, Master>,
    #[cfg(spi_v2_i2s)]
    regs_ext: Option<Regs>,
    _txsd: Option<Flex<'d>>,
    _rxsd: Option<Flex<'d>>,
    _ws: Option<Flex<'d>>,
    _ck: Option<Flex<'d>>,
    _mck: Option<Flex<'d>>,
    tx_ring_buffer: Option<WritableRingBuffer<'d, W>>,
    rx_ring_buffer: Option<ReadableRingBuffer<'d, W>>,
}

impl<'d, W: Word> I2S<'d, W> {
    /// Create a transmitter driver.
    pub fn new_txonly<T: I2sClock, D1: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sd: Peri<'d, if_afio!(impl I2sSdPin<T, A>)>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        mck: Peri<'d, if_afio!(impl MckPin<T, A>)>,
        txdma: Peri<'d, D1>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>> + 'd,
        txdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] txdma_slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            #[cfg(spi_v2_i2s)]
            None,
            new_pin!(sd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            None,
            ws,
            ck,
            new_pin!(mck, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            new_dma!(txdma, _irq).map(|d| {
                (
                    d,
                    txdma_buf,
                    #[cfg(any(gpdma, lpdma))]
                    txdma_slot,
                )
            }),
            None,
            config,
            Function::Transmit,
        )
    }

    /// Create a transmitter driver without a master clock pin.
    pub fn new_txonly_nomck<T: I2sClock, D1: TxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sd: Peri<'d, if_afio!(impl I2sSdPin<T, A>)>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        txdma: Peri<'d, D1>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>> + 'd,
        txdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] txdma_slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            #[cfg(spi_v2_i2s)]
            None,
            new_pin!(sd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            None,
            ws,
            ck,
            None,
            new_dma!(txdma, _irq).map(|d| {
                (
                    d,
                    txdma_buf,
                    #[cfg(any(gpdma, lpdma))]
                    txdma_slot,
                )
            }),
            None,
            config,
            Function::Transmit,
        )
    }

    /// Create a receiver driver.
    pub fn new_rxonly<T: I2sClock, D1: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sd: Peri<'d, if_afio!(impl I2sSdPin<T, A>)>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        mck: Peri<'d, if_afio!(impl MckPin<T, A>)>,
        rxdma: Peri<'d, D1>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>> + 'd,
        rxdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] rxdma_slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            #[cfg(spi_v2_i2s)]
            None,
            None,
            new_pin!(sd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            ws,
            ck,
            new_pin!(mck, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            None,
            new_dma!(rxdma, _irq).map(|d| {
                (
                    d,
                    rxdma_buf,
                    #[cfg(any(gpdma, lpdma))]
                    rxdma_slot,
                )
            }),
            config,
            Function::Receive,
        )
    }

    /// Create a receiver driver without a master clock pin.
    pub fn new_rxonly_nomck<T: I2sClock, D1: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        sd: Peri<'d, if_afio!(impl I2sSdPin<T, A>)>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        rxdma: Peri<'d, D1>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>> + 'd,
        rxdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] rxdma_slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            #[cfg(spi_v2_i2s)]
            None,
            None,
            new_pin!(sd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            ws,
            ck,
            None,
            None,
            new_dma!(rxdma, _irq).map(|d| {
                (
                    d,
                    rxdma_buf,
                    #[cfg(any(gpdma, lpdma))]
                    rxdma_slot,
                )
            }),
            config,
            Function::Receive,
        )
    }

    #[cfg(spi_v2_i2s)]
    /// Create a transmitter driver.
    pub fn new_full_duplex<T: I2sSExtInstance, D1: TxDma<T>, D2: RxDmaExt<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        txsd: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        rxsd: Peri<'d, if_afio!(impl SdExtPin<T, A>)>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        mck: Peri<'d, if_afio!(impl MckPin<T, A>)>,
        txdma: Peri<'d, D1>,
        txdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] txdma_slot: &mut crate::dma::LinearTableSlot<1>,
        rxdma: Peri<'d, D2>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        rxdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] rxdma_slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            Some(T::regs_ext()),
            new_pin!(txsd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            new_pin!(rxsd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            ws,
            ck,
            new_pin!(mck, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            new_dma!(txdma, _irq).map(|d| {
                (
                    d,
                    txdma_buf,
                    #[cfg(any(gpdma, lpdma))]
                    txdma_slot,
                )
            }),
            new_dma!(rxdma, _irq).map(|d| {
                (
                    d,
                    rxdma_buf,
                    #[cfg(any(gpdma, lpdma))]
                    rxdma_slot,
                )
            }),
            config,
            Function::Transmit,
        )
    }

    #[cfg(any(spi_v4, spi_v5))]
    /// Create a full duplex driver.
    pub fn new_full_duplex<T: I2sClock, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        txsd: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        rxsd: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        mck: Peri<'d, if_afio!(impl MckPin<T, A>)>,
        txdma: Peri<'d, D1>,
        txdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] txdma_slot: &mut crate::dma::LinearTableSlot<1>,
        rxdma: Peri<'d, D2>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        rxdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] rxdma_slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(txsd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            new_pin!(rxsd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            ws,
            ck,
            new_pin!(mck, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            new_dma!(txdma, _irq).map(|d| (d, txdma_buf, txdma_slot)),
            new_dma!(rxdma, _irq).map(|d| (d, rxdma_buf, rxdma_slot)),
            config,
            Function::FullDuplex,
        )
    }

    #[cfg(any(spi_v4, spi_v5))]
    /// Create a full duplex driver without a master clock pin.
    pub fn new_full_duplex_nomck<T: I2sClock, D1: TxDma<T>, D2: RxDma<T>, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        txsd: Peri<'d, if_afio!(impl MosiPin<T, A>)>,
        rxsd: Peri<'d, if_afio!(impl MisoPin<T, A>)>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        txdma: Peri<'d, D1>,
        txdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] txdma_slot: &mut crate::dma::LinearTableSlot<1>,
        rxdma: Peri<'d, D2>,
        _irq: impl crate::interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + crate::interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        rxdma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] rxdma_slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            peri,
            new_pin!(txsd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            new_pin!(rxsd, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            ws,
            ck,
            None,
            new_dma!(txdma, _irq).map(|d| (d, txdma_buf, txdma_slot)),
            new_dma!(rxdma, _irq).map(|d| (d, rxdma_buf, rxdma_slot)),
            config,
            Function::FullDuplex,
        )
    }

    /// Start I2S driver.
    pub fn start(&mut self) {
        let regs_tx = self.regs_tx();
        let regs_rx = self.regs_rx();

        regs_tx.cr1().modify(|w| {
            w.set_spe(false);
        });

        if regs_tx != regs_rx {
            regs_rx.cr1().modify(|w| {
                w.set_spe(false);
            });
        }

        self.spi.set_word_size(W::CONFIG);
        if let Some(tx_ring_buffer) = &mut self.tx_ring_buffer {
            tx_ring_buffer.start();

            set_txdmaen(regs_tx, true);
        }
        if let Some(rx_ring_buffer) = &mut self.rx_ring_buffer {
            rx_ring_buffer.start();
            // SPIv3 clears rxfifo on SPE=0
            #[cfg(not(any(spi_v4, spi_v5, spi_v6)))]
            flush_rx_fifo(regs_rx);

            set_rxdmaen(regs_rx, true);
        }
        regs_tx.cr1().modify(|w| {
            w.set_spe(true);
        });
        if regs_tx != regs_rx {
            regs_rx.cr1().modify(|w| {
                w.set_spe(true);
            });
        }

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        regs_tx.i2scfgr().modify(|w| {
            w.set_i2se(true);
        });

        #[cfg(any(spi_v1, spi_v2, spi_v3))]
        if regs_tx != regs_rx {
            regs_rx.i2scfgr().modify(|w| {
                w.set_i2se(true);
            });
        }

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        self.spi.info.regs.cr1().modify(|w| {
            w.set_cstart(true);
        });
    }

    /// Reset the ring buffer to its initial state.
    /// Can be used to recover from overrun.
    ///
    /// After reset, the next RX read will automatically realign to a frame boundary,
    /// discarding any partial frame at the current DMA position.
    pub fn clear(&mut self) {
        if let Some(rx_ring_buffer) = &mut self.rx_ring_buffer {
            rx_ring_buffer.clear();
        }
        if let Some(tx_ring_buffer) = &mut self.tx_ring_buffer {
            tx_ring_buffer.clear();
        }
    }

    /// Stop I2S driver.
    pub async fn stop(&mut self) {
        let regs_tx = self.regs_tx();
        let regs_rx = self.regs_rx();

        let tx_f = async {
            if let Some(tx_ring_buffer) = &mut self.tx_ring_buffer {
                tx_ring_buffer.disable_circular_and_wait().await;

                set_txdmaen(regs_tx, false);
            }
        };

        let rx_f = async {
            if let Some(rx_ring_buffer) = &mut self.rx_ring_buffer {
                rx_ring_buffer.disable_circular_and_wait().await;

                set_rxdmaen(regs_rx, false);
            }
        };

        join(rx_f, tx_f).await;

        #[cfg(any(spi_v4, spi_v5, spi_v6))]
        {
            if let Mode::Master = self.mode {
                regs_tx.cr1().modify(|w| {
                    w.set_csusp(true);
                });

                while regs_tx.cr1().read().cstart() {}
            }
        }

        regs_tx.cr1().modify(|w| {
            w.set_spe(false);
        });

        if regs_tx != regs_rx {
            regs_rx.cr1().modify(|w| {
                w.set_spe(false);
            });
        }

        self.clear();
    }

    /// Split the driver into a Reader/Writer pair.
    /// Useful for splitting the reader/writer functionality across tasks or
    /// for calling the read/write methods in parallel.
    pub fn split<'s>(&'s mut self) -> Result<(Reader<'s, 'd, W>, Writer<'s, 'd, W>), Error> {
        match (&mut self.rx_ring_buffer, &mut self.tx_ring_buffer) {
            (None, _) => Err(Error::NotAReceiver),
            (_, None) => Err(Error::NotATransmitter),
            (Some(rx_ring), Some(tx_ring)) => Ok((Reader(rx_ring), Writer(tx_ring))),
        }
    }

    /// Read data from the I2S ringbuffer.
    /// SAI is always receiving data in the background. This function pops already-received data from the buffer.
    /// If there’s less than data.len() data in the buffer, this waits until there is.
    pub async fn read(&mut self, data: &mut [W]) -> Result<(), Error> {
        match &mut self.rx_ring_buffer {
            Some(ring) => Reader(ring).read(data).await,
            _ => Err(Error::NotAReceiver),
        }
    }

    /// Return the number of samples currently readable from the RX DMA ring buffer.
    ///
    /// Returns [`Error::Overrun`] if the DMA has lapped the reader, mirroring [`Self::read`].
    pub fn rx_len(&mut self) -> Result<usize, Error> {
        match &mut self.rx_ring_buffer {
            Some(ring) => Ok(ring.len()?),
            _ => Err(Error::NotAReceiver),
        }
    }

    /// Write data to the I2S ringbuffer.
    /// This appends the data to the buffer and returns immediately. The data will be transmitted in the background.
    /// If thfre’s no space in the buffer, this waits until there is.
    pub async fn write(&mut self, data: &[W]) -> Result<(), Error> {
        match &mut self.tx_ring_buffer {
            Some(ring) => Writer(ring).write(data).await,
            _ => Err(Error::NotATransmitter),
        }
    }

    /// Return the current write position in the TX DMA ring buffer.
    ///
    /// Immediately after a TX write error, this returns the DMA position recorded at ring buffer
    /// reset time — use it to compute frame-alignment padding without NDTR timing uncertainty.
    pub fn tx_write_pos(&self) -> Option<usize> {
        self.tx_ring_buffer.as_ref().map(|rb| rb.write_pos())
    }

    fn regs_tx(&self) -> Regs {
        self.spi.info.regs
    }

    fn regs_rx(&self) -> Regs {
        #[cfg(spi_v2_i2s)]
        {
            self.regs_ext.unwrap_or(self.spi.info.regs)
        }

        #[cfg(not(spi_v2_i2s))]
        {
            self.spi.info.regs
        }
    }

    fn new_inner<T: I2sClock, #[cfg(afio)] A>(
        peri: Peri<'d, T>,
        #[cfg(spi_v2_i2s)] regs_ext: Option<Regs>,
        txsd: Option<Flex<'d>>,
        rxsd: Option<Flex<'d>>,
        ws: Peri<'d, if_afio!(impl WsPin<T, A>)>,
        ck: Peri<'d, if_afio!(impl CkPin<T, A>)>,
        mck: Option<Flex<'d>>,
        #[cfg(not(any(gpdma, lpdma)))] txdma: Option<(ChannelAndRequest<'d>, &'d mut [W])>,
        #[cfg(not(any(gpdma, lpdma)))] rxdma: Option<(ChannelAndRequest<'d>, &'d mut [W])>,
        #[cfg(any(gpdma, lpdma))] txdma: Option<(
            ChannelAndRequest<'d>,
            &'d mut [W],
            &mut crate::dma::LinearTableSlot<1>,
        )>,
        #[cfg(any(gpdma, lpdma))] rxdma: Option<(
            ChannelAndRequest<'d>,
            &'d mut [W],
            &mut crate::dma::LinearTableSlot<1>,
        )>,
        config: Config,
        function: Function,
    ) -> Self {
        let spi = Spi::new_internal(peri, None, None, {
            let mut spi_config = SpiConfig::default();
            // The bit clock comes from I2SDIV and ODD below; the SPI baud rate divider is unused.
            // Request the kernel clock, which the SPI always accepts. The sample rate would be
            // rejected as too low whenever the kernel clock exceeds 256 times it.
            spi_config.frequency = T::frequency();
            spi_config
        });

        let regs = T::info().regs;

        #[cfg(any(spi_v4, spi_v5))]
        {
            regs.cr1().modify(|w| w.set_spe(false));

            reset_incompatible_bitfields::<T>();
        }

        use stm32_metapac::spi::vals::{I2scfg, Odd};

        // 1. Select the I2SDIV[7:0] bits in the SPI_I2SPR/SPI_I2SCFGR register to define the serial clock baud
        // rate to reach the proper audio sample frequency. The ODD bit in the
        // SPI_I2SPR/SPI_I2SCFGR register also has to be defined.

        // 2. Select the CKPOL bit to define the steady level for the communication clock. Set the
        // MCKOE bit in the SPI_I2SPR/SPI_I2SCFGR register if the master clock MCK needs to be provided to
        // the external DAC/ADC audio component (the I2SDIV and ODD values should be
        // computed depending on the state of the MCK output, for more details refer to
        // Section 28.4.4: Clock generator).

        // 3. Set the I2SMOD bit in SPI_I2SCFGR to activate the I2S functionalities and choose the
        // I2S standard through the I2SSTD[1:0] and PCMSYNC bits, the data length through the
        // DATLEN[1:0] bits and the number of bits per channel by configuring the CHLEN bit.
        // Select also the I2S master mode and direction (Transmitter or Receiver) through the
        // I2SCFG[1:0] bits in the SPI_I2SCFGR register.

        // 4. If needed, select all the potential interruption sources and the DMA capabilities by
        // writing the SPI_CR2 register.

        // 5. The I2SE bit in SPI_I2SCFGR register must be set.

        let clk_reg = {
            #[cfg(any(spi_v1, spi_v2, spi_v3))]
            {
                regs.i2spr()
            }
            #[cfg(any(spi_v4, spi_v5))]
            {
                regs.i2scfgr()
            }
        };

        regs.i2scfgr().modify(|w| {
            w.set_ckpol(config.clock_polarity.ckpol());

            w.set_i2smod(true);

            w.set_i2sstd(config.standard.i2sstd());
            w.set_pcmsync(config.standard.pcmsync());

            w.set_datlen(config.format.datlen());
            w.set_chlen(config.format.chlen());

            w.set_i2scfg(match (config.mode, function) {
                (Mode::Master, Function::Transmit) => I2scfg::MasterTx,
                (Mode::Master, Function::Receive) => I2scfg::MasterRx,
                #[cfg(any(spi_v4, spi_v5))]
                (Mode::Master, Function::FullDuplex) => I2scfg::MasterFullDuplex,
                (Mode::Slave, Function::Transmit) => I2scfg::SlaveTx,
                (Mode::Slave, Function::Receive) => I2scfg::SlaveRx,
                #[cfg(any(spi_v4, spi_v5))]
                (Mode::Slave, Function::FullDuplex) => I2scfg::SlaveFullDuplex,
            });
        });

        let pclk = T::i2s_frequency();

        let (odd, div) = compute_baud_rate(pclk, config.frequency, config.master_clock, config.format);
        clk_reg.modify(|w| {
            w.set_i2sdiv(div);
            w.set_odd(match odd {
                true => Odd::Odd,
                false => Odd::Even,
            });

            w.set_mckoe(config.master_clock);
        });

        #[cfg(spi_v2_i2s)]
        // Configure I2SEXT peripheral identically, but in the opposite direction
        // and always in slave mode.
        if let Some(ext) = regs_ext {
            ext.i2spr().modify(|w| {
                w.set_i2sdiv(2);
                w.set_odd(Odd::Even);
                w.set_mckoe(false);
            });

            ext.i2scfgr().modify(|w| {
                w.set_ckpol(config.clock_polarity.ckpol());

                w.set_i2smod(true);

                w.set_i2sstd(config.standard.i2sstd());
                w.set_pcmsync(config.standard.pcmsync());

                w.set_datlen(config.format.datlen());
                w.set_chlen(config.format.chlen());

                w.set_i2scfg(match (config.mode, function) {
                    (Mode::Master, Function::Transmit) => I2scfg::SlaveRx,
                    (Mode::Master, Function::Receive) => I2scfg::SlaveTx,
                    (Mode::Slave, Function::Transmit) => I2scfg::SlaveRx,
                    (Mode::Slave, Function::Receive) => I2scfg::SlaveTx,
                });

                w.set_i2se(true);
            });
        }

        let mut opts = TransferOptions::default();
        opts.half_transfer_ir = true;

        // Compute stereo frame size in DMA half-words for ring buffer alignment.
        // 16-bit channel width: 1 half-word per channel × 2 channels = 2
        // 32-bit channel width: 2 half-words per channel × 2 channels = 4
        let frame_words = match config.format.chlen() {
            vals::Chlen::Bits16 => 2,
            vals::Chlen::Bits32 => 4,
        };

        let regs_rx = {
            #[cfg(spi_v2_i2s)]
            {
                regs_ext.unwrap_or(regs)
            }

            #[cfg(not(spi_v2_i2s))]
            {
                regs
            }
        };

        Self {
            mode: config.mode,
            spi,
            #[cfg(spi_v2_i2s)]
            regs_ext: regs_ext,
            _txsd: txsd.map(|w| w),
            _rxsd: rxsd.map(|w| w),
            _ws: new_pin!(ws, AfType::output(OutputType::PushPull, config.gpio_speed)),
            _ck: new_pin!(ck, AfType::output(OutputType::PushPull, config.gpio_speed)),
            _mck: mck.map(|w| w),
            tx_ring_buffer: txdma.map(
                |#[cfg(any(gpdma, lpdma))] (ch, buf, slot), #[cfg(not(any(gpdma, lpdma)))] (ch, buf)| unsafe {
                    WritableRingBuffer::new(
                        ch.channel,
                        ch.request,
                        regs.tx_ptr() as *mut W,
                        buf,
                        #[cfg(any(gpdma, lpdma))]
                        slot,
                        opts,
                    )
                },
            ),
            rx_ring_buffer: rxdma.map(
                |#[cfg(any(gpdma, lpdma))] (ch, buf, slot), #[cfg(not(any(gpdma, lpdma)))] (ch, buf)| unsafe {
                    let mut rb = ReadableRingBuffer::new(
                        ch.channel,
                        ch.request,
                        regs_rx.rx_ptr() as *mut W,
                        buf,
                        #[cfg(any(gpdma, lpdma))]
                        slot,
                        opts,
                    );
                    rb.set_alignment(frame_words);
                    rb
                },
            ),
        }
    }
}

// Note, calculation details:
// Fs = i2s_clock / [256 * ((2 * div) + odd)] when master clock is enabled
// Fs = i2s_clock / [(channel_length * 2) * ((2 * div) + odd)]` when master clock is disabled
// channel_length is 16 or 32
//
// can be rewritten as
// Fs = i2s_clock / (coef * division)
// where coef is a constant equal to 256, 64 or 32 depending channel length and master clock
// and where division = (2 * div) + odd
//
// Equation can be rewritten as
// division = i2s_clock/ (coef * Fs)
//
// note: division = (2 * div) + odd = (div << 1) + odd
// in other word, from bits point of view, division[8:1] = div[7:0] and division[0] = odd
fn compute_baud_rate(i2s_clock: Hertz, request_freq: Hertz, mclk: bool, data_format: Format) -> (bool, u8) {
    let coef = if mclk {
        256
    } else if let Format::Data16Channel16 = data_format {
        32
    } else {
        64
    };

    let (n, d) = (i2s_clock.0, coef * request_freq.0);
    let division = (n + (d >> 1)) / d;

    if division < 4 {
        (false, 2)
    } else if division > 511 {
        (true, 255)
    } else {
        ((division & 1) == 1, (division >> 1) as u8)
    }
}

#[cfg(any(spi_v4, spi_v5))]

// The STM32H7 reference manual specifies that any incompatible bitfields should be reset
// to their reset values while operating in I2S mode.
fn reset_incompatible_bitfields<T: Instance>() {
    let regs = T::info().regs;
    regs.cr1().modify(|w| {
        let iolock = w.iolock();
        let csusp = w.csusp();
        let spe = w.cstart();
        let cstart = w.cstart();
        w.0 = 0;
        w.set_iolock(iolock);
        w.set_csusp(csusp);
        w.set_spe(spe);
        w.set_cstart(cstart);
    });

    regs.cr2().write(|w| w.0 = 0);

    regs.cfg1().modify(|w| {
        let txdmaen = w.txdmaen();
        let rxdmaen = w.rxdmaen();
        let fthlv = w.fthlv();
        w.0 = 0;
        w.set_txdmaen(txdmaen);
        w.set_rxdmaen(rxdmaen);
        w.set_fthlv(fthlv);
    });

    regs.cfg2().modify(|w| {
        let afcntr = w.afcntr();
        let lsbfirst = w.lsbfirst();
        let ioswp = w.ioswp();
        w.0 = 0;
        w.set_afcntr(afcntr);
        w.set_lsbfirst(lsbfirst);
        w.set_ioswp(ioswp);
    });

    regs.ier().modify(|w| {
        let tifreie = w.tifreie();
        let ovrie = w.ovrie();
        let udrie = w.udrie();
        let txpie = w.txpie();
        let rxpie = w.rxpie();

        w.0 = 0;

        w.set_tifreie(tifreie);
        w.set_ovrie(ovrie);
        w.set_udrie(udrie);
        w.set_txpie(txpie);
        w.set_rxpie(rxpie);
    });

    regs.ifcr().write(|w| {
        w.set_suspc(true);
        w.set_tifrec(true);
        w.set_ovrc(true);
        w.set_udrc(true);
    });

    regs.crcpoly().write(|w| w.0 = 0x107);
    regs.udrdr().write(|w| w.0 = 0);
}

/// Full-Duplex I2s Instance
pub trait I2sSExtInstance: I2sClock {
    /// Ext regs
    fn regs_ext() -> Regs;
}

#[allow(unused_macros)]
macro_rules! impl_i2_ext_instance {
    ($spi:ident, $i2s:ident) => {
        impl crate::i2s::I2sSExtInstance for crate::peripherals::$spi {
            fn regs_ext() -> crate::pac::spi::Spi {
                crate::pac::$i2s
            }
        }
    };
}

/// Clock used to derive the I2S bit clock.
///
/// Usually the SPI kernel clock, but the metadata can describe a separate
/// kernel clock for the I2S extension block (e.g. STM32F3, where the I2S
/// clock is selected at runtime by `RCC_CFGR.I2SSRC`), in which case the
/// generated implementation resolves that clock instead.
pub trait I2sClock: Instance {
    /// Frequency of the I2S clock (`I2SxCLK`).
    fn i2s_frequency() -> Hertz;
}

#[allow(unused_macros)]
macro_rules! impl_i2s_clock {
    ($spi:ident, $clk:expr) => {
        impl crate::i2s::I2sClock for crate::peripherals::$spi {
            fn i2s_frequency() -> crate::time::Hertz {
                $clk
            }
        }
    };
}
