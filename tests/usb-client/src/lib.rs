//! Device side of the USB HIL tests: one battery of tests for the USB device driver of every HAL.
//!
//! The tests use embassy-usb the way an application does, so they test the HAL's driver together
//! with the embassy-usb device stack. The USB host is `usb-server` (`tests/usb-server`), running on
//! the machine the board's USB port is plugged into. See [`proto`] for how the two talk.
//!
//! A HAL's test calls [`run`] with a [`DriverFactory`]. The tests enumerate several times with
//! different settings, so they create (and drop) the driver several times.
#![no_std]

pub mod proto;

use core::cell::{Cell, RefCell};
use core::future::Future;
use core::pin::pin;

use defmt::{Format, assert, assert_eq, info, panic, unwrap};
use embassy_futures::join::join;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embassy_usb::control::{InResponse, OutResponse, Recipient, Request, RequestType};
use embassy_usb::descriptor::{SynchronizationType, UsageType};
use embassy_usb::driver::{
    Direction, Driver, Endpoint, EndpointAddress, EndpointError, EndpointIn, EndpointOut, Speed,
};
use embassy_usb::{Builder, EndpointOptions, Handler, UsbDevice};
use proto::*;

/// Creates the HAL's USB driver.
///
/// The driver borrows the factory, so the factory holds the peripherals and buffers and lends
/// them to each driver it creates.
pub trait DriverFactory {
    type Driver<'a>: Driver<'a>
    where
        Self: 'a;

    fn create(&mut self) -> Self::Driver<'_>;
}

/// What the driver and the board can do.
pub struct Caps {
    /// Name of the board, the serial number of the test device.
    pub name: &'static str,
    /// Whether the device runs at high speed.
    pub high_speed: bool,
    /// Lowest acceptable bulk throughput in each direction, in kB/s. Half of it when both
    /// directions run at once.
    pub min_bulk_kbytes_per_sec: u32,
    /// Max packet size of the bulk endpoints, or `None` for the largest one at the device's
    /// speed. Chips with little packet memory need smaller ones.
    pub bulk_max_packet_size: Option<u16>,
    /// Max packet size of the interrupt endpoints.
    pub interrupt_max_packet_size: u16,
    /// Max packet size of the isochronous endpoints, or `None` to skip the isochronous tests.
    /// At most 512.
    pub iso_max_packet_size: Option<u16>,
    #[cfg(feature = "buffered")]
    pub last_endpoint: usize,
    #[cfg(feature = "buffered")]
    pub check_buffers: fn(embassy_usb::driver::EndpointInfo, u8) -> u8,
    #[cfg(feature = "buffered")]
    pub iso_in_armed: fn(EndpointAddress) -> bool,
    #[cfg(feature = "buffered")]
    pub reset_waker: fn(usize) -> (core::task::Waker, &'static core::sync::atomic::AtomicBool),
}

/// Size of the control buffer, and the largest control transfer tested.
const CONTROL_BUF_LEN: usize = 1024;
/// Largest transfer done by the device in one call. Some tests need room for more than two
/// max-size packets, which are 512 bytes at high speed.
const DEV_BUF_LEN: usize = 2048;
/// How long an operation, both sides, may take.
const OP_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the device side may take after the host is done.
const DEV_TIMEOUT: Duration = Duration::from_secs(2);

/// Runs all the tests.
pub async fn run<F: DriverFactory>(factory: &mut F, caps: &Caps) {
    // Most tests run in one session, with the usual control endpoint max packet size. Once with
    // one buffer per endpoint, and once with two, which drivers that support it implement with
    // a different code path.
    let mut driver_speed = Speed::Full;
    for buffers in [1, 2] {
        driver_speed = session(factory, caps, 64, buffers, Layout::Bulk, async |s| {
            test_descriptors(s, caps, 64).await;
            test_control(s, 64).await;
            test_bulk(s).await;
            test_bulk_throughput(s, caps).await;
            test_interrupt(s).await;
            test_halt(s).await;
            test_alt_setting(s).await;
            test_reset(s).await;
            #[cfg(feature = "buffered")]
            test_buffered(s, caps).await;
        })
        .await;
    }

    if let Some(mps) = caps.iso_max_packet_size {
        for buffers in [1, 2] {
            // Every frame, and every 8 frames: with a service interval longer than a frame, the
            // host's polls only come in some frames, which the device must find.
            for interval_ms in [1, 8] {
                session(
                    factory,
                    caps,
                    64,
                    buffers,
                    Layout::Iso { mps, interval_ms },
                    async |s| {
                        test_iso(s).await;
                        test_iso_pauses(s).await;
                    },
                )
                .await;
            }
        }
    }

    // The other control endpoint max packet sizes, which only a device that can't run at high
    // speed may use. Each one is a new driver, so this also tests dropping the driver and
    // creating it again.
    if driver_speed == Speed::Full {
        for mps0 in [8, 16, 32] {
            session(factory, caps, mps0, 1, Layout::Bulk, async |s| {
                test_descriptors(s, caps, mps0).await;
                test_control(s, mps0).await;
                test_bulk(s).await;
            })
            .await;
        }
    }

    info!("all USB tests passed");
}

// ===== Sessions

struct Storage<'a> {
    state: State,
    handler: Option<TestHandler<'a>>,
    config_descriptor: [u8; 256],
    bos_descriptor: [u8; 64],
    control_buf: [u8; CONTROL_BUF_LEN],
}

impl Storage<'_> {
    fn new() -> Self {
        Self {
            state: State::new(),
            handler: None,
            config_descriptor: [0; 256],
            bos_descriptor: [0; 64],
            control_buf: [0; CONTROL_BUF_LEN],
        }
    }
}

/// What the endpoints of interface 1 are.
#[derive(Clone, Copy)]
enum Layout {
    Bulk,
    /// Isochronous, with this max packet size and service interval.
    Iso {
        mps: u16,
        interval_ms: u8,
    },
}

/// One enumeration of the test device, with the endpoints the tests use.
///
/// Interface 0 has a bulk and an interrupt endpoint in each direction. Interface 1 has no
/// endpoints in alternate setting 0 and one in each direction in alternate setting 1, bulk or
/// isochronous depending on the [`Layout`]. That's 3 endpoints in each direction besides the
/// control endpoint, which every driver has.
struct Session<'a, D: Driver<'a>> {
    host: &'a State,
    bulk_in: D::EndpointIn,
    bulk_out: D::EndpointOut,
    int_in: D::EndpointIn,
    int_out: D::EndpointOut,
    alt_in: D::EndpointIn,
    alt_out: D::EndpointOut,
    #[cfg(feature = "buffered")]
    bulk_buffers: u8,
    #[cfg(feature = "buffered")]
    iso_in_armed: Option<fn(EndpointAddress) -> bool>,
}

fn build<'a, D: Driver<'a>>(
    driver: D,
    storage: &'a mut Storage<'a>,
    caps: &Caps,
    mps0: u8,
    buffers: u8,
    layout: Layout,
) -> (UsbDevice<'a, D>, Session<'a, D>) {
    let Storage {
        state,
        handler,
        config_descriptor,
        bos_descriptor,
        control_buf,
    } = storage;
    let state: &'a State = state;

    let mut config = embassy_usb::Config::new(VID, PID);
    config.manufacturer = Some("Embassy");
    config.product = Some("embassy-usb test");
    config.serial_number = Some(caps.name);
    config.max_packet_size_0 = mps0;

    let mut builder = Builder::new(driver, config, config_descriptor, bos_descriptor, &mut [], control_buf);
    let mut options = EndpointOptions::new();
    options.buffers = buffers;
    let mut bulk_options = options;
    bulk_options.max_packet_size = caps.bulk_max_packet_size;
    builder.handler(handler.insert(TestHandler { state }));

    let mut func = builder.function(0xff, 0, 0);
    let mut iface = func.interface();
    let mut alt = iface.alt_setting(0xff, 0, 0, None);
    #[cfg(feature = "buffered")]
    let index = Some(caps.last_endpoint);
    #[cfg(not(feature = "buffered"))]
    let index = None;
    let addr = |dir| index.map(|n| EndpointAddress::from_parts(n, dir));
    let bulk_in = alt.endpoint_bulk_in(addr(Direction::In), bulk_options);
    let bulk_out = alt.endpoint_bulk_out(addr(Direction::Out), bulk_options);
    let int_in = alt.endpoint_interrupt_in(None, caps.interrupt_max_packet_size, 1);
    let int_out = alt.endpoint_interrupt_out(None, caps.interrupt_max_packet_size, 1);
    drop(func);

    let mut func = builder.function(0xff, 0, 0);
    let mut iface = func.interface();
    iface.alt_setting(0xff, 0, 0, None);
    let mut alt = iface.alt_setting(0xff, 0, 0, None);
    let (alt_in, alt_out) = match layout {
        Layout::Bulk => (
            alt.endpoint_bulk_in(None, bulk_options),
            alt.endpoint_bulk_out(None, bulk_options),
        ),
        Layout::Iso { mps, interval_ms } => (
            alt.endpoint_isochronous_in(
                None,
                mps,
                interval_ms,
                SynchronizationType::Asynchronous,
                UsageType::DataEndpoint,
                &[],
                options,
            ),
            alt.endpoint_isochronous_out(
                None,
                mps,
                interval_ms,
                SynchronizationType::Asynchronous,
                UsageType::DataEndpoint,
                &[],
                options,
            ),
        ),
    };
    drop(func);

    #[cfg(feature = "buffered")]
    let (bulk_buffers, iso_in_armed) = {
        assert_eq!(bulk_in.info().addr.index(), caps.last_endpoint);
        assert_eq!(bulk_out.info().addr.index(), caps.last_endpoint);
        let depth = (caps.check_buffers)(bulk_in.info(), buffers);
        assert_eq!((caps.check_buffers)(bulk_out.info(), buffers), depth);
        (caps.check_buffers)(int_in.info(), 1);
        (caps.check_buffers)(int_out.info(), 1);
        let alt_depth = (caps.check_buffers)(alt_in.info(), buffers);
        (caps.check_buffers)(alt_out.info(), buffers);
        (depth, (alt_depth == 1).then_some(caps.iso_in_armed))
    };
    let device = builder.build();
    let session = Session {
        host: state,
        bulk_in,
        bulk_out,
        int_in,
        int_out,
        alt_in,
        alt_out,
        #[cfg(feature = "buffered")]
        bulk_buffers,
        #[cfg(feature = "buffered")]
        iso_in_armed,
    };
    (device, session)
}

/// Enumerates the test device, runs `tests` while it's up, and tells the server it's done.
async fn session<F: DriverFactory>(
    factory: &mut F,
    caps: &Caps,
    mps0: u8,
    buffers: u8,
    layout: Layout,
    tests: impl for<'a, 'b> AsyncFnOnce(&'b mut Session<'a, F::Driver<'a>>),
) -> Speed {
    info!(
        "=== enumerating, control max packet size {}, {} buffers per endpoint",
        mps0, buffers
    );
    let mut storage = Storage::new();
    let driver = factory.create();
    #[cfg(feature = "buffered")]
    Timer::after_millis(25).await;
    let driver_speed = driver.max_speed();
    let (mut device, mut s) = build(driver, &mut storage, caps, mps0, buffers, layout);
    let tests = async {
        tests(&mut s).await;
        s.host.op_ok("done", Op::new(OpKind::Done)).await;
        // Let the host finish the status stage of the request that brought the result.
        Timer::after_millis(10).await;
    };
    match select(device.run(), tests).await {
        Either::First(_) => unreachable!(),
        Either::Second(()) => {}
    }
    device.disable().await;
    driver_speed
}

// ===== Talking to the server

#[derive(Clone, Copy, Default)]
struct CtrlOutLog {
    count: u32,
    len: usize,
    ok: bool,
}

/// State shared by the tests and the [`Handler`].
struct State {
    /// The operation the server gets, encoded.
    op: Cell<[u8; OP_LEN]>,
    /// Sequence number and kind of the operation in progress.
    pending: Cell<Option<(u8, OpKind)>>,
    seq: Cell<u8>,
    result: Signal<NoopRawMutex, OpResult>,
    /// The message that came with the last result.
    msg: RefCell<([u8; MAX_MSG_LEN], usize)>,
    ctrl_out: Cell<CtrlOutLog>,
    resets: Cell<u32>,
    configured: Cell<bool>,
    configured_signal: Signal<NoopRawMutex, ()>,
}

impl State {
    fn new() -> Self {
        Self {
            op: Cell::new(Op::new(OpKind::None).encode()),
            pending: Cell::new(None),
            seq: Cell::new(0),
            result: Signal::new(),
            msg: RefCell::new(([0; MAX_MSG_LEN], 0)),
            ctrl_out: Cell::new(CtrlOutLog::default()),
            resets: Cell::new(0),
            configured: Cell::new(false),
            configured_signal: Signal::new(),
        }
    }

    fn complete(&self, result: OpResult) {
        self.pending.set(None);
        self.op.set(Op::new(OpKind::None).encode());
        self.result.signal(result);
    }

    /// Has the server perform `op`, and returns how it went.
    async fn op(&self, mut op: Op) -> OpResult {
        let seq = self.seq.get().wrapping_add(1);
        self.seq.set(seq);
        op.seq = seq;
        self.result.reset();
        self.msg.borrow_mut().1 = 0;
        self.pending.set(Some((seq, op.kind)));
        self.op.set(op.encode());
        match with_timeout(OP_TIMEOUT, self.result.wait()).await {
            Ok(r) => r,
            Err(_) => panic!("no result for {} from usb-server. Is it running?", op.kind),
        }
    }

    /// Has the server perform `op`, and fails the test if it didn't go well.
    async fn op_ok(&self, what: &str, op: Op) -> OpResult {
        let r = self.op(op).await;
        self.check(what, r, Status::Ok);
        r
    }

    /// Fails the test if `r` doesn't have status `expected`.
    fn check(&self, what: &str, r: OpResult, expected: Status) {
        if r.status != expected {
            let msg = self.msg.borrow();
            let msg = core::str::from_utf8(&msg.0[..msg.1]).unwrap_or("?");
            panic!("{}: host: {}, expected {}: {}", what, r.status, expected, msg);
        }
    }

    /// Has the server perform `op` while the device does its side, `dev`.
    ///
    /// When the server fails, `dev` is dropped and its result is `None`. Otherwise, `dev` gets
    /// [`DEV_TIMEOUT`] after the server is done, and the result is `None` if it timed out.
    async fn transact<T>(&self, op: Op, dev: impl Future<Output = T>) -> (OpResult, Option<T>) {
        let mut host = pin!(self.op(op));
        let mut dev = pin!(dev);
        match select(host.as_mut(), dev.as_mut()).await {
            Either::First(r) if r.status != Status::Ok => (r, None),
            Either::First(r) => (r, with_timeout(DEV_TIMEOUT, dev).await.ok()),
            Either::Second(d) => (host.await, Some(d)),
        }
    }

    async fn wait_configured(&self) {
        let res = with_timeout(Duration::from_secs(5), async {
            while !self.configured.get() {
                self.configured_signal.wait().await;
            }
        })
        .await;
        unwrap!(res, "device not configured again");
    }
}

struct TestHandler<'a> {
    state: &'a State,
}

impl Handler for TestHandler<'_> {
    fn reset(&mut self) {
        let s = self.state;
        s.resets.set(s.resets.get() + 1);
        s.configured.set(false);
        // The server can't report how a reset went, since it's a reset. Seeing it is enough.
        if let Some((seq, OpKind::Reset)) = s.pending.get() {
            s.complete(OpResult {
                seq,
                status: Status::Ok,
                actual: 0,
                arg: 0,
                arg2: 0,
            });
        }
    }

    fn configured(&mut self, configured: bool) {
        self.state.configured.set(configured);
        self.state.configured_signal.signal(());
    }

    fn control_out(&mut self, req: Request, data: &[u8]) -> Option<OutResponse> {
        if (req.request_type, req.recipient) != (RequestType::Vendor, Recipient::Device) {
            return None;
        }
        let s = self.state;
        match req.request {
            REQ_PUT_RESULT => {
                if let (Some(r), Some((seq, _))) = (OpResult::decode(data), s.pending.get())
                    && r.seq == seq
                {
                    let mut msg = s.msg.borrow_mut();
                    let m = &data[RESULT_LEN..];
                    let n = m.len().min(MAX_MSG_LEN);
                    msg.0[..n].copy_from_slice(&m[..n]);
                    msg.1 = n;
                    drop(msg);
                    s.complete(r);
                }
                Some(OutResponse::Accepted)
            }
            REQ_CTRL_OUT => {
                let mut log = s.ctrl_out.get();
                log.count += 1;
                log.len = data.len();
                log.ok = data.len() == req.length as usize && check_pattern(req.value.into(), 0, data).is_ok();
                s.ctrl_out.set(log);
                Some(OutResponse::Accepted)
            }
            REQ_CTRL_STALL => Some(OutResponse::Rejected),
            _ => None,
        }
    }

    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        if (req.request_type, req.recipient) != (RequestType::Vendor, Recipient::Device) {
            return None;
        }
        match req.request {
            REQ_GET_OP => {
                buf[..OP_LEN].copy_from_slice(&self.state.op.get());
                Some(InResponse::Accepted(&buf[..OP_LEN]))
            }
            REQ_CTRL_IN => {
                let len = req.index as usize;
                if len > buf.len() {
                    return Some(InResponse::Rejected);
                }
                pattern(req.value.into(), 0, &mut buf[..len]);
                Some(InResponse::Accepted(&buf[..len]))
            }
            REQ_CTRL_STALL => Some(InResponse::Rejected),
            _ => None,
        }
    }
}

impl Format for OpKind {
    fn format(&self, f: defmt::Formatter) {
        let name = match self {
            OpKind::None => "None",
            OpKind::GetDescriptors => "GetDescriptors",
            OpKind::CtrlOut => "CtrlOut",
            OpKind::CtrlIn => "CtrlIn",
            OpKind::CtrlStall => "CtrlStall",
            OpKind::Out => "Out",
            OpKind::In => "In",
            OpKind::InOut => "InOut",
            OpKind::SetAlt => "SetAlt",
            OpKind::ClearHalt => "ClearHalt",
            OpKind::SetHalt => "SetHalt",
            OpKind::Reset => "Reset",
            OpKind::Done => "Done",
            OpKind::IsoOut => "IsoOut",
            OpKind::IsoIn => "IsoIn",
        };
        defmt::write!(f, "{=str}", name)
    }
}

impl Format for Status {
    fn format(&self, f: defmt::Formatter) {
        let name = match self {
            Status::Ok => "Ok",
            Status::Stall => "Stall",
            Status::Timeout => "Timeout",
            Status::Mismatch => "Mismatch",
            Status::Length => "Length",
            Status::Disconnected => "Disconnected",
            Status::Error => "Error",
            Status::Unsupported => "Unsupported",
        };
        defmt::write!(f, "{=str}", name)
    }
}

// ===== Operations

fn out_op(ep: &impl Endpoint, len: usize, chunk: usize, seed: u32, zlp: bool) -> Op {
    Op {
        ep: ep.info().addr.into(),
        len: len as u32,
        chunk: chunk as u32,
        seed,
        arg: if zlp { FLAG_ZLP } else { 0 },
        ..Op::new(OpKind::Out)
    }
}

fn in_op(ep: &impl Endpoint, len: usize, chunk: usize, seed: u32, zlp: bool) -> Op {
    Op {
        kind: OpKind::In,
        ..out_op(ep, len, chunk, seed, zlp)
    }
}

fn ep_op(kind: OpKind, ep: &impl Endpoint) -> Op {
    Op {
        ep: ep.info().addr.into(),
        ..Op::new(kind)
    }
}

fn set_alt_op(iface: u8, alt: u8) -> Op {
    Op {
        ep: iface,
        arg: alt.into(),
        ..Op::new(OpKind::SetAlt)
    }
}

#[derive(Debug, Format)]
enum DevError {
    Endpoint(EndpointError),
    /// Wrong data at this stream position.
    Mismatch(usize),
    /// Received this many bytes, more than expected, or a ZLP where data was expected.
    Length(usize),
}

impl From<EndpointError> for DevError {
    fn from(e: EndpointError) -> Self {
        Self::Endpoint(e)
    }
}

/// Receives `len` bytes of the pattern, reading up to `chunk` bytes at a time, then a ZLP if `zlp`.
async fn dev_recv(ep: &mut impl EndpointOut, seed: u32, len: usize, chunk: usize, zlp: bool) -> Result<(), DevError> {
    let mut buf = [0; DEV_BUF_LEN];
    let mut got = 0;
    while got < len {
        let n = chunk.min(len - got);
        let r = ep.read_transfer(&mut buf[..n]).await?;
        if r == 0 {
            return Err(DevError::Length(got));
        }
        check_pattern(seed, got, &buf[..r]).map_err(DevError::Mismatch)?;
        got += r;
    }
    if zlp {
        let mps = ep.info().max_packet_size as usize;
        let r = ep.read_transfer(&mut buf[..mps]).await?;
        if r != 0 {
            return Err(DevError::Length(got + r));
        }
    }
    Ok(())
}

/// Sends `len` bytes of the pattern, up to `chunk` bytes at a time. If `zlp`, the last write ends
/// with a ZLP, which is sent when it's a multiple of the max packet size.
async fn dev_send(ep: &mut impl EndpointIn, seed: u32, len: usize, chunk: usize, zlp: bool) -> Result<(), DevError> {
    let mut buf = [0; DEV_BUF_LEN];
    if len == 0 {
        ep.write_transfer(&[], true).await?;
        return Ok(());
    }
    let mut sent = 0;
    while sent < len {
        let n = chunk.min(len - sent);
        pattern(seed, sent, &mut buf[..n]);
        sent += n;
        ep.write_transfer(&buf[..n], zlp && sent == len).await?;
    }
    Ok(())
}

/// Sends `len` bytes from the host to `ep`, and checks the device got them.
async fn transfer_out(
    host: &State,
    what: &str,
    ep: &mut impl EndpointOut,
    len: usize,
    host_chunk: usize,
    dev_chunk: usize,
    zlp: bool,
) {
    let seed = len as u32 ^ 0x5a5a_0000;
    let op = out_op(ep, len, host_chunk, seed, zlp);
    let (r, d) = host.transact(op, dev_recv(ep, seed, len, dev_chunk, zlp)).await;
    host.check(what, r, Status::Ok);
    match d {
        Some(Ok(())) => {}
        Some(Err(e)) => panic!("{}: device: {}", what, e),
        None => panic!("{}: device: timed out", what),
    }
}

/// Sends `len` bytes from `ep` to the host, and checks the host got them.
async fn transfer_in(
    host: &State,
    what: &str,
    ep: &mut impl EndpointIn,
    len: usize,
    host_chunk: usize,
    dev_chunk: usize,
    zlp: bool,
) {
    let seed = len as u32 ^ 0xa5a5_0000;
    let op = in_op(ep, len, host_chunk, seed, zlp);
    let (r, d) = host.transact(op, dev_send(ep, seed, len, dev_chunk, zlp)).await;
    host.check(what, r, Status::Ok);
    match d {
        Some(Ok(())) => {}
        Some(Err(e)) => panic!("{}: device: {}", what, e),
        None => panic!("{}: device: timed out", what),
    }
}

// ===== Tests

async fn test_descriptors<'a, D: Driver<'a>>(s: &mut Session<'a, D>, caps: &Caps, mps0: u8) {
    info!("descriptors");
    let r = s.host.op_ok("descriptors", Op::new(OpKind::GetDescriptors)).await;
    assert_eq!(r.actual, mps0 as u32, "bMaxPacketSize0");
    let expected_speed = if caps.high_speed { speed::HIGH } else { speed::FULL };
    assert_eq!(r.arg, expected_speed, "speed");
}

async fn test_control<'a, D: Driver<'a>>(s: &mut Session<'a, D>, mps0: u8) {
    let mps0 = mps0 as usize;
    let host = s.host;

    info!("control OUT");
    for len in [
        0,
        1,
        mps0 - 1,
        mps0,
        mps0 + 1,
        2 * mps0,
        2 * mps0 + 1,
        255,
        256,
        1000,
        CONTROL_BUF_LEN,
    ] {
        let seed = 0x1000 + len as u32;
        let before = host.ctrl_out.get().count;
        host.op_ok(
            "control OUT",
            Op {
                len: len as u32,
                seed,
                ..Op::new(OpKind::CtrlOut)
            },
        )
        .await;
        let log = host.ctrl_out.get();
        assert_eq!(
            log.count,
            before + 1,
            "control OUT of {} bytes: not seen by the device",
            len
        );
        assert_eq!(log.len, len, "control OUT: length");
        assert!(log.ok, "control OUT of {} bytes: wrong data", len);
    }

    info!("control IN");
    // (bytes the device has, wLength). When the device has less than asked for and it's a
    // multiple of the max packet size, it ends the data stage with a ZLP.
    for (len, wlength) in [
        (0, 64),
        (1, 64),
        (mps0 - 1, 64),
        (mps0, mps0),
        (mps0, 255),
        (mps0 + 1, 255),
        (2 * mps0, 2 * mps0),
        (2 * mps0, 255),
        (100, 50),
        (1000, 1023),
        (CONTROL_BUF_LEN, CONTROL_BUF_LEN),
        (CONTROL_BUF_LEN, 4096),
    ] {
        let r = host
            .op_ok(
                "control IN",
                Op {
                    len: len as u32,
                    arg: wlength as u32,
                    seed: 0x2000 + len as u32,
                    ..Op::new(OpKind::CtrlIn)
                },
            )
            .await;
        assert_eq!(r.actual as usize, len.min(wlength));
    }

    info!("control stall");
    for dir_in in [true, false] {
        let r = host
            .op(Op {
                arg: dir_in as u32,
                ..Op::new(OpKind::CtrlStall)
            })
            .await;
        host.check("control stall", r, Status::Stall);
        // The next request works.
        host.op_ok(
            "control after stall",
            Op {
                len: 10,
                arg: 64,
                ..Op::new(OpKind::CtrlIn)
            },
        )
        .await;
    }
}

async fn test_bulk<'a, D: Driver<'a>>(s: &mut Session<'a, D>) {
    let mps = s.bulk_in.info().max_packet_size as usize;
    // (length, host transfer size, device transfer size, ZLP at the end)
    let cases = [
        (0, mps, mps, true),
        (1, mps, mps, false),
        (mps - 1, mps, mps, false),
        (mps, mps, mps, false),
        (mps, mps, mps, true),
        (mps + 1, mps, mps, false),
        (2 * mps, 4 * mps, mps, true),
        (1000, 4096, DEV_BUF_LEN, false),
        // Host transfers that end with a short packet in the middle of the stream.
        (1000, 100, DEV_BUF_LEN, false),
        // Device transfers of one packet, host transfers of many.
        (4096, 4096, mps, false),
        (4096, 4096, DEV_BUF_LEN, true),
    ];

    info!("bulk OUT");
    for (len, host_chunk, dev_chunk, zlp) in cases {
        transfer_out(s.host, "bulk OUT", &mut s.bulk_out, len, host_chunk, dev_chunk, zlp).await;
    }
    info!("bulk IN");
    for (len, host_chunk, dev_chunk, zlp) in cases {
        if host_chunk % mps != 0 {
            // IN transfers must be a multiple of the max packet size.
            continue;
        }
        transfer_in(s.host, "bulk IN", &mut s.bulk_in, len, host_chunk, dev_chunk, zlp).await;
    }
}

async fn test_bulk_throughput<'a, D: Driver<'a>>(s: &mut Session<'a, D>, caps: &Caps) {
    const LEN: usize = 256 * 1024;
    let host = s.host;
    let kbps = |start: Instant, len: usize| (len as u64 * 1000 / start.elapsed().as_micros().max(1)) as u32;

    let start = Instant::now();
    transfer_out(
        host,
        "bulk OUT throughput",
        &mut s.bulk_out,
        LEN,
        16384,
        DEV_BUF_LEN,
        false,
    )
    .await;
    let out = kbps(start, LEN);

    let start = Instant::now();
    transfer_in(
        host,
        "bulk IN throughput",
        &mut s.bulk_in,
        LEN,
        16384,
        DEV_BUF_LEN,
        false,
    )
    .await;
    let inn = kbps(start, LEN);

    // Both directions at once.
    let start = Instant::now();
    let (seed_out, seed_in) = (0x3000, 0x3001);
    let op = Op {
        ep: s.bulk_out.info().addr.into(),
        ep2: s.bulk_in.info().addr.into(),
        len: LEN as u32,
        chunk: 16384,
        seed: seed_out,
        ..Op::new(OpKind::InOut)
    };
    let (r, d) = host
        .transact(
            op,
            join(
                dev_recv(&mut s.bulk_out, seed_out, LEN, DEV_BUF_LEN, false),
                dev_send(&mut s.bulk_in, seed_in, LEN, DEV_BUF_LEN, false),
            ),
        )
        .await;
    host.check("bulk IN+OUT", r, Status::Ok);
    match d {
        Some((Ok(()), Ok(()))) => {}
        Some((o, i)) => panic!("bulk IN+OUT: device: OUT {}, IN {}", o, i),
        None => panic!("bulk IN+OUT: device timed out"),
    }
    let both = kbps(start, LEN);

    info!(
        "bulk throughput: OUT {} kB/s, IN {} kB/s, both {} kB/s each",
        out, inn, both
    );
    let min = caps.min_bulk_kbytes_per_sec;
    assert!(out >= min && inn >= min && both >= min / 2, "bulk throughput too low");
}

async fn test_interrupt<'a, D: Driver<'a>>(s: &mut Session<'a, D>) {
    let mps = s.int_in.info().max_packet_size as usize;
    info!("interrupt OUT/IN");
    for len in [0, 1, mps - 1, mps, mps + 1, 300] {
        let zlp = len % mps == 0;
        transfer_out(s.host, "interrupt OUT", &mut s.int_out, len, mps, mps, zlp).await;
        transfer_in(s.host, "interrupt IN", &mut s.int_in, len, mps, mps, zlp).await;
    }
}

async fn test_halt<'a, D: Driver<'a>>(s: &mut Session<'a, D>) {
    let host = s.host;
    let mps = s.bulk_in.info().max_packet_size as usize;

    info!("halt: stalled by the device");
    s.bulk_in.set_stalled(true).await;
    assert!(s.bulk_in.is_stalled());
    let r = host.op(in_op(&s.bulk_in, mps, mps, 0, false)).await;
    host.check("IN to stalled endpoint", r, Status::Stall);
    host.op_ok("clear halt", ep_op(OpKind::ClearHalt, &s.bulk_in)).await;
    assert!(!s.bulk_in.is_stalled(), "IN endpoint still stalled after CLEAR_FEATURE");
    transfer_in(host, "IN after clear halt", &mut s.bulk_in, 100, mps, mps, false).await;

    s.bulk_out.set_stalled(true).await;
    assert!(s.bulk_out.is_stalled());
    let r = host.op(out_op(&s.bulk_out, mps, mps, 0, false)).await;
    host.check("OUT to stalled endpoint", r, Status::Stall);
    host.op_ok("clear halt", ep_op(OpKind::ClearHalt, &s.bulk_out)).await;
    assert!(
        !s.bulk_out.is_stalled(),
        "OUT endpoint still stalled after CLEAR_FEATURE"
    );
    transfer_out(host, "OUT after clear halt", &mut s.bulk_out, 100, mps, mps, false).await;

    // Stalling drops the packets the device queued and the host didn't take yet: after the
    // clear, the host gets what the device writes next. Queue a second packet if the driver
    // takes one without waiting, as it does with two buffers.
    info!("halt: stalled with packets queued");
    let mut buf = [0; DEV_BUF_LEN];
    pattern(0x7000, 0, &mut buf[..2 * mps]);
    unwrap!(s.bulk_in.write_transfer(&buf[..mps], false).await);
    let _ = with_timeout(
        Duration::from_millis(10),
        s.bulk_in.write_transfer(&buf[mps..2 * mps], false),
    )
    .await;
    s.bulk_in.set_stalled(true).await;
    let r = host.op(in_op(&s.bulk_in, mps, mps, 0, false)).await;
    host.check("IN to stalled endpoint with packets queued", r, Status::Stall);
    host.op_ok("clear halt", ep_op(OpKind::ClearHalt, &s.bulk_in)).await;
    transfer_in(
        host,
        "IN after clearing a halt with packets queued",
        &mut s.bulk_in,
        2 * mps,
        2 * mps,
        mps,
        false,
    )
    .await;

    info!("halt: stalled by the host");
    host.op_ok("set halt", ep_op(OpKind::SetHalt, &s.bulk_in)).await;
    assert!(s.bulk_in.is_stalled(), "IN endpoint not stalled after SET_FEATURE");
    let r = host.op(in_op(&s.bulk_in, mps, mps, 0, false)).await;
    host.check("IN to halted endpoint", r, Status::Stall);
    host.op_ok("clear halt", ep_op(OpKind::ClearHalt, &s.bulk_in)).await;
    assert!(!s.bulk_in.is_stalled());
    transfer_in(host, "IN after clear halt", &mut s.bulk_in, 100, mps, mps, false).await;

    host.op_ok("set halt", ep_op(OpKind::SetHalt, &s.bulk_out)).await;
    assert!(s.bulk_out.is_stalled(), "OUT endpoint not stalled after SET_FEATURE");
    host.op_ok("clear halt", ep_op(OpKind::ClearHalt, &s.bulk_out)).await;
    assert!(!s.bulk_out.is_stalled());
    transfer_out(host, "OUT after clear halt", &mut s.bulk_out, 100, mps, mps, false).await;

    // Clearing the halt resets the data toggle to DATA0 on both sides, even when the endpoint
    // wasn't halted. After an odd number of packets, a device that doesn't reset it sends or
    // expects the wrong one, and the packet after the clear is lost. A double-buffered endpoint
    // must also start again from its first buffer, or it sends its packets out of order. Both
    // an odd and an even number of packets before the clear, and both one packet and several
    // after it.
    info!("halt: data toggle reset");
    for before in [1, 2, 3] {
        for after in [1, 3] {
            transfer_in(
                host,
                "IN before clear halt",
                &mut s.bulk_in,
                before * mps,
                mps,
                mps,
                false,
            )
            .await;
            host.op_ok("clear halt", ep_op(OpKind::ClearHalt, &s.bulk_in)).await;
            transfer_in(
                host,
                "IN after toggle reset",
                &mut s.bulk_in,
                after * mps,
                after * mps,
                DEV_BUF_LEN,
                false,
            )
            .await;

            transfer_out(
                host,
                "OUT before clear halt",
                &mut s.bulk_out,
                before * mps,
                mps,
                mps,
                false,
            )
            .await;
            host.op_ok("clear halt", ep_op(OpKind::ClearHalt, &s.bulk_out)).await;
            transfer_out(
                host,
                "OUT after toggle reset",
                &mut s.bulk_out,
                after * mps,
                after * mps,
                DEV_BUF_LEN,
                false,
            )
            .await;
        }
    }

    // Clearing the halt of an endpoint that isn't halted doesn't end a read in progress: the
    // endpoint stays enabled, and the read gets the host's next packet.
    info!("halt: clear during a read");
    let seed = 0x6000;
    let mut buf = [0; DEV_BUF_LEN];
    let clear_op = ep_op(OpKind::ClearHalt, &s.bulk_out);
    let send_op = out_op(&s.bulk_out, mps, mps, seed, false);
    let d = {
        let mut read = pin!(s.bulk_out.read_transfer(&mut buf[..mps]));
        match select(host.op(clear_op), read.as_mut()).await {
            Either::First(r) => host.check("clear halt during a read", r, Status::Ok),
            Either::Second(r) => panic!("read in progress ended by CLEAR_FEATURE(ENDPOINT_HALT): {}", r),
        }
        let (r, d) = host.transact(send_op, read).await;
        host.check("OUT after clear halt during a read", r, Status::Ok);
        d
    };
    match d {
        Some(Ok(n)) if n == mps => {}
        Some(r) => panic!(
            "read in progress during CLEAR_FEATURE(ENDPOINT_HALT): {}, expected Ok({})",
            r, mps
        ),
        None => panic!("read in progress during CLEAR_FEATURE(ENDPOINT_HALT) didn't end"),
    }
    assert!(
        check_pattern(seed, 0, &buf[..mps]).is_ok(),
        "read in progress during CLEAR_FEATURE(ENDPOINT_HALT): wrong data"
    );
}

async fn test_alt_setting<'a, D: Driver<'a>>(s: &mut Session<'a, D>) {
    let host = s.host;
    let mps = s.alt_in.info().max_packet_size as usize;

    info!("alternate setting");
    assert!(
        !s.alt_in.is_enabled(),
        "alternate setting 1 endpoint enabled in setting 0"
    );
    assert!(
        !s.alt_out.is_enabled(),
        "alternate setting 1 endpoint enabled in setting 0"
    );

    for round in 0..2 {
        host.op_ok("set alt 1", set_alt_op(1, 1)).await;
        let enabled = with_timeout(DEV_TIMEOUT, join(s.alt_in.wait_enabled(), s.alt_out.wait_enabled())).await;
        assert!(enabled.is_ok(), "endpoints not enabled by SET_INTERFACE");
        transfer_out(host, "alt OUT", &mut s.alt_out, 1000, 4096, DEV_BUF_LEN, false).await;
        transfer_in(host, "alt IN", &mut s.alt_in, 1000, 4096, DEV_BUF_LEN, false).await;

        // Switching back disables the endpoints, ending transfers in progress.
        let mut buf = [0; DEV_BUF_LEN];
        let (r, d) = host
            .transact(set_alt_op(1, 0), s.alt_out.read_transfer(&mut buf[..mps]))
            .await;
        host.check("set alt 0", r, Status::Ok);
        match d {
            Some(Err(EndpointError::Disabled)) => {}
            Some(r) => panic!("read in progress during SET_INTERFACE: {}, expected Disabled", r),
            None => panic!("read in progress during SET_INTERFACE didn't end"),
        }
        assert!(
            !s.alt_in.is_enabled(),
            "endpoint still enabled after SET_INTERFACE (round {})",
            round
        );
        assert!(
            !s.alt_out.is_enabled(),
            "endpoint still enabled after SET_INTERFACE (round {})",
            round
        );
    }
}

async fn test_reset<'a, D: Driver<'a>>(s: &mut Session<'a, D>) {
    let host = s.host;
    let mps = s.bulk_in.info().max_packet_size as usize;

    info!("reset");
    let before = host.resets.get();
    host.op_ok("reset", Op::new(OpKind::Reset)).await;
    host.wait_configured().await;
    assert!(host.resets.get() > before);
    transfer_out(host, "OUT after reset", &mut s.bulk_out, 1000, 4096, DEV_BUF_LEN, false).await;
    transfer_in(host, "IN after reset", &mut s.bulk_in, 1000, 4096, DEV_BUF_LEN, false).await;

    // A reset ends transfers in progress, and drops data that wasn't transferred yet.
    info!("reset during transfers");
    let buf = [0x55; DEV_BUF_LEN];
    let mut rbuf = [0; DEV_BUF_LEN];
    let bulk_in = &mut s.bulk_in;
    let bulk_out = &mut s.bulk_out;
    let (r, d) = host
        .transact(
            Op::new(OpKind::Reset),
            join(
                async {
                    loop {
                        if bulk_in.write_transfer(&buf, false).await.is_err() {
                            break;
                        }
                    }
                },
                bulk_out.read_transfer(&mut rbuf),
            ),
        )
        .await;
    host.check("reset", r, Status::Ok);
    match d {
        Some(((), Err(EndpointError::Disabled))) => {}
        Some(((), r)) => panic!("read in progress during reset: {}, expected Disabled", r),
        None => panic!("transfers in progress during reset didn't end"),
    }
    host.wait_configured().await;
    // The host gets new data, not what was queued before the reset.
    transfer_in(host, "IN after reset", &mut s.bulk_in, mps, mps, mps, false).await;
    transfer_out(host, "OUT after reset", &mut s.bulk_out, mps, mps, mps, false).await;
}

#[cfg(feature = "buffered")]
async fn test_buffered<'a, D: Driver<'a>>(s: &mut Session<'a, D>, caps: &Caps) {
    use core::pin::Pin;
    use core::sync::atomic::{AtomicBool, Ordering};
    use core::task::{Context, Poll};

    use embassy_futures::poll_once;

    let host = s.host;
    let mps = s.bulk_in.info().max_packet_size as usize;
    let queued = mps * usize::from(s.bulk_buffers);
    let chunk = 4 * mps;
    info!(
        "bulk cancellation: {}, {} buffers",
        s.bulk_in.info().addr,
        s.bulk_buffers
    );

    let mut buf = [0xa5; DEV_BUF_LEN];
    assert!(poll_once(s.bulk_out.read_transfer(&mut buf)).is_pending());
    host.op_ok("OUT after cancellation", out_op(&s.bulk_out, mps, mps, 0x8100, false))
        .await;
    unwrap!(unwrap!(
        with_timeout(DEV_TIMEOUT, dev_recv(&mut s.bulk_out, 0x8100, mps, mps, false)).await
    ));
    assert!(buf[..mps].iter().all(|&b| b == 0xa5));

    pattern(0x8200, 0, &mut buf[..chunk]);
    assert!(poll_once(s.bulk_in.write_transfer(&buf[..chunk], false)).is_pending());
    host.op_ok("drain queued IN", in_op(&s.bulk_in, queued, queued, 0x8200, false))
        .await;
    transfer_in(host, "IN reuse", &mut s.bulk_in, chunk - 1, chunk, chunk, false).await;

    fn arm(caps: &Caps, slot: usize, transfer: Pin<&mut impl Future>) -> &'static AtomicBool {
        let (waker, flag) = (caps.reset_waker)(slot);
        assert!(transfer.poll(&mut Context::from_waker(&waker)).is_pending());
        flag
    }

    fn assert_disabled<T>(transfer: impl Future<Output = Result<T, EndpointError>>) {
        assert!(matches!(poll_once(transfer), Poll::Ready(Err(EndpointError::Disabled))));
    }

    info!("reset with concurrent bulk and interrupt IN/OUT");
    {
        let mut bulk_rx = [0; 64];
        let mut int_rx = [0; 64];
        let mut bulk_in = pin!(s.bulk_in.write_transfer(&buf, false));
        let mut bulk_out = pin!(s.bulk_out.read_transfer(&mut bulk_rx));
        let mut int_in = pin!(s.int_in.write_transfer(&buf, false));
        let mut int_out = pin!(s.int_out.read_transfer(&mut int_rx));
        let flags = [
            arm(caps, 0, bulk_in.as_mut()),
            arm(caps, 1, bulk_out.as_mut()),
            arm(caps, 2, int_in.as_mut()),
            arm(caps, 3, int_out.as_mut()),
        ];
        host.op_ok("concurrent reset", Op::new(OpKind::Reset)).await;
        for (slot, flag) in flags.iter().enumerate() {
            assert!(flag.load(Ordering::Acquire), "missing reset IRQ wake for slot {}", slot);
        }
        assert_disabled(bulk_in);
        assert_disabled(bulk_out);
        assert_disabled(int_in);
        assert_disabled(int_out);
    }
    host.wait_configured().await;
    transfer_out(host, "OUT after reset", &mut s.bulk_out, chunk, chunk, chunk, false).await;
    transfer_in(host, "IN after reset", &mut s.bulk_in, chunk, chunk, chunk, false).await;
    let mps = s.int_in.info().max_packet_size as usize;
    transfer_out(host, "interrupt OUT reuse", &mut s.int_out, mps + 1, mps, mps, false).await;
    transfer_in(host, "interrupt IN reuse", &mut s.int_in, mps + 1, mps, mps, false).await;
}

/// What the device got from an isochronous OUT endpoint.
#[derive(Clone, Copy, Default, Format)]
struct IsoStats {
    /// The first read, into a buffer too small for any packet, failed with `BufferOverflow`.
    overflowed: bool,
    received: u32,
    /// Packets missing between the first and the last one received.
    missing: u32,
    /// Packets with bad data, of the wrong length, or out of order.
    bad: u32,
    /// Length of the first bad packet.
    first_bad_len: Option<usize>,
    first: Option<u32>,
    last: Option<u32>,
}

/// Receives isochronous packets until the last one, `count - 1`, or the endpoint is disabled.
///
/// The first read is into a buffer too small for any packet, and must fail with
/// `BufferOverflow`. The others are into a buffer of more than two max-size packets, and must
/// each return the packet of one service interval: a driver that merges max-size packets, as a
/// bulk transfer would, returns the wrong lengths.
///
/// With `pauses` (the service interval in ms), stops reading now and then, see [`pause`].
async fn iso_recv(ep: &mut impl EndpointOut, seed: u32, count: u32, pauses: Option<u8>, stats: &Cell<IsoStats>) {
    let mut buf = [0; DEV_BUF_LEN];
    let mps = ep.info().max_packet_size as usize;
    assert!(buf.len() > 2 * mps);
    ep.wait_enabled().await;

    let overflowed = ep.read_transfer(&mut buf[..3]).await == Err(EndpointError::BufferOverflow);
    stats.set(IsoStats {
        overflowed,
        ..stats.get()
    });

    loop {
        let Ok(n) = ep.read_transfer(&mut buf).await else {
            return;
        };
        let mut st = stats.get();
        match check_iso_packet(seed, &buf[..n]) {
            Some(seq) if n == iso_packet_len(seq, mps) && st.last.is_none_or(|last| seq > last) => {
                st.missing += seq - st.last.map_or(seq, |last| last + 1);
                st.first.get_or_insert(seq);
                st.last = Some(seq);
                st.received += 1;
            }
            _ => {
                st.bad += 1;
                st.first_bad_len.get_or_insert(n);
            }
        }
        stats.set(st);
        if st.last == Some(count - 1) {
            return;
        }
        if let Some(interval) = pauses {
            pause(st.received + st.bad, interval).await;
        }
    }
}

/// With pauses, after every [`BURST`] packets, waits for 1 to 4 service intervals, so the
/// device misses the service intervals in between.
async fn pause(done: u32, interval_ms: u8) {
    if done.is_multiple_of(BURST) {
        let intervals = 1 + (done / BURST) % 4;
        Timer::after_millis(u64::from(intervals) * u64::from(interval_ms)).await;
    }
}

/// Packets between pauses.
const BURST: u32 = 4;

/// Sends isochronous packets of [`iso_packet_len`] bytes with increasing sequence numbers,
/// forever.
///
/// The packets are written with `needs_zlp`, which isochronous endpoints must ignore. A driver
/// that doesn't sends a zero-length packet in the service interval after each max-size packet.
///
/// Before that, a write of more than `max_packet_size` bytes must fail with `BufferOverflow`,
/// without sending anything. Its data is not a valid packet, so the host notices if any of it is
/// sent. `overflowed` is set if it failed as it should.
///
/// With `pauses` (the service interval in ms), stops writing now and then, see [`pause`].
async fn iso_send(ep: &mut impl EndpointIn, seed: u32, pauses: Option<u8>, overflowed: &Cell<bool>) {
    let mut buf = [0; DEV_BUF_LEN];
    let mps = ep.info().max_packet_size as usize;
    ep.wait_enabled().await;
    buf[..mps + 1].fill(0xa5);
    overflowed.set(ep.write_transfer(&buf[..mps + 1], false).await == Err(EndpointError::BufferOverflow));

    let mut seq = 0;
    loop {
        ep.wait_enabled().await;
        let len = iso_packet_len(seq, mps);
        iso_packet(seed, seq, &mut buf[..len]);
        if ep.write_transfer(&buf[..len], true).await.is_ok() {
            seq += 1;
            if let Some(interval) = pauses {
                pause(seq, interval).await;
            }
        }
    }
}

async fn test_iso<'a, D: Driver<'a>>(s: &mut Session<'a, D>) {
    let host = s.host;
    let mps = s.alt_in.info().max_packet_size;
    let interval = s.alt_in.info().interval.frames().max(1);
    // Half a second's worth at most, and at least 64 service intervals.
    let packets = (500 / interval).max(64);
    info!("isochronous, every {} frames", interval);

    // The host sends a packet every service interval, which the device must not miss.
    info!("isochronous OUT");
    let seed = 0x4000;
    let op = Op {
        ep: s.alt_out.info().addr.into(),
        ep2: 1,
        arg: 1,
        len: packets,
        chunk: mps.into(),
        seed,
        ..Op::new(OpKind::IsoOut)
    };
    let stats = Cell::new(IsoStats::default());
    let r_out = {
        let mut host_op = pin!(host.op(op));
        let mut dev = pin!(async {
            #[cfg(feature = "buffered")]
            if let Some(armed) = s.iso_in_armed {
                s.alt_in.wait_enabled().await;
                let addr = s.alt_in.info().addr;
                {
                    let mut write = pin!(s.alt_in.write_transfer(&[0xa5], false));
                    assert!(embassy_futures::poll_once(write.as_mut()).is_pending());
                    assert!(armed(addr), "ISO IN not armed");
                }
                assert!(!armed(addr), "cancelled ISO IN still armed");
            }
            iso_recv(&mut s.alt_out, seed, packets, None, &stats).await;
        });
        match select(host_op.as_mut(), dev.as_mut()).await {
            Either::First(r) => {
                // The last packets may still be on their way.
                let _ = with_timeout(Duration::from_millis(50), dev).await;
                r
            }
            Either::Second(()) => host_op.await,
        }
    };
    host.check("isochronous OUT", r_out, Status::Ok);
    let st = stats.get();
    info!(
        "isochronous OUT: host sent {} with {} errors, device got {}",
        r_out.actual, r_out.arg, st
    );

    // The device has a packet ready every service interval, so the host must get one every
    // service interval once it starts polling. An odd number of them, see below.
    info!("isochronous IN");
    let seed = 0x5000;
    let op = Op {
        ep: s.alt_in.info().addr.into(),
        ep2: 1,
        arg: 1,
        len: packets | 1,
        chunk: mps.into(),
        seed,
        ..Op::new(OpKind::IsoIn)
    };
    let in_overflowed = Cell::new(false);
    let r_in = match select(host.op(op), iso_send(&mut s.alt_in, seed, None, &in_overflowed)).await {
        Either::First(r) => r,
        Either::Second(_) => unreachable!(),
    };
    host.check("isochronous IN", r_in, Status::Ok);
    info!(
        "isochronous IN: host got {}, missing {}, empty {}",
        r_in.actual, r_in.arg, r_in.arg2
    );

    // A new stream must start with its own packets, in order: not with the ones queued for the
    // last stream, nor from the buffer the last stream stopped at. The last stream sent an odd
    // number of packets, which leaves a double-buffered endpoint on its second buffer.
    info!("isochronous IN again");
    let seed = 0x5800;
    let op = Op {
        ep: s.alt_in.info().addr.into(),
        ep2: 1,
        arg: 1,
        len: 16,
        chunk: mps.into(),
        seed,
        ..Op::new(OpKind::IsoIn)
    };
    let r_again = match select(host.op(op), iso_send(&mut s.alt_in, seed, None, &Cell::new(false))).await {
        Either::First(r) => r,
        Either::Second(_) => unreachable!(),
    };
    host.check("isochronous IN again", r_again, Status::Ok);
    info!(
        "isochronous IN again: host got {}, missing {}, empty {}",
        r_again.actual, r_again.arg, r_again.arg2
    );

    // Both directions ran before checking, so a failure in one doesn't hide the other.
    assert_eq!(
        r_out.actual, packets,
        "isochronous OUT: the host failed to send packets"
    );
    assert!(
        st.overflowed,
        "isochronous OUT: a read into a too small buffer didn't fail with BufferOverflow"
    );
    assert_eq!(st.bad, 0, "isochronous OUT: bad packets");
    // The packet that overflowed may be dropped, or returned by the next read.
    let first = st.first.unwrap_or(0);
    assert!(first <= 1, "isochronous OUT: first packet received is {}", first);
    assert_eq!(st.missing, 0, "isochronous OUT: lost packets");
    assert_eq!(st.received, packets - first, "isochronous OUT: lost packets");
    assert!(
        in_overflowed.get(),
        "isochronous IN: a write longer than max_packet_size didn't fail with BufferOverflow"
    );
    assert_eq!(r_in.arg, 0, "isochronous IN: packets missing");
    assert_eq!(
        r_in.arg2, 0,
        "isochronous IN: empty packets between the ones with data, was needs_zlp ignored?"
    );
    assert!(r_in.actual >= packets * 9 / 10, "isochronous IN: too few packets");
    assert_eq!(r_again.arg, 0, "isochronous IN again: packets missing");
    assert_eq!(
        r_again.arg2, 0,
        "isochronous IN again: empty packets between the ones with data"
    );
    assert!(r_again.actual >= 14, "isochronous IN again: too few packets");
}

/// Isochronous transfers when the device pauses now and then, missing service intervals.
///
/// OUT packets that arrive while the device isn't reading may be lost, but the packets it reads
/// must be whole packets, in order. Every IN packet written must be sent once, in order, and in
/// the service intervals without data the host must get a zero-length packet or nothing, not
/// an old packet again.
async fn test_iso_pauses<'a, D: Driver<'a>>(s: &mut Session<'a, D>) {
    let host = s.host;
    let mps = s.alt_in.info().max_packet_size;
    let interval = s.alt_in.info().interval.frames().max(1);
    let packets = (500 / interval).max(64);
    let interval = interval as u8;
    info!("isochronous with pauses, every {} frames", interval);

    info!("isochronous OUT with pauses");
    let seed = 0x6000;
    let op = Op {
        ep: s.alt_out.info().addr.into(),
        ep2: 1,
        arg: 1,
        len: packets,
        chunk: mps.into(),
        seed,
        ..Op::new(OpKind::IsoOut)
    };
    let stats = Cell::new(IsoStats::default());
    let r_out = {
        let mut host_op = pin!(host.op(op));
        let mut dev = pin!(iso_recv(&mut s.alt_out, seed, packets, Some(interval), &stats));
        match select(host_op.as_mut(), dev.as_mut()).await {
            Either::First(r) => {
                let _ = with_timeout(Duration::from_millis(50), dev).await;
                r
            }
            Either::Second(()) => host_op.await,
        }
    };
    host.check("isochronous OUT with pauses", r_out, Status::Ok);
    let st = stats.get();
    info!(
        "isochronous OUT with pauses: host sent {}, device got {}",
        r_out.actual, st
    );

    info!("isochronous IN with pauses");
    let seed = 0x7000;
    let op = Op {
        ep: s.alt_in.info().addr.into(),
        ep2: 1,
        arg: 1,
        len: packets,
        chunk: mps.into(),
        seed,
        ..Op::new(OpKind::IsoIn)
    };
    let overflowed = Cell::new(false);
    let r_in = match select(host.op(op), iso_send(&mut s.alt_in, seed, Some(interval), &overflowed)).await {
        Either::First(r) => r,
        Either::Second(_) => unreachable!(),
    };
    host.check("isochronous IN with pauses", r_in, Status::Ok);
    info!(
        "isochronous IN with pauses: host got {}, missing {}, empty {}",
        r_in.actual, r_in.arg, r_in.arg2
    );

    assert_eq!(st.bad, 0, "isochronous OUT with pauses: bad packets");
    // At most 4 service intervals of each 8 have no reads.
    assert!(
        st.received >= packets / 3,
        "isochronous OUT with pauses: too few packets"
    );
    assert_eq!(r_in.arg, 0, "isochronous IN with pauses: packets missing");
    assert!(
        r_in.actual >= packets / 3,
        "isochronous IN with pauses: too few packets"
    );
}
