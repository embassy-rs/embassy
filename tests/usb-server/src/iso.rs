//! Isochronous transfers, which nusb doesn't do, straight through Linux usbfs.
//!
//! Uses its own file descriptor for the device, so its URBs don't mix with nusb's. The interface
//! with the isochronous endpoints must not be claimed through nusb.

use std::ffi::{CString, c_void};
use std::io;
use std::time::{Duration, Instant};

use nusb::DeviceInfo;

use crate::Outcome;
use crate::proto::*;

const PACKETS_PER_URB: usize = 8;
const URBS_IN_FLIGHT: usize = 4;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IsoPacketDesc {
    length: u32,
    actual_length: u32,
    status: u32,
}

/// `struct usbdevfs_urb`, followed by its isochronous packet descriptors.
#[repr(C)]
struct IsoUrb {
    typ: u8,
    endpoint: u8,
    status: i32,
    flags: u32,
    buffer: *mut u8,
    buffer_length: i32,
    actual_length: i32,
    start_frame: i32,
    number_of_packets: i32,
    error_count: i32,
    signr: u32,
    usercontext: *mut c_void,
    desc: [IsoPacketDesc; PACKETS_PER_URB],
}

const URB_HEADER_LEN: usize = 56;
const _: () = assert!(std::mem::offset_of!(IsoUrb, desc) == URB_HEADER_LEN);

const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((b'U' as u64) << 8) | nr
}
const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;
const USBDEVFS_SETINTERFACE: u64 = ioc(IOC_READ, 4, 8);
const USBDEVFS_SUBMITURB: u64 = ioc(IOC_READ, 10, URB_HEADER_LEN);
const USBDEVFS_DISCARDURB: u64 = ioc(0, 11, 0);
const USBDEVFS_REAPURBNDELAY: u64 = ioc(IOC_WRITE, 13, 8);
const USBDEVFS_CLAIMINTERFACE: u64 = ioc(IOC_READ, 15, 4);
const USBDEVFS_RELEASEINTERFACE: u64 = ioc(IOC_READ, 16, 4);
const USBDEVFS_URB_TYPE_ISO: u8 = 0;
const USBDEVFS_URB_ISO_ASAP: u32 = 2;

struct Fd(i32);

impl Fd {
    fn open(info: &DeviceInfo) -> io::Result<Self> {
        let path = CString::new(format!(
            "/dev/bus/usb/{:03}/{:03}",
            info.busnum(),
            info.device_address()
        ))
        .unwrap();
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(fd))
    }

    fn ioctl(&self, req: u64, arg: *mut c_void) -> io::Result<()> {
        if unsafe { libc::ioctl(self.0, req as _, arg) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn set_interface(&self, iface: u32, alt: u32) -> io::Result<()> {
        let mut arg = [iface, alt];
        self.ioctl(USBDEVFS_SETINTERFACE, arg.as_mut_ptr().cast())
    }

    /// Waits for a URB to complete, and returns it.
    fn reap(&self, timeout: Duration) -> io::Result<Option<*mut IsoUrb>> {
        let deadline = Instant::now() + timeout;
        loop {
            let mut urb: *mut IsoUrb = std::ptr::null_mut();
            match self.ioctl(USBDEVFS_REAPURBNDELAY, (&raw mut urb).cast()) {
                Ok(()) => return Ok(Some(urb)),
                Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => {}
                Err(e) => return Err(e),
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let mut pfd = libc::pollfd {
                fd: self.0,
                events: libc::POLLOUT,
                revents: 0,
            };
            unsafe { libc::poll(&mut pfd, 1, left.as_millis().max(1) as i32) };
        }
    }
}

impl Drop for Fd {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

/// Performs [`OpKind::IsoOut`] or [`OpKind::IsoIn`].
pub fn transfer(info: &DeviceInfo, op: &Op) -> Outcome {
    let fd = match Fd::open(info) {
        Ok(fd) => fd,
        Err(e) => return Outcome::fail(Status::Error, format!("opening the device failed: {e}")),
    };
    let mut iface = op.ep2 as u32;
    if let Err(e) = fd.ioctl(USBDEVFS_CLAIMINTERFACE, (&raw mut iface).cast()) {
        return Outcome::fail(Status::Error, format!("claiming interface {iface} failed: {e}"));
    }
    if let Err(e) = fd.set_interface(iface, op.arg) {
        return Outcome::fail(Status::Error, format!("SET_INTERFACE {iface} {} failed: {e}", op.arg));
    }

    let outcome = run(&fd, op);
    // Devices may hand a received packet to the firmware a frame or two after it arrives. Give
    // the last ones time before the endpoints go away.
    std::thread::sleep(Duration::from_millis(10));

    if let Err(e) = fd.set_interface(iface, 0) {
        return Outcome::fail(Status::Error, format!("SET_INTERFACE {iface} 0 failed: {e}"));
    }
    let _ = fd.ioctl(USBDEVFS_RELEASEINTERFACE, (&raw mut iface).cast());
    outcome
}

/// Received packets, for [`OpKind::IsoIn`].
#[derive(Default)]
struct InStats {
    received: u32,
    missing: u32,
    /// Zero-length packets after the first packet with data.
    empty: u32,
    last: Option<u32>,
    error: Option<String>,
}

fn run(fd: &Fd, op: &Op) -> Outcome {
    let is_in = op.kind == OpKind::IsoIn;
    let packet_len = op.chunk as usize;
    let total = op.len as usize;
    let timeout = Duration::from_millis(op.timeout_ms.into());

    let mut urbs: Vec<Box<IsoUrb>> = Vec::new();
    let mut bufs: Vec<Vec<u8>> = Vec::new();
    for _ in 0..URBS_IN_FLIGHT {
        bufs.push(vec![0; packet_len * PACKETS_PER_URB]);
        urbs.push(Box::new(IsoUrb {
            typ: USBDEVFS_URB_TYPE_ISO,
            endpoint: op.ep,
            status: 0,
            flags: USBDEVFS_URB_ISO_ASAP,
            buffer: std::ptr::null_mut(),
            buffer_length: 0,
            actual_length: 0,
            start_frame: 0,
            number_of_packets: 0,
            error_count: 0,
            signr: 0,
            usercontext: std::ptr::null_mut(),
            desc: [IsoPacketDesc::default(); PACKETS_PER_URB],
        }));
    }

    let mut submitted = 0; // packets
    let mut in_flight = 0; // URBs
    let mut sent = 0;
    let mut send_errors = 0;
    let mut stats = InStats::default();
    let mut error = None;

    // URBs are reaped in the order they were submitted, so they're used round-robin.
    let mut next_submit = 0;
    loop {
        while error.is_none() && in_flight < URBS_IN_FLIGHT && submitted < total {
            let i = next_submit % URBS_IN_FLIGHT;
            next_submit += 1;
            let n = PACKETS_PER_URB.min(total - submitted);
            let urb = &mut urbs[i];
            let buf = &mut bufs[i];
            // usbfs packs the packets of an isochronous URB back to back in its buffer.
            let mut offset = 0;
            for p in 0..n {
                // IN packets get room for a max-size packet, OUT packets are as long as they are.
                let len = if is_in {
                    packet_len
                } else {
                    let seq = (submitted + p) as u32;
                    let len = iso_packet_len(seq, packet_len);
                    iso_packet(op.seed, seq, &mut buf[offset..][..len]);
                    len
                };
                urb.desc[p] = IsoPacketDesc {
                    length: len as u32,
                    ..Default::default()
                };
                offset += len;
            }
            urb.buffer = buf.as_mut_ptr();
            urb.buffer_length = offset as i32;
            urb.number_of_packets = n as i32;
            urb.usercontext = i as *mut c_void;
            urb.status = 0;
            urb.actual_length = 0;
            urb.error_count = 0;
            let ptr: *mut IsoUrb = &mut **urb;
            if let Err(e) = fd.ioctl(USBDEVFS_SUBMITURB, ptr.cast()) {
                error = Some(Outcome::fail(Status::Error, format!("submitting a URB failed: {e}")));
                break;
            }
            submitted += n;
            in_flight += 1;
        }
        if in_flight == 0 {
            break;
        }

        let urb = match fd.reap(timeout) {
            Ok(Some(urb)) => urb,
            Ok(None) => {
                error.get_or_insert(Outcome::fail(Status::Timeout, "isochronous URB timed out"));
                for urb in &mut urbs {
                    let ptr: *mut IsoUrb = &mut **urb;
                    let _ = fd.ioctl(USBDEVFS_DISCARDURB, ptr.cast());
                }
                continue;
            }
            Err(e) => return Outcome::fail(Status::Disconnected, format!("reaping a URB failed: {e}")),
        };
        in_flight -= 1;
        let i = unsafe { (*urb).usercontext } as usize;
        let urb = &urbs[i];
        let buf = &bufs[i];
        for p in 0..urb.number_of_packets as usize {
            let d = urb.desc[p];
            if !is_in {
                if d.status == 0 {
                    sent += 1;
                } else {
                    send_errors += 1;
                }
                continue;
            }
            // A packet the device didn't send has no data, and maybe an error status. Empty packets
            // before the first one with data are fine: the device may not have been writing yet.
            if d.status == 0 && d.actual_length == 0 && stats.last.is_some() {
                stats.empty += 1;
            }
            if d.status != 0 || d.actual_length == 0 {
                continue;
            }
            let data = &buf[p * packet_len..][..d.actual_length as usize];
            if stats.error.is_some() {
                continue;
            }
            match check_iso_packet(op.seed, data) {
                Some(seq) if data.len() == iso_packet_len(seq, packet_len) => {
                    match stats.last {
                        Some(last) if seq <= last => {
                            stats.error = Some(format!("packet {seq} received after packet {last}"));
                        }
                        Some(last) => stats.missing += seq - last - 1,
                        None => {}
                    }
                    stats.last = Some(seq);
                    stats.received += 1;
                }
                _ => {
                    // Where the data goes wrong, assuming the sequence number is right.
                    let wrong_at = match data.get(..4) {
                        Some(seq) => {
                            let seq = u32::from_le_bytes(seq.try_into().unwrap());
                            check_pattern(op.seed ^ seq, 4, &data[4..]).err()
                        }
                        None => None,
                    };
                    let expected_len = check_iso_packet(op.seed, data).map(|seq| iso_packet_len(seq, packet_len));
                    stats.error = Some(format!(
                        "bad packet of {} bytes (expected {:?}) after packet {:?}, wrong from byte {:?}: {:02x?}",
                        data.len(),
                        expected_len,
                        stats.last,
                        wrong_at,
                        &data[wrong_at.unwrap_or(0).saturating_sub(4)..data.len().min(wrong_at.unwrap_or(0) + 12)]
                    ))
                }
            }
        }
    }

    if let Some(e) = error {
        return e;
    }
    if is_in {
        match stats.error {
            Some(e) => Outcome::fail(Status::Mismatch, e)
                .with(stats.received, stats.missing)
                .with_arg2(stats.empty),
            None => Outcome::ok(stats.received, stats.missing).with_arg2(stats.empty),
        }
    } else {
        Outcome::ok(sent, send_errors)
    }
}
