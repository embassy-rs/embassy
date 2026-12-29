#![cfg_attr(not(test), no_std)]
#![allow(async_fn_in_trait)]
#![allow(unsafe_op_in_unsafe_fn)]
#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

//! ## Feature flags
#![doc = document_features::document_features!(feature_label = r#"<span class="stab portability"><code>{feature}</code></span>"#)]

// This must go FIRST so that all the other modules see its macros.
mod fmt;
mod shared_raw_mutex;

use core::cell::UnsafeCell;
use core::cmp::min;
use core::future::{Future, poll_fn};
use core::marker::PhantomData;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use core::task::{Context, Poll};

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::waitqueue::AtomicWaker;
#[cfg(feature = "embassy-time")]
use embassy_time::{Duration, Instant};
use embassy_usb_driver::{
    Direction, EndpointAddress, EndpointAllocError, EndpointConfig, EndpointDisabledError, EndpointError, EndpointInfo,
    EndpointInterval, EndpointOut, EndpointType, Event, Speed, Unsupported,
};

use crate::fmt::Bytes;
pub use crate::shared_raw_mutex::SharedRawMutex;

pub mod otg_v1;

#[cfg(feature = "host")]
pub mod host;

use otg_v1::{Otg, regs, vals};

/// Handle interrupts.
pub unsafe fn on_interrupt<M>(r: Otg, state: &State<'_, M>)
where
    M: SharedRawMutex,
{
    trace!("irq");
    let ep_count = state.endpoint_count();

    let ints = r.gintsts().read();
    if ints.wkupint() || ints.usbsusp() || ints.usbrst() || ints.enumdne() || ints.otgint() || ints.srqint() {
        // Mask interrupts and notify `Bus` to process them
        r.gintmsk().write(|w| {
            w.set_iepint(true);
            w.set_oepint(true);
            w.set_rxflvlm(true);
        });
        state.bus_waker.wake();

        // A control transfer stage waits on EP0. Wake it to check for a reset, and to unmask
        // USBRST if this masked it before the reset.
        state.ep_states[0].out_waker.wake();
    }

    // Handle RX
    while r.gintsts().read().rxflvl() {
        let status = r.grxstsp().read();
        trace!("=== status {:08x}", status.0);
        let ep_num = status.epnum() as usize;
        let len = status.bcnt() as usize;

        assert!(ep_num < ep_count);

        match status.pktstsd() {
            vals::Pktstsd::SETUP_DATA_RX => {
                trace!("SETUP_DATA_RX");
                assert!(len == 8, "invalid SETUP packet length={}", len);
                assert!(ep_num == 0, "invalid SETUP packet endpoint={}", ep_num);

                // flushing TX if something stuck in control endpoint
                if r.dieptsiz(ep_num).read().pktcnt() != 0 {
                    flush_tx_fifo(r, ep_num as _);
                }

                let data = &state.cp_state.setup_data;
                data[0].store(r.fifo(0).read().data(), Ordering::Relaxed);
                data[1].store(r.fifo(0).read().data(), Ordering::Relaxed);

                // The core gives this SETUP to the software with STUP. Until then, and until
                // `setup()` takes it, nothing must clear NAK on EP0 OUT.
                state.cp_state.setup_ready.store(false, Ordering::Release);
                state.cp_state.setup_pending.store(true, Ordering::Release);
            }
            vals::Pktstsd::OUT_DATA_RX => {
                trace!("OUT_DATA_RX ep={} len={}", ep_num, len);

                let ep = &state.ep_states[ep_num];
                // A packet of a multi-packet transfer. Its reader is woken by OUT_DATA_DONE.
                // SAFETY: `State::mutex` is held.
                let received = state.mutex.lock(|| {
                    let xfer = unsafe { &mut *ep.out_xfer.get() };
                    xfer.as_mut().is_some_and(|xfer| xfer.receive(r, len))
                });

                if received {
                    continue;
                }

                if ep.out_size.load(Ordering::Acquire) == EP_OUT_BUFFER_EMPTY {
                    // SAFETY: Buffer size is allocated to be equal to endpoint's maximum packet size
                    // We trust the peripheral to not exceed its configured MPSIZ
                    let buf = unsafe { core::slice::from_raw_parts_mut(*ep.out_buffer.get(), len) };
                    read_fifo(r, buf);

                    ep.out_size.store(len as u16, Ordering::Release);
                    ep.out_waker.wake();
                } else {
                    error!("ep_out buffer overflow index={}", ep_num);

                    // discard FIFO data
                    let len_words = (len + 3) / 4;
                    for _ in 0..len_words {
                        r.fifo(0).read().data();
                    }
                }
            }
            vals::Pktstsd::OUT_DATA_DONE => {
                trace!("OUT_DATA_DONE ep={}", ep_num);

                let ep = &state.ep_states[ep_num];
                // SAFETY: `State::mutex` is held.
                let completed = state.mutex.lock(|| {
                    let xfer = unsafe { &mut *ep.out_xfer.get() };
                    xfer.as_mut().is_some_and(|xfer| xfer.complete())
                });

                if completed {
                    ep.out_waker.wake();
                }
            }
            vals::Pktstsd::SETUP_DATA_DONE => {
                trace!("SETUP_DATA_DONE ep={}", ep_num);
            }
            x => trace!("unknown PKTSTS: {}", x.to_bits()),
        }
    }

    // IN endpoint interrupt
    if ints.iepint() {
        let mut ep_mask = r.daint().read().iepint();
        let mut ep_num = 0;

        // Iterate over endpoints while there are non-zero bits in the mask
        while ep_mask != 0 {
            if ep_mask & 1 != 0 {
                let ep_ints = r.diepint(ep_num).read();

                // clear all
                r.diepint(ep_num).write_value(ep_ints);

                if ep_ints.xfrc() {
                    state.ep_states[ep_num]
                        .in_done_frame
                        .store(r.dsts().read().fnsof(), Ordering::Release);
                }

                // TXFE is cleared in DIEPEMPMSK
                if ep_ints.txfe() {
                    state.mutex.lock(|| {
                        r.diepempmsk().modify(|w| {
                            w.set_ineptxfem(w.ineptxfem() & !(1 << ep_num));
                        });
                    });
                }

                state.ep_states[ep_num].in_waker.wake();
                trace!("in ep={} irq val={:08x}", ep_num, ep_ints.0);
            }

            ep_mask >>= 1;
            ep_num += 1;
        }
    }

    // out endpoint interrupt
    if ints.oepint() {
        trace!("oepint");
        let mut ep_mask = r.daint().read().oepint();
        let mut ep_num = 0;

        // Iterate over endpoints while there are non-zero bits in the mask
        while ep_mask != 0 {
            if ep_mask & 1 != 0 {
                let ep_ints = r.doepint(ep_num).read();
                // clear all
                r.doepint(ep_num).write_value(ep_ints);

                if ep_ints.stup() {
                    state.cp_state.setup_ready.store(true, Ordering::Release);
                }
                state.ep_states[ep_num].out_waker.wake();
                trace!("out ep={} irq val={:08x}", ep_num, ep_ints.0);
            }

            ep_mask >>= 1;
            ep_num += 1;
        }
    }

    // Incomplete isochronous IN transfer: raised at the end of a periodic frame in which an isochronous IN
    // endpoint still held the packet meant for that frame, i.e. the host did not poll for it.
    if ints.iisoixfr() {
        r.gintsts().write(|w| w.set_iisoixfr(true));
        let dsts = r.dsts().read();
        let frame_number = dsts.fnsof();
        let frame_is_odd = frame_number & 0x01 == 1;
        let frame_mask = frame_mask(dsts.enumspd() == vals::Dspd::HIGH_SPEED);

        // While `iso_in_rearms` is not zero, a packet that missed its frame stays in the FIFO and only its frame
        // parity changes, so the core sends it in the next frame. The endpoint stays enabled: disabling it and
        // enabling it again with the packet still in the FIFO left the FIFO and the core out of step on some cores.
        // Otherwise the packet is discarded, as the reference manual describes: NAK and disable the endpoint, then
        // flush its FIFO. The writer still has the packet, and arms it again for a later frame (see
        // `write_iso_packet`), unless the host collected it while this ran: this interrupt comes at the periodic
        // frame interval (80% of the frame), and the host can still poll after it.
        for ep_num in (0..ep_count).into_iter().filter(|ep_num| {
            let diepctl = r.diepctl(*ep_num).read();
            // Find iso endpoints
            diepctl.eptyp() == vals::Eptyp::ISOCHRONOUS
                // That have and unsent IN message
                && diepctl.epena()
                // Where the frame polarity matches the current frame
                && diepctl.eonum_dpid() == frame_is_odd
                // And the frame the packet was armed for has ended. Before that, the frames of this parity are
                // ones in which the host may not poll this endpoint at all.
                && {
                    let deadline = state.ep_states[*ep_num].iso_in_deadline.load(Ordering::Acquire);
                    // A packet is armed up to half the frame counter ahead.
                    let ahead = deadline.wrapping_sub(frame_number) & frame_mask;
                    ahead == 0 || ahead > frame_mask / 2 + 1
                }
        }) {
            trace!("Unsent message at EOF for ep: {}, frame: {}", ep_num, frame_number);

            let ep = &state.ep_states[ep_num];
            let ctl = r.diepctl(ep_num);
            // The writer reads `iso_in_missed` with the mutex held, so it can't see the endpoint
            // disabled before this sets the flag.
            let discarded = state.mutex.lock(|| {
                let rearms = ep.iso_in_rearms.load(Ordering::Relaxed);
                if rearms > 0 {
                    ep.iso_in_rearms.store(rearms - 1, Ordering::Relaxed);
                    let frame = frame_number.wrapping_add(1) & frame_mask;
                    ep.iso_in_deadline.store(frame, Ordering::Release);
                    let len = ep.iso_in_len.load(Ordering::Relaxed);
                    r.dieptsiz(ep_num).write(|w| {
                        w.set_mcnt(1);
                        w.set_pktcnt(1);
                        w.set_xfrsiz(u32::from(len));
                    });
                    set_in_frame_parity(r, ep_num, frame);
                    // The host can still poll in the rest of the frame. If it collected the packet
                    // meanwhile, it did so in this frame, which `write_iso_packet` takes as its poll
                    // frame.
                    if r.diepint(ep_num).read().xfrc() || !ctl.read().epena() {
                        ep.iso_in_deadline.store(frame_number, Ordering::Release);
                    }
                    return false;
                }

                // The host can still poll in the rest of the frame, and the core can be sending the
                // packet right now. Set NAK and wait until it is effective: then the core is done with
                // the endpoint, and EPENA tells whether it sent the packet.
                ctl.modify(|w| w.set_snak(true));
                if !wait_for(|| r.diepint(ep_num).read().inepne()) {
                    warn!("timeout during the wait for inepne on in ep={}", ep_num);
                }
                if !ctl.read().epena() {
                    // Collected after all. The transfer complete interrupt reports it.
                    return false;
                }

                // Disable the endpoint, then discard the packet.
                ctl.modify(|w| {
                    w.set_snak(true);
                    w.set_epdis(true);
                });
                if !wait_for(|| r.diepint(ep_num).read().epdisd()) {
                    warn!("timeout during the wait for epdisd on in ep={}", ep_num);
                }
                r.diepint(ep_num).write(|w| w.set_epdisd(true));
                flush_tx_fifo(r, ctl.read().txfnum());
                ep.iso_in_missed.store(true, Ordering::Release);
                true
            });

            if discarded {
                // Let the writer arm the packet again.
                ep.in_waker.wake();
            }
        }
    }

    // Incomplete isochronous OUT transfer: raised at the end of a periodic frame in which an isochronous OUT
    // endpoint was armed for that frame, but got no packet.
    if ints.ipxfr_incompisoout() {
        r.gintsts().write(|w| w.set_ipxfr_incompisoout(true));
        let frame_is_odd = r.dsts().read().fnsof() & 0x01 == 1;

        // The core only takes a packet in a frame of the parity the endpoint is armed for, and the host sends one
        // every service interval, in frames of its choosing. Keep the endpoint armed for the next frame instead:
        // otherwise, with a service interval of an even number of frames, the parity never matches again, and with
        // one frame, the first packet is lost when the host starts in a frame of the other parity.
        for ep_num in 0..ep_count {
            state.mutex.lock(|| {
                let doepctl = r.doepctl(ep_num).read();
                if doepctl.eptyp() == vals::Eptyp::ISOCHRONOUS
                    && doepctl.epena()
                    && doepctl.eonum_dpid() == frame_is_odd
                {
                    trace!("No packet at EOF for iso OUT ep: {}", ep_num);
                    r.doepctl(ep_num).modify(|w| {
                        if frame_is_odd {
                            w.set_sd0pid_sevnfrm(true);
                        } else {
                            w.set_soddfrm(true);
                        }
                    });
                }
            });
        }
    }
}

/// Reads a received packet from the RX FIFO into `buf`.
fn read_fifo(r: Otg, buf: &mut [u8]) {
    // RX FIFO is shared so always read from fifo(0)
    let mut chunks = buf.chunks_exact_mut(4);
    for chunk in &mut chunks {
        chunk.copy_from_slice(&r.fifo(0).read().0.to_ne_bytes());
    }
    let rem = chunks.into_remainder();
    if !rem.is_empty() {
        rem.copy_from_slice(&r.fifo(0).read().0.to_ne_bytes()[..rem.len()]);
    }
}

/// USB PHY type
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PhyType {
    /// Internal Full-Speed PHY
    ///
    /// Available on most High-Speed peripherals.
    InternalFullSpeed,
    /// Internal High-Speed PHY
    ///
    /// Available on a few STM32 chips.
    InternalHighSpeed,
    /// External ULPI Full-Speed PHY (or High-Speed PHY in Full-Speed mode)
    ExternalFullSpeed,
    /// External ULPI High-Speed PHY
    ExternalHighSpeed,
}

impl PhyType {
    /// Get whether this PHY is any of the internal types.
    pub fn internal(&self) -> bool {
        match self {
            PhyType::InternalFullSpeed | PhyType::InternalHighSpeed => true,
            PhyType::ExternalHighSpeed | PhyType::ExternalFullSpeed => false,
        }
    }

    /// Get whether this PHY is any of the high-speed types.
    pub fn high_speed(&self) -> bool {
        match self {
            PhyType::InternalFullSpeed | PhyType::ExternalFullSpeed => false,
            PhyType::ExternalHighSpeed | PhyType::InternalHighSpeed => true,
        }
    }

    fn to_dspd(&self) -> vals::Dspd {
        match self {
            PhyType::InternalFullSpeed => vals::Dspd::FULL_SPEED_INTERNAL,
            PhyType::InternalHighSpeed => vals::Dspd::HIGH_SPEED,
            PhyType::ExternalFullSpeed => vals::Dspd::FULL_SPEED_EXTERNAL,
            PhyType::ExternalHighSpeed => vals::Dspd::HIGH_SPEED,
        }
    }
}

/// Indicates that [State::ep_out_buffers] is empty.
const EP_OUT_BUFFER_EMPTY: u16 = u16::MAX;

/// Indicates that a frame number is not known. DSTS.FNSOF has 14 bits.
const NO_FRAME: u16 = u16::MAX;

struct EpState {
    in_waker: AtomicWaker,
    out_waker: AtomicWaker,
    /// RX FIFO is shared so extra buffers are needed to dequeue all data without waiting on each endpoint.
    /// Buffers are ready when associated [State::ep_out_size] != [EP_OUT_BUFFER_EMPTY].
    out_buffer: UnsafeCell<*mut u8>,
    out_size: AtomicU16,
    // Written during driver creation and endpoint allocation (before Driver::start), read-only afterward.
    in_alloc: UnsafeCell<Option<EndpointData>>,
    out_alloc: UnsafeCell<Option<EndpointData>>,
    /// RAM mirror of DIEPCTL/DOEPCTL.USBAEP. Endpoint futures check this
    /// instead of the register, which on some chips (e.g. nRF54LM20A) is
    /// unreadable without VBUS power — such a read hangs the whole chip.
    in_enabled: AtomicBool,
    out_enabled: AtomicBool,
    /// The max packet size of the IN and OUT endpoints at the speed of the last bus reset.
    in_max_packet_size: AtomicU16,
    out_max_packet_size: AtomicU16,
    /// Set by [`on_interrupt`] when it discards an isochronous IN packet that the host did not
    /// collect in its frame.
    iso_in_missed: AtomicBool,
    /// The frame the isochronous IN packet is armed for. Until that frame, [`on_interrupt`] leaves
    /// the packet armed.
    iso_in_deadline: AtomicU16,
    /// Remaining moves of the armed packet onto the next frame. No moves left discards the packet.
    iso_in_rearms: AtomicU16,
    /// `DIEPTSIZ.XFRSIZ` written back when the armed packet moves to the next frame.
    iso_in_len: AtomicU16,
    /// DSTS.FNSOF when an IN transfer last completed.
    in_done_frame: AtomicU16,
    /// A frame in which the host polls the isochronous IN endpoint, or [`NO_FRAME`].
    iso_in_poll_frame: AtomicU16,
    /// The OUT transfer of [`EndpointOut::read_transfer`], if one is in progress. Accessed only
    /// with [`State::mutex`] held.
    out_xfer: UnsafeCell<Option<OutXfer>>,
}

/// A multi-packet OUT transfer, which [`on_interrupt`] receives straight into `buf`.
struct OutXfer {
    buf: *mut u8,
    /// Size of `buf`, a whole number of max-size packets.
    cap: usize,
    len: usize,
    max_packet_size: usize,
    /// Set when `buf` is full or a short packet ended the transfer.
    ended: bool,
    /// Set when the core has also completed the transfer, so the endpoint can be armed again.
    done: bool,
}

impl OutXfer {
    /// Reads a received packet of `len` bytes from the RX FIFO into `buf`. Returns false, with the
    /// packet still in the FIFO, if it does not belong to this transfer.
    fn receive(&mut self, r: Otg, len: usize) -> bool {
        if self.ended || self.len + len > self.cap {
            return false;
        }

        // SAFETY: `read_transfer` keeps `buf[..cap]` borrowed while the transfer is in progress.
        read_fifo(r, unsafe {
            core::slice::from_raw_parts_mut(self.buf.add(self.len), len)
        });
        self.len += len;
        // The core ends the transfer after `cap` bytes or on a short packet.
        self.ended = self.len == self.cap || len < self.max_packet_size;
        true
    }

    /// Handles the core's transfer completed entry. Returns true if it completes this transfer.
    /// An entry that arrives before the last packet belongs to the transfer before this one.
    fn complete(&mut self) -> bool {
        self.done = self.ended;
        self.done
    }
}

// SAFETY: `out_buffer` access is synchronized via `out_size`, and `out_xfer` access via
// `State::mutex`. `in_alloc`/`out_alloc` are written only when a driver is created and during
// endpoint allocation, before the USB stack starts; afterward they are read-only.
unsafe impl Send for EpState {}
unsafe impl Sync for EpState {}

struct ControlPipeSetupState {
    /// Holds received SETUP packets. Available if [Ep0State::setup_ready] is true.
    setup_data: [AtomicU32; 2],
    setup_ready: AtomicBool,
    /// Set when the data of a SETUP packet is read from the RX FIFO, which is before its STUP
    /// interrupt sets `setup_ready`. Cleared when `setup()` takes the packet.
    setup_pending: AtomicBool,
}

#[derive(Debug, Clone, Copy)]
struct EndpointData {
    ep_type: EndpointType,
    max_packet_size: u16,
    /// The max packet size while the bus runs at full speed.
    full_speed_max_packet_size: u16,
    fifo_size_words: u16,
    tx_fifo: u8,
}

impl EndpointData {
    /// The max packet size at full speed (`true`) or high speed.
    fn max_packet_size_at(&self, full_speed: bool) -> u16 {
        if full_speed {
            self.full_speed_max_packet_size
        } else {
            self.max_packet_size
        }
    }
}

/// Type-erased borrow of [`State`] passed to [`OtgInstance`], [`Driver`](crate::Driver), [`Bus`](crate::Bus),
/// and [`on_interrupt`].
///
/// Build from [`State::as_state`].
pub struct State<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    cp_state: &'d ControlPipeSetupState,
    ep_states: &'d [EpState],
    bus_waker: &'d AtomicWaker,
    mutex: M,
}

impl<'d, M> Clone for State<'d, M>
where
    M: SharedRawMutex,
{
    fn clone(&self) -> Self {
        Self {
            cp_state: self.cp_state,
            ep_states: self.ep_states,
            bus_waker: self.bus_waker,
            mutex: self.mutex.share(),
        }
    }
}

impl<M> State<'_, M>
where
    M: SharedRawMutex,
{
    /// Returns the number of device endpoints supported by this state.
    pub fn endpoint_count(&self) -> usize {
        self.ep_states.len()
    }

    fn tx_fifo_in_use(&self, fifo: u8) -> bool {
        (0..self.endpoint_count()).any(|i| self.ep_alloc_get(Direction::In, i).is_some_and(|ep| ep.tx_fifo == fifo))
    }

    fn alloc_tx_fifo(&self, ep_index: usize, tx_fifo_count: u8) -> Option<u8> {
        if tx_fifo_count == 0 {
            return None;
        }
        if ep_index == 0 {
            (!self.tx_fifo_in_use(0)).then_some(0)
        } else {
            (1..tx_fifo_count).find(|&fifo| !self.tx_fifo_in_use(fifo))
        }
    }
}

impl<'d, M> State<'d, M>
where
    M: SharedRawMutex,
{
    pub(crate) fn ep_alloc_get(&self, dir: Direction, index: usize) -> Option<&EndpointData> {
        self.ep_states[index].alloc(dir)
    }

    pub(crate) fn ep_fifo_size_in(&self) -> u16 {
        (0..self.endpoint_count())
            .filter_map(|i| self.ep_alloc_get(Direction::In, i))
            .map(|ep| ep.fifo_size_words)
            .sum()
    }

    /// Shared RX FIFO words for the OUT endpoints, with `new` (type, packet words) about to be allocated.
    ///
    /// Each packet takes a status word. The FIFO holds the largest packet, two back-to-back bulk or
    /// periodic packets, and, at high speed, one packet of every periodic endpoint. Each OUT
    /// endpoint also needs two words for its transfer complete and endpoint disabled entries.
    pub(crate) fn rx_fifo_packet_words(&self, high_speed: bool, new: Option<(EndpointType, u16)>) -> u16 {
        let mut count = 0;
        let mut largest = 0;
        let mut bulk = 0;
        let mut periodic = [0u16; 2];
        let mut periodic_sum = 0;
        let eps = (0..self.endpoint_count())
            .filter_map(|i| self.ep_alloc_get(Direction::Out, i))
            .map(|ep| (ep.ep_type, ep.fifo_size_words))
            .chain(new);
        for (ep_type, words) in eps {
            count += 1;
            largest = largest.max(words);
            match ep_type {
                EndpointType::Bulk => bulk = bulk.max(words),
                EndpointType::Isochronous | EndpointType::Interrupt => {
                    periodic_sum += words + 1;
                    if words > periodic[0] {
                        periodic = [words, periodic[0]];
                    } else {
                        periodic[1] = periodic[1].max(words);
                    }
                }
                EndpointType::Control => {}
            }
        }

        let (p1, p2) = if periodic[0] > bulk {
            (periodic[0], bulk.max(periodic[1]))
        } else {
            (bulk, bulk)
        };
        let with_status = |words: u16| if words == 0 { 0 } else { words + 1 };
        let words = with_status(largest).max(with_status(p1) + with_status(p2));
        let words = if high_speed { words.max(periodic_sum) } else { words };
        words + 2 * count
    }

    pub(crate) fn ep_irq_mask_in(&self) -> u16 {
        (0..self.endpoint_count()).fold(0, |mask, i| {
            if self.ep_alloc_get(Direction::In, i).is_some() {
                mask | (1 << i)
            } else {
                mask
            }
        })
    }

    pub(crate) fn ep_irq_mask_out(&self) -> u16 {
        (0..self.endpoint_count()).fold(0, |mask, i| {
            if self.ep_alloc_get(Direction::Out, i).is_some() {
                mask | (1 << i)
            } else {
                mask
            }
        })
    }

    /// Clears what a previous [`Driver`](crate::Driver) left in the state, so that a new one starts
    /// from no allocated endpoints.
    fn reset(&self) {
        for ep in self.ep_states {
            // SAFETY: no other driver uses this state.
            unsafe {
                *ep.in_alloc.get() = None;
                *ep.out_alloc.get() = None;
            }
            ep.in_enabled.store(false, Ordering::Release);
            ep.out_enabled.store(false, Ordering::Release);
        }
        self.cp_state.setup_ready.store(false, Ordering::Release);
        self.cp_state.setup_pending.store(false, Ordering::Release);
    }

    /// # Safety
    ///
    /// Call only from [`Driver::alloc_endpoint`](crate::Driver::alloc_endpoint) before [`embassy_usb_driver::Driver::start`].
    pub(crate) unsafe fn alloc_slot_write(&self, dir: Direction, index: usize, data: EndpointData) {
        match dir {
            Direction::In => *self.ep_states[index].in_alloc.get() = Some(data),
            Direction::Out => *self.ep_states[index].out_alloc.get() = Some(data),
        }
    }
}

/// Storage object for USB OTG driver state.
pub struct StateStorage<const EP_COUNT: usize, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    cp_state: ControlPipeSetupState,
    ep_states: [EpState; EP_COUNT],
    bus_waker: AtomicWaker,
    mutex: M,
}

impl<const EP_COUNT: usize, M> StateStorage<EP_COUNT, M>
where
    M: SharedRawMutex,
{
    /// Create a new StateStorage.
    pub const fn new(mutex: M) -> Self {
        Self {
            cp_state: ControlPipeSetupState {
                setup_data: [const { AtomicU32::new(0) }; 2],
                setup_ready: AtomicBool::new(false),
                setup_pending: AtomicBool::new(false),
            },
            ep_states: [const {
                EpState {
                    in_waker: AtomicWaker::new(),
                    out_waker: AtomicWaker::new(),
                    out_buffer: UnsafeCell::new(0 as _),
                    out_size: AtomicU16::new(EP_OUT_BUFFER_EMPTY),
                    in_alloc: UnsafeCell::new(None),
                    out_alloc: UnsafeCell::new(None),
                    in_enabled: AtomicBool::new(false),
                    out_enabled: AtomicBool::new(false),
                    in_max_packet_size: AtomicU16::new(0),
                    out_max_packet_size: AtomicU16::new(0),
                    iso_in_missed: AtomicBool::new(false),
                    iso_in_deadline: AtomicU16::new(0),
                    iso_in_rearms: AtomicU16::new(0),
                    iso_in_len: AtomicU16::new(0),
                    in_done_frame: AtomicU16::new(0),
                    iso_in_poll_frame: AtomicU16::new(NO_FRAME),
                    out_xfer: UnsafeCell::new(None),
                }
            }; EP_COUNT],
            bus_waker: AtomicWaker::new(),
            mutex,
        }
    }

    /// Borrow this [`StateStorage`] as a [`State`] for [`OtgInstance`] and the Synopsys [`Driver`](crate::Driver).
    pub fn as_state(&self) -> State<'_, M> {
        State {
            cp_state: &self.cp_state,
            ep_states: self.ep_states.as_slice(),
            bus_waker: &self.bus_waker,
            mutex: self.mutex.share(),
        }
    }
}

/// USB driver config.
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    /// Enable VBUS detection.
    ///
    /// The USB spec requires USB devices monitor for USB cable plug/unplug and react accordingly.
    /// This is done by checking whether there is 5V on the VBUS pin or not.
    ///
    /// If your device is bus-powered (powers itself from the USB host via VBUS), then this is optional.
    /// (If there's no power in VBUS your device would be off anyway, so it's fine to always assume
    /// there's power in VBUS, i.e. the USB cable is always plugged in.)
    ///
    /// If your device is self-powered (i.e. it gets power from a source other than the USB cable, and
    /// therefore can stay powered through USB cable plug/unplug) then you MUST set this to true.
    ///
    /// If you set this to true, you must connect VBUS to PA9 for FS, PB13 for HS, possibly with a
    /// voltage divider. See ST application note AN4879 and the reference manual for more details.
    pub vbus_detection: bool,

    /// Override the VBUS detection.
    ///
    /// Allows for software controlled VBUS detection when 'vbus_detection' is disabled. Connect a
    /// voltage shifted VBUS to any digital input and manually set the USB configuration bits.
    ///
    /// Enable the VBUS valid override with 'vbvaloven' and control the value with 'vbvaloval'.
    /// Enable the A-peripheral session valid override with 'avaloen' and control the value with 'avaloval'.
    /// Enable the B-peripheral session valid override with 'bvaloen' and control the value with 'bvaloval'.
    pub vbus_valid_override: bool,

    /// Enable transceiver delay.
    ///
    /// Some ULPI PHYs like the Microchip USB334x series require a delay between the ULPI register write that initiates
    /// the HS Chirp and the subsequent transmit command, otherwise the HS Chirp does not get executed and the device
    /// enumerates in FS mode. Some USB Link IP like those in the STM32H7 series support adding this delay to work with
    /// the affected PHYs.
    pub xcvrdly: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            vbus_detection: false,
            vbus_valid_override: false,
            xcvrdly: false,
        }
    }
}

/// USB OTG driver.
pub struct Driver<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    config: Config,
    ep_out_buffer: &'d mut [u8],
    ep_out_buffer_offset: usize,
    instance: OtgInstance<'d, M>,
}

impl<'d, M> Driver<'d, M>
where
    M: SharedRawMutex,
{
    /// Initializes the USB OTG peripheral.
    ///
    /// `instance.state` must not be in use by another driver.
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - An internal buffer used to temporarily store received packets.
    /// Must be large enough to fit all OUT endpoint max packet sizes.
    /// Endpoint allocation will fail if it is too small.
    /// * `instance` - The USB OTG peripheral instance and its configuration.
    /// * `config` - The USB driver configuration.
    pub fn new(ep_out_buffer: &'d mut [u8], instance: OtgInstance<'d, M>, config: Config) -> Self {
        instance.state.reset();
        Self {
            config,
            ep_out_buffer,
            ep_out_buffer_offset: 0,
            instance,
        }
    }

    /// FIFO words for the allocated endpoints, and `new` (direction, type, FIFO words) about to be allocated.
    fn needed_fifo_words(&self, new: Option<(Direction, EndpointType, u16)>) -> u16 {
        let st = &self.instance.state;
        let new_out = new.and_then(|(dir, ep_type, words)| (dir == Direction::Out).then_some((ep_type, words)));
        let new_in = new.map_or(0, |(dir, _, words)| if dir == Direction::In { words } else { 0 });
        self.instance.extra_rx_fifo_words
            + st.rx_fifo_packet_words(self.instance.phy_type.high_speed(), new_out)
            + st.ep_fifo_size_in()
            + new_in
    }

    /// Creates an [`Endpoint`] with the given parameters.
    fn alloc_endpoint<D: Dir>(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        full_speed_max_packet_size: u16,
        interval: EndpointInterval,
    ) -> Result<Endpoint<'d, D, M>, EndpointAllocError> {
        trace!(
            "allocating type={:?} mps={:?} fs mps={:?} interval={:?}, dir={:?}",
            ep_type,
            max_packet_size,
            full_speed_max_packet_size,
            interval,
            D::dir()
        );

        // The packet memory holds the largest packet at either speed.
        let buffer_size = max_packet_size.max(full_speed_max_packet_size);

        if D::dir() == Direction::Out {
            if self.ep_out_buffer_offset + buffer_size as usize > self.ep_out_buffer.len() {
                error!("Not enough endpoint out buffer capacity");
                return Err(EndpointAllocError);
            }
        };

        let fifo_size_words = match D::dir() {
            Direction::Out => (buffer_size + 3) / 4,
            // INEPTXFD requires minimum size of 16 words
            Direction::In => u16::max((buffer_size + 3) / 4, 16),
        };

        if self.needed_fifo_words(Some((D::dir(), ep_type, fifo_size_words))) > self.instance.fifo_depth_words {
            error!("Not enough FIFO capacity");
            return Err(EndpointAllocError);
        }

        let dir = D::dir();
        let st = &self.instance.state;
        let endpoint_count = st.endpoint_count();
        let tx_fifo_count = self.instance.tx_fifo_count;

        // Find endpoint slot
        let index = if let Some(addr) = ep_addr {
            // Use the specified endpoint address
            let requested_index = addr.index();
            if requested_index >= endpoint_count {
                return Err(EndpointAllocError);
            }
            if requested_index == 0 && ep_type != EndpointType::Control {
                return Err(EndpointAllocError); // EP0 is reserved for control
            }
            if st.ep_alloc_get(dir, requested_index).is_some() {
                return Err(EndpointAllocError); // Already allocated
            }
            requested_index
        } else {
            // Find any free endpoint slot
            let found = (0..endpoint_count).find(|&i| {
                if i == 0 && ep_type != EndpointType::Control {
                    // reserved for control pipe
                    false
                } else {
                    st.ep_alloc_get(dir, i).is_none()
                }
            });
            match found {
                Some(i) => i,
                None => {
                    error!("No free endpoints available");
                    return Err(EndpointAllocError);
                }
            }
        };

        let tx_fifo = if dir == Direction::In {
            match st.alloc_tx_fifo(index, tx_fifo_count) {
                Some(fifo) => fifo,
                None => {
                    error!("No free TX FIFO");
                    return Err(EndpointAllocError);
                }
            }
        } else {
            0
        };

        unsafe {
            st.alloc_slot_write(
                dir,
                index,
                EndpointData {
                    ep_type,
                    max_packet_size,
                    full_speed_max_packet_size,
                    fifo_size_words,
                    tx_fifo,
                },
            );
        };

        trace!("  index={}", index);

        let ep_state = &self.instance.state.ep_states[index];
        ep_state.set_max_packet_size(dir, max_packet_size);
        if D::dir() == Direction::Out {
            // Buffer capacity check was done above, now allocation cannot fail
            unsafe {
                *ep_state.out_buffer.get() = self.ep_out_buffer.as_mut_ptr().offset(self.ep_out_buffer_offset as _);
            }
            self.ep_out_buffer_offset += buffer_size as usize;
        }

        let mut info = EndpointInfo::new(
            EndpointAddress::from_parts(index, D::dir()),
            ep_type,
            max_packet_size,
            interval,
        );
        info.full_speed_max_packet_size = full_speed_max_packet_size;

        Ok(Endpoint {
            _phantom: PhantomData,
            regs: self.instance.regs,
            mutex: self.instance.state.mutex.share(),
            state: ep_state,
            info,
        })
    }
}

impl<'d, M> embassy_usb_driver::Driver<'d> for Driver<'d, M>
where
    M: SharedRawMutex + 'd,
{
    type EndpointOut = Endpoint<'d, Out, M>;
    type EndpointIn = Endpoint<'d, In, M>;
    type Bus = Bus<'d, M>;

    fn max_speed(&self) -> Speed {
        if self.instance.phy_type.high_speed() {
            Speed::High
        } else {
            Speed::Full
        }
    }

    fn alloc_endpoint_in(&mut self, config: &EndpointConfig) -> Result<Self::EndpointIn, EndpointAllocError> {
        self.alloc_endpoint(
            config.ep_type,
            config.addr,
            config.max_packet_size,
            config.full_speed_max_packet_size,
            config.interval,
        )
    }

    fn alloc_endpoint_out(&mut self, config: &EndpointConfig) -> Result<Self::EndpointOut, EndpointAllocError> {
        self.alloc_endpoint(
            config.ep_type,
            config.addr,
            config.max_packet_size,
            config.full_speed_max_packet_size,
            config.interval,
        )
    }

    fn start(mut self, control_max_packet_size: u16) -> Self::Bus {
        let ep_out = self
            .alloc_endpoint(
                EndpointType::Control,
                None,
                control_max_packet_size,
                control_max_packet_size,
                EndpointInterval::NONE,
            )
            .unwrap();
        let ep_in = self
            .alloc_endpoint(
                EndpointType::Control,
                None,
                control_max_packet_size,
                control_max_packet_size,
                EndpointInterval::NONE,
            )
            .unwrap();
        assert_eq!(ep_out.info.addr.index(), 0);
        assert_eq!(ep_in.info.addr.index(), 0);

        trace!("start");

        let regs = self.instance.regs;
        let setup_state = self.instance.state.cp_state;
        let mutex = self.instance.state.mutex.share();
        let control = ControlPipe {
            max_packet_size: control_max_packet_size,
            setup_state,
            ep_out,
            ep_in,
            regs,
            mutex,
            power_events: self.config.vbus_detection || self.config.vbus_valid_override,
        };
        Bus {
            config: self.config,
            inited: false,
            instance: self.instance,
            control,
        }
    }
}

/// The maximum time to wait for a handshake from the core.
///
/// The core completes each of these handshakes in one or two USB frames. The limit prevents an
/// unlimited wait if the core does not answer. These waits occur on the control path.
#[cfg(feature = "embassy-time")]
const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(10);

/// The TXFNUM value that selects all the transmit FIFOs.
const TX_FIFO_ALL: u8 = 0x10;

/// Waits until `cond` is true.
///
/// Returns false if `cond` does not become true before [`HANDSHAKE_TIMEOUT`].
///
/// Loops indefinitely without `embassy-time`.
fn wait_for(mut cond: impl FnMut() -> bool) -> bool {
    #[cfg(feature = "embassy-time")]
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    loop {
        if cond() {
            return true;
        }

        #[cfg(feature = "embassy-time")]
        if Instant::now() >= deadline {
            return false;
        }
    }
}

/// The mask of DSTS.FNSOF, which counts microframes at high speed (14 bits) and frames at full
/// speed (11 bits).
fn frame_mask(high_speed: bool) -> u16 {
    if high_speed { (1 << 14) - 1 } else { (1 << 11) - 1 }
}

/// Flushes one transmit FIFO, or all of them if `txfnum` is [`TX_FIFO_ALL`].
fn flush_tx_fifo(regs: Otg, txfnum: u8) {
    regs.grstctl().write(|w| {
        w.set_txfflsh(true);
        w.set_txfnum(txfnum);
    });
    if !wait_for(|| !regs.grstctl().read().txfflsh()) {
        warn!("timeout during the flush of tx fifo {}", txfnum);
    }
}

/// Flushes the receive FIFO. All the OUT endpoints share this FIFO.
fn flush_rx_fifo(regs: Otg) {
    regs.grstctl().write(|w| w.set_rxfflsh(true));
    if !wait_for(|| !regs.grstctl().read().rxfflsh()) {
        warn!("timeout during the flush of the rx fifo");
    }
}

/// Stops a transfer that is in progress on an IN endpoint.
///
/// The NAK must be effective before the software sets EPDIS. If the software does not do these
/// steps, EPENA stays set. The endpoint then does not operate again, because no other code
/// clears EPENA.
///
/// The transmit FIFO of the endpoint keeps the data of the stopped transfer. The caller must
/// flush that FIFO if the data is no longer necessary.
fn abort_in_endpoint(regs: Otg, index: usize) {
    let ctl = regs.diepctl(index);
    let int = regs.diepint(index);

    ctl.modify(|w| w.set_snak(true));
    if !wait_for(|| int.read().inepne()) {
        warn!("timeout during the wait for inepne on in ep={}", index);
    }

    ctl.modify(|w| {
        w.set_snak(true);
        w.set_epdis(true);
    });
    if !wait_for(|| int.read().epdisd()) {
        warn!("timeout during the wait for epdisd on in ep={}", index);
    }
    int.write(|w| w.set_epdisd(true));
}

/// Sets `SODDFRM` when `frame` is odd, and `SD0PID` when `frame` is even.
///
/// Call with [`State::mutex`] held.
fn set_in_frame_parity(regs: Otg, index: usize, frame: u16) {
    regs.diepctl(index).modify(|w| {
        if frame & 1 == 1 {
            w.set_soddfrm_sd1pid(true);
        } else {
            w.set_sd0pid_sevnfrm(true);
        }
    });
}

/// Stops a transfer that is in progress on an OUT endpoint.
///
/// The core disables an OUT endpoint only when the global OUT NAK is effective. All the OUT
/// endpoints share the receive FIFO. Thus this function does not flush that FIFO.
///
/// # Interrupts
///
/// Do not call this function with the interrupts masked. The core makes the global OUT NAK
/// effective only after the software reads a status entry from the receive FIFO.
/// [`on_interrupt`] does that read. If the interrupt cannot occur, the wait for GOUTNAKEFF is
/// never successful, and the subsequent wait for EPDISD is also never successful, because the
/// core does not obey EPDIS before the global OUT NAK is effective.
///
/// # Duration
///
/// This function keeps control for approximately 1.2 ms. The measurements show an almost
/// constant value, thus the core appears to make the global OUT NAK effective on a boundary
/// between two frames. The caller pays this time one time for each OUT endpoint that it
/// disables while the endpoint is active.
fn abort_out_endpoint(regs: Otg, index: usize) {
    let ctl = regs.doepctl(index);
    let int = regs.doepint(index);

    regs.dctl().modify(|w| w.set_sgonak(true));
    if !wait_for(|| regs.gintsts().read().goutnakeff()) {
        warn!("timeout during the wait for goutnakeff on out ep={}", index);
    }

    ctl.modify(|w| {
        w.set_snak(true);
        w.set_epdis(true);
    });
    // The interrupts are not masked here, thus [`on_interrupt`] can clear all the bits of
    // DOEPINT before this loop reads EPDISD. Thus also accept a clear EPENA, which the core
    // sets to 0 when it disables the endpoint. The interrupt handler does not write DOEPCTL.
    if !wait_for(|| int.read().epdisd() || !ctl.read().epena()) {
        warn!("timeout during the wait for epdisd on out ep={}", index);
    }
    int.write(|w| w.set_epdisd(true));

    regs.dctl().modify(|w| w.set_cgonak(true));
}

/// Tells if an endpoint of this type has a data toggle that the software must set to DATA0.
///
/// A control endpoint gets its toggle from the stage of the transfer. For an isochronous
/// endpoint, the same register bit selects the parity of the frame.
fn has_data_toggle(ep_type: EndpointType) -> bool {
    matches!(ep_type, EndpointType::Bulk | EndpointType::Interrupt)
}

impl EpState {
    /// The allocation of this endpoint in the given direction, if any.
    /// The max packet size of the endpoint in `dir` at the speed of the last bus reset.
    fn max_packet_size(&self, dir: Direction) -> u16 {
        match dir {
            Direction::In => self.in_max_packet_size.load(Ordering::Relaxed),
            Direction::Out => self.out_max_packet_size.load(Ordering::Relaxed),
        }
    }

    fn set_max_packet_size(&self, dir: Direction, max_packet_size: u16) {
        match dir {
            Direction::In => self.in_max_packet_size.store(max_packet_size, Ordering::Relaxed),
            Direction::Out => self.out_max_packet_size.store(max_packet_size, Ordering::Relaxed),
        }
    }

    fn alloc(&self, dir: Direction) -> Option<&EndpointData> {
        unsafe {
            match dir {
                Direction::In => (*self.in_alloc.get()).as_ref(),
                Direction::Out => (*self.out_alloc.get()).as_ref(),
            }
        }
    }
}

/// Set or clear the STALL handshake of an endpoint.
///
/// Shared by [`Bus::endpoint_set_stalled`] and [`Endpoint::set_stalled`], so that a class
/// driver can halt its own endpoint without access to the bus.
fn set_endpoint_stalled<M: SharedRawMutex>(
    regs: Otg,
    mutex: M,
    ep_state: &EpState,
    index: usize,
    dir: Direction,
    stalled: bool,
) {
    // The software must set the data toggle to DATA0 when it clears a halt (USB 2.0
    // §9.4.5). If it does not, the host and the device do not agree. The receiver then
    // ignores each subsequent packet, because the packet looks like a re-transmission.
    let reset_toggle = !stalled && ep_state.alloc(dir).is_some_and(|ep| has_data_toggle(ep.ep_type));
    let in_tx_fifo = ep_state.alloc(Direction::In).map(|ep| ep.tx_fifo);

    match dir {
        Direction::Out => {
            mutex.lock(|| {
                regs.doepctl(index).modify(|w| {
                    w.set_stall(stalled);
                    if reset_toggle {
                        w.set_sd0pid_sevnfrm(true);
                    }
                });
            });

            ep_state.out_waker.wake();
        }
        Direction::In => {
            mutex.lock(|| {
                // A stall of an endpoint with a transfer in progress needs the full stop
                // sequence. If the software only sets STALL, EPENA stays set. The endpoint
                // then does not operate again.
                if stalled && regs.diepctl(index).read().epena() {
                    abort_in_endpoint(regs, index);
                    if let Some(tx_fifo) = in_tx_fifo {
                        flush_tx_fifo(regs, tx_fifo);
                    }
                }

                regs.diepctl(index).modify(|w| {
                    w.set_stall(stalled);
                    w.set_epena(false);
                    if reset_toggle {
                        w.set_sd0pid_sevnfrm(true);
                    }
                });
            });

            ep_state.in_waker.wake();
        }
    }
}

/// Get whether the STALL handshake is set on an endpoint.
fn is_endpoint_stalled(regs: Otg, index: usize, dir: Direction) -> bool {
    match dir {
        Direction::Out => regs.doepctl(index).read().stall(),
        Direction::In => regs.diepctl(index).read().stall(),
    }
}

/// USB bus.
pub struct Bus<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    config: Config,
    instance: OtgInstance<'d, M>,
    inited: bool,
    control: ControlPipe<'d, M>,
}

impl<'d, M> Bus<'d, M>
where
    M: SharedRawMutex,
{
    /// Checks for bus events, without a pending SETUP packet.
    fn poll_bus(&mut self, cx: &mut Context<'_>) -> Poll<Event> {
        if !self.inited {
            self.init_device();
            // If no vbus detection, just return a single PowerDetected event at startup.
            if !self.config.vbus_detection && !self.config.vbus_valid_override {
                return Poll::Ready(Event::PowerDetected);
            }
        }

        let regs = self.instance.regs;
        let st = self.instance.state.clone();
        st.bus_waker.register(cx.waker());

        let mut ints = regs.gintsts().read();

        if ints.srqint() {
            trace!("vbus detected");

            regs.gintsts().write(|w| w.set_srqint(true)); // clear
            self.restore_irqs();

            if self.config.vbus_detection || self.config.vbus_valid_override {
                return Poll::Ready(Event::PowerDetected);
            }
        }

        if ints.otgint() {
            let otgints = regs.gotgint().read();
            regs.gotgint().write_value(otgints); // clear all
            self.restore_irqs();

            if otgints.sedet() {
                trace!("vbus removed");
                if self.config.vbus_detection || self.config.vbus_valid_override {
                    self.disable_all_endpoints();
                    return Poll::Ready(Event::PowerRemoved);
                }
            }
        }

        if ints.usbrst() {
            trace!("reset");

            self.set_clock_gating(false);
            self.init_fifo();
            self.configure_endpoints();

            // Reset address
            st.mutex.lock(|| {
                regs.dcfg().modify(|w| {
                    w.set_dad(0);
                });
            });

            // A suspend from before the reset is no longer applicable, because the reset
            // signal ends the suspend state. If this bit stays set, the next poll reports a
            // suspend that did not occur. `embassy-usb` then waits for a resume and does not
            // answer SETUP packets. Thus the enumeration does not complete.
            regs.gintsts().write(|w| {
                w.set_usbrst(true);
                w.set_usbsusp(true);
            });
            // `ints` is a copy of the register from before this clear. The software must
            // also clear the bit in the copy. If it does not, the suspend condition below
            // uses the old value.
            ints.set_usbsusp(false);
            self.restore_irqs();
        }

        if ints.enumdne() {
            trace!("enumdne");

            let speed = regs.dsts().read().enumspd();
            let trdt = (self.instance.calculate_trdt_fn)(speed);
            trace!("  speed={} trdt={}", speed.to_bits(), trdt);
            regs.gusbcfg().modify(|w| w.set_trdt(trdt));
            let usb_speed = match speed {
                vals::Dspd::HIGH_SPEED => Speed::High,
                vals::Dspd::FULL_SPEED_EXTERNAL | vals::Dspd::FULL_SPEED_INTERNAL => Speed::Full,
                vals::Dspd::LOW_SPEED => Speed::Low,
            };
            self.set_endpoint_speed(usb_speed != Speed::High);

            // Clear a suspend that is no longer applicable here also. An earlier poll can
            // process the reset. The core can set USBSUSP again after that poll.
            regs.gintsts().write(|w| {
                w.set_usbsusp(true);
                w.set_enumdne(true);
            });
            self.restore_irqs();

            return Poll::Ready(Event::Reset(usb_speed));
        }

        if ints.usbsusp() {
            trace!("suspend");
            regs.gintsts().write(|w| w.set_usbsusp(true)); // clear
            self.restore_irqs();
            self.set_clock_gating(true);
            return Poll::Ready(Event::Suspend);
        }

        if ints.wkupint() {
            trace!("resume");
            self.set_clock_gating(false);
            regs.gintsts().write(|w| w.set_wkupint(true)); // clear
            self.restore_irqs();
            return Poll::Ready(Event::Resume);
        }

        Poll::Pending
    }

    fn restore_irqs(&mut self) {
        self.instance.regs.gintmsk().write(|w| {
            w.set_usbrst(true);
            w.set_enumdnem(true);
            w.set_usbsuspm(true);
            w.set_wuim(true);
            w.set_iepint(true);
            w.set_oepint(true);
            w.set_rxflvlm(true);
            w.set_srqim(true);
            w.set_otgint(true);
            w.set_iisoixfrm(true);
            w.set_ipxfrm_iisooxfrm(true);
        });
    }

    /// Returns the PHY type.
    pub fn phy_type(&self) -> PhyType {
        self.instance.phy_type
    }

    /// Applies a DWC2 core soft reset.
    pub fn core_soft_reset(&mut self) {
        let r = self.instance.regs;

        // Wait for AHB idle
        while !r.grstctl().read().ahbidl() {}

        r.grstctl().write(|w| {
            w.set_csrst(true);
        });

        // Wait until the reset done
        loop {
            let grstctl = r.grstctl().read();
            if !grstctl.csrst() || grstctl.csrstdone() {
                break;
            }
        }

        // On synchronous-reset cores, CSRSTDONE is W1C. Preserve it in the writeback so it gets cleared.
        r.grstctl().modify(|w| {
            w.set_csrst(false);
        });
    }

    /// Configures the PHY as a device.
    pub fn configure_as_device(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        // Read PHY data width from GHWCFG4:
        // 0 = 8-bit only, 1 = 16-bit only, 2 = software selectable (default to 8-bit)
        let hw_width = r.hwcfg4().read().utmi_phy_data_width();
        r.gusbcfg().write(|w| {
            // Force device mode
            w.set_fdmod(true);

            match phy_type {
                PhyType::InternalFullSpeed => {
                    // Select embedded FS PHY
                    w.set_physel(true);
                    w.set_ulpi_utmi_sel(false);
                    w.set_phyif(false);
                }
                PhyType::InternalHighSpeed => {
                    // Select UTMI+ PHY, determine data width from hardware
                    w.set_physel(false);
                    w.set_ulpi_utmi_sel(false);
                    w.set_phyif(hw_width == 1);
                    // Disable ULPI-specific settings
                    w.set_ulpievbusd(false);
                    w.set_ulpievbusi(false);
                    w.set_ulpifsls(false);
                    w.set_ulpicsm(false);
                }
                PhyType::ExternalFullSpeed | PhyType::ExternalHighSpeed => {
                    // Select ULPI external PHY, single data rate
                    w.set_physel(false);
                    w.set_ulpi_utmi_sel(true);
                    w.set_phyif(false);
                    w.set_ddr_sel(false);
                    // Disable external VBUS source
                    w.set_ulpievbusd(false);
                    w.set_ulpievbusi(false);
                    // Disable ULPI FS/LS mode
                    w.set_ulpifsls(false);
                    w.set_ulpicsm(false);
                }
            }
        });

        // Wait for device mode ready
        while r.gintsts().read().cmod() {}
    }

    /// Applies configuration specific to
    /// Core ID 0x0000_1100 and 0x0000_1200
    pub fn config_v1(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;
        assert!(phy_type != PhyType::InternalHighSpeed);

        r.gccfg_v1().modify(|w| {
            // Enable internal full-speed PHY, logic is inverted
            w.set_pwrdwn(phy_type.internal());
        });

        // F429-like chips have the GCCFG.NOVBUSSENS bit
        r.gccfg_v1().modify(|w| {
            w.set_novbussens(!self.config.vbus_detection);
            w.set_vbusasen(false);
            w.set_vbusbsen(self.config.vbus_detection);
            w.set_sofouten(false);
        });
    }

    /// Applies configuration specific to
    /// Core ID 0x0000_2000, 0x0000_2100, 0x0000_2300, 0x0000_3000 and 0x0000_3100
    pub fn config_v2v3(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        // F446-like chips have the GCCFG.VBDEN bit with the opposite meaning
        r.gccfg_v2().modify(|w| {
            // Enable internal full-speed PHY, logic is inverted
            w.set_pwrdwn(phy_type.internal() && !phy_type.high_speed());
            w.set_phyhsen(phy_type.internal() && phy_type.high_speed());
        });

        r.gccfg_v2().modify(|w| {
            w.set_vbden(self.config.vbus_detection);
        });

        // Force B-peripheral session
        r.gotgctl().modify(|w| {
            w.set_bvaloen(!self.config.vbus_detection);
            w.set_bvaloval(true);
        });
    }

    /// Applies configuration specific to
    /// Core ID 0x0000_5000
    pub fn config_v5(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        if phy_type == PhyType::InternalHighSpeed {
            r.gccfg_v3().modify(|w| {
                w.set_vbvaloven(!self.config.vbus_detection);
                if !self.config.vbus_valid_override {
                    w.set_vbvaloval(!self.config.vbus_detection);
                }
                w.set_vbden(self.config.vbus_detection);
            });
        } else {
            r.gotgctl().modify(|w| {
                w.set_bvaloen(!self.config.vbus_detection);
                if !self.config.vbus_valid_override {
                    w.set_bvaloval(!self.config.vbus_detection);
                }
            });
            r.gccfg_v3().modify(|w| {
                w.set_vbden(self.config.vbus_detection);
            });
        }
    }

    /// Gate or ungate the OTG PHY clock (and HCLK on high-speed cores with `hclk_gating`) via `PCGCCTL`.
    ///
    /// See RM0368 §22.8 / RM0515 §44.4 (`STPPCLK` and `GATEHCLK`).
    #[inline(never)]
    fn set_clock_gating(&self, gated: bool) {
        self.instance.regs.pcgcctl().modify(|w| {
            w.set_stppclk(gated);
            // GATEHCLK is only present on HS cores.
            if self.instance.phy_type.high_speed() && (self.instance.hclk_gating || !gated) {
                w.set_gatehclk(gated);
            }
        });
    }

    fn init(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        self.set_clock_gating(false);

        // Soft disconnect.
        r.dctl().write(|w| w.set_sdis(true));

        // Set speed.
        r.dcfg().write(|w| {
            w.set_pfivl(vals::Pfivl::FRAME_INTERVAL_80);
            w.set_dspd(phy_type.to_dspd());
            if self.config.xcvrdly {
                w.set_xcvrdly(true);
            }
        });

        // Unmask transfer complete EP interrupt
        r.diepmsk().write(|w| {
            w.set_xfrcm(true);
        });

        // Unmask SETUP received EP interrupt
        r.doepmsk().write(|w| {
            w.set_stupm(true);
        });

        // Unmask and clear core interrupts
        self.restore_irqs();
        r.gintsts().write_value(regs::Gintsts(0xFFFF_FFFF));

        // Unmask global interrupt
        r.gahbcfg().write(|w| {
            w.set_gint(true); // unmask global interrupt
        });

        // Connect
        r.dctl().write(|w| w.set_sdis(false));
    }

    fn init_fifo(&mut self) {
        trace!("init_fifo");

        let regs = self.instance.regs;
        // Configure RX fifo size. All endpoints share the same FIFO area.
        let st = &self.instance.state;
        // ERRATA NOTE: Don't interrupt FIFOs being written to. The interrupt
        // handler COULD interrupt us here and do FIFO operations, so ensure
        // the interrupt does not occur.
        st.mutex.lock(|| {
            let rx_fifo_size_words =
                self.instance.extra_rx_fifo_words + st.rx_fifo_packet_words(self.instance.phy_type.high_speed(), None);
            trace!("configuring rx fifo size={}", rx_fifo_size_words);

            regs.grxfsiz().modify(|w| w.set_rxfd(rx_fifo_size_words));

            // Share the FIFO space that no endpoint uses between the bulk IN endpoints, so that
            // `write_transfer` can queue several packets.
            let is_bulk_in = |ep: &EndpointData| ep.ep_type == EndpointType::Bulk;
            let bulk_in_count = (1..st.endpoint_count())
                .filter_map(|i| st.ep_alloc_get(Direction::In, i))
                .filter(|ep| is_bulk_in(ep))
                .count() as u16;
            let spare_words = self.instance.fifo_depth_words - rx_fifo_size_words - st.ep_fifo_size_in();

            // Configure TX (USB in direction) fifo size for each endpoint
            let mut fifo_top = rx_fifo_size_words;
            for i in 0..st.endpoint_count() {
                if let Some(ep) = st.ep_alloc_get(Direction::In, i) {
                    let mut fifo_size_words = ep.fifo_size_words;
                    if i != 0 && is_bulk_in(ep) {
                        let packet_words = ep.max_packet_size.div_ceil(4);
                        fifo_size_words += spare_words / bulk_in_count / packet_words * packet_words;
                    }

                    trace!(
                        "configuring tx fifo ep={}, fifo={}, offset={}, size={}",
                        i, ep.tx_fifo, fifo_top, fifo_size_words
                    );

                    let dieptxf = if ep.tx_fifo == 0 {
                        regs.dieptxf0()
                    } else {
                        regs.dieptxf(ep.tx_fifo as usize - 1)
                    };

                    dieptxf.write(|w| {
                        w.set_fd(fifo_size_words);
                        w.set_sa(fifo_top);
                    });

                    fifo_top += fifo_size_words;
                }
            }

            assert!(
                fifo_top <= self.instance.fifo_depth_words,
                "FIFO allocations exceeded maximum capacity"
            );

            // Flush fifos, separately
            flush_tx_fifo(regs, TX_FIFO_ALL);
            flush_rx_fifo(regs);
        });
    }

    /// Switches the endpoints to their max packet size at full speed (`true`) or high speed.
    ///
    /// A bus reset disables them, so they get the new size before they are enabled.
    fn set_endpoint_speed(&mut self, full_speed: bool) {
        let regs = self.instance.regs;
        let st = &self.instance.state;
        for index in 1..st.endpoint_count() {
            let ep_state = &st.ep_states[index];
            if let Some(ep) = st.ep_alloc_get(Direction::In, index) {
                let max_packet_size = ep.max_packet_size_at(full_speed);
                ep_state.set_max_packet_size(Direction::In, max_packet_size);
                st.mutex
                    .lock(|| regs.diepctl(index).modify(|w| w.set_mpsiz(max_packet_size)));
            }
            if let Some(ep) = st.ep_alloc_get(Direction::Out, index) {
                let max_packet_size = ep.max_packet_size_at(full_speed);
                ep_state.set_max_packet_size(Direction::Out, max_packet_size);
                st.mutex.lock(|| {
                    regs.doepctl(index).modify(|w| w.set_mpsiz(max_packet_size));
                    regs.doeptsiz(index).modify(|w| w.set_xfrsiz(max_packet_size as _));
                });
            }
        }
    }

    fn configure_endpoints(&mut self) {
        trace!("configure_endpoints");

        let regs = self.instance.regs;
        let st = &self.instance.state;

        // Discard the data that the device received before the reset. The FIFOs are empty now.
        // A packet or a SETUP in these buffers is from the previous session. If the software
        // keeps this data, the stack receives it as data from after the reset.
        st.cp_state.setup_ready.store(false, Ordering::Release);
        st.cp_state.setup_pending.store(false, Ordering::Release);
        for ep in st.ep_states {
            ep.out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
        }

        // Configure IN endpoints
        for index in 0..st.endpoint_count() {
            if let Some(ep) = st.ep_alloc_get(Direction::In, index) {
                st.mutex.lock(|| {
                    // A write of 0 to EPENA does not stop a transfer. If the connection stopped
                    // during a transfer, EPENA stays set, and it stays set through each
                    // subsequent reset. The endpoint then does not operate again. For endpoint
                    // 0 this makes the device permanently unusable.
                    if regs.diepctl(index).read().epena() {
                        abort_in_endpoint(regs, index);
                        flush_tx_fifo(regs, ep.tx_fifo);
                    }

                    regs.diepctl(index).write(|w| {
                        if index == 0 {
                            w.set_mpsiz(ep0_mpsiz(ep.max_packet_size));
                        } else {
                            w.set_mpsiz(st.ep_states[index].max_packet_size(Direction::In));
                            w.set_eptyp(to_eptyp(ep.ep_type));
                            w.set_sd0pid_sevnfrm(true);
                            w.set_txfnum(ep.tx_fifo);
                            w.set_snak(true);
                        }
                    });
                });
                // Mirror USBAEP: hardwired on for EP0, cleared by the write above for the rest.
                st.ep_states[index].in_enabled.store(index == 0, Ordering::Release);
            }
        }

        // Configure OUT endpoints
        for index in 0..st.endpoint_count() {
            if let Some(ep) = st.ep_alloc_get(Direction::Out, index) {
                st.mutex.lock(|| {
                    let max_packet_size = st.ep_states[index].max_packet_size(Direction::Out);
                    regs.doepctl(index).write(|w| {
                        if index == 0 {
                            w.set_mpsiz(ep0_mpsiz(ep.max_packet_size));
                        } else {
                            w.set_mpsiz(max_packet_size);
                            w.set_eptyp(to_eptyp(ep.ep_type));
                            w.set_sd0pid_sevnfrm(true);
                        }
                    });

                    regs.doeptsiz(index).modify(|w| {
                        w.set_xfrsiz(max_packet_size as _);
                        if index == 0 {
                            w.set_rxdpid_stupcnt(3);
                        } else {
                            w.set_pktcnt(1);
                        }
                    });

                    if index == 0 {
                        regs.doepctl(index).modify(|w| {
                            w.set_epena(true);
                            w.set_cnak(true);
                        });
                    }
                });
                // Mirror USBAEP: hardwired on for EP0, cleared by the write above for the rest.
                st.ep_states[index].out_enabled.store(index == 0, Ordering::Release);
            }
        }

        // Enable IRQs for allocated endpoints
        regs.daintmsk().modify(|w| {
            w.set_iepm(st.ep_irq_mask_in());
            w.set_oepm(st.ep_irq_mask_out());
        });

        // The stores above disabled each endpoint that is not endpoint 0. Wake the futures that
        // wait on these endpoints. The futures then read the new value and report `Disabled`. If
        // the software does not wake them, they continue to wait with data from the previous
        // session.
        for ep in st.ep_states {
            ep.in_waker.wake();
            ep.out_waker.wake();
        }
    }

    fn disable_all_endpoints(&mut self) {
        let regs = self.instance.regs;
        let st = &self.instance.state;

        // This function runs when the bus power is no longer present. Thus it does not use the
        // stop sequences of [`abort_in_endpoint`] and [`abort_out_endpoint`]: the core cannot
        // complete a handshake without a bus, and each wait would use all of its timeout. It is
        // also not necessary to stop the transfers, because the connection is no longer present.
        //
        // A stale EPENA can stay set on an endpoint. For an IN endpoint, `configure_endpoints`
        // clears it at the next reset. For an OUT endpoint it stays set, but it has no effect:
        // USBAEP is clear, thus the endpoint is not active, `configure_endpoints` programs
        // DOEPTSIZ again, and `endpoint_set_enabled` sets EPENA again when it primes the
        // endpoint.
        for i in 0..st.endpoint_count() {
            st.mutex.lock(|| {
                regs.diepctl(i).modify(|w| w.set_usbaep(false));
                regs.doepctl(i).modify(|w| w.set_usbaep(false));
            });

            st.ep_states[i].in_enabled.store(false, Ordering::Release);
            st.ep_states[i].out_enabled.store(false, Ordering::Release);
            // Wake the futures that wait on these endpoints, so that they report `Disabled`.
            st.ep_states[i].in_waker.wake();
            st.ep_states[i].out_waker.wake();
        }
    }

    /// Initialize the device core once before polling for events.
    pub fn init_device(&mut self) {
        if !self.inited {
            self.init();
            self.inited = true;
        }
    }

    /// Deinitialize the device.
    pub fn deinit_device(&mut self) {
        if self.inited {
            self.inited = false;
            self.set_clock_gating(false);
            // Soft disconnect, so the host sees the device go away. Without it, the pull-up stays
            // on, and the host keeps talking to a device that no longer answers.
            self.instance.regs.dctl().modify(|w| w.set_sdis(true));
            for ep in self.instance.state.ep_states {
                ep.in_enabled.store(false, Ordering::Release);
                ep.out_enabled.store(false, Ordering::Release);
                // Wake the futures that wait on these endpoints, so that they report `Disabled`.
                // If the software does not wake them, they wait for data that cannot come.
                ep.in_waker.wake();
                ep.out_waker.wake();
            }
        }
    }
}

impl<'d, M> embassy_usb_driver::Bus for Bus<'d, M>
where
    M: SharedRawMutex,
{
    async fn poll(&mut self) -> Event {
        poll_fn(|cx| match self.poll_bus(cx) {
            Poll::Ready(evt) => Poll::Ready(evt),
            // A bus event goes first: it makes a SETUP received before it stale.
            Poll::Pending => self.control.poll_setup(cx).map(Event::Setup),
        })
        .await
    }

    fn control_max_packet_size(&self) -> usize {
        self.control.max_packet_size()
    }

    async fn control_data_out(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        self.control.data_out_transfer(buf).await
    }

    async fn control_data_in(&mut self, data: &[u8], needs_zlp: bool) -> Result<(), EndpointDisabledError> {
        self.control.data_in_transfer(data, needs_zlp).await
    }

    async fn control_accept(&mut self) {
        self.control.accept().await
    }

    async fn control_reject(&mut self) {
        self.control.reject().await
    }

    async fn control_accept_set_address(&mut self, addr: u8) {
        self.control.accept_set_address(addr).await
    }

    async fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        trace!("endpoint_set_stalled ep={:?} en={}", ep_addr, stalled);

        let regs = self.instance.regs;
        let st = self.instance.state.clone();

        assert!(
            ep_addr.index() < st.endpoint_count(),
            "endpoint_set_stalled index {} out of range",
            ep_addr.index()
        );

        set_endpoint_stalled(
            regs,
            st.mutex,
            &st.ep_states[ep_addr.index()],
            ep_addr.index(),
            ep_addr.direction(),
            stalled,
        );
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        assert!(
            ep_addr.index() < self.instance.state.endpoint_count(),
            "endpoint_is_stalled index {} out of range",
            ep_addr.index()
        );

        is_endpoint_stalled(self.instance.regs, ep_addr.index(), ep_addr.direction())
    }

    async fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        trace!("endpoint_set_enabled ep={:?} en={}", ep_addr, enabled);

        assert!(
            ep_addr.index() < self.instance.state.endpoint_count(),
            "endpoint_set_enabled index {} out of range",
            ep_addr.index()
        );

        let regs = self.instance.regs;
        let st = &self.instance.state;
        let reset_toggle = st
            .ep_alloc_get(ep_addr.direction(), ep_addr.index())
            .is_some_and(|ep| has_data_toggle(ep.ep_type));

        match ep_addr.direction() {
            Direction::Out => {
                // Cancel a transfer that is active. This step is not in the critical section
                // below, because the interrupt handler must run for the global OUT NAK to
                // become effective. Refer to [`abort_out_endpoint`].
                if !enabled && regs.doepctl(ep_addr.index()).read().epena() {
                    abort_out_endpoint(regs, ep_addr.index());
                }

                st.mutex.lock(|| {
                    // Drop a packet received before the endpoint was disabled.
                    if !enabled {
                        st.ep_states[ep_addr.index()]
                            .out_size
                            .store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
                    }

                    regs.doepctl(ep_addr.index()).modify(|w| {
                        w.set_usbaep(enabled);
                        // A change of the configuration or of the alternate setting sets the
                        // data toggle of each related endpoint to DATA0 (USB 2.0 §9.1.1.5).
                        if enabled && reset_toggle {
                            w.set_sd0pid_sevnfrm(true);
                        }
                    });

                    // When re-enabling a non-EP0 OUT endpoint, prime it to receive a packet.
                    // Without this, the endpoint stays idle after reconnect and silently drops data.
                    if enabled && ep_addr.index() != 0 {
                        if st.ep_alloc_get(Direction::Out, ep_addr.index()).is_some() {
                            let max_packet_size = st.ep_states[ep_addr.index()].max_packet_size(Direction::Out);
                            regs.doeptsiz(ep_addr.index()).modify(|w| {
                                w.set_xfrsiz(max_packet_size as _);
                                w.set_pktcnt(1);
                            });
                            regs.doepctl(ep_addr.index()).modify(|w| {
                                w.set_cnak(true);
                                w.set_epena(true);
                            });
                        }
                    }
                });

                st.ep_states[ep_addr.index()]
                    .out_enabled
                    .store(enabled, Ordering::Release);
                // Wake `Endpoint::wait_enabled()`
                st.ep_states[ep_addr.index()].out_waker.wake();
            }
            Direction::In => {
                st.mutex.lock(|| {
                    // cancel transfer if active
                    if regs.diepctl(ep_addr.index()).read().epena() {
                        abort_in_endpoint(regs, ep_addr.index());
                    }

                    regs.diepctl(ep_addr.index()).modify(|w| {
                        w.set_usbaep(enabled);
                        // Set NAK on enable so the endpoint NAKs IN tokens until the
                        // application queues a transfer. Clearing NAK prematurely causes
                        // the host to see unexpected empty packets.
                        if enabled {
                            w.set_snak(true);
                        }
                        // A change of the configuration or of the alternate setting sets the
                        // data toggle of each related endpoint to DATA0 (USB 2.0 §9.1.1.5).
                        if enabled && reset_toggle {
                            w.set_sd0pid_sevnfrm(true);
                        }
                    });

                    if let Some(ep) = st.ep_alloc_get(Direction::In, ep_addr.index()) {
                        flush_tx_fifo(regs, ep.tx_fifo);
                    }
                });

                st.ep_states[ep_addr.index()]
                    .in_enabled
                    .store(enabled, Ordering::Release);
                // Wake `Endpoint::wait_enabled()`
                st.ep_states[ep_addr.index()].in_waker.wake();
            }
        }
    }

    fn endpoint_is_enabled(&mut self, ep_addr: EndpointAddress) -> bool {
        assert!(
            ep_addr.index() < self.instance.state.endpoint_count(),
            "endpoint_is_enabled index {} out of range",
            ep_addr.index()
        );
        match ep_addr.direction() {
            Direction::Out => self.instance.state.ep_states[ep_addr.index()]
                .out_enabled
                .load(Ordering::Acquire),
            Direction::In => self.instance.state.ep_states[ep_addr.index()]
                .in_enabled
                .load(Ordering::Acquire),
        }
    }

    async fn enable(&mut self) {
        trace!("enable");
        self.init_device();
        // TODO: enable the peripheral once enable/disable semantics are cleared up in embassy-usb
    }

    async fn disable(&mut self) {
        trace!("disable");

        // TODO: disable the peripheral once enable/disable semantics are cleared up in embassy-usb
        self.deinit_device();
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        #[cfg(feature = "embassy-time")]
        {
            let r = self.instance.regs;

            // Re-enable PHY clock gated during suspend.
            self.set_clock_gating(false);

            // Assert resume K-state on D+/D-.
            // USB 2.0 spec §7.1.7.7: TDRSMUP requires 1–15 ms of resume signaling.
            r.dctl().modify(|w| w.set_rwusig(true));
            embassy_time::Timer::after_millis(10).await;
            r.dctl().modify(|w| w.set_rwusig(false));

            Ok(())
        }

        #[cfg(not(feature = "embassy-time"))]
        {
            Err(Unsupported)
        }
    }
}

/// USB endpoint direction.
trait Dir {
    /// Returns the direction value.
    fn dir() -> Direction;
}

/// Marker type for the "IN" direction.
pub enum In {}
impl Dir for In {
    fn dir() -> Direction {
        Direction::In
    }
}

/// Marker type for the "OUT" direction.
pub enum Out {}
impl Dir for Out {
    fn dir() -> Direction {
        Direction::Out
    }
}

/// USB endpoint.
pub struct Endpoint<'d, D, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    _phantom: PhantomData<D>,
    regs: Otg,
    info: EndpointInfo,
    state: &'d EpState,
    mutex: M,
}

impl<'d, M> embassy_usb_driver::Endpoint for Endpoint<'d, In, M>
where
    M: SharedRawMutex,
{
    fn info(&self) -> EndpointInfo {
        let mut info = self.info;
        info.max_packet_size = self.max_packet_size();
        info
    }

    async fn wait_enabled(&mut self) {
        poll_fn(|cx| {
            self.state.in_waker.register(cx.waker());

            if self.state.in_enabled.load(Ordering::Acquire) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }

    fn is_enabled(&self) -> bool {
        self.state.in_enabled.load(Ordering::Acquire)
    }

    async fn set_stalled(&mut self, stalled: bool) {
        set_endpoint_stalled(
            self.regs,
            self.mutex.share(),
            self.state,
            self.info.addr.index(),
            Direction::In,
            stalled,
        );
    }

    fn is_stalled(&self) -> bool {
        is_endpoint_stalled(self.regs, self.info.addr.index(), Direction::In)
    }
}

impl<'d, M> embassy_usb_driver::Endpoint for Endpoint<'d, Out, M>
where
    M: SharedRawMutex,
{
    fn info(&self) -> EndpointInfo {
        let mut info = self.info;
        info.max_packet_size = self.max_packet_size();
        info
    }

    async fn wait_enabled(&mut self) {
        poll_fn(|cx| {
            self.state.out_waker.register(cx.waker());

            if self.state.out_enabled.load(Ordering::Acquire) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }

    fn is_enabled(&self) -> bool {
        self.state.out_enabled.load(Ordering::Acquire)
    }

    async fn set_stalled(&mut self, stalled: bool) {
        set_endpoint_stalled(
            self.regs,
            self.mutex.share(),
            self.state,
            self.info.addr.index(),
            Direction::Out,
            stalled,
        );
    }

    fn is_stalled(&self) -> bool {
        is_endpoint_stalled(self.regs, self.info.addr.index(), Direction::Out)
    }
}

impl<'d, D, M> Endpoint<'d, D, M>
where
    M: SharedRawMutex,
{
    /// The max packet size at the speed of the last bus reset.
    fn max_packet_size(&self) -> u16 {
        self.state.max_packet_size(self.info.addr.direction())
    }

    /// Returns the largest transfer, in whole max-size packets, that the core can do at once.
    fn max_transfer_len(&self) -> usize {
        let max_packet_size = usize::from(self.max_packet_size());
        if self.info.ep_type == EndpointType::Isochronous {
            // One packet per transfer, so that each packet gets its own frame parity.
            return max_packet_size;
        }
        if self.info.addr.index() == 0 {
            // The transfer size registers of EP0 are much narrower than GHWCFG3 says for the other
            // endpoints: XFRSIZ has 7 bits, so 128 bytes would program as 0, and the packet count
            // has 2 bits for IN and 1 bit for OUT. Do one packet per transfer, as other stacks do.
            return max_packet_size;
        }

        // GHWCFG3 gives the width of the transfer size counter, minus 11, and of the packet
        // counter, minus 4.
        let hwcfg3 = self.regs.hwcfg3().read();
        let max_len = (1usize << ((hwcfg3 & 0xf) + 11)) - 1;
        let max_packets = (1usize << (((hwcfg3 >> 4) & 0x7) + 4)) - 1;
        min(max_len / max_packet_size, max_packets) * max_packet_size
    }
}

impl<'d, M> Endpoint<'d, Out, M>
where
    M: SharedRawMutex,
{
    /// Waits for a packet and reads it from `out_buffer`. The endpoint is idle afterwards.
    async fn read_packet_inner(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        trace!("read start len={}", buf.len());

        poll_fn(|cx| {
            self.state.out_waker.register(cx.waker());

            if !self.state.out_enabled.load(Ordering::Acquire) {
                trace!("read ep={:?} error disabled", self.info.addr);
                return Poll::Ready(Err(EndpointError::Disabled));
            }

            let len = self.state.out_size.load(Ordering::Acquire);
            if len != EP_OUT_BUFFER_EMPTY {
                trace!("read ep={:?} done len={}", self.info.addr, len);

                if len as usize > buf.len() {
                    return Poll::Ready(Err(EndpointError::BufferOverflow));
                }

                // SAFETY: exclusive access ensured by `out_size` atomic variable
                let data = unsafe { core::slice::from_raw_parts(*self.state.out_buffer.get(), len as usize) };
                buf[..len as usize].copy_from_slice(data);

                // Release buffer
                self.state.out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);

                Poll::Ready(Ok(len as usize))
            } else {
                Poll::Pending
            }
        })
        .await
    }

    /// Prepares the idle endpoint to receive `packets` max-size packets.
    fn arm_out(&self, packets: u16) {
        let index = self.info.addr.index();
        self.mutex.lock(|| {
            self.regs.doeptsiz(index).modify(|w| {
                w.set_xfrsiz(u32::from(self.max_packet_size()) * u32::from(packets));
                w.set_pktcnt(packets);
            });

            if self.info.ep_type == EndpointType::Isochronous {
                // Isochronous endpoints must set the correct even/odd frame bit to
                // correspond with the next frame's number.
                let frame_number = self.regs.dsts().read().fnsof();
                let frame_is_odd = frame_number & 0x01 == 1;

                self.regs.doepctl(index).modify(|r| {
                    if frame_is_odd {
                        r.set_sd0pid_sevnfrm(true);
                    } else {
                        r.set_soddfrm(true);
                    }
                });
            }

            // Re-enable and clear NAK to receive more data. Newer DWC2
            // cores (e.g. nRF54LM20A) clear EPENA after each transfer
            // and NAK everything until it is set again.
            self.regs.doepctl(index).modify(|w| {
                w.set_epena(true);
                w.set_cnak(true);
            });
        });
    }

    /// Receives `buf.len()` bytes, a whole number of max-size packets, straight into `buf`. A short
    /// packet ends the transfer early. The endpoint must be idle, and is idle afterwards.
    async fn read_packets(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let max_packet_size = usize::from(self.max_packet_size());
        let xfer = OutXfer {
            buf: buf.as_mut_ptr(),
            cap: buf.len(),
            len: 0,
            max_packet_size,
            ended: false,
            done: false,
        };
        // SAFETY: `State::mutex` is held.
        self.mutex.lock(|| unsafe { *self.state.out_xfer.get() = Some(xfer) });
        // If this future is dropped, stop the transfer before `buf` is released.
        let _guard = OutXferGuard(&*self);
        self.arm_out((buf.len() / max_packet_size) as u16);

        poll_fn(|cx| {
            self.state.out_waker.register(cx.waker());

            let finished = self.mutex.lock(|| {
                // SAFETY: `State::mutex` is held.
                let xfer = unsafe { &mut *self.state.out_xfer.get() };
                xfer.take_if(|xfer| xfer.done).map(|xfer| xfer.len)
            });

            if let Some(len) = finished {
                Poll::Ready(Ok(len))
            } else if !self.state.out_enabled.load(Ordering::Acquire) {
                Poll::Ready(Err(EndpointError::Disabled))
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

/// Stops an unfinished [`OutXfer`] when dropped, so that the interrupt handler no longer writes
/// to its buffer.
struct OutXferGuard<'a, 'd, M: SharedRawMutex>(&'a Endpoint<'d, Out, M>);

impl<M: SharedRawMutex> Drop for OutXferGuard<'_, '_, M> {
    fn drop(&mut self) {
        let ep = self.0;
        // SAFETY: `State::mutex` is held.
        let unfinished = ep.mutex.lock(|| unsafe { (*ep.state.out_xfer.get()).is_some() });
        if !unfinished {
            return;
        }

        let index = ep.info.addr.index();
        if ep.regs.doepctl(index).read().epena() {
            abort_out_endpoint(ep.regs, index);
        }
        // SAFETY: `State::mutex` is held.
        ep.mutex.lock(|| unsafe { *ep.state.out_xfer.get() = None });

        // The data of the transfer is lost. Wait for the next packet, like `read_packet` does.
        if ep.state.out_enabled.load(Ordering::Acquire) {
            ep.arm_out(1);
        }
    }
}

impl<'d, M> embassy_usb_driver::EndpointOut for Endpoint<'d, Out, M>
where
    M: SharedRawMutex,
{
    async fn read_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let max_packet_size = usize::from(self.max_packet_size());

        // The endpoint is already armed for one packet, by `read_transfer` or when it was enabled.
        let mut n = self.read_packet_inner(buf).await?;

        if self.info.ep_type == EndpointType::Isochronous {
            // One packet per service interval, never merged with the next one.
            self.arm_out(1);
            return Ok(n);
        }

        let mut ended = n < max_packet_size;

        // Receive the whole packets that fit in the rest of `buf` as multi-packet transfers.
        while !ended && buf.len() - n >= max_packet_size {
            let len = min(buf.len() - n, self.max_transfer_len()) / max_packet_size * max_packet_size;
            let received = self.read_packets(&mut buf[n..][..len]).await?;
            ended = received < len;
            n += received;
        }
        self.arm_out(1);

        // Less than a max-size packet of space is left.
        if !ended && n < buf.len() {
            n += self.read_packet_inner(&mut buf[n..]).await?;
            self.arm_out(1);
        }
        Ok(n)
    }
}

impl<'d, M> Endpoint<'d, In, M>
where
    M: SharedRawMutex,
{
    /// Waits for the previous transfer to complete.
    async fn wait_in_idle(&mut self) -> Result<(), EndpointDisabledError> {
        let index = self.info.addr.index();
        poll_fn(|cx| {
            self.state.in_waker.register(cx.waker());

            if !self.state.in_enabled.load(Ordering::Acquire) {
                trace!("write ep={:?} wait for prev: error disabled", self.info.addr);
                return Poll::Ready(Err(EndpointDisabledError));
            }

            let diepctl = self.regs.diepctl(index).read();
            let dtxfsts = self.regs.dtxfsts(index).read();
            trace!(
                "write ep={:?}: diepctl {:08x} ftxfsts {:08x}",
                self.info.addr, diepctl.0, dtxfsts.0
            );
            if !diepctl.epena() {
                trace!("write ep={:?} wait for prev: ready", self.info.addr);
                Poll::Ready(Ok(()))
            } else {
                trace!("write ep={:?} wait for prev: pending", self.info.addr);
                Poll::Pending
            }
        })
        .await
    }

    /// Waits for space for `len` bytes in the transmit FIFO.
    async fn wait_fifo_space(&mut self, len: usize) -> Result<(), EndpointDisabledError> {
        let index = self.info.addr.index();
        poll_fn(|cx| {
            self.state.in_waker.register(cx.waker());

            if !self.state.in_enabled.load(Ordering::Acquire) {
                return Poll::Ready(Err(EndpointDisabledError));
            }

            let size_words = (len + 3) / 4;

            let fifo_space = self.regs.dtxfsts(index).read().ineptfsav() as usize;
            if size_words > fifo_space {
                // Not enough space in fifo, enable tx fifo empty interrupt
                self.mutex.lock(|| {
                    self.regs.diepempmsk().modify(|w| {
                        w.set_ineptxfem(w.ineptxfem() | (1 << index));
                    });
                });

                trace!("tx fifo for ep={} full, waiting for txfe", index);

                Poll::Pending
            } else {
                trace!("write ep={:?} wait for fifo: ready", self.info.addr);
                Poll::Ready(Ok(()))
            }
        })
        .await
    }

    /// Sets up a transfer of `len` bytes and enables the endpoint.
    ///
    /// Call with [`State::mutex`] held.
    fn start_in_transfer(&self, len: usize) {
        let index = self.info.addr.index();
        let packets = len.div_ceil(usize::from(self.max_packet_size())).max(1);
        self.regs.dieptsiz(index).write(|w| {
            w.set_mcnt(1);
            w.set_pktcnt(packets as u16);
            w.set_xfrsiz(len as _);
        });

        // Enable endpoint
        self.regs.diepctl(index).modify(|w| {
            w.set_cnak(true);
            w.set_epena(true);
        });
    }

    /// Sends one isochronous IN packet at the host's next poll.
    ///
    /// The core sends an isochronous packet only in a frame of the parity that the even/odd frame
    /// bit names, and the host polls an endpoint with an interval above one frame in one frame of
    /// each interval. Once a packet has been collected, that frame is known, and the next packet is
    /// armed for the next poll. Until then, the packet is armed for the next frame, and
    /// [`on_interrupt`] moves it on to each next frame it is not collected in, for one interval.
    /// A packet the host did not collect in any of these frames is dropped.
    ///
    /// Returns when the host collected the packet, or when it was dropped.
    async fn write_iso_packet(&mut self, packet: &[u8]) -> Result<(), EndpointDisabledError> {
        let index = self.info.addr.index();
        let high_speed = self.regs.dsts().read().enumspd() == vals::Dspd::HIGH_SPEED;
        let mask = frame_mask(high_speed);
        let interval = if high_speed {
            self.info.interval.microframes()
        } else {
            self.info.interval.frames()
        }
        .clamp(1, u32::from(mask / 2) + 1) as u16;

        let mut searched = false;
        loop {
            self.wait_in_idle().await?;
            if !packet.is_empty() {
                self.wait_fifo_space(packet.len()).await?;
            }

            // ERRATA: see `write_packet_inner`.
            let armed = self.mutex.lock(|| {
                let now = self.regs.dsts().read().fnsof();
                let poll = self.state.iso_in_poll_frame.load(Ordering::Relaxed);
                let (frame, rearms) = if poll != NO_FRAME {
                    let polls = (now.wrapping_sub(poll) & mask) / interval + 1;
                    (poll.wrapping_add(polls * interval) & mask, 0)
                } else if !searched {
                    // `rearms` counts the frames after this one, so the tries cover one interval.
                    searched = true;
                    (now.wrapping_add(1) & mask, interval - 1)
                } else {
                    trace!("write_iso ep={:?}: not collected, dropped", self.info.addr);
                    return false;
                };

                self.state.iso_in_missed.store(false, Ordering::Relaxed);
                self.state.iso_in_rearms.store(rearms, Ordering::Relaxed);
                self.state.iso_in_len.store(packet.len() as u16, Ordering::Relaxed);
                self.state.iso_in_deadline.store(frame, Ordering::Release);
                self.start_in_transfer(packet.len());
                set_in_frame_parity(self.regs, index, frame);
                self.write_fifo(packet);
                true
            });
            if !armed {
                return Ok(());
            }

            // Wait until the host collects it, or the interrupt discards it.
            self.wait_in_idle().await?;
            // See the IISOIXFR handler in `on_interrupt`: with the mutex held, a disabled endpoint
            // without this flag was collected.
            if !self.mutex.lock(|| self.state.iso_in_missed.load(Ordering::Acquire)) {
                let frame = self.state.iso_in_deadline.load(Ordering::Acquire);
                let poll = if searched {
                    // XFRC runs in the poll frame or the next frame. A late IISOIXFR leaves the packet
                    // armed for a later frame of the poll frame's parity.
                    let done = self.state.in_done_frame.load(Ordering::Acquire);
                    if done & 1 == frame & 1 {
                        done
                    } else {
                        done.wrapping_sub(1) & mask
                    }
                } else {
                    frame
                };
                self.state.iso_in_poll_frame.store(poll, Ordering::Relaxed);
                return Ok(());
            }

            // The host did not poll where expected: find its frame again.
            self.state.iso_in_poll_frame.store(NO_FRAME, Ordering::Relaxed);
        }
    }

    /// Writes one packet to the transmit FIFO.
    ///
    /// Call with [`State::mutex`] held.
    fn write_fifo(&self, packet: &[u8]) {
        let fifo = self.regs.fifo(self.info.addr.index());
        // The new loop checks at least 16 bytes and starts at an address that's a multiple of 4,
        // if yes then reads 16 bytes at one time, it splits in 4 variable to be called in the loop
        // else its send the packet normally.
        let packet = {
            let blocks = packet.len() / 16;
            if blocks > 0 && (packet.as_ptr() as usize).is_multiple_of(4) {
                let (head, tail) = packet.split_at(blocks * 16);
                // SAFETY: checks at least 16 bytes and starts at an address that's a multiple of 4
                let words: &[[u32; 4]] = unsafe { core::slice::from_raw_parts(head.as_ptr().cast(), blocks) };
                for w in words {
                    let [a, b, c, d] = *w;
                    fifo.write_value(regs::Fifo(a));
                    fifo.write_value(regs::Fifo(b));
                    fifo.write_value(regs::Fifo(c));
                    fifo.write_value(regs::Fifo(d));
                }
                tail
            } else {
                packet
            }
        };
        let mut chunks = packet.chunks_exact(4);
        for chunk in &mut chunks {
            let val = u32::from_ne_bytes(chunk.try_into().unwrap());
            fifo.write_value(regs::Fifo(val));
        }
        // Write any last chunk
        let rem = chunks.remainder();
        if !rem.is_empty() {
            let mut tmp = [0u8; 4];
            tmp[0..rem.len()].copy_from_slice(rem);
            let tmp = u32::from_ne_bytes(tmp);
            fifo.write_value(regs::Fifo(tmp));
        }
    }
}

/// Aborts an IN transfer that `write_transfer` programmed but did not finish copying into the
/// transmit FIFO.
///
/// The core sends only the bytes that are in the FIFO, and it leaves EPENA set until every
/// programmed packet has been written. Dropping the future between those writes would otherwise
/// leave EPENA set, and the next write would wait in `wait_in_idle` until a bus reset.
struct InXferGuard<'d> {
    regs: Otg,
    index: usize,
    in_waker: &'d AtomicWaker,
    /// Cleared once every packet of the programmed transfer is in the FIFO.
    active: bool,
}

impl Drop for InXferGuard<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }

        let tx_fifo = self.regs.diepctl(self.index).read().txfnum();
        if self.regs.diepctl(self.index).read().epena() {
            abort_in_endpoint(self.regs, self.index);
        }
        // The FIFO still holds the part of the transfer that was copied before the cancel.
        flush_tx_fifo(self.regs, tx_fifo);
        self.in_waker.wake();
    }
}

impl<'d, M> embassy_usb_driver::EndpointIn for Endpoint<'d, In, M>
where
    M: SharedRawMutex,
{
    async fn write_transfer(&mut self, buf: &[u8], needs_zlp: bool) -> Result<(), EndpointError> {
        if self.info.ep_type == EndpointType::Isochronous {
            // One packet per service interval, which `buf` must fit in. `needs_zlp` doesn't apply.
            if buf.len() > usize::from(self.max_packet_size()) {
                return Err(EndpointError::BufferOverflow);
            }
            return Ok(self.write_iso_packet(buf).await?);
        }

        Ok(self.write_non_iso_transfer(buf, needs_zlp).await?)
    }
}

impl<'d, M> Endpoint<'d, In, M>
where
    M: SharedRawMutex,
{
    /// [`write_transfer`](embassy_usb_driver::EndpointIn::write_transfer) for control, bulk and
    /// interrupt endpoints, which can't overflow.
    async fn write_non_iso_transfer(&mut self, buf: &[u8], needs_zlp: bool) -> Result<(), EndpointDisabledError> {
        if buf.is_empty() {
            return self.write_packet_inner(&[]).await;
        }

        let max_packet_size = usize::from(self.max_packet_size());

        // The core sends each packet as soon as it is in the FIFO, so the next packets are written
        // while earlier ones go out.
        for transfer in buf.chunks(self.max_transfer_len()) {
            trace!("write_transfer ep={:?} len={}", self.info.addr, transfer.len());
            self.wait_in_idle().await?;
            self.mutex.lock(|| self.start_in_transfer(transfer.len()));

            // `start_in_transfer` enables the endpoint for every packet of `transfer`. If this
            // future is dropped before those packets are in the FIFO, stop the endpoint.
            let mut guard = InXferGuard {
                regs: self.regs,
                index: self.info.addr.index(),
                in_waker: &self.state.in_waker,
                active: true,
            };
            for packet in transfer.chunks(max_packet_size) {
                self.wait_fifo_space(packet.len()).await?;
                // ERRATA: see `write_packet_inner`.
                self.mutex.lock(|| {
                    if !self.regs.diepctl(self.info.addr.index()).read().epena() {
                        return Err(EndpointDisabledError);
                    }
                    self.write_fifo(packet);
                    Ok(())
                })?;
            }
            // The core finishes sending what is now in the FIFO and clears EPENA on its own.
            guard.active = false;
        }

        if needs_zlp && buf.len().is_multiple_of(max_packet_size) {
            self.write_packet_inner(&[]).await?;
        }
        Ok(())
    }
}

impl<'d, M> Endpoint<'d, In, M>
where
    M: SharedRawMutex,
{
    async fn write_packet_inner(&mut self, buf: &[u8]) -> Result<(), EndpointDisabledError> {
        trace!("write_packet ep={:?} data={:?}", self.info.addr, Bytes(buf));

        self.wait_in_idle().await?;
        if buf.len() > 0 {
            self.wait_fifo_space(buf.len()).await?;
        }

        // ERRATA: Transmit data FIFO is corrupted when a write sequence to the FIFO is interrupted with
        // accesses to certain OTG_FS registers.
        //
        // Prevent the interrupt (which might poke FIFOs) from executing while copying data to FIFOs.
        self.mutex.lock(|| {
            self.start_in_transfer(buf.len());
            self.write_fifo(buf);
        });

        trace!("write_packet done ep={:?}", self.info.addr);

        Ok(())
    }
}

/// The control pipe, which `Bus` drives with its `control_*` methods.
struct ControlPipe<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    max_packet_size: u16,
    regs: Otg,
    setup_state: &'d ControlPipeSetupState,
    ep_in: Endpoint<'d, In, M>,
    ep_out: Endpoint<'d, Out, M>,
    mutex: M,
    /// Whether VBUS removal is reported as `Event::PowerRemoved`.
    power_events: bool,
}

impl<'d, M> ControlPipe<'d, M>
where
    M: SharedRawMutex,
{
    fn max_packet_size(&self) -> usize {
        usize::from(self.max_packet_size)
    }

    /// Takes a pending SETUP packet, and arms EP0 OUT for its transfer.
    fn poll_setup(&mut self, cx: &mut Context<'_>) -> Poll<[u8; 8]> {
        self.ep_out.state.out_waker.register(cx.waker());

        if !self.setup_state.setup_ready.load(Ordering::Acquire) {
            trace!("SETUP waiting");
            return Poll::Pending;
        }

        // Take the SETUP and arm EP0 OUT for its transfer in one critical section, so that the
        // interrupt handler cannot read a newer SETUP from the RX FIFO in between.
        let data = self.mutex.lock(|| {
            // An entry that the interrupt handler did not read yet can be a newer SETUP.
            if self.regs.gintsts().read().rxflvl() {
                return None;
            }

            let mut data = [0; 8];
            data[0..4].copy_from_slice(&self.setup_state.setup_data[0].load(Ordering::Relaxed).to_ne_bytes());
            data[4..8].copy_from_slice(&self.setup_state.setup_data[1].load(Ordering::Relaxed).to_ne_bytes());
            self.setup_state.setup_ready.store(false, Ordering::Release);
            self.setup_state.setup_pending.store(false, Ordering::Release);

            // Discard a packet that an aborted stage of the previous transfer did not read.
            self.ep_out.state.out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);

            // Discard the data of an IN stage that the host abandoned. The core only clears EPENA
            // once the host collects it, so the next IN stage would wait for it forever.
            let in_index = self.ep_in.info.addr.index();
            if self.regs.diepctl(in_index).read().epena() {
                abort_in_endpoint(self.regs, in_index);
                flush_tx_fifo(self.regs, self.regs.diepctl(in_index).read().txfnum());
            }

            // Clear NAK to indicate we are ready to receive more data. This is the only place
            // that arms EP0 OUT for the first packet of a transfer: the status stage does
            // not arm it again.
            let index = self.ep_out.info.addr.index();
            self.regs.doeptsiz(index).modify(|w| {
                w.set_rxdpid_stupcnt(3);
                w.set_pktcnt(1);
                w.set_xfrsiz(u32::from(self.max_packet_size));
            });
            self.regs.doepctl(index).modify(|w| {
                w.set_epena(true);
                w.set_cnak(true);
            });

            Some(data)
        });

        match data {
            Some(data) => {
                trace!("SETUP received: {:?}", Bytes(&data));
                Poll::Ready(data)
            }
            None => {
                // The interrupt handler empties the RX FIFO. Then try again.
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        }
    }

    async fn data_out_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        trace!("control: data_out_transfer len={}", buf.len());
        let (regs, mutex, setup_state, ep0_out, power_events) = (
            self.regs,
            self.mutex.share(),
            self.setup_state,
            self.ep_out.state,
            self.power_events,
        );
        let len = abort_on_new_setup_or_reset(
            regs,
            mutex,
            setup_state,
            ep0_out,
            power_events,
            self.ep_out.read_transfer(buf),
        )
        .await?;
        trace!("control: data_out_transfer read: {:?}", Bytes(&buf[..len]));
        Ok(len)
    }

    async fn data_in_transfer(&mut self, data: &[u8], needs_zlp: bool) -> Result<(), EndpointDisabledError> {
        trace!("control: data_in_transfer len={} zlp={}", data.len(), needs_zlp);
        let (regs, mutex, setup_state, ep0_out, power_events) = (
            self.regs,
            self.mutex.share(),
            self.setup_state,
            self.ep_out.state,
            self.power_events,
        );
        abort_on_new_setup_or_reset(
            regs,
            mutex.share(),
            setup_state,
            ep0_out,
            power_events,
            self.ep_in.write_non_iso_transfer(data, needs_zlp),
        )
        .await?;

        // Wait for the status ZLP from the host. Check whether it already arrived before
        // checking `setup_pending`: at High Speed the host can send the status ZLP and the next
        // SETUP back-to-back before this task is polled again. Do not arm EP0 OUT again after the
        // status packet: the next SETUP can already be on its way, and clearing NAK before its
        // STUP corrupts the RX FIFO.
        trace!("control: data_in waiting for status");
        poll_fn(|cx| {
            ep0_out.out_waker.register(cx.waker());

            let len = ep0_out.out_size.load(Ordering::Acquire);
            if len != EP_OUT_BUFFER_EMPTY {
                ep0_out.out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
                return if len == 0 {
                    trace!("control: complete");
                    Poll::Ready(Ok(()))
                } else {
                    Poll::Ready(Err(EndpointDisabledError))
                };
            }

            if !ep0_out.out_enabled.load(Ordering::Acquire)
                || control_stage_aborted(regs, &mutex, setup_state, power_events)
            {
                return Poll::Ready(Err(EndpointDisabledError));
            }

            Poll::Pending
        })
        .await
    }

    async fn accept(&mut self) {
        trace!("control: accept");

        let (regs, mutex, setup_state, ep0_out, power_events) = (
            self.regs,
            self.mutex.share(),
            self.setup_state,
            self.ep_out.state,
            self.power_events,
        );
        abort_on_new_setup_or_reset(
            regs,
            mutex,
            setup_state,
            ep0_out,
            power_events,
            self.ep_in.write_non_iso_transfer(&[], false),
        )
        .await
        .ok();

        trace!("control: accept OK");
    }

    async fn reject(&mut self) {
        trace!("control: reject");

        // EP0 should not be controlled by `Bus` so this RMW does not need a critical section
        self.regs.diepctl(self.ep_in.info.addr.index()).modify(|w| {
            w.set_stall(true);
        });
        self.regs.doepctl(self.ep_out.info.addr.index()).modify(|w| {
            w.set_stall(true);
        });
    }

    async fn accept_set_address(&mut self, addr: u8) {
        trace!("setting addr: {}", addr);
        self.mutex.lock(|| {
            self.regs.dcfg().modify(|w| {
                w.set_dad(addr);
            });
        });

        // synopsys driver requires accept to be sent after changing address
        self.accept().await
    }
}

/// Returns `true` if a control stage was aborted by a new SETUP or a bus event, and keeps
/// `USBRST` unmasked so a reset after a suspend still wakes the control stage.
fn control_stage_aborted<M: SharedRawMutex>(
    regs: Otg,
    mutex: &M,
    setup_state: &ControlPipeSetupState,
    power_events: bool,
) -> bool {
    // Leave all of them set: Bus::poll consumes the SETUP and clears USBRST, USBSUSP and the
    // session end. A SETUP aborts the stage from the moment its data is read, before STUP, so
    // that the stage does not arm EP0 OUT in between.
    let ints = regs.gintsts().read();
    if setup_state.setup_pending.load(Ordering::Acquire)
        || ints.usbrst()
        || ints.usbsusp()
        || (power_events && ints.otgint() && regs.gotgint().read().sedet())
    {
        trace!("control: received another SETUP or a bus event, aborting");
        return true;
    }

    // A bus event masks USBRST until Bus::poll runs, so a reset after a suspend would raise
    // no interrupt.
    if !regs.gintmsk().read().usbrst() {
        mutex.lock(|| regs.gintmsk().modify(|w| w.set_usbrst(true)));
    }

    false
}

/// Runs a control transfer stage until it completes or it can no longer complete: the host
/// abandoned it with a new SETUP, or the bus was reset or suspended, or VBUS was removed
/// (`power_events`). EP0's EPENA and enabled flags survive a reset, so without this a stage can
/// wait forever, and the event is never handled: embassy-usb doesn't poll the bus during a control
/// transfer. Returns `EndpointDisabledError` when the transfer was abandoned.
async fn abort_on_new_setup_or_reset<T, E: From<EndpointDisabledError>, M: SharedRawMutex>(
    regs: Otg,
    mutex: M,
    setup_state: &ControlPipeSetupState,
    ep0_out: &EpState,
    power_events: bool,
    stage: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let mut stage = pin!(stage);
    poll_fn(|cx| {
        // The interrupt wakes this waker on a SETUP and on any bus event.
        ep0_out.out_waker.register(cx.waker());
        // Check before polling the stage, so that it does not start a transfer after a reset.
        if control_stage_aborted(regs, &mutex, setup_state, power_events) {
            return Poll::Ready(Err(EndpointDisabledError.into()));
        }

        stage.as_mut().poll(cx)
    })
    .await
}

/// Translates HAL [EndpointType] into PAC [vals::Eptyp]
fn to_eptyp(ep_type: EndpointType) -> vals::Eptyp {
    match ep_type {
        EndpointType::Control => vals::Eptyp::CONTROL,
        EndpointType::Isochronous => vals::Eptyp::ISOCHRONOUS,
        EndpointType::Bulk => vals::Eptyp::BULK,
        EndpointType::Interrupt => vals::Eptyp::INTERRUPT,
    }
}

/// Calculates MPSIZ value for EP0, which uses special values.
fn ep0_mpsiz(max_packet_size: u16) -> u16 {
    match max_packet_size {
        8 => 0b11,
        16 => 0b10,
        32 => 0b01,
        64 => 0b00,
        other => panic!("Unsupported EP0 size: {}", other),
    }
}

/// Hardware-dependent USB IP configuration.
pub struct OtgInstance<'d, M = CriticalSectionRawMutex>
where
    M: SharedRawMutex,
{
    /// The USB peripheral.
    pub regs: Otg,
    /// Shared driver/interrupt state from [`State::as_state`].
    pub state: State<'d, M>,
    /// FIFO depth in words.
    pub fifo_depth_words: u16,
    /// The PHY type.
    pub phy_type: PhyType,
    /// Extra RX FIFO words needed by some implementations.
    pub extra_rx_fifo_words: u16,
    /// Number of TX FIFOs.
    ///
    /// This value can be less than [`State::endpoint_count`].
    /// If there is no free TX FIFO, allocation of an IN endpoint fails.
    pub tx_fifo_count: u8,
    /// Gate HCLK while the bus is suspended. Only for high-speed cores that can detect a resume or
    /// a reset with HCLK gated.
    pub hclk_gating: bool,
    /// Function to calculate TRDT value based on some internal clock speed.
    pub calculate_trdt_fn: fn(speed: vals::Dspd) -> u8,
}

impl<'d, M> Clone for OtgInstance<'d, M>
where
    M: SharedRawMutex,
{
    fn clone(&self) -> Self {
        Self {
            regs: self.regs,
            state: self.state.clone(),
            fifo_depth_words: self.fifo_depth_words,
            phy_type: self.phy_type,
            extra_rx_fifo_words: self.extra_rx_fifo_words,
            tx_fifo_count: self.tx_fifo_count,
            hclk_gating: self.hclk_gating,
            calculate_trdt_fn: self.calculate_trdt_fn,
        }
    }
}

#[cfg(test)]
mod tests {
    use embassy_usb_driver::Driver as _;

    use super::*;

    fn instance<'d>(state: State<'d>) -> OtgInstance<'d> {
        OtgInstance {
            regs: unsafe { Otg::from_ptr(core::ptr::null_mut()) },
            state,
            fifo_depth_words: 320,
            phy_type: PhyType::InternalFullSpeed,
            extra_rx_fifo_words: 30,
            tx_fifo_count: 4,
            hclk_gating: false,
            calculate_trdt_fn: |_| 0,
        }
    }

    #[test]
    fn control_endpoint_transfers_one_packet_at_a_time() {
        // The registers of EP0 are too narrow for more, see `max_transfer_len`. The test registers
        // are a null pointer, so this also checks that it does not read them.
        for max_packet_size in [8u16, 16, 32, 64] {
            let storage = StateStorage::<4>::new(CriticalSectionRawMutex::new());
            let mut buf = [0; 256];
            let mut driver = Driver::new(&mut buf, instance(storage.as_state()), Config::default());
            let ep_out = driver
                .alloc_endpoint::<Out>(
                    EndpointType::Control,
                    None,
                    max_packet_size,
                    max_packet_size,
                    EndpointInterval::NONE,
                )
                .unwrap();
            let ep_in = driver
                .alloc_endpoint::<In>(
                    EndpointType::Control,
                    None,
                    max_packet_size,
                    max_packet_size,
                    EndpointInterval::NONE,
                )
                .unwrap();
            assert_eq!(ep_in.info.addr.index(), 0);
            assert_eq!(ep_in.max_transfer_len(), usize::from(max_packet_size));
            assert_eq!(ep_out.max_transfer_len(), usize::from(max_packet_size));
        }
    }

    #[test]
    fn rx_fifo_is_shared_by_the_out_endpoints() {
        let alloc_all = |phy_type| {
            let storage = StateStorage::<4>::new(CriticalSectionRawMutex::new());
            let state = storage.as_state();
            let mut buf = [0; 512];
            let mut driver = Driver::new(
                &mut buf,
                OtgInstance {
                    fifo_depth_words: 200,
                    phy_type,
                    ..instance(state.clone())
                },
                Config::default(),
            );
            for (ep_type, mps) in [
                (EndpointType::Bulk, 64),
                (EndpointType::Interrupt, 64),
                (EndpointType::Isochronous, 192),
            ] {
                let config = EndpointConfig::new(None, ep_type, mps, EndpointInterval::from_ms(1));
                driver.alloc_endpoint_out(&config).unwrap();
                driver.alloc_endpoint_in(&config).unwrap();
            }
            driver
                .alloc_endpoint::<Out>(EndpointType::Control, None, 64, 64, EndpointInterval::NONE)
                .unwrap();
            driver
                .alloc_endpoint::<In>(EndpointType::Control, None, 64, 64, EndpointInterval::NONE)
                .unwrap();
            state.rx_fifo_packet_words(phy_type.high_speed(), None)
        };

        // The isochronous packet and the interrupt packet, back to back, with their status words,
        // and two words for each of the four OUT endpoints.
        assert_eq!(alloc_all(PhyType::InternalFullSpeed), (48 + 1) + (16 + 1) + 2 * 4);
        assert_eq!(alloc_all(PhyType::InternalHighSpeed), (48 + 1) + (16 + 1) + 2 * 4);

        let storage = StateStorage::<4>::new(CriticalSectionRawMutex::new());
        let state = storage.as_state();
        // A bulk packet counts twice.
        assert_eq!(
            state.rx_fifo_packet_words(false, Some((EndpointType::Bulk, 16))),
            2 * (16 + 1) + 2
        );
        // Only the largest control packet.
        assert_eq!(
            state.rx_fifo_packet_words(false, Some((EndpointType::Control, 16))),
            16 + 1 + 2
        );

        let mut buf = [0; 512];
        let mut driver = Driver::new(&mut buf, instance(state.clone()), Config::default());
        for _ in 0..3 {
            let config = EndpointConfig::new(None, EndpointType::Isochronous, 64, EndpointInterval::from_ms(1));
            driver.alloc_endpoint_out(&config).unwrap();
        }
        // At high speed, a packet of every periodic endpoint.
        assert_eq!(state.rx_fifo_packet_words(false, None), 2 * (16 + 1) + 2 * 3);
        assert_eq!(state.rx_fifo_packet_words(true, None), 3 * (16 + 1) + 2 * 3);
    }

    #[test]
    fn rebuilt_driver_starts_from_clean_state() {
        let storage = StateStorage::<4>::new(CriticalSectionRawMutex::new());
        let state = storage.as_state();

        let mut buf = [0; 256];
        let mut driver = Driver::new(&mut buf, instance(state.clone()), Config::default());
        driver
            .alloc_endpoint_out(&EndpointConfig::new(
                None,
                EndpointType::Bulk,
                64,
                EndpointInterval::NONE,
            ))
            .unwrap();
        driver
            .alloc_endpoint_in(&EndpointConfig::new(
                None,
                EndpointType::Bulk,
                64,
                EndpointInterval::NONE,
            ))
            .unwrap();
        let _ = driver.start(64);
        state.ep_states[0].in_enabled.store(true, Ordering::Release);
        state.ep_states[1].out_enabled.store(true, Ordering::Release);
        state.cp_state.setup_ready.store(true, Ordering::Release);
        state.cp_state.setup_pending.store(true, Ordering::Release);

        let mut buf = [0; 256];
        let mut driver = Driver::new(&mut buf, instance(state.clone()), Config::default());
        let ep = driver
            .alloc_endpoint_out(&EndpointConfig::new(
                None,
                EndpointType::Bulk,
                64,
                EndpointInterval::NONE,
            ))
            .unwrap();
        assert_eq!(ep.info.addr.index(), 1);
        assert!(!state.ep_states[0].in_enabled.load(Ordering::Acquire));
        assert!(!state.ep_states[1].out_enabled.load(Ordering::Acquire));
        assert!(!state.cp_state.setup_ready.load(Ordering::Acquire));
        assert!(!state.cp_state.setup_pending.load(Ordering::Acquire));
        let _ = driver.start(64);
    }
}
