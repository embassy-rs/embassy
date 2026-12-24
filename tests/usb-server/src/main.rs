//! USB host side of the embassy-usb HIL tests.
//!
//! Serves every test device (`proto::VID`:`proto::PID`) that shows up: it polls the device for
//! operations, performs them as the USB host, and reports the results back. The tests themselves,
//! and all pass/fail decisions, are in the firmware (`tests/usb-client`).

mod iso;
#[path = "../../usb-client/src/proto.rs"]
mod proto;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use futures_lite::future::block_on;
use log::*;
use nusb::descriptors::TransferType;
use nusb::hotplug::HotplugEvent;
use nusb::transfer::{
    Buffer, Bulk, BulkOrInterrupt, ControlIn, ControlOut, ControlType, In, Interrupt, Out, Recipient, TransferError,
};
use nusb::{Device, DeviceId, DeviceInfo, Interface, MaybeFuture, Speed};
use proto::*;

const CTRL_TIMEOUT: Duration = Duration::from_millis(1000);
/// How long to wait for a device to come back after a port reset.
const REENUM_TIMEOUT: Duration = Duration::from_secs(5);
/// OUT transfers kept in flight, to keep the bus busy.
const OUT_IN_FLIGHT: usize = 4;

type Active = Arc<Mutex<HashSet<DeviceId>>>;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let active: Active = Default::default();
    // Watch before listing, so no device is missed in between.
    let mut watch = nusb::watch_devices().expect("failed to watch USB devices");
    for info in nusb::list_devices().wait().expect("failed to list USB devices") {
        spawn_if_test_device(&active, info);
    }
    info!("waiting for test devices {:04x}:{:04x}", VID, PID);
    while let Some(event) = block_on(watch.next()) {
        if let HotplugEvent::Connected(info) = event {
            spawn_if_test_device(&active, info);
        }
    }
}

fn spawn_if_test_device(active: &Active, info: DeviceInfo) {
    if info.vendor_id() != VID || info.product_id() != PID {
        return;
    }
    let id = info.id();
    if !active.lock().unwrap().insert(id) {
        return;
    }
    let active = active.clone();
    thread::spawn(move || {
        let name = location(&info);
        info!("{name}: connected, serial {:?}", info.serial_number());
        match serve(&name, info, &active) {
            Ok(()) => info!("{name}: done"),
            Err(e) => warn!("{name}: {e}"),
        }
    });
}

fn location(info: &DeviceInfo) -> String {
    let ports: Vec<String> = info.port_chain().iter().map(|p| p.to_string()).collect();
    format!("{}-{}", info.busnum(), ports.join("."))
}

struct Dev {
    info: DeviceInfo,
    device: Device,
    interfaces: Vec<Interface>,
}

impl Dev {
    fn open(info: DeviceInfo) -> Result<Self, String> {
        // Right after it's plugged, udev may not have given us access to the device yet.
        let start = Instant::now();
        let device = loop {
            match info.open().wait() {
                Ok(d) => break d,
                Err(e) if start.elapsed() > Duration::from_secs(2) => return Err(format!("open failed: {e}")),
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        };
        let config = device
            .active_configuration()
            .map_err(|e| format!("not configured: {e}"))?;
        let mut interfaces = Vec::new();
        for i in config.interfaces() {
            let n = i.interface_number();
            // Isochronous transfers go through `iso`, which claims the interface itself.
            let iso = i
                .alt_settings()
                .any(|a| a.endpoints().any(|e| e.transfer_type() == TransferType::Isochronous));
            if iso {
                continue;
            }
            let iface = device
                .detach_and_claim_interface(n)
                .wait()
                .map_err(|e| format!("claiming interface {n} failed: {e}"))?;
            interfaces.push(iface);
        }
        Ok(Self {
            info,
            device,
            interfaces,
        })
    }

    fn interface(&self, n: u8) -> Option<&Interface> {
        self.interfaces.iter().find(|i| i.interface_number() == n)
    }

    /// The interface that has endpoint `addr` in its current alternate setting, the endpoint type
    /// and max packet size.
    fn endpoint(&self, addr: u8) -> Option<(&Interface, TransferType)> {
        self.interfaces.iter().find_map(|i| {
            let ep = i.descriptor()?.endpoints().find(|e| e.address() == addr)?;
            Some((i, ep.transfer_type()))
        })
    }

    fn control_in(
        &self,
        control_type: ControlType,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
    ) -> Result<Vec<u8>, TransferError> {
        self.device
            .control_in(
                ControlIn {
                    control_type,
                    recipient: Recipient::Device,
                    request,
                    value,
                    index,
                    length,
                },
                CTRL_TIMEOUT,
            )
            .wait()
    }

    fn control_out(
        &self,
        control_type: ControlType,
        recipient: Recipient,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<(), TransferError> {
        self.device
            .control_out(
                ControlOut {
                    control_type,
                    recipient,
                    request,
                    value,
                    index,
                    data,
                },
                CTRL_TIMEOUT,
            )
            .wait()
    }
}

/// The outcome of an operation, with a message for the firmware's log when it failed.
struct Outcome {
    status: Status,
    actual: u32,
    arg: u32,
    arg2: u32,
    msg: String,
}

impl Outcome {
    fn ok(actual: u32, arg: u32) -> Self {
        Self {
            status: Status::Ok,
            actual,
            arg,
            arg2: 0,
            msg: String::new(),
        }
    }

    fn fail(status: Status, msg: impl Into<String>) -> Self {
        Self {
            status,
            actual: 0,
            arg: 0,
            arg2: 0,
            msg: msg.into(),
        }
    }

    fn with(mut self, actual: u32, arg: u32) -> Self {
        self.actual = actual;
        self.arg = arg;
        self
    }

    fn with_arg2(mut self, arg2: u32) -> Self {
        self.arg2 = arg2;
        self
    }
}

fn transfer_status(e: TransferError) -> Status {
    match e {
        TransferError::Stall => Status::Stall,
        TransferError::Cancelled => Status::Timeout,
        TransferError::Disconnected => Status::Disconnected,
        _ => Status::Error,
    }
}

fn transfer_fail(what: &str, e: TransferError) -> Outcome {
    Outcome::fail(transfer_status(e), format!("{what}: {e}"))
}

/// Serves a device until the test is done or it goes away. Removes it from `active` when done.
fn serve(name: &str, info: DeviceInfo, active: &Active) -> Result<(), String> {
    let mut id = info.id();
    let res = serve_inner(name, info, active, &mut id);
    active.lock().unwrap().remove(&id);
    res
}

fn serve_inner(name: &str, info: DeviceInfo, active: &Active, id: &mut DeviceId) -> Result<(), String> {
    let mut dev = Dev::open(info)?;
    let mut last_seq = None;
    let mut errors = 0;
    loop {
        let op = match dev.control_in(ControlType::Vendor, REQ_GET_OP, 0, 0, OP_LEN as u16) {
            Ok(op) => op,
            Err(TransferError::Disconnected) => return Err("disconnected".into()),
            Err(e) => {
                // The firmware stopped answering, for example because it panicked.
                errors += 1;
                if errors >= 3 {
                    return Err(format!("polling failed: {e}"));
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        errors = 0;

        let (seq, outcome) = match Op::decode(&op) {
            Ok(op) if op.kind == OpKind::None || Some(op.seq) == last_seq => {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            Ok(op) => {
                debug!("{name}: {op:?}");
                if op.kind == OpKind::Reset {
                    // The firmware completes this operation itself when it sees the reset.
                    last_seq = Some(op.seq);
                    dev = reset(dev)?;
                    // If the device came back as a new one, another thread may have picked it up.
                    let new_id = dev.info.id();
                    if new_id != *id {
                        let mut active = active.lock().unwrap();
                        if !active.insert(new_id) {
                            return Ok(());
                        }
                        active.remove(id);
                        *id = new_id;
                    }
                    continue;
                }
                (op.seq, execute(&dev, &op))
            }
            Err(e) => (
                op.get(1).copied().unwrap_or(0),
                Outcome::fail(
                    Status::Unsupported,
                    format!("usb-server can't decode op: {e:?}, update it"),
                ),
            ),
        };
        last_seq = Some(seq);
        if outcome.status != Status::Ok {
            debug!("{name}: {:?}: {}", outcome.status, outcome.msg);
        }

        let result = OpResult {
            seq,
            status: outcome.status,
            actual: outcome.actual,
            arg: outcome.arg,
            arg2: outcome.arg2,
        };
        let mut data = result.encode().to_vec();
        data.extend_from_slice(&outcome.msg.as_bytes()[..outcome.msg.len().min(MAX_MSG_LEN)]);
        if let Err(e) = dev.control_out(ControlType::Vendor, Recipient::Device, REQ_PUT_RESULT, 0, 0, &data) {
            return Err(format!("sending result failed: {e}"));
        }
        if matches!(Op::decode(&op), Ok(Op { kind: OpKind::Done, .. })) {
            return Ok(());
        }
    }
}

fn execute(dev: &Dev, op: &Op) -> Outcome {
    let timeout = Duration::from_millis(op.timeout_ms.into());
    match op.kind {
        OpKind::None | OpKind::Done => Outcome::ok(0, 0),
        OpKind::GetDescriptors => get_descriptors(dev),
        OpKind::CtrlOut => {
            let mut data = vec![0; op.len as usize];
            pattern(op.seed & 0xffff, 0, &mut data);
            match dev.control_out(
                ControlType::Vendor,
                Recipient::Device,
                REQ_CTRL_OUT,
                op.seed as u16,
                0,
                &data,
            ) {
                Ok(()) => Outcome::ok(op.len, 0),
                Err(e) => transfer_fail("control OUT", e),
            }
        }
        OpKind::CtrlIn => {
            let data = match dev.control_in(
                ControlType::Vendor,
                REQ_CTRL_IN,
                op.seed as u16,
                op.len as u16,
                op.arg as u16,
            ) {
                Ok(d) => d,
                Err(e) => return transfer_fail("control IN", e),
            };
            let expected = op.len.min(op.arg) as usize;
            if data.len() != expected {
                return Outcome::fail(
                    Status::Length,
                    format!("control IN got {} bytes, expected {expected}", data.len()),
                )
                .with(data.len() as u32, 0);
            }
            if let Err(pos) = check_pattern(op.seed & 0xffff, 0, &data) {
                return Outcome::fail(Status::Mismatch, format!("control IN data wrong at {pos}"))
                    .with(data.len() as u32, pos as u32);
            }
            Outcome::ok(data.len() as u32, 0)
        }
        OpKind::CtrlStall => {
            let res = if op.arg == 1 {
                dev.control_in(ControlType::Vendor, REQ_CTRL_STALL, 0, 0, 64).map(drop)
            } else {
                dev.control_out(ControlType::Vendor, Recipient::Device, REQ_CTRL_STALL, 0, 0, &[])
            };
            match res {
                Ok(()) => Outcome::ok(0, 0),
                Err(e) => transfer_fail("control", e),
            }
        }
        OpKind::Out => match dev.endpoint(op.ep) {
            Some((iface, TransferType::Bulk)) => transfer_out::<Bulk>(iface, op, timeout),
            Some((iface, TransferType::Interrupt)) => transfer_out::<Interrupt>(iface, op, timeout),
            _ => Outcome::fail(Status::Error, format!("no bulk/interrupt endpoint {:02x}", op.ep)),
        },
        OpKind::In => match dev.endpoint(op.ep) {
            Some((iface, TransferType::Bulk)) => transfer_in::<Bulk>(iface, op, timeout),
            Some((iface, TransferType::Interrupt)) => transfer_in::<Interrupt>(iface, op, timeout),
            _ => Outcome::fail(Status::Error, format!("no bulk/interrupt endpoint {:02x}", op.ep)),
        },
        OpKind::InOut => {
            let out_op = Op {
                kind: OpKind::Out,
                ..*op
            };
            let in_op = Op {
                kind: OpKind::In,
                ep: op.ep2,
                seed: op.seed.wrapping_add(1),
                ..*op
            };
            let (o, i) = thread::scope(|s| {
                let o = s.spawn(|| execute(dev, &out_op));
                let i = s.spawn(|| execute(dev, &in_op));
                (o.join().unwrap(), i.join().unwrap())
            });
            let (status, msg) = if o.status != Status::Ok {
                (o.status, format!("OUT: {}", o.msg))
            } else if i.status != Status::Ok {
                (i.status, format!("IN: {}", i.msg))
            } else {
                (Status::Ok, String::new())
            };
            Outcome {
                status,
                actual: o.actual,
                arg: i.actual,
                arg2: 0,
                msg,
            }
        }
        OpKind::SetAlt => match dev.interface(op.ep) {
            Some(iface) => match iface.set_alt_setting(op.arg as u8).wait() {
                Ok(()) => Outcome::ok(0, 0),
                Err(e) => Outcome::fail(Status::Error, format!("SET_INTERFACE failed: {e}")),
            },
            None => Outcome::fail(Status::Error, format!("no interface {}", op.ep)),
        },
        OpKind::ClearHalt => {
            let is_in = op.ep & 0x80 != 0;
            let res = match (dev.endpoint(op.ep), is_in) {
                (Some((i, TransferType::Bulk)), true) => {
                    i.endpoint::<Bulk, In>(op.ep).and_then(|mut e| e.clear_halt().wait())
                }
                (Some((i, TransferType::Bulk)), false) => {
                    i.endpoint::<Bulk, Out>(op.ep).and_then(|mut e| e.clear_halt().wait())
                }
                (Some((i, TransferType::Interrupt)), true) => i
                    .endpoint::<Interrupt, In>(op.ep)
                    .and_then(|mut e| e.clear_halt().wait()),
                (Some((i, TransferType::Interrupt)), false) => i
                    .endpoint::<Interrupt, Out>(op.ep)
                    .and_then(|mut e| e.clear_halt().wait()),
                _ => return Outcome::fail(Status::Error, format!("no bulk/interrupt endpoint {:02x}", op.ep)),
            };
            match res {
                Ok(()) => Outcome::ok(0, 0),
                Err(e) => Outcome::fail(Status::Error, format!("CLEAR_FEATURE(ENDPOINT_HALT) failed: {e}")),
            }
        }
        OpKind::SetHalt => {
            const SET_FEATURE: u8 = 0x03;
            const ENDPOINT_HALT: u16 = 0;
            match dev.control_out(
                ControlType::Standard,
                Recipient::Endpoint,
                SET_FEATURE,
                ENDPOINT_HALT,
                op.ep.into(),
                &[],
            ) {
                Ok(()) => Outcome::ok(0, 0),
                Err(e) => transfer_fail("SET_FEATURE(ENDPOINT_HALT)", e),
            }
        }
        OpKind::IsoOut | OpKind::IsoIn => iso::transfer(&dev.info, op),
        OpKind::Reset => unreachable!(),
    }
}

/// Sends `op.len` bytes of the pattern, as transfers of up to `op.chunk` bytes.
fn transfer_out<T: BulkOrInterrupt>(iface: &Interface, op: &Op, timeout: Duration) -> Outcome {
    let mut ep = match iface.endpoint::<T, Out>(op.ep) {
        Ok(ep) => ep,
        Err(e) => return Outcome::fail(Status::Error, format!("opening endpoint {:02x} failed: {e}", op.ep)),
    };
    let len = op.len as usize;
    let chunk = (op.chunk as usize).max(1);
    let mut submitted = 0;
    let mut sent = 0;
    loop {
        while ep.pending() < OUT_IN_FLIGHT && submitted < len {
            let n = chunk.min(len - submitted);
            let mut buf = Buffer::new(n);
            pattern(op.seed, submitted, buf.extend_fill(n, 0));
            ep.submit(buf);
            submitted += n;
        }
        if ep.pending() == 0 {
            break;
        }
        match ep.wait_next_complete(timeout) {
            Some(c) => match c.status {
                Ok(()) => sent += c.actual_len,
                Err(e) => {
                    drain(&mut ep);
                    return transfer_fail(&format!("OUT {:02x} after {sent} bytes", op.ep), e).with(sent as u32, 0);
                }
            },
            None => {
                drain(&mut ep);
                return Outcome::fail(
                    Status::Timeout,
                    format!("OUT {:02x} timed out after {sent} bytes", op.ep),
                )
                .with(sent as u32, 0);
            }
        }
    }
    if op.arg & FLAG_ZLP != 0 {
        let c = ep.transfer_blocking(Buffer::new(0), timeout);
        if let Err(e) = c.status {
            return transfer_fail(&format!("OUT {:02x} ZLP", op.ep), e).with(sent as u32, 0);
        }
    }
    Outcome::ok(sent as u32, 0)
}

/// Receives `op.len` bytes and checks they are the pattern. Requests up to `op.chunk` bytes per
/// transfer, but never more than what's left, so the last transfer ends exactly at `op.len`.
fn transfer_in<T: BulkOrInterrupt>(iface: &Interface, op: &Op, timeout: Duration) -> Outcome {
    let mut ep = match iface.endpoint::<T, In>(op.ep) {
        Ok(ep) => ep,
        Err(e) => return Outcome::fail(Status::Error, format!("opening endpoint {:02x} failed: {e}", op.ep)),
    };
    let mps = ep.max_packet_size();
    let len = op.len as usize;
    let chunk = (op.chunk as usize).max(1).next_multiple_of(mps);
    let mut got = 0;
    while got < len {
        let req = chunk.min((len - got).next_multiple_of(mps));
        let c = ep.transfer_blocking(Buffer::new(req), timeout);
        if let Err(e) = c.status {
            return transfer_fail(&format!("IN {:02x} after {got} bytes", op.ep), e).with(got as u32, 0);
        }
        if c.buffer.is_empty() {
            return Outcome::fail(
                Status::Length,
                format!("IN {:02x}: unexpected ZLP after {got} bytes", op.ep),
            )
            .with(got as u32, 0);
        }
        if let Err(pos) = check_pattern(op.seed, got, &c.buffer) {
            return Outcome::fail(Status::Mismatch, format!("IN {:02x}: data wrong at byte {pos}", op.ep))
                .with(got as u32, pos as u32);
        }
        got += c.buffer.len();
    }
    if got != len {
        return Outcome::fail(
            Status::Length,
            format!("IN {:02x}: got {got} bytes, expected {len}", op.ep),
        )
        .with(got as u32, 0);
    }
    if op.arg & FLAG_ZLP != 0 {
        let c = ep.transfer_blocking(Buffer::new(mps), timeout);
        if let Err(e) = c.status {
            return transfer_fail(&format!("IN {:02x} ZLP", op.ep), e).with(got as u32, 0);
        }
        if !c.buffer.is_empty() {
            return Outcome::fail(
                Status::Length,
                format!("IN {:02x}: got {} bytes instead of a ZLP", op.ep, c.buffer.len()),
            )
            .with(got as u32, 0);
        }
    }
    Outcome::ok(got as u32, 0)
}

fn drain<T: BulkOrInterrupt, D: nusb::transfer::EndpointDirection>(ep: &mut nusb::Endpoint<T, D>) {
    ep.cancel_all();
    while ep.pending() > 0 {
        ep.wait_next_complete(Duration::from_secs(1));
    }
}

/// Reads the descriptors the way hosts do, with several `wLength`s, and checks they agree.
fn get_descriptors(dev: &Dev) -> Outcome {
    match check_descriptors(dev) {
        Ok(mps0) => {
            let speed = match dev.device.speed() {
                Some(Speed::Low) => speed::LOW,
                Some(Speed::Full) => speed::FULL,
                Some(Speed::High) => speed::HIGH,
                Some(Speed::Super | Speed::SuperPlus) => speed::SUPER,
                _ => speed::UNKNOWN,
            };
            Outcome::ok(mps0.into(), speed)
        }
        Err(o) => o,
    }
}

fn check_descriptors(dev: &Dev) -> Result<u8, Outcome> {
    let get = |ty: u8, index: u8, lang: u16, len: u16| {
        const GET_DESCRIPTOR: u8 = 0x06;
        dev.control_in(
            ControlType::Standard,
            GET_DESCRIPTOR,
            (ty as u16) << 8 | index as u16,
            lang,
            len,
        )
        .map_err(|e| transfer_fail(&format!("GET_DESCRIPTOR({ty}, {index}) with wLength {len}"), e))
    };
    let bad = |msg: String| Outcome::fail(Status::Error, msg);

    // Device descriptor.
    let dd = get(1, 0, 0, 18)?;
    if dd.len() != 18 || dd[0] != 18 || dd[1] != 1 {
        return Err(bad(format!("bad device descriptor {dd:02x?}")));
    }
    for len in [8, 64, 255] {
        let d = get(1, 0, 0, len)?;
        if d[..] != dd[..dd.len().min(len.into())] {
            return Err(bad(format!("device descriptor with wLength {len} is {d:02x?}")));
        }
    }

    // Configuration descriptor, with lengths around its size and around packet boundaries.
    let head = get(2, 0, 0, 9)?;
    if head.len() != 9 || head[1] != 2 {
        return Err(bad(format!("bad configuration descriptor header {head:02x?}")));
    }
    let total = u16::from_le_bytes([head[2], head[3]]);
    let full = get(2, 0, 0, total)?;
    if full.len() != total as usize || full[..9] != head[..] {
        return Err(bad(format!(
            "configuration descriptor is {} bytes, wTotalLength {total}",
            full.len()
        )));
    }
    for len in [total - 1, total + 1, 63, 64, 65, 127, 128, 129, 255, 4096] {
        let d = get(2, 0, 0, len)?;
        if d[..] != full[..full.len().min(len.into())] {
            return Err(bad(format!(
                "configuration descriptor with wLength {len} is {} bytes",
                d.len()
            )));
        }
    }
    let mut i = 0;
    while i < full.len() {
        let l = full[i] as usize;
        if l < 2 || i + l > full.len() {
            return Err(bad(format!(
                "bad descriptor length {l} at {i} in the configuration descriptor"
            )));
        }
        i += l;
    }

    // String descriptors.
    let langs = get(3, 0, 0, 255)?;
    if langs.len() < 4 || langs[0] as usize != langs.len() || langs[1] != 3 {
        return Err(bad(format!("bad language ID string descriptor {langs:02x?}")));
    }
    let lang = u16::from_le_bytes([langs[2], langs[3]]);
    for index in [dd[14], dd[15], dd[16]] {
        if index == 0 {
            continue;
        }
        let s = get(3, index, lang, 255)?;
        if s.len() < 2 || s[0] as usize != s.len() || s[1] != 3 || s.len() % 2 != 0 {
            return Err(bad(format!("bad string descriptor {index}: {s:02x?}")));
        }
        let h = get(3, index, lang, 2)?;
        if h[..] != s[..2] {
            return Err(bad(format!("string descriptor {index} with wLength 2 is {h:02x?}")));
        }
    }

    // BOS descriptor, from USB 2.01.
    if u16::from_le_bytes([dd[2], dd[3]]) >= 0x0201 {
        let head = get(15, 0, 0, 5)?;
        if head.len() != 5 || head[1] != 15 {
            return Err(bad(format!("bad BOS descriptor header {head:02x?}")));
        }
        let total = u16::from_le_bytes([head[2], head[3]]);
        let full = get(15, 0, 0, total)?;
        if full.len() != total as usize || full[..5] != head[..] {
            return Err(bad(format!(
                "BOS descriptor is {} bytes, wTotalLength {total}",
                full.len()
            )));
        }
    }

    Ok(dd[7])
}

/// Resets the port, then opens the device again once it's back.
fn reset(dev: Dev) -> Result<Dev, String> {
    let bus = dev.info.busnum();
    let ports = dev.info.port_chain().to_vec();
    dev.device.reset().wait().map_err(|e| format!("reset failed: {e}"))?;
    drop(dev);

    let start = Instant::now();
    loop {
        thread::sleep(Duration::from_millis(50));
        if start.elapsed() > REENUM_TIMEOUT {
            return Err("device didn't come back after reset".into());
        }
        let Ok(mut devices) = nusb::list_devices().wait() else {
            continue;
        };
        let Some(info) = devices.find(|d| d.busnum() == bus && d.port_chain() == ports) else {
            continue;
        };
        if let Ok(dev) = Dev::open(info) {
            return Ok(dev);
        }
    }
}
