#![macro_use]

#[cfg(usb_v4)]
mod usb_host;

use core::future::poll_fn;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use core::task::{Context, Poll};

use embassy_hal_internal::PeripheralType;
use embassy_sync::waitqueue::AtomicWaker;
use embassy_usb_driver as driver;
use embassy_usb_driver::{
    Direction, EndpointAddress, EndpointAllocError, EndpointConfig, EndpointDisabledError, EndpointError, EndpointInfo,
    EndpointInterval, EndpointType, Event, Speed, Unsupported,
};
#[cfg(usb_v4)]
pub use usb_host::*;

use crate::exti::ExtiInput;
use crate::mode::Async;
use crate::pac::USBRAM;
use crate::pac::usb::regs;
use crate::pac::usb::vals::{EpType, Stat};
use crate::rcc::{MaybeWakeGuard, PowerMode, RccPeripheral};
use crate::wait::wait_for_us;
use crate::{Peri, interrupt};

/// Interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let regs = T::regs();
        //let x = regs.istr().read().0;
        //trace!("USB IRQ: {:08x}", x);

        let istr = regs.istr().read();

        if istr.susp() {
            //trace!("USB IRQ: susp");
            IRQ_SUSPEND.store(true, Ordering::Relaxed);
            // Suspend procedure of the reference manual: FSUSP first, LP_MODE in a later step. LP_MODE
            // set before the suspend state is effective raises a wake-up at once, which ends the
            // suspend. The state is effective up to two full-speed bit times after the FSUSP write, and
            // only some chips (e.g. STM32G4, unlike STM32L4) stretch the register access by that time.
            regs.cntr().modify(|w| w.set_fsusp(true));
            crate::wait::block_for_us(1);
            regs.cntr().modify(|w| w.set_lpmode(true));

            // Write 0 to clear.
            let mut clear = regs::Istr(!0);
            clear.set_susp(false);
            regs.istr().write_value(clear);

            // Wake main thread.
            BUS_WAKER.wake();
        }

        if istr.wkup() {
            //trace!("USB IRQ: wkup");
            IRQ_RESUME.store(true, Ordering::Relaxed);
            // A suspend that this resume ends is over. Left set, it is reported after the resume, and
            // control_aborted() takes it for a suspend in the middle of a control transfer.
            IRQ_SUSPEND.store(false, Ordering::Relaxed);
            regs.cntr().modify(|w| {
                w.set_fsusp(false);
                w.set_lpmode(false);
            });

            // Write 0 to clear.
            let mut clear = regs::Istr(!0);
            clear.set_wkup(false);
            regs.istr().write_value(clear);

            // Wake main thread.
            BUS_WAKER.wake();
        }

        if istr.reset() {
            //trace!("USB IRQ: reset");
            IRQ_RESET.store(true, Ordering::Relaxed);

            // Write 0 to clear.
            let mut clear = regs::Istr(!0);
            clear.set_reset(false);
            regs.istr().write_value(clear);

            // Wake main thread.
            BUS_WAKER.wake();
        }

        if istr.ctr() {
            let index = istr.ep_id() as usize;

            let epr = regs.epr(index).read();
            // Clear the CTR flags first, so a transaction that completes during the handling sets
            // them again.
            let mut w = invariant(epr);
            w.set_ctr_rx(!epr.ctr_rx());
            w.set_ctr_tx(!epr.ctr_tx());
            regs.epr(index).write_value(w);

            if is_double_buffered(epr) {
                let dir = if epr.ctr_tx() { Direction::In } else { Direction::Out };
                critical_section::with(|_| swap_buffers::<T>(index, dir));
            }
            if epr.ep_type() == EpType::Iso {
                // Isochronous endpoints use both packet buffers: the peripheral uses buffer DTOG,
                // and switches to the other one after each transaction. So the buffer of the
                // transaction that just completed is buffer !DTOG.
                if epr.ctr_tx() {
                    let sent = (!epr.dtog_tx()) as usize;
                    // Empty it, so if the host polls again before the next packet is written, it gets
                    // a zero-length packet, not this one again.
                    btable::clear_in_len(index, sent);
                    ISO_IN_ARMED[index][sent].store(false, Ordering::Release);
                }
                if epr.ctr_rx() {
                    let received = (!epr.dtog_rx()) as u8;
                    ISO_OUT_READY[index].store(1 + received, Ordering::Release);
                }
            }
            if epr.ctr_rx() {
                if index == 0 && epr.setup() {
                    EP0_SETUP.store(true, Ordering::Relaxed);
                }
                //trace!("EP {} RX, setup={}", index, epr.setup());
                EP_OUT_WAKERS[index].wake();
            }
            if epr.ctr_tx() {
                //trace!("EP {} TX", index);
                EP_IN_WAKERS[index].wake();
            }
        }
    }
}

const EP_COUNT: usize = 8;

#[cfg(usbram_16x1_512)]
const USBRAM_SIZE: usize = 512;
#[cfg(any(usbram_16x2_1024, usbram_32_1024))]
const USBRAM_SIZE: usize = 1024;
#[cfg(usbram_32_2048)]
const USBRAM_SIZE: usize = 2048;

#[cfg(not(any(usbram_32_2048, usbram_32_1024)))]
const USBRAM_ALIGN: usize = 2;
#[cfg(any(usbram_32_2048, usbram_32_1024))]
const USBRAM_ALIGN: usize = 4;

static BUS_WAKER: AtomicWaker = AtomicWaker::new();
static EP0_SETUP: AtomicBool = AtomicBool::new(false);

/// Double-buffered bulk endpoints: whether the packet buffer that software owns (SW_BUF) holds a
/// packet. For IN, one written and not handed to the peripheral yet; for OUT, one received and not
/// read yet. Only accessed in a critical section.
static SW_BUF_FULL: [AtomicBool; EP_COUNT] = [const { AtomicBool::new(false) }; EP_COUNT];

/// Isochronous IN endpoints: the packet buffers that hold a packet the host hasn't collected yet.
static ISO_IN_ARMED: [[AtomicBool; 2]; EP_COUNT] = [const { [const { AtomicBool::new(false) }; 2] }; EP_COUNT];
/// Isochronous OUT endpoints: 1 + the packet buffer that holds the last packet received and not
/// read yet, or 0 if there's none.
static ISO_OUT_READY: [AtomicU8; EP_COUNT] = [const { AtomicU8::new(0) }; EP_COUNT];
static EP_IN_WAKERS: [AtomicWaker; EP_COUNT] = [const { AtomicWaker::new() }; EP_COUNT];
static EP_OUT_WAKERS: [AtomicWaker; EP_COUNT] = [const { AtomicWaker::new() }; EP_COUNT];
static IRQ_RESET: AtomicBool = AtomicBool::new(false);
static IRQ_SUSPEND: AtomicBool = AtomicBool::new(false);
static IRQ_RESUME: AtomicBool = AtomicBool::new(false);

fn convert_type(t: EndpointType) -> EpType {
    match t {
        EndpointType::Bulk => EpType::Bulk,
        EndpointType::Control => EpType::Control,
        EndpointType::Interrupt => EpType::Interrupt,
        EndpointType::Isochronous => EpType::Iso,
    }
}

fn invariant(mut r: regs::Epr) -> regs::Epr {
    r.set_ctr_rx(true); // don't clear
    r.set_ctr_tx(true); // don't clear
    r.set_dtog_rx(false); // don't toggle
    r.set_dtog_tx(false); // don't toggle
    r.set_stat_rx(Stat::from_bits(0));
    r.set_stat_tx(Stat::from_bits(0));
    r
}

/// EP_KIND makes a bulk endpoint double-buffered. On a control endpoint it means STATUS_OUT.
fn is_double_buffered(r: regs::Epr) -> bool {
    r.ep_type() == EpType::Bulk && r.ep_kind()
}

/// The STAT, DTOG and SW_BUF bits of the `dir` half of an endpoint register. Double-buffered
/// endpoints are unidirectional, and use the DTOG bit of the other direction as SW_BUF: the packet
/// buffer that software owns. The peripheral uses packet buffer DTOG, and NAKs while they are equal.
fn epr_bits(r: regs::Epr, dir: Direction) -> (Stat, bool, bool) {
    match dir {
        Direction::In => (r.stat_tx(), r.dtog_tx(), r.dtog_rx()),
        Direction::Out => (r.stat_rx(), r.dtog_rx(), r.dtog_tx()),
    }
}

/// Sets the STAT, DTOG and SW_BUF bits of the `dir` half of endpoint `index` to what `want` returns
/// for their current values. Writing 1 toggles them, and the peripheral can change them between the
/// read and the write, so this retries until they match.
fn update_endpoint<T: Instance>(index: usize, dir: Direction, want: impl Fn(Stat, bool, bool) -> (Stat, bool, bool)) {
    let reg = T::regs().epr(index);
    loop {
        let r = reg.read();
        let (stat, dtog, sw_buf) = epr_bits(r, dir);
        let (want_stat, want_dtog, want_sw_buf) = want(stat, dtog, sw_buf);
        if (stat, dtog, sw_buf) == (want_stat, want_dtog, want_sw_buf) {
            break;
        }
        let toggle_stat = Stat::from_bits(stat.to_bits() ^ want_stat.to_bits());
        let mut w = invariant(r);
        match dir {
            Direction::In => {
                w.set_stat_tx(toggle_stat);
                w.set_dtog_tx(dtog != want_dtog);
                w.set_dtog_rx(sw_buf != want_sw_buf);
            }
            Direction::Out => {
                w.set_stat_rx(toggle_stat);
                w.set_dtog_rx(dtog != want_dtog);
                w.set_dtog_tx(sw_buf != want_sw_buf);
            }
        }
        reg.write_value(w);
    }
}

/// The STAT of an enabled endpoint with no transfer going on: NAK for IN, until there is a packet to
/// send, VALID for OUT.
fn idle_stat(dir: Direction) -> Stat {
    match dir {
        Direction::In => Stat::Nak,
        Direction::Out => Stat::Valid,
    }
}

fn wake_endpoint(index: usize, dir: Direction) {
    match dir {
        Direction::In => EP_IN_WAKERS[index].wake(),
        Direction::Out => EP_OUT_WAKERS[index].wake(),
    }
}

/// Swaps the packet buffers of double-buffered endpoint `index` if the peripheral is done with its
/// own (DTOG == SW_BUF) and software has a packet to send (IN) or room for the one received (OUT).
/// Call in a critical section.
///
/// SW_BUF can't simply be toggled as soon as software is done with its buffer: if the peripheral
/// still has its own, that makes them equal, which means the peripheral is done with it.
fn swap_buffers<T: Instance>(index: usize, dir: Direction) {
    let reg = T::regs().epr(index);
    let r = reg.read();
    let (_, dtog, sw_buf) = epr_bits(r, dir);
    let full = SW_BUF_FULL[index].load(Ordering::Relaxed);
    if dtog != sw_buf || full != (dir == Direction::In) {
        return;
    }
    let mut w = invariant(r);
    match dir {
        Direction::In => w.set_dtog_rx(true),
        Direction::Out => w.set_dtog_tx(true),
    }
    reg.write_value(w);
    SW_BUF_FULL[index].store(!full, Ordering::Relaxed);
    // STAT is NAK on an IN endpoint that has just been enabled, and after the first transaction
    // once EP_KIND is set, which ends as on a single-buffered endpoint (RM0008 23.4.3). Later
    // transactions leave STAT alone. This is a separate write: toggling SW_BUF can turn NAK back
    // into VALID by itself. No transaction completes while STAT is NAK, so the peripheral can't
    // change it between the read and the write.
    let r = reg.read();
    if epr_bits(r, dir).0 == Stat::Nak {
        let toggle = Stat::from_bits(Stat::Nak.to_bits() ^ Stat::Valid.to_bits());
        let mut w = invariant(r);
        match dir {
            Direction::In => w.set_stat_tx(toggle),
            Direction::Out => w.set_stat_rx(toggle),
        }
        reg.write_value(w);
    }
}

/// Drops the packets of double-buffered endpoint `index`, and sets its STAT to `stat` with DATA0,
/// the peripheral on packet buffer 0, and software on buffer 0 for IN (nothing to send) and buffer
/// 1 for OUT (the peripheral can receive). Call in a critical section.
fn reset_double_buffered<T: Instance>(index: usize, dir: Direction, stat: Stat) {
    // Disable it first, so no new transaction switches buffers in between. The reference manual
    // doesn't say that a transaction already under way can't still complete and toggle DTOG, so
    // the second step retries like the first.
    update_endpoint::<T>(index, dir, |_, dtog, sw_buf| (Stat::Disabled, dtog, sw_buf));
    update_endpoint::<T>(index, dir, |_, _, _| (stat, false, dir == Direction::Out));
    SW_BUF_FULL[index].store(false, Ordering::Relaxed);
}

// Set or clear the STALL handshake of an endpoint. Shared by `Bus::endpoint_set_stalled`
// and `Endpoint::set_stalled`, so a class driver can halt its own endpoint.
fn set_endpoint_stalled<T: Instance>(ep_addr: EndpointAddress, stalled: bool) {
    // Only bulk and interrupt endpoints have a halt feature. EP0 does not implement it
    // (resetting DTOG_TX would send its status stage as DATA0), and STALL or NAK on an
    // isochronous endpoint is undefined.
    //
    // If disabled, stall does nothing. This is checked once, before updating the endpoint: when
    // a transfer completes between a read and a write there, the STAT toggle can land on
    // DISABLED, and the next try must still move it to the wanted state.
    let (index, dir) = (ep_addr.index(), ep_addr.direction());
    let r = T::regs().epr(index).read();
    if !matches!(r.ep_type(), EpType::Bulk | EpType::Interrupt) || epr_bits(r, dir).0 == Stat::Disabled {
        return;
    }
    // Clearing the halt feature always resets the data toggle to DATA0, whether or
    // not the endpoint was halted (USB 2.0 section 9.4.5).
    if is_double_buffered(r) {
        let stat = if stalled { Stat::Stall } else { idle_stat(dir) };
        critical_section::with(|_| reset_double_buffered::<T>(index, dir, stat));
    } else {
        update_endpoint::<T>(index, dir, |stat, dtog, sw_buf| match (stalled, stat) {
            (true, _) => (Stat::Stall, dtog, sw_buf),
            (false, Stat::Stall) => (idle_stat(dir), false, sw_buf),
            (false, stat) => (stat, false, sw_buf),
        });
    }
    wake_endpoint(index, dir);
}

fn is_endpoint_stalled(regs: crate::pac::usb::Usb, ep_addr: EndpointAddress) -> bool {
    let epr = regs.epr(ep_addr.index() as _).read();
    match ep_addr.direction() {
        Direction::In => epr.stat_tx() == Stat::Stall,
        Direction::Out => epr.stat_rx() == Stat::Stall,
    }
}

fn is_endpoint_enabled(regs: crate::pac::usb::Usb, ep_addr: EndpointAddress) -> bool {
    let epr = regs.epr(ep_addr.index() as _).read();
    match ep_addr.direction() {
        Direction::In => epr.stat_tx() != Stat::Disabled,
        Direction::Out => epr.stat_rx() != Stat::Disabled,
    }
}

fn align_len_up(len: u16) -> u16 {
    ((len as usize + USBRAM_ALIGN - 1) / USBRAM_ALIGN * USBRAM_ALIGN) as u16
}

// Returns (actual_len, len_bits)
fn calc_out_len(len: u16) -> (u16, u16) {
    match len {
        // NOTE: this could be 2..=62 with 16bit USBRAM, but not with 32bit. Limit it to 60 for simplicity.
        2..=60 => (align_len_up(len), align_len_up(len) / 2 << 10),
        61..=1024 => ((len + 31) / 32 * 32, (((len + 31) / 32 - 1) << 10) | 0x8000),
        _ => panic!("invalid OUT length {}", len),
    }
}

/// The packet buffer of a single-buffered endpoint, see `btable`.
fn single_buffer(dir: Direction) -> usize {
    match dir {
        Direction::In => 0,
        Direction::Out => 1,
    }
}

/// The buffer descriptor of each endpoint has two halves, each describing a packet buffer: packet
/// buffer 0 in the TX half, 1 in the RX half. Single-buffered endpoints use the TX half for IN and
/// the RX half for OUT, isochronous and double-buffered endpoints use both.
#[cfg(not(any(usbram_32_2048, usbram_32_1024)))]
mod btable {
    use super::*;

    /// Sets the address and the COUNT field of packet buffer `buffer` of endpoint `index`: the length
    /// to send for IN, the size of the buffer for OUT.
    pub(super) fn write(index: usize, buffer: usize, addr: u16, count: u16) {
        USBRAM.mem(index * 4 + buffer * 2).write_value(addr);
        USBRAM.mem(index * 4 + buffer * 2 + 1).write_value(count);
    }

    /// Sets the length of IN packet buffer `buffer` to 0.
    pub(super) fn clear_in_len(index: usize, buffer: usize) {
        USBRAM.mem(index * 4 + buffer * 2 + 1).write_value(0);
    }

    /// The length of the packet received in packet buffer `buffer`.
    pub(super) fn read_out_len(index: usize, buffer: usize) -> usize {
        (USBRAM.mem(index * 4 + buffer * 2 + 1).read() & 0x3ff) as usize
    }
}
#[cfg(any(usbram_32_2048, usbram_32_1024))]
mod btable {
    use super::*;

    /// Sets the address and the COUNT field of packet buffer `buffer` of endpoint `index`: the length
    /// to send for IN, the size of the buffer for OUT.
    pub(super) fn write(index: usize, buffer: usize, addr: u16, count: u16) {
        assert_eq!(addr & 0b11, 0);
        USBRAM
            .mem(index * 2 + buffer)
            .write_value((addr as u32) | ((count as u32) << 16));
    }

    /// Sets the length of IN packet buffer `buffer` to 0.
    pub(super) fn clear_in_len(index: usize, buffer: usize) {
        let bd = USBRAM.mem(index * 2 + buffer);
        bd.write_value(bd.read() & !(0x03ff << 16));
    }

    /// The length of the packet received in packet buffer `buffer`.
    pub(super) fn read_out_len(index: usize, buffer: usize) -> usize {
        ((USBRAM.mem(index * 2 + buffer).read() >> 16) & 0x3ff) as usize
    }
}

/// USB erratum "Buffer description table update completes after CTR interrupt triggers"
/// (STM32C071: ES0618 Rev 1 §2.11.1; STM32G0C1: ES0549 Rev 4 §2.17.1; STM32H523/533: ES0621
/// Rev 3 §2.19.1; STM32U073/083: ES0602 Rev 3 §2.12.4; STM32U3: ES0626 §2.18.1; STM32U535/545:
/// ES0587 Rev 6 §2.20.1; STM32C531/532/542: ES0676 Rev 2 §2.13.1; STM32C551/552/562: ES0661 Rev 1
/// §2.12.1; STM32C591/593/5A3: ES0677 Rev 1 §2.14.1): the CTR interrupt of an OUT transaction
/// fires slightly before the peripheral has finished writing the packet and its byte count to USB
/// SRAM. Software must wait 800 ns before reading either (6.4 μs at low speed, which this
/// device-mode driver does not use). Every chip with this version of the peripheral gets the delay.
fn wait_for_out_packet_memory() {
    #[cfg(usb_v4)]
    crate::wait::block_for_us(1);
}

struct EndpointBuffer<T: Instance> {
    addr: u16,
    len: u16,
    _marker: PhantomData<T>,
}

impl<T: Instance> EndpointBuffer<T> {
    // Whole words use fixed-size conversions. A copy with a runtime length per
    // word would call memcpy, which dominated the per-packet CPU time.
    fn read(&self, buf: &mut [u8]) {
        assert!(buf.len() <= self.len as usize);
        let mem = |i| USBRAM.mem(self.addr as usize / USBRAM_ALIGN + i).read().to_le_bytes();
        let (words, tail) = buf.as_chunks_mut::<USBRAM_ALIGN>();
        let len = words.len();
        words.iter_mut().enumerate().for_each(|(i, word)| *word = mem(i));
        if !tail.is_empty() {
            tail.copy_from_slice(&mem(len)[..tail.len()]);
        }
    }

    fn write(&self, buf: &[u8]) {
        assert!(buf.len() <= self.len as usize);
        let mem = |i, val: [u8; USBRAM_ALIGN]| {
            #[cfg(not(any(usbram_32_2048, usbram_32_1024)))]
            let val = u16::from_le_bytes(val);
            #[cfg(any(usbram_32_2048, usbram_32_1024))]
            let val = u32::from_le_bytes(val);
            USBRAM.mem(self.addr as usize / USBRAM_ALIGN + i).write_value(val);
        };
        let (words, tail) = buf.as_chunks::<USBRAM_ALIGN>();
        words.iter().enumerate().for_each(|(i, &word)| mem(i, word));
        if !tail.is_empty() {
            let mut val = [0; USBRAM_ALIGN];
            val[..tail.len()].copy_from_slice(tail);
            mem(words.len(), val);
        }
    }

    /// Packet buffer `n` of an endpoint with two packet buffers, whose first one is `self`.
    fn half(&self, n: usize) -> Self {
        Self {
            addr: self.addr + n as u16 * self.len,
            len: self.len,
            _marker: PhantomData,
        }
    }

    /// Copies `data` into this memory, which is packet buffer `buffer` of endpoint `index`, and sets
    /// the length to send.
    fn write_packet(&self, index: usize, buffer: usize, data: &[u8]) {
        self.write(data);
        btable::write(index, buffer, self.addr, data.len() as u16);
    }

    /// Copies the packet received in packet buffer `buffer` of endpoint `index`, which is this
    /// memory, into `buf`.
    fn read_packet(&self, index: usize, buffer: usize, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let len = btable::read_out_len(index, buffer);
        if len > buf.len() {
            return Err(EndpointError::BufferOverflow);
        }
        self.read(&mut buf[..len]);
        Ok(len)
    }
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
struct EndpointData {
    ep_type: EndpointType, // only valid if used_in || used_out
    double_buffered: bool,
    used_in: bool,
    used_out: bool,
}

/// USB driver.
pub struct Driver<'d, T: Instance> {
    phantom: PhantomData<&'d mut T>,
    alloc: [EndpointData; EP_COUNT],
    ep_mem_free: u16, // first free address in EP mem, in bytes.
    vbus: Option<ExtiInput<'d, Async>>,
    poll_vbus: PollVbus<'d, T>,
}

impl<'d, T: Instance> Driver<'d, T> {
    /// Create a new USB driver with start-of-frame (SOF) output.
    #[cfg(not(stm32l1))]
    pub fn new_with_sof(
        _usb: Peri<'d, T>,
        dp: Peri<'d, impl DpPin<T>>,
        dm: Peri<'d, impl DmPin<T>>,
        sof: Peri<'d, impl SofPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        {
            use crate::gpio::{AfType, OutputType, Speed};
            set_as_af!(sof, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
        }

        Self::new(_usb, dp, dm, _irq)
    }

    /// Create a new USB driver with start-of-frame (SOF) output and VBUS detection.
    #[cfg(not(stm32l1))]
    pub fn new_with_sof_and_vbus(
        _usb: Peri<'d, T>,
        dp: Peri<'d, impl DpPin<T>>,
        dm: Peri<'d, impl DmPin<T>>,
        sof: Peri<'d, impl SofPin<T>>,
        vbus: ExtiInput<'d, Async>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        {
            use crate::gpio::{AfType, OutputType, Speed};
            set_as_af!(sof, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
        }

        Self::new_with_vbus(_usb, dp, dm, vbus, _irq)
    }

    /// Create a new USB driver.
    pub fn new(
        _usb: Peri<'d, T>,
        dp: Peri<'d, impl DpPin<T>>,
        dm: Peri<'d, impl DmPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        Self::new_inner(_usb, dp, dm, _irq)
    }

    /// Create a new USB driver with VBUS detection through an EXTI input.
    ///
    /// Wire VBUS to a GPIO: this USB peripheral only has USB_DP, USB_DM and USB_NOE pins and no
    /// VBUS input (RM0444 37.4.2), and its suspend event only means the host stopped traffic for
    /// 3 ms (RM0444 37.5.7), not that the cable was removed.
    ///
    /// When `vbus` goes low, `Bus::poll` reports `Event::PowerRemoved` and the endpoints are
    /// disabled, so pending reads and writes return `EndpointError::Disabled`. When it goes high
    /// again, `Event::PowerDetected` is reported and the USB stack re-enumerates.
    pub fn new_with_vbus(
        _usb: Peri<'d, T>,
        dp: Peri<'d, impl DpPin<T>>,
        dm: Peri<'d, impl DmPin<T>>,
        vbus: ExtiInput<'d, Async>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        let mut this = Self::new_inner(_usb, dp, dm, _irq);
        this.vbus = Some(vbus);
        this.poll_vbus = Bus::poll_vbus;
        this
    }

    fn new_inner(
        _usb: Peri<'d, T>,
        dp: Peri<'d, impl DpPin<T>>,
        dm: Peri<'d, impl DmPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        super::common_init::<T>();

        let regs = T::regs();

        regs.cntr().write(|w| {
            w.set_pdwn(false);
            w.set_fres(true);
        });

        // wait t_STARTUP = 1us
        cortex_m::asm::delay(unsafe { crate::rcc::get_freqs() }.sys.to_hertz().unwrap().0 / 1_000_000);

        #[cfg(not(usb_v4))]
        regs.btable().write(|w| w.set_btable(0));

        #[cfg(usb_alternate_function)]
        {
            use crate::gpio::{AfType, OutputType, Speed};
            set_as_af!(dp, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
            set_as_af!(dm, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
        }
        #[cfg(not(usb_alternate_function))]
        let _ = (dp, dm); // suppress "unused" warnings.

        // Initialize the bus so that it signals that power is available
        BUS_WAKER.wake();

        Self {
            phantom: PhantomData,
            alloc: [EndpointData {
                ep_type: EndpointType::Bulk,
                double_buffered: false,
                used_in: false,
                used_out: false,
            }; EP_COUNT],
            ep_mem_free: EP_COUNT as u16 * 8, // for each EP, 4 regs, so 8 bytes
            vbus: None,
            poll_vbus: |_, _| None,
        }
    }

    fn alloc_ep_mem(&mut self, len: u16) -> Result<u16, EndpointAllocError> {
        assert!(len as usize % USBRAM_ALIGN == 0);
        let addr = self.ep_mem_free;
        if addr + len > USBRAM_SIZE as _ {
            return Err(EndpointAllocError);
        }
        self.ep_mem_free += len;
        Ok(addr)
    }

    fn is_endpoint_available<D: Dir>(&self, index: usize, ep_type: EndpointType, two_buffers: bool) -> bool {
        if index == 0 && ep_type != EndpointType::Control {
            return false; // EP0 is reserved for control
        }

        let ep = match self.alloc.get(index) {
            Some(ep) => ep,
            None => return false,
        };

        if !ep.used_out && !ep.used_in {
            return true;
        }

        // Endpoints with two packet buffers use both halves of the buffer descriptor, so they
        // can't share it with the other direction.
        if two_buffers || ep.double_buffered || ep.ep_type == EndpointType::Isochronous {
            return false;
        }

        let used_dir = match D::dir() {
            Direction::Out => ep.used_out,
            Direction::In => ep.used_in,
        };

        ep.ep_type == ep_type && !used_dir
    }

    fn alloc_endpoint_with_config<D: Dir>(
        &mut self,
        config: &EndpointConfig,
    ) -> Result<Endpoint<'d, T, D>, driver::EndpointAllocError> {
        // Double buffering is only a hint: fall back to one packet buffer if two don't fit.
        let double_buffered = config.ep_type == EndpointType::Bulk && config.buffers >= 2;
        let mut alloc = |double_buffered| {
            self.alloc_endpoint(
                config.ep_type,
                config.addr,
                config.max_packet_size,
                config.interval,
                double_buffered,
            )
        };
        let mut ep = match alloc(double_buffered) {
            Err(_) if double_buffered => alloc(false),
            r => r,
        }?;
        ep.iso_queue = config.ep_type == EndpointType::Isochronous && config.buffers >= 2;
        Ok(ep)
    }

    fn alloc_endpoint<D: Dir>(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        double_buffered: bool,
    ) -> Result<Endpoint<'d, T, D>, driver::EndpointAllocError> {
        trace!(
            "allocating type={:?} mps={:?} interval={:?}, dir={:?}, double_buffered={}",
            ep_type,
            max_packet_size,
            interval,
            D::dir(),
            double_buffered
        );

        let two_buffers = double_buffered || ep_type == EndpointType::Isochronous;
        let index = if let Some(addr) = ep_addr {
            // Use the specified endpoint address
            self.is_endpoint_available::<D>(addr.index(), ep_type, two_buffers)
                .then_some(addr.index())
        } else {
            // Find any available endpoint
            (0..self.alloc.len()).find(|&i| self.is_endpoint_available::<D>(i, ep_type, two_buffers))
        }
        .ok_or(EndpointAllocError)?;

        // COUNT is the length to send for IN, written for each packet, and the buffer size for OUT.
        let (len, count) = match D::dir() {
            Direction::Out => calc_out_len(max_packet_size),
            Direction::In => (align_len_up(max_packet_size), 0),
        };
        let buf = EndpointBuffer {
            addr: self.alloc_ep_mem(if two_buffers { len * 2 } else { len })?,
            len,
            _marker: PhantomData,
        };
        if two_buffers {
            for n in 0..2 {
                btable::write(index, n, buf.half(n).addr, count);
            }
        } else {
            btable::write(index, single_buffer(D::dir()), buf.addr, count);
        }

        let ep = &mut self.alloc[index];
        ep.ep_type = ep_type;
        ep.double_buffered = double_buffered;
        match D::dir() {
            Direction::Out => ep.used_out = true,
            Direction::In => ep.used_in = true,
        }

        trace!("  index={} addr={} len={}", index, buf.addr, buf.len);

        Ok(Endpoint {
            _marker: PhantomData,
            info: EndpointInfo::new(
                EndpointAddress::from_parts(index, D::dir()),
                ep_type,
                max_packet_size,
                interval,
            ),
            buf,
            double_buffered,
            iso_queue: false,
        })
    }
}

impl<'d, T: Instance> driver::Driver<'d> for Driver<'d, T> {
    type EndpointOut = Endpoint<'d, T, Out>;
    type EndpointIn = Endpoint<'d, T, In>;
    type Bus = Bus<'d, T>;

    fn max_speed(&self) -> Speed {
        Speed::Full
    }

    fn alloc_endpoint_in(&mut self, config: &EndpointConfig) -> Result<Self::EndpointIn, driver::EndpointAllocError> {
        self.alloc_endpoint_with_config(config)
    }

    fn alloc_endpoint_out(&mut self, config: &EndpointConfig) -> Result<Self::EndpointOut, driver::EndpointAllocError> {
        self.alloc_endpoint_with_config(config)
    }

    fn start(mut self, control_max_packet_size: u16) -> Self::Bus {
        let ep_out = self
            .alloc_endpoint(
                EndpointType::Control,
                None,
                control_max_packet_size,
                EndpointInterval::NONE,
                false,
            )
            .unwrap();
        let ep_in = self
            .alloc_endpoint(
                EndpointType::Control,
                None,
                control_max_packet_size,
                EndpointInterval::NONE,
                false,
            )
            .unwrap();
        assert_eq!(ep_out.info.addr.index(), 0);
        assert_eq!(ep_in.info.addr.index(), 0);

        let regs = T::regs();

        regs.cntr().write(|w| {
            w.set_pdwn(false);
            w.set_fres(false);
            w.set_resetm(true);
            w.set_suspm(true);
            w.set_wkupm(true);
            w.set_ctrm(true);
        });

        #[cfg(any(usb_v3, usb_v4))]
        regs.bcdr()
            .write(|w| w.set_dppu(self.vbus.as_ref().map_or(true, |v| v.is_high())));

        #[cfg(stm32l1)]
        crate::pac::SYSCFG
            .pmc()
            .modify(|w| w.set_usb_pu(self.vbus.as_ref().map_or(true, |v| v.is_high())));

        trace!("enabled");

        let eprs = core::array::from_fn(|i| {
            let ep = &self.alloc[i + 1];
            let mut epr = regs::Epr(0);
            epr.set_ea(i as u8 + 1);
            epr.set_ep_type(convert_type(ep.ep_type));
            epr.set_ep_kind(ep.double_buffered);
            epr
        });

        Bus {
            phantom: PhantomData,
            eprs,
            inited: false,
            vbus: self.vbus,
            poll_vbus: self.poll_vbus,
            power_present: false,
            wake_guard: MaybeWakeGuard::new(PowerMode::Sleep),
            control: ControlPipe {
                _marker: PhantomData,
                max_packet_size: control_max_packet_size,
                ep_out,
                ep_in,
            },
        }
    }
}

/// Follows VBUS in `Bus::poll`. Only the `new_with_vbus` constructors set it to
/// `Bus::poll_vbus`, so VBUS detection is only linked in when one of them is used.
type PollVbus<'d, T> = fn(&mut Bus<'d, T>, &mut Context<'_>) -> Option<Poll<Event>>;

/// USB bus.
pub struct Bus<'d, T: Instance> {
    phantom: PhantomData<&'d mut T>,
    /// What a bus reset sets the endpoint registers of endpoints 1.. to.
    eprs: [regs::Epr; EP_COUNT - 1],
    inited: bool,
    control: ControlPipe<'d, T>,
    vbus: Option<ExtiInput<'d, Async>>,
    poll_vbus: PollVbus<'d, T>,
    power_present: bool,
    /// Held while the device is connected: the USB kernel clock stops in Stop modes.
    wake_guard: MaybeWakeGuard,
}

impl<'d, T: Instance> Bus<'d, T> {
    fn set_endpoint_enabled_internal(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        trace!("set_enabled {:?} {}", ep_addr, enabled);
        let (index, dir) = (ep_addr.index(), ep_addr.direction());
        let r = T::regs().epr(index).read();
        let iso = r.ep_type() == EpType::Iso;
        if iso {
            // Drop the packets of the previous time the endpoint was enabled.
            match dir {
                Direction::In => {
                    for buffer in 0..2 {
                        btable::clear_in_len(index, buffer);
                        ISO_IN_ARMED[index][buffer].store(false, Ordering::Release);
                    }
                }
                Direction::Out => ISO_OUT_READY[index].store(0, Ordering::Release),
            }
        }
        // Enabling an endpoint (SET_CONFIGURATION, or SET_INTERFACE even when the alternate
        // setting does not change) resets its data toggle to DATA0 (USB 2.0 section 9.1.1.5).
        // Isochronous endpoints use DTOG as the buffer selector and are left alone.
        if enabled && is_double_buffered(r) {
            critical_section::with(|_| reset_double_buffered::<T>(index, dir, idle_stat(dir)));
        } else {
            update_endpoint::<T>(index, dir, |_, dtog, sw_buf| match enabled {
                false => (Stat::Disabled, dtog, sw_buf),
                true if iso => (Stat::Valid, dtog, sw_buf),
                true => (idle_stat(dir), false, sw_buf),
            });
        }
        wake_endpoint(index, dir);
    }
}

impl<'d, T: Instance> Bus<'d, T> {
    /// Reports VBUS changes, or `None` to go on checking the bus.
    fn poll_vbus(&mut self, cx: &mut Context<'_>) -> Option<Poll<Event>> {
        let vbus = self.vbus.as_mut()?;
        if !self.power_present {
            // Wait for VBUS before reporting power, so a self-powered device does not
            // present itself to a host that isn't driving VBUS.
            if vbus.is_low() {
                vbus.poll_for_rising_edge(cx);
                if vbus.is_low() {
                    return Some(Poll::Pending);
                }
            }
            self.power_present = true;
            self.inited = true;
            trace!("VBUS detected");
            return Some(Poll::Ready(Event::PowerDetected));
        }

        // Powered: report removal as soon as VBUS drops. Checking the level after
        // arming the edge covers a transition that happened while this future was not
        // polled.
        if vbus.is_high() {
            vbus.poll_for_any_edge(cx);
            if vbus.is_high() {
                return None;
            }
        }
        self.power_present = false;

        // Wake pending transfers so they return EndpointError::Disabled.
        for i in 0..EP_COUNT {
            self.set_endpoint_enabled_internal(EndpointAddress::from_parts(i, Direction::In), false);
            self.set_endpoint_enabled_internal(EndpointAddress::from_parts(i, Direction::Out), false);
        }

        // Clear DPPU to signal a disconnect to the host (RM0444 37.6.6,
        // USB_BCDR.DPPU_DPD).
        #[cfg(any(usb_v3, usb_v4))]
        T::regs().bcdr().modify(|w| w.set_dppu(false));
        #[cfg(stm32l1)]
        crate::pac::SYSCFG.pmc().modify(|w| w.set_usb_pu(false));

        trace!("VBUS removed");
        Some(Poll::Ready(Event::PowerRemoved))
    }

    /// Checks for bus events, without a pending SETUP packet.
    fn poll_bus(&mut self, cx: &mut Context<'_>) -> Poll<Event> {
        BUS_WAKER.register(cx.waker());

        if let Some(p) = (self.poll_vbus)(self, cx) {
            return p;
        }

        if !self.inited {
            self.inited = true;
            return Poll::Ready(Event::PowerDetected);
        }

        let regs = T::regs();

        if IRQ_RESUME.load(Ordering::Acquire) {
            IRQ_RESUME.store(false, Ordering::Relaxed);
            return Poll::Ready(Event::Resume);
        }

        if IRQ_RESET.load(Ordering::Acquire) {
            IRQ_RESET.store(false, Ordering::Relaxed);
            // A SETUP received before the reset belongs to a transfer the host abandoned.
            EP0_SETUP.store(false, Ordering::Relaxed);
            // A suspend from before the reset no longer applies: the reset ends the suspend
            // state. When a control transfer held up this poll, both flags can be pending, and
            // reporting the suspend after the reset makes embassy-usb wait for a resume
            // instead of answering SETUPs.
            IRQ_SUSPEND.store(false, Ordering::Relaxed);

            trace!("RESET");
            regs.daddr().write(|w| {
                w.set_ef(true);
                w.set_add(0);
            });

            // The reset zeroed EP0, but a control transfer that the reset aborted may have
            // written STAT since. Toggle to NAK from whatever STAT holds now.
            let epr0 = regs.epr(0).read();
            regs.epr(0).write(|w| {
                w.set_ep_type(EpType::Control);
                w.set_stat_rx(Stat::from_bits(epr0.stat_rx().to_bits() ^ Stat::Nak.to_bits()));
                w.set_stat_tx(Stat::from_bits(epr0.stat_tx().to_bits() ^ Stat::Nak.to_bits()));
            });

            for i in 1..EP_COUNT {
                regs.epr(i).write_value(self.eprs[i - 1]);
            }

            for w in &EP_IN_WAKERS {
                w.wake()
            }
            for w in &EP_OUT_WAKERS {
                w.wake()
            }

            return Poll::Ready(Event::Reset(Speed::Full));
        }

        if IRQ_SUSPEND.load(Ordering::Acquire) {
            IRQ_SUSPEND.store(false, Ordering::Relaxed);
            return Poll::Ready(Event::Suspend);
        }

        Poll::Pending
    }
}

impl<'d, T: Instance> driver::Bus for Bus<'d, T> {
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
        set_endpoint_stalled::<T>(ep_addr, stalled);
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        is_endpoint_stalled(T::regs(), ep_addr)
    }

    async fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        self.set_endpoint_enabled_internal(ep_addr, enabled);
    }

    fn endpoint_is_enabled(&mut self, ep_addr: EndpointAddress) -> bool {
        is_endpoint_enabled(T::regs(), ep_addr)
    }

    async fn enable(&mut self) {
        self.wake_guard.enable();
        #[cfg(any(usb_v3, usb_v4))]
        T::regs().bcdr().modify(|w| w.set_dppu(true));
        #[cfg(stm32l1)]
        crate::pac::SYSCFG.pmc().modify(|w| w.set_usb_pu(true));
    }

    async fn disable(&mut self) {
        // Soft disconnect, so the host sees the device go away and reenumerates
        // when enabling it again.
        #[cfg(any(usb_v3, usb_v4))]
        T::regs().bcdr().modify(|w| w.set_dppu(false));
        #[cfg(stm32l1)]
        crate::pac::SYSCFG.pmc().modify(|w| w.set_usb_pu(false));

        // Report power again on the next poll (with VBUS detection, once VBUS is present), which
        // makes the stack call `enable` and connect again.
        self.inited = false;
        self.power_present = false;
        self.wake_guard.disable();
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        let regs = T::regs();
        // Wake transceiver from low-power mode
        regs.cntr().modify(|w| w.set_lpmode(false));
        // Drive K-state while FSUSP is still set
        regs.cntr().modify(|w| w.set_resume(true));

        wait_for_us(10_000).await;

        regs.cntr().modify(|w| w.set_resume(false));
        // Exit forced-suspend so the peripheral can handle the
        // host's resume response
        regs.cntr().modify(|w| w.set_fsusp(false));
        Ok(())
    }
}

trait Dir {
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
pub struct Endpoint<'d, T: Instance, D> {
    _marker: PhantomData<(&'d mut T, D)>,
    info: EndpointInfo,
    buf: EndpointBuffer<T>,
    double_buffered: bool,
    iso_queue: bool,
}

impl<'d, T: Instance, D> Endpoint<'d, T, D> {
    /// Writes the packet to send to a single-buffered endpoint.
    fn write_data(&mut self, buf: &[u8]) {
        self.buf
            .write_packet(self.info.addr.index(), single_buffer(Direction::In), buf);
    }

    /// Reads the packet received by a single-buffered endpoint.
    fn read_data(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        self.buf
            .read_packet(self.info.addr.index(), single_buffer(Direction::Out), buf)
    }
}

impl<'d, T: Instance> driver::Endpoint for Endpoint<'d, T, In> {
    fn info(&self) -> EndpointInfo {
        self.info
    }

    async fn wait_enabled(&mut self) {
        trace!("wait_enabled IN WAITING");
        let index = self.info.addr.index();
        poll_fn(|cx| {
            EP_IN_WAKERS[index].register(cx.waker());
            let regs = T::regs();
            if regs.epr(index).read().stat_tx() == Stat::Disabled {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        trace!("wait_enabled IN OK");
    }

    async fn set_stalled(&mut self, stalled: bool) {
        set_endpoint_stalled::<T>(self.info.addr, stalled);
    }

    fn is_stalled(&self) -> bool {
        is_endpoint_stalled(T::regs(), self.info.addr)
    }

    fn is_enabled(&self) -> bool {
        is_endpoint_enabled(T::regs(), self.info.addr)
    }
}

impl<'d, T: Instance> driver::Endpoint for Endpoint<'d, T, Out> {
    fn info(&self) -> EndpointInfo {
        self.info
    }

    async fn wait_enabled(&mut self) {
        trace!("wait_enabled OUT WAITING");
        let index = self.info.addr.index();
        poll_fn(|cx| {
            EP_OUT_WAKERS[index].register(cx.waker());
            let regs = T::regs();
            if regs.epr(index).read().stat_rx() == Stat::Disabled {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        trace!("wait_enabled OUT OK");
    }

    async fn set_stalled(&mut self, stalled: bool) {
        set_endpoint_stalled::<T>(self.info.addr, stalled);
    }

    fn is_stalled(&self) -> bool {
        is_endpoint_stalled(T::regs(), self.info.addr)
    }

    fn is_enabled(&self) -> bool {
        is_endpoint_enabled(T::regs(), self.info.addr)
    }
}

impl<'d, T: Instance> Endpoint<'d, T, Out> {
    /// Reads the packet in the packet buffer that software owns, see `swap_buffers`.
    async fn read_double_buffered(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let index = self.info.addr.index();
        poll_fn(|cx| {
            EP_OUT_WAKERS[index].register(cx.waker());
            critical_section::with(|_| {
                let r = T::regs().epr(index).read();
                if r.stat_rx() == Stat::Disabled {
                    return Poll::Ready(Err(EndpointError::Disabled));
                }
                if !SW_BUF_FULL[index].load(Ordering::Relaxed) {
                    return Poll::Pending;
                }
                wait_for_out_packet_memory();
                let buffer = r.dtog_tx() as usize; // SW_BUF
                let len = self.buf.half(buffer).read_packet(index, buffer, buf)?;
                SW_BUF_FULL[index].store(false, Ordering::Relaxed);
                swap_buffers::<T>(index, Direction::Out);
                Poll::Ready(Ok(len))
            })
        })
        .await
    }

    async fn read_packet_internal(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        if self.double_buffered {
            return self.read_double_buffered(buf).await;
        }

        if self.info.ep_type == EndpointType::Isochronous {
            return self.read_iso(buf).await;
        }

        trace!("READ WAITING, buf.len() = {}", buf.len());
        let index = self.info.addr.index();
        let stat = poll_fn(|cx| {
            EP_OUT_WAKERS[index].register(cx.waker());
            let regs = T::regs();
            let stat = regs.epr(index).read().stat_rx();
            if matches!(stat, Stat::Nak | Stat::Disabled) {
                Poll::Ready(stat)
            } else {
                Poll::Pending
            }
        })
        .await;

        if stat == Stat::Disabled {
            return Err(EndpointError::Disabled);
        }

        wait_for_out_packet_memory();

        let rx_len = self.read_data(buf)?;

        T::regs().epr(index).write(|w| {
            w.set_ep_type(convert_type(self.info.ep_type));
            w.set_ea(self.info.addr.index() as _);
            w.set_stat_rx(Stat::from_bits(Stat::Nak.to_bits() ^ Stat::Valid.to_bits()));
            w.set_stat_tx(Stat::from_bits(0));
            w.set_ctr_rx(true); // don't clear
            w.set_ctr_tx(true); // don't clear
        });
        trace!("READ OK, rx_len = {}", rx_len);

        Ok(rx_len)
    }

    /// Reads the last isochronous packet received.
    ///
    /// The peripheral receives into the two packet buffers in turn, so the last packet received
    /// stays intact for a service interval while the next one comes into the other buffer. A
    /// packet that isn't read before the one after it arrives is lost.
    async fn read_iso(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let index = self.info.addr.index();
        let buffer = poll_fn(|cx| {
            EP_OUT_WAKERS[index].register(cx.waker());
            if T::regs().epr(index).read().stat_rx() == Stat::Disabled {
                return Poll::Ready(Err(EndpointError::Disabled));
            }
            let ready = critical_section::with(|_| {
                let ready = ISO_OUT_READY[index].load(Ordering::Acquire);
                ISO_OUT_READY[index].store(0, Ordering::Relaxed);
                ready
            });
            match ready {
                0 => Poll::Pending,
                n => Poll::Ready(Ok(n as usize - 1)),
            }
        })
        .await?;

        wait_for_out_packet_memory();

        let len = self.buf.half(buffer).read_packet(index, buffer, buf)?;
        trace!("READ ISO OK, rx_len = {}", len);
        Ok(len)
    }
}

impl<'d, T: Instance> driver::EndpointOut for Endpoint<'d, T, Out> {
    async fn read_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        if self.info.ep_type == EndpointType::Isochronous {
            // One packet per service interval, never merged with the next one.
            return self.read_packet_internal(buf).await;
        }

        let max_packet_size = self.info.max_packet_size as usize;
        let mut total = 0;
        loop {
            let chunk_len = (buf.len() - total).min(max_packet_size);
            if chunk_len == 0 && total > 0 {
                break;
            }
            let n = self.read_packet_internal(&mut buf[total..total + chunk_len]).await?;
            total += n;
            if n < max_packet_size || total == buf.len() {
                break;
            }
        }
        Ok(total)
    }
}

impl<'d, T: Instance> Endpoint<'d, T, In> {
    /// Writes the packet into the packet buffer that software owns, see `swap_buffers`.
    async fn write_double_buffered(&mut self, buf: &[u8]) -> Result<(), EndpointDisabledError> {
        let index = self.info.addr.index();
        poll_fn(|cx| {
            EP_IN_WAKERS[index].register(cx.waker());
            critical_section::with(|_| {
                let r = T::regs().epr(index).read();
                match r.stat_tx() {
                    Stat::Disabled => return Poll::Ready(Err(EndpointDisabledError)),
                    Stat::Stall => return Poll::Pending,
                    _ => {}
                }
                if SW_BUF_FULL[index].load(Ordering::Relaxed) {
                    return Poll::Pending;
                }
                let buffer = r.dtog_rx() as usize; // SW_BUF
                self.buf.half(buffer).write_packet(index, buffer, buf);
                SW_BUF_FULL[index].store(true, Ordering::Relaxed);
                swap_buffers::<T>(index, Direction::In);
                Poll::Ready(Ok(()))
            })
        })
        .await
    }

    async fn write_packet_internal(&mut self, buf: &[u8]) -> Result<(), EndpointDisabledError> {
        if self.double_buffered {
            return self.write_double_buffered(buf).await;
        }
        if self.info.ep_type == EndpointType::Isochronous {
            return self.write_iso(buf).await;
        }
        trace!("WRITE WAITING, buf.len() = {}", buf.len());

        let regs = T::regs();
        let index = self.info.addr.index();

        let stat = poll_fn(|cx| {
            EP_IN_WAKERS[index].register(cx.waker());
            let stat = T::regs().epr(index).read().stat_tx();
            if matches!(stat, Stat::Nak | Stat::Disabled) {
                Poll::Ready(stat)
            } else {
                Poll::Pending
            }
        })
        .await;

        if stat == Stat::Disabled {
            return Err(EndpointDisabledError);
        }

        self.write_data(buf);

        regs.epr(index).write(|w| {
            w.set_ep_type(convert_type(self.info.ep_type));
            w.set_ea(self.info.addr.index() as _);
            w.set_stat_tx(Stat::from_bits(Stat::Nak.to_bits() ^ Stat::Valid.to_bits()));
            w.set_stat_rx(Stat::from_bits(0));
            w.set_ctr_rx(true); // don't clear
            w.set_ctr_tx(true); // don't clear
        });
        trace!("WRITE OK");

        Ok(())
    }

    /// Writes an isochronous packet.
    ///
    /// The peripheral sends buffer DTOG at each poll, then switches buffers.
    ///
    /// With one buffer, the write waits until neither buffer holds a packet, so it can't overtake
    /// one that a cancelled write left behind. Then the packet goes into DTOG and the write waits
    /// for the host to take it. A poll mid-write gets two empty packets and the packet goes out two
    /// polls late; one right as it's armed loses it.
    ///
    /// With two or more, the packet goes into the other buffer, queued, and the write returns at once.
    async fn write_iso(&mut self, buf: &[u8]) -> Result<(), EndpointDisabledError> {
        let index = self.info.addr.index();
        let queue = self.iso_queue;
        let buffer = poll_fn(|cx| {
            EP_IN_WAKERS[index].register(cx.waker());
            let epr = T::regs().epr(index).read();
            if epr.stat_tx() == Stat::Disabled {
                return Poll::Ready(Err(EndpointDisabledError));
            }
            let buffer = (epr.dtog_tx() ^ queue) as usize;
            let armed = &ISO_IN_ARMED[index];
            if armed[buffer].load(Ordering::Acquire) || (!queue && armed[buffer ^ 1].load(Ordering::Acquire)) {
                Poll::Pending
            } else {
                Poll::Ready(Ok(buffer))
            }
        })
        .await?;

        let half = self.buf.half(buffer);
        half.write(buf);
        critical_section::with(|_| {
            btable::write(index, buffer, half.addr, buf.len() as u16);
            ISO_IN_ARMED[index][buffer].store(true, Ordering::Release);
        });

        if !queue {
            poll_fn(|cx| {
                EP_IN_WAKERS[index].register(cx.waker());
                if T::regs().epr(index).read().stat_tx() == Stat::Disabled {
                    return Poll::Ready(Err(EndpointDisabledError));
                }
                if ISO_IN_ARMED[index][buffer].load(Ordering::Acquire) {
                    Poll::Pending
                } else {
                    Poll::Ready(Ok(()))
                }
            })
            .await?;
        }
        trace!("WRITE ISO OK, buffer {}", buffer);
        Ok(())
    }
}

impl<'d, T: Instance> driver::EndpointIn for Endpoint<'d, T, In> {
    async fn write_transfer(&mut self, buf: &[u8], needs_zlp: bool) -> Result<(), EndpointError> {
        let max_packet_size = self.info.max_packet_size as usize;
        if self.info.ep_type == EndpointType::Isochronous {
            // One packet per service interval, which `buf` must fit in. `needs_zlp` doesn't apply.
            if buf.len() > max_packet_size {
                return Err(EndpointError::BufferOverflow);
            }
            return Ok(self.write_packet_internal(buf).await?);
        }
        if buf.is_empty() {
            return Ok(self.write_packet_internal(&[]).await?);
        }
        for chunk in buf.chunks(max_packet_size) {
            self.write_packet_internal(chunk).await?;
        }
        if needs_zlp && (buf.len() % max_packet_size == 0) {
            self.write_packet_internal(&[]).await?;
        }
        Ok(())
    }
}

/// The control pipe, which `Bus` drives with its `control_*` methods.
struct ControlPipe<'d, T: Instance> {
    _marker: PhantomData<&'d mut T>,
    max_packet_size: u16,
    ep_in: Endpoint<'d, T, In>,
    ep_out: Endpoint<'d, T, Out>,
}

/// Tells if the control transfer in progress can no longer complete, because the host abandoned
/// it with a new SETUP, reset the bus, or the bus got suspended. A reset zeroes EP0's STAT, so
/// without this a stage waits forever, and the event is never handled: embassy-usb doesn't poll
/// the bus during a control transfer.
fn control_aborted() -> bool {
    // Leave the flags set: Bus::poll consumes all of them.
    control_restarted() || IRQ_SUSPEND.load(Ordering::Acquire)
}

/// Tells if the host restarted the control transfer with a new SETUP, or reset the bus. Unlike a
/// suspend, this means that a status stage that completed before it did not count.
fn control_restarted() -> bool {
    EP0_SETUP.load(Ordering::Relaxed) || IRQ_RESET.load(Ordering::Acquire)
}

/// Wake on the stage completing, a new SETUP, or a bus event.
fn register_ep0_wakers(cx: &mut Context) {
    EP_IN_WAKERS[0].register(cx.waker());
    EP_OUT_WAKERS[0].register(cx.waker());
    BUS_WAKER.register(cx.waker());
}

impl<'d, T: Instance> ControlPipe<'d, T> {
    async fn data_out_packet(&mut self, buf: &mut [u8], first: bool, last: bool) -> Result<usize, EndpointError> {
        let regs = T::regs();

        // When a SETUP is received, Stat/Stat is set to NAK.
        // On first transfer, we must set Stat=VALID, to get the OUT data stage.
        // We want Stat=STALL so that the host gets a STALL if it switches to the status
        // stage too soon, except in the last transfer we set Stat=NAK so that it waits
        // for the status stage, which we will ACK or STALL later.
        if first || last {
            let mut stat_rx = 0;
            let mut stat_tx = 0;
            if first {
                // change NAK -> VALID
                stat_rx ^= Stat::Nak.to_bits() ^ Stat::Valid.to_bits();
                stat_tx ^= Stat::Nak.to_bits() ^ Stat::Stall.to_bits();
            }
            if last {
                // change STALL -> VALID
                stat_tx ^= Stat::Stall.to_bits() ^ Stat::Nak.to_bits();
            }
            // Note: if this is the first AND last transfer, the above effectively
            // changes stat_tx like NAK -> NAK, so noop.
            regs.epr(0).write(|w| {
                w.set_ep_type(EpType::Control);
                w.set_stat_rx(Stat::from_bits(stat_rx));
                w.set_stat_tx(Stat::from_bits(stat_tx));
                w.set_ctr_rx(true); // don't clear
                w.set_ctr_tx(true); // don't clear
            });
        }

        trace!("data_out WAITING, buf.len() = {}", buf.len());
        poll_fn(|cx| {
            register_ep0_wakers(cx);
            let regs = T::regs();
            if control_aborted() || regs.epr(0).read().stat_rx() == Stat::Nak {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;

        if control_aborted() {
            trace!("received another SETUP or a bus reset, aborting data_out.");
            return Err(EndpointError::Disabled);
        }

        wait_for_out_packet_memory();
        let rx_len = self.ep_out.read_data(buf)?;

        regs.epr(0).write(|w| {
            w.set_ep_type(EpType::Control);
            w.set_stat_rx(Stat::from_bits(match last {
                // If last, set STAT_RX=STALL.
                true => Stat::Nak.to_bits() ^ Stat::Stall.to_bits(),
                // Otherwise, set STAT_RX=VALID, to allow the host to send the next packet.
                false => Stat::Nak.to_bits() ^ Stat::Valid.to_bits(),
            }));
            w.set_ctr_rx(true); // don't clear
            w.set_ctr_tx(true); // don't clear
        });

        Ok(rx_len)
    }

    async fn data_in_packet(&mut self, data: &[u8], first: bool, last: bool) -> Result<(), EndpointDisabledError> {
        trace!("control: data_in");

        let regs = T::regs();

        // When a SETUP is received, Stat is set to NAK.
        // We want it to be STALL in non-last transfers.
        // We want it to be VALID in last transfer, so the HW does the status stage.
        if first || last {
            let mut stat_rx = 0;
            if first {
                // change NAK -> STALL
                stat_rx ^= Stat::Nak.to_bits() ^ Stat::Stall.to_bits();
            }
            if last {
                // change STALL -> VALID
                stat_rx ^= Stat::Stall.to_bits() ^ Stat::Valid.to_bits();
            }
            // Note: if this is the first AND last transfer, the above effectively
            // does a change of NAK -> VALID.
            regs.epr(0).write(|w| {
                w.set_ep_type(EpType::Control);
                w.set_stat_rx(Stat::from_bits(stat_rx));
                w.set_ep_kind(last); // set OUT_STATUS if last.
                w.set_ctr_rx(true); // don't clear
                w.set_ctr_tx(true); // don't clear
            });
        }

        trace!("WRITE WAITING");
        poll_fn(|cx| {
            register_ep0_wakers(cx);
            let regs = T::regs();
            if control_aborted() || regs.epr(0).read().stat_tx() == Stat::Nak {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;

        if control_aborted() {
            trace!("received another SETUP or a bus reset, aborting data_in.");
            return Err(EndpointDisabledError);
        }

        self.ep_in.write_data(data);

        let regs = T::regs();
        regs.epr(0).write(|w| {
            w.set_ep_type(EpType::Control);
            w.set_stat_tx(Stat::from_bits(Stat::Nak.to_bits() ^ Stat::Valid.to_bits()));
            w.set_ep_kind(last); // set OUT_STATUS if last.
            w.set_ctr_rx(true); // don't clear
            w.set_ctr_tx(true); // don't clear
        });

        trace!("WRITE OK");

        Ok(())
    }
}

impl<'d, T: Instance> ControlPipe<'d, T> {
    fn max_packet_size(&self) -> usize {
        usize::from(self.max_packet_size)
    }

    /// Takes a pending SETUP packet.
    fn poll_setup(&mut self, cx: &mut Context<'_>) -> Poll<[u8; 8]> {
        loop {
            EP_OUT_WAKERS[0].register(cx.waker());
            if !EP0_SETUP.load(Ordering::Relaxed) {
                return Poll::Pending;
            }

            wait_for_out_packet_memory();
            let mut buf = [0; 8];
            let rx_len = self.ep_out.read_data(&mut buf);
            if rx_len != Ok(8) {
                trace!("SETUP read failed: {:?}", rx_len);
                continue;
            }

            EP0_SETUP.store(false, Ordering::Relaxed);

            trace!("SETUP read ok");
            return Poll::Ready(buf);
        }
    }

    async fn data_out_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let max_packet_size = self.max_packet_size();
        let mut total = 0;
        let mut first = true;
        loop {
            let chunk = &mut buf[total..];
            let chunk_len = chunk.len().min(max_packet_size);
            let last = (chunk.len() - chunk_len) == 0;
            let rx_len = self.data_out_packet(&mut chunk[..chunk_len], first, last).await?;
            total += rx_len;
            first = false;
            if rx_len < chunk_len || last {
                if !last {
                    let regs = T::regs();
                    let epr = regs.epr(0).read();
                    regs.epr(0).write(|w| {
                        w.set_ep_type(EpType::Control);
                        w.set_stat_rx(Stat::from_bits(epr.stat_rx().to_bits() ^ Stat::Stall.to_bits()));
                        w.set_stat_tx(Stat::from_bits(epr.stat_tx().to_bits() ^ Stat::Nak.to_bits()));
                        w.set_ctr_rx(true);
                        w.set_ctr_tx(true);
                    });
                }
                break;
            }
        }
        Ok(total)
    }

    async fn data_in_transfer(&mut self, data: &[u8], needs_zlp: bool) -> Result<(), EndpointDisabledError> {
        if data.is_empty() {
            return self.data_in_packet(&[], true, true).await;
        }
        let max_packet_size = self.max_packet_size();
        let total_packets = (data.len() + max_packet_size - 1) / max_packet_size
            + if needs_zlp && data.len() % max_packet_size == 0 {
                1
            } else {
                0
            };

        let mut offset = 0;
        for i in 0..total_packets {
            let first = i == 0;
            let last = i == total_packets - 1;
            let chunk = if offset < data.len() {
                let end = (offset + max_packet_size).min(data.len());
                let slice = &data[offset..end];
                offset = end;
                slice
            } else {
                &[]
            };
            self.data_in_packet(chunk, first, last).await?;
        }
        Ok(())
    }

    async fn accept(&mut self) {
        let regs = T::regs();
        trace!("control: accept");

        self.ep_in.write_data(&[]);

        // Set OUT=stall, IN=accept
        let epr = regs.epr(0).read();
        regs.epr(0).write(|w| {
            w.set_ep_type(EpType::Control);
            w.set_stat_rx(Stat::from_bits(epr.stat_rx().to_bits() ^ Stat::Stall.to_bits()));
            w.set_stat_tx(Stat::from_bits(epr.stat_tx().to_bits() ^ Stat::Valid.to_bits()));
            w.set_ctr_rx(true); // don't clear
            w.set_ctr_tx(true); // don't clear
        });
        trace!("control: accept WAITING");

        // Wait is needed, so that we don't set the address too soon, breaking the status stage.
        // (embassy-usb sets the address after accept() returns)
        poll_fn(|cx| {
            register_ep0_wakers(cx);
            let regs = T::regs();
            // accept() has no error channel, returning early is enough.
            if control_aborted() || regs.epr(0).read().stat_tx() == Stat::Nak {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;

        trace!("control: accept OK");
    }

    async fn reject(&mut self) {
        let regs = T::regs();
        trace!("control: reject");

        // Set IN+OUT to stall
        let epr = regs.epr(0).read();
        regs.epr(0).write(|w| {
            w.set_ep_type(EpType::Control);
            w.set_stat_rx(Stat::from_bits(epr.stat_rx().to_bits() ^ Stat::Stall.to_bits()));
            w.set_stat_tx(Stat::from_bits(epr.stat_tx().to_bits() ^ Stat::Stall.to_bits()));
            w.set_ctr_rx(true); // don't clear
            w.set_ctr_tx(true); // don't clear
        });
    }

    async fn accept_set_address(&mut self, addr: u8) {
        self.accept().await;

        // The address changes only after a completed status stage (USB 2.0 §9.4.6). After a bus
        // reset, Bus::poll sets address 0. A suspend does not undo the status stage.
        if control_restarted() {
            trace!("control: SET_ADDRESS aborted, keeping the address");
            return;
        }

        let regs = T::regs();
        trace!("setting addr: {}", addr);
        regs.daddr().write(|w| {
            w.set_ef(true);
            w.set_add(addr);
        });
    }
}

trait SealedInstance {
    fn regs() -> crate::pac::usb::Usb;
}

/// USB instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + RccPeripheral + 'static {
    /// Interrupt for this USB instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

// Internal PHY pins
pin_trait!(DpPin, Instance);
pin_trait!(DmPin, Instance);
pin_trait!(SofPin, Instance);

foreach_interrupt!(
    ($inst:ident, usb, $block:ident, LP, $irq:ident) => {
        impl SealedInstance for crate::peripherals::$inst {
            fn regs() -> crate::pac::usb::Usb {
                crate::pac::$inst
            }
        }

        impl Instance for crate::peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
);
