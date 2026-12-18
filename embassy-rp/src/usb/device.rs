use core::cell::{Cell, RefCell};
use core::future::poll_fn;
use core::marker::PhantomData;
use core::slice;
use core::sync::atomic::{Ordering, compiler_fence};
use core::task::Poll;

use critical_section::{CriticalSection, Mutex};
use embassy_sync::waitqueue::AtomicWaker;
use embassy_usb_driver as driver;
use embassy_usb_driver::{
    Direction, EndpointAddress, EndpointAllocError, EndpointConfig, EndpointDisabledError, EndpointError, EndpointInfo,
    EndpointInterval, EndpointType, Event, Speed, Unsupported,
};

use super::{Dir, In, Instance, Out};
use crate::interrupt::typelevel::{Binding, Interrupt};
use crate::{Peri, RegExt, interrupt, pac};

const EP_COUNT: usize = 16;
const EP_MEMORY_SIZE: usize = 4096;
const EP_MEMORY: *mut u8 = pac::USB_DPRAM.as_ptr() as *mut u8;

static BUS_WAKER: AtomicWaker = AtomicWaker::new();
static EP_IN_WAKERS: [AtomicWaker; EP_COUNT] = [const { AtomicWaker::new() }; EP_COUNT];
static EP_OUT_WAKERS: [AtomicWaker; EP_COUNT] = [const { AtomicWaker::new() }; EP_COUNT];

// Transfer state, indexed by endpoint number. A null buffer pointer marks a free
// slot. Even an empty slice has a non-null pointer, so a zero-length packet is
// distinct from a free slot. The empty tables are all zero and live in `.bss`.
static EP_IN_XFERS: Mutex<RefCell<[InXfer; EP_COUNT]>> = Mutex::new(RefCell::new([const { InXfer::EMPTY }; EP_COUNT]));
static EP_OUT_XFERS: Mutex<RefCell<[OutXfer; EP_COUNT]>> =
    Mutex::new(RefCell::new([const { OutXfer::EMPTY }; EP_COUNT]));

// One bit per endpoint. Buffer 0 uses DATA0; buffer 1 uses DATA1.
static EP_IN_NEXT_BUF: Mutex<Cell<u16>> = Mutex::new(Cell::new(0));
static EP_OUT_NEXT_BUF: Mutex<Cell<u16>> = Mutex::new(Cell::new(0));

// Stalled endpoints bitmap (IN low, OUT high).
static EP_STALLED: Mutex<Cell<u32>> = Mutex::new(Cell::new(0));

fn stalled_mask(index: usize, dir: Direction) -> u32 {
    1 << (index + if dir == Direction::In { 0 } else { 16 })
}

fn mark_stalled(ep_addr: EndpointAddress, stalled: bool) {
    critical_section::with(|cs| {
        let set = EP_STALLED.borrow(cs);
        let mask = stalled_mask(ep_addr.index(), ep_addr.direction());
        set.set(if stalled { set.get() | mask } else { set.get() & !mask });
    });
}

// Offset of buffer 1 from buffer 0: 64 bytes, or 128 to 1024 for isochronous.
const DOUBLE_BUFFER_STRIDE: u16 = 64;
const ISO_MIN_STRIDE: u16 = 128;

/// Offset of buffer 1 from buffer 0 of a double-buffered isochronous endpoint: 128, 256, 512 or 1024.
fn iso_stride(max_packet_size: u16) -> u16 {
    (max_packet_size.div_ceil(64) * 64)
        .max(ISO_MIN_STRIDE)
        .next_power_of_two()
}

fn ep_control<T: Instance>(
    ep_addr: EndpointAddress,
) -> pac::common::Reg<pac::usb_dpram::regs::EpControl, pac::common::RW> {
    match ep_addr.direction() {
        Direction::In => T::dpram().ep_in_control(ep_addr.index() - 1),
        Direction::Out => T::dpram().ep_out_control(ep_addr.index() - 1),
    }
}

fn is_double_buffered<T: Instance>(ep_addr: EndpointAddress) -> bool {
    ep_addr.index() != 0 && ep_control::<T>(ep_addr).read().double_buffered()
}

/// Stop the endpoint before changing its buffers. Call inside a critical section.
fn with_aborted_double_buffer<T: Instance>(ep_addr: EndpointAddress, f: impl FnOnce()) {
    let regs = T::regs();
    let mask = 1u32 << (2 * ep_addr.index() + usize::from(ep_addr.direction() == Direction::Out));

    // RP2040-E2: EP_ABORT_DONE is unreliable before revision B2.
    #[cfg(feature = "rp2040")]
    let can_abort = pac::SYSINFO.chip_id().read().revision() >= 2;
    #[cfg(not(feature = "rp2040"))]
    let can_abort = true;

    let was_enabled = if !can_abort {
        let control = ep_control::<T>(ep_addr);
        let enabled = control.read().enable();
        control.modify(|w| w.set_enable(false));
        cortex_m::asm::delay(12);
        enabled
    } else {
        false
    };

    if can_abort {
        regs.ep_abort_done().write_clear(|w| w.0 = mask);
        regs.ep_abort().write_set(|w| w.0 = mask);
        while regs.ep_abort_done().read().0 & mask == 0 {}
    }

    f();

    // Both buffers can assert the same status bit.
    while regs.buff_status().read().0 & mask != 0 {
        regs.buff_status().write(|w| w.0 = mask);
    }
    if can_abort {
        regs.ep_abort_done().write_clear(|w| w.0 = mask);
        regs.ep_abort().write_clear(|w| w.0 = mask);
    } else if was_enabled {
        ep_control::<T>(ep_addr).modify(|w| w.set_enable(true));
    }
}

fn abort_active_transfer(cs: CriticalSection, ep_addr: EndpointAddress) {
    let index = ep_addr.index();
    match ep_addr.direction() {
        Direction::In => {
            if let Some(xfer) = EP_IN_XFERS.borrow(cs).borrow_mut()[index].active()
                && !xfer.done
                && xfer.error.is_none()
            {
                xfer.error = Some(EndpointDisabledError);
            }
        }
        Direction::Out => {
            if let Some(xfer) = EP_OUT_XFERS.borrow(cs).borrow_mut()[index].active()
                && xfer.result.is_none()
            {
                xfer.result = Some(Err(EndpointError::Disabled));
            }
        }
    }
}

/// Write one half without clobbering the controller's update to the other. `f` sees the whole
/// register, with `buffer`'s fields in place.
fn update_buffer_half<T: Instance>(
    direction: Direction,
    endpoint: usize,
    buffer: usize,
    f: impl FnOnce(&mut pac::usb_dpram::regs::EpBufferControl),
) {
    let reg = match direction {
        Direction::In => T::dpram().ep_in_buffer_control(endpoint),
        Direction::Out => T::dpram().ep_out_buffer_control(endpoint),
    };
    let ptr = reg.as_ptr() as *mut u16;
    // SAFETY: `buffer` is 0 or 1, and the register has two aligned 16-bit halves.
    let half: pac::common::Reg<u16, pac::common::RW> = unsafe { pac::common::Reg::from_ptr(ptr.add(buffer)) };
    let shift = 16 * buffer;
    half.modify(|w| {
        let mut value = pac::usb_dpram::regs::EpBufferControl(u32::from(*w) << shift);
        f(&mut value);
        *w = (value.0 >> shift) as u16;
    });
}

fn reset_double_buffered_in<T: Instance>(cs: CriticalSection, index: usize) {
    update_buffer_half::<T>(Direction::In, index, 0, |w| {
        w.0 = 0;
        w.set_reset(true);
    });
    update_buffer_half::<T>(Direction::In, index, 1, |w| w.0 = 0);
    let next = EP_IN_NEXT_BUF.borrow(cs);
    next.set(next.get() & !(1 << index));
}

fn reset_double_buffered_out<T: Instance>(cs: CriticalSection, index: usize, max_packet_size: u16, armed: bool) {
    for buffer in 0..2 {
        update_buffer_half::<T>(Direction::Out, index, buffer, |w| {
            w.0 = 0;
            w.set_reset(buffer == 0);
            w.set_pid(buffer, buffer == 1);
            w.set_length(buffer, max_packet_size);
        });
    }
    if armed {
        cortex_m::asm::delay(12);
        for buffer in 0..2 {
            update_buffer_half::<T>(Direction::Out, index, buffer, |w| w.set_available(buffer, true));
        }
    }
    let next = EP_OUT_NEXT_BUF.borrow(cs);
    next.set(next.get() & !(1 << index));
}

fn next_buf(cs: CriticalSection, next: &Mutex<Cell<u16>>, index: usize) -> usize {
    (next.borrow(cs).get() >> index) as usize & 1
}

fn toggle_next_buf(cs: CriticalSection, next: &Mutex<Cell<u16>>, index: usize) {
    let next = next.borrow(cs);
    next.set(next.get() ^ (1 << index));
}

fn arm_buffer_half<T: Instance>(direction: Direction, index: usize, buffer: usize, len: u16, iso_stride: Option<u16>) {
    let is_in = direction == Direction::In;
    let fill = |w: &mut pac::usb_dpram::regs::EpBufferControl| {
        // Keep a pending buffer select reset: the controller only acts on it with the next
        // packet, and clears it then.
        let reset = w.reset();
        w.0 = 0;
        w.set_reset(reset);
        // Isochronous data is always DATA0.
        w.set_pid(buffer, buffer == 1 && iso_stride.is_none());
        w.set_length(buffer, len);
        w.set_full(buffer, is_in);
        // The controller clears the isochronous offset on write-back.
        if let (1, Some(stride)) = (buffer, iso_stride) {
            w.set_double_buffer_iso_offset(pac::usb_dpram::vals::EpBufferControlDoubleBufferIsoOffset::from_bits(
                (stride / ISO_MIN_STRIDE).trailing_zeros() as u8,
            ));
        }
    };
    update_buffer_half::<T>(direction, index, buffer, fill);
    cortex_m::asm::delay(12);
    update_buffer_half::<T>(direction, index, buffer, |w| {
        fill(w);
        w.set_available(buffer, true);
    });
}

struct OutXfer {
    buf_ptr: *mut u8,
    buf_len: usize,
    total: usize,
    max_packet_size: u16,
    dpram_addr: u16,
    dpram_len: u16,
    rearm_always: bool,
    double: bool,
    /// Isochronous: the transfer is one packet, never merged with the next service interval's.
    one_packet: bool,
    result: Option<Result<usize, EndpointError>>,
}

// SAFETY: `OutXfer` is only kept active while the owning future holds `&mut [u8]`
// and is cleared by `OutXferGuard` on drop inside a critical section.
unsafe impl Send for OutXfer {}

impl OutXfer {
    const EMPTY: Self = Self {
        buf_ptr: core::ptr::null_mut(),
        buf_len: 0,
        total: 0,
        max_packet_size: 0,
        dpram_addr: 0,
        dpram_len: 0,
        rearm_always: false,
        double: false,
        one_packet: false,
        result: Some(Ok(0)),
    };

    fn active(&mut self) -> Option<&mut Self> {
        (!self.buf_ptr.is_null()).then_some(self)
    }

    fn clear(&mut self) {
        self.buf_ptr = core::ptr::null_mut();
    }

    fn new(
        buf: &mut [u8],
        max_packet_size: u16,
        dpram_addr: u16,
        dpram_len: u16,
        rearm_always: bool,
        double: bool,
        one_packet: bool,
    ) -> Self {
        Self {
            buf_ptr: buf.as_mut_ptr(),
            buf_len: buf.len(),
            total: 0,
            max_packet_size,
            dpram_addr,
            dpram_len,
            rearm_always,
            double,
            one_packet,
            result: None,
        }
    }

    fn service<T: Instance>(&mut self, cs: CriticalSection, index: usize) -> bool {
        while self.result.is_none() {
            let val = T::dpram().ep_out_buffer_control(index).read();
            let buffer = if self.double {
                next_buf(cs, &EP_OUT_NEXT_BUF, index)
            } else {
                0
            };
            // stay parked while stalled, otherwise the re-arm would clear the stall.
            if val.stall() || val.available(buffer) || (self.double && !val.full(buffer)) {
                return false;
            }
            if self.on_packet::<T>(cs, index, val, buffer) {
                return true;
            }
            if !self.double {
                return false;
            }
        }
        false
    }

    fn on_packet<T: Instance>(
        &mut self,
        cs: CriticalSection,
        index: usize,
        val: pac::usb_dpram::regs::EpBufferControl,
        buffer: usize,
    ) -> bool {
        let rx_len = val.length(buffer) as usize;
        let chunk_len = (self.buf_len - self.total).min(self.max_packet_size as usize);
        if rx_len > chunk_len {
            self.result = Some(Err(EndpointError::BufferOverflow));
            return true;
        }

        // SAFETY: `self.buf_ptr..self.buf_ptr + self.buf_len` is borrowed for the lifetime
        // of the active transfer future, and `self.total + rx_len <= self.buf_len`.
        let dst = unsafe { slice::from_raw_parts_mut(self.buf_ptr.add(self.total), rx_len) };
        EndpointBuffer::<T>::new(self.dpram_addr + 64 * buffer as u16, self.dpram_len).read(dst);
        self.total += rx_len;

        let ended = self.one_packet || rx_len < self.max_packet_size as usize || self.total == self.buf_len;
        if self.double {
            arm_buffer_half::<T>(Direction::Out, index, buffer, self.max_packet_size, None);
            toggle_next_buf(cs, &EP_OUT_NEXT_BUF, index);
        } else if self.rearm_always || !ended {
            arm_ep_out_buffer::<T>(index, !val.pid(0), self.max_packet_size);
        }

        if ended {
            self.result = Some(Ok(self.total));
            true
        } else {
            false
        }
    }
}

struct OutXferGuard(usize);

impl Drop for OutXferGuard {
    fn drop(&mut self) {
        critical_section::with(|cs| {
            EP_OUT_XFERS.borrow(cs).borrow_mut()[self.0].clear();
        });
    }
}

struct InXfer {
    buf_ptr: *const u8,
    buf_len: usize,
    offset: usize,
    send_zlp: bool,
    max_packet_size: u16,
    dpram_addr: u16,
    dpram_len: u16,
    wait_last_complete: bool,
    double: bool,
    done: bool,
    error: Option<EndpointDisabledError>,
}

// SAFETY: `InXfer` is only kept active while the owning future holds `&[u8]`
// and is cleared by `InXferGuard` on drop inside a critical section.
unsafe impl Send for InXfer {}

impl InXfer {
    const EMPTY: Self = Self {
        buf_ptr: core::ptr::null(),
        buf_len: 0,
        offset: 0,
        send_zlp: false,
        max_packet_size: 0,
        dpram_addr: 0,
        dpram_len: 0,
        wait_last_complete: false,
        double: false,
        done: false,
        error: None,
    };

    fn active(&mut self) -> Option<&mut Self> {
        (!self.buf_ptr.is_null()).then_some(self)
    }

    fn clear(&mut self) {
        self.buf_ptr = core::ptr::null();
    }

    fn has_more(&self) -> bool {
        self.offset < self.buf_len || self.send_zlp
    }

    fn service<T: Instance>(&mut self, cs: CriticalSection, index: usize) -> bool {
        if self.done || self.error.is_some() {
            return false;
        }
        if !self.double {
            let val = T::dpram().ep_in_buffer_control(index).read();
            // stay parked while stalled, otherwise the re-arm would clear the stall.
            return !val.available(0) && !val.stall() && self.on_packet::<T>(index, val);
        }
        // Done once the last packet is queued.
        while self.has_more() {
            let val = T::dpram().ep_in_buffer_control(index).read();
            let buffer = next_buf(cs, &EP_IN_NEXT_BUF, index);
            if val.stall() || val.available(buffer) {
                return false;
            }
            let chunk_len = (self.buf_len - self.offset).min(self.max_packet_size as usize);
            // SAFETY: `self.buf_ptr..self.buf_ptr + self.buf_len` is borrowed for the lifetime
            // of the active transfer future.
            let chunk = unsafe { slice::from_raw_parts(self.buf_ptr.add(self.offset), chunk_len) };
            let iso = T::dpram().ep_in_control(index - 1).read().endpoint_type()
                == pac::usb_dpram::vals::EpControlEndpointType::Isochronous;
            let iso_stride = iso.then(|| iso_stride(self.max_packet_size));
            let stride = iso_stride.unwrap_or(DOUBLE_BUFFER_STRIDE);
            EndpointBuffer::<T>::new(self.dpram_addr + stride * buffer as u16, self.dpram_len).write(chunk);
            arm_buffer_half::<T>(Direction::In, index, buffer, chunk_len as u16, iso_stride);
            toggle_next_buf(cs, &EP_IN_NEXT_BUF, index);
            self.offset += chunk_len;
            self.send_zlp &= chunk_len != 0;
        }
        self.done = true;
        true
    }

    fn on_packet<T: Instance>(&mut self, index: usize, val: pac::usb_dpram::regs::EpBufferControl) -> bool {
        if self.done || self.error.is_some() {
            return false;
        }

        if self.offset < self.buf_len {
            let chunk_len = (self.buf_len - self.offset).min(self.max_packet_size as usize);
            // SAFETY: `self.buf_ptr..self.buf_ptr + self.buf_len` is borrowed for the lifetime
            // of the active transfer future.
            let chunk = unsafe { slice::from_raw_parts(self.buf_ptr.add(self.offset), chunk_len) };
            EndpointBuffer::<T>::new(self.dpram_addr, self.dpram_len).write(chunk);
            self.offset += chunk_len;
            arm_ep_in_buffer::<T>(index, next_in_pid::<T>(index, val), chunk_len as u16);

            if !self.wait_last_complete && !self.has_more() {
                self.done = true;
                return true;
            }
            false
        } else if self.send_zlp {
            self.send_zlp = false;
            arm_ep_in_buffer::<T>(index, next_in_pid::<T>(index, val), 0);

            if !self.wait_last_complete {
                self.done = true;
                return true;
            }
            false
        } else {
            self.done = true;
            true
        }
    }
}

struct InXferGuard(usize);

impl Drop for InXferGuard {
    fn drop(&mut self) {
        critical_section::with(|cs| {
            EP_IN_XFERS.borrow(cs).borrow_mut()[self.0].clear();
        });
    }
}

/// Disarm a cancelled isochronous IN packet.
struct IsoInDisarm<T: Instance>(usize, PhantomData<T>);

impl<T: Instance> Drop for IsoInDisarm<T> {
    fn drop(&mut self) {
        T::dpram().ep_in_buffer_control(self.0).write(|w| w.0 = 0);
    }
}

fn arm_ep_out_buffer<T: Instance>(index: usize, pid: bool, len: u16) {
    let bufcontrol = T::dpram().ep_out_buffer_control(index);
    bufcontrol.write(|w| {
        w.set_length(0, len);
        w.set_pid(0, pid);
    });
    cortex_m::asm::delay(12);
    bufcontrol.write(|w| {
        w.set_length(0, len);
        w.set_pid(0, pid);
        w.set_available(0, true);
    });
}

/// PID of the next packet of a single-buffered IN endpoint, whose last one used `val`'s PID.
/// Isochronous packets are always DATA0 at full speed.
fn next_in_pid<T: Instance>(index: usize, val: pac::usb_dpram::regs::EpBufferControl) -> bool {
    let iso = index != 0
        && T::dpram().ep_in_control(index - 1).read().endpoint_type()
            == pac::usb_dpram::vals::EpControlEndpointType::Isochronous;
    !iso && !val.pid(0)
}

fn arm_ep_in_buffer<T: Instance>(index: usize, pid: bool, len: u16) {
    let bufcontrol = T::dpram().ep_in_buffer_control(index);
    bufcontrol.write(|w| {
        w.set_length(0, len);
        w.set_pid(0, pid);
        w.set_full(0, true);
    });
    cortex_m::asm::delay(12);
    bufcontrol.write(|w| {
        w.set_length(0, len);
        w.set_pid(0, pid);
        w.set_full(0, true);
        w.set_available(0, true);
    });
}

struct EndpointBuffer<T: Instance> {
    addr: u16,
    len: u16,
    _phantom: PhantomData<T>,
}

impl<T: Instance> EndpointBuffer<T> {
    const fn new(addr: u16, len: u16) -> Self {
        Self {
            addr,
            len,
            _phantom: PhantomData,
        }
    }

    fn read(&mut self, buf: &mut [u8]) {
        assert!(buf.len() <= self.len as usize);
        compiler_fence(Ordering::SeqCst);
        let mem = unsafe { slice::from_raw_parts(EP_MEMORY.add(self.addr as _), buf.len()) };
        buf.copy_from_slice(mem);
        compiler_fence(Ordering::SeqCst);
    }

    fn write(&mut self, buf: &[u8]) {
        assert!(buf.len() <= self.len as usize);
        compiler_fence(Ordering::SeqCst);
        let mem = unsafe { slice::from_raw_parts_mut(EP_MEMORY.add(self.addr as _), buf.len()) };
        mem.copy_from_slice(buf);
        compiler_fence(Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
struct EndpointData {
    ep_type: EndpointType, // only valid if used
    max_packet_size: u16,
    used: bool,
}

impl EndpointData {
    const fn new() -> Self {
        Self {
            ep_type: EndpointType::Bulk,
            max_packet_size: 0,
            used: false,
        }
    }
}

/// RP2040 USB driver handle.
pub struct Driver<'d, T: Instance> {
    phantom: PhantomData<&'d mut T>,
    ep_in: [EndpointData; EP_COUNT],
    ep_out: [EndpointData; EP_COUNT],
    ep_mem_free: u16, // first free address in EP mem, in bytes.
    // Free space between isochronous buffers: address, length.
    ep_mem_gap: (u16, u16),
}

impl<'d, T: Instance> Driver<'d, T> {
    /// Create a new USB driver.
    pub fn new(_usb: Peri<'d, T>, _irq: impl Binding<T::Interrupt, InterruptHandler<T>>) -> Self {
        let regs = T::regs();

        // Reset the peripheral: zeroing its registers by hand would clear RP235x's `LINESTATE_TUNING`,
        // whose reset value enables controller fixes (RP2350 datasheet 12.7.2). Keep the interrupt off
        // until the reset is done, so the handler cannot touch the block while it is held in reset.
        T::Interrupt::disable();
        pac::RESETS.reset().write_set(|w| w.set_usbctrl(true));
        pac::RESETS.reset().write_clear(|w| w.set_usbctrl(true));
        while !pac::RESETS.reset_done().read().usbctrl() {}

        // DPRAM is outside the peripheral reset, so clear the control area by hand.
        unsafe {
            let p = EP_MEMORY as *mut u32;
            for i in 0..0x100 / 4 {
                p.add(i).write_volatile(0)
            }
        }

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        regs.usb_muxing().write(|w| {
            w.set_to_phy(true);
            w.set_softcon(true);
        });
        regs.usb_pwr().write(|w| {
            w.set_vbus_detect(true);
            w.set_vbus_detect_override_en(true);
        });
        regs.main_ctrl().write(|w| {
            w.set_controller_en(true);
        });

        // Initialize the bus so that it signals that power is available
        BUS_WAKER.wake();

        Self {
            phantom: PhantomData,
            ep_in: [EndpointData::new(); EP_COUNT],
            ep_out: [EndpointData::new(); EP_COUNT],
            ep_mem_free: 0x180, // data buffer region
            ep_mem_gap: (0, 0),
        }
    }

    fn alloc_endpoint<D: Dir>(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        buffers: u8,
    ) -> Result<Endpoint<'d, T, D>, driver::EndpointAllocError> {
        trace!(
            "allocating type={:?} mps={:?} interval={:?}, dir={:?}",
            ep_type,
            max_packet_size,
            interval,
            D::dir()
        );

        let alloc = match D::dir() {
            Direction::Out => &mut self.ep_out,
            Direction::In => &mut self.ep_in,
        };

        let index = if let Some(addr) = ep_addr {
            // Use the specified endpoint address
            let requested_index = addr.index();
            if requested_index == 0 || requested_index >= EP_COUNT {
                return Err(EndpointAllocError);
            }
            if alloc[requested_index].used {
                return Err(EndpointAllocError);
            }
            Some((requested_index, &mut alloc[requested_index]))
        } else {
            // Find any available endpoint
            alloc.iter_mut().enumerate().find(|(i, ep)| {
                if *i == 0 {
                    return false; // reserved for control pipe
                }
                !ep.used
            })
        };

        let (index, ep) = index.ok_or(EndpointAllocError)?;
        assert!(!ep.used);

        // as per datasheet, the maximum buffer size is 64, except for isochronous
        // endpoints, which are allowed to be up to 1023 bytes.
        if (ep_type != EndpointType::Isochronous && max_packet_size > 64) || max_packet_size > 1023 {
            warn!("max_packet_size too high: {}", max_packet_size);
            return Err(EndpointAllocError);
        }

        // `buffers` is a hint: only FS-size bulk and isochronous IN get a second buffer.
        let double_buffered = buffers >= 2
            && match ep_type {
                EndpointType::Bulk => matches!(max_packet_size, 8 | 16 | 32 | 64),
                EndpointType::Isochronous => D::dir() == Direction::In,
                _ => false,
            };

        // ep mem addrs must be 64-byte aligned, so there's no point in trying
        // to allocate smaller chunks to save memory.
        let len = max_packet_size.div_ceil(64) * 64;
        // Isochronous buffer 1 is 128, 256, 512 or 1024 bytes after buffer 0.
        let iso = double_buffered && ep_type == EndpointType::Isochronous;
        let stride = if iso { iso_stride(max_packet_size) } else { len };
        let gap = stride - len;
        let total_len = if double_buffered { stride + len } else { len };

        let (gap_addr, gap_len) = self.ep_mem_gap;
        let addr = if !double_buffered && len <= gap_len {
            self.ep_mem_gap = (gap_addr + len, gap_len - len);
            gap_addr
        } else {
            let addr = self.ep_mem_free;
            if addr + total_len > EP_MEMORY_SIZE as u16 {
                warn!("Endpoint memory full");
                return Err(EndpointAllocError);
            }
            self.ep_mem_free += total_len;
            if gap > gap_len {
                self.ep_mem_gap = (addr + len, gap);
            }
            addr
        };

        let buf = EndpointBuffer {
            addr,
            len,
            _phantom: PhantomData,
        };

        trace!("  index={} addr={} len={}", index, buf.addr, buf.len);

        ep.ep_type = ep_type;
        ep.used = true;
        ep.max_packet_size = max_packet_size;

        let ep_type_reg = match ep_type {
            EndpointType::Bulk => pac::usb_dpram::vals::EpControlEndpointType::Bulk,
            EndpointType::Control => pac::usb_dpram::vals::EpControlEndpointType::Control,
            EndpointType::Interrupt => pac::usb_dpram::vals::EpControlEndpointType::Interrupt,
            EndpointType::Isochronous => pac::usb_dpram::vals::EpControlEndpointType::Isochronous,
        };

        match D::dir() {
            Direction::Out => T::dpram().ep_out_control(index - 1).write(|w| {
                w.set_enable(false);
                w.set_buffer_address(addr);
                w.set_interrupt_per_buff(true);
                w.set_double_buffered(double_buffered);
                w.set_endpoint_type(ep_type_reg);
            }),
            Direction::In => T::dpram().ep_in_control(index - 1).write(|w| {
                w.set_enable(false);
                w.set_buffer_address(addr);
                w.set_interrupt_per_buff(true);
                w.set_double_buffered(double_buffered);
                w.set_endpoint_type(ep_type_reg);
            }),
        }

        Ok(Endpoint {
            _phantom: PhantomData,
            info: EndpointInfo::new(
                EndpointAddress::from_parts(index, D::dir()),
                ep_type,
                max_packet_size,
                interval,
            ),
            buf,
        })
    }
}

/// USB interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _uart: PhantomData<T>,
}

fn notify_endpoints(mut pending: u32) {
    while pending != 0 {
        let bit = pending.trailing_zeros() as usize;
        pending &= pending - 1;
        let wakers = if bit & 1 == 0 { &EP_IN_WAKERS } else { &EP_OUT_WAKERS };
        wakers[bit / 2].wake();
    }
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let regs = T::regs();
        //let x = regs.istr().read().0;
        //trace!("USB IRQ: {:08x}", x);

        let ints = regs.ints().read();

        if ints.bus_reset() {
            regs.inte().write_clear(|w| w.set_bus_reset(true));
            let mut notify = 0;
            critical_section::with(|cs| {
                let mut in_xfers = EP_IN_XFERS.borrow(cs).borrow_mut();
                for (i, slot) in in_xfers.iter_mut().enumerate() {
                    if let Some(xfer) = slot.active() {
                        if !xfer.done && xfer.error.is_none() {
                            xfer.error = Some(EndpointDisabledError);
                        }
                        notify |= 1 << (2 * i);
                    }
                }
                let mut out_xfers = EP_OUT_XFERS.borrow(cs).borrow_mut();
                for (i, slot) in out_xfers.iter_mut().enumerate() {
                    if let Some(xfer) = slot.active() {
                        if xfer.result.is_none() {
                            xfer.result = Some(Err(EndpointError::Disabled));
                        }
                        notify |= 2 << (2 * i);
                    }
                }
            });
            notify_endpoints(notify);
            BUS_WAKER.wake();
        }
        if ints.dev_resume_from_host() {
            regs.inte().write_clear(|w| w.set_dev_resume_from_host(true));
            BUS_WAKER.wake();
        }
        if ints.dev_suspend() {
            regs.inte().write_clear(|w| w.set_dev_suspend(true));
            BUS_WAKER.wake();
        }
        if ints.setup_req() {
            regs.inte().write_clear(|w| w.set_setup_req(true));
            // Disarm EP0.
            T::dpram().ep_in_buffer_control(0).write(|w| w.set_pid(0, false));
            T::dpram().ep_out_buffer_control(0).write(|w| w.set_pid(0, false));
            EP_IN_WAKERS[0].wake();
            EP_OUT_WAKERS[0].wake();
        }

        if ints.buff_status() {
            let s = regs.buff_status().read();
            regs.buff_status().write_value(s);

            let sie_status = regs.sie_status().read();
            let ep0_aborted = sie_status.setup_rec() || sie_status.bus_reset();
            let mut notify = 0;

            critical_section::with(|cs| {
                let mut in_xfers = EP_IN_XFERS.borrow(cs).borrow_mut();
                let mut out_xfers = EP_OUT_XFERS.borrow(cs).borrow_mut();

                let stalled = EP_STALLED.borrow(cs).get();
                for i in 0..EP_COUNT {
                    if s.ep_in(i) && stalled & stalled_mask(i, Direction::In) != 0 {
                        T::dpram().ep_in_buffer_control(i).write(|w| w.set_stall(true));
                    } else if s.ep_in(i) {
                        if i == 0 && ep0_aborted {
                            if let Some(xfer) = in_xfers[0].active()
                                && !xfer.done
                                && xfer.error.is_none()
                            {
                                xfer.error = Some(EndpointDisabledError);
                            }
                            notify |= 1;
                        } else if let Some(xfer) = in_xfers[i].active() {
                            if i > 0 && !T::dpram().ep_in_control(i - 1).read().enable() {
                                xfer.error = Some(EndpointDisabledError);
                                notify |= 1 << (2 * i);
                            } else if xfer.service::<T>(cs, i) {
                                notify |= 1 << (2 * i);
                            }
                        } else {
                            notify |= 1 << (2 * i);
                        }
                    }

                    if s.ep_out(i) && stalled & stalled_mask(i, Direction::Out) != 0 {
                        T::dpram().ep_out_buffer_control(i).write(|w| w.set_stall(true));
                    } else if s.ep_out(i) {
                        if i == 0 && ep0_aborted {
                            if let Some(xfer) = out_xfers[0].active()
                                && xfer.result.is_none()
                            {
                                xfer.result = Some(Err(EndpointError::Disabled));
                            }
                            notify |= 2;
                        } else if let Some(xfer) = out_xfers[i].active() {
                            if i > 0 && !T::dpram().ep_out_control(i - 1).read().enable() {
                                xfer.result = Some(Err(EndpointError::Disabled));
                                notify |= 2 << (2 * i);
                            } else if xfer.service::<T>(cs, i) {
                                notify |= 2 << (2 * i);
                            }
                        } else {
                            notify |= 2 << (2 * i);
                        }
                    }
                }
            });
            notify_endpoints(notify);
        }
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
        self.alloc_endpoint(
            config.ep_type,
            config.addr,
            config.max_packet_size,
            config.interval,
            config.buffers,
        )
    }

    fn alloc_endpoint_out(&mut self, config: &EndpointConfig) -> Result<Self::EndpointOut, driver::EndpointAllocError> {
        self.alloc_endpoint(
            config.ep_type,
            config.addr,
            config.max_packet_size,
            config.interval,
            config.buffers,
        )
    }

    fn start(self, control_max_packet_size: u16) -> Self::Bus {
        let regs = T::regs();
        regs.inte().write(|w| {
            w.set_bus_reset(true);
            w.set_buff_status(true);
            w.set_dev_resume_from_host(true);
            w.set_dev_suspend(true);
            w.set_setup_req(true);
        });
        regs.int_ep_ctrl().write(|w| {
            w.set_int_ep_active(0xFFFE); // all EPs
        });
        regs.sie_ctrl().write(|w| {
            w.set_ep0_int_1buf(true);
            w.set_pullup_en(true);
        });

        trace!("enabled");

        Bus {
            phantom: PhantomData,
            inited: false,
            ep_out: self.ep_out,
            control_max_packet_size,
        }
    }
}

/// Enables the bus event interrupts that `on_interrupt` masks when they fire, and the SETUP one.
fn rearm_bus_irqs<T: Instance>() {
    T::regs().inte().write_set(|w| {
        w.set_bus_reset(true);
        w.set_dev_resume_from_host(true);
        w.set_dev_suspend(true);
        w.set_setup_req(true);
    });
}

/// Set or clear the STALL handshake of an endpoint.
///
/// `max_packet_size` is the max packet size of the endpoint, used to re-arm the buffer
/// of an OUT endpoint when the stall is cleared. It is ignored for IN endpoints.
///
/// Shared by `Bus::endpoint_set_stalled` and `Endpoint::set_stalled`, so that a class
/// driver can halt its own endpoint without access to the bus.
fn set_endpoint_stalled<T: Instance>(ep_addr: EndpointAddress, max_packet_size: u16, stalled: bool) {
    let n = ep_addr.index();

    if n == 0 {
        T::regs().ep_stall_arm().modify(|w| {
            if ep_addr.is_in() {
                w.set_ep0_in(stalled);
            } else {
                w.set_ep0_out(stalled);
            }
        });
    }

    let ctrl = if ep_addr.is_in() {
        T::dpram().ep_in_buffer_control(n)
    } else {
        T::dpram().ep_out_buffer_control(n)
    };

    if n != 0 {
        mark_stalled(ep_addr, stalled);
    }

    if n != 0 && is_double_buffered::<T>(ep_addr) {
        critical_section::with(|cs| {
            with_aborted_double_buffer::<T>(ep_addr, || {
                if stalled {
                    // Flush both halves before exposing STALL to the controller.
                    update_buffer_half::<T>(ep_addr.direction(), n, 0, |w| {
                        w.0 = 0;
                        w.set_stall(true);
                    });
                    update_buffer_half::<T>(ep_addr.direction(), n, 1, |w| w.0 = 0);
                } else {
                    match ep_addr.direction() {
                        Direction::In => reset_double_buffered_in::<T>(cs, n),
                        Direction::Out => reset_double_buffered_out::<T>(cs, n, max_packet_size, true),
                    }
                }
            });
        });
        // A transfer in progress continues once the halt is cleared, as with one buffer.
        let wakers = if ep_addr.is_in() { &EP_IN_WAKERS } else { &EP_OUT_WAKERS };
        wakers[n].wake();
        return;
    }

    match (stalled, ep_addr.direction()) {
        // write, not modify: clears AVAILABLE so an in-flight packet can't complete instead of stalling.
        (true, _) => ctrl.write(|w| w.set_stall(true)),

        // the control pipe resets EP0's toggle on every SETUP, so only drop the stall.
        (false, _) if n == 0 => ctrl.modify(|w| w.set_stall(false)),

        // clearing a halt resets the toggle to DATA0, but PID is flipped before use.
        (false, Direction::In) => ctrl.write(|w| w.set_pid(0, true)),

        // same, plus re-arm the buffer that stalling un-armed.
        (false, Direction::Out) => arm_ep_out_buffer::<T>(n, false, max_packet_size),
    }

    let wakers = if ep_addr.is_in() { &EP_IN_WAKERS } else { &EP_OUT_WAKERS };
    wakers[n].wake();
}

/// Get whether the STALL handshake is set on an endpoint.
fn is_endpoint_stalled<T: Instance>(ep_addr: EndpointAddress) -> bool {
    let n = ep_addr.index();

    let ctrl = if ep_addr.is_in() {
        T::dpram().ep_in_buffer_control(n)
    } else {
        T::dpram().ep_out_buffer_control(n)
    };

    ctrl.read().stall()
        || (n != 0
            && critical_section::with(|cs| EP_STALLED.borrow(cs).get() & stalled_mask(n, ep_addr.direction()) != 0))
}

/// Type representing the RP USB bus.
pub struct Bus<'d, T: Instance> {
    phantom: PhantomData<&'d mut T>,
    ep_out: [EndpointData; EP_COUNT],
    inited: bool,
    control_max_packet_size: u16,
}

impl<'d, T: Instance> driver::Bus for Bus<'d, T> {
    async fn poll(&mut self) -> Event {
        poll_fn(move |cx| {
            BUS_WAKER.register(cx.waker());
            EP_OUT_WAKERS[0].register(cx.waker());

            // TODO: implement VBUS detection.
            if !self.inited {
                self.inited = true;
                return Poll::Ready(Event::PowerDetected);
            }

            let regs = T::regs();
            let siestatus = regs.sie_status().read();
            let intrstatus = regs.intr().read();

            if siestatus.resume() || intrstatus.dev_resume_from_host() {
                regs.sie_status().write(|w| w.set_resume(true));
                return Poll::Ready(Event::Resume);
            }

            if siestatus.bus_reset() {
                regs.sie_status().write(|w| {
                    w.set_bus_reset(true);
                    w.set_setup_rec(true);
                    // clear a suspend latched before the reset, else the next poll reports a
                    // spurious Suspend and embassy-usb waits for a resume that never comes.
                    w.set_suspended(true);
                });
                regs.buff_status().write(|w| w.0 = 0xFFFF_FFFF);
                regs.addr_endp().write(|w| w.set_address(0));

                for i in 1..EP_COUNT {
                    T::dpram().ep_in_control(i - 1).modify(|w| w.set_enable(false));
                    T::dpram().ep_out_control(i - 1).modify(|w| w.set_enable(false));
                }

                critical_section::with(|cs| {
                    let mut in_xfers = EP_IN_XFERS.borrow(cs).borrow_mut();
                    for xfer in in_xfers.iter_mut().skip(1).filter_map(InXfer::active) {
                        if !xfer.done && xfer.error.is_none() {
                            xfer.error = Some(EndpointDisabledError);
                        }
                    }
                    let mut out_xfers = EP_OUT_XFERS.borrow(cs).borrow_mut();
                    for xfer in out_xfers.iter_mut().skip(1).filter_map(OutXfer::active) {
                        if xfer.result.is_none() {
                            xfer.result = Some(Err(EndpointError::Disabled));
                        }
                    }
                });

                for w in &EP_IN_WAKERS {
                    w.wake()
                }
                for w in &EP_OUT_WAKERS {
                    w.wake()
                }
                return Poll::Ready(Event::Reset(Speed::Full));
            }

            if siestatus.suspended() && intrstatus.dev_suspend() {
                regs.sie_status().write(|w| w.set_suspended(true));
                return Poll::Ready(Event::Suspend);
            }

            // Bus events come first: a reset or suspend makes a SETUP received before it stale.
            if siestatus.setup_rec() {
                let mut buf = [0; 8];
                EndpointBuffer::<T>::new(0, 8).read(&mut buf);
                regs.sie_status().write(|w| w.set_setup_rec(true));

                // set PID to 0, so (after toggling) first DATA is PID 1
                T::dpram().ep_in_buffer_control(0).write(|w| w.set_pid(0, false));
                T::dpram().ep_out_buffer_control(0).write(|w| w.set_pid(0, false));

                trace!("SETUP read ok");
                // The control request that follows does not poll the bus, so a reset or suspend during
                // it must wake the stage through its interrupt. Arm them here too: only the path below
                // used to, because the control pipe was polled after the bus.
                rearm_bus_irqs::<T>();
                return Poll::Ready(Event::Setup(buf));
            }

            // no pending event. Reenable all irqs, including the one for SETUP.
            rearm_bus_irqs::<T>();
            Poll::Pending
        })
        .await
    }

    async fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        set_endpoint_stalled::<T>(ep_addr, self.ep_out[ep_addr.index()].max_packet_size, stalled);
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        is_endpoint_stalled::<T>(ep_addr)
    }

    async fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        trace!("set_enabled {:?} {}", ep_addr, enabled);
        if ep_addr.index() == 0 {
            return;
        }

        let n = ep_addr.index();
        let double_buffered = is_double_buffered::<T>(ep_addr);
        mark_stalled(ep_addr, false);
        match ep_addr.direction() {
            Direction::In => {
                critical_section::with(|cs| {
                    if double_buffered {
                        with_aborted_double_buffer::<T>(ep_addr, || reset_double_buffered_in::<T>(cs, n));
                        T::dpram().ep_in_control(n - 1).modify(|w| w.set_enable(enabled));
                    } else {
                        T::dpram().ep_in_control(n - 1).modify(|w| w.set_enable(enabled));
                        T::dpram().ep_in_buffer_control(n).write(|w| {
                            w.set_pid(0, true); // first packet is DATA0, but PID is flipped before
                        });
                    }
                    abort_active_transfer(cs, ep_addr);
                });
                EP_IN_WAKERS[n].wake();
            }
            Direction::Out => {
                critical_section::with(|cs| {
                    if double_buffered {
                        with_aborted_double_buffer::<T>(ep_addr, || {
                            reset_double_buffered_out::<T>(cs, n, self.ep_out[n].max_packet_size, enabled)
                        });
                        T::dpram().ep_out_control(n - 1).modify(|w| w.set_enable(enabled));
                    } else {
                        T::dpram().ep_out_control(n - 1).modify(|w| w.set_enable(enabled));
                        arm_ep_out_buffer::<T>(n, false, self.ep_out[n].max_packet_size);
                    }
                    abort_active_transfer(cs, ep_addr);
                });
                EP_OUT_WAKERS[n].wake();
            }
        }
    }

    fn endpoint_is_enabled(&mut self, ep_addr: EndpointAddress) -> bool {
        let n = ep_addr.index();
        if n == 0 {
            return true;
        }
        match ep_addr.direction() {
            Direction::In => T::dpram().ep_in_control(n - 1).read().enable(),
            Direction::Out => T::dpram().ep_out_control(n - 1).read().enable(),
        }
    }

    async fn enable(&mut self) {}

    async fn disable(&mut self) {}

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        // SIE_CTRL.RESUME ("Device: Remote wakeup. Device can initiate its own
        // resume after suspend") is self-clearing per the RP2040 datasheet
        // (pico-sdk: USB_SIE_CTRL_RESUME access type "SC"): the controller
        // drives the resume signaling on the bus by itself, so a single write
        // is sufficient.
        //
        // This returns once signaling is initiated rather than waiting for it
        // to finish. That is safe because a full-speed device only transmits
        // in response to host tokens: endpoints armed while the bus is still
        // resuming simply wait until the host restarts polling. Callers must
        // only invoke this while suspended with remote wakeup enabled by the
        // host, which `embassy-usb`'s `UsbDevice::remote_wakeup` guarantees;
        // calling it in any other bus state is unsupported.
        T::regs().sie_ctrl().modify(|w| w.set_resume(true));
        Ok(())
    }

    fn control_max_packet_size(&self) -> usize {
        usize::from(self.control_max_packet_size.min(64))
    }

    async fn control_data_out(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        trace!("control: data_out len={}", buf.len());
        let max_packet_size = self.control_max_packet_size.min(64);
        let immediate = critical_section::with(|cs| {
            if control_aborted::<T>() {
                trace!("control: data_out aborted");
                return Some(Err(EndpointError::Disabled));
            }
            let pid = !T::dpram().ep_out_buffer_control(0).read().pid(0);
            arm_ep_out_buffer::<T>(0, pid, max_packet_size);
            EP_OUT_XFERS.borrow(cs).borrow_mut()[0] =
                OutXfer::new(buf, max_packet_size, 0x100, 64, false, false, false);
            None
        });
        if let Some(res) = immediate {
            return res;
        }

        let _guard = OutXferGuard(0);
        poll_fn(|cx| {
            register_ep0_wakers(cx);
            if control_aborted::<T>() {
                trace!("control: data_out aborted");
                return Poll::Ready(Err(EndpointError::Disabled));
            }
            critical_section::with(|cs| {
                let mut xfers = EP_OUT_XFERS.borrow(cs).borrow_mut();
                let xfer = xfers[0].active().unwrap();
                if let Some(res) = xfer.result {
                    xfers[0].clear();
                    return Poll::Ready(res);
                }
                Poll::Pending
            })
        })
        .await
    }

    async fn control_data_in(&mut self, data: &[u8], needs_zlp: bool) -> Result<(), EndpointDisabledError> {
        trace!("control: data_in len={} zlp={}", data.len(), needs_zlp);

        let max_packet_size = (self.control_max_packet_size as usize).min(64);
        let first_len = data.len().min(max_packet_size);
        let send_zlp = needs_zlp && !data.is_empty() && data.len().is_multiple_of(max_packet_size);

        let aborted = critical_section::with(|cs| {
            if control_aborted::<T>() {
                trace!("control: data_in aborted");
                return true;
            }
            EndpointBuffer::<T>::new(0x100, 64).write(&data[..first_len]);
            let pid = !T::dpram().ep_in_buffer_control(0).read().pid(0);
            arm_ep_in_buffer::<T>(0, pid, first_len as u16);

            EP_IN_XFERS.borrow(cs).borrow_mut()[0] = InXfer {
                buf_ptr: data.as_ptr(),
                buf_len: data.len(),
                offset: first_len,
                send_zlp,
                max_packet_size: max_packet_size as u16,
                dpram_addr: 0x100,
                dpram_len: 64,
                wait_last_complete: true,
                double: false,
                done: false,
                error: None,
            };
            false
        });
        if aborted {
            return Err(EndpointDisabledError);
        }

        {
            let _guard = InXferGuard(0);
            poll_fn(|cx| {
                register_ep0_wakers(cx);
                if control_aborted::<T>() {
                    trace!("control: data_in aborted");
                    return Poll::Ready(Err(EndpointDisabledError));
                }
                critical_section::with(|cs| {
                    let mut xfers = EP_IN_XFERS.borrow(cs).borrow_mut();
                    let xfer = xfers[0].active().unwrap();
                    if let Some(err) = xfer.error {
                        xfers[0].clear();
                        return Poll::Ready(Err(err));
                    }
                    if xfer.done {
                        xfers[0].clear();
                        return Poll::Ready(Ok(()));
                    }
                    Poll::Pending
                })
            })
            .await?;
        }

        // prepare status phase right away.
        arm_ep_out_buffer::<T>(0, true, 0);

        Ok(())
    }

    async fn control_accept(&mut self) {
        trace!("control: accept");

        arm_ep_in_buffer::<T>(0, true, 0);
        let bufcontrol = T::dpram().ep_in_buffer_control(0);

        // wait for completion before returning, needed so
        // set_address() doesn't happen early.
        poll_fn(|cx| {
            register_ep0_wakers(cx);
            // accept has no error channel, returning early is enough.
            if control_aborted::<T>() {
                trace!("control: accept aborted");
                return Poll::Ready(());
            }
            if bufcontrol.read().available(0) {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
    }

    async fn control_reject(&mut self) {
        trace!("control: reject");

        let regs = T::regs();
        regs.ep_stall_arm().write_set(|w| {
            w.set_ep0_in(true);
            w.set_ep0_out(true);
        });
        T::dpram().ep_out_buffer_control(0).write(|w| w.set_stall(true));
        T::dpram().ep_in_buffer_control(0).write(|w| w.set_stall(true));
    }

    async fn control_accept_set_address(&mut self, addr: u8) {
        self.control_accept().await;

        let regs = T::regs();
        trace!("setting addr: {}", addr);
        regs.addr_endp().write(|w| w.set_address(addr))
    }
}

/// Endpoint for RP USB driver.
pub struct Endpoint<'d, T: Instance, D> {
    _phantom: PhantomData<(&'d mut T, D)>,
    info: EndpointInfo,
    buf: EndpointBuffer<T>,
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
            let val = T::dpram().ep_in_control(self.info.addr.index() - 1).read();
            if val.enable() { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
        trace!("wait_enabled IN OK");
    }

    fn is_enabled(&self) -> bool {
        let index = self.info.addr.index();
        if index == 0 {
            return true;
        }
        T::dpram().ep_in_control(index - 1).read().enable()
    }

    async fn set_stalled(&mut self, stalled: bool) {
        set_endpoint_stalled::<T>(self.info.addr, self.info.max_packet_size, stalled);
    }

    fn is_stalled(&self) -> bool {
        is_endpoint_stalled::<T>(self.info.addr)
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
            let val = T::dpram().ep_out_control(self.info.addr.index() - 1).read();
            if val.enable() { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
        trace!("wait_enabled OUT OK");
    }

    fn is_enabled(&self) -> bool {
        let index = self.info.addr.index();
        if index == 0 {
            return true;
        }
        T::dpram().ep_out_control(index - 1).read().enable()
    }

    async fn set_stalled(&mut self, stalled: bool) {
        set_endpoint_stalled::<T>(self.info.addr, self.info.max_packet_size, stalled);
    }

    fn is_stalled(&self) -> bool {
        is_endpoint_stalled::<T>(self.info.addr)
    }
}

impl<'d, T: Instance> driver::EndpointOut for Endpoint<'d, T, Out> {
    async fn read_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        trace!("READ WAITING, buf.len() = {}", buf.len());
        let index = self.info.addr.index();
        let immediate = critical_section::with(|cs| {
            if !T::dpram().ep_out_control(index - 1).read().enable() {
                return Some(Err(EndpointError::Disabled));
            }
            let double = is_double_buffered::<T>(self.info.addr);
            let mut xfer = OutXfer::new(
                buf,
                self.info.max_packet_size,
                self.buf.addr,
                self.buf.len,
                true,
                double,
                self.info.ep_type == EndpointType::Isochronous,
            );
            if xfer.service::<T>(cs, index) {
                return xfer.result;
            }
            EP_OUT_XFERS.borrow(cs).borrow_mut()[index] = xfer;
            None
        });
        if let Some(res) = immediate {
            return res;
        }

        let _guard = OutXferGuard(index);
        poll_fn(|cx| {
            EP_OUT_WAKERS[index].register(cx.waker());
            critical_section::with(|cs| {
                let mut xfers = EP_OUT_XFERS.borrow(cs).borrow_mut();
                let xfer = xfers[index].active().unwrap();
                if let Some(res) = xfer.result {
                    xfers[index].clear();
                    return Poll::Ready(res);
                }
                if !T::dpram().ep_out_control(index - 1).read().enable() {
                    xfers[index].clear();
                    return Poll::Ready(Err(EndpointError::Disabled));
                }
                Poll::Pending
            })
        })
        .await
    }
}

impl<'d, T: Instance> driver::EndpointIn for Endpoint<'d, T, In> {
    async fn write_transfer(&mut self, buf: &[u8], needs_zlp: bool) -> Result<(), EndpointError> {
        trace!("WRITE WAITING, buf.len() = {}, zlp = {}", buf.len(), needs_zlp);
        let index = self.info.addr.index();
        let max_packet_size = self.info.max_packet_size as usize;
        let double = is_double_buffered::<T>(self.info.addr);
        let is_iso = self.info.ep_type == EndpointType::Isochronous;
        // Isochronous: one packet per service interval, which `buf` must fit in.
        if is_iso && buf.len() > max_packet_size {
            return Err(EndpointError::BufferOverflow);
        }

        let needs_wait = poll_fn(|cx| {
            EP_IN_WAKERS[index].register(cx.waker());
            critical_section::with(|cs| {
                if !T::dpram().ep_in_control(index - 1).read().enable() {
                    return Poll::Ready(Err(EndpointDisabledError));
                }
                if double {
                    // Queues into whichever buffers are free; the interrupt handler fills the rest.
                    let mut xfer = InXfer {
                        buf_ptr: buf.as_ptr(),
                        buf_len: buf.len(),
                        offset: 0,
                        send_zlp: buf.is_empty() || (needs_zlp && !is_iso && buf.len().is_multiple_of(max_packet_size)),
                        max_packet_size: self.info.max_packet_size,
                        dpram_addr: self.buf.addr,
                        dpram_len: self.buf.len,
                        wait_last_complete: false,
                        double: true,
                        done: false,
                        error: None,
                    };
                    if xfer.service::<T>(cs, index) {
                        return Poll::Ready(Ok(false));
                    }
                    EP_IN_XFERS.borrow(cs).borrow_mut()[index] = xfer;
                    return Poll::Ready(Ok(true));
                }
                let val = T::dpram().ep_in_buffer_control(index).read();
                // stay parked while stalled, otherwise the write below would clear the stall.
                if val.available(0) || val.stall() {
                    return Poll::Pending;
                }

                let first_len = buf.len().min(max_packet_size);
                self.buf.write(&buf[..first_len]);
                arm_ep_in_buffer::<T>(index, next_in_pid::<T>(index, val), first_len as u16);

                // Isochronous: `needs_zlp` doesn't apply.
                let send_zlp = needs_zlp && !is_iso && !buf.is_empty() && buf.len().is_multiple_of(max_packet_size);
                // Isochronous: return once the host has collected the packet. Returning right after
                // arming would let the caller prepare its next packet at once, and the next write would then
                // hold that packet until this one is collected, a frame later than needed.
                if first_len == buf.len() && !send_zlp && !is_iso {
                    return Poll::Ready(Ok(false));
                }

                EP_IN_XFERS.borrow(cs).borrow_mut()[index] = InXfer {
                    buf_ptr: buf.as_ptr(),
                    buf_len: buf.len(),
                    offset: first_len,
                    send_zlp,
                    max_packet_size: self.info.max_packet_size,
                    dpram_addr: self.buf.addr,
                    dpram_len: self.buf.len,
                    wait_last_complete: is_iso,
                    double: false,
                    done: false,
                    error: None,
                };
                Poll::Ready(Ok(true))
            })
        })
        .await?;

        if !needs_wait {
            trace!("WRITE OK");
            return Ok(());
        }

        let _guard = InXferGuard(index);
        let disarm = (is_iso && !double).then(|| IsoInDisarm::<T>(index, PhantomData));
        poll_fn(|cx| {
            EP_IN_WAKERS[index].register(cx.waker());
            critical_section::with(|cs| {
                let mut xfers = EP_IN_XFERS.borrow(cs).borrow_mut();
                let xfer = xfers[index].active().unwrap();
                if let Some(err) = xfer.error {
                    xfers[index].clear();
                    return Poll::Ready(Err(err));
                }
                if !T::dpram().ep_in_control(index - 1).read().enable() {
                    xfers[index].clear();
                    return Poll::Ready(Err(EndpointDisabledError));
                }
                if xfer.done {
                    xfers[index].clear();
                    trace!("WRITE OK");
                    return Poll::Ready(Ok(()));
                }
                if xfer.service::<T>(cs, index) {
                    xfers[index].clear();
                    trace!("WRITE OK");
                    return Poll::Ready(Ok(()));
                }
                Poll::Pending
            })
        })
        .await?;
        core::mem::forget(disarm);
        Ok(())
    }
}

/// Tells if the transfer in progress can no longer complete, because the host abandoned it with a
/// new SETUP, reset the bus, or the bus got suspended. Without this the stage waits forever, wedging
/// the whole USB task.
fn control_aborted<T: Instance>() -> bool {
    // on_interrupt masks setup_req when it fires, and only Bus::poll re-arms it.
    T::regs().inte().write_set(|w| w.set_setup_req(true));
    let status = T::regs().sie_status().read();
    let intr = T::regs().intr().read();
    // embassy-usb holds the bus across a control transfer, so it can't spot these itself.
    // Leave the flags set, Bus::poll consumes all of them.
    status.setup_rec() || status.bus_reset() || (status.suspended() && intr.dev_suspend())
}

/// Wake on the transfer completing, a new SETUP, or a bus reset.
fn register_ep0_wakers(cx: &mut core::task::Context) {
    EP_IN_WAKERS[0].register(cx.waker());
    EP_OUT_WAKERS[0].register(cx.waker());
    BUS_WAKER.register(cx.waker());
}

#[cfg(test)]
mod tests {
    extern crate std;

    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::task::{Wake, Waker};

    use super::*;

    struct Counter {
        wakes: AtomicUsize,
        replacement: Option<Waker>,
    }

    impl Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.wakes.fetch_add(1, Ordering::Relaxed);
            if let Some(next) = &self.replacement {
                EP_OUT_WAKERS[EP_COUNT - 1].register(next);
            }
        }
    }

    #[test]
    fn sparse_notifications_survive_reregistration() {
        let last = EP_COUNT - 1;
        let counter = |replacement| {
            Arc::new(Counter {
                wakes: AtomicUsize::new(0),
                replacement,
            })
        };
        let next = counter(None);
        let first = counter(Some(Waker::from(next.clone())));
        let skipped = counter(None);
        let displaced = counter(None);
        EP_IN_WAKERS[0].register(&Waker::from(first.clone()));
        if last != 0 {
            EP_IN_WAKERS[last].register(&Waker::from(skipped.clone()));
        }
        EP_OUT_WAKERS[last].register(&Waker::from(displaced.clone()));

        notify_endpoints(0b11 | (2 << (2 * last)));
        assert_eq!(first.wakes.load(Ordering::Relaxed), 1);
        assert_eq!(skipped.wakes.load(Ordering::Relaxed), 0);
        assert_eq!(displaced.wakes.load(Ordering::Relaxed), 1);
        assert_eq!(next.wakes.load(Ordering::Relaxed), 1);
        notify_endpoints(2 << (2 * last));
        assert_eq!(displaced.wakes.load(Ordering::Relaxed), 1);
        assert_eq!(next.wakes.load(Ordering::Relaxed), 2);
    }
}
