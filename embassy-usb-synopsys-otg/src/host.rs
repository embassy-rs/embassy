//! USB Host mode driver for Synopsys DWC2 OTG controllers.

use core::cell::UnsafeCell;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::task::Poll;

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::waitqueue::AtomicWaker;
use embassy_usb_driver::host::{
    AddressSet, DeviceEvent, HostError, PipeError, SplitInfo, SplitSpeed, TimeoutConfig, UsbHostAllocator,
    UsbHostController, UsbPipe, pipe,
};
use embassy_usb_driver::{EndpointInfo, EndpointType, Speed};
use portable_atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering};

use crate::otg_v1::{Otg, vals};
use crate::{PhyType, SharedRawMutex};

// Per-channel event flags, OR'd into an AtomicU16 mailbox by the ISR.
const EV_XFRC: u16 = 1 << 0;
const EV_STALL: u16 = 1 << 1;
const EV_NAK: u16 = 1 << 2;
const EV_NYET: u16 = 1 << 3;
const EV_TXERR: u16 = 1 << 4;
const EV_BBERR: u16 = 1 << 5;
const EV_FRMOR: u16 = 1 << 6;
const EV_DTERR: u16 = 1 << 7;
const EV_CHH: u16 = 1 << 8;
const EV_DISCONNECT: u16 = 1 << 9;
/// A multi-packet IN transfer needs its next IN request posted, and the request queue was full.
const EV_REARM: u16 = 1 << 10;
/// A received packet didn't fit in the buffer.
const EV_OVERFLOW: u16 = 1 << 11;

/// HCINT.NYET bit (not exposed by the PAC struct).
const HCINT_NYET_MASK: u32 = 1 << 6;

enum ChannelEvent {
    None,
    /// No valid response: timeout, CRC or bit stuffing error.
    XactErr,
    Complete,
    Nak,
    Nyet,
    Halted,
    Error(PipeError),
}

// Port event bitflags (OR'd together, not mutually exclusive).
const PORT_EVENT_CONNECTED: u8 = 1 << 0;
const PORT_EVENT_DISCONNECTED: u8 = 1 << 1;
const PORT_EVENT_ENABLED: u8 = 1 << 2;
const PORT_EVENT_OVERCURRENT: u8 = 1 << 3;

/// Per-channel state for interrupt communication.
struct ChannelState {
    waker: AtomicWaker,
    /// Accumulated `EV_*` event flags.
    result: AtomicU16,
    /// Buffer pointer for RX FIFO reads.
    rx_buffer: UnsafeCell<*mut u8>,
    /// Number of bytes received into the buffer.
    rx_count: UnsafeCell<usize>,
    /// Buffer capacity.
    rx_capacity: UnsafeCell<usize>,
    allocated: AtomicBool,
    /// The channel's task waits for a SOF.
    wait_sof: AtomicBool,
}

// SAFETY: Buffer access is synchronized between ISR and poll_fn via result atomic.
unsafe impl Send for ChannelState {}
unsafe impl Sync for ChannelState {}

struct HostStateFields {
    port_waker: AtomicWaker,
    port_event: AtomicU8,
    port_speed: AtomicU8,
    device_generation: [AtomicU8; 128],
}

/// Storage object for USB host driver state. Create one per OTG instance.
pub struct HostStateStorage<const CH_COUNT: usize, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    channels: [ChannelState; CH_COUNT],
    fields: HostStateFields,
    mutex: M,
}

impl<const CH_COUNT: usize, M> HostStateStorage<CH_COUNT, M>
where
    M: SharedRawMutex,
{
    /// Create a new host state.
    pub const fn new(mutex: M) -> Self {
        Self {
            channels: [const {
                ChannelState {
                    waker: AtomicWaker::new(),
                    result: AtomicU16::new(0),
                    rx_buffer: UnsafeCell::new(core::ptr::null_mut()),
                    rx_count: UnsafeCell::new(0),
                    rx_capacity: UnsafeCell::new(0),
                    allocated: AtomicBool::new(false),
                    wait_sof: AtomicBool::new(false),
                }
            }; CH_COUNT],
            fields: HostStateFields {
                port_waker: AtomicWaker::new(),
                port_event: AtomicU8::new(0),
                port_speed: AtomicU8::new(0),
                device_generation: [const { AtomicU8::new(0) }; 128],
            },
            mutex,
        }
    }

    /// Borrow this [`HostStateStorage`] as a [`HostState`] for [`OtgHostInstance`].
    pub fn as_host_state(&self) -> HostState<'_, M> {
        HostState {
            channels: self.channels.as_slice(),
            fields: &self.fields,
            mutex: self.mutex.share(),
        }
    }
}

/// Type-erased view of [`HostState`] for [`OtgHostInstance`], [`OtgHost`], [`on_host_interrupt`], and pipes.
///
/// Build from [`HostState::as_host_state`].
pub struct HostState<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    channels: &'d [ChannelState],
    fields: &'d HostStateFields,
    mutex: M,
}

impl<'d, M> Clone for HostState<'d, M>
where
    M: SharedRawMutex,
{
    fn clone(&self) -> Self {
        Self {
            channels: self.channels,
            fields: self.fields,
            mutex: self.mutex.share(),
        }
    }
}

impl<'d, M> HostState<'d, M>
where
    M: SharedRawMutex,
{
    /// Returns the number of host channels supported by this state.
    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }
}

/// Hardware-dependent host configuration.
pub struct OtgHostInstance<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    /// The USB peripheral registers.
    pub regs: Otg,
    /// Shared host driver state from [`HostState::as_host_state`].
    pub state: HostState<'d, M>,
    /// FIFO depth in words.
    pub fifo_depth_words: u16,
    /// The PHY type.
    pub phy_type: PhyType,
}

impl<'d, M> Clone for OtgHostInstance<'d, M>
where
    M: SharedRawMutex,
{
    fn clone(&self) -> Self {
        Self {
            regs: self.regs,
            state: self.state.clone(),
            fifo_depth_words: self.fifo_depth_words,
            phy_type: self.phy_type,
        }
    }
}

/// Handle host-mode interrupts.
///
/// # Safety
/// Must be called from the USB OTG interrupt handler when the controller is in host mode.
pub unsafe fn on_host_interrupt<M>(r: Otg, state: &HostState<'_, M>)
where
    M: SharedRawMutex,
{
    let gintsts = r.gintsts().read();
    let ch_count = state.channels.len();

    // Clear SOF interrupt immediately to avoid flooding.
    if gintsts.sof() {
        r.gintsts().write(|w| w.set_sof(true));
        for ch in state.channels {
            if ch.wait_sof.swap(false, Ordering::AcqRel) {
                ch.waker.wake();
            }
        }
    }

    // Host port interrupt
    if gintsts.hprtint() {
        let hprt = r.hprt().read();

        if hprt.pcdet() {
            // Port connect detected
            state
                .fields
                .port_event
                .fetch_or(PORT_EVENT_CONNECTED, Ordering::Release);
            state.fields.port_waker.wake();
        }

        if hprt.penchng() {
            if hprt.pena() {
                // Port enabled - read speed
                let speed = match hprt.pspd() {
                    0b00 => 2, // High speed
                    0b01 => 0, // Full speed
                    0b10 => 1, // Low speed
                    _ => 0,    // Default to full speed
                };
                state.fields.port_speed.store(speed, Ordering::Release);
                state.fields.port_event.fetch_or(PORT_EVENT_ENABLED, Ordering::Release);
            } else {
                // Port disabled
                state
                    .fields
                    .port_event
                    .fetch_or(PORT_EVENT_DISCONNECTED, Ordering::Release);
            }
            state.fields.port_waker.wake();
        }

        if hprt.pocchng() {
            if hprt.poca() {
                state
                    .fields
                    .port_event
                    .fetch_or(PORT_EVENT_OVERCURRENT, Ordering::Release);
                state.fields.port_waker.wake();
            }
        }

        // Clear W1C bits by writing back only the status bits, preserving non-W1C fields.
        // HPRT W1C safety: we must NOT write 1 to pena (would disable port).
        hprt_clear_interrupts(r);
    }

    // Disconnect interrupt
    if gintsts.discint() {
        r.gintsts().write(|w| w.set_discint(true)); // clear
        state
            .fields
            .port_event
            .fetch_or(PORT_EVENT_DISCONNECTED, Ordering::Release);
        state.fields.port_waker.wake();
    }

    // RX FIFO non-empty (IN data received)
    while r.gintsts().read().rxflvl() {
        let status = r.grxstsp().read();
        let ch_num = status.epnum() as usize; // In host mode, epnum field is channel number
        let len = status.bcnt() as usize;
        trace!(
            "otg-host: rxfifo ch={} pktsts={} bcnt={} dpid={}",
            ch_num,
            status.pktstsh().to_bits(),
            len,
            status.dpid().to_bits(),
        );

        if ch_num >= ch_count {
            // Discard unexpected data
            let words = (len + 3) / 4;
            for _ in 0..words {
                r.fifo(0).read();
            }
            continue;
        }

        match status.pktstsh() {
            vals::Pktstsh::IN_DATA_RX => {
                // Read data from FIFO into channel buffer
                let ch_state = &state.channels[ch_num];
                let buf_ptr = unsafe { *ch_state.rx_buffer.get() };
                let count = unsafe { *ch_state.rx_count.get() };
                let capacity = unsafe { *ch_state.rx_capacity.get() };

                let available = capacity.saturating_sub(count);
                let to_copy = len.min(available);

                if !buf_ptr.is_null() && to_copy > 0 {
                    let dst = unsafe { buf_ptr.add(count) };
                    let mut remaining = to_copy;
                    let mut offset = 0;
                    while remaining >= 4 {
                        let word = r.fifo(0).read().0;
                        unsafe {
                            core::ptr::copy_nonoverlapping(word.to_ne_bytes().as_ptr(), dst.add(offset), 4);
                        }
                        offset += 4;
                        remaining -= 4;
                    }
                    if remaining > 0 {
                        let word = r.fifo(0).read().0;
                        unsafe {
                            core::ptr::copy_nonoverlapping(word.to_ne_bytes().as_ptr(), dst.add(offset), remaining);
                        }
                    }
                    unsafe {
                        *ch_state.rx_count.get() = count + to_copy;
                    }

                    // Discard any remaining bytes we couldn't store (buffer was smaller than packet)
                    if to_copy < len {
                        ch_state.result.fetch_or(EV_OVERFLOW, Ordering::Release);
                        ch_state.waker.wake();
                        // We already read ceil(to_copy/4) words; drain the rest.
                        let words_read = (to_copy + 3) / 4;
                        let total_words = (len + 3) / 4;
                        for _ in words_read..total_words {
                            r.fifo(0).read();
                        }
                    }
                } else {
                    // Discard all data if buffer full or null
                    if !buf_ptr.is_null() && len > 0 {
                        ch_state.result.fetch_or(EV_OVERFLOW, Ordering::Release);
                        ch_state.waker.wake();
                    }
                    let words = (len + 3) / 4;
                    for _ in 0..words {
                        r.fifo(0).read();
                    }
                }
            }
            vals::Pktstsh::IN_DATA_DONE | vals::Pktstsh::DATA_TOGGLE_ERR | vals::Pktstsh::CHANNEL_HALTED => {
                // These don't have FIFO data to read
            }
            _ => {
                // Unknown status, discard any data
                let words = (len + 3) / 4;
                for _ in 0..words {
                    r.fifo(0).read();
                }
            }
        }

        // Slave-mode multi-packet IN quirk: after each received data packet
        // the DWC2 core dequeues this channel from its transaction scheduler
        // even though HCCHAR.CHENA stays at 1 and HCTSIZ.PKTCNT > 0. Writing
        // CHENA=1 again re-queues the channel for the next IN token. Without
        // this, multi-packet bulk/interrupt IN transfers stop after the
        // first packet. In DMA modes the core self-schedules; STM32 OTG
        // runs in slave mode so software must re-arm per packet.
        //
        // Each re-arm posts a request, which needs a free entry in the request queue
        // (RM0090 §35.6.4). When there is none, the channel's task posts it when there is.
        if ch_num < ch_count && matches!(status.pktstsh(), vals::Pktstsh::IN_DATA_RX) {
            let hctsiz = r.hctsiz(ch_num).read();
            if hctsiz.pktcnt() > 0 {
                if queue_space(r, ch_num) > 0 {
                    r.hcchar(ch_num).modify(|w| {
                        w.set_chena(true);
                        w.set_chdis(false);
                    });
                } else {
                    state.channels[ch_num].result.fetch_or(EV_REARM, Ordering::Release);
                    state.channels[ch_num].waker.wake();
                }
            }
        }
    }

    // Host channel interrupts
    if gintsts.hcint() {
        let haint = r.haint().read().haint();

        for ch in 0..ch_count {
            if haint & (1 << ch) != 0 {
                let hcint = r.hcint(ch).read();

                // Accumulate every bit; NAK and the auto-halt CHH can co-occur.
                let mut events: u16 = 0;
                if hcint.xfrc() {
                    events |= EV_XFRC;
                }
                if hcint.stall() {
                    events |= EV_STALL;
                }
                if hcint.bberr() {
                    events |= EV_BBERR;
                }
                if hcint.txerr() {
                    events |= EV_TXERR;
                }
                if hcint.dterr() {
                    events |= EV_DTERR;
                }
                if hcint.frmor() {
                    events |= EV_FRMOR;
                }
                if hcint.0 & HCINT_NYET_MASK != 0 {
                    events |= EV_NYET;
                }
                if hcint.nak() {
                    events |= EV_NAK;
                }
                if hcint.chh() {
                    events |= EV_CHH;
                }

                trace!(
                    "otg-host: hcint ch={} raw={:#010x} -> events={:#06x}",
                    ch, hcint.0, events
                );

                // Clear all channel interrupts
                r.hcint(ch).write_value(hcint);

                if events != 0 {
                    state.channels[ch].result.fetch_or(events, Ordering::Release);
                    state.channels[ch].waker.wake();
                }
            }
        }
    }
}

/// Free entries in the request queue that channel `ch`'s transactions go to.
///
/// In slave mode, enabling an IN channel, disabling a channel, and writing an OUT packet to the
/// TX FIFO each post a request, which is lost if the queue is full.
fn queue_space(r: Otg, ch: usize) -> usize {
    match r.hcchar(ch).read().eptyp() {
        vals::Eptyp::INTERRUPT | vals::Eptyp::ISOCHRONOUS => r.hptxsts().read().ptxqsav() as usize,
        _ => r.hnptxsts().read().nptqxsav() as usize,
    }
}

/// Clear HPRT W1C interrupt bits without accidentally clearing pena.
fn hprt_clear_interrupts(r: Otg) {
    // Read current value, then write back with W1C status bits set and pena cleared
    // to avoid accidentally disabling the port.
    r.hprt().modify(|w| {
        // Clear the W1C status bits
        let pcdet = w.pcdet();
        let penchng = w.penchng();
        let pocchng = w.pocchng();

        // First, clear all W1C bits to 0 (don't accidentally clear them)
        w.set_pcdet(false);
        w.set_penchng(false);
        w.set_pocchng(false);
        w.set_pena(false); // NEVER write 1 to pena (it would disable the port)

        // Now set only the ones that were actually set (to clear them)
        w.set_pcdet(pcdet);
        w.set_penchng(penchng);
        w.set_pocchng(pocchng);
    });
}

/// Read HPRT for modification, masking W1C bits to prevent accidental clears.
fn hprt_read_safe(r: Otg) -> u32 {
    let val = r.hprt().read().0;
    // Mask out W1C bits: pcdet(1), penchng(3), pena(2), pocchng(5)
    val & !(0x2E)
}

/// USB OTG Host Driver.
pub struct OtgHost<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    instance: OtgHostInstance<'d, M>,
    inited: bool,
}

impl<'d, M> OtgHost<'d, M>
where
    M: SharedRawMutex,
{
    /// Create a new OTG host driver.
    pub fn new(instance: OtgHostInstance<'d, M>) -> Self {
        Self {
            instance,
            inited: false,
        }
    }

    /// Waits until a connection has been stable for 100 ms (USB 2.0 §7.1.7.3, TATTDB).
    ///
    /// A device can bounce on the contacts as it is plugged in, and the host must not reset the port
    /// before that settles. Any connect or disconnect event during the 100 ms restarts the wait.
    ///
    /// Returns `false` if the device is gone at the end of it.
    async fn wait_connection_stable(&mut self) -> bool {
        const T_ATTDB_MS: u64 = 100;
        let state = &self.instance.state;
        loop {
            embassy_time::Timer::after_millis(T_ATTDB_MS).await;

            let events = state
                .fields
                .port_event
                .fetch_and(!(PORT_EVENT_CONNECTED | PORT_EVENT_DISCONNECTED), Ordering::AcqRel);
            let settled = events & (PORT_EVENT_CONNECTED | PORT_EVENT_DISCONNECTED) == 0;

            if self.instance.regs.hprt().read().pcsts() {
                if settled {
                    return true;
                }
                // The line changed, so the 100 ms starts over.
                continue;
            }

            // The device is gone. This function consumed the port event above, so hand the
            // disconnect back: `wait_for_device_event` is what wakes the channels with
            // `EV_DISCONNECT`, and it has to see this to wake a transfer that was in flight.
            // Swallowing it here would leave that transfer waiting for some later disconnect.
            state
                .fields
                .port_event
                .fetch_or(PORT_EVENT_DISCONNECTED, Ordering::Release);
            state.fields.port_waker.wake();
            return false;
        }
    }

    async fn configure_as_host(&self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        // Wait for AHB bus to be idle before configuring registers.
        while !r.grstctl().read().ahbidl() {}

        // Configure GCCFG for host mode based on core version.
        // The register layout varies across DWC2 revisions; use CID to select.
        let core_id = r.cid().read().0;
        match core_id {
            0x0000_1000 | 0x0000_1100 | 0x0000_1200 => {
                // v1 cores (STM32F2/F4): power up internal transceiver, disable VBUS sensing.
                r.gccfg_v1().modify(|w| {
                    w.set_pwrdwn(phy_type.internal());
                    w.set_novbussens(true);
                    w.set_vbusasen(false);
                    w.set_vbusbsen(false);
                });
            }
            0x0000_2000 | 0x0000_2100 | 0x0000_2300 | 0x0000_3000 | 0x0000_3100 => {
                // v2/v3 cores (STM32F446/H7): power up PHY, disable VBUS detection.
                r.gccfg_v2().modify(|w| {
                    w.set_pwrdwn(phy_type.internal() && !phy_type.high_speed());
                    w.set_phyhsen(phy_type.internal() && phy_type.high_speed());
                    w.set_vbden(false);
                });
            }
            0x0000_5000 | 0x0000_6100 => {
                // v5 cores (STM32U5/WBA): enable host pull-downs, clear VBUS override.
                r.gccfg_v3().modify(|w| {
                    w.set_forcehostpd(true);
                    w.set_vbvaloval(false);
                    w.set_vbvaloven(false);
                });
            }
            _ => {} // Unknown core; rely on HAL-layer configuration.
        }

        r.gusbcfg().modify(|w| {
            // Force host mode
            w.set_fhmod(true);
            w.set_fdmod(false);
            // Enable internal full-speed PHY
            w.set_physel(phy_type.internal() && !phy_type.high_speed());
        });

        // Wait for host mode to take effect. The RM says at least 25ms, but it can take
        // longer (~63ms measured on STM32F429 OTG_HS). Host registers must not be accessed
        // before this, writes to them are lost.
        while !r.gintsts().read().cmod() {
            embassy_time::Timer::after_millis(1).await;
        }
    }

    fn init_host(&self) {
        let r = self.instance.regs;

        // Ensure PHY clock is running (clear any power/clock gating).
        r.pcgcctl().write_value(Default::default());

        // Configure HCFG: set PHY clock.
        // fslspcs=0: 30/60 MHz (HS PHY); fslspcs=1: 48 MHz (FS PHY).
        r.hcfg().modify(|w| {
            w.set_fslspcs(if self.instance.phy_type.high_speed() { 0 } else { 1 });
        });

        // Configure FIFO sizes for host mode:
        // RX FIFO: half of total
        // Non-periodic TX FIFO: quarter
        // Periodic TX FIFO: quarter
        let total = self.instance.fifo_depth_words;
        let rx_size = total / 2;
        let nptx_size = total / 4;
        let ptx_size = total - rx_size - nptx_size;

        self.instance.state.mutex.lock(|| {
            r.grxfsiz().modify(|w| w.set_rxfd(rx_size));

            // Non-periodic TX FIFO (used for control and bulk OUT)
            r.hnptxfsiz().write(|w| {
                w.set_sa(rx_size);
                w.set_fd(nptx_size);
            });

            // Periodic TX FIFO (used for interrupt and isochronous)
            r.hptxfsiz().write(|w| {
                w.set_sa(rx_size + nptx_size);
                w.set_fd(ptx_size);
            });

            // Flush all FIFOs
            r.grstctl().write(|w| {
                w.set_rxfflsh(true);
                w.set_txfflsh(true);
                w.set_txfnum(0x10); // Flush all TX FIFOs
            });
        });

        // Wait for flush to complete
        while {
            let x = r.grstctl().read();
            x.rxfflsh() || x.txfflsh()
        } {}

        // Power the port
        let safe_val = hprt_read_safe(r);
        r.hprt().write(|w| {
            w.0 = safe_val;
            w.set_ppwr(true);
        });

        // Clear all pending interrupts
        r.gintsts().write_value(crate::otg_v1::regs::Gintsts(0xFFFF_FFFF));

        // Enable host-mode interrupts
        r.gintmsk().write(|w| {
            w.set_prtim(true); // Port interrupt
            w.set_hcim(true); // Host channel interrupt
            w.set_discint(true); // Disconnect interrupt
            w.set_rxflvlm(true); // RX FIFO non-empty
            w.set_sofm(true); // SOF required for periodic (interrupt/isochronous) transfers
        });

        // Enable global interrupt
        r.gahbcfg().write(|w| {
            w.set_gint(true);
        });
    }
}

/// Pipe allocator handle for [`OtgHost`].
///
/// Obtained from [`UsbHostController::allocator`]. Holds only handles to the
/// controller's `'d`-borrowed state, so it can be freely cloned and retained by
/// class drivers independently of the controller's `&mut` borrow.
pub struct OtgHostAllocator<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    regs: Otg,
    state: HostState<'d, M>,
    phy_type: PhyType,
}

impl<'d, M> Clone for OtgHostAllocator<'d, M>
where
    M: SharedRawMutex,
{
    fn clone(&self) -> Self {
        Self {
            regs: self.regs,
            state: self.state.clone(),
            phy_type: self.phy_type,
        }
    }
}

impl<'d, M> UsbHostAllocator<'d> for OtgHostAllocator<'d, M>
where
    M: SharedRawMutex + 'd,
{
    type Pipe<T: pipe::Type, D: pipe::Direction> = Channel<'d, T, D, M>;

    fn device_removed(&self, addrs: AddressSet) {
        for addr in addrs {
            self.state.fields.device_generation[addr as usize].fetch_add(1, Ordering::AcqRel);
        }
        for ch in self.state.channels {
            if ch.allocated.load(Ordering::Acquire) {
                ch.waker.wake();
            }
        }
    }

    fn alloc_pipe<T: pipe::Type, D: pipe::Direction>(
        &self,
        addr: u8,
        endpoint: &EndpointInfo,
        split: Option<SplitInfo>,
    ) -> Result<Self::Pipe<T, D>, HostError> {
        if endpoint.additional_transactions != 0 {
            return Err(HostError::Other("high-speed additional transactions not supported"));
        }

        let ep_number = endpoint.addr.index() as u8;
        let max_packet_size = endpoint.max_packet_size;
        if max_packet_size == 0
            || !crate::valid_max_packet_size(T::ep_type(), max_packet_size, self.phy_type.high_speed())
        {
            return Err(HostError::Other("packet size exceeds controller speed limit"));
        }

        // Read root-port speed from port_speed atomic (stored by ISR)
        let speed_code = self.state.fields.port_speed.load(Ordering::Acquire);

        let is_low_speed = match split {
            // Behind a hub the root port reports the *hub's* speed, so the
            // target device's speed has to come from the split metadata.
            Some(_) if speed_code == 2 => {
                // A high-speed root port reaches LS/FS devices only through
                // real split transactions (HCSPLT plus start/complete-split
                // scheduling), which this driver does not implement. Fail
                // loudly instead of emitting tokens the device can't see.
                return Err(HostError::Other("high-speed split transactions not supported"));
            }
            Some(split) => split.device_speed() == SplitSpeed::Low,
            None => speed_code == 1,
        };

        let max_ch = self.state.channels.len();
        // Find a free channel using atomic CAS
        for i in 0..max_ch {
            if self.state.channels[i]
                .allocated
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                self.state.channels[i].result.store(0, Ordering::Release);

                return Ok(Channel {
                    regs: self.regs,
                    state: self.state.clone(),
                    index: i,
                    device_address: addr,
                    device_generation: self.state.fields.device_generation[addr as usize].load(Ordering::Acquire),
                    ep_number,
                    max_packet_size,
                    interval_frames: endpoint.interval.frames().clamp(1, FRAME_MASK as u32 / 2) as u16,
                    next_frame: None,
                    is_low_speed,
                    data_toggle: false,
                    toggle_lost: false,
                    timeout: TimeoutConfig::default(),
                    phantom: PhantomData,
                });
            }
        }

        Err(HostError::OutOfPipes)
    }
}

impl<'d, M> UsbHostController<'d> for OtgHost<'d, M>
where
    M: SharedRawMutex + 'd,
{
    type Allocator = OtgHostAllocator<'d, M>;

    fn max_speed(&self) -> Option<Speed> {
        Some(if self.instance.phy_type.high_speed() {
            Speed::High
        } else {
            Speed::Full
        })
    }

    fn allocator(&self) -> Self::Allocator {
        OtgHostAllocator {
            regs: self.instance.regs,
            state: self.instance.state.clone(),
            phy_type: self.instance.phy_type,
        }
    }

    async fn wait_for_device_event(&mut self) -> DeviceEvent {
        // Lazily initialize the host hardware on first call.
        if !self.inited {
            self.configure_as_host().await;
            self.init_host();
            self.inited = true;
        }

        loop {
            // Wait for CONNECTED or DISCONNECTED event.
            let event = poll_fn(|cx| {
                let state = &self.instance.state;
                state.fields.port_waker.register(cx.waker());

                let ev = state.fields.port_event.load(Ordering::Acquire);
                if ev & PORT_EVENT_OVERCURRENT != 0 {
                    state
                        .fields
                        .port_event
                        .fetch_and(!PORT_EVENT_OVERCURRENT, Ordering::AcqRel);
                    return Poll::Ready(PORT_EVENT_OVERCURRENT);
                }

                if ev & PORT_EVENT_DISCONNECTED != 0 {
                    state
                        .fields
                        .port_event
                        .fetch_and(!PORT_EVENT_DISCONNECTED, Ordering::AcqRel);
                    // Wake all channels to signal disconnection
                    for ch in state.channels {
                        if ch.allocated.load(Ordering::Relaxed) {
                            ch.result.fetch_or(EV_DISCONNECT, Ordering::Release);
                            ch.waker.wake();
                        }
                    }

                    return Poll::Ready(PORT_EVENT_DISCONNECTED);
                }
                if ev & PORT_EVENT_CONNECTED != 0 {
                    state
                        .fields
                        .port_event
                        .fetch_and(!PORT_EVENT_CONNECTED, Ordering::AcqRel);
                    return Poll::Ready(PORT_EVENT_CONNECTED);
                }
                Poll::Pending
            })
            .await;

            if event == PORT_EVENT_DISCONNECTED {
                return DeviceEvent::Disconnected;
            }

            // Connected: let the connection settle, then perform bus reset.
            if !self.wait_connection_stable().await {
                continue;
            }
            self.bus_reset().await;

            // Now wait for ENABLED or DISCONNECTED.
            let enabled_event = poll_fn(|cx| {
                let state = &self.instance.state;
                state.fields.port_waker.register(cx.waker());

                let ev = state.fields.port_event.load(Ordering::Acquire);
                if ev & PORT_EVENT_OVERCURRENT != 0 {
                    state
                        .fields
                        .port_event
                        .fetch_and(!PORT_EVENT_OVERCURRENT, Ordering::AcqRel);
                    return Poll::Ready(PORT_EVENT_OVERCURRENT);
                }
                if ev & PORT_EVENT_DISCONNECTED != 0 {
                    state
                        .fields
                        .port_event
                        .fetch_and(!PORT_EVENT_DISCONNECTED, Ordering::AcqRel);
                    for ch in state.channels {
                        if ch.allocated.load(Ordering::Relaxed) {
                            ch.result.fetch_or(EV_DISCONNECT, Ordering::Release);
                            ch.waker.wake();
                        }
                    }
                    return Poll::Ready(PORT_EVENT_DISCONNECTED);
                }
                if ev & PORT_EVENT_ENABLED != 0 {
                    state.fields.port_event.fetch_and(!PORT_EVENT_ENABLED, Ordering::AcqRel);
                    return Poll::Ready(PORT_EVENT_ENABLED);
                }
                Poll::Pending
            })
            .await;

            match enabled_event {
                PORT_EVENT_ENABLED => {
                    let speed_code = self.instance.state.fields.port_speed.load(Ordering::Acquire);
                    let speed = match speed_code {
                        0 => Speed::Full,
                        1 => Speed::Low,
                        2 => Speed::High,
                        _ => Speed::Full,
                    };

                    // Program the frame interval for the detected device speed.
                    // The PHY clock rate determines the HFIR value:
                    //   HS PHY, 8-bit UTMI+ or ULPI: 60 MHz → HFIR = 60000 for FS
                    //   HS PHY, 16-bit UTMI+:        30 MHz → HFIR = 30000 for FS
                    //   Internal FS PHY:             48 MHz → HFIR = 48000 for FS
                    let r = self.instance.regs;
                    let phy_type = self.instance.phy_type;
                    match speed {
                        Speed::Full | Speed::Low => {
                            // Both FS and LS use 1 ms frame intervals.
                            let frivl = if !phy_type.high_speed() {
                                48_000
                            } else if r.gusbcfg().read().phyif() {
                                30_000
                            } else {
                                60_000
                            };
                            r.hfir().write(|w| w.set_frivl(frivl));
                        }
                        Speed::High => {} // Keep HS defaults
                        _ => {}
                    }

                    return DeviceEvent::Connected(speed);
                }
                PORT_EVENT_OVERCURRENT => {
                    return DeviceEvent::Overcurrent;
                }

                _ => {
                    // Disconnected while waiting for enable; loop and wait again.
                    return DeviceEvent::Disconnected;
                }
            }
        }
    }

    async fn bus_reset(&mut self) {
        let r = self.instance.regs;
        let ch_count = self.instance.state.channels.len();

        // Halt any still-active hardware channels left over from a
        // previous session (e.g. interrupt endpoints that were polling
        // when the device disconnected).
        for ch in 0..ch_count {
            let hcchar = r.hcchar(ch).read();
            if hcchar.chena() {
                r.hcchar(ch).modify(|w| {
                    w.set_chena(true);
                    w.set_chdis(true);
                });
            }
        }

        // Brief wait for channel halts to take effect.
        embassy_time::Timer::after_millis(2).await;

        // Clear all channel interrupts and mask them.
        for ch in 0..ch_count {
            r.hcint(ch).write_value(crate::otg_v1::regs::Hcint(0xFFFF_FFFF));
        }
        r.haintmsk().write(|w| w.set_haintm(0));

        // Flush RX and TX FIFOs to discard any stale data from the
        // previous device session.
        r.grstctl().write(|w| {
            w.set_rxfflsh(true);
            w.set_txfflsh(true);
            w.set_txfnum(0x10); // all TX FIFOs
        });
        while {
            let x = r.grstctl().read();
            x.rxfflsh() || x.txfflsh()
        } {}

        // Assert reset on the port.
        let safe_val = hprt_read_safe(r);
        r.hprt().write(|w| {
            w.0 = safe_val;
            w.set_prst(true);
            w.set_ppwr(true);
        });

        // USB spec requires reset to be held for at least 10ms; use 50ms to be safe.
        embassy_time::Timer::after_millis(50).await;

        // De-assert reset.
        let safe_val = hprt_read_safe(r);
        r.hprt().write(|w| {
            w.0 = safe_val;
            w.set_prst(false);
            w.set_ppwr(true);
        });

        // Wait for the device to recover after reset de-assertion.
        embassy_time::Timer::after_millis(20).await;
    }
}

/// A USB host channel for performing transfers.
///
/// The channel is automatically released when dropped.
pub struct Channel<'d, T, D, M = CriticalSectionRawMutex>
where
    T: pipe::Type,
    D: pipe::Direction,
    M: SharedRawMutex,
{
    regs: Otg,
    state: HostState<'d, M>,
    index: usize,
    device_address: u8,
    device_generation: u8,
    ep_number: u8,
    max_packet_size: u16,
    /// Isochronous pipes: the service interval.
    interval_frames: u16,
    /// Isochronous pipes: the frame of the next service interval.
    next_frame: Option<u16>,
    is_low_speed: bool,
    data_toggle: bool,
    /// A transfer was dropped after it started, so `data_toggle` may be stale: the hardware
    /// has the right one.
    toggle_lost: bool,
    /// Control pipes: how long a transfer may take.
    timeout: TimeoutConfig,
    phantom: PhantomData<(T, D)>,
}

/// Stops a channel whose transfer is dropped before it's done.
///
/// Otherwise the channel keeps polling the device, and takes (and loses) the data the device
/// sends for the next transfer, and the interrupt handler keeps writing to the dropped buffer.
struct AbortGuard<'a> {
    regs: Otg,
    index: usize,
    state: &'a ChannelState,
    armed: bool,
}

impl AbortGuard<'_> {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for AbortGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // The interrupt handler can't run in between, so it sees either the buffer or none.
        unsafe {
            *self.state.rx_buffer.get() = core::ptr::null_mut();
            *self.state.rx_capacity.get() = 0;
            *self.state.rx_count.get() = 0;
        }
        let r = self.regs;
        if r.hcchar(self.index).read().chena() {
            r.hcchar(self.index).modify(|w| {
                w.set_chena(true);
                w.set_chdis(true);
            });
        }
    }
}

// SAFETY: Channel only accesses its own state in the shared HostState. It holds a handle to the
// shared lock, so the handle must be `Send`.
unsafe impl<T, D, M> Send for Channel<'_, T, D, M>
where
    T: pipe::Type,
    D: pipe::Direction,
    M: SharedRawMutex + Send,
{
}

impl<T, D, M> Drop for Channel<'_, T, D, M>
where
    T: pipe::Type,
    D: pipe::Direction,
    M: SharedRawMutex,
{
    fn drop(&mut self) {
        let r = self.regs;
        let ch = self.index;

        // Request the hardware to halt this channel. We can't wait for
        // completion (Drop is synchronous), but the halt ensures the
        // controller stops issuing tokens for this endpoint. Any
        // resulting CHH interrupt is harmless — we mask it below.
        let hcchar = r.hcchar(ch).read();
        if hcchar.chena() {
            r.hcchar(ch).modify(|w| {
                w.set_chena(true);
                w.set_chdis(true);
            });
        }

        // Mask this channel's interrupt so the ISR won't deliver stale
        // results to whatever gets allocated at this index next.
        self.state.mutex.lock(|| {
            r.haintmsk().modify(|w| {
                w.set_haintm(w.haintm() & !(1 << ch));
            });
        });

        // Clear any pending channel interrupts.
        r.hcint(ch).write_value(crate::otg_v1::regs::Hcint(0xFFFF_FFFF));

        self.state.channels[ch].result.store(0, Ordering::Release);
        self.state.channels[ch].allocated.store(false, Ordering::Release);
    }
}

impl<'d, T, D, M> Channel<'d, T, D, M>
where
    T: pipe::Type,
    D: pipe::Direction,
    M: SharedRawMutex,
{
    fn abort_guard(&self) -> AbortGuard<'d> {
        let channels: &'d [ChannelState] = self.state.channels;
        AbortGuard {
            regs: self.regs,
            index: self.index,
            state: &channels[self.index],
            armed: true,
        }
    }

    /// The data PID for the next bulk or interrupt transaction.
    ///
    /// After a dropped transfer, it's what the hardware got to: the device may have acknowledged
    /// some of its packets.
    async fn next_dpid(&mut self) -> Result<u8, PipeError> {
        // Full-speed isochronous packets are always DATA0.
        if T::ep_type() == EndpointType::Isochronous {
            return Ok(vals::Dpid::DATA0.to_bits());
        }
        if self.toggle_lost {
            self.halt_channel().await?;
            self.data_toggle = self.regs.hctsiz(self.index).read().dpid() == vals::Dpid::DATA1.to_bits();
            self.toggle_lost = false;
        }
        Ok(if self.data_toggle {
            vals::Dpid::DATA1
        } else {
            vals::Dpid::DATA0
        }
        .to_bits())
    }

    /// Isochronous pipes: waits until the frame before the next service interval, so a
    /// transaction set up now goes out in it.
    ///
    /// A transaction goes out in every `2^(bInterval-1)` frames (USB 2.0 §5.6.4), not in the
    /// frames in between. If the caller is late, the transaction goes out in the next service
    /// interval, keeping their phase.
    async fn wait_service_interval(&mut self) {
        let r = self.regs;
        let interval = self.interval_frames;
        let mut target = self.next_frame;
        poll_fn(|cx| {
            let ch_state = &self.state.channels[self.index];
            ch_state.waker.register(cx.waker());
            ch_state.wait_sof.store(true, Ordering::Release);
            let now = r.hfnum().read().frnum();
            let t = *target.get_or_insert(now.wrapping_add(1) & FRAME_MASK);
            let ahead = t.wrapping_sub(now) & FRAME_MASK;
            if ahead == 0 || ahead > FRAME_MASK / 2 {
                // Missed it: the next one, as many intervals later as it takes.
                let late = now.wrapping_sub(t) & FRAME_MASK;
                let next = t.wrapping_add((late / interval + 1) * interval) & FRAME_MASK;
                target = Some(next);
                if next.wrapping_sub(now) & FRAME_MASK > 1 {
                    return Poll::Pending;
                }
            } else if ahead > 1 {
                return Poll::Pending;
            }
            ch_state.wait_sof.store(false, Ordering::Release);
            Poll::Ready(())
        })
        .await;
        self.next_frame = target.map(|t| t.wrapping_add(interval) & FRAME_MASK);
    }

    fn is_removed(&self) -> bool {
        self.state.fields.device_generation[self.device_address as usize].load(Ordering::Acquire)
            != self.device_generation
    }

    fn configure_channel(&self, dir_in: bool, ep_type: EndpointType, pktcnt: u16, xfrsiz: u32, dpid: u8) {
        let r = self.regs;
        let ch = self.index;
        trace!(
            "otg-host: configure ch={} dir_in={} ep_type={} dad={} ep={} mps={} pktcnt={} xfrsiz={} dpid={} lsdev={}",
            ch,
            dir_in,
            ep_type as u8,
            self.device_address,
            self.ep_number,
            self.max_packet_size,
            pktcnt,
            xfrsiz,
            dpid,
            self.is_low_speed,
        );

        // The channel must be halted (see `halt_channel`) before calling this:
        // the DWC2 does not clear CHENA after an IN transfer completes, and
        // writing HCCHAR/HCTSIZ while the channel is active is undefined.

        // Configure channel characteristics
        let is_periodic = matches!(ep_type, EndpointType::Interrupt | EndpointType::Isochronous);
        r.hcchar(ch).write(|w| {
            w.set_mpsiz(self.max_packet_size);
            w.set_epnum(self.ep_number);
            w.set_epdir(dir_in);
            w.set_lsdev(self.is_low_speed);
            w.set_eptyp(match ep_type {
                EndpointType::Control => vals::Eptyp::CONTROL,
                EndpointType::Isochronous => vals::Eptyp::ISOCHRONOUS,
                EndpointType::Bulk => vals::Eptyp::BULK,
                EndpointType::Interrupt => vals::Eptyp::INTERRUPT,
            });
            w.set_dad(self.device_address);
            // Multi-Count must be ≥ 1 per the DWC2 programming guide; MC = 0 is
            // reserved even for non-periodic channels where the field has no
            // scheduling meaning.
            w.set_mcnt(1);
            if is_periodic {
                // Schedule on the opposite frame parity so the transfer starts on the next SOF.
                let current_frame = r.hfnum().read().frnum();
                w.set_oddfrm(current_frame & 1 == 0);
            }
        });

        // Configure transfer size
        r.hctsiz(ch).write(|w| {
            w.set_xfrsiz(xfrsiz);
            w.set_pktcnt(pktcnt);
            w.set_dpid(dpid);
        });

        // Enable channel interrupt mask
        r.hcintmsk(ch).write(|w| {
            w.set_xfrcm(true);
            w.set_chhm(true);
            w.set_stallm(true);
            w.set_nakm(true);
            // HCINTMSK bit 6: NYET response (HS bulk OUT PING protocol).
            // Named `nyet` (no `m` suffix) in the PAC.
            w.set_nyet(true);
            w.set_txerrm(true);
            w.set_bberrm(true);
            w.set_frmorm(true);
            w.set_dterrm(true);
        });

        // Enable this channel in HAINTMSK (critical section guards the RMW against concurrent alloc_pipe)
        self.state.mutex.lock(|| {
            r.haintmsk().modify(|w| {
                w.set_haintm(w.haintm() | (1 << ch));
            });
        });

        // Clear any pending channel interrupts
        r.hcint(ch).write_value(crate::otg_v1::regs::Hcint(0xFFFF_FFFF));

        // Clear result
        self.state.channels[ch].result.store(0, Ordering::Release);
    }

    fn enable_channel(&self) {
        let r = self.regs;
        let ch = self.index;
        r.hcchar(ch).modify(|w| {
            w.set_chena(true);
            w.set_chdis(false);
        });
    }

    /// Enables an IN channel, which posts an IN request, once the request queue has room.
    async fn enable_in_channel(&self) {
        let r = self.regs;
        let ch = self.index;
        loop {
            // The interrupt handler posts requests too.
            let posted = critical_section::with(|_| {
                if queue_space(r, ch) == 0 {
                    return false;
                }
                self.enable_channel();
                true
            });
            if posted {
                return;
            }
            yield_now().await;
        }
    }

    /// Halt and wait for the CHH confirming it. No-op if already disabled (no CHH would
    /// be raised, so awaiting one would park forever). Drops any pending channel events.
    ///
    /// CHENA reads 0 before the CHH arrives: in slave mode it is raised once the ISR has
    /// popped the "channel halted" entry from the RX FIFO. Re-enabling the channel before
    /// that would let the late CHH halt the next transaction.
    async fn halt_channel(&self) -> Result<(), PipeError> {
        let r = self.regs;
        let ch = self.index;
        if r.hcchar(ch).read().chena() {
            r.hcintmsk(ch).modify(|w| w.set_chhm(true));
            self.state.mutex.lock(|| {
                r.haintmsk().modify(|w| {
                    w.set_haintm(w.haintm() | (1 << ch));
                });
            });
            // The disable request needs a free entry in the request queue. While there is
            // none, flush the channel's posted requests, which frees some (RM0090 §35.13.5,
            // "Halting a channel").
            while !critical_section::with(|_| {
                let space = queue_space(r, ch) > 0;
                r.hcchar(ch).modify(|w| {
                    w.set_chena(space);
                    w.set_chdis(true);
                });
                space
            }) {
                yield_now().await;
            }
            loop {
                let events = self.wait_for_result().await;
                if events & EV_DISCONNECT != 0 {
                    return Err(PipeError::Disconnected);
                }
                if events & EV_CHH != 0 {
                    break;
                }
            }
        }
        r.hcint(ch).write_value(crate::otg_v1::regs::Hcint(0xFFFF_FFFF));
        self.state.channels[ch].result.store(0, Ordering::Release);
        Ok(())
    }

    fn write_fifo(&self, data: &[u8]) {
        let r = self.regs;
        let ch = self.index;

        let mut chunks = data.chunks_exact(4);
        for chunk in &mut chunks {
            let word = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            r.fifo(ch).write_value(crate::otg_v1::regs::Fifo(word));
        }
        let rem = chunks.remainder();
        if !rem.is_empty() {
            let mut word_bytes = [0u8; 4];
            word_bytes[..rem.len()].copy_from_slice(rem);
            let word = u32::from_ne_bytes(word_bytes);
            r.fifo(ch).write_value(crate::otg_v1::regs::Fifo(word));
        }
    }

    fn setup_rx_buffer(&self, buf: &mut [u8]) {
        let ch_state = &self.state.channels[self.index];
        unsafe {
            *ch_state.rx_buffer.get() = buf.as_mut_ptr();
            *ch_state.rx_count.get() = 0;
            *ch_state.rx_capacity.get() = buf.len();
        }
    }

    fn clear_rx_buffer(&self) {
        let ch_state = &self.state.channels[self.index];
        unsafe {
            *ch_state.rx_buffer.get() = core::ptr::null_mut();
            *ch_state.rx_count.get() = 0;
            *ch_state.rx_capacity.get() = 0;
        }
    }

    fn rx_count(&self) -> usize {
        unsafe { *self.state.channels[self.index].rx_count.get() }
    }

    async fn wait_for_result(&self) -> u16 {
        poll_fn(|cx| {
            let ch_state = &self.state.channels[self.index];
            ch_state.waker.register(cx.waker());

            if self.is_removed() {
                let hcchar = self.regs.hcchar(self.index).read();
                if hcchar.chena() {
                    self.regs.hcchar(self.index).modify(|w| {
                        w.set_chena(true);
                        w.set_chdis(true);
                    });
                }
                return Poll::Ready(EV_DISCONNECT);
            }

            let events = ch_state.result.swap(0, Ordering::AcqRel);
            if events != 0 {
                Poll::Ready(events)
            } else {
                Poll::Pending
            }
        })
        .await
    }

    /// Reduce an event mask to one action, by priority (errors/disconnect win
    /// over NAK/CHH so a NAK|CHH combo retries instead of reporting disconnect).
    fn classify_events(events: u16) -> ChannelEvent {
        if events & EV_DISCONNECT != 0 {
            ChannelEvent::Error(PipeError::Disconnected)
        } else if events & EV_OVERFLOW != 0 {
            ChannelEvent::Error(PipeError::BufferOverflow)
        } else if events & EV_STALL != 0 {
            ChannelEvent::Error(PipeError::Stall)
        } else if events & EV_DTERR != 0 {
            ChannelEvent::Error(PipeError::DataToggleError)
        } else if events & EV_BBERR != 0 {
            ChannelEvent::Error(PipeError::Babble)
        } else if events & EV_FRMOR != 0 {
            ChannelEvent::Error(PipeError::BadResponse)
        } else if events & EV_TXERR != 0 {
            ChannelEvent::XactErr
        } else if events & EV_XFRC != 0 {
            ChannelEvent::Complete
        } else if events & EV_NYET != 0 {
            ChannelEvent::Nyet
        } else if events & EV_NAK != 0 {
            ChannelEvent::Nak
        } else if events & EV_CHH != 0 {
            ChannelEvent::Halted
        } else {
            ChannelEvent::None
        }
    }

    /// Execute an OUT transfer on this channel, retrying indefinitely on NAK/NYET.
    ///
    /// Per USB spec, NAK is a legitimate "try again" response with no
    /// time bound; the caller is responsible for cancelling on its own
    /// deadline if one is needed. Disconnect is still surfaced via
    /// [`PipeError::Disconnected`].
    ///
    /// In slave mode the data must fit in the TX FIFO and request queue, so it is sent in
    /// chunks of what is free there. When the device NAKs, the core drops the rest of the
    /// chunk; HCTSIZ then holds how many packets went through and the next PID, and the
    /// transfer resumes from the first packet that was not acknowledged.
    async fn do_out_transfer(&mut self, ep_type: EndpointType, data: &[u8], dpid: u8) -> Result<(), PipeError> {
        let guard = self.abort_guard();
        let r = self.do_out_transfer_inner(ep_type, data, dpid).await;
        guard.disarm();
        r
    }

    async fn do_out_transfer_inner(&mut self, ep_type: EndpointType, data: &[u8], dpid: u8) -> Result<(), PipeError> {
        if self.is_removed() {
            return Err(PipeError::Disconnected);
        }
        let r = self.regs;
        let ch = self.index;
        let mps = self.max_packet_size as usize;
        let is_periodic = matches!(ep_type, EndpointType::Interrupt | EndpointType::Isochronous);

        let mut offset = 0;
        let mut dpid = dpid;
        // `do_ping` survives across retries: on NYET from a HS device we
        // must issue a PING token before the next OUT, but configure_channel
        // rewrites HCTSIZ each iteration so we re-assert it here.
        let mut do_ping = false;
        let mut xact_errors = 0;
        loop {
            if self.is_removed() {
                return Err(PipeError::Disconnected);
            }
            self.halt_channel().await?;

            // Each packet written to the FIFO posts a request. Check for room and write in one
            // go, as the interrupt handler posts requests too.
            let posted = critical_section::with(|_| {
                let (free_words, free_requests) = if is_periodic {
                    let sts = r.hptxsts().read();
                    (sts.ptxfsavl() as usize, sts.ptxqsav() as usize)
                } else {
                    let sts = r.hnptxsts().read();
                    (sts.nptxfsav() as usize, sts.nptqxsav() as usize)
                };
                let max_pkts = (free_words * 4 / mps).min(free_requests);
                if max_pkts == 0 {
                    return None;
                }

                let remaining = data.len() - offset;
                let pkts = remaining.div_ceil(mps).clamp(1, max_pkts);
                let len = remaining.min(pkts * mps);

                self.configure_channel(false, ep_type, pkts as u16, len as u32, dpid);
                if do_ping {
                    r.hctsiz(ch).modify(|w| w.set_doping(true));
                }
                self.enable_channel();
                self.write_fifo(&data[offset..offset + len]);
                Some((pkts, len))
            });
            let Some((pkts, len)) = posted else {
                // Other channels are using the FIFO or the request queue.
                yield_now().await;
                continue;
            };
            do_ping = false;

            let events = self.wait_for_result().await;
            match Self::classify_events(events) {
                ChannelEvent::Complete => {
                    xact_errors = 0;
                    offset += len;
                    if offset == data.len() {
                        return Ok(());
                    }
                    if pkts % 2 == 1 {
                        dpid = toggle_dpid(dpid);
                    }
                }
                ChannelEvent::XactErr if ep_type == EndpointType::Isochronous || xact_errors + 1 >= MAX_XACT_ERRORS => {
                    return Err(PipeError::BadResponse);
                }
                ev @ (ChannelEvent::Nak
                | ChannelEvent::Nyet
                | ChannelEvent::Halted
                | ChannelEvent::None
                | ChannelEvent::XactErr) => {
                    match ev {
                        ChannelEvent::Nyet => do_ping = true,
                        ChannelEvent::XactErr => xact_errors += 1,
                        ChannelEvent::Nak => xact_errors = 0,
                        _ => {}
                    }
                    self.halt_channel().await?;
                    let hctsiz = r.hctsiz(ch).read();
                    let sent = pkts - hctsiz.pktcnt() as usize;
                    offset += len.min(sent * mps);
                    dpid = hctsiz.dpid();
                    yield_now().await;
                }
                ChannelEvent::Error(e) => return Err(e),
            }
        }
    }

    /// Execute an IN transfer on this channel, retrying indefinitely on NAK.
    ///
    /// Per USB spec, NAK is a legitimate "try again" response with no
    /// time bound; the caller is responsible for cancelling on its own
    /// deadline if one is needed. Disconnect is still surfaced via
    /// [`PipeError::Disconnected`].
    async fn do_in_transfer(&mut self, ep_type: EndpointType, buf: &mut [u8], dpid: u8) -> Result<usize, PipeError> {
        let guard = self.abort_guard();
        let r = self.do_in_transfer_inner(ep_type, buf, dpid).await;
        guard.disarm();
        r
    }

    async fn do_in_transfer_inner(
        &mut self,
        ep_type: EndpointType,
        buf: &mut [u8],
        dpid: u8,
    ) -> Result<usize, PipeError> {
        if self.is_removed() {
            return Err(PipeError::Disconnected);
        }
        // For interrupt/isochronous endpoints, only request one packet per transfer.
        // The device sends at most one packet per (micro)frame.
        let is_periodic = matches!(ep_type, EndpointType::Interrupt | EndpointType::Isochronous);
        let xfer_size = if is_periodic {
            (buf.len() as u32).min(self.max_packet_size as u32)
        } else {
            buf.len() as u32
        };
        let pktcnt: u16 = if is_periodic {
            1
        } else if buf.is_empty() {
            1
        } else {
            ((buf.len() as u32 + self.max_packet_size as u32 - 1) / self.max_packet_size as u32) as u16
        };

        self.halt_channel().await?;
        self.setup_rx_buffer(&mut buf[..xfer_size as usize]);
        self.configure_channel(true, ep_type, pktcnt, xfer_size, dpid);
        self.enable_in_channel().await;

        let mut xact_errors = 0;
        let res = loop {
            let events = self.wait_for_result().await;
            if events == EV_REARM {
                // The next packet's request didn't fit in the queue.
                self.enable_in_channel().await;
                continue;
            }
            match Self::classify_events(events) {
                ChannelEvent::Complete => break Ok(self.rx_count()),
                ChannelEvent::XactErr if ep_type == EndpointType::Isochronous || xact_errors + 1 >= MAX_XACT_ERRORS => {
                    break Err(PipeError::BadResponse);
                }
                ev @ (ChannelEvent::Nak
                | ChannelEvent::Nyet
                | ChannelEvent::Halted
                | ChannelEvent::None
                | ChannelEvent::XactErr) => {
                    match ev {
                        ChannelEvent::XactErr => xact_errors += 1,
                        ChannelEvent::Nak => xact_errors = 0,
                        _ => {}
                    }
                    // Periodic channels auto-halt after NAK; settle before retry.
                    // Non-periodic ones are halted and re-enabled without touching HCTSIZ,
                    // so a transfer NAKed after some packets resumes where it stopped
                    // instead of restarting with a stale data toggle.
                    if let Err(e) = self.halt_channel().await {
                        break Err(e);
                    }
                    yield_now().await;
                    if self.is_removed() {
                        break Err(PipeError::Disconnected);
                    }
                    if is_periodic {
                        self.setup_rx_buffer(&mut buf[..xfer_size as usize]);
                        self.configure_channel(true, ep_type, pktcnt, xfer_size, dpid);
                    }
                    self.enable_in_channel().await;
                }
                ChannelEvent::Error(e) => break Err(e),
            }
        };
        self.clear_rx_buffer();
        res
    }

    async fn write_transfer(&mut self, buf: &[u8]) -> Result<(), PipeError> {
        let dpid = self.next_dpid().await?;
        if T::ep_type() == EndpointType::Isochronous {
            self.wait_service_interval().await;
        }
        // Until the transfer is done. After an error, the hardware knows which packets went
        // through.
        self.toggle_lost = true;
        self.do_out_transfer(T::ep_type(), buf, dpid).await?;
        self.toggle_lost = false;
        let mps = self.max_packet_size as usize;
        let packets = if buf.is_empty() { 1 } else { buf.len().div_ceil(mps) };
        if packets & 1 != 0 {
            self.data_toggle = !self.data_toggle;
        }
        Ok(())
    }

    /// Perform a control IN transfer (SETUP -> DATA IN -> STATUS OUT).
    async fn do_control_in(&mut self, setup: &[u8], buf: &mut [u8]) -> Result<usize, PipeError> {
        // SETUP phase
        self.do_out_transfer(EndpointType::Control, setup, vals::Dpid::SETUP.to_bits())
            .await?;

        // A request without a data stage has an IN status stage, whatever its direction
        // (USB 2.0 §8.5.3, Figure 8-37).
        if buf.is_empty() {
            self.do_in_transfer(EndpointType::Control, &mut [], vals::Dpid::DATA1.to_bits())
                .await?;
            return Ok(0);
        }

        // DATA IN phase
        let mut offset = 0;
        let mut toggle = true; // DATA1
        while offset < buf.len() {
            let dpid = if toggle { vals::Dpid::DATA1 } else { vals::Dpid::DATA0 };
            let remaining = &mut buf[offset..];
            let chunk_size = remaining.len().min(self.max_packet_size as usize);
            let n = self
                .do_in_transfer(EndpointType::Control, &mut remaining[..chunk_size], dpid.to_bits())
                .await?;
            offset += n;
            toggle = !toggle;
            if n < self.max_packet_size as usize {
                break;
            }
        }

        // STATUS phase: OUT ZLP with DATA1
        self.do_out_transfer(EndpointType::Control, &[], vals::Dpid::DATA1.to_bits())
            .await?;

        Ok(offset)
    }

    /// Perform a control OUT transfer (SETUP -> DATA OUT -> STATUS IN).
    async fn do_control_out(&mut self, setup: &[u8], data: &[u8]) -> Result<(), PipeError> {
        // SETUP phase
        self.do_out_transfer(EndpointType::Control, setup, vals::Dpid::SETUP.to_bits())
            .await?;

        if !data.is_empty() {
            // DATA OUT phase
            let mut offset = 0;
            let mut toggle = true; // DATA1
            while offset < data.len() {
                let dpid = if toggle { vals::Dpid::DATA1 } else { vals::Dpid::DATA0 };
                let remaining = &data[offset..];
                let chunk_size = remaining.len().min(self.max_packet_size as usize);
                self.do_out_transfer(EndpointType::Control, &remaining[..chunk_size], dpid.to_bits())
                    .await?;
                offset += chunk_size;
                toggle = !toggle;
            }

            // STATUS phase: IN ZLP with DATA1
            let mut status_buf = [0u8; 0];
            self.do_in_transfer(EndpointType::Control, &mut status_buf, vals::Dpid::DATA1.to_bits())
                .await?;
        } else {
            // A request without a data stage has an IN status stage, whatever its direction
            // (USB 2.0 §8.5.3, Figure 8-37).
            self.do_in_transfer(EndpointType::Control, &mut [], vals::Dpid::DATA1.to_bits())
                .await?;
        }

        Ok(())
    }
}

impl<T, D, M> UsbPipe<T, D> for Channel<'_, T, D, M>
where
    T: pipe::Type,
    D: pipe::Direction,
    M: SharedRawMutex,
{
    async fn control_in(&mut self, setup: &[u8; 8], buf: &mut [u8]) -> Result<usize, PipeError>
    where
        T: pipe::IsControl,
        D: pipe::IsIn,
    {
        let timeout = if buf.is_empty() {
            self.timeout.no_data_timeout
        } else {
            self.timeout.data_timeout
        };
        with_timeout(timeout, self.do_control_in(setup, buf)).await
    }

    async fn control_out(&mut self, setup: &[u8; 8], buf: &[u8]) -> Result<(), PipeError>
    where
        T: pipe::IsControl,
        D: pipe::IsOut,
    {
        let timeout = if buf.is_empty() {
            self.timeout.no_data_timeout
        } else {
            self.timeout.data_timeout
        };
        with_timeout(timeout, self.do_control_out(setup, buf)).await
    }

    async fn request_in(&mut self, buf: &mut [u8]) -> Result<usize, PipeError>
    where
        D: pipe::IsIn,
    {
        let dpid = self.next_dpid().await?;
        let mps = self.max_packet_size as usize;
        // A periodic transfer is a single packet.
        let max = match T::ep_type() {
            EndpointType::Interrupt | EndpointType::Isochronous => buf.len().min(mps),
            _ => buf.len(),
        };
        if T::ep_type() == EndpointType::Isochronous {
            self.wait_service_interval().await;
        }
        // Until the transfer is done. After an error, the hardware knows which packets went
        // through.
        self.toggle_lost = true;
        let n = self.do_in_transfer(T::ep_type(), buf, dpid).await?;
        self.toggle_lost = false;
        // DWC2 toggles DPID internally for every packet in a multi-packet
        // transfer; reflect that in our stored toggle. A transfer that ends before
        // the buffer is full ends with a short packet, which is a ZLP if all the
        // others were full.
        let packets = if n == 0 {
            1
        } else {
            n / mps + (n % mps != 0 || n < max) as usize
        };
        if packets & 1 != 0 {
            self.data_toggle = !self.data_toggle;
        }
        Ok(n)
    }

    async fn request_out(&mut self, buf: &[u8], ensure_transaction_end: bool) -> Result<(), PipeError>
    where
        D: pipe::IsOut,
    {
        self.write_transfer(buf).await?;
        let mps = self.max_packet_size as usize;
        // Isochronous data has no transfers to end.
        if ensure_transaction_end
            && T::ep_type() != EndpointType::Isochronous
            && !buf.is_empty()
            && buf.len() % mps == 0
        {
            self.write_transfer(&[]).await?;
        }
        Ok(())
    }

    fn set_timeout(&mut self, timeout: TimeoutConfig) {
        self.timeout = timeout;
    }

    fn reset_data_toggle(&mut self) {
        self.data_toggle = false;
        self.toggle_lost = false;
    }
}

/// Dpid extension for SETUP token.
impl vals::Dpid {
    /// SETUP PID (value 3 = MDATA, used for SETUP token in host mode).
    const SETUP: Self = Self::MDATA;
}

/// The PID following `dpid` in a DATA0/DATA1 sequence.
fn toggle_dpid(dpid: u8) -> u8 {
    if dpid == vals::Dpid::DATA0.to_bits() {
        vals::Dpid::DATA1.to_bits()
    } else if dpid == vals::Dpid::DATA1.to_bits() {
        vals::Dpid::DATA0.to_bits()
    } else {
        dpid
    }
}

/// Runs a control transfer, failing it with [`PipeError::Timeout`] if it takes longer than
/// `timeout`. Dropping it stops the channel.
async fn with_timeout<R>(
    timeout: core::time::Duration,
    f: impl core::future::Future<Output = Result<R, PipeError>>,
) -> Result<R, PipeError> {
    let timeout = embassy_time::Duration::from_micros(timeout.as_micros().try_into().unwrap_or(u64::MAX));
    embassy_time::with_timeout(timeout, f)
        .await
        .unwrap_or(Err(PipeError::Timeout))
}

/// Transaction errors in a row after which a transfer fails (USB 2.0 §5.8.5, the host retries a
/// transaction up to three times).
const MAX_XACT_ERRORS: u8 = 3;

/// Frame numbers wrap around at this (HFNUM.FRNUM).
const FRAME_MASK: u16 = 0x3fff;

/// Yield to the executor, allowing other tasks to run.
async fn yield_now() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use embassy_usb_driver::{EndpointAddress, EndpointInterval};

    use super::*;

    fn host_instance<'d>(state: HostState<'d>, phy_type: PhyType) -> OtgHostInstance<'d> {
        OtgHostInstance {
            regs: unsafe { Otg::from_ptr(core::ptr::null_mut()) },
            state,
            fifo_depth_words: if phy_type.high_speed() { 1024 } else { 320 },
            phy_type,
        }
    }

    #[test]
    fn host_max_speed_and_pipe_packet_limits_follow_phy() {
        let storage = HostStateStorage::<8>::new(CriticalSectionRawMutex::new());

        let fs_host = OtgHost::new(host_instance(storage.as_host_state(), PhyType::InternalFullSpeed));
        assert_eq!(fs_host.max_speed(), Some(Speed::Full));
        let fs_alloc = fs_host.allocator();
        let bulk_512 = EndpointInfo::new(
            EndpointAddress::from_parts(1, embassy_usb_driver::Direction::In),
            EndpointType::Bulk,
            512,
            EndpointInterval::NONE,
        );
        assert!(matches!(
            fs_alloc.alloc_pipe::<pipe::Bulk, pipe::In>(1, &bulk_512, None),
            Err(HostError::Other(_))
        ));
        let bulk_64 = EndpointInfo::new(
            EndpointAddress::from_parts(1, embassy_usb_driver::Direction::In),
            EndpointType::Bulk,
            64,
            EndpointInterval::NONE,
        );
        // `regs` is a null pointer in tests, so avoid running `Channel::drop` which touches HC regs.
        core::mem::forget(fs_alloc.alloc_pipe::<pipe::Bulk, pipe::In>(1, &bulk_64, None).unwrap());

        let hs_host = OtgHost::new(host_instance(storage.as_host_state(), PhyType::InternalHighSpeed));
        assert_eq!(hs_host.max_speed(), Some(Speed::High));
        let hs_alloc = hs_host.allocator();
        core::mem::forget(hs_alloc.alloc_pipe::<pipe::Bulk, pipe::In>(1, &bulk_512, None).unwrap());
    }
}
