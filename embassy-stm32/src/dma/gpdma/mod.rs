#![macro_use]

use core::future::Future;
use core::pin::Pin;
use core::sync::atomic::{AtomicUsize, Ordering, compiler_fence, fence};
use core::task::{Context, Poll};

use embassy_sync::waitqueue::AtomicWaker;
use linked_list::{LinkedListItem, Table};
// The GPDMA registers are a superset of the LPDMA ones, so chips with both use the GPDMA types
// for every channel and skip the GPDMA-only fields on LPDMA channels.
#[cfg(gpdma)]
use pac::gpdma::{Channel as BaseChannel, Gpdma as BaseRegs, vals};
#[cfg(not(gpdma))]
use pac::lpdma::{Channel as BaseChannel, Lpdma as BaseRegs, vals};

use super::word::{Word, WordSize};
use super::{Channel, Dir, Request, STATE};
use crate::_generated::DmaChannel;
use crate::interrupt::typelevel::Interrupt;
use crate::rcc::{PowerMode, WakeGuard};
use crate::{dcache, pac};

pub mod linked_list;
pub mod ringbuffered;
#[cfg(gpdma2d)]
pub mod two_d;

pub use vals::Pam as Packing;

pub(crate) enum DmaInfo {
    #[cfg(gpdma)]
    Gpdma(pac::gpdma::Gpdma),
    #[cfg(lpdma)]
    Lpdma(pac::lpdma::Lpdma),
}

impl DmaInfo {
    const fn cast(&self) -> BaseRegs {
        unsafe {
            match self {
                #[cfg(gpdma)]
                Self::Gpdma(regs) => BaseRegs::from_ptr(regs.as_ptr()),
                #[cfg(lpdma)]
                Self::Lpdma(regs) => BaseRegs::from_ptr(regs.as_ptr()),
            }
        }
    }

    /// Whether this is a GPDMA (or HPDMA), with the DREQ, TR3 and BR2 fields and 2D support.
    #[cfg(gpdma)]
    const fn is_gpdma(&self) -> bool {
        match self {
            #[cfg(gpdma)]
            Self::Gpdma(_) => true,
            #[cfg(lpdma)]
            Self::Lpdma(_) => false,
        }
    }

    const fn ch(&self, n: usize) -> BaseChannel {
        unsafe {
            match self {
                #[cfg(gpdma)]
                Self::Gpdma(regs) => BaseChannel::from_ptr(regs.ch(n).as_ptr()),
                #[cfg(lpdma)]
                Self::Lpdma(regs) => BaseChannel::from_ptr(regs.ch(n).as_ptr()),
            }
        }
    }
}

pub(crate) struct ChannelInfo {
    pub(crate) dma: DmaInfo,
    pub(crate) num: usize,
    #[cfg(gpdma2d)]
    pub(crate) supports_2d: bool,
    #[cfg(any(feature = "_dual-core", feature = "low-power"))]
    pub(crate) irq: pac::Interrupt,
}

/// DMA request priority
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Priority {
    /// Low Priority
    Low,
    /// Medium Priority
    Medium,
    /// High Priority
    High,
    /// Very High Priority
    VeryHigh,
}

impl From<Priority> for vals::Prio {
    fn from(value: Priority) -> Self {
        match value {
            Priority::Low => vals::Prio::LowWithLowWeight,
            Priority::Medium => vals::Prio::LowWithMidWeight,
            Priority::High => vals::Prio::LowWithHighWeight,
            Priority::VeryHigh => vals::Prio::High,
        }
    }
}

/// GPDMA hardware request granularity.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RequestMode {
    /// Peripheral handshakes at burst level (`BREQ=Burst`).
    Burst,
    /// Peripheral handshakes at block level (`BREQ=Block`).
    Block,
}

impl From<RequestMode> for vals::Breq {
    fn from(value: RequestMode) -> Self {
        match value {
            RequestMode::Burst => vals::Breq::Burst,
            RequestMode::Block => vals::Breq::Block,
        }
    }
}

/// Transfer complete event mode (`TR2.TCEM`).
///
/// Controls when the transfer-complete (and half-transfer) events are
/// generated. For linked-list transfers, this is a per-item field loaded
/// from each LLI when `UT2` is set.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TransferCompleteMode {
    /// Generate TC/HT events at the end of each block transfer.
    EachBlock,
    /// Generate TC at the end of each LLI transfer (including loading the
    /// next LLI). HT is generated at the half of the LLI data transfer.
    EachLinkedListItem,
    /// Generate TC only at the end of the last LLI transfer. HT is
    /// generated at the half of the last LLI's data transfer.
    LastLinkedListItem,
}

#[cfg(gpdma)]
impl From<TransferCompleteMode> for pac::gpdma::vals::Tcem {
    fn from(value: TransferCompleteMode) -> Self {
        match value {
            TransferCompleteMode::EachBlock => Self::EachBlock,
            TransferCompleteMode::EachLinkedListItem => Self::EachLinkedListItem,
            TransferCompleteMode::LastLinkedListItem => Self::LastLinkedListItem,
        }
    }
}

#[cfg(lpdma)]
impl From<TransferCompleteMode> for pac::lpdma::vals::Tcem {
    fn from(value: TransferCompleteMode) -> Self {
        match value {
            TransferCompleteMode::EachBlock => Self::EachBlock,
            TransferCompleteMode::EachLinkedListItem => Self::EachLinkedListItem,
            TransferCompleteMode::LastLinkedListItem => Self::LastLinkedListItem,
        }
    }
}

/// Input-trigger polarity for GPDMA triggered transfers.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TriggerPolarity {
    /// Trigger on rising edge.
    RisingEdge,
    /// Trigger on falling edge.
    FallingEdge,
}

// On chips with both controllers, channels use LPDMA's types and linked-list items GPDMA's.
#[cfg(gpdma)]
impl From<TriggerPolarity> for pac::gpdma::vals::Trigpol {
    fn from(value: TriggerPolarity) -> Self {
        match value {
            TriggerPolarity::RisingEdge => Self::RisingEdge,
            TriggerPolarity::FallingEdge => Self::FallingEdge,
        }
    }
}

#[cfg(lpdma)]
impl From<TriggerPolarity> for pac::lpdma::vals::Trigpol {
    fn from(value: TriggerPolarity) -> Self {
        match value {
            TriggerPolarity::RisingEdge => Self::RisingEdge,
            TriggerPolarity::FallingEdge => Self::FallingEdge,
        }
    }
}

/// GPDMA transfer trigger mode.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TriggerMode {
    /// Trigger-gate each block transfer.
    Block,
    /// Trigger-gate each repeated/2D block transfer.
    TwoDBlock,
    /// Trigger-gate linked-list item (link transfer).
    LinkedListItem,
    /// Trigger-gate each programmed burst transfer.
    Burst,
}

#[cfg(gpdma)]
impl From<TriggerMode> for pac::gpdma::vals::Trigm {
    fn from(value: TriggerMode) -> Self {
        match value {
            TriggerMode::Block => Self::Block,
            TriggerMode::TwoDBlock => Self::from_bits(1),
            TriggerMode::LinkedListItem => Self::LinkedListItem,
            TriggerMode::Burst => Self::Burst,
        }
    }
}

#[cfg(lpdma)]
impl From<TriggerMode> for pac::lpdma::vals::Trigm {
    fn from(value: TriggerMode) -> Self {
        match value {
            TriggerMode::Block => Self::Block,
            TriggerMode::TwoDBlock => Self::from_bits(1),
            TriggerMode::LinkedListItem => Self::LinkedListItem,
            TriggerMode::Burst => Self::Burst,
        }
    }
}

#[cfg(dma_triggers)]
trigger_mod!(dma);

/// How a transfer uses the trigger source of its channel, which is given to
/// [`Channel::new_triggered`]. Transfers on channels without one panic.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TriggerConfig {
    /// Trigger edge polarity.
    pub polarity: TriggerPolarity,
    /// Trigger gating mode.
    pub mode: TriggerMode,
}

/// GPDMA burst length (beats per burst on a port).
///
/// GPDMA hardware supports any integer burst length from 1 to 64 beats.
/// Encoded as `TR1.SBL_1` / `TR1.DBL_1` (the register value is beats - 1).
#[allow(missing_docs)]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Burst {
    _1Beats,
    _2Beats,
    _3Beats,
    _4Beats,
    _5Beats,
    _6Beats,
    _7Beats,
    _8Beats,
    _9Beats,
    _10Beats,
    _11Beats,
    _12Beats,
    _13Beats,
    _14Beats,
    _15Beats,
    _16Beats,
    _17Beats,
    _18Beats,
    _19Beats,
    _20Beats,
    _21Beats,
    _22Beats,
    _23Beats,
    _24Beats,
    _25Beats,
    _26Beats,
    _27Beats,
    _28Beats,
    _29Beats,
    _30Beats,
    _31Beats,
    _32Beats,
    _33Beats,
    _34Beats,
    _35Beats,
    _36Beats,
    _37Beats,
    _38Beats,
    _39Beats,
    _40Beats,
    _41Beats,
    _42Beats,
    _43Beats,
    _44Beats,
    _45Beats,
    _46Beats,
    _47Beats,
    _48Beats,
    _49Beats,
    _50Beats,
    _51Beats,
    _52Beats,
    _53Beats,
    _54Beats,
    _55Beats,
    _56Beats,
    _57Beats,
    _58Beats,
    _59Beats,
    _60Beats,
    _61Beats,
    _62Beats,
    _63Beats,
    _64Beats,
}

impl From<Burst> for u8 {
    fn from(b: Burst) -> u8 {
        match b {
            Burst::_1Beats => 0,
            Burst::_2Beats => 1,
            Burst::_3Beats => 2,
            Burst::_4Beats => 3,
            Burst::_5Beats => 4,
            Burst::_6Beats => 5,
            Burst::_7Beats => 6,
            Burst::_8Beats => 7,
            Burst::_9Beats => 8,
            Burst::_10Beats => 9,
            Burst::_11Beats => 10,
            Burst::_12Beats => 11,
            Burst::_13Beats => 12,
            Burst::_14Beats => 13,
            Burst::_15Beats => 14,
            Burst::_16Beats => 15,
            Burst::_17Beats => 16,
            Burst::_18Beats => 17,
            Burst::_19Beats => 18,
            Burst::_20Beats => 19,
            Burst::_21Beats => 20,
            Burst::_22Beats => 21,
            Burst::_23Beats => 22,
            Burst::_24Beats => 23,
            Burst::_25Beats => 24,
            Burst::_26Beats => 25,
            Burst::_27Beats => 26,
            Burst::_28Beats => 27,
            Burst::_29Beats => 28,
            Burst::_30Beats => 29,
            Burst::_31Beats => 30,
            Burst::_32Beats => 31,
            Burst::_33Beats => 32,
            Burst::_34Beats => 33,
            Burst::_35Beats => 34,
            Burst::_36Beats => 35,
            Burst::_37Beats => 36,
            Burst::_38Beats => 37,
            Burst::_39Beats => 38,
            Burst::_40Beats => 39,
            Burst::_41Beats => 40,
            Burst::_42Beats => 41,
            Burst::_43Beats => 42,
            Burst::_44Beats => 43,
            Burst::_45Beats => 44,
            Burst::_46Beats => 45,
            Burst::_47Beats => 46,
            Burst::_48Beats => 47,
            Burst::_49Beats => 48,
            Burst::_50Beats => 49,
            Burst::_51Beats => 50,
            Burst::_52Beats => 51,
            Burst::_53Beats => 52,
            Burst::_54Beats => 53,
            Burst::_55Beats => 54,
            Burst::_56Beats => 55,
            Burst::_57Beats => 56,
            Burst::_58Beats => 57,
            Burst::_59Beats => 58,
            Burst::_60Beats => 59,
            Burst::_61Beats => 60,
            Burst::_62Beats => 61,
            Burst::_63Beats => 62,
            Burst::_64Beats => 63,
        }
    }
}

/// GPDMA transfer options.
#[derive(Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TransferOptions {
    /// Request priority level.
    pub priority: Priority,
    /// Enable half transfer interrupt.
    pub half_transfer_ir: bool,
    /// Enable transfer complete interrupt.
    pub complete_transfer_ir: bool,
    /// Issue source and destination AXI/AHB transactions with the secure
    /// attribute set (`TR1.SSEC = TR1.DSEC = 1`). Required when the channel
    /// is configured secure (`SECCFGR.SEC[n]=1`) and the slave is behind
    /// RISAF — without this the channel hits `ULEF` (user setting error)
    /// after partial progress. Default `true`.
    #[cfg(stm32n6)]
    pub secure: bool,
    /// DMA packing configuration
    pub packing: Packing,
    /// Source/destination burst length, in beats. Default `_1Beats`. Some
    /// peripherals only assert their DMA request line for bursts above a
    /// threshold (notably the JPEG codec on N6), and some require multi-beat
    /// bursts to handshake correctly under `BREQ=Burst` (e.g. CRYP wants
    /// 4-beat bursts, matching one AES block per peripheral request).
    #[cfg(not(stm32c5))]
    pub burst_length: Burst,
    /// Select whether peripheral handshaking is done at burst or block level.
    pub request_mode: RequestMode,
    /// Transfer complete event mode. Default `EachBlock`.
    ///
    /// For linked-list transfers, this is configured per-item via the item's
    /// config (e.g. [`LinearItemConfig`](linked_list::LinearItemConfig)) since
    /// the channel TR2 register is overwritten by each LLI when `UT2` is set.
    pub transfer_complete_mode: TransferCompleteMode,
    /// Wait for the channel's trigger source ([`Channel::new_triggered`]). Default `None`.
    pub trigger: Option<TriggerConfig>,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            priority: Priority::VeryHigh,
            half_transfer_ir: false,
            complete_transfer_ir: true,
            #[cfg(stm32n6)]
            secure: true,
            #[cfg(gpdma)]
            packing: vals::Pam::Pack,
            #[cfg(not(gpdma))]
            packing: vals::Pam::ZeroExtendOrLeftTruncate,

            #[cfg(not(stm32c5))]
            burst_length: Burst::_1Beats,
            request_mode: RequestMode::Burst,
            transfer_complete_mode: TransferCompleteMode::EachBlock,
            trigger: None,
        }
    }
}

#[cfg(gpdma)]
impl From<WordSize> for pac::gpdma::vals::Dw {
    fn from(raw: WordSize) -> Self {
        match raw {
            WordSize::OneByte => Self::Byte,
            WordSize::TwoBytes => Self::HalfWord,
            WordSize::FourBytes => Self::Word,
            _ => panic!("Invalid word size"),
        }
    }
}

#[cfg(gpdma)]
impl From<pac::gpdma::vals::Dw> for WordSize {
    fn from(raw: pac::gpdma::vals::Dw) -> Self {
        match raw {
            pac::gpdma::vals::Dw::Byte => Self::OneByte,
            pac::gpdma::vals::Dw::HalfWord => Self::TwoBytes,
            pac::gpdma::vals::Dw::Word => Self::FourBytes,
            _ => panic!("Invalid word size"),
        }
    }
}

#[cfg(lpdma)]
impl From<WordSize> for pac::lpdma::vals::Dw {
    fn from(raw: WordSize) -> Self {
        match raw {
            WordSize::OneByte => Self::Byte,
            WordSize::TwoBytes => Self::HalfWord,
            WordSize::FourBytes => Self::Word,
            _ => panic!("Invalid word size"),
        }
    }
}

#[cfg(lpdma)]
impl From<pac::lpdma::vals::Dw> for WordSize {
    fn from(raw: pac::lpdma::vals::Dw) -> Self {
        match raw {
            pac::lpdma::vals::Dw::Byte => Self::OneByte,
            pac::lpdma::vals::Dw::HalfWord => Self::TwoBytes,
            pac::lpdma::vals::Dw::Word => Self::FourBytes,
            _ => panic!("Invalid word size"),
        }
    }
}

pub(crate) struct LLiState {
    /// The number of linked-list items.
    count: AtomicUsize,
    /// The index of the current linked-list item.
    index: AtomicUsize,
    /// The total transfer count of all linked-list items in number of words.
    transfer_count: AtomicUsize,
    /// Items completed since the transfer was configured, wrapping.
    completed: AtomicUsize,
}

pub(crate) struct ChannelState {
    waker: AtomicWaker,
    complete_count: AtomicUsize,
    lli_state: LLiState,
}

impl ChannelState {
    pub(crate) const NEW: Self = Self {
        waker: AtomicWaker::new(),
        complete_count: AtomicUsize::new(0),

        lli_state: LLiState {
            count: AtomicUsize::new(0),
            index: AtomicUsize::new(0),
            transfer_count: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
        },
    };
}

/// safety: must be called only once
pub(crate) unsafe fn init(cs: critical_section::CriticalSection, irq_priority: crate::interrupt::Priority) {
    #[cfg(gpdma)]
    foreach_interrupt! {
        ($peri:ident, gpdma, $block:ident, $signal_name:ident, $irq:ident) => {
            crate::interrupt::typelevel::$irq::set_priority_with_cs(cs, irq_priority);
            #[cfg(not(feature = "_dual-core"))]
            crate::interrupt::typelevel::$irq::enable();
        };
        // Chips with both controllers (e.g. STM32U5): LPDMA channels must get
        // their interrupt enabled too, or LPDMA transfers never notify the
        // ring buffers waiting on them.
        ($peri:ident, lpdma, $block:ident, $signal_name:ident, $irq:ident) => {
            crate::interrupt::typelevel::$irq::set_priority_with_cs(cs, irq_priority);
            #[cfg(not(feature = "_dual-core"))]
            crate::interrupt::typelevel::$irq::enable();
        };
    }

    // Only LPDMA available
    #[cfg(not(gpdma))]
    foreach_interrupt! {
        ($peri:ident, lpdma, $block:ident, $signal_name:ident, $irq:ident) => {
            crate::interrupt::typelevel::$irq::set_priority_with_cs(cs, irq_priority);
            crate::interrupt::typelevel::$irq::enable();
        };
    }
    crate::_generated::init_gpdma();
    crate::_generated::init_lpdma();
}

pub(crate) unsafe fn on_irq(channel: DmaChannel) {
    let info = super::info(channel);
    #[cfg(feature = "_dual-core")]
    {
        use embassy_hal_internal::interrupt::InterruptExt as _;
        info.irq.enable();
    }

    let state = &STATE[channel as usize];

    let ch = info.dma.ch(info.num);
    let sr = ch.sr().read();

    if sr.dtef() {
        panic!(
            "DMA: data transfer error on DMA@{:08x} channel {}",
            info.dma.cast().as_ptr() as u32,
            info.num
        );
    }
    if sr.usef() {
        panic!(
            "DMA: user settings error on DMA@{:08x} channel {}",
            info.dma.cast().as_ptr() as u32,
            info.num
        );
    }
    if sr.ulef() {
        panic!(
            "DMA: link transfer error on DMA@{:08x} channel {}",
            info.dma.cast().as_ptr() as u32,
            info.num
        );
    }

    if sr.htf() {
        ch.fcr().write(|w| w.set_htf(true));
    }

    if sr.tcf() {
        ch.fcr().write(|w| w.set_tcf(true));

        let lli_count = state.lli_state.count.load(Ordering::Acquire);
        let complete = if lli_count > 0 {
            let next_lli_index = state.lli_state.index.load(Ordering::Acquire) + 1;
            let complete = next_lli_index >= lli_count;
            state.lli_state.completed.fetch_add(1, Ordering::Release);

            state
                .lli_state
                .index
                .store(if complete { 0 } else { next_lli_index }, Ordering::Release);

            complete
        } else {
            true
        };

        if complete {
            state.complete_count.fetch_add(1, Ordering::Release);
        }
    }

    state.waker.wake();
}

impl<'d> Channel<'d> {
    fn info(&self) -> &'static super::ChannelInfo {
        super::info(self.channel)
    }

    /// The channel's destination address register, for interrupt handlers.
    pub(crate) fn destination_register(&self) -> *const u32 {
        let info = self.info();
        info.dma.ch(info.num).dar().as_ptr() as *const u32
    }

    fn get_remaining_transfers(&self) -> u16 {
        let info = self.info();
        let ch = info.dma.ch(info.num);
        let word_size: WordSize = ch.tr1().read().ddw().into();

        ch.br1().read().bndt() / word_size.bytes() as u16
    }

    /// Configure a channel.
    ///
    /// This function also causes the channel to reset, which unsuspends (resumes) it.
    unsafe fn configure(
        &self,
        request: Request,
        dir: Dir,
        src_addr: *const u32,
        dst_addr: *mut u32,
        src_inc: bool,
        dst_inc: bool,
        src_size: WordSize,
        dst_size: WordSize,
        mem_len: usize,
        options: TransferOptions,
    ) {
        // BNDT is the number of source bytes. For a packing/unpacking transfer
        // the memory side dictates how much data the caller wants moved.
        let mem_size = match dir {
            Dir::MemoryToPeripheral => src_size,
            Dir::PeripheralToMemory => dst_size,
            Dir::MemoryToMemory => panic!("memory-to-memory transfers not implemented for GPDMA"),
        };
        let Ok(bndt) = (mem_len * mem_size.bytes()).try_into() else {
            panic!("DMA transfers may not be larger than 65535 bytes.");
        };

        let info = self.info();
        let ch = info.dma.ch(info.num);

        // "Preceding reads and writes cannot be moved past subsequent writes."
        fence(Ordering::SeqCst);

        // The reset is effective when the channel is in steady state, meaning one of the following:
        // - active channel in suspended state (GPDMA_CxSR.SUSPF = 1 and GPDMA_CxSR.IDLEF = GPDMA_CxCR.EN = 1)
        // - channel in disabled state (GPDMA_CxSR.IDLEF = 1 and GPDMA_CxCR.EN = 0).
        if ch.cr().read().en() {
            ch.cr().modify(|w| w.set_susp(true));
            while !ch.sr().read().suspf() {}
        }
        ch.cr().write(|w| w.set_reset(true));

        ch.fcr().write(|w| {
            // Clear all irqs
            w.set_dtef(true);
            w.set_htf(true);
            w.set_suspf(true);
            w.set_tcf(true);
            w.set_tof(true);
            w.set_ulef(true);
            w.set_usef(true);
        });
        ch.llr().write(|_| {}); // no linked list

        match info.dma {
            #[cfg(gpdma)]
            DmaInfo::Gpdma(regs) => {
                use crate::pac::gpdma::vals;

                regs.ch(info.num).tr1().write(|w| {
                    w.set_sdw(src_size.into());
                    w.set_ddw(dst_size.into());
                    w.set_sinc(src_inc);
                    w.set_dinc(dst_inc);
                    // Pack/unpack through the channel FIFO when source and destination
                    // widths differ. The default (zero-extend / left-truncate) sends
                    // one source beat per destination beat, which silently corrupts
                    // mixed-width transfers.
                    if src_size != dst_size {
                        w.set_pam(vals::Pam::from(options.packing.to_bits()));
                    }
                    w.set_dap(match dir {
                        Dir::MemoryToPeripheral => vals::Ap::Port1, // Destination is peripheral on AHB for HPDMA
                        Dir::PeripheralToMemory => vals::Ap::Port0, // Destination is memory on AXI for HPDMA
                        Dir::MemoryToMemory => panic!("memory-to-memory transfers not implemented for GPDMA"),
                    });
                    w.set_sap(match dir {
                        Dir::MemoryToPeripheral => vals::Ap::Port0, // Source is memory on AXI for HPDMA
                        Dir::PeripheralToMemory => vals::Ap::Port1, // Source is peripheral on AHB for HPDMA
                        Dir::MemoryToMemory => panic!("memory-to-memory transfers not implemented for GPDMA"),
                    });

                    let bl: u8 = options.burst_length.into();
                    w.set_sbl_1(bl);
                    w.set_dbl_1(bl);

                    #[cfg(stm32n6)]
                    {
                        w.set_ssec(options.secure);
                        w.set_dsec(options.secure);
                    }
                });
            }
            #[cfg(lpdma)]
            DmaInfo::Lpdma(regs) => {
                regs.ch(info.num).tr1().write(|w| {
                    w.set_sdw(src_size.into());
                    w.set_ddw(dst_size.into());
                    w.set_sinc(src_inc);
                    w.set_dinc(dst_inc);
                    // Pack/unpack through the channel FIFO when source and destination
                    // widths differ. The default (zero-extend / left-truncate) sends
                    // one source beat per destination beat, which silently corrupts
                    // mixed-width transfers.
                    // The LPDMA cannot pack: only the extend/truncate bit exists.
                    if src_size != dst_size {
                        w.set_pam(pac::lpdma::vals::Pam::from_bits(options.packing.to_bits() & 1));
                    }
                });
            }
        }

        ch.tr2().write(|w| {
            let dreq = match dir {
                Dir::MemoryToPeripheral => true,
                Dir::PeripheralToMemory => false,
                Dir::MemoryToMemory => panic!("memory-to-memory transfers not implemented for GPDMA"),
            };
            #[cfg(gpdma)]
            if info.dma.is_gpdma() {
                w.set_dreq(if dreq {
                    vals::Dreq::DestinationPeripheral
                } else {
                    vals::Dreq::SourcePeripheral
                });
            }
            let _ = dreq;
            w.set_breq(options.request_mode.into());
            w.set_reqsel(request);
            w.set_tcem(options.transfer_complete_mode.into());
            if let Some(trigger) = options.trigger {
                w.set_trigsel(self.trigger_source());
                w.set_trigpol(trigger.polarity.into());
                w.set_trigm(trigger.mode.into());
            }
        });
        #[cfg(gpdma)]
        if info.dma.is_gpdma() {
            ch.tr3().write(|_| {}); // no address offsets.
        }
        ch.br1().write(|w| w.set_bndt(bndt));

        ch.sar().write_value(src_addr as _);
        ch.dar().write_value(dst_addr as _);

        ch.cr().write(|w| {
            w.set_prio(options.priority.into());
            w.set_htie(options.half_transfer_ir);
            w.set_tcie(options.complete_transfer_ir);
            w.set_useie(true);
            w.set_dteie(true);
        });

        let state = &STATE[self.channel as usize];
        state.lli_state.count.store(0, Ordering::Relaxed);
        state.lli_state.index.store(0, Ordering::Relaxed);
        state.lli_state.transfer_count.store(0, Ordering::Relaxed)
    }

    fn trigger_source(&self) -> u8 {
        match self.trigger {
            Some(source) => source,
            None => panic!("triggered transfer on a DMA channel without a trigger source"),
        }
    }

    /// Fill in the trigger source of the triggered items.
    fn set_trigger_sources<T: LinkedListItem, const N: usize>(&self, table: &mut Table<T, N>) {
        for item in &mut table.items {
            let tr2 = &mut item.item_mut().tr2;
            if let vals::Trigpol::RisingEdge | vals::Trigpol::FallingEdge = tr2.trigpol() {
                tr2.set_trigsel(self.trigger_source());
            }
        }
    }

    /// Internal helper: configure the channel for a linked-list transfer.
    ///
    /// Accepts the raw table-derived values so that both `Table` and
    /// `TwoDTable` can share the same channel setup logic.
    ///
    /// This function also causes the channel to reset, which unsuspends (resumes) it.
    #[allow(clippy::too_many_arguments)]
    unsafe fn configure_linked_list_raw(
        &self,
        base_address: u16,
        first_offset: u16,
        item_count: usize,
        total_transfer_count: usize,
        options: TransferOptions,
        is_2d: bool,
    ) {
        let info = self.info();
        let ch = info.dma.ch(info.num);

        // "Preceding reads and writes cannot be moved past subsequent writes."
        fence(Ordering::SeqCst);

        // The reset is effective when the channel is in steady state, meaning one of the following:
        // - active channel in suspended state (GPDMA_CxSR.SUSPF = 1 and GPDMA_CxSR.IDLEF = GPDMA_CxCR.EN = 1)
        // - channel in disabled state (GPDMA_CxSR.IDLEF = 1 and GPDMA_CxCR.EN = 0).
        if ch.cr().read().en() {
            ch.cr().modify(|w| w.set_susp(true));
            while !ch.sr().read().suspf() {}
        }
        ch.cr().write(|w| w.set_reset(true));

        ch.fcr().write(|w| {
            // Clear all irqs
            w.set_dtef(true);
            w.set_htf(true);
            w.set_suspf(true);
            w.set_tcf(true);
            w.set_tof(true);
            w.set_ulef(true);
            w.set_usef(true);
        });
        ch.lbar().write(|reg| reg.set_lba(base_address));

        // Empty LLI0.
        ch.br1().write(|w| w.set_bndt(0));

        // Enable linked-list field updates. For 2D items the DMA must also
        // load TR3 and BR2, so UT3/UB2 must be set in the initial LLR to
        // match the 8-word TwoDItem layout (vs the 6-word LinearItem layout).
        ch.llr().write(|w| {
            w.set_ut1(true);
            w.set_ut2(true);
            w.set_ub1(true);
            w.set_usa(true);
            w.set_uda(true);
            #[cfg(gpdma)]
            if is_2d {
                w.set_ut3(true);
                w.set_ub2(true);
            }
            #[cfg(not(gpdma))]
            let _ = is_2d;
            w.set_ull(true);

            // Lower two bits are ignored: 32 bit aligned.
            w.set_la(first_offset >> 2);
        });

        #[cfg(gpdma)]
        if info.dma.is_gpdma() {
            ch.tr3().write(|_| {}); // no address offsets.
        }

        ch.cr().write(|w| {
            w.set_prio(options.priority.into());
            w.set_htie(options.half_transfer_ir);
            w.set_tcie(options.complete_transfer_ir);
            w.set_useie(true);
            w.set_uleie(true);
            w.set_dteie(true);
        });

        let state = &STATE[self.channel as usize];
        state.lli_state.count.store(item_count, Ordering::Relaxed);
        state.lli_state.index.store(0, Ordering::Relaxed);
        state.lli_state.completed.store(0, Ordering::Relaxed);
        state
            .lli_state
            .transfer_count
            .store(total_transfer_count, Ordering::Relaxed)
    }

    /// Starts the channel by enabling it.
    ///
    /// If then channel was suspended (paused) earlier, it stays suspended.
    /// The channel must be unsuspended (resumed) manually if needed.
    fn start(&self) {
        let info = self.info();
        let ch = info.dma.ch(info.num);

        ch.cr().modify(|w| w.set_en(true));
    }

    fn request_pause(&self) {
        let info = self.info();
        let ch = info.dma.ch(info.num);

        ch.cr().modify(|w| w.set_susp(true))
    }

    fn request_resume(&self) {
        let info = self.info();
        let ch = info.dma.ch(info.num);

        ch.cr().modify(|w| {
            w.set_susp(false);
            w.set_en(true);
        });
    }

    fn clear_flags(&self) {
        let info = self.info();
        let ch = info.dma.ch(info.num);

        ch.fcr().write(|w| {
            w.set_dtef(true);
            w.set_htf(true);
            w.set_suspf(true);
            w.set_tcf(true);
            w.set_tof(true);
            w.set_ulef(true);
            w.set_usef(true);
        });

        #[cfg(feature = "low-power")]
        {
            use crate::interrupt::InterruptExt as _;
            info.irq.unpend();
        }
    }

    fn pause_and_wait(&self) {
        self.request_pause();
        while self.is_running() {}
        self.clear_flags();
    }

    /// Resets the channel. The configuration is not preserved.
    ///
    /// Additionally reset causes the channel to unsuspend (resume).
    fn request_reset(&self) {
        let info = self.info();
        let ch = info.dma.ch(info.num);

        self.request_pause();
        while self.is_running() {}

        ch.cr().modify(|w| w.set_reset(true));
        self.clear_flags();
    }

    fn is_running(&self) -> bool {
        let info = self.info();
        let ch = info.dma.ch(info.num);

        let sr = ch.sr().read();

        !sr.suspf() && !sr.idlef()
    }

    fn poll_stop(&self) -> Poll<()> {
        compiler_fence(Ordering::SeqCst);

        if !self.is_running() {
            fence(Ordering::Acquire);

            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// Create a read DMA transfer (peripheral to memory).
    pub unsafe fn read<'a, W: Word>(
        &'a mut self,
        request: Request,
        peri_addr: *mut W,
        buf: &'a mut [W],
        options: TransferOptions,
    ) -> Transfer<'a> {
        self.read_raw(request, peri_addr, buf, options)
    }

    /// Create a read DMA transfer (peripheral to memory), using raw pointers.
    pub unsafe fn read_raw<'a, MW: Word, PW: Word>(
        &'a mut self,
        request: Request,
        peri_addr: *mut PW,
        buf: *mut [MW],
        options: TransferOptions,
    ) -> Transfer<'a> {
        let mem_len = buf.len();
        assert!(mem_len > 0 && mem_len <= 0xFFFF);

        let dma_write = dcache::DmaWrite::new(buf);

        self.configure(
            request,
            Dir::PeripheralToMemory,
            peri_addr as *const u32,
            buf as *mut MW as *mut u32,
            false,
            true,
            PW::size(),
            MW::size(),
            mem_len,
            options,
        );
        self.start();

        Transfer {
            _wake_guard: WakeGuard::new(PowerMode::Sleep),
            channel: self.reborrow(),
            dma_write,
        }
    }

    /// Create a read DMA transfer (peripheral to memory), writing the same value repeatedly.
    pub unsafe fn read_raw_repeated<'a, MW: Word, PW: Word>(
        &'a mut self,
        request: Request,
        repeated: *mut MW,
        count: usize,
        peri_addr: *mut PW,
        options: TransferOptions,
    ) -> Transfer<'a> {
        assert!(count > 0 && count <= 0xFFFF);

        // `repeated` is a sink nobody reads: no cache maintenance.

        self.configure(
            request,
            Dir::PeripheralToMemory,
            peri_addr as *const u32,
            repeated as *mut MW as *mut u32,
            false,
            false,
            PW::size(),
            MW::size(),
            count,
            options,
        );
        self.start();
        Transfer {
            _wake_guard: WakeGuard::new(PowerMode::Sleep),
            channel: self.reborrow(),
            dma_write: dcache::DmaWrite::none(),
        }
    }

    /// Create a write DMA transfer (memory to peripheral).
    pub unsafe fn write<'a, MW: Word, PW: Word>(
        &'a mut self,
        request: Request,
        buf: &'a [MW],
        peri_addr: *mut PW,
        options: TransferOptions,
    ) -> Transfer<'a> {
        self.write_raw(request, buf, peri_addr, options)
    }

    /// Create a write DMA transfer (memory to peripheral), using raw pointers.
    pub unsafe fn write_raw<'a, MW: Word, PW: Word>(
        &'a mut self,
        request: Request,
        buf: *const [MW],
        peri_addr: *mut PW,
        options: TransferOptions,
    ) -> Transfer<'a> {
        let mem_len = buf.len();
        assert!(mem_len > 0 && mem_len <= 0xFFFF);

        dcache::clean(buf);

        self.configure(
            request,
            Dir::MemoryToPeripheral,
            buf as *const MW as *const u32,
            peri_addr as *mut u32,
            true,
            false,
            MW::size(),
            PW::size(),
            mem_len,
            options,
        );
        self.start();

        Transfer {
            _wake_guard: WakeGuard::new(PowerMode::Sleep),
            channel: self.reborrow(),
            dma_write: dcache::DmaWrite::none(),
        }
    }

    /// Create a write DMA transfer (memory to peripheral), writing the same value repeatedly.
    pub unsafe fn write_repeated<'a, MW: Word, PW: Word>(
        &'a mut self,
        request: Request,
        repeated: &'a MW,
        count: usize,
        peri_addr: *mut PW,
        options: TransferOptions,
    ) -> Transfer<'a> {
        assert!(count > 0 && count <= 0xFFFF);

        dcache::clean_value(repeated);

        self.configure(
            request,
            Dir::MemoryToPeripheral,
            repeated as *const MW as *const u32,
            peri_addr as *mut u32,
            false,
            false,
            MW::size(),
            PW::size(),
            count,
            options,
        );
        self.start();

        Transfer {
            _wake_guard: WakeGuard::new(PowerMode::Sleep),
            channel: self.reborrow(),
            dma_write: dcache::DmaWrite::none(),
        }
    }

    /// Create a linked-list DMA transfer.
    ///
    /// Works with both linear (`Table<LinearItem, N>`) and 2D
    /// (`Table<TwoDItem, N>`) tables. When a 2D table is used, the channel
    /// must support 2D addressing or this will panic.
    pub unsafe fn linked_list<'a, T: LinkedListItem, const N: usize>(
        &'a mut self,
        table: &'a mut Table<T, N>,
        options: TransferOptions,
    ) -> LinkedListTransfer<'a> {
        #[cfg(gpdma2d)]
        if T::IS_2D {
            assert!(
                self.info().supports_2d,
                "2D linked-list transfers require a 2D-capable channel (check RM for your chip)"
            );
        }

        self.set_trigger_sources(table);

        // The DMA reads the items from memory. What they point to is the caller's to maintain.
        dcache::clean_value(table);

        self.configure_linked_list_raw(
            table.base_address(),
            table.offset_address(0),
            N,
            table.transfer_count(),
            options,
            T::IS_2D,
        );
        self.start();

        LinkedListTransfer {
            _wake_guard: WakeGuard::new(PowerMode::Sleep),
            channel: self.reborrow(),
        }
    }

    /// Reconfigure and restart a linked-list transfer from item[0].
    ///
    /// Resets the channel, clears all flags, reconfigures LBAR/BR1/LLR/CR
    /// from the table and options, and re-enables the channel. This is
    /// intended for use cases that need to restart the same linked-list
    /// chain from the beginning.
    ///
    /// Works with both linear and 2D tables. When a 2D table is used, the
    /// channel must support 2D addressing or this will panic.
    ///
    /// # Safety
    ///
    /// The caller must ensure that no other code is concurrently accessing
    /// the channel registers, and that the `table` remains valid for the
    /// duration of the transfer.
    pub unsafe fn restart_linked_list<T: LinkedListItem, const N: usize>(
        &self,
        table: &mut Table<T, N>,
        options: TransferOptions,
    ) {
        #[cfg(gpdma2d)]
        if T::IS_2D {
            assert!(
                self.info().supports_2d,
                "2D linked-list transfers require a 2D-capable channel (check RM for your chip)"
            );
        }

        self.set_trigger_sources(table);

        // The DMA reads the items from memory. What they point to is the caller's to maintain.
        dcache::clean_value(table);

        self.configure_linked_list_raw(
            table.base_address(),
            table.offset_address(0),
            N,
            table.transfer_count(),
            options,
            T::IS_2D,
        );
        self.start();
    }
}

/// Linked-list DMA transfer.
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct LinkedListTransfer<'a> {
    channel: Channel<'a>,
    _wake_guard: WakeGuard,
}

impl<'a> LinkedListTransfer<'a> {
    /// Request the transfer to pause, keeping the existing configuration for this channel.
    ///
    /// To resume the transfer, call [`request_resume`](Self::request_resume) again.
    /// This doesn't immediately stop the transfer, you have to wait until [`is_running`](Self::is_running) returns false.
    pub fn request_pause(&mut self) {
        self.channel.request_pause()
    }

    /// Request the transfer to resume after having been paused.
    pub fn request_resume(&mut self) {
        self.channel.request_resume()
    }

    /// Request the DMA to reset.
    ///
    /// The configuration for this channel will **not be preserved**. If you need to restart the transfer
    /// at a later point with the same configuration, see [`request_pause`](Self::request_pause) instead.
    pub fn request_reset(&mut self) {
        self.channel.request_reset()
    }

    /// Return whether this transfer is still running.
    ///
    /// If this returns `false`, it can be because either the transfer finished, or
    /// it was requested to stop early with [`request_pause`](Self::request_pause).
    pub fn is_running(&mut self) -> bool {
        self.channel.is_running()
    }

    /// Whether a trigger was lost because the previous one was still being served (`TOF`).
    pub fn trigger_overrun(&self) -> bool {
        let info = self.channel.info();
        info.dma.ch(info.num).sr().read().tof()
    }

    /// Clear the trigger overrun flag.
    pub fn clear_trigger_overrun(&self) {
        let info = self.channel.info();
        info.dma.ch(info.num).fcr().write(|w| w.set_tof(true));
    }

    /// Items completed since the transfer started, wrapping.
    ///
    /// Counted on transfer-complete interrupts: needs [`TransferOptions::complete_transfer_ir`]
    /// and one per item, as linear items with [`TransferCompleteMode::EachBlock`] raise.
    pub fn completed_items(&self) -> usize {
        STATE[self.channel.channel as usize]
            .lli_state
            .completed
            .load(Ordering::Acquire)
    }

    /// Wait until [`completed_items`](Self::completed_items) differs from `seen` or the transfer
    /// stops. Returns the count.
    pub async fn wait_completed_items(&mut self, seen: usize) -> usize {
        core::future::poll_fn(|cx| {
            // Register before reading, so a completion in between still wakes.
            STATE[self.channel.channel as usize].waker.register(cx.waker());
            let completed = self.completed_items();
            if completed != seen || !self.is_running() {
                Poll::Ready(completed)
            } else {
                Poll::Pending
            }
        })
        .await
    }

    /// Gets the total remaining transfers for the channel
    /// Note: this will be zero for transfers that completed without cancellation.
    pub fn get_remaining_transfers(&self) -> u16 {
        self.channel.get_remaining_transfers()
    }

    /// Blocking wait until the transfer finishes.
    pub fn blocking_wait(mut self) {
        while self.is_running() {}

        // "Subsequent reads and writes cannot be moved ahead of preceding reads."
        fence(Ordering::SeqCst);

        core::mem::forget(self);
    }
}

impl<'a> Drop for LinkedListTransfer<'a> {
    fn drop(&mut self) {
        self.request_reset();
        while self.is_running() {}

        // "Subsequent reads and writes cannot be moved ahead of preceding reads."
        fence(Ordering::SeqCst);
    }
}

impl<'a> Unpin for LinkedListTransfer<'a> {}
impl<'a> Future for LinkedListTransfer<'a> {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let state = &STATE[self.channel.channel as usize];
        state.waker.register(cx.waker());

        if self.is_running() {
            Poll::Pending
        } else {
            fence(Ordering::Acquire);

            Poll::Ready(())
        }
    }
}

/// DMA transfer.
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct Transfer<'a> {
    channel: Channel<'a>,
    _wake_guard: WakeGuard,
    /// The memory the DMA writes: dropped from the D-cache once it's done. Dropped after
    /// [`Drop::drop`] stopped the channel.
    dma_write: dcache::DmaWrite,
}

impl<'a> Transfer<'a> {
    /// Whether the channel has written all it has read. Pausing it earlier leaves the rest in its
    /// FIFO, though [`get_remaining_transfers`](Self::get_remaining_transfers) has it as transferred.
    #[allow(dead_code)]
    pub(crate) fn fifo_empty(&self) -> bool {
        let info = self.channel.info();
        info.dma.ch(info.num).sr().read().fifol() == 0
    }

    /// Request the transfer to pause, keeping the existing configuration for this channel.
    /// To restart the transfer, call [`start`](Self::start) again.
    ///
    /// This doesn't immediately stop the transfer, you have to wait until [`is_running`](Self::is_running) returns false.
    pub fn request_pause(&mut self) {
        self.channel.request_pause()
    }

    /// Request the transfer to resume after being suspended.
    pub fn request_resume(&mut self) {
        self.channel.request_resume()
    }

    /// Request the DMA to reset.
    ///
    /// The configuration for this channel will **not be preserved**. If you need to restart the transfer
    /// at a later point with the same configuration, see [`request_pause`](Self::request_pause) instead.
    pub fn request_reset(&mut self) {
        self.channel.request_reset()
    }

    /// Return whether this transfer is still running.
    ///
    /// If this returns `false`, it can be because either the transfer finished, or
    /// it was requested to stop early with [`request_pause`](Self::request_pause).
    pub fn is_running(&mut self) -> bool {
        self.channel.is_running()
    }

    /// Gets the total remaining transfers for the channel
    /// Note: this will be zero for transfers that completed without cancellation.
    pub fn get_remaining_transfers(&self) -> u16 {
        self.channel.get_remaining_transfers()
    }

    /// Blocking wait until the transfer finishes.
    pub fn blocking_wait(mut self) {
        while self.is_running() {}

        // "Subsequent reads and writes cannot be moved ahead of preceding reads."
        fence(Ordering::SeqCst);
        self.dma_write.finish();

        core::mem::forget(self);
    }

    pub(crate) unsafe fn unchecked_extend_lifetime(self) -> Transfer<'static> {
        unsafe { core::mem::transmute(self) }
    }
}

impl<'a> Drop for Transfer<'a> {
    fn drop(&mut self) {
        self.request_reset();
        while self.is_running() {}

        // "Subsequent reads and writes cannot be moved ahead of preceding reads."
        fence(Ordering::SeqCst);
    }
}

impl<'a> Unpin for Transfer<'a> {}
impl<'a> Future for Transfer<'a> {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let state = &STATE[self.channel.channel as usize];
        state.waker.register(cx.waker());

        compiler_fence(Ordering::SeqCst);
        if self.is_running() {
            Poll::Pending
        } else {
            fence(Ordering::Acquire);
            self.dma_write.finish();

            Poll::Ready(())
        }
    }
}
