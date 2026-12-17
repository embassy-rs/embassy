//! USB 2.0 device driver for the MCXA5xx USBHS controller.
//!
//! The MCXA5xx exposes a single Chipidea/EHCI USB-OTG core (`USB1_HS`) with an
//! integrated high-speed PHY. This driver operates that core in **device mode**
//! and forces **full speed** (12 Mbit/s) operation, which is the configuration
//! used by simple USB device classes such as HID.
//!
//! It implements the [`embassy_usb_driver`] traits so it can be used directly
//! with `embassy-usb` (e.g. the HID class).
//!
//! # Board clocking
//! The MCXA577 USBHS PHY expects the board clock tree to match the SDK/Zephyr
//! profile used by FRDM-MCXA577: over-drive voltage mode with the 24 MHz SOSC
//! crystal enabled. [`Driver::new`] returns an error if that clocking is not
//! available or if the USBPHY PLL does not lock.
//!
//! # Limitations
//! - Device mode only (no host / OTG role switching).
//! - Forced full speed; high-speed operation is not exposed.
//! - No hardware VBUS detection yet; the bus reports power detected at startup.
//! - Remote wakeup is not implemented.
//! - Isochronous endpoints and packet sizes greater than 64 bytes are not
//!   supported.
//! - One transfer descriptor in flight per endpoint direction at a time.
//!
//! # `embassy-usb-driver` contract
//! The trait obligations that a single enumeration does not exercise, and where
//! each one is met:
//! - **Bus events before SETUP**: [`Bus::poll`] drains reset/suspend/resume
//!   before it reports a SETUP packet, and is cancel-safe (an event is only
//!   consumed in the same poll that returns it). Suspend and resume always
//!   alternate and end in the real bus state.
//! - **Suspend**: aborts the control transfer in progress only. Other endpoints
//!   stay enabled and their pending transfers continue after the resume.
//! - **Aborting a control transfer**: `control_data_out`, `control_data_in`,
//!   `control_accept`, `control_reject` and `control_accept_set_address` return
//!   early on a bus reset, a suspend or a new SETUP packet (`control_aborted`),
//!   without consuming the event, so the next `poll` still reports it.
//! - **Whole data stage**: the control data methods and
//!   `read_transfer`/`write_transfer` move a whole transfer, splitting it into
//!   max-packet-size packets and ending on a short packet (or a ZLP when
//!   `needs_zlp` asks for one).
//! - **Status stage**: handled by the driver, after `control_data_in` and in
//!   `control_accept`.
//! - **Bus reset disables endpoints**: every non-control endpoint is disabled
//!   and its pending transfer fails with `EndpointError::Disabled`.
//! - **Enable/disable**: enabling clears STALL and resets the data toggle;
//!   disabling aborts the pending transfer with `EndpointError::Disabled`.
//! - **Clear halt**: clearing STALL resets the data toggle to DATA0.
//!
//! # Register access
//! MMIO register blocks come from `nxp-pac`. The local [`ehci`] module only
//! contains the EHCI DMA queue-head and transfer-descriptor RAM formats that are
//! not MMIO registers.

mod clock;
mod ehci;

use core::cell::UnsafeCell;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};
use core::task::Poll;

pub use clock::PhyConfig;
use cortex_m::asm;
use ehci::{
    DTD_BUFFER_PAGE_MASK, DTD_BUFFER_PAGE_SIZE, DTD_NEXT_TERMINATE, DTD_TOKEN_ACTIVE, DTD_TOKEN_ERROR_MASK,
    DTD_TOKEN_IOC, DTD_TOKEN_TOTAL_MASK, DTD_TOKEN_TOTAL_SHIFT, QH_CAP_IOS, QH_CAP_MAXLEN_SHIFT, QH_CAP_ZLT, QueueHead,
    TransferDescriptor,
};
use embassy_hal_internal::Peri;
use embassy_sync::waitqueue::AtomicWaker;
use embassy_usb_driver::{
    Direction, EndpointAddress, EndpointAllocError, EndpointConfig, EndpointDisabledError, EndpointError, EndpointInfo,
    EndpointType, Event, Speed, Unsupported,
};

use crate::clocks::periph_helpers::{NoConfig, UsbhsConfig};
use crate::clocks::{self, ClockError, WakeGuard};
use crate::interrupt;
use crate::interrupt::typelevel::{Binding, Interrupt};

/// USBHS device-driver configuration.
///
/// The controller is currently always placed in device mode and forced to
/// full-speed operation. The configuration carries board-specific PHY trim and
/// PLL settings so applications can use the FRDM-MCXA577 defaults or provide
/// calibrated values from their board support package.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct Config {
    /// USBHS clock-source and PHY reference divider settings.
    pub clock: UsbhsConfig,
    /// USBPHY trim and PLL settings.
    pub phy: PhyConfig,
}

impl From<PhyConfig> for Config {
    fn from(phy: PhyConfig) -> Self {
        Self { phy, ..Self::default() }
    }
}

/// Error returned while creating the USB driver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum InitError {
    /// USB clock configuration failed.
    Clock(ClockError),
    /// PHY trim or PLL configuration is outside the hardware field range.
    PhyConfig,
    /// USBPHY PLL did not lock.
    PhyPllLock,
}

impl From<ClockError> for InitError {
    fn from(err: ClockError) -> Self {
        Self::Clock(err)
    }
}

/// Number of bidirectional endpoint pairs supported (EP0..EP{N-1}).
///
/// The MCXA577 USBHS controller exposes eight bidirectional endpoint pairs.
const EP_COUNT: usize = 8;

/// Maximum packet size for a full-speed endpoint.
const FS_MAX_PACKET: u16 = 64;
const ENDPOINT_TYPE_UNALLOCATED: u8 = 0xFF;
const ALL_USBSTS: u32 = 0xFFFF_FFFF;
const ALL_ENDPOINT_BITS: u32 = 0xFFFF_FFFF;
const DEFAULT_BURST_SIZE: u32 = (0x10 << 8) | 0x10;
const ENDPOINT_WAIT_ITERS: usize = 100_000;
const ENDPOINT_FLUSH_RETRIES: usize = 8;

// The PAC exposes generated field accessors for these registers. These raw
// masks stay local to the register wrapper because ENDPTCTRL0 and ENDPTCTRL1..7
// are generated as distinct Rust types, while the driver indexes them uniformly.
const USBCMD_RS: u32 = 1 << 0;
const USBCMD_RST: u32 = 1 << 1;
const USBCMD_SUTW: u32 = 1 << 13;
const USBSTS_UI: u32 = 1 << 0;
const USBSTS_UEI: u32 = 1 << 1;
const USBSTS_PCI: u32 = 1 << 2;
const USBSTS_URI: u32 = 1 << 6;
const USBSTS_SLI: u32 = 1 << 8;
const USBMODE_CM_DEVICE: u32 = 0b10;
const USBMODE_SLOM: u32 = 1 << 3;
const PORTSC1_SUSP: u32 = 1 << 7;
const PORTSC1_PFSC: u32 = 1 << 24;
const DEVICEADDR_USBADRA: u32 = 1 << 24;
const DEVICEADDR_USBADR_SHIFT: u32 = 25;
const EPCTRL_RXE: u32 = 1 << 7;
const EPCTRL_RXR: u32 = 1 << 6;
const EPCTRL_RXS: u32 = 1 << 0;
const EPCTRL_RXT_SHIFT: u32 = 2;
const EPCTRL_TXE: u32 = 1 << 23;
const EPCTRL_TXR: u32 = 1 << 22;
const EPCTRL_TXS: u32 = 1 << 16;
const EPCTRL_TXT_SHIFT: u32 = 18;

/// Static DMA memory cell.
///
/// The USBHS controller reads and writes these objects directly. This wrapper
/// keeps the global mutability localized and makes all access sites spell out
/// their raw-pointer safety instead of exposing `static mut` items throughout
/// the driver.
struct DmaCell<T>(UnsafeCell<T>);

impl<T> DmaCell<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    #[inline]
    fn as_ptr(&self) -> *mut T {
        self.0.get()
    }
}

// SAFETY: USB driver ownership plus per-endpoint transfer ownership serialize
// mutable access. The controller may access the memory concurrently as DMA, so
// all synchronization with hardware is done with explicit barriers.
unsafe impl<T> Sync for DmaCell<T> {}

// ---- DMA-visible controller structures (statically allocated) ----
//
// The USBHS controller reads and writes these structures directly via DMA. The
// current MCX-A target has no data cache and its SRAM is non-cacheable, so plain
// statics stay coherent with the controller using only the `dsb()` barriers in
// `dma_clean` / `dma_invalidate`. Those two functions are the single porting hook:
// a part with a data cache must grow real clean/invalidate operations there and
// place this state in a non-cacheable region. `Driver::new` debug-asserts that the
// data cache is disabled so the assumption cannot be silently violated.

/// The device queue-head list. Must be 2 KiB aligned and contain `2 * EP_COUNT`
/// entries (OUT at even indices, IN at odd indices).
#[repr(C, align(2048))]
struct QhList {
    qh: [QueueHead; EP_COUNT * 2],
}

/// One transfer descriptor per endpoint direction.
#[repr(C, align(32))]
struct DtdList {
    dtd: [TransferDescriptor; EP_COUNT * 2],
}

static QH_LIST: DmaCell<QhList> = DmaCell::new(QhList {
    qh: [QueueHead::new(); EP_COUNT * 2],
});
static DTD_LIST: DmaCell<DtdList> = DmaCell::new(DtdList {
    dtd: [TransferDescriptor::new(); EP_COUNT * 2],
});

/// Per-endpoint-direction transfer-complete wakers (index = `2*ep + dir`).
static EP_WAKERS: [AtomicWaker; EP_COUNT * 2] = [const { AtomicWaker::new() }; EP_COUNT * 2];
/// Waker for bus events (reset/suspend/resume) handled in [`Bus::poll`].
static BUS_WAKER: AtomicWaker = AtomicWaker::new();

/// Bus event flags set by the interrupt handler and consumed by [`Bus::poll`].
static FLAG_RESET: AtomicBool = AtomicBool::new(false);
/// A suspend that [`Bus::poll`] has not reported yet. Sticky: it stays set if
/// the bus resumes before the stack polls, so the pair is reported in order.
static FLAG_SUSPEND: AtomicBool = AtomicBool::new(false);
/// Bus suspend level, maintained by the interrupt handler.
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Suspend state last reported to the stack. Written by [`Bus::poll`] only.
static REPORTED_SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Per-endpoint-direction abort generation (index = `2*ep + dir`). A transfer
/// that is still in flight when its generation changes fails with
/// `EndpointError::Disabled`. Bumped by a bus reset (all) and by disabling an
/// endpoint (that one).
static EP_ABORT_GEN: [AtomicU32; EP_COUNT * 2] = [const { AtomicU32::new(0) }; EP_COUNT * 2];
/// Bumped by every `Driver::new`. A transfer future that outlived its driver
/// instance fails without touching the descriptors or the controller, which
/// belong to the new instance by then.
static DRIVER_GENERATION: AtomicU32 = AtomicU32::new(0);

static ERROR_COUNT: AtomicU32 = AtomicU32::new(0);
static RESET_COUNT: AtomicU32 = AtomicU32::new(0);
static SUSPEND_COUNT: AtomicU32 = AtomicU32::new(0);
static RESUME_COUNT: AtomicU32 = AtomicU32::new(0);

/// Per-endpoint-direction configuration captured at allocation time and applied
/// by [`Bus::endpoint_set_enabled`] (index = `2*ep + dir`).
static EP_MAX_PACKET: [AtomicU16; EP_COUNT * 2] = [const { AtomicU16::new(0) }; EP_COUNT * 2];
static EP_TYPE: [AtomicU8; EP_COUNT * 2] = [const { AtomicU8::new(ENDPOINT_TYPE_UNALLOCATED) }; EP_COUNT * 2];

/// Snapshot of USBHS diagnostic counters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct DiagnosticCounters {
    /// USB error interrupts.
    pub errors: u32,
    /// Bus reset events.
    pub resets: u32,
    /// Suspend events.
    pub suspends: u32,
    /// Resume events.
    pub resumes: u32,
}

/// Return the current USBHS diagnostic counters.
pub fn diagnostic_counters() -> DiagnosticCounters {
    DiagnosticCounters {
        errors: ERROR_COUNT.load(Ordering::Relaxed),
        resets: RESET_COUNT.load(Ordering::Relaxed),
        suspends: SUSPEND_COUNT.load(Ordering::Relaxed),
        resumes: RESUME_COUNT.load(Ordering::Relaxed),
    }
}

fn wake_all_endpoint_wakers() {
    for waker in &EP_WAKERS {
        waker.wake();
    }
}

fn abort_endpoint_transfers() {
    for generation in &EP_ABORT_GEN {
        generation.fetch_add(1, Ordering::Relaxed);
    }
    wake_all_endpoint_wakers();
}

fn reset_static_state() {
    FLAG_RESET.store(false, Ordering::Relaxed);
    FLAG_SUSPEND.store(false, Ordering::Relaxed);
    SUSPENDED.store(false, Ordering::Relaxed);
    REPORTED_SUSPENDED.store(false, Ordering::Relaxed);
    DRIVER_GENERATION.fetch_add(1, Ordering::Relaxed);
    ERROR_COUNT.store(0, Ordering::Relaxed);
    RESET_COUNT.store(0, Ordering::Relaxed);
    SUSPEND_COUNT.store(0, Ordering::Relaxed);
    RESUME_COUNT.store(0, Ordering::Relaxed);

    for ep_type in &EP_TYPE {
        ep_type.store(ENDPOINT_TYPE_UNALLOCATED, Ordering::Relaxed);
    }
    for max_packet in &EP_MAX_PACKET {
        max_packet.store(0, Ordering::Relaxed);
    }

    // SAFETY: Driver construction has exclusive ownership of the peripheral.
    unsafe {
        let qh = qh_ptr();
        let dtd = dtd_ptr();
        for i in 0..EP_COUNT * 2 {
            (*qh)[i] = QueueHead::new();
            (*dtd)[i] = TransferDescriptor::new();
        }
        core::ptr::write_bytes(EP_BUFFERS.as_ptr(), 0, 1);
    }

    wake_all_endpoint_wakers();
}

#[derive(Clone, Copy)]
struct EndpointSlot {
    index: usize,
    dir: Direction,
}

impl EndpointSlot {
    #[inline]
    fn new(index: usize, dir: Direction) -> Self {
        Self { index, dir }
    }

    #[inline]
    fn from_addr(addr: EndpointAddress) -> Self {
        let dir = if addr.is_in() { Direction::In } else { Direction::Out };
        Self::new(addr.index(), dir)
    }

    #[inline]
    fn array_index(self) -> usize {
        self.index * 2 + self.dir_index()
    }

    #[inline]
    fn dir_index(self) -> usize {
        match self.dir {
            Direction::Out => 0,
            Direction::In => 1,
        }
    }

    #[inline]
    #[cfg_attr(not(feature = "defmt"), allow(dead_code))]
    fn dir_num(self) -> u8 {
        self.dir_index() as u8
    }

    #[inline]
    fn endpoint_bit(self) -> u32 {
        match self.dir {
            Direction::Out => 1 << self.index,
            Direction::In => 1 << (self.index + 16),
        }
    }

    #[inline]
    fn is_enabled(self, r: UsbRegs) -> bool {
        r.endptctrl(self.index) & endpoint_enable_bit(self) != 0
    }

    #[inline]
    fn waker(self) -> &'static AtomicWaker {
        &EP_WAKERS[self.array_index()]
    }
}

#[inline]
fn endpoint_type_bits(ep_type: EndpointType) -> u32 {
    match ep_type {
        EndpointType::Control => 0b00,
        EndpointType::Isochronous => 0b01,
        EndpointType::Bulk => 0b10,
        EndpointType::Interrupt => 0b11,
    }
}

#[inline]
fn endpoint_ctrl_enable_bits(slot: EndpointSlot, ep_type: EndpointType) -> (u32, u32) {
    let ty = endpoint_type_bits(ep_type);
    match slot.dir {
        Direction::Out => (
            0b11 << EPCTRL_RXT_SHIFT,
            (ty << EPCTRL_RXT_SHIFT) | EPCTRL_RXE | EPCTRL_RXR,
        ),
        Direction::In => (
            0b11 << EPCTRL_TXT_SHIFT,
            (ty << EPCTRL_TXT_SHIFT) | EPCTRL_TXE | EPCTRL_TXR,
        ),
    }
}

#[inline]
fn endpoint_stall_bit(slot: EndpointSlot) -> u32 {
    match slot.dir {
        Direction::Out => EPCTRL_RXS,
        Direction::In => EPCTRL_TXS,
    }
}

#[inline]
fn endpoint_enable_bit(slot: EndpointSlot) -> u32 {
    match slot.dir {
        Direction::Out => EPCTRL_RXE,
        Direction::In => EPCTRL_TXE,
    }
}

#[inline]
fn endpoint_reset_bit(slot: EndpointSlot) -> u32 {
    match slot.dir {
        Direction::Out => EPCTRL_RXR,
        Direction::In => EPCTRL_TXR,
    }
}

#[inline]
fn endpoint_max_packet(slot: EndpointSlot) -> Option<u16> {
    let max_packet = EP_MAX_PACKET[slot.array_index()].load(Ordering::Relaxed);
    (max_packet != 0).then_some(max_packet)
}

#[inline]
fn qh_ptr() -> *mut [QueueHead; EP_COUNT * 2] {
    // SAFETY: only constructs a raw pointer to DMA-owned static memory.
    unsafe { core::ptr::addr_of_mut!((*QH_LIST.as_ptr()).qh) }
}

#[inline]
fn dtd_ptr() -> *mut [TransferDescriptor; EP_COUNT * 2] {
    // SAFETY: only constructs a raw pointer to DMA-owned static memory.
    unsafe { core::ptr::addr_of_mut!((*DTD_LIST.as_ptr()).dtd) }
}

#[inline]
fn ep_buffer_ptr(slot: EndpointSlot) -> *mut u8 {
    // SAFETY: only constructs a raw pointer to the endpoint's dedicated bounce
    // buffer. The endpoint future owns that slot while the transfer is active.
    unsafe { core::ptr::addr_of_mut!((*EP_BUFFERS.as_ptr()).buf[slot.array_index()]) as *mut u8 }
}

/// Controller register handle.
#[derive(Clone, Copy)]
struct UsbRegs(crate::pac::usbhs::Usbhs);

impl UsbRegs {
    #[inline]
    #[cfg_attr(not(feature = "defmt"), allow(dead_code))]
    fn id(self) -> u32 {
        self.0.id().read().0
    }

    #[inline]
    fn usbcmd(self) -> u32 {
        self.0.usbcmd().read().0
    }

    #[inline]
    fn set_usbcmd(self, bits: u32) {
        self.0.usbcmd().write(|w| w.0 = bits);
    }

    #[inline]
    fn modify_usbcmd(self, f: impl FnOnce(u32) -> u32) {
        self.set_usbcmd(f(self.usbcmd()));
    }

    #[inline]
    fn usbsts(self) -> u32 {
        self.0.usbsts().read().0
    }

    #[inline]
    fn clear_usbsts(self, bits: u32) {
        self.0.usbsts().write(|w| w.0 = bits);
    }

    #[inline]
    fn usbintr(self) -> u32 {
        self.0.usbintr().read().0
    }

    #[inline]
    fn set_usbintr(self, bits: u32) {
        self.0.usbintr().write(|w| w.0 = bits);
    }

    #[inline]
    fn set_deviceaddr(self, bits: u32) {
        self.0.deviceaddr().write(|w| w.0 = bits);
    }

    #[inline]
    fn set_endptlistaddr(self, bits: u32) {
        self.0.endptlistaddr().write(|w| w.0 = bits);
    }

    #[inline]
    fn set_burstsize(self, bits: u32) {
        self.0.burstsize().write(|w| w.0 = bits);
    }

    #[inline]
    fn portsc1(self) -> u32 {
        self.0.portsc1().read().0
    }

    #[inline]
    fn set_portsc1(self, bits: u32) {
        self.0.portsc1().write(|w| w.0 = bits);
    }

    #[inline]
    fn modify_portsc1(self, f: impl FnOnce(u32) -> u32) {
        self.set_portsc1(f(self.portsc1()));
    }

    #[inline]
    fn set_usbmode(self, bits: u32) {
        self.0.usbmode().write(|w| w.0 = bits);
    }

    #[inline]
    fn endptsetupstat(self) -> u32 {
        self.0.endptsetupstat().read().0
    }

    #[inline]
    fn clear_endptsetupstat(self, bits: u32) {
        self.0.endptsetupstat().write(|w| w.0 = bits);
    }

    #[inline]
    fn endptprime(self) -> u32 {
        self.0.endptprime().read().0
    }

    #[inline]
    fn set_endptprime(self, bits: u32) {
        self.0.endptprime().write(|w| w.0 = bits);
    }

    #[inline]
    fn endptflush(self) -> u32 {
        self.0.endptflush().read().0
    }

    #[inline]
    fn set_endptflush(self, bits: u32) {
        self.0.endptflush().write(|w| w.0 = bits);
    }

    #[inline]
    fn endptstat(self) -> u32 {
        self.0.endptstat().read().0
    }

    #[inline]
    fn endptcomplete(self) -> u32 {
        self.0.endptcomplete().read().0
    }

    #[inline]
    fn clear_endptcomplete(self, bits: u32) {
        self.0.endptcomplete().write(|w| w.0 = bits);
    }

    #[inline]
    fn endptctrl(self, index: usize) -> u32 {
        // ENDPTCTRL0 has its own (reduced) register type; ENDPTCTRL1..7 are an array.
        match index {
            0 => self.0.endptctrl0().read().0,
            n => self.0.endptctrl(n - 1).read().0,
        }
    }

    #[inline]
    fn set_endptctrl(self, index: usize, bits: u32) {
        match index {
            0 => self.0.endptctrl0().write(|w| w.0 = bits),
            n => self.0.endptctrl(n - 1).write(|w| w.0 = bits),
        }
    }

    /// Read-modify-write of `ENDPTCTRLn`.
    ///
    /// One register holds both directions of an endpoint, and the `Bus` and the
    /// two endpoint handles can live in tasks of different priority, so the
    /// update runs in a critical section.
    #[inline]
    fn modify_endptctrl(self, index: usize, f: impl FnOnce(u32) -> u32) {
        critical_section::with(|_| self.set_endptctrl(index, f(self.endptctrl(index))));
    }
}

#[inline]
fn regs() -> UsbRegs {
    UsbRegs(crate::pac::USB1)
}

#[inline]
fn control_setup_pending() -> bool {
    regs().endptsetupstat() & 1 != 0
}

/// Whether the control transfer in progress can no longer complete.
///
/// True while a bus reset, a suspend, or a new SETUP packet is waiting to be
/// reported by [`Bus::poll`]. The control-pipe methods use this to return early
/// *without consuming the event*: the flags and `ENDPTSETUPSTAT` are only
/// cleared by `poll` (or, for an event made stale by a bus reset, by the
/// interrupt handler), so the stack still sees the event on its next call.
#[inline]
fn control_aborted() -> bool {
    FLAG_RESET.load(Ordering::Relaxed) || FLAG_SUSPEND.load(Ordering::Relaxed) || control_setup_pending()
}

/// Take the pending SETUP packet from the EP0 OUT queue head, if there is one.
fn take_setup() -> Option<[u8; 8]> {
    let r = regs();
    let stat = r.endptsetupstat();
    if stat & 1 == 0 {
        return None;
    }

    // Acknowledge before the SUTW copy loop. If another SETUP arrives during
    // the copy, hardware re-sets ENDPTSETUPSTAT and preserves it for the next
    // `poll()` call.
    r.clear_endptsetupstat(stat);

    // Read the setup packet using the setup tripwire so a back-to-back SETUP
    // cannot corrupt the read. The retry loop is bounded so a wedged controller
    // cannot spin the single-threaded executor forever; on exhaustion we proceed
    // with the last read (a possibly torn packet the host re-issues on failure)
    // and warn, rather than hang.
    let mut iters = 0usize;
    let setup = loop {
        r.modify_usbcmd(|v| v | USBCMD_SUTW);
        // SAFETY: control OUT queue head holds the latest setup bytes.
        let bytes = unsafe {
            let qh = qh_ptr();
            let w0 = core::ptr::read_volatile(core::ptr::addr_of!((*qh)[0].setup[0]));
            let w1 = core::ptr::read_volatile(core::ptr::addr_of!((*qh)[0].setup[1]));
            let mut b = [0u8; 8];
            b[0..4].copy_from_slice(&w0.to_le_bytes());
            b[4..8].copy_from_slice(&w1.to_le_bytes());
            b
        };
        if r.usbcmd() & USBCMD_SUTW != 0 {
            break bytes;
        }
        iters += 1;
        if iters >= ENDPOINT_WAIT_ITERS {
            #[cfg(feature = "defmt")]
            defmt::warn!("usb: SUTW tripwire did not settle; using last setup read");
            break bytes;
        }
    };
    r.modify_usbcmd(|v| v & !USBCMD_SUTW);
    r.modify_endptctrl(0, |v| v & !(EPCTRL_TXS | EPCTRL_RXS));

    Some(setup)
}

#[inline]
fn dma_clean(_ptr: *const u8, _len: usize) {
    // MCXA577 SRAM is currently non-cacheable. If this driver moves to a target
    // with D-cache, clean the range here before the controller reads it.
    asm::dsb();
}

#[inline]
fn dma_invalidate(_ptr: *const u8, _len: usize) {
    // MCXA577 SRAM is currently non-cacheable. If this driver moves to a target
    // with D-cache, invalidate the range here before the CPU reads it.
    asm::dsb();
}

/// Architectural address of the SCB Configuration and Control Register, and its
/// data-cache-enable bit (DC).
const SCB_CCR_ADDR: *const u32 = 0xE000_ED14 as *const u32;
const SCB_CCR_DC: u32 = 1 << 16;

/// Debug-assert that the data cache is disabled. The DMA structures rely on
/// non-cacheable SRAM for coherence with the controller (only `dsb()` barriers,
/// no clean/invalidate); on a future cached port this fires unless `dma_clean` /
/// `dma_invalidate` are taught real cache maintenance.
#[inline]
fn assert_dma_noncacheable() {
    // SAFETY: architectural read-only access to the System Control Block CCR.
    let dcache_enabled = unsafe { core::ptr::read_volatile(SCB_CCR_ADDR) } & SCB_CCR_DC != 0;
    debug_assert!(
        !dcache_enabled,
        "USB DMA assumes non-cacheable SRAM, but the data cache is enabled; implement cache \
         maintenance in dma_clean/dma_invalidate before enabling the D-cache"
    );
}

// =========================================================================
// Interrupt handler
// =========================================================================

type UsbInterrupt = crate::interrupt::typelevel::USB1_HS;

/// Interrupt handler for the USB controller.
///
/// Bind this with [`crate::bind_interrupts!`] to the `USB1_HS` interrupt.
pub struct InterruptHandler;

impl interrupt::typelevel::Handler<UsbInterrupt> for InterruptHandler {
    unsafe fn on_interrupt() {
        let r = regs();
        let status = r.usbsts() & r.usbintr();
        if status == 0 {
            return;
        }

        // Acknowledge all handled sources (write-1-to-clear).
        r.clear_usbsts(status);

        // Suspend is handled before reset: when both are latched in one pass,
        // the reset branch then drops the suspend, and the port state decides
        // below whether the bus really is suspended.
        if status & USBSTS_SLI != 0 {
            SUSPEND_COUNT.fetch_add(1, Ordering::Relaxed);
            SUSPENDED.store(true, Ordering::Relaxed);
            FLAG_SUSPEND.store(true, Ordering::Relaxed);
            // A suspend aborts the control transfer in progress (it re-checks
            // `control_aborted`). It does not disable the other endpoints, so
            // their transfers stay queued and continue after the resume.
            EndpointSlot::new(0, Direction::Out).waker().wake();
            EndpointSlot::new(0, Direction::In).waker().wake();
            BUS_WAKER.wake();
        }
        if status & USBSTS_URI != 0 {
            RESET_COUNT.fetch_add(1, Ordering::Relaxed);
            // A reset means the bus is live again: discard an older suspend so it
            // cannot be delivered after the Reset and leave the stack suspended
            // while the bus is active.
            SUSPENDED.store(false, Ordering::Relaxed);
            FLAG_SUSPEND.store(false, Ordering::Relaxed);
            FLAG_RESET.store(true, Ordering::Relaxed);
            // Drop setup/complete state from before the reset here, not in
            // `Bus::poll`: a SETUP the host sends after the reset but before the
            // stack polls must survive to be reported as `Event::Setup`.
            let setup = r.endptsetupstat();
            r.clear_endptsetupstat(setup);
            let complete = r.endptcomplete();
            r.clear_endptcomplete(complete);
            abort_endpoint_transfers();
            BUS_WAKER.wake();
            // Both latched in one pass and the port is suspended now: the suspend
            // came after the reset, so it stands.
            if status & USBSTS_SLI != 0 && r.portsc1() & PORTSC1_SUSP != 0 {
                SUSPENDED.store(true, Ordering::Relaxed);
                FLAG_SUSPEND.store(true, Ordering::Relaxed);
            }
        }
        if status & USBSTS_PCI != 0 {
            // Port-change also covers connect, enable, and speed changes. Only
            // an edge out of a known suspended state, with the port no longer
            // suspended, is a resume; `Bus::poll` reports it from the level. The
            // port check keeps a suspend that was latched together with an older
            // port change (the end of a reset, or a resume before it).
            if r.portsc1() & PORTSC1_SUSP == 0 && SUSPENDED.swap(false, Ordering::Relaxed) {
                RESUME_COUNT.fetch_add(1, Ordering::Relaxed);
                BUS_WAKER.wake();
            }
        }
        if status & USBSTS_UEI != 0 {
            ERROR_COUNT.fetch_add(1, Ordering::Relaxed);
            // A transaction error retires only the offending dTD (its error bits are
            // set and ACTIVE is cleared); it does not invalidate other endpoints.
            // Wake all transfer waiters so the affected endpoint re-checks its
            // descriptor and fails itself, but do NOT bump the abort generations:
            // that would also unwind healthy in-flight transfers on other endpoints.
            wake_all_endpoint_wakers();
        }

        if status & USBSTS_UI != 0 {
            // Endpoint transfer(s) and/or setup packet(s) complete.
            // Wake setup/OUT/IN waiters; the futures re-check hardware state.
            let setup = r.endptsetupstat();
            if setup & 1 != 0 {
                // `Bus::poll` reports the SETUP packet as `Event::Setup`.
                BUS_WAKER.wake();
            }
            let complete = r.endptcomplete();
            if complete != 0 {
                r.clear_endptcomplete(complete);
            }
            for ep in 0..EP_COUNT {
                let out = EndpointSlot::new(ep, Direction::Out);
                let in_ = EndpointSlot::new(ep, Direction::In);
                if setup & (1 << ep) != 0 {
                    out.waker().wake();
                    in_.waker().wake();
                }
                if complete & out.endpoint_bit() != 0 {
                    out.waker().wake();
                }
                if complete & in_.endpoint_bit() != 0 {
                    in_.waker().wake();
                }
            }
        }
    }
}

/// Marker for OUT endpoints.
pub enum Out {}
/// Marker for IN endpoints.
pub enum In {}

trait EndpointDir {
    const DIR: Direction;
}

impl EndpointDir for Out {
    const DIR: Direction = Direction::Out;
}

impl EndpointDir for In {
    const DIR: Direction = Direction::In;
}

#[derive(Clone, Copy)]
struct EndpointSetup {
    ep_type: EndpointType,
    max_packet_size: u16,
}

impl EndpointSetup {
    #[inline]
    fn store(self, slot: EndpointSlot) {
        let i = slot.array_index();
        EP_MAX_PACKET[i].store(self.max_packet_size, Ordering::Relaxed);
        EP_TYPE[i].store(self.ep_type as u8, Ordering::Relaxed);
    }

    #[inline]
    fn load(slot: EndpointSlot) -> Option<Self> {
        let i = slot.array_index();
        let ep_type = match EP_TYPE[i].load(Ordering::Relaxed) {
            0 => EndpointType::Control,
            1 => EndpointType::Isochronous,
            2 => EndpointType::Bulk,
            3 => EndpointType::Interrupt,
            _ => return None,
        };
        let max_packet_size = EP_MAX_PACKET[i].load(Ordering::Relaxed);
        (max_packet_size != 0).then_some(Self {
            ep_type,
            max_packet_size,
        })
    }
}

// =========================================================================
// Driver
// =========================================================================

/// USB device driver.
pub struct Driver<'d> {
    _phantom: PhantomData<&'d mut crate::peripherals::USB1>,
    _wake_guard: Option<WakeGuard>,
    alloc_out: u8,
    alloc_in: u8,
}

impl<'d> Driver<'d> {
    /// Create a new USB device driver, forced to full speed.
    ///
    /// This enables the USB clocks, brings up the PHY, and resets the controller
    /// into device mode. The controller starts detached; the `embassy-usb` stack
    /// attaches it via [`embassy_usb_driver::Bus::enable`].
    pub fn new(
        _usb: Peri<'d, crate::peripherals::USB1>,
        _irq: impl Binding<UsbInterrupt, InterruptHandler>,
        config: impl Into<Config>,
    ) -> Result<Self, InitError> {
        let config = config.into();
        #[cfg(feature = "defmt")]
        defmt::trace!(
            "usb: init phy pll_div={=u8} d_cal={=u8} txcal45dp={=u8} txcal45dm={=u8}",
            config.phy.pll_div_sel,
            config.phy.d_cal,
            config.phy.txcal45dp,
            config.phy.txcal45dm
        );
        assert_dma_noncacheable();
        reset_static_state();

        // SAFETY: we own the USB peripheral and bring up its clocks/PHY once. The
        // USBPHY has its own MRCC gate and reset line but no separate owner: it is
        // only ever driven through this driver, so its gate is managed here too.
        // Both gates are opened before either reset is pulsed so the controller
        // and PHY leave reset with their clocks running.
        let parts = unsafe {
            let parts = clocks::enable::<crate::peripherals::USB1>(&config.clock)?;
            if let Err(err) = clocks::enable::<crate::peripherals::USB1_HS_PHY>(&NoConfig) {
                clocks::disable::<crate::peripherals::USB1>();
                return Err(err.into());
            }
            clocks::pulse_reset::<crate::peripherals::USB1_HS_PHY>();
            clocks::pulse_reset::<crate::peripherals::USB1>();
            parts
        };

        // SAFETY: MRCC has enabled and released the USBHS/USBPHY clocks/resets.
        unsafe {
            clock::init_phy(&config.phy).map_err(|err| match err {
                clock::PhyInitError::InvalidConfig => InitError::PhyConfig,
                clock::PhyInitError::PllLock => InitError::PhyPllLock,
            })?;
        }
        reset_controller();

        // EP0 (control) is implicitly allocated.
        Ok(Self {
            _phantom: PhantomData,
            _wake_guard: parts.wake_guard,
            alloc_out: 1 << 0,
            alloc_in: 1 << 0,
        })
    }

    fn alloc_endpoint<D: EndpointDir>(&mut self, config: &EndpointConfig) -> Result<Endpoint<D>, EndpointAllocError> {
        let ep_type = config.ep_type;
        let ep_addr = config.addr;
        let max_packet_size = config.max_packet_size;
        if ep_type == EndpointType::Control
            || ep_type == EndpointType::Isochronous
            || max_packet_size == 0
            || max_packet_size > FS_MAX_PACKET
        {
            return Err(EndpointAllocError);
        }

        let is_in = D::DIR == Direction::In;
        let alloc = if is_in { &mut self.alloc_in } else { &mut self.alloc_out };

        let index = match ep_addr {
            Some(addr) => {
                let i = addr.index();
                if addr.is_in() != is_in || i == 0 || i >= EP_COUNT || (*alloc & (1 << i)) != 0 {
                    return Err(EndpointAllocError);
                }
                i
            }
            None => {
                // Endpoint 0 is reserved for control transfers.
                let mut found = None;
                for i in 1..EP_COUNT {
                    if *alloc & (1 << i) == 0 {
                        found = Some(i);
                        break;
                    }
                }
                found.ok_or(EndpointAllocError)?
            }
        };

        *alloc |= 1 << index;

        let addr = EndpointAddress::from_parts(index, D::DIR);
        let slot = EndpointSlot::from_addr(addr);
        EndpointSetup {
            ep_type,
            max_packet_size,
        }
        .store(slot);

        #[cfg(feature = "defmt")]
        defmt::trace!(
            "usb: alloc ep{=usize} dir={=u8} type={=u8} mps={=u16} interval={=u32}uf",
            index,
            slot.dir_num(),
            endpoint_type_bits(ep_type) as u8,
            max_packet_size,
            config.interval.microframes()
        );

        Ok(Endpoint {
            _phantom: PhantomData,
            info: EndpointInfo::new(addr, ep_type, max_packet_size, config.interval),
        })
    }
}

impl<'d> embassy_usb_driver::Driver<'d> for Driver<'d> {
    type EndpointOut = Endpoint<Out>;
    type EndpointIn = Endpoint<In>;
    type Bus = Bus;

    fn max_speed(&self) -> Speed {
        // The port is forced to full speed (PORTSC1[PFSC]); see `reset_controller`.
        Speed::Full
    }

    fn alloc_endpoint_out(&mut self, config: &EndpointConfig) -> Result<Self::EndpointOut, EndpointAllocError> {
        self.alloc_endpoint::<Out>(config)
    }

    fn alloc_endpoint_in(&mut self, config: &EndpointConfig) -> Result<Self::EndpointIn, EndpointAllocError> {
        self.alloc_endpoint::<In>(config)
    }

    fn start(self, control_max_packet_size: u16) -> Self::Bus {
        // Configure the control endpoint queue heads.
        init_control_qh(control_max_packet_size);

        Bus {
            power_detected: false,
            control_max_packet_size,
            _wake_guard: self._wake_guard,
        }
    }
}

// =========================================================================
// Controller bring-up helpers
// =========================================================================

/// Reset the controller and place it in device mode (detached, full speed).
fn reset_controller() {
    let r = regs();

    // Stop the controller, then issue a controller reset and wait for it.
    r.modify_usbcmd(|v| v & !USBCMD_RS);
    r.modify_usbcmd(|v| v | USBCMD_RST);
    while r.usbcmd() & USBCMD_RST != 0 {}

    // Device mode, setup-lockout off (we use the setup tripwire instead).
    r.set_usbmode(USBMODE_CM_DEVICE | USBMODE_SLOM);

    // Force full speed.
    r.modify_portsc1(|v| v | PORTSC1_PFSC);

    // Program the endpoint list base.
    let qh_addr = QH_LIST.as_ptr() as u32;
    r.set_endptlistaddr(qh_addr);

    #[cfg(feature = "defmt")]
    defmt::trace!("usb: controller reset id=0x{=u32:08x} qh=0x{=u32:08x}", r.id(), qh_addr);

    // Reasonable default burst size.
    r.set_burstsize(DEFAULT_BURST_SIZE);

    // Clear any pending status, leave interrupts disabled until `enable`.
    r.clear_usbsts(ALL_USBSTS);
    r.set_usbintr(0);
}

/// Initialize the control-endpoint (EP0) queue heads. Called once during `start`.
fn init_control_qh(mps: u16) {
    let out = EndpointSlot::new(0, Direction::Out);
    let in_ = EndpointSlot::new(0, Direction::In);
    EndpointSetup {
        ep_type: EndpointType::Control,
        max_packet_size: mps,
    }
    .store(out);
    EndpointSetup {
        ep_type: EndpointType::Control,
        max_packet_size: mps,
    }
    .store(in_);

    // SAFETY: exclusive access during start-up; QH list is owned by the driver.
    unsafe {
        let qh = qh_ptr();
        // Disable automatic ZLP termination. `embassy-usb` requests status/ZLP
        // packets explicitly via the control methods and endpoint transfers.
        // OUT QH[0]: interrupt-on-setup so SETUP packets notify us.
        (*qh)[0].capabilities = ((mps as u32) << QH_CAP_MAXLEN_SHIFT) | QH_CAP_IOS | QH_CAP_ZLT;
        (*qh)[0].next_dtd = DTD_NEXT_TERMINATE;
        // IN QH[1].
        (*qh)[1].capabilities = ((mps as u32) << QH_CAP_MAXLEN_SHIFT) | QH_CAP_ZLT;
        (*qh)[1].next_dtd = DTD_NEXT_TERMINATE;
    }

    let r = regs();
    r.modify_endptctrl(0, |v| {
        (v & !(EPCTRL_TXS | EPCTRL_RXS)) | EPCTRL_RXE | EPCTRL_TXE | EPCTRL_RXR | EPCTRL_TXR
    });
}

// =========================================================================
// Endpoint
// =========================================================================

/// A USB endpoint.
pub struct Endpoint<D> {
    _phantom: PhantomData<D>,
    info: EndpointInfo,
}

/// Configure an endpoint's queue head and control register.
fn configure_endpoint(addr: EndpointAddress, ep_type: EndpointType, mps: u16) {
    let index = addr.index();
    let slot = EndpointSlot::from_addr(addr);
    let qhi = slot.array_index();
    let r = regs();

    // The stack enables every endpoint of the active setting again when the host
    // repeats SET_CONFIGURATION or SET_INTERFACE. An endpoint that is already
    // enabled may have a transfer primed, and the controller owns its queue head
    // then, so only a disabled endpoint gets its queue head rewritten.
    if !slot.is_enabled(r) {
        // SAFETY: disabling the endpoint flushed it (`endpoint_set_enabled`) and a
        // bus reset flushes every endpoint, so nothing is primed on this queue
        // head and the controller does not use it.
        unsafe {
            let qh = qh_ptr();
            // Disable automatic ZLP termination. The USB stack explicitly requests
            // short/ZLP packets when the class transfer needs one.
            (*qh)[qhi].capabilities = ((mps as u32) << QH_CAP_MAXLEN_SHIFT) | QH_CAP_ZLT;
            (*qh)[qhi].next_dtd = DTD_NEXT_TERMINATE;
            (*qh)[qhi].token = 0;
        }
    }

    let (type_mask, enable_bits) = endpoint_ctrl_enable_bits(slot, ep_type);
    #[cfg(feature = "defmt")]
    defmt::trace!(
        "usb: configure ep{=usize} dir={=u8} type={=u8} mps={=u16}",
        index,
        slot.dir_num(),
        endpoint_type_bits(ep_type) as u8,
        mps
    );
    r.modify_endptctrl(index, |v| {
        // Clear any STALL, reset the data toggle and enable the requested direction.
        (v & !type_mask & !endpoint_stall_bit(slot)) | enable_bits
    });
}

fn set_endpoint_stalled(slot: EndpointSlot, stalled: bool) {
    let r = regs();
    #[cfg(feature = "defmt")]
    defmt::trace!(
        "usb: stall ep{=usize} dir={=u8} stalled={=u8}",
        slot.index,
        slot.dir_num(),
        stalled as u8
    );
    r.modify_endptctrl(slot.index, |v| {
        let bit = endpoint_stall_bit(slot);
        if stalled {
            v | bit
        } else {
            // Clearing the stall also resets the data toggle to DATA0.
            (v & !bit) | endpoint_reset_bit(slot)
        }
    });
}

#[inline]
fn endpoint_is_stalled(slot: EndpointSlot) -> bool {
    regs().endptctrl(slot.index) & endpoint_stall_bit(slot) != 0
}

impl<D> embassy_usb_driver::Endpoint for Endpoint<D> {
    fn info(&self) -> EndpointInfo {
        self.info
    }

    async fn wait_enabled(&mut self) {
        let slot = EndpointSlot::from_addr(self.info.addr);
        poll_fn(|cx| {
            slot.waker().register(cx.waker());
            let r = regs();
            if slot.is_enabled(r) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }

    fn is_enabled(&self) -> bool {
        EndpointSlot::from_addr(self.info.addr).is_enabled(regs())
    }

    async fn set_stalled(&mut self, stalled: bool) {
        set_endpoint_stalled(EndpointSlot::from_addr(self.info.addr), stalled);
    }

    fn is_stalled(&self) -> bool {
        endpoint_is_stalled(EndpointSlot::from_addr(self.info.addr))
    }
}

impl embassy_usb_driver::EndpointOut for Endpoint<Out> {
    async fn read_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let index = self.info.addr.index();
        let max_packet = self.info.max_packet_size as usize;
        // A transfer ends when `buf` is full or the host sends a short packet.
        let mut total = 0;
        loop {
            let n = ep_read(index, &mut buf[total..], false).await?;
            total += n;
            if n < max_packet || total == buf.len() {
                return Ok(total);
            }
        }
    }
}

impl embassy_usb_driver::EndpointIn for Endpoint<In> {
    async fn write_transfer(&mut self, buf: &[u8], needs_zlp: bool) -> Result<(), EndpointError> {
        let index = self.info.addr.index();
        let max_packet = self.info.max_packet_size as usize;
        if buf.is_empty() {
            return ep_write(index, &[], false).await;
        }
        for chunk in buf.chunks(max_packet) {
            ep_write(index, chunk, false).await?;
        }
        if needs_zlp && buf.len().is_multiple_of(max_packet) {
            ep_write(index, &[], false).await?;
        }
        Ok(())
    }
}

// =========================================================================
// Low-level transfer primitives (dTD prime + completion wait)
// =========================================================================

fn wait_register_clear(mut read: impl FnMut() -> u32, mask: u32) -> bool {
    for _ in 0..ENDPOINT_WAIT_ITERS {
        if read() & mask == 0 {
            return true;
        }
        asm::nop();
    }
    false
}

fn clear_transfer_overlay(slot: EndpointSlot) {
    let i = slot.array_index();
    // SAFETY: called after the endpoint direction is flushed or inactive.
    unsafe {
        let dtd = dtd_ptr();
        (*dtd)[i] = TransferDescriptor::new();

        let qh = qh_ptr();
        (*qh)[i].next_dtd = DTD_NEXT_TERMINATE;
        (*qh)[i].token = 0;
    }
}

fn flush_endpoint_bit(bit: u32) -> Result<(), EndpointError> {
    if bit == 0 {
        return Ok(());
    }

    // A flush issued while a packet is in progress does not take: ENDPTFLUSH
    // clears but the endpoint stays primed (ENDPTSTAT). Repeat until it is not.
    let r = regs();
    for _ in 0..ENDPOINT_FLUSH_RETRIES {
        r.set_endptflush(bit);
        if !wait_register_clear(|| r.endptflush(), bit) {
            break;
        }
        if r.endptstat() & bit == 0 {
            return Ok(());
        }
    }
    Err(EndpointError::Disabled)
}

fn flush_endpoint(slot: EndpointSlot) -> Result<(), EndpointError> {
    let bit = slot.endpoint_bit();
    let res = flush_endpoint_bit(bit);
    if res.is_ok() {
        clear_transfer_overlay(slot);
    }
    res
}

struct TransferGuard {
    slot: EndpointSlot,
    armed: bool,
}

impl TransferGuard {
    fn new(slot: EndpointSlot) -> Self {
        Self { slot, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TransferGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = flush_endpoint(self.slot);
        }
    }
}

/// Prime a transfer descriptor on the given endpoint/direction and wait for it
/// to complete, returning the number of bytes transferred.
async fn ep_transfer(slot: EndpointSlot, buf_ptr: *mut u8, len: usize, control: bool) -> Result<usize, EndpointError> {
    let dtd_i = slot.array_index();
    let qhi = dtd_i;
    let driver_generation = DRIVER_GENERATION.load(Ordering::Relaxed);
    let abort_generation = EP_ABORT_GEN[dtd_i].load(Ordering::Relaxed);

    // A control transfer whose abort condition is already pending must not be
    // primed at all: the host is no longer going to move this stage's packet.
    if control && control_aborted() {
        return Err(EndpointError::Disabled);
    }

    // SAFETY: the descriptor/queue-head for this endpoint direction is owned by
    // the caller for the duration of the transfer.
    unsafe {
        // Build the transfer descriptor.
        let dtd = dtd_ptr();
        (*dtd)[dtd_i].next = DTD_NEXT_TERMINATE;
        (*dtd)[dtd_i].token = ((len as u32) << DTD_TOKEN_TOTAL_SHIFT) | DTD_TOKEN_IOC | DTD_TOKEN_ACTIVE;
        let base = buf_ptr as u32;
        (*dtd)[dtd_i].buffer[0] = base;
        for page in 1..5 {
            (*dtd)[dtd_i].buffer[page] = (base & !DTD_BUFFER_PAGE_MASK) + (page as u32) * DTD_BUFFER_PAGE_SIZE;
        }

        // Link it into the queue head overlay and clear status.
        let qh = qh_ptr();
        (*qh)[qhi].next_dtd = core::ptr::addr_of!((*dtd)[dtd_i]) as u32;
        (*qh)[qhi].token = 0;
    }

    let r = regs();
    let prime_bit = slot.endpoint_bit();

    dma_clean(buf_ptr, len);
    // SAFETY: raw pointers to the descriptor and queue head just programmed.
    unsafe {
        let dtd = dtd_ptr();
        let qh = qh_ptr();
        dma_clean(
            core::ptr::addr_of!((*dtd)[dtd_i]).cast(),
            core::mem::size_of::<TransferDescriptor>(),
        );
        dma_clean(
            core::ptr::addr_of!((*qh)[qhi]).cast(),
            core::mem::size_of::<QueueHead>(),
        );
    }

    // Prime the endpoint. We allow only one outstanding dTD per endpoint
    // direction, so there is no need to use the add-dTD tripwire (ATDTW).
    r.set_endptprime(prime_bit);
    // Wait until the controller has acknowledged the prime.
    if !wait_register_clear(|| r.endptprime(), prime_bit) {
        let _ = flush_endpoint(slot);
        return Err(EndpointError::Disabled);
    }

    // Wait for completion via the waker, re-checking the descriptor status.
    let mut guard = TransferGuard::new(slot);
    let res = poll_fn(|cx| {
        slot.waker().register(cx.waker());
        if DRIVER_GENERATION.load(Ordering::Relaxed) != driver_generation {
            // The driver was created again under this transfer. Its descriptor
            // was wiped, so it cannot tell whether the packet moved.
            return Poll::Ready(Err(EndpointError::Disabled));
        }
        dma_invalidate(buf_ptr, len);
        // SAFETY: raw pointer to the hardware-updated transfer descriptor.
        unsafe {
            let dtd = dtd_ptr();
            dma_invalidate(
                core::ptr::addr_of!((*dtd)[dtd_i]).cast(),
                core::mem::size_of::<TransferDescriptor>(),
            );
        }
        // SAFETY: reading the (volatile) hardware-updated descriptor token.
        let token = unsafe {
            let dtd = dtd_ptr();
            core::ptr::read_volatile(core::ptr::addr_of!((*dtd)[dtd_i].token))
        };
        if token & DTD_TOKEN_ACTIVE != 0 {
            // Only a transfer that is still in flight can be aborted. The abort
            // conditions are checked after the descriptor on purpose: a packet
            // the host already got an ACK for must not be reported as failed
            // because a reset, a disable or the next SETUP arrived before this
            // task ran.
            let aborted = EP_ABORT_GEN[dtd_i].load(Ordering::Relaxed) != abort_generation
                || !slot.is_enabled(r)
                || (control && control_aborted());
            if aborted {
                let _ = flush_endpoint(slot);
                return Poll::Ready(Err(EndpointError::Disabled));
            }
            return Poll::Pending;
        }
        if token & DTD_TOKEN_ERROR_MASK != 0 {
            #[cfg(feature = "defmt")]
            defmt::warn!(
                "usb: transfer error ep{=usize} dir={=u8} token=0x{=u32:08x}",
                slot.index,
                slot.dir_num(),
                token
            );
            return Poll::Ready(Err(EndpointError::Disabled));
        }
        // Remaining bytes are in token[30:16]; transferred = requested - remaining.
        let remaining = (token >> DTD_TOKEN_TOTAL_SHIFT) & DTD_TOKEN_TOTAL_MASK;
        Poll::Ready(Ok(len.saturating_sub(remaining as usize)))
    })
    .await;

    guard.disarm();
    res
}

/// Static bounce buffers for endpoint transfers (one per endpoint direction),
/// ensuring DMA-visible, suitably-aligned storage.
#[repr(C, align(64))]
struct EpBuffers {
    buf: [[u8; FS_MAX_PACKET as usize]; EP_COUNT * 2],
}
static EP_BUFFERS: DmaCell<EpBuffers> = DmaCell::new(EpBuffers {
    buf: [[0; FS_MAX_PACKET as usize]; EP_COUNT * 2],
});

/// Receive one packet on an OUT endpoint into `buf`, returning its length.
async fn ep_read(index: usize, buf: &mut [u8], control: bool) -> Result<usize, EndpointError> {
    let slot = EndpointSlot::new(index, Direction::Out);
    let bounce = ep_buffer_ptr(slot);
    let cap = endpoint_max_packet(slot).unwrap_or(FS_MAX_PACKET) as usize;
    let n = ep_transfer(slot, bounce, cap, control).await?;
    if n > buf.len() {
        return Err(EndpointError::BufferOverflow);
    }
    // SAFETY: `bounce` is valid for `n` bytes and `buf` for its length.
    unsafe { core::ptr::copy_nonoverlapping(bounce, buf.as_mut_ptr(), n) };
    Ok(n)
}

/// Send one packet (at most the endpoint's max packet size) on an IN endpoint.
async fn ep_write(index: usize, buf: &[u8], control: bool) -> Result<(), EndpointError> {
    let slot = EndpointSlot::new(index, Direction::In);
    let cap = endpoint_max_packet(slot).unwrap_or(FS_MAX_PACKET) as usize;
    if buf.len() > cap {
        return Err(EndpointError::BufferOverflow);
    }
    let bounce = ep_buffer_ptr(slot);
    // SAFETY: copying caller data into the owned bounce buffer.
    unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), bounce, buf.len()) };
    ep_transfer(slot, bounce, buf.len(), control).await?;
    Ok(())
}

async fn ep_zlp(index: usize, dir: Direction, control: bool) -> Result<(), EndpointError> {
    let slot = EndpointSlot::new(index, dir);
    // EHCI should not dereference buffer pointers for zero-length transfers, but
    // giving it a real aligned address avoids relying on null-pointer behavior.
    let bounce = ep_buffer_ptr(slot);
    ep_transfer(slot, bounce, 0, control).await?;
    Ok(())
}

// =========================================================================
// Bus
// =========================================================================

/// USB bus control.
pub struct Bus {
    power_detected: bool,
    control_max_packet_size: u16,
    _wake_guard: Option<WakeGuard>,
}

impl Drop for Bus {
    /// Stops the controller and masks its interrupt only.
    ///
    /// Clock and PHY teardown is intentionally NOT performed here. Like the nrf and
    /// stm32 USB drivers, the MRCC gates and the PHY PLL are left to the peripheral
    /// lifetime rather than `Bus::drop`: gating from here would reach back into
    /// `MRCC0` and risk touching controller registers after their clock was removed,
    /// because `embassy-usb` does not guarantee the endpoints are dropped before the
    /// `Bus`. The clocks stay enabled for the borrowed `USB1` lifetime; a subsequent
    /// `Driver::new` re-runs `enable_and_reset`, so re-initialization is clean.
    fn drop(&mut self) {
        let r = regs();
        r.modify_usbcmd(|v| v & !USBCMD_RS);
        r.set_usbintr(0);
        r.clear_usbsts(ALL_USBSTS);
        UsbInterrupt::disable();
    }
}

impl embassy_usb_driver::Bus for Bus {
    async fn enable(&mut self) {
        let r = regs();
        // Enable the interrupt sources we handle.
        r.set_usbintr(USBSTS_UI | USBSTS_UEI | USBSTS_PCI | USBSTS_URI | USBSTS_SLI);
        #[cfg(feature = "defmt")]
        defmt::trace!("usb: bus enable");

        // SAFETY: enabling the controller interrupt.
        unsafe {
            UsbInterrupt::unpend();
            UsbInterrupt::enable();
        }

        // Attach: set Run/Stop.
        r.modify_usbcmd(|v| v | USBCMD_RS);
    }

    async fn disable(&mut self) {
        let r = regs();
        #[cfg(feature = "defmt")]
        defmt::trace!("usb: bus disable");
        r.modify_usbcmd(|v| v & !USBCMD_RS);
        r.set_usbintr(0);
        UsbInterrupt::disable();
    }

    async fn poll(&mut self) -> Event {
        poll_fn(|cx| {
            BUS_WAKER.register(cx.waker());

            if !self.power_detected {
                // Surface an initial power-detected event so the stack proceeds.
                self.power_detected = true;
                return Poll::Ready(Event::PowerDetected);
            }

            // Reset first: it makes an older suspend or SETUP stale (the interrupt
            // handler already dropped those). A suspend still flagged here came
            // after the reset and is reported by the next poll.
            if FLAG_RESET.swap(false, Ordering::Relaxed) {
                #[cfg(feature = "defmt")]
                defmt::trace!("usb: bus reset");
                // The stack treats a reset as leaving the suspended state.
                REPORTED_SUSPENDED.store(false, Ordering::Relaxed);
                // Re-initialize endpoint 0. Setup/complete state from before the
                // reset was already dropped by the interrupt handler.
                let r = regs();
                if !wait_register_clear(|| r.endptprime(), ALL_ENDPOINT_BITS) {
                    #[cfg(feature = "defmt")]
                    defmt::warn!("usb: reset timed out waiting for ENDPTPRIME");
                }
                let _ = flush_endpoint_bit(ALL_ENDPOINT_BITS);
                r.set_deviceaddr(0);
                // A bus reset disables every non-control endpoint.
                for ep in 1..EP_COUNT {
                    r.modify_endptctrl(ep, |v| v & !(EPCTRL_RXE | EPCTRL_TXE | EPCTRL_RXS | EPCTRL_TXS));
                }
                wake_all_endpoint_wakers();
                init_control_qh(self.control_max_packet_size);
                // The port is forced to full speed, so that is the only outcome.
                return Poll::Ready(Event::Reset(Speed::Full));
            }
            // Suspend and resume are reported from the bus level, compared with
            // what the stack was last told, so they always alternate and end in
            // the real bus state whatever order the interrupts were polled in.
            // The sticky flag makes a suspend that already ended still show up,
            // followed by its resume: a control transfer was aborted for it.
            let suspend_pending = FLAG_SUSPEND.swap(false, Ordering::Relaxed);
            let suspended = SUSPENDED.load(Ordering::Relaxed);
            let reported = REPORTED_SUSPENDED.load(Ordering::Relaxed);
            if !reported && (suspend_pending || suspended) {
                #[cfg(feature = "defmt")]
                defmt::trace!("usb: suspend");
                REPORTED_SUSPENDED.store(true, Ordering::Relaxed);
                return Poll::Ready(Event::Suspend);
            }
            if reported && !suspended {
                #[cfg(feature = "defmt")]
                defmt::trace!("usb: resume");
                REPORTED_SUSPENDED.store(false, Ordering::Relaxed);
                return Poll::Ready(Event::Resume);
            }
            // Bus events first: a reset or suspend makes an older SETUP stale.
            if let Some(setup) = take_setup() {
                if FLAG_RESET.load(Ordering::Relaxed) || FLAG_SUSPEND.load(Ordering::Relaxed) {
                    // A reset or suspend arrived while the packet was being read.
                    // Drop it and report the bus event instead.
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                return Poll::Ready(Event::Setup(setup));
            }
            Poll::Pending
        })
        .await
    }

    fn control_max_packet_size(&self) -> usize {
        self.control_max_packet_size as usize
    }

    async fn control_data_out(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        // The data stage ends when `buf` (at most the request length) is full
        // or the host sends a short packet. The status stage follows in
        // `control_accept`/`control_reject`.
        let max_packet = self.control_max_packet_size as usize;
        let mut total = 0;
        loop {
            let n = ep_read(0, &mut buf[total..], true).await?;
            total += n;
            if n < max_packet || total == buf.len() {
                return Ok(total);
            }
        }
    }

    async fn control_data_in(&mut self, data: &[u8], needs_zlp: bool) -> Result<(), EndpointDisabledError> {
        let max_packet = self.control_max_packet_size as usize;
        let transfer = async {
            if data.is_empty() {
                ep_zlp(0, Direction::In, true).await?;
            }
            for chunk in data.chunks(max_packet) {
                ep_write(0, chunk, true).await?;
            }
            if needs_zlp && !data.is_empty() && data.len().is_multiple_of(max_packet) {
                ep_zlp(0, Direction::In, true).await?;
            }
            // Status stage: receive the host's zero-length OUT.
            ep_zlp(0, Direction::Out, true).await
        };
        transfer.await.map_err(|_| EndpointDisabledError)
    }

    async fn control_accept(&mut self) {
        // Status stage: send a zero-length IN packet. Returns early, leaving
        // the event for `poll`, if the transfer was aborted.
        let _ = ep_zlp(0, Direction::In, true).await;
    }

    async fn control_reject(&mut self) {
        if control_aborted() {
            return;
        }
        // Stall EP0 in both directions to reject the request.
        let r = regs();
        let _ = flush_endpoint(EndpointSlot::new(0, Direction::Out));
        let _ = flush_endpoint(EndpointSlot::new(0, Direction::In));
        r.modify_endptctrl(0, |v| v | EPCTRL_TXS | EPCTRL_RXS);
        // A SETUP that arrived during the flushes belongs to a new request, which
        // must not see the stall meant for the old one.
        if control_setup_pending() {
            r.modify_endptctrl(0, |v| v & !(EPCTRL_TXS | EPCTRL_RXS));
        }
    }

    async fn control_accept_set_address(&mut self, addr: u8) {
        if control_aborted() {
            return;
        }
        // EHCI: program the address with the "advance" bit so it is applied
        // only after the status stage completes, then send the status IN.
        let r = regs();
        r.set_deviceaddr(((addr as u32) << DEVICEADDR_USBADR_SHIFT) | DEVICEADDR_USBADRA);
        let _ = ep_zlp(0, Direction::In, true).await;
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        Err(Unsupported)
    }

    async fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        let slot = EndpointSlot::from_addr(ep_addr);
        if enabled {
            if let Some(config) = EndpointSetup::load(slot) {
                configure_endpoint(ep_addr, config.ep_type, config.max_packet_size);
            }
        } else {
            let r = regs();
            #[cfg(feature = "defmt")]
            defmt::trace!("usb: disable ep{=usize} dir={=u8}", slot.index, slot.dir_num());
            r.modify_endptctrl(slot.index, |v| v & !endpoint_enable_bit(slot));
            // Fail the pending transfer even if the endpoint is enabled again
            // before its task runs, and take the endpoint back from the
            // controller. The descriptor is left alone: it still reads as in
            // flight, which is what makes the transfer report `Disabled`.
            EP_ABORT_GEN[slot.array_index()].fetch_add(1, Ordering::Relaxed);
            let _ = flush_endpoint_bit(slot.endpoint_bit());
        }
        // Unblocks `wait_enabled`, and makes a pending transfer on a disabled
        // endpoint re-check and fail with `EndpointError::Disabled`.
        slot.waker().wake();
    }

    fn endpoint_is_enabled(&mut self, ep_addr: EndpointAddress) -> bool {
        EndpointSlot::from_addr(ep_addr).is_enabled(regs())
    }

    async fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        set_endpoint_stalled(EndpointSlot::from_addr(ep_addr), stalled);
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        endpoint_is_stalled(EndpointSlot::from_addr(ep_addr))
    }
}
