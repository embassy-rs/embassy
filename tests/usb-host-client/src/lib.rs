//! Host side of the USB host HIL tests: one battery of tests for the USB host driver of every HAL.
//!
//! The tests use the embassy-usb host stack the way an application does, so they test the HAL's
//! host driver together with it. The device is `usb-host-peer` (`tests/usb-host-peer`), running
//! on a board whose USB device port is plugged into the board under test. See [`proto`] for how
//! the two talk. The peer does what the tests tell it to, all pass/fail decisions are made here.
//!
//! A HAL's test calls [`run`] with its [`UsbHostController`]. The tests make the peer reconnect
//! several times with different settings.
#![no_std]
#![allow(async_fn_in_trait)]

pub mod proto;

use core::future::Future;

use defmt::{Format, assert, assert_eq, info, panic, unwrap, warn};
use embassy_futures::join::{join, join5};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embassy_usb::driver::host::{
    DeviceEvent, HostError, PipeError, TimeoutConfig, UsbHostAllocator, UsbHostController, UsbPipe, pipe,
};
use embassy_usb::driver::{EndpointAddress, EndpointInfo, EndpointInterval, EndpointType, Speed};
use embassy_usb::host::{BusController, BusHandle, BusRoute, BusState};
use proto::*;

/// What the host controller and the board can do.
pub struct Caps {
    /// Name of the board.
    pub name: &'static str,
    /// Lowest acceptable bulk throughput in each direction, in kB/s.
    pub min_bulk_kbytes_per_sec: u32,
    /// Lowest acceptable bulk throughput in each direction when both run at once, in kB/s.
    pub min_bulk_both_kbytes_per_sec: u32,
    /// Least number of pipes the controller can have allocated at once.
    pub min_pipes: usize,
}

/// How long the peer gets to show up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long any single transfer that is expected to complete may take.
const XFER_TIMEOUT: Duration = Duration::from_secs(2);
/// Largest transfer the host does in one call.
const HOST_BUF_LEN: usize = 4096;

static BUS_STATE: BusState = BusState::new();

/// Runs all the tests.
pub async fn run<'d, C: UsbHostController<'d>>(controller: C, caps: &Caps) {
    info!("USB host tests on {}", caps.name);
    let (ctrl, bus) = embassy_usb::host::bus(controller, &BUS_STATE);
    let mut h = Host { ctrl, bus };

    // Whatever the peer was left in, start from scratch: this also ends any jobs from an
    // earlier run.
    let dev = h.connect().await;
    let mut dev = h.reconnect(dev, PeerConfig::DEFAULT, 50).await;

    test_descriptors(&mut dev).await;
    test_control(&mut dev).await;
    test_bulk(&h, &mut dev).await;
    test_bulk_nak(&h, &mut dev).await;
    test_halt(&h, &mut dev).await;
    test_interrupt(&h, &mut dev).await;
    test_cancel(&h, &mut dev).await;
    test_concurrent(&h, &mut dev).await;
    test_throughput(&h, &mut dev, caps).await;
    test_iso(&h, &mut dev).await;
    test_pipes(&h, &mut dev, caps).await;
    test_bad_address(&h, &mut dev).await;
    test_control_timeout(&mut dev).await;
    let dev = test_disconnect(&mut h, dev).await;
    let mut dev = test_bus_reset(&mut h, dev).await;
    // Leaves the endpoints in an unknown state, so it goes last before reconnecting.
    test_overflow(&h, &mut dev).await;

    // Small packets everywhere. Also tests a different control max packet size each time.
    for mps in [8, 16, 32] {
        let config = PeerConfig {
            mps0: mps,
            bulk_mps: mps,
            int_mps: mps,
            ..PeerConfig::DEFAULT
        };
        dev = h.reconnect(dev, config, 20).await;
        test_descriptors(&mut dev).await;
        test_control(&mut dev).await;
        test_bulk(&h, &mut dev).await;
        test_bulk_nak(&h, &mut dev).await;
        test_halt(&h, &mut dev).await;
        test_interrupt(&h, &mut dev).await;
        test_cancel(&h, &mut dev).await;
    }

    // Service intervals longer than a frame.
    let config = PeerConfig {
        int_interval_ms: 10,
        iso_interval_ms: 8,
        iso_mps: 64,
        ..PeerConfig::DEFAULT
    };
    dev = h.reconnect(dev, config, 20).await;
    test_descriptors(&mut dev).await;
    test_interrupt(&h, &mut dev).await;
    test_iso(&h, &mut dev).await;

    // Leave the peer as it is after a power cycle.
    h.reconnect(dev, PeerConfig::DEFAULT, 20).await;

    info!("all USB host tests passed");
}

// ===== Host and device handles

type Alloc<'d, C> = <C as UsbHostController<'d>>::Allocator;
type Ep0<'d, C> = <Alloc<'d, C> as UsbHostAllocator<'d>>::Pipe<pipe::Control, pipe::InOut>;

struct Host<'d, C: UsbHostController<'d>> {
    ctrl: BusController<'d, C>,
    bus: BusHandle<'d, Alloc<'d, C>>,
}

/// The endpoints of the peer.
#[derive(Clone, Copy, Format)]
struct Eps {
    bulk_in: EndpointInfo,
    bulk_out: EndpointInfo,
    int_in: EndpointInfo,
    int_out: EndpointInfo,
    iso_in: EndpointInfo,
    iso_out: EndpointInfo,
}

/// The enumerated peer.
struct Dev<P> {
    addr: u8,
    speed: Speed,
    ep0: P,
    config: PeerConfig,
    eps: Eps,
    config_desc: [u8; 256],
    config_desc_len: usize,
}

impl<'d, C: UsbHostController<'d>> Host<'d, C> {
    /// Waits for the peer to connect, and enumerates it.
    async fn connect(&mut self) -> Dev<Ep0<'d, C>> {
        let speed = match with_timeout(CONNECT_TIMEOUT, async {
            loop {
                match self.ctrl.wait_for_device_event().await {
                    DeviceEvent::Connected(speed) => break speed,
                    e => warn!("waiting for connection: {}", e),
                }
            }
        })
        .await
        {
            Ok(s) => s,
            Err(_) => panic!("peer did not connect. Is usb-host-peer running, and plugged in?"),
        };

        let start = Instant::now();
        let mut config_desc = [0; 256];
        let (info, config_desc_len) = match with_timeout(
            CONNECT_TIMEOUT,
            self.bus.enumerate(BusRoute::Direct(speed), &mut config_desc),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => panic!("enumeration failed: {}", e),
            Err(_) => panic!("enumeration timed out"),
        };
        let enum_ms = start.elapsed().as_millis();
        assert_eq!(info.device_desc.vendor_id, VID, "not the peer");
        assert_eq!(info.device_desc.product_id, PID, "not the peer");

        let mps0 = info.device_desc.max_packet_size0 as u16;
        let ep0 = unwrap!(self.bus.alloc_pipe::<pipe::Control, pipe::InOut>(
            info.device_address,
            &ep_info(0x00, EndpointType::Control, mps0, 0),
            None
        ));
        let mut dev = Dev {
            addr: info.device_address,
            speed,
            ep0,
            config: PeerConfig::DEFAULT,
            eps: parse_eps(&config_desc[..config_desc_len]),
            config_desc,
            config_desc_len,
        };
        let mut b = [0; INFO_LEN];
        let n = unwrap!(dev.vendor_in(REQ_INFO, 0, 0, &mut b).await, "REQ_INFO");
        assert_eq!(n, INFO_LEN);
        assert_eq!(
            b[0], VERSION,
            "usb-host-peer protocol version mismatch. Update the peer."
        );
        dev.config = unwrap!(PeerConfig::decode(&b[1..]));
        info!(
            "peer enumerated in {} ms at address {}, {}",
            enum_ms, dev.addr, dev.config
        );
        assert!(enum_ms < 1000, "enumeration took {} ms", enum_ms);
        dev
    }

    /// Waits for the root port to report the peer gone.
    async fn wait_disconnect(&mut self, timeout: Duration) {
        let res = with_timeout(timeout, async {
            loop {
                match self.ctrl.wait_for_device_event().await {
                    DeviceEvent::Disconnected => break,
                    e => warn!("waiting for disconnection: {}", e),
                }
            }
        })
        .await;
        unwrap!(res, "disconnection not reported");
    }

    /// Makes the peer disconnect for `off_ms` and connect again with `config`.
    async fn reconnect(&mut self, mut dev: Dev<Ep0<'d, C>>, config: PeerConfig, off_ms: u16) -> Dev<Ep0<'d, C>> {
        info!("=== reconnecting with {}", config);
        unwrap!(dev.vendor_out(REQ_RECONNECT, off_ms, 0, &config.encode()).await);
        drop(dev);
        self.wait_disconnect(Duration::from_secs(1)).await;
        let dev = self.connect().await;
        assert_eq!(dev.config, config, "peer configuration after reconnecting");
        dev
    }

    /// Allocates a pipe for the peer's endpoint. The toggle of a new pipe is DATA0, so this
    /// also clears the halt of bulk and interrupt endpoints, which resets the peer's.
    async fn pipe<T: pipe::Type, D: pipe::Direction>(
        &self,
        dev: &mut Dev<Ep0<'d, C>>,
        info: &EndpointInfo,
    ) -> <Alloc<'d, C> as UsbHostAllocator<'d>>::Pipe<T, D> {
        let p = unwrap!(self.bus.alloc_pipe::<T, D>(dev.addr, info, None));
        if matches!(T::ep_type(), EndpointType::Bulk | EndpointType::Interrupt) {
            dev.clear_halt(info).await;
        }
        p
    }
}

fn ep_info(addr: u8, ep_type: EndpointType, mps: u16, b_interval: u8) -> EndpointInfo {
    EndpointInfo::new(
        EndpointAddress::from(addr),
        ep_type,
        mps,
        EndpointInterval::from_b_interval(Speed::Full, ep_type, b_interval),
    )
}

/// Finds the peer's endpoints in its configuration descriptor.
fn parse_eps(desc: &[u8]) -> Eps {
    let mut eps: [[Option<EndpointInfo>; 2]; 3] = [[None; 2]; 3];
    let (mut iface, mut alt) = (0, 0);
    let mut i = 0;
    while i + 2 <= desc.len() {
        let len = desc[i] as usize;
        assert!(len >= 2 && i + len <= desc.len(), "bad configuration descriptor");
        let d = &desc[i..i + len];
        match d[1] {
            4 => (iface, alt) = (d[2], d[3]),
            5 => {
                let ep_type = match d[3] & 3 {
                    0 => EndpointType::Control,
                    1 => EndpointType::Isochronous,
                    2 => EndpointType::Bulk,
                    _ => EndpointType::Interrupt,
                };
                let mps = u16::from_le_bytes([d[4], d[5]]) & 0x7ff;
                let info = ep_info(d[2], ep_type, mps, d[6]);
                let kind = match (iface, alt, ep_type) {
                    (0, 0, EndpointType::Bulk) => 0,
                    (0, 0, EndpointType::Interrupt) => 1,
                    (1, 1, EndpointType::Isochronous) => 2,
                    _ => panic!("unexpected endpoint {:02x} in interface {} alt {}", d[2], iface, alt),
                };
                let dir = if d[2] & 0x80 != 0 { 0 } else { 1 };
                assert!(eps[kind][dir].is_none(), "duplicate endpoint {:02x}", d[2]);
                eps[kind][dir] = Some(info);
            }
            _ => {}
        }
        i += len;
    }
    let get = |k: usize, d: usize| unwrap!(eps[k][d], "endpoint missing");
    Eps {
        bulk_in: get(0, 0),
        bulk_out: get(0, 1),
        int_in: get(1, 0),
        int_out: get(1, 1),
        iso_in: get(2, 0),
        iso_out: get(2, 1),
    }
}

fn setup(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> [u8; 8] {
    let v = value.to_le_bytes();
    let i = index.to_le_bytes();
    let l = length.to_le_bytes();
    [request_type, request, v[0], v[1], i[0], i[1], l[0], l[1]]
}

const VENDOR_IN: u8 = 0xc0;
const VENDOR_OUT: u8 = 0x40;
const STD_IN: u8 = 0x80;
const STD_ENDPOINT_IN: u8 = 0x82;
const STD_ENDPOINT_OUT: u8 = 0x02;
const STD_INTERFACE_OUT: u8 = 0x01;

/// Runs `f`, panicking if it takes longer than `timeout`.
async fn tmo<F: Future>(what: &str, timeout: Duration, f: F) -> F::Output {
    match with_timeout(timeout, f).await {
        Ok(r) => r,
        Err(_) => panic!("{}: timed out", what),
    }
}

fn addr(ep: &EndpointInfo) -> u16 {
    u8::from(ep.addr) as u16
}

impl<P: UsbPipe<pipe::Control, pipe::InOut>> Dev<P> {
    async fn ctrl_in(&mut self, setup: [u8; 8], buf: &mut [u8]) -> Result<usize, PipeError> {
        match with_timeout(XFER_TIMEOUT, self.ep0.control_in(&setup, buf)).await {
            Ok(r) => r,
            Err(_) => panic!("control IN {=[u8]:02x} into {} bytes: timed out", setup, buf.len()),
        }
    }

    async fn ctrl_out(&mut self, setup: [u8; 8], data: &[u8]) -> Result<(), PipeError> {
        match with_timeout(XFER_TIMEOUT, self.ep0.control_out(&setup, data)).await {
            Ok(r) => r,
            Err(_) => panic!("control OUT {=[u8]:02x}: timed out", setup),
        }
    }

    async fn vendor_in(&mut self, req: u8, value: u16, index: u16, buf: &mut [u8]) -> Result<usize, PipeError> {
        self.ctrl_in(setup(VENDOR_IN, req, value, index, buf.len() as u16), buf)
            .await
    }

    async fn vendor_out(&mut self, req: u8, value: u16, index: u16, data: &[u8]) -> Result<(), PipeError> {
        self.ctrl_out(setup(VENDOR_OUT, req, value, index, data.len() as u16), data)
            .await
    }

    /// Starts a job on the peer's endpoint `ep`.
    async fn job(&mut self, ep: &EndpointInfo, job: Job) {
        unwrap!(self.vendor_out(REQ_JOB, 0, addr(ep), &job.encode()).await, "REQ_JOB");
    }

    async fn status(&mut self, ep: &EndpointInfo) -> JobStatus {
        let mut b = [0; STATUS_LEN];
        let n = unwrap!(self.vendor_in(REQ_STATUS, 0, addr(ep), &mut b).await, "REQ_STATUS");
        assert_eq!(n, STATUS_LEN);
        unwrap!(JobStatus::decode(&b))
    }

    /// Waits for the job on `ep` to end, and returns how it went. Still running if it doesn't
    /// end in `timeout`.
    async fn wait_job(&mut self, ep: &EndpointInfo, timeout: Duration) -> JobStatus {
        let start = Instant::now();
        loop {
            let st = self.status(ep).await;
            if st.state != JobState::Running || start.elapsed() > timeout {
                return st;
            }
            Timer::after_millis(1).await;
        }
    }

    /// Waits for the job on `ep` to end, and fails the test unless it went well.
    async fn job_ok(&mut self, what: &str, ep: &EndpointInfo) -> JobStatus {
        let st = self.wait_job(ep, XFER_TIMEOUT).await;
        if st.state != JobState::Done {
            panic!("{}: peer: {}", what, st);
        }
        st
    }

    async fn ctrl_delay(&mut self, ms: u16) {
        unwrap!(self.vendor_out(REQ_CTRL_DELAY, ms, 0, &[]).await, "REQ_CTRL_DELAY");
    }

    async fn ctrl_log(&mut self) -> CtrlLog {
        let mut b = [0; CTRL_LOG_LEN];
        unwrap!(self.vendor_in(REQ_CTRL_LOG, 0, 0, &mut b).await, "REQ_CTRL_LOG");
        unwrap!(CtrlLog::decode(&b))
    }

    /// A request that must work, to check the control endpoint still does.
    async fn ping(&mut self, what: &str) {
        let mut b = [0; 32];
        match self.vendor_in(REQ_CTRL_IN, 0x77, 32, &mut b).await {
            Ok(32) if check_pattern(0x77, 0, &b).is_ok() => {}
            r => panic!("{}: control request after it: {}", what, r),
        }
    }

    async fn clear_halt(&mut self, ep: &EndpointInfo) {
        unwrap!(
            self.ctrl_out(setup(STD_ENDPOINT_OUT, 1, 0, addr(ep), 0), &[]).await,
            "CLEAR_FEATURE(ENDPOINT_HALT)"
        );
    }

    async fn set_halt(&mut self, ep: &EndpointInfo) {
        unwrap!(
            self.ctrl_out(setup(STD_ENDPOINT_OUT, 3, 0, addr(ep), 0), &[]).await,
            "SET_FEATURE(ENDPOINT_HALT)"
        );
    }

    /// GET_STATUS of an endpoint: whether it's halted.
    async fn halted(&mut self, ep: &EndpointInfo) -> bool {
        let mut b = [0; 2];
        let n = unwrap!(
            self.ctrl_in(setup(STD_ENDPOINT_IN, 0, 0, addr(ep), 2), &mut b).await,
            "GET_STATUS(endpoint)"
        );
        assert_eq!(n, 2);
        b[0] & 1 != 0
    }

    async fn set_interface(&mut self, iface: u16, alt: u16) {
        unwrap!(
            self.ctrl_out(setup(STD_INTERFACE_OUT, 11, alt, iface, 0), &[]).await,
            "SET_INTERFACE"
        );
    }
}

// ===== Transfers

#[derive(Format)]
enum Fail {
    Pipe(PipeError),
    /// Wrong data at this stream position.
    Mismatch(usize),
    /// Got this much data, more than expected, or a ZLP where data was expected.
    Length(usize),
}

impl From<PipeError> for Fail {
    fn from(e: PipeError) -> Self {
        Self::Pipe(e)
    }
}

/// Sends `len` bytes of the pattern, up to `chunk` bytes per transfer, starting `align` bytes
/// into the buffer. With `zlp`, the last transfer is ended with a zero-length packet.
async fn host_out<T: pipe::Type>(
    p: &mut impl UsbPipe<T, pipe::Out>,
    seed: u32,
    len: usize,
    chunk: usize,
    zlp: bool,
    align: usize,
) -> Result<(), Fail> {
    let mut buf = [0; HOST_BUF_LEN + 4];
    if len == 0 {
        return Ok(p.request_out(&[], zlp).await?);
    }
    let mut sent = 0;
    while sent < len {
        let n = chunk.min(len - sent);
        let b = &mut buf[align..align + n];
        pattern(seed, sent, b);
        p.request_out(b, zlp && sent + n == len).await?;
        sent += n;
    }
    Ok(())
}

/// Receives `len` bytes of the pattern, into buffers of up to `chunk` bytes, starting `align`
/// bytes into the buffer. With `zlp`, the data is followed by a zero-length packet if it's a
/// multiple of `mps`.
///
/// The buffer is never larger than the data left unless the transfer is known to end with a
/// short packet, or the host would wait for more.
async fn host_in<T: pipe::Type>(
    p: &mut impl UsbPipe<T, pipe::In>,
    mps: usize,
    seed: u32,
    len: usize,
    chunk: usize,
    zlp: bool,
    align: usize,
) -> Result<(), Fail> {
    let mut buf = [0; HOST_BUF_LEN + 4];
    let ends_short = zlp || len % mps != 0;
    let mut got = 0;
    let mut last_full = true;
    while got < len {
        let n = if ends_short { chunk } else { chunk.min(len - got) };
        let b = &mut buf[align..align + n];
        let r = p.request_in(b).await?;
        if r == 0 || r > len - got {
            return Err(Fail::Length(got + r));
        }
        check_pattern(seed, got, &b[..r]).map_err(Fail::Mismatch)?;
        got += r;
        last_full = r == n;
    }
    if zlp && len % mps == 0 && last_full {
        let r = p.request_in(&mut buf[..mps]).await?;
        if r != 0 {
            return Err(Fail::Length(got + r));
        }
    }
    Ok(())
}

impl<P: UsbPipe<pipe::Control, pipe::InOut>> Dev<P> {
    /// Sends `len` bytes from the host to `ep`, and checks the peer got them, with transfers of
    /// up to `host_chunk` bytes on the host and reads of `dev_chunk` bytes on the peer.
    async fn transfer_out<T: pipe::Type>(
        &mut self,
        what: &str,
        p: &mut impl UsbPipe<T, pipe::Out>,
        ep: &EndpointInfo,
        len: usize,
        host_chunk: usize,
        dev_chunk: usize,
        zlp: bool,
        align: usize,
    ) {
        let seed = len as u32 ^ 0x5a5a_0000 ^ (host_chunk as u32) << 20;
        let job = Job {
            flags: if zlp { FLAG_ZLP } else { 0 },
            len: len as u32,
            chunk: dev_chunk as u32,
            seed,
            ..Job::new(JobKind::Recv)
        };
        self.job(ep, job).await;
        match tmo(what, XFER_TIMEOUT, host_out(p, seed, len, host_chunk, zlp, align)).await {
            Ok(()) => {}
            Err(e) => panic!("{} ({} bytes, by {}): host: {}", what, len, host_chunk, e),
        }
        let st = self.wait_job(ep, XFER_TIMEOUT).await;
        if st.state != JobState::Done || st.bytes != len as u32 {
            panic!("{} ({} bytes, by {}, zlp {}): peer: {}", what, len, host_chunk, zlp, st);
        }
    }

    /// Sends `len` bytes from the peer's `ep` to the host, and checks the host got them, with
    /// writes of `dev_chunk` bytes on the peer and transfers of up to `host_chunk` bytes on the
    /// host.
    async fn transfer_in<T: pipe::Type>(
        &mut self,
        what: &str,
        p: &mut impl UsbPipe<T, pipe::In>,
        ep: &EndpointInfo,
        len: usize,
        host_chunk: usize,
        dev_chunk: usize,
        zlp: bool,
        align: usize,
    ) {
        let seed = len as u32 ^ 0xa5a5_0000 ^ (host_chunk as u32) << 20;
        let job = Job {
            flags: if zlp { FLAG_ZLP } else { 0 },
            len: len as u32,
            chunk: dev_chunk as u32,
            seed,
            ..Job::new(JobKind::Send)
        };
        self.job(ep, job).await;
        let mps = ep.max_packet_size as usize;
        match tmo(what, XFER_TIMEOUT, host_in(p, mps, seed, len, host_chunk, zlp, align)).await {
            Ok(()) => {}
            Err(e) => panic!("{} ({} bytes, by {}, zlp {}): host: {}", what, len, host_chunk, zlp, e),
        }
        let st = self.wait_job(ep, XFER_TIMEOUT).await;
        if st.state != JobState::Done || st.bytes != len as u32 {
            panic!("{} ({} bytes, by {}): peer: {}", what, len, host_chunk, st);
        }
    }
}

fn kbps(start: Instant, len: usize) -> u32 {
    (len as u64 * 1000 / start.elapsed().as_micros().max(1)) as u32
}

// ===== Tests

async fn test_descriptors<P: UsbPipe<pipe::Control, pipe::InOut>>(dev: &mut Dev<P>) {
    info!("descriptors");
    let c = dev.config;
    assert_eq!(dev.speed, Speed::Full, "speed");

    // The device descriptor, whole, truncated, and asked for with room to spare.
    let mut b = [0; 256];
    for (wlength, expected) in [(8, 8), (18, 18), (64, 18), (255, 18)] {
        let n = unwrap!(
            dev.ctrl_in(setup(STD_IN, 6, 0x0100, 0, wlength), &mut b[..wlength as usize])
                .await
        );
        assert_eq!(n, expected, "device descriptor with wLength {}", wlength);
        assert_eq!(b[7], c.mps0, "bMaxPacketSize0");
        if n >= 12 {
            assert_eq!(u16::from_le_bytes([b[8], b[9]]), VID);
            assert_eq!(u16::from_le_bytes([b[10], b[11]]), PID);
        }
    }

    // The configuration descriptor, with wLength around its length.
    let total = dev.config_desc_len;
    for wlength in [9, 10, total - 1, total, total + 1, 255] {
        let n = unwrap!(
            dev.ctrl_in(setup(STD_IN, 6, 0x0200, 0, wlength as u16), &mut b[..wlength])
                .await
        );
        assert_eq!(
            n,
            wlength.min(total),
            "configuration descriptor with wLength {}",
            wlength
        );
        assert!(
            b[..n] == dev.config_desc[..n],
            "configuration descriptor differs, wLength {}",
            wlength
        );
    }

    // String descriptors: the language IDs, and the product name, also cut short.
    let n = unwrap!(dev.ctrl_in(setup(STD_IN, 6, 0x0300, 0, 255), &mut b[..255]).await);
    assert!(n >= 4 && b[1] == 3, "string descriptor 0");
    let lang = u16::from_le_bytes([b[2], b[3]]);
    let mut dd = [0; 18];
    unwrap!(dev.ctrl_in(setup(STD_IN, 6, 0x0100, 0, 18), &mut dd).await);
    let iproduct = dd[15] as u16;
    assert!(iproduct != 0, "no product string");
    let n = unwrap!(
        dev.ctrl_in(setup(STD_IN, 6, 0x0300 | iproduct, lang, 255), &mut b[..255])
            .await
    );
    let full = n;
    assert!(n >= 2 && b[0] as usize == n && b[1] == 3, "product string");
    let n = unwrap!(
        dev.ctrl_in(setup(STD_IN, 6, 0x0300 | iproduct, lang, 2), &mut b[..2])
            .await
    );
    assert_eq!(n, 2);
    assert_eq!(b[0] as usize, full, "string descriptor length when cut short");

    // GET_STATUS and GET_CONFIGURATION.
    let n = unwrap!(dev.ctrl_in(setup(STD_IN, 0, 0, 0, 2), &mut b[..2]).await);
    assert_eq!(n, 2, "GET_STATUS(device)");
    let n = unwrap!(dev.ctrl_in(setup(STD_IN, 8, 0, 0, 1), &mut b[..1]).await);
    assert_eq!(n, 1, "GET_CONFIGURATION");
    assert_eq!(b[0], 1, "GET_CONFIGURATION");

    // The endpoints are as configured.
    let e = dev.eps;
    for (ep, mps) in [
        (e.bulk_in, c.bulk_mps as u16),
        (e.bulk_out, c.bulk_mps as u16),
        (e.int_in, c.int_mps as u16),
        (e.int_out, c.int_mps as u16),
        (e.iso_in, c.iso_mps),
        (e.iso_out, c.iso_mps),
    ] {
        assert_eq!(ep.max_packet_size, mps, "max packet size of {}", ep.addr);
    }
    assert_eq!(e.int_in.interval.frames(), c.int_interval_ms as u32);
    assert_eq!(e.iso_in.interval.frames(), c.iso_interval_ms as u32);
}

async fn test_control<P: UsbPipe<pipe::Control, pipe::InOut>>(dev: &mut Dev<P>) {
    let mps0 = dev.config.mps0 as usize;
    let mut buf = [0; CONTROL_BUF_LEN + 4];

    info!("control OUT");
    for align in [0, 1] {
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
            let before = dev.ctrl_log().await.count;
            let b = &mut buf[align..align + len];
            pattern(seed, 0, b);
            match dev.vendor_out(REQ_CTRL_OUT, seed as u16, 0, b).await {
                Ok(()) => {}
                Err(e) => panic!("control OUT of {} bytes: {}", len, e),
            }
            let log = dev.ctrl_log().await;
            assert_eq!(
                log.count,
                before + 1,
                "control OUT of {} bytes: not seen by the peer",
                len
            );
            assert_eq!(log.len, len as u32, "control OUT: length");
            assert!(log.ok, "control OUT of {} bytes: wrong data", len);
        }
    }

    info!("control IN");
    // (bytes the peer has, wLength). When the peer has less than asked for and it's a multiple
    // of the max packet size, it ends the data stage with a ZLP.
    for align in [0, 3] {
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
            // No data stage at all.
            (10, 0),
        ] {
            let seed = 0x2000 + len as u32;
            let b = &mut buf[align..align + wlength];
            b.fill(0xee);
            let n = match dev.vendor_in(REQ_CTRL_IN, seed as u16, len as u16, b).await {
                Ok(n) => n,
                Err(e) => panic!("control IN of {} bytes, wLength {}: {}", len, wlength, e),
            };
            assert_eq!(n, len.min(wlength), "control IN of {} bytes, wLength {}", len, wlength);
            assert!(
                check_pattern(seed, 0, &b[..n]).is_ok(),
                "control IN of {} bytes: wrong data",
                len
            );
            assert!(
                b[n..].iter().all(|&x| x == 0xee),
                "control IN of {} bytes, wLength {}: wrote past the data",
                len,
                wlength
            );
        }
    }

    info!("control stall");
    // IN: stalled data stage. OUT without data: stalled status stage. OUT with data: the
    // data is accepted, the status stage is stalled.
    for (dir_in, len) in [(true, 16), (false, 0), (false, 16)] {
        let r = if dir_in {
            dev.vendor_in(REQ_CTRL_STALL, 0, 0, &mut buf[..len]).await.map(|_| ())
        } else {
            dev.vendor_out(REQ_CTRL_STALL, 0, 0, &buf[..len]).await
        };
        assert_eq!(r, Err(PipeError::Stall), "control stall, IN {}, {} bytes", dir_in, len);
        dev.ping("control stall").await;
    }

    // The peer takes its time: the host must keep retrying the NAKed stage.
    info!("control with NAKs");
    for ms in [1u16, 10, 100, 300] {
        dev.ctrl_delay(ms).await;
        let start = Instant::now();
        let n = unwrap!(
            dev.vendor_in(REQ_CTRL_IN, 0x55, 64, &mut buf[..64]).await,
            "delayed control IN"
        );
        let el = start.elapsed().as_millis();
        assert!(
            n == 64 && check_pattern(0x55, 0, &buf[..64]).is_ok(),
            "delayed control IN: data"
        );
        assert!(
            el + 1 >= ms as u64,
            "delayed control IN took {} ms, less than the delay",
            el
        );

        dev.ctrl_delay(ms).await;
        let before = dev.ctrl_log().await.count;
        pattern(0x56, 0, &mut buf[..10]);
        unwrap!(
            dev.vendor_out(REQ_CTRL_OUT, 0x56, 0, &buf[..10]).await,
            "delayed control OUT"
        );
        let log = dev.ctrl_log().await;
        assert!(log.count == before + 1 && log.ok, "delayed control OUT: data");

        dev.ctrl_delay(ms).await;
        let r = dev.vendor_in(REQ_CTRL_STALL, 0, 0, &mut buf[..16]).await;
        assert_eq!(r, Err(PipeError::Stall), "delayed stall");
    }
    dev.ping("delayed control").await;

    info!("control back to back");
    const COUNT: u32 = 200;
    let start = Instant::now();
    for i in 0..COUNT {
        let mut b = [0; INFO_LEN];
        let n = unwrap!(dev.vendor_in(REQ_INFO, 0, 0, &mut b).await, "control back to back");
        assert!(n == INFO_LEN && b[0] == VERSION, "control back to back: request {}", i);
    }
    let us = start.elapsed().as_micros() / COUNT as u64;
    info!("control IN: {} us each", us);
    // A control transfer with a short data stage fits in a frame or two.
    assert!(us < 3000, "control transfers too slow: {} us each", us);
}

async fn test_control_timeout<P: UsbPipe<pipe::Control, pipe::InOut>>(dev: &mut Dev<P>) {
    info!("control timeout");
    let mut t = TimeoutConfig::default();
    t.data_timeout = core::time::Duration::from_millis(100);
    t.no_data_timeout = core::time::Duration::from_millis(100);
    dev.ep0.set_timeout(t);

    dev.ctrl_delay(400).await;
    let mut b = [0; 64];
    let start = Instant::now();
    let r = dev.vendor_in(REQ_CTRL_IN, 0x55, 64, &mut b).await;
    let el = start.elapsed().as_millis();
    dev.ep0.set_timeout(TimeoutConfig::default());
    // Let the peer finish.
    Timer::after_millis(450).await;
    dev.ping("control timeout").await;
    assert_eq!(r, Err(PipeError::Timeout), "control IN NAKed past the timeout");
    assert!((90..300).contains(&el), "control IN timeout of 100 ms took {} ms", el);
}

async fn test_bulk<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.bulk_in.max_packet_size as usize;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(dev, &e.bulk_out).await;

    // (length, host transfer size, peer read/write size, ZLP at the end)
    let cases = [
        (0, mps, mps, true),
        (1, mps, mps, false),
        (mps - 1, mps, mps, false),
        (mps, mps, mps, false),
        // The peer reads more than a packet: only the ZLP ends its read.
        (mps, mps, 512, true),
        (mps + 1, mps, mps, false),
        (2 * mps, 4 * mps, mps, true),
        (2 * mps, 2 * mps, 512, true),
        (1000, 4096, 512, false),
        // Host transfers that end with a short packet in the middle of the stream.
        (1000, 100, 512, false),
        // Peer transfers of one packet, host transfers of many.
        (4096, 4096, mps, false),
        (4096, 4096, 512, true),
        (16384, 4096, 1024, false),
    ];

    info!("bulk OUT");
    for align in [0, 1] {
        for (len, host_chunk, dev_chunk, zlp) in cases {
            dev.transfer_out(
                "bulk OUT",
                &mut p_out,
                &e.bulk_out,
                len,
                host_chunk,
                dev_chunk,
                zlp,
                align,
            )
            .await;
        }
    }
    info!("bulk IN");
    for align in [0, 3] {
        for (len, host_chunk, dev_chunk, zlp) in cases {
            if host_chunk % mps != 0 {
                // IN transfers must be a multiple of the max packet size.
                continue;
            }
            dev.transfer_in("bulk IN", &mut p_in, &e.bulk_in, len, host_chunk, dev_chunk, zlp, align)
                .await;
        }
    }

    // A transfer that ends exactly at the end of the host's buffer, then the next packets: the
    // host must not read ahead.
    info!("bulk IN: exact transfers");
    let seed = 0x1234;
    dev.job(
        &e.bulk_in,
        Job {
            len: 8 * mps as u32,
            chunk: 8 * mps as u32,
            seed,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let mut buf = [0; HOST_BUF_LEN];
    let mut got = 0;
    for n in [mps, 2 * mps, mps, 4 * mps] {
        let r = unwrap!(tmo("bulk IN exact", XFER_TIMEOUT, p_in.request_in(&mut buf[..n])).await);
        assert_eq!(r, n, "bulk IN into a buffer of {} bytes", n);
        assert!(check_pattern(seed, got, &buf[..r]).is_ok(), "bulk IN exact: wrong data");
        got += r;
    }
    dev.job_ok("bulk IN exact", &e.bulk_in).await;
}

async fn test_bulk_nak<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.bulk_in.max_packet_size as usize;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(dev, &e.bulk_out).await;
    let mut buf = [0; HOST_BUF_LEN];

    // The peer writes one packet at a time, with pauses: the host's transfer is NAKed in the
    // middle, and must carry on where it stopped.
    info!("bulk IN with NAKs between packets");
    for (gap, packets) in [(1, 10), (3, 5)] {
        let len = packets * mps;
        let seed = 0x3100 + gap as u32;
        dev.job(
            &e.bulk_in,
            Job {
                flags: FLAG_ZLP,
                gap_ms: gap,
                len: len as u32,
                chunk: mps as u32,
                seed,
                ..Job::new(JobKind::Send)
            },
        )
        .await;
        let r = tmo(
            "bulk IN with NAKs",
            XFER_TIMEOUT,
            p_in.request_in(&mut buf[..len + mps]),
        )
        .await;
        match r {
            Ok(n) if n == len && check_pattern(seed, 0, &buf[..n]).is_ok() => {}
            Ok(n) => panic!(
                "bulk IN with NAKs: got {} bytes of {}, data ok: {}",
                n,
                len,
                check_pattern(seed, 0, &buf[..n.min(len)]).is_ok()
            ),
            Err(e) => panic!("bulk IN with NAKs: {}", e),
        }
        dev.job_ok("bulk IN with NAKs", &e.bulk_in).await;
    }

    info!("bulk OUT with NAKs between packets");
    for (gap, len) in [(1, 1000), (2, 16 * mps)] {
        let seed = 0x3200 + gap as u32;
        dev.job(
            &e.bulk_out,
            Job {
                gap_ms: gap,
                len: len as u32,
                chunk: mps as u32,
                seed,
                ..Job::new(JobKind::Recv)
            },
        )
        .await;
        pattern(seed, 0, &mut buf[..len]);
        let r = tmo(
            "bulk OUT with NAKs",
            XFER_TIMEOUT,
            p_out.request_out(&buf[..len], false),
        )
        .await;
        unwrap!(r, "bulk OUT with NAKs");
        let st = dev.job_ok("bulk OUT with NAKs", &e.bulk_out).await;
        assert_eq!(st.bytes, len as u32);
    }

    // The peer is busy for a while before the transfer.
    info!("bulk with long NAKs");
    let seed = 0x3300;
    dev.job(
        &e.bulk_in,
        Job {
            delay_ms: 300,
            len: 100,
            chunk: 100,
            seed,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let start = Instant::now();
    let n = unwrap!(tmo("bulk IN after 300 ms", XFER_TIMEOUT, p_in.request_in(&mut buf[..512])).await);
    assert!(
        n == 100 && check_pattern(seed, 0, &buf[..n]).is_ok(),
        "bulk IN after 300 ms"
    );
    assert!(start.elapsed().as_millis() >= 290);
    dev.job_ok("bulk IN after 300 ms", &e.bulk_in).await;

    dev.job(
        &e.bulk_out,
        Job {
            delay_ms: 300,
            len: 3 * mps as u32 + 1,
            chunk: 512,
            seed,
            ..Job::new(JobKind::Recv)
        },
    )
    .await;
    pattern(seed, 0, &mut buf[..3 * mps + 1]);
    let start = Instant::now();
    unwrap!(
        tmo(
            "bulk OUT after 300 ms",
            XFER_TIMEOUT,
            p_out.request_out(&buf[..3 * mps + 1], false)
        )
        .await
    );
    // The peer takes the first packet at once, the rest when it's done waiting.
    assert!(start.elapsed().as_millis() >= 290);
    dev.job_ok("bulk OUT after 300 ms", &e.bulk_out).await;
}

async fn test_halt<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.bulk_in.max_packet_size as usize;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(dev, &e.bulk_out).await;
    let mut buf = [0; HOST_BUF_LEN];

    info!("halt: stalled by the peer");
    dev.job(&e.bulk_in, Job::new(JobKind::Stall)).await;
    dev.job_ok("stall", &e.bulk_in).await;
    assert!(dev.halted(&e.bulk_in).await, "GET_STATUS: IN endpoint not halted");
    let r = tmo("IN to stalled endpoint", XFER_TIMEOUT, p_in.request_in(&mut buf[..mps])).await;
    assert_eq!(r, Err(PipeError::Stall), "IN to stalled endpoint");
    // Twice: the host must not be stuck in some error state.
    let r = tmo("IN to stalled endpoint", XFER_TIMEOUT, p_in.request_in(&mut buf[..mps])).await;
    assert_eq!(r, Err(PipeError::Stall), "IN to stalled endpoint, again");
    dev.clear_halt(&e.bulk_in).await;
    p_in.reset_data_toggle();
    assert!(
        !dev.halted(&e.bulk_in).await,
        "GET_STATUS: IN endpoint halted after clearing"
    );
    dev.transfer_in("IN after clear halt", &mut p_in, &e.bulk_in, 100, 512, mps, false, 0)
        .await;

    dev.job(&e.bulk_out, Job::new(JobKind::Stall)).await;
    dev.job_ok("stall", &e.bulk_out).await;
    let r = tmo(
        "OUT to stalled endpoint",
        XFER_TIMEOUT,
        p_out.request_out(&buf[..mps], false),
    )
    .await;
    assert_eq!(r, Err(PipeError::Stall), "OUT to stalled endpoint");
    let r = tmo(
        "OUT to stalled endpoint",
        XFER_TIMEOUT,
        p_out.request_out(&buf[..1], false),
    )
    .await;
    assert_eq!(r, Err(PipeError::Stall), "OUT to stalled endpoint, again");
    dev.clear_halt(&e.bulk_out).await;
    p_out.reset_data_toggle();
    dev.transfer_out("OUT after clear halt", &mut p_out, &e.bulk_out, 100, 512, 512, false, 0)
        .await;

    info!("halt: stalled by the host");
    dev.set_halt(&e.bulk_in).await;
    assert!(dev.halted(&e.bulk_in).await, "IN endpoint not halted after SET_FEATURE");
    let r = tmo("IN to halted endpoint", XFER_TIMEOUT, p_in.request_in(&mut buf[..mps])).await;
    assert_eq!(r, Err(PipeError::Stall), "IN to halted endpoint");
    dev.clear_halt(&e.bulk_in).await;
    p_in.reset_data_toggle();
    dev.transfer_in("IN after clear halt", &mut p_in, &e.bulk_in, 100, 512, mps, false, 0)
        .await;

    dev.set_halt(&e.bulk_out).await;
    let r = tmo(
        "OUT to halted endpoint",
        XFER_TIMEOUT,
        p_out.request_out(&buf[..mps], false),
    )
    .await;
    assert_eq!(r, Err(PipeError::Stall), "OUT to halted endpoint");
    dev.clear_halt(&e.bulk_out).await;
    p_out.reset_data_toggle();
    dev.transfer_out("OUT after clear halt", &mut p_out, &e.bulk_out, 100, 512, 512, false, 0)
        .await;

    // The peer stalls in the middle of the host's transfer.
    info!("halt: stall in the middle of a transfer");
    dev.job(
        &e.bulk_in,
        Job {
            flags: FLAG_STALL_AFTER,
            gap_ms: 5,
            len: mps as u32,
            chunk: mps as u32,
            seed: 1,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let r = tmo(
        "IN stalled mid-transfer",
        XFER_TIMEOUT,
        p_in.request_in(&mut buf[..4 * mps]),
    )
    .await;
    assert_eq!(r, Err(PipeError::Stall), "IN stalled in the middle of a transfer");
    dev.clear_halt(&e.bulk_in).await;
    p_in.reset_data_toggle();
    dev.transfer_in(
        "IN after mid-transfer stall",
        &mut p_in,
        &e.bulk_in,
        3 * mps,
        4 * mps,
        mps,
        true,
        0,
    )
    .await;

    dev.job(
        &e.bulk_out,
        Job {
            flags: FLAG_STALL_AFTER,
            len: mps as u32,
            chunk: mps as u32,
            seed: 2,
            ..Job::new(JobKind::Recv)
        },
    )
    .await;
    pattern(2, 0, &mut buf[..4 * mps]);
    let r = tmo(
        "OUT stalled mid-transfer",
        XFER_TIMEOUT,
        p_out.request_out(&buf[..4 * mps], false),
    )
    .await;
    assert_eq!(r, Err(PipeError::Stall), "OUT stalled in the middle of a transfer");
    dev.job_ok("OUT stalled mid-transfer", &e.bulk_out).await;
    dev.clear_halt(&e.bulk_out).await;
    p_out.reset_data_toggle();
    // The peer may have taken another packet before it stalled.
    let len = 3 * mps;
    let seed = 3;
    dev.job(
        &e.bulk_out,
        Job {
            flags: FLAG_PREFIX,
            len: len as u32,
            chunk: mps as u32,
            seed,
            seed2: 2,
            seed2_offset: mps as u32,
            ..Job::new(JobKind::Recv)
        },
    )
    .await;
    pattern(seed, 0, &mut buf[..len]);
    let r = tmo(
        "OUT after mid-transfer stall",
        XFER_TIMEOUT,
        p_out.request_out(&buf[..len], false),
    )
    .await;
    unwrap!(r, "OUT after mid-transfer stall");
    let st = dev.wait_job(&e.bulk_out, XFER_TIMEOUT).await;
    if st.state != JobState::Done || st.prefix > mps as u32 {
        panic!("OUT after mid-transfer stall: peer: {}", st);
    }

    // Clearing the halt resets the data toggle to DATA0 on both sides, even when the endpoint
    // wasn't halted. After an odd number of packets, a host that doesn't reset its toggle
    // sends or expects the wrong one, and the packet after the clear is lost.
    info!("halt: data toggle reset");
    for before in [1, 2, 3] {
        for after in [1, 3] {
            dev.transfer_in(
                "IN before clear halt",
                &mut p_in,
                &e.bulk_in,
                before * mps,
                mps,
                mps,
                false,
                0,
            )
            .await;
            dev.clear_halt(&e.bulk_in).await;
            p_in.reset_data_toggle();
            dev.transfer_in(
                "IN after toggle reset",
                &mut p_in,
                &e.bulk_in,
                after * mps,
                after * mps,
                512,
                false,
                0,
            )
            .await;

            dev.transfer_out(
                "OUT before clear halt",
                &mut p_out,
                &e.bulk_out,
                before * mps,
                mps,
                mps,
                false,
                0,
            )
            .await;
            dev.clear_halt(&e.bulk_out).await;
            p_out.reset_data_toggle();
            dev.transfer_out(
                "OUT after toggle reset",
                &mut p_out,
                &e.bulk_out,
                after * mps,
                after * mps,
                512,
                false,
                0,
            )
            .await;
        }
    }

    // A new pipe to the same endpoint starts at DATA0, so it needs the device's toggle reset
    // too. After it, transfers on it work, whatever the old pipe did.
    info!("halt: new pipe");
    dev.transfer_in("IN before new pipe", &mut p_in, &e.bulk_in, mps, mps, mps, false, 0)
        .await;
    drop(p_in);
    dev.clear_halt(&e.bulk_in).await;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    dev.transfer_in("IN on new pipe", &mut p_in, &e.bulk_in, 3 * mps, 4 * mps, mps, true, 0)
        .await;
}

async fn test_interrupt<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.int_in.max_packet_size as usize;
    let interval = e.int_in.interval.frames() as u64;
    let mut p_in = h.pipe::<pipe::Interrupt, pipe::In>(dev, &e.int_in).await;
    let mut p_out = h.pipe::<pipe::Interrupt, pipe::Out>(dev, &e.int_out).await;
    let mut buf = [0; HOST_BUF_LEN];
    info!("interrupt, every {} ms", interval);

    info!("interrupt IN/OUT");
    for len in [0, 1, mps - 1, mps] {
        dev.transfer_in("interrupt IN", &mut p_in, &e.int_in, len, mps, mps, len == 0, 0)
            .await;
        dev.transfer_out("interrupt OUT", &mut p_out, &e.int_out, len, mps, mps, len == 0, 0)
            .await;
    }

    // An interrupt IN transfer is one poll: one packet per request, even into a larger buffer.
    info!("interrupt IN: a packet per request");
    let len = 4 * mps + mps / 2;
    let seed = 0x4100;
    dev.job(
        &e.int_in,
        Job {
            len: len as u32,
            chunk: len as u32,
            seed,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let mut got = 0;
    for i in 0..5 {
        let n = unwrap!(tmo("interrupt IN", XFER_TIMEOUT, p_in.request_in(&mut buf[..len])).await);
        let expected = if i < 4 { mps } else { mps / 2 };
        assert_eq!(n, expected, "interrupt IN into a large buffer: packet {}", i);
        assert!(check_pattern(seed, got, &buf[..n]).is_ok(), "interrupt IN: wrong data");
        got += n;
    }
    dev.job_ok("interrupt IN", &e.int_in).await;

    // Several packets in one OUT request.
    info!("interrupt OUT: several packets");
    dev.transfer_out("interrupt OUT", &mut p_out, &e.int_out, len, len, 512, false, 0)
        .await;

    // The host keeps polling while the peer has nothing.
    info!("interrupt IN: NAKed for a while");
    let seed = 0x4200;
    dev.job(
        &e.int_in,
        Job {
            delay_ms: 50,
            len: mps as u32 - 1,
            chunk: mps as u32 - 1,
            seed,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let start = Instant::now();
    let n = unwrap!(tmo("interrupt IN", XFER_TIMEOUT, p_in.request_in(&mut buf[..mps])).await);
    let el = start.elapsed().as_millis();
    assert!(
        n == mps - 1 && check_pattern(seed, 0, &buf[..n]).is_ok(),
        "interrupt IN after NAKs"
    );
    assert!(
        (45..=60 + 2 * interval).contains(&el),
        "interrupt IN NAKed for 50 ms took {} ms",
        el
    );

    // A host polls once per service interval at most... and must keep up with it.
    info!("interrupt polling rate");
    let count = (300 / interval).clamp(20, 100) as usize;
    let seed = 0x4300;
    dev.job(
        &e.int_in,
        Job {
            len: (count * mps) as u32,
            chunk: mps as u32,
            seed,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let start = Instant::now();
    for i in 0..count {
        let n = unwrap!(tmo("interrupt IN", XFER_TIMEOUT, p_in.request_in(&mut buf[..mps])).await);
        assert!(
            n == mps && check_pattern(seed, i * mps, &buf[..n]).is_ok(),
            "interrupt IN polling: packet {}",
            i
        );
    }
    let el_in = start.elapsed().as_millis();
    dev.job_ok("interrupt IN polling", &e.int_in).await;

    dev.job(
        &e.int_out,
        Job {
            len: (count * mps) as u32,
            chunk: mps as u32,
            seed,
            ..Job::new(JobKind::Recv)
        },
    )
    .await;
    let start = Instant::now();
    for i in 0..count {
        pattern(seed, i * mps, &mut buf[..mps]);
        unwrap!(tmo("interrupt OUT", XFER_TIMEOUT, p_out.request_out(&buf[..mps], false)).await);
    }
    let el_out = start.elapsed().as_millis();
    dev.job_ok("interrupt OUT polling", &e.int_out).await;

    info!(
        "interrupt: {} packets IN in {} ms, OUT in {} ms, interval {} ms",
        count, el_in, el_out, interval
    );
    let max = count as u64 * interval * 3 / 2 + 20;
    assert!(el_in <= max, "interrupt IN: {} packets took {} ms", count, el_in);
    assert!(el_out <= max, "interrupt OUT: {} packets took {} ms", count, el_out);
    // One transaction per frame at most, at full speed.
    let min = count as u64 - 2;
    assert!(el_in >= min, "interrupt IN: {} packets in {} ms", count, el_in);
    assert!(el_out >= min, "interrupt OUT: {} packets in {} ms", count, el_out);
}

async fn test_cancel<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.bulk_in.max_packet_size as usize;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(dev, &e.bulk_out).await;
    let mut p_int = h.pipe::<pipe::Interrupt, pipe::In>(dev, &e.int_in).await;
    let mut buf = [0; HOST_BUF_LEN];

    // Dropping an IN transfer the device is NAKing must leave nothing behind: the next one gets
    // the device's data, with the right toggle.
    info!("cancel: IN while NAKed");
    for (i, us) in [0u64, 100, 500, 1000, 1500, 3000, 10_000, 20_000]
        .into_iter()
        .enumerate()
    {
        let r = with_timeout(Duration::from_micros(us), p_in.request_in(&mut buf[..512])).await;
        assert!(r.is_err(), "bulk IN with nothing to send completed: {}", r);
        let r = with_timeout(Duration::from_micros(us), p_int.request_in(&mut buf[..512])).await;
        assert!(r.is_err(), "interrupt IN with nothing to send completed: {}", r);
        // Odd and even numbers of packets, so a wrong toggle is noticed.
        let len = (i % 3 + 1) * mps;
        dev.transfer_in("bulk IN after cancel", &mut p_in, &e.bulk_in, len, len, mps, false, 0)
            .await;
        dev.transfer_in(
            "interrupt IN after cancel",
            &mut p_int,
            &e.int_in,
            mps,
            mps,
            mps,
            false,
            0,
        )
        .await;
    }

    // Dropping an OUT transfer the device is NAKing. The device may have taken some of its
    // packets, whole ones: the next transfer must carry on with the right toggle, or its first
    // packet is taken for a repeat and dropped.
    info!("cancel: OUT while NAKed");
    for us in [500u64, 2000, 20_000] {
        dev.job(&e.bulk_out, Job::new(JobKind::Idle)).await;
        let seed_a = 0x5100 + us as u32;
        pattern(seed_a, 0, &mut buf[..3 * mps]);
        let r = with_timeout(Duration::from_micros(us), p_out.request_out(&buf[..3 * mps], false)).await;
        assert!(r.is_err(), "bulk OUT to an endpoint not reading completed: {}", r);

        let seed_b = 0x5200 + us as u32;
        let len = 2 * mps + 5;
        dev.job(
            &e.bulk_out,
            Job {
                flags: FLAG_PREFIX,
                len: len as u32,
                chunk: mps as u32,
                seed: seed_b,
                seed2: seed_a,
                ..Job::new(JobKind::Recv)
            },
        )
        .await;
        pattern(seed_b, 0, &mut buf[..len]);
        unwrap!(
            tmo(
                "bulk OUT after cancel",
                XFER_TIMEOUT,
                p_out.request_out(&buf[..len], false)
            )
            .await
        );
        let st = dev.wait_job(&e.bulk_out, XFER_TIMEOUT).await;
        if st.state != JobState::Done || st.prefix % mps as u32 != 0 || st.prefix > 3 * mps as u32 {
            panic!("bulk OUT after a cancelled one: peer: {}", st);
        }
        info!("cancelled OUT after {} us: peer had {} bytes of it", us, st.prefix);
    }

    // Dropping a control transfer whose data stage is NAKed.
    info!("cancel: control");
    dev.ctrl_delay(100).await;
    let r = with_timeout(
        Duration::from_millis(20),
        dev.ep0
            .control_in(&setup(VENDOR_IN, REQ_CTRL_IN, 1, 64, 64), &mut buf[..64]),
    )
    .await;
    assert!(r.is_err(), "delayed control IN completed: {}", r);
    Timer::after_millis(150).await;
    dev.ping("cancelled control IN").await;
}

async fn test_concurrent<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.bulk_in.max_packet_size as usize;
    let int_mps = e.int_in.max_packet_size as usize;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(dev, &e.bulk_out).await;
    let mut p_int_in = h.pipe::<pipe::Interrupt, pipe::In>(dev, &e.int_in).await;
    let mut p_int_out = h.pipe::<pipe::Interrupt, pipe::Out>(dev, &e.int_out).await;

    info!("all endpoints at once");
    const LEN: usize = 64 * 1024;
    let int_len = 100 * int_mps;
    let (s_in, s_out, s_iin, s_iout) = (0x6001, 0x6002, 0x6003, 0x6004);
    for (ep, kind, len, chunk, seed) in [
        (&e.bulk_in, JobKind::Send, LEN, 512, s_in),
        (&e.bulk_out, JobKind::Recv, LEN, 512, s_out),
        (&e.int_in, JobKind::Send, int_len, int_mps, s_iin),
        (&e.int_out, JobKind::Recv, int_len, int_mps, s_iout),
    ] {
        dev.job(
            ep,
            Job {
                len: len as u32,
                chunk: chunk as u32,
                seed,
                ..Job::new(kind)
            },
        )
        .await;
    }
    let ctrl = async {
        // Control transfers in between.
        let mut n = 0;
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(200) {
            let mut b = [0; 100];
            match dev.vendor_in(REQ_CTRL_IN, 0x99, 100, &mut b).await {
                Ok(100) if check_pattern(0x99, 0, &b).is_ok() => n += 1,
                r => return Err(r),
            }
        }
        Ok(n)
    };
    let (r_in, r_out, r_iin, r_iout, r_ctrl) = tmo(
        "all endpoints at once",
        Duration::from_secs(5),
        join5(
            host_in(&mut p_in, mps, s_in, LEN, 4096, false, 0),
            host_out(&mut p_out, s_out, LEN, 4096, false, 0),
            host_in(&mut p_int_in, int_mps, s_iin, int_len, int_mps, false, 0),
            host_out(&mut p_int_out, s_iout, int_len, int_mps, false, 0),
            ctrl,
        ),
    )
    .await;
    if r_in.is_err() || r_out.is_err() || r_iin.is_err() || r_iout.is_err() || r_ctrl.is_err() {
        panic!(
            "all endpoints at once: bulk IN {}, bulk OUT {}, interrupt IN {}, interrupt OUT {}, control {}",
            r_in, r_out, r_iin, r_iout, r_ctrl
        );
    }
    info!("{} control transfers in between", r_ctrl);
    for ep in [&e.bulk_in, &e.bulk_out, &e.int_in, &e.int_out] {
        dev.job_ok("all endpoints at once", ep).await;
    }
}

async fn test_throughput<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>, caps: &Caps) {
    let e = dev.eps;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(dev, &e.bulk_out).await;
    const LEN: usize = 256 * 1024;

    info!("bulk throughput");
    let start = Instant::now();
    dev.transfer_out(
        "bulk OUT throughput",
        &mut p_out,
        &e.bulk_out,
        LEN,
        4096,
        1024,
        false,
        0,
    )
    .await;
    let out = kbps(start, LEN);
    let start = Instant::now();
    dev.transfer_in("bulk IN throughput", &mut p_in, &e.bulk_in, LEN, 4096, 1024, false, 0)
        .await;
    let inn = kbps(start, LEN);

    let mps = e.bulk_in.max_packet_size as usize;
    let (s_out, s_in) = (0x7001, 0x7002);
    dev.job(
        &e.bulk_out,
        Job {
            len: LEN as u32,
            chunk: 1024,
            seed: s_out,
            ..Job::new(JobKind::Recv)
        },
    )
    .await;
    dev.job(
        &e.bulk_in,
        Job {
            len: LEN as u32,
            chunk: 1024,
            seed: s_in,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let start = Instant::now();
    let (r_out, r_in) = tmo(
        "bulk IN+OUT",
        Duration::from_secs(10),
        join(
            host_out(&mut p_out, s_out, LEN, 4096, false, 0),
            host_in(&mut p_in, mps, s_in, LEN, 4096, false, 0),
        ),
    )
    .await;
    if r_out.is_err() || r_in.is_err() {
        panic!("bulk IN+OUT: OUT {}, IN {}", r_out, r_in);
    }
    let both = kbps(start, LEN);
    dev.job_ok("bulk IN+OUT", &e.bulk_out).await;
    dev.job_ok("bulk IN+OUT", &e.bulk_in).await;

    info!(
        "bulk throughput: OUT {} kB/s, IN {} kB/s, both {} kB/s each",
        out, inn, both
    );
    let min = caps.min_bulk_kbytes_per_sec;
    assert!(out >= min && inn >= min, "bulk throughput too low");
    assert!(
        both >= caps.min_bulk_both_kbytes_per_sec,
        "bulk throughput with both directions at once too low"
    );
}

#[derive(Default, Format)]
struct IsoInStats {
    packets: u32,
    empty: u32,
    errors: u32,
    first_error: Option<PipeError>,
    bad: u32,
    missing: u32,
    first: Option<u32>,
    last: Option<u32>,
}

async fn iso_in_loop<T: pipe::Type>(
    p: &mut impl UsbPipe<T, pipe::In>,
    mps: usize,
    seed: u32,
    count: u32,
) -> IsoInStats {
    let mut st = IsoInStats::default();
    // A buffer larger than a packet: it must still be one packet per request.
    let mut buf = [0; 512];
    for _ in 0..count {
        match p.request_in(&mut buf).await {
            Ok(0) => st.empty += 1,
            Ok(n) => match check_iso_packet(seed, &buf[..n]) {
                Some(seq) if n == iso_packet_len(seq, mps) && st.last.is_none_or(|l| seq > l) => {
                    st.missing += seq - st.last.map_or(seq, |l| l + 1);
                    st.first.get_or_insert(seq);
                    st.last = Some(seq);
                    st.packets += 1;
                }
                _ => st.bad += 1,
            },
            Err(e) => {
                st.errors += 1;
                st.first_error.get_or_insert(e);
            }
        }
    }
    st
}

async fn iso_out_loop<T: pipe::Type>(
    p: &mut impl UsbPipe<T, pipe::Out>,
    mps: usize,
    seed: u32,
    count: u32,
) -> (u32, Option<PipeError>) {
    let mut buf = [0; 1024];
    let mut errors = 0;
    let mut first_error = None;
    for seq in 0..count {
        let len = iso_packet_len(seq, mps);
        iso_packet(seed, seq, &mut buf[..len]);
        if let Err(e) = p.request_out(&buf[..len], true).await {
            errors += 1;
            first_error.get_or_insert(e);
        }
    }
    (errors, first_error)
}

async fn test_iso<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.iso_in.max_packet_size as usize;
    let interval = e.iso_in.interval.frames();
    let count = (500 / interval).max(64);
    info!("isochronous, every {} ms", interval);

    dev.set_interface(1, 1).await;
    let mut p_in = h.pipe::<pipe::Isochronous, pipe::In>(dev, &e.iso_in).await;
    let mut p_out = h.pipe::<pipe::Isochronous, pipe::Out>(dev, &e.iso_out).await;

    // The peer has a packet ready every service interval, so the host must get one every
    // service interval.
    info!("isochronous IN");
    let seed = 0x8100;
    dev.job(
        &e.iso_in,
        Job {
            seed,
            ..Job::new(JobKind::IsoSend)
        },
    )
    .await;
    let start = Instant::now();
    let st = tmo(
        "isochronous IN",
        Duration::from_secs(5),
        iso_in_loop(&mut p_in, mps, seed, count),
    )
    .await;
    let el_in = start.elapsed().as_millis();
    dev.job(&e.iso_in, Job::new(JobKind::Idle)).await;
    info!("isochronous IN: {} requests in {} ms: {}", count, el_in, st);

    // The host sends a packet every service interval.
    info!("isochronous OUT");
    let seed = 0x8200;
    dev.job(
        &e.iso_out,
        Job {
            len: count,
            chunk: 512,
            seed,
            ..Job::new(JobKind::IsoRecv)
        },
    )
    .await;
    // Let the peer start reading: a packet that comes before is lost, which is fine for
    // isochronous data, but not what is tested here.
    Timer::after_millis(2).await;
    let start = Instant::now();
    let (errors, first_error) = tmo(
        "isochronous OUT",
        Duration::from_secs(5),
        iso_out_loop(&mut p_out, mps, seed, count),
    )
    .await;
    let el_out = start.elapsed().as_millis();
    let dst = dev.wait_job(&e.iso_out, Duration::from_millis(100)).await;
    info!(
        "isochronous OUT: {} packets in {} ms, {} errors ({}), peer: {}",
        count, el_out, errors, first_error, dst
    );

    // Both at once, as audio does.
    info!("isochronous IN+OUT");
    let (seed_in, seed_out) = (0x8300, 0x8400);
    dev.job(
        &e.iso_in,
        Job {
            seed: seed_in,
            ..Job::new(JobKind::IsoSend)
        },
    )
    .await;
    dev.job(
        &e.iso_out,
        Job {
            len: count,
            chunk: 512,
            seed: seed_out,
            ..Job::new(JobKind::IsoRecv)
        },
    )
    .await;
    // Let the peer start reading: a packet that comes before is lost, which is fine for
    // isochronous data, but not what is tested here.
    Timer::after_millis(2).await;
    let (st2, (errors2, first_error2)) = tmo(
        "isochronous IN+OUT",
        Duration::from_secs(5),
        join(
            iso_in_loop(&mut p_in, mps, seed_in, count),
            iso_out_loop(&mut p_out, mps, seed_out, count),
        ),
    )
    .await;
    let dst2 = dev.wait_job(&e.iso_out, Duration::from_millis(100)).await;
    dev.job(&e.iso_in, Job::new(JobKind::Idle)).await;
    info!(
        "isochronous IN+OUT: IN {}, OUT {} errors ({}), peer: {}",
        st2, errors2, first_error2, dst2
    );

    dev.set_interface(1, 0).await;

    // All checks at the end, so a failure in one doesn't hide the others.
    // `count` service intervals, minus up to one, as the first and last packets go out
    // anywhere in theirs.
    let lo = (count as u64 - 2) * interval as u64;
    let hi = count as u64 * interval as u64 * 11 / 10 + 5;
    for (what, st) in [("isochronous IN", &st), ("isochronous IN+OUT: IN", &st2)] {
        assert!(st.errors == 0 && st.bad == 0, "{}: {}", what, st);
        // The peer's first packet may come up to two service intervals after the host's first
        // poll.
        assert!(st.empty <= 2, "{}: empty packets: {}", what, st);
        assert!(st.missing == 0, "{}: the host skipped service intervals: {}", what, st);
    }
    assert!(
        (lo..=hi).contains(&el_in),
        "isochronous IN: {} requests every {} ms took {} ms",
        count,
        interval,
        el_in
    );
    for (what, errors, dst) in [
        ("isochronous OUT", errors, &dst),
        ("isochronous IN+OUT: OUT", errors2, &dst2),
    ] {
        assert!(errors == 0, "{}: host errors", what);
        assert!(
            dst.state == JobState::Done && dst.iso_bad == 0 && dst.iso_missing == 0 && dst.iso_first == 0,
            "{}: peer: {}",
            what,
            dst
        );
    }
    assert!(
        (lo..=hi).contains(&el_out),
        "isochronous OUT: {} packets every {} ms took {} ms",
        count,
        interval,
        el_out
    );
}

async fn test_pipes<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>, caps: &Caps) {
    let e = dev.eps;
    info!("pipe allocation");
    let mut pipes: [Option<<Alloc<'d, C> as UsbHostAllocator<'d>>::Pipe<pipe::Bulk, pipe::In>>; 32] =
        core::array::from_fn(|_| None);
    let mut count = 0;
    for p in pipes.iter_mut() {
        match h.bus.alloc_pipe::<pipe::Bulk, pipe::In>(dev.addr, &e.bulk_in, None) {
            Ok(pipe) => {
                *p = Some(pipe);
                count += 1;
            }
            // Out of channels, or of memory for their buffers.
            Err(HostError::OutOfPipes | HostError::InsufficientMemory) => break,
            Err(e) => panic!("pipe allocation: {}", e),
        }
    }
    info!("{} pipes free", count);
    assert!(count < pipes.len(), "no limit on pipes?");
    assert!(count + 1 >= caps.min_pipes, "only {} pipes", count + 1);
    // The control endpoint still works with all of them taken.
    dev.ping("all pipes taken").await;
    // Use the last one.
    let mps = e.bulk_in.max_packet_size as usize;
    let mut last = unwrap!(pipes[count - 1].take());
    for p in pipes.iter_mut() {
        *p = None;
    }
    dev.clear_halt(&e.bulk_in).await;
    dev.transfer_in(
        "IN on the last pipe",
        &mut last,
        &e.bulk_in,
        2 * mps,
        4 * mps,
        mps,
        true,
        0,
    )
    .await;
    drop(last);
    // All free again.
    for p in pipes.iter_mut().take(count) {
        *p = Some(unwrap!(
            h.bus.alloc_pipe::<pipe::Bulk, pipe::In>(dev.addr, &e.bulk_in, None),
            "pipe allocation after freeing"
        ));
    }
}

async fn test_bad_address<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    info!("no device at the address");
    let mut p = unwrap!(h.bus.alloc_pipe::<pipe::Control, pipe::InOut>(
        dev.addr + 10,
        &ep_info(0x00, EndpointType::Control, 64, 0),
        None
    ));
    let mut b = [0; 18];
    let start = Instant::now();
    let r = with_timeout(
        Duration::from_secs(1),
        p.control_in(&setup(STD_IN, 6, 0x0100, 0, 18), &mut b),
    )
    .await;
    let el = start.elapsed().as_millis();
    info!("control IN to nobody: {} after {} ms", r, el);
    match r {
        Ok(Err(_)) => {}
        Ok(Ok(n)) => panic!("control IN to nobody returned {} bytes", n),
        Err(_) => panic!("control IN to nobody didn't fail"),
    }
    let mut p = unwrap!(
        h.bus
            .alloc_pipe::<pipe::Bulk, pipe::Out>(dev.addr + 10, &dev.eps.bulk_out, None)
    );
    let r = with_timeout(Duration::from_secs(1), p.request_out(&b, false)).await;
    info!("bulk OUT to nobody: {}", r);
    assert!(matches!(r, Ok(Err(_))), "bulk OUT to nobody didn't fail");
    dev.ping("requests to nobody").await;
}

async fn test_disconnect<'d, C: UsbHostController<'d>>(
    h: &mut Host<'d, C>,
    mut dev: Dev<Ep0<'d, C>>,
) -> Dev<Ep0<'d, C>> {
    let e = dev.eps;
    for off_ms in [200u16, 5] {
        info!("disconnect during transfers, for {} ms", off_ms);
        let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(&mut dev, &e.bulk_in).await;
        let mut p_int = h.pipe::<pipe::Interrupt, pipe::In>(&mut dev, &e.int_in).await;
        let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(&mut dev, &e.bulk_out).await;
        dev.job(&e.bulk_out, Job::new(JobKind::Idle)).await;
        unwrap!(
            dev.vendor_out(REQ_RECONNECT, off_ms, 0, &dev.config.encode()).await,
            "REQ_RECONNECT"
        );
        let old_addr = dev.addr;
        drop(dev);

        let mut b1 = [0; 512];
        let mut b2 = [0; 64];
        let b3 = [0; 512];
        let start = Instant::now();
        // Each transfer must end soon after the disconnection. `None` if it didn't.
        let ended = Duration::from_millis(1500);
        let ((), r_in, r_int, r_out) = embassy_futures::join::join4(
            h.wait_disconnect(Duration::from_secs(1)),
            with_timeout(ended, async {
                let r = p_in.request_in(&mut b1).await;
                (r, start.elapsed().as_millis())
            }),
            with_timeout(ended, async {
                let r = p_int.request_in(&mut b2).await;
                (r, start.elapsed().as_millis())
            }),
            with_timeout(ended, async {
                let mut r = Ok(());
                // Keep sending, the peer takes the first packet.
                while r.is_ok() {
                    r = p_out.request_out(&b3, false).await;
                }
                (r, start.elapsed().as_millis())
            }),
        )
        .await;
        let (r_in, r_int, r_out) = (r_in.ok(), r_int.ok(), r_out.ok());
        info!(
            "after disconnect: bulk IN {}, interrupt IN {}, bulk OUT {}",
            r_in, r_int, r_out
        );
        for (what, r) in [
            ("bulk IN", r_in.map(|r| r.0.map(|_| ()))),
            ("interrupt IN", r_int.map(|r| r.0.map(|_| ()))),
            ("bulk OUT", r_out.map(|r| r.0)),
        ] {
            assert_eq!(r, Some(Err(PipeError::Disconnected)), "{} during disconnect", what);
        }

        dev = h.connect().await;
        // Old pipes stay dead, even if the new device got the same address.
        info!("old pipes: address {}, new one {}", old_addr, dev.addr);
        let r = with_timeout(Duration::from_millis(100), p_in.request_in(&mut b1)).await;
        assert_eq!(
            r,
            Ok(Err(PipeError::Disconnected)),
            "old bulk IN pipe after reconnecting"
        );
        let r = with_timeout(Duration::from_millis(100), p_out.request_out(&b3, false)).await;
        assert_eq!(
            r,
            Ok(Err(PipeError::Disconnected)),
            "old bulk OUT pipe after reconnecting"
        );
        drop((p_in, p_int, p_out));

        let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(&mut dev, &e.bulk_in).await;
        let mut p_out = h.pipe::<pipe::Bulk, pipe::Out>(&mut dev, &e.bulk_out).await;
        dev.transfer_in("IN after reconnect", &mut p_in, &e.bulk_in, 1000, 4096, 512, false, 0)
            .await;
        dev.transfer_out(
            "OUT after reconnect",
            &mut p_out,
            &e.bulk_out,
            1000,
            4096,
            512,
            false,
            0,
        )
        .await;
    }
    dev
}

async fn test_bus_reset<'d, C: UsbHostController<'d>>(
    h: &mut Host<'d, C>,
    mut dev: Dev<Ep0<'d, C>>,
) -> Dev<Ep0<'d, C>> {
    info!("bus reset");
    let e = dev.eps;
    let mps = e.bulk_in.max_packet_size as usize;
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(&mut dev, &e.bulk_in).await;
    // A transfer in progress during the reset.
    let mut b = [0; 512];
    let r = {
        let mut xfer = core::pin::pin!(p_in.request_in(&mut b));
        // Get it going.
        let _ = with_timeout(Duration::from_millis(5), xfer.as_mut()).await;
        h.ctrl.controller_mut().bus_reset().await;
        with_timeout(Duration::from_millis(500), xfer).await
    };
    info!("transfer in progress during reset: {}", r);
    assert!(
        matches!(r, Ok(Err(_))),
        "transfer in progress during bus reset didn't fail"
    );

    // The device is at address 0 now, and its old pipes don't work.
    let r = with_timeout(
        Duration::from_millis(500),
        dev.ep0.control_in(&setup(STD_IN, 6, 0x0100, 0, 18), &mut b[..18]),
    )
    .await;
    info!("control on the old address after reset: {}", r);
    assert!(
        matches!(r, Ok(Err(_))),
        "control on the old address after reset didn't fail"
    );
    let config = dev.config;
    let old = dev.addr;
    drop((dev, p_in));
    h.bus.free_address(old);

    let mut config_desc = [0; 256];
    let (info, config_desc_len) = unwrap!(
        tmo(
            "enumeration after bus reset",
            CONNECT_TIMEOUT,
            h.bus.enumerate(BusRoute::Direct(Speed::Full), &mut config_desc)
        )
        .await
    );
    let ep0 = unwrap!(h.bus.alloc_pipe::<pipe::Control, pipe::InOut>(
        info.device_address,
        &ep_info(0x00, EndpointType::Control, info.device_desc.max_packet_size0 as u16, 0),
        None
    ));
    let mut dev = Dev {
        addr: info.device_address,
        speed: Speed::Full,
        ep0,
        config,
        eps: parse_eps(&config_desc[..config_desc_len]),
        config_desc,
        config_desc_len,
    };
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(&mut dev, &e.bulk_in).await;
    dev.transfer_in(
        "IN after bus reset",
        &mut p_in,
        &e.bulk_in,
        3 * mps,
        4 * mps,
        512,
        true,
        0,
    )
    .await;
    dev
}

async fn test_overflow<'d, C: UsbHostController<'d>>(h: &Host<'d, C>, dev: &mut Dev<Ep0<'d, C>>) {
    let e = dev.eps;
    let mps = e.bulk_in.max_packet_size as usize;
    let mut buf = [0xee; 512];

    // The device sends more than the buffer holds: an error, and nothing written past the
    // buffer.
    info!("overflow: control IN");
    let r = dev
        .ctrl_in(setup(VENDOR_IN, REQ_CTRL_IN, 1, 64, 64), &mut buf[..16])
        .await;
    info!("control IN of 64 bytes into 16: {}", r);
    assert!(buf[16..].iter().all(|&b| b == 0xee), "control IN wrote past the buffer");
    assert!(r.is_err(), "control IN of 64 bytes into 16 didn't fail");
    dev.ping("control IN overflow").await;

    info!("overflow: bulk IN");
    let mut p_in = h.pipe::<pipe::Bulk, pipe::In>(dev, &e.bulk_in).await;
    dev.job(
        &e.bulk_in,
        Job {
            len: mps as u32,
            chunk: mps as u32,
            seed: 1,
            ..Job::new(JobKind::Send)
        },
    )
    .await;
    let r = tmo("bulk IN overflow", XFER_TIMEOUT, p_in.request_in(&mut buf[..mps / 2])).await;
    info!("bulk IN of {} bytes into {}: {}", mps, mps / 2, r);
    assert!(
        buf[mps / 2..].iter().all(|&b| b == 0xee),
        "bulk IN wrote past the buffer"
    );
    assert!(r.is_err(), "bulk IN into a buffer too small didn't fail");
}
