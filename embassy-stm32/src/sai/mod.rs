//! Serial Audio Interface (SAI)
#![macro_use]

use core::marker::PhantomData;
use core::mem;
use core::sync::atomic::{AtomicU8, Ordering};

use crate::atomic::AtomicDecrement;
pub use crate::dma::word;
use crate::dma::{self, Channel, ReadableRingBuffer, Request, RingBufferError, TransferOptions, WritableRingBuffer};
use crate::gpio::{AfType, Flex, OutputType, Pull, Speed};
pub use crate::pac::sai::vals::Mckdiv as MasterClockDivider;
use crate::pac::sai::{Sai as Regs, vals};
use crate::{Peri, interrupt, rcc};

/// SAI error
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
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

/// Master/slave mode.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum Mode {
    Master,
    Slave,
}

impl Mode {
    const fn mode(&self, tx_rx: TxRx) -> vals::Mode {
        match tx_rx {
            TxRx::Transmitter => match self {
                Mode::Master => vals::Mode::MasterTx,
                Mode::Slave => vals::Mode::SlaveTx,
            },
            TxRx::Receiver => match self {
                Mode::Master => vals::Mode::MasterRx,
                Mode::Slave => vals::Mode::SlaveRx,
            },
        }
    }
}

/// Direction: transmit or receive
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum TxRx {
    Transmitter,
    Receiver,
}

/// Data slot size.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum SlotSize {
    DataSize,
    /// 16 bit data length on 16 bit wide channel
    Channel16,
    /// 16 bit data length on 32 bit wide channel
    Channel32,
}

impl SlotSize {
    const fn slotsz(&self) -> vals::Slotsz {
        match self {
            SlotSize::DataSize => vals::Slotsz::DataSize,
            SlotSize::Channel16 => vals::Slotsz::Bit16,
            SlotSize::Channel32 => vals::Slotsz::Bit32,
        }
    }
}

/// Data size.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum DataSize {
    Data8,
    Data10,
    Data16,
    Data20,
    Data24,
    Data32,
}

impl DataSize {
    const fn ds(&self) -> vals::Ds {
        match self {
            DataSize::Data8 => vals::Ds::Bit8,
            DataSize::Data10 => vals::Ds::Bit10,
            DataSize::Data16 => vals::Ds::Bit16,
            DataSize::Data20 => vals::Ds::Bit20,
            DataSize::Data24 => vals::Ds::Bit24,
            DataSize::Data32 => vals::Ds::Bit32,
        }
    }
}

/// FIFO threshold level.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum FifoThreshold {
    Empty,
    Quarter,
    Half,
    ThreeQuarters,
    Full,
}

impl FifoThreshold {
    const fn fth(&self) -> vals::Fth {
        match self {
            FifoThreshold::Empty => vals::Fth::Empty,
            FifoThreshold::Quarter => vals::Fth::Quarter1,
            FifoThreshold::Half => vals::Fth::Quarter2,
            FifoThreshold::ThreeQuarters => vals::Fth::Quarter3,
            FifoThreshold::Full => vals::Fth::Full,
        }
    }
}

/// Output value on mute.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum MuteValue {
    Zero,
    LastValue,
}

impl MuteValue {
    const fn muteval(&self) -> vals::Muteval {
        match self {
            MuteValue::Zero => vals::Muteval::SendZero,
            MuteValue::LastValue => vals::Muteval::SendLast,
        }
    }
}

/// Protocol variant to use.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum Protocol {
    Free,
    Spdif,
    Ac97,
}

impl Protocol {
    const fn prtcfg(&self) -> vals::Prtcfg {
        match self {
            Protocol::Free => vals::Prtcfg::Free,
            Protocol::Spdif => vals::Prtcfg::Spdif,
            Protocol::Ac97 => vals::Prtcfg::Ac97,
        }
    }
}

/// Sync input between SAI units/blocks.
#[derive(Copy, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum SyncInput {
    /// Not synced to any other SAI unit.
    None,
    /// Syncs with the other A/B sub-block within the SAI unit
    Internal,
    /// Syncs with a sub-block in the other SAI unit
    #[cfg(sai_v4)]
    External(SyncInputInstance),
}

impl SyncInput {
    const fn syncen(&self) -> vals::Syncen {
        match self {
            SyncInput::None => vals::Syncen::Asynchronous,
            SyncInput::Internal => vals::Syncen::Internal,
            #[cfg(sai_v4)]
            SyncInput::External(_) => vals::Syncen::External,
        }
    }
}

/// SAI instance to sync from.
#[cfg(sai_v4)]
#[derive(Copy, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum SyncInputInstance {
    #[cfg(peri_sai1)]
    Sai1 = 0,
    #[cfg(peri_sai2)]
    Sai2 = 1,
    #[cfg(peri_sai3)]
    Sai3 = 2,
    #[cfg(peri_sai4)]
    Sai4 = 3,
}

/// Channels (stereo or mono).
#[derive(Copy, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum StereoMono {
    Stereo,
    Mono,
}

impl StereoMono {
    const fn mono(&self) -> vals::Mono {
        match self {
            StereoMono::Stereo => vals::Mono::Stereo,
            StereoMono::Mono => vals::Mono::Mono,
        }
    }
}

/// Bit order
#[derive(Copy, Clone)]
pub enum BitOrder {
    /// Least significant bit first.
    LsbFirst,
    /// Most significant bit first.
    MsbFirst,
}

impl BitOrder {
    const fn lsbfirst(&self) -> vals::Lsbfirst {
        match self {
            BitOrder::LsbFirst => vals::Lsbfirst::LsbFirst,
            BitOrder::MsbFirst => vals::Lsbfirst::MsbFirst,
        }
    }
}

/// Frame sync offset.
#[derive(Copy, Clone)]
pub enum FrameSyncOffset {
    /// This is used in modes other than standard I2S phillips mode
    OnFirstBit,
    /// This is used in standard I2S phillips mode
    BeforeFirstBit,
}

impl FrameSyncOffset {
    const fn fsoff(&self) -> vals::Fsoff {
        match self {
            FrameSyncOffset::OnFirstBit => vals::Fsoff::OnFirst,
            FrameSyncOffset::BeforeFirstBit => vals::Fsoff::BeforeFirst,
        }
    }
}

/// Frame sync polarity
#[derive(Copy, Clone)]
pub enum FrameSyncPolarity {
    /// Sync signal is active low.
    ActiveLow,
    /// Sync signal is active high
    ActiveHigh,
}

impl FrameSyncPolarity {
    const fn fspol(&self) -> vals::Fspol {
        match self {
            FrameSyncPolarity::ActiveLow => vals::Fspol::FallingEdge,
            FrameSyncPolarity::ActiveHigh => vals::Fspol::RisingEdge,
        }
    }
}

/// Sync definition.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum FrameSyncDefinition {
    StartOfFrame,
    ChannelIdentification,
}

impl FrameSyncDefinition {
    const fn fsdef(&self) -> bool {
        match self {
            FrameSyncDefinition::StartOfFrame => false,
            FrameSyncDefinition::ChannelIdentification => true,
        }
    }
}

/// Clock strobe.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum ClockStrobe {
    Falling,
    Rising,
}

impl ClockStrobe {
    const fn ckstr(&self) -> vals::Ckstr {
        match self {
            ClockStrobe::Falling => vals::Ckstr::FallingEdge,
            ClockStrobe::Rising => vals::Ckstr::RisingEdge,
        }
    }
}

/// Complements format for negative samples.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum ComplementFormat {
    OnesComplement,
    TwosComplement,
}

impl ComplementFormat {
    const fn cpl(&self) -> vals::Cpl {
        match self {
            ComplementFormat::OnesComplement => vals::Cpl::OnesComplement,
            ComplementFormat::TwosComplement => vals::Cpl::TwosComplement,
        }
    }
}

/// Companding setting.
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum Companding {
    None,
    MuLaw,
    ALaw,
}

impl Companding {
    const fn comp(&self) -> vals::Comp {
        match self {
            Companding::None => vals::Comp::NoCompanding,
            Companding::MuLaw => vals::Comp::MuLaw,
            Companding::ALaw => vals::Comp::ALaw,
        }
    }
}

/// Output drive
#[derive(Copy, Clone)]
#[allow(missing_docs)]
pub enum OutputDrive {
    OnStart,
    Immediately,
}

impl OutputDrive {
    const fn outdriv(&self) -> vals::Outdriv {
        match self {
            OutputDrive::OnStart => vals::Outdriv::OnStart,
            OutputDrive::Immediately => vals::Outdriv::Immediately,
        }
    }
}

/// [`Sai`] configuration.
#[allow(missing_docs)]
#[non_exhaustive]
#[derive(Copy, Clone)]
pub struct Config {
    pub mode: Mode,
    pub tx_rx: TxRx,
    pub sync_input: SyncInput,
    pub sync_output: bool,
    pub protocol: Protocol,
    pub slot_size: SlotSize,
    pub slot_count: word::U4,
    pub slot_enable: u16,
    pub first_bit_offset: word::U5,
    pub data_size: DataSize,
    pub stereo_mono: StereoMono,
    pub bit_order: BitOrder,
    pub frame_sync_offset: FrameSyncOffset,
    pub frame_sync_polarity: FrameSyncPolarity,
    pub frame_sync_active_level_length: word::U7,
    pub frame_sync_definition: FrameSyncDefinition,
    pub frame_length: u16,
    pub clock_strobe: ClockStrobe,
    pub output_drive: OutputDrive,
    pub master_clock_divider: MasterClockDivider,
    pub nodiv: bool,
    pub is_high_impedance_on_inactive_slot: bool,
    pub fifo_threshold: FifoThreshold,
    pub companding: Companding,
    pub complement_format: ComplementFormat,
    pub mute_value: MuteValue,
    pub mute_detection_counter: word::U5,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: Mode::Master,
            tx_rx: TxRx::Transmitter,
            sync_output: false,
            sync_input: SyncInput::None,
            protocol: Protocol::Free,
            slot_size: SlotSize::DataSize,
            slot_count: word::U4(2),
            first_bit_offset: word::U5(0),
            slot_enable: 0b11,
            data_size: DataSize::Data16,
            stereo_mono: StereoMono::Stereo,
            bit_order: BitOrder::LsbFirst,
            frame_sync_offset: FrameSyncOffset::BeforeFirstBit,
            frame_sync_polarity: FrameSyncPolarity::ActiveLow,
            frame_sync_active_level_length: word::U7(16),
            frame_sync_definition: FrameSyncDefinition::ChannelIdentification,
            frame_length: 32,
            master_clock_divider: MasterClockDivider::Div1,
            nodiv: false,
            clock_strobe: ClockStrobe::Rising,
            output_drive: OutputDrive::Immediately,
            is_high_impedance_on_inactive_slot: false,
            fifo_threshold: FifoThreshold::ThreeQuarters,
            companding: Companding::None,
            complement_format: ComplementFormat::TwosComplement,
            mute_value: MuteValue::Zero,
            mute_detection_counter: word::U5(4),
        }
    }
}

impl Config {
    /// Create a new config with all default values.
    pub fn new() -> Self {
        Default::default()
    }
}

enum RingBuffer<'d, W: word::Word> {
    Writable(WritableRingBuffer<'d, W>),
    Readable(ReadableRingBuffer<'d, W>),
}

fn dr<W: word::Word>(w: crate::pac::sai::Sai, sub_block: WhichSubBlock) -> *mut W {
    let ch = w.ch(sub_block as usize);
    ch.dr().as_ptr() as _
}

// return the type for (sd, sck)
fn get_af_types(mode: Mode, tx_rx: TxRx) -> (AfType, AfType) {
    (
        //sd is defined by tx/rx mode
        match tx_rx {
            TxRx::Transmitter => AfType::output(OutputType::PushPull, Speed::VeryHigh),
            TxRx::Receiver => AfType::input(Pull::Down), // Ensure mute level when no input is connected.
        },
        //clocks (mclk, sck and fs) are defined by master/slave
        match mode {
            Mode::Master => AfType::output(OutputType::PushPull, Speed::VeryHigh),
            Mode::Slave => AfType::input(Pull::Down), // Ensure no clocks when no input is connected.
        },
    )
}

fn get_ring_buffer<'d, T: Instance, W: word::Word>(
    dma: Channel<'d>,
    dma_buf: &'d mut [W],
    request: Request,
    sub_block: WhichSubBlock,
    #[cfg(any(gpdma, lpdma))] slot: &mut crate::dma::LinearTableSlot<1>,
    tx_rx: TxRx,
) -> RingBuffer<'d, W> {
    let opts = TransferOptions {
        half_transfer_ir: true,
        //the new_write() and new_read() always use circular mode
        ..Default::default()
    };
    match tx_rx {
        TxRx::Transmitter => RingBuffer::Writable(unsafe {
            WritableRingBuffer::new(
                dma,
                request,
                dr(T::info().regs, sub_block) as *mut W,
                dma_buf,
                #[cfg(any(gpdma, lpdma))]
                slot,
                opts,
            )
        }),
        TxRx::Receiver => RingBuffer::Readable(unsafe {
            ReadableRingBuffer::new(
                dma,
                request,
                dr(T::info().regs, sub_block) as *mut W,
                dma_buf,
                #[cfg(any(gpdma, lpdma))]
                slot,
                opts,
            )
        }),
    }
}

fn update_synchronous_config(config: &mut Config) {
    config.mode = Mode::Slave;
    config.sync_output = false;

    #[cfg(sai_v2)]
    {
        config.sync_input = SyncInput::Internal;
    }

    #[cfg(sai_v4)]
    {
        //this must either be Internal or External
        //The asynchronous sub-block on the same SAI needs to enable sync_output
        assert!(config.sync_input != SyncInput::None);
    }
}

/// SAI subblock instance.
pub struct SubBlock<'d, T: Instance, S: SubBlockInstance> {
    peri: Peri<'d, T>,
    _marker: PhantomData<S>,
}

impl<'d, T: Instance, S: SubBlockInstance> SubBlock<'d, T, S> {
    fn take(self) -> Peri<'d, T> {
        let peri = unsafe { self.peri.clone_unchecked() };

        mem::forget(self);
        peri
    }
}

impl<'d, T: Instance, S: SubBlockInstance> Drop for SubBlock<'d, T, S> {
    fn drop(&mut self) {
        drop_sb(T::state(), T::info());
    }
}

/// Split the main SAIx peripheral into the two subblocks.
///
/// You can then create a [`Sai`] driver for each each half.
pub fn split_subblocks<'d, T: Instance>(peri: Peri<'d, T>) -> (SubBlock<'d, T, A>, SubBlock<'d, T, B>) {
    rcc::enable_and_reset::<T>();

    T::state().ref_count.store(2, Ordering::Release);

    (
        SubBlock {
            peri: unsafe { peri.clone_unchecked() },
            _marker: PhantomData,
        },
        SubBlock {
            peri,
            _marker: PhantomData,
        },
    )
}

/// SAI sub-block driver.
pub struct Sai<'d, W: word::Word> {
    _sd: Option<Flex<'d>>,
    _fs: Option<Flex<'d>>,
    _sck: Option<Flex<'d>>,
    _mclk: Option<Flex<'d>>,
    ring_buffer: RingBuffer<'d, W>,
    sub_block: WhichSubBlock,
    info: &'static Info,
    state: &'static State,
}

impl<'d, W: word::Word> Sai<'d, W> {
    /// Create a new SAI driver in asynchronous mode with MCLK.
    ///
    /// You can obtain the [`SubBlock`] with [`split_subblocks`].
    pub fn new_asynchronous_with_mclk<T: Instance, S: SubBlockInstance, D: Dma<T, S>>(
        peri: SubBlock<'d, T, S>,
        sck: Peri<'d, impl SckPin<T, S>>,
        sd: Peri<'d, impl SdPin<T, S>>,
        fs: Peri<'d, impl FsPin<T, S>>,
        mclk: Peri<'d, impl MclkPin<T, S>>,
        dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<D::Interrupt, dma::InterruptHandler<D>> + 'd,
        dma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        let (_sd_af_type, ck_af_type) = get_af_types(config.mode, config.tx_rx);
        set_as_af!(mclk, ck_af_type).persist();

        Self::new_asynchronous(
            peri,
            sck,
            sd,
            fs,
            dma,
            _irq,
            dma_buf,
            #[cfg(any(gpdma, lpdma))]
            slot,
            config,
        )
    }

    /// Create a new SAI driver in asynchronous mode without MCLK.
    ///
    /// You can obtain the [`SubBlock`] with [`split_subblocks`].
    pub fn new_asynchronous<T: Instance, S: SubBlockInstance, D: Dma<T, S>>(
        peri: SubBlock<'d, T, S>,
        sck: Peri<'d, impl SckPin<T, S>>,
        sd: Peri<'d, impl SdPin<T, S>>,
        fs: Peri<'d, impl FsPin<T, S>>,
        dma: Peri<'d, D>,
        irq: impl interrupt::typelevel::Binding<D::Interrupt, dma::InterruptHandler<D>> + 'd,
        dma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] slot: &mut crate::dma::LinearTableSlot<1>,
        config: Config,
    ) -> Self {
        let peri = peri.take();

        let (sd_af_type, ck_af_type) = get_af_types(config.mode, config.tx_rx);

        let sub_block = S::WHICH;
        let request = dma.request();

        Self::new_inner(
            peri,
            sub_block,
            new_pin!(sck, ck_af_type),
            None,
            new_pin!(sd, sd_af_type),
            new_pin!(fs, ck_af_type),
            get_ring_buffer::<T, W>(
                Channel::new(dma, irq),
                dma_buf,
                request,
                sub_block,
                #[cfg(any(gpdma, lpdma))]
                slot,
                config.tx_rx,
            ),
            config,
        )
    }

    /// Create a new SAI driver in synchronous mode.
    ///
    /// You can obtain the [`SubBlock`] with [`split_subblocks`].
    pub fn new_synchronous<T: Instance, S: SubBlockInstance, D: Dma<T, S>>(
        peri: SubBlock<'d, T, S>,
        sd: Peri<'d, impl SdPin<T, S>>,
        dma: Peri<'d, D>,
        irq: impl interrupt::typelevel::Binding<D::Interrupt, dma::InterruptHandler<D>> + 'd,
        dma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] slot: &mut crate::dma::LinearTableSlot<1>,
        mut config: Config,
    ) -> Self {
        update_synchronous_config(&mut config);

        let peri = peri.take();

        let (sd_af_type, _ck_af_type) = get_af_types(config.mode, config.tx_rx);

        let sub_block = S::WHICH;
        let request = dma.request();

        Self::new_inner(
            peri,
            sub_block,
            None,
            None,
            new_pin!(sd, sd_af_type),
            None,
            get_ring_buffer::<T, W>(
                Channel::new(dma, irq),
                dma_buf,
                request,
                sub_block,
                #[cfg(any(gpdma, lpdma))]
                slot,
                config.tx_rx,
            ),
            config,
        )
    }

    fn new_inner<T: Instance>(
        _peri: Peri<'d, T>,
        sub_block: WhichSubBlock,
        sck: Option<Flex<'d>>,
        mclk: Option<Flex<'d>>,
        sd: Option<Flex<'d>>,
        fs: Option<Flex<'d>>,
        ring_buffer: RingBuffer<'d, W>,
        config: Config,
    ) -> Self {
        let ch = T::info().regs.ch(sub_block as usize);

        ch.cr1().modify(|w| w.set_saien(false));

        ch.cr2().modify(|w| w.set_fflush(true));

        #[cfg(sai_v4)]
        {
            if let SyncInput::External(i) = config.sync_input {
                T::info().regs.gcr().modify(|w| {
                    w.set_syncin(i as u8);
                });
            }

            if config.sync_output {
                let syncout = match sub_block {
                    WhichSubBlock::A => vals::Syncout::BlockA,
                    WhichSubBlock::B => vals::Syncout::BlockB,
                };
                T::info().regs.gcr().modify(|w| {
                    w.set_syncout(syncout);
                });
            }
        }

        let tx_rx = if Self::is_transmitter(&ring_buffer) {
            TxRx::Transmitter
        } else {
            TxRx::Receiver
        };
        ch.cr1().modify(|w| {
            w.set_mode(config.mode.mode(tx_rx));
            w.set_prtcfg(config.protocol.prtcfg());
            w.set_ds(config.data_size.ds());
            w.set_lsbfirst(config.bit_order.lsbfirst());
            w.set_ckstr(config.clock_strobe.ckstr());
            w.set_syncen(config.sync_input.syncen());
            w.set_mono(config.stereo_mono.mono());
            w.set_outdriv(config.output_drive.outdriv());
            w.set_mckdiv(config.master_clock_divider);
            w.set_nodiv(config.nodiv);
            w.set_dmaen(true);
        });

        ch.cr2().modify(|w| {
            w.set_fth(config.fifo_threshold.fth());
            w.set_comp(config.companding.comp());
            w.set_cpl(config.complement_format.cpl());
            w.set_muteval(config.mute_value.muteval());
            w.set_mutecnt(config.mute_detection_counter.0);
            w.set_tris(config.is_high_impedance_on_inactive_slot);
        });

        ch.frcr().modify(|w| {
            w.set_fsoff(config.frame_sync_offset.fsoff());
            w.set_fspol(config.frame_sync_polarity.fspol());
            w.set_fsdef(config.frame_sync_definition.fsdef());
            w.set_fsall(config.frame_sync_active_level_length.0 - 1);
            w.set_frl((config.frame_length - 1).try_into().unwrap());
        });

        ch.slotr().modify(|w| {
            w.set_nbslot(config.slot_count.0 - 1);
            w.set_fboff(config.first_bit_offset.0);
            w.set_slotsz(config.slot_size.slotsz());
            w.set_sloten(config.slot_enable);
        });

        ch.cr1().modify(|w| w.set_saien(true));

        if !ch.cr1().read().saien() {
            panic!("SAI failed to enable. Check that config is valid (frame length, slot count, etc)");
        }

        Self {
            sub_block,
            _sck: sck,
            _mclk: mclk,
            _sd: sd,
            _fs: fs,
            ring_buffer,
            info: T::info(),
            state: T::state(),
        }
    }

    /// Start the SAI driver.
    ///
    /// Starts the ring buffer for both directions. Transmitters must fill the ring buffer with
    /// [`Self::write`] before starting.
    pub fn start(&mut self) {
        match &mut self.ring_buffer {
            RingBuffer::Writable(rb) => {
                rb.start();
            }
            RingBuffer::Readable(rb) => {
                rb.start();
            }
        }
    }

    fn is_transmitter(ring_buffer: &RingBuffer<W>) -> bool {
        match ring_buffer {
            RingBuffer::Writable(_) => true,
            _ => false,
        }
    }

    /// Enable or disable mute.
    pub fn set_mute(&mut self, value: bool) {
        let ch = self.info.regs.ch(self.sub_block as usize);
        ch.cr2().modify(|w| w.set_mute(value));
    }

    /// Determine the mute state of the receiver.
    ///
    /// Clears the mute state flag in the status register.
    pub fn is_muted(&self) -> Result<bool, Error> {
        match &self.ring_buffer {
            RingBuffer::Readable(_) => {
                let ch = self.info.regs.ch(self.sub_block as usize);
                let mute_state = ch.sr().read().mutedet();
                ch.clrfr().write(|w| w.set_cmutedet(true));
                Ok(mute_state)
            }
            _ => Err(Error::NotAReceiver),
        }
    }

    /// Wait until any SAI write error occurs.
    ///
    /// One useful application for this is stopping playback as soon as the SAI
    /// experiences an overrun of the ring buffer. Then, instead of letting
    /// the SAI peripheral play the last written buffer over and over again, SAI
    /// can be muted or dropped instead.
    pub async fn wait_write_error(&mut self) -> Result<(), Error> {
        match &mut self.ring_buffer {
            RingBuffer::Writable(buffer) => {
                buffer.wait_write_error().await?;
                Ok(())
            }
            _ => Err(Error::NotATransmitter),
        }
    }

    /// Write data to the SAI ringbuffer.
    ///
    /// This function does not start ring buffer automatically,
    /// it must be started manually using [`start`](Self::start).
    ///
    /// This appends the data to the buffer and returns immediately. The
    /// data will be transmitted in the background.
    ///
    /// If there's no space in the buffer, this waits until there is.
    pub async fn write(&mut self, data: &[W]) -> Result<(), Error> {
        match &mut self.ring_buffer {
            RingBuffer::Writable(buffer) => {
                buffer.write_exact(data).await?;
                Ok(())
            }
            _ => Err(Error::NotATransmitter),
        }
    }

    /// Read data from the SAI ringbuffer.
    ///
    /// SAI is always receiving data in the background. This function pops already-received
    /// data from the buffer.
    ///
    /// If there's less than `data.len()` data in the buffer, this waits until there is.
    pub async fn read(&mut self, data: &mut [W]) -> Result<(), Error> {
        match &mut self.ring_buffer {
            RingBuffer::Readable(buffer) => {
                buffer.read_exact(data).await?;
                Ok(())
            }
            _ => Err(Error::NotAReceiver),
        }
    }
}

impl<'d, W: word::Word> Drop for Sai<'d, W> {
    fn drop(&mut self) {
        let ch = self.info.regs.ch(self.sub_block as usize);
        ch.cr1().modify(|w| w.set_saien(false));
        ch.cr2().modify(|w| w.set_fflush(true));

        drop_sb(self.state, self.info);
    }
}

fn drop_sb(state: &'static State, info: &'static Info) {
    if state.ref_count.decrement() == 1 {
        info.rcc.disable();
    }
}

#[derive(Copy, Clone)]
enum WhichSubBlock {
    A = 0,
    B = 1,
}

trait SealedSubBlock {
    const WHICH: WhichSubBlock;
}

/// Sub-block instance trait.
#[allow(private_bounds)]
pub trait SubBlockInstance: SealedSubBlock {}

/// Sub-block A.
pub enum A {}
impl SealedSubBlock for A {
    const WHICH: WhichSubBlock = WhichSubBlock::A;
}
impl SubBlockInstance for A {}

/// Sub-block B.
pub enum B {}
impl SealedSubBlock for B {
    const WHICH: WhichSubBlock = WhichSubBlock::B;
}
impl SubBlockInstance for B {}

struct State {
    ref_count: AtomicU8,
}

impl State {
    const fn new() -> Self {
        Self {
            ref_count: AtomicU8::new(0),
        }
    }
}

peri_trait!();

pin_trait!(SckPin, Instance, SubBlockInstance);
pin_trait!(FsPin, Instance, SubBlockInstance);
pin_trait!(SdPin, Instance, SubBlockInstance);
pin_trait!(MclkPin, Instance, SubBlockInstance);

dma_trait!(Dma, Instance, SubBlockInstance);

foreach_peripheral!(
    (sai, $inst:ident) => {
        peri_trait_impl!($inst);
    };
);
