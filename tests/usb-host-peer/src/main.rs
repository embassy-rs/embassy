//! Device side of the USB host HIL tests.
//!
//! A USB device that does what the host firmware under test tells it to (see
//! `tests/usb-host-client`, and its `proto` module for how). It runs forever: flash it on the
//! peer board once, the host test runs on the other board.
#![no_std]
#![no_main]

#[path = "../../usb-host-client/src/proto.rs"]
mod proto;

use core::cell::Cell;

use defmt::{info, warn};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::join::{join, join3};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_nrf::peripherals::USBD;
use embassy_nrf::usb::vbus_detect::{self, HardwareVbusDetect};
use embassy_nrf::usb::{self, Driver};
use embassy_nrf::{Peri, bind_interrupts, pac};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer, block_for};
use embassy_usb::control::{InResponse, OutResponse, Recipient, Request, RequestType};
use embassy_usb::descriptor::{SynchronizationType, UsageType};
use embassy_usb::driver::{Endpoint, EndpointError, EndpointIn, EndpointOut};
use embassy_usb::{Builder, EndpointOptions, Handler};
use panic_probe as _;
use proto::*;

bind_interrupts!(struct Irqs {
    USBD => usb::InterruptHandler<USBD>;
    CLOCK_POWER => vbus_detect::InterruptHandler;
});

/// Creates the HAL's USB driver.
trait DriverFactory {
    type Driver<'a>: embassy_usb::driver::Driver<'a>
    where
        Self: 'a;

    fn create(&mut self) -> Self::Driver<'_>;
}

struct NrfFactory {
    usbd: Peri<'static, USBD>,
}

impl DriverFactory for NrfFactory {
    type Driver<'a> = Driver<'a, HardwareVbusDetect>;

    fn create(&mut self) -> Self::Driver<'_> {
        Driver::new(self.usbd.reborrow(), Irqs, HardwareVbusDetect::new(Irqs))
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_nrf::init(Default::default());
    info!("usb-host-peer");

    // USB needs the crystal oscillator.
    pac::CLOCK.tasks_hfclkstart().write_value(1);
    while pac::CLOCK.events_hfclkstarted().read() != 1 {}

    run(&mut NrfFactory { usbd: p.USBD }).await
}

// ===== State

/// One endpoint's job.
struct Slot {
    job: Signal<NoopRawMutex, Job>,
    status: Cell<JobStatus>,
}

impl Slot {
    const fn new() -> Self {
        Self {
            job: Signal::new(),
            status: Cell::new(JobStatus::new()),
        }
    }

    /// Updates the status of job `id`, unless another job replaced it.
    fn update(&self, id: u8, f: impl FnOnce(&mut JobStatus)) {
        let mut st = self.status.get();
        if st.jobs == id {
            f(&mut st);
            self.status.set(st);
        }
    }

    fn start(&self, job: Job) {
        let mut st = JobStatus::new();
        st.jobs = self.status.get().jobs.wrapping_add(1);
        st.state = JobState::Running;
        self.status.set(st);
        self.job.signal(job);
    }
}

/// Index of each endpoint in [`State::slots`].
const BULK_IN: usize = 0;
const BULK_OUT: usize = 1;
const INT_IN: usize = 2;
const INT_OUT: usize = 3;
const ISO_IN: usize = 4;
const ISO_OUT: usize = 5;

/// State shared by the endpoint tasks and the [`Handler`], for one connection.
struct State {
    config: PeerConfig,
    reconnect: Signal<NoopRawMutex, (PeerConfig, u16)>,
    ctrl_delay: Cell<u16>,
    ctrl_log: Cell<CtrlLog>,
    addrs: Cell<[u8; 6]>,
    slots: [Slot; 6],
}

impl State {
    fn new(config: PeerConfig) -> Self {
        Self {
            config,
            reconnect: Signal::new(),
            ctrl_delay: Cell::new(0),
            ctrl_log: Cell::new(CtrlLog::default()),
            addrs: Cell::new([0xff; 6]),
            slots: [const { Slot::new() }; 6],
        }
    }

    fn slot(&self, addr: u16) -> Option<&Slot> {
        let i = self.addrs.get().iter().position(|&a| a as u16 == addr)?;
        Some(&self.slots[i])
    }

    /// Takes the time the host asked for, holding up the control request being handled.
    fn delay(&self) {
        let ms = self.ctrl_delay.replace(0);
        if ms > 0 {
            block_for(Duration::from_millis(ms.into()));
        }
    }
}

fn valid(c: &PeerConfig) -> bool {
    matches!(c.mps0, 8 | 16 | 32 | 64)
        && matches!(c.bulk_mps, 8 | 16 | 32 | 64)
        && (1..=64).contains(&c.int_mps)
        && c.int_interval_ms >= 1
        && (5..=512).contains(&c.iso_mps)
        && matches!(c.iso_interval_ms, 1 | 2 | 4 | 8 | 16 | 32)
}

struct PeerHandler<'a> {
    s: &'a State,
}

impl Handler for PeerHandler<'_> {
    fn control_out(&mut self, req: Request, data: &[u8]) -> Option<OutResponse> {
        if (req.request_type, req.recipient) != (RequestType::Vendor, Recipient::Device) {
            return None;
        }
        let s = self.s;
        Some(match req.request {
            REQ_CTRL_OUT => {
                s.delay();
                let mut log = s.ctrl_log.get();
                log.count += 1;
                log.len = data.len() as u32;
                log.ok = data.len() == req.length as usize && check_pattern(req.value.into(), 0, data).is_ok();
                s.ctrl_log.set(log);
                OutResponse::Accepted
            }
            REQ_CTRL_STALL => {
                s.delay();
                OutResponse::Rejected
            }
            REQ_CTRL_DELAY => {
                s.ctrl_delay.set(req.value);
                OutResponse::Accepted
            }
            REQ_RECONNECT => match PeerConfig::decode(data) {
                Some(c) if valid(&c) => {
                    s.reconnect.signal((c, req.value));
                    OutResponse::Accepted
                }
                _ => OutResponse::Rejected,
            },
            REQ_JOB => match (s.slot(req.index), Job::decode(data)) {
                (Some(slot), Some(job)) => {
                    slot.start(job);
                    OutResponse::Accepted
                }
                _ => OutResponse::Rejected,
            },
            _ => return None,
        })
    }

    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        if (req.request_type, req.recipient) != (RequestType::Vendor, Recipient::Device) {
            return None;
        }
        let s = self.s;
        Some(match req.request {
            REQ_INFO => {
                buf[..INFO_LEN].fill(0);
                buf[0] = VERSION;
                buf[1..1 + CONFIG_LEN].copy_from_slice(&s.config.encode());
                InResponse::Accepted(&buf[..INFO_LEN])
            }
            REQ_CTRL_IN => {
                s.delay();
                let len = req.index as usize;
                if len > buf.len() {
                    return Some(InResponse::Rejected);
                }
                pattern(req.value.into(), 0, &mut buf[..len]);
                InResponse::Accepted(&buf[..len])
            }
            REQ_CTRL_STALL => {
                s.delay();
                InResponse::Rejected
            }
            REQ_CTRL_LOG => {
                buf[..CTRL_LOG_LEN].copy_from_slice(&s.ctrl_log.get().encode());
                InResponse::Accepted(&buf[..CTRL_LOG_LEN])
            }
            REQ_STATUS => match s.slot(req.index) {
                Some(slot) => {
                    buf[..STATUS_LEN].copy_from_slice(&slot.status.get().encode());
                    InResponse::Accepted(&buf[..STATUS_LEN])
                }
                None => InResponse::Rejected,
            },
            _ => return None,
        })
    }
}

// ===== Connections

struct Storage<'a> {
    state: State,
    handler: Option<PeerHandler<'a>>,
    config_descriptor: [u8; 256],
    bos_descriptor: [u8; 64],
    control_buf: [u8; CONTROL_BUF_LEN],
    bufs: [[u8; PEER_BUF_LEN]; 6],
}

struct Eps<'a, D: embassy_usb::driver::Driver<'a>> {
    bulk_in: D::EndpointIn,
    bulk_out: D::EndpointOut,
    int_in: D::EndpointIn,
    int_out: D::EndpointOut,
    iso_in: D::EndpointIn,
    iso_out: D::EndpointOut,
}

async fn run<F: DriverFactory>(factory: &mut F) -> ! {
    let mut config = PeerConfig::DEFAULT;
    loop {
        info!("connecting with {}", config);
        let mut storage = Storage {
            state: State::new(config),
            handler: None,
            config_descriptor: [0; 256],
            bos_descriptor: [0; 64],
            control_buf: [0; CONTROL_BUF_LEN],
            bufs: [[0; PEER_BUF_LEN]; 6],
        };
        let (new_config, off_ms) = connection(factory.create(), &mut storage).await;
        info!("reconnecting in {} ms", off_ms);
        Timer::after_millis(off_ms.into()).await;
        config = new_config;
    }
}

/// Runs the device until the host asks it to reconnect, and returns what with.
async fn connection<'a, D: embassy_usb::driver::Driver<'a>>(
    driver: D,
    storage: &'a mut Storage<'a>,
) -> (PeerConfig, u16) {
    let Storage {
        state,
        handler,
        config_descriptor,
        bos_descriptor,
        control_buf,
        bufs,
    } = storage;
    let state: &'a State = state;
    let c = state.config;

    let mut config = embassy_usb::Config::new(VID, PID);
    config.manufacturer = Some("Embassy");
    config.product = Some("embassy-usb host test peer");
    config.serial_number = Some("usb-host-peer");
    config.max_packet_size_0 = c.mps0;

    let mut builder = Builder::new(driver, config, config_descriptor, bos_descriptor, &mut [], control_buf);
    builder.handler(handler.insert(PeerHandler { s: state }));
    let options = EndpointOptions::new();
    let mut bulk_options = options;
    bulk_options.max_packet_size = Some(c.bulk_mps.into());

    let mut func = builder.function(0xff, 0, 0);
    let mut iface = func.interface();
    let mut alt = iface.alt_setting(0xff, 0, 0, None);
    let bulk_in = alt.endpoint_bulk_in(None, bulk_options);
    let bulk_out = alt.endpoint_bulk_out(None, bulk_options);
    let int_in = alt.endpoint_interrupt_in(None, c.int_mps.into(), c.int_interval_ms);
    let int_out = alt.endpoint_interrupt_out(None, c.int_mps.into(), c.int_interval_ms);
    drop(func);

    let mut func = builder.function(0xff, 0, 0);
    let mut iface = func.interface();
    iface.alt_setting(0xff, 0, 0, None);
    let mut alt = iface.alt_setting(0xff, 0, 0, None);
    let iso_in = alt.endpoint_isochronous_in(
        None,
        c.iso_mps,
        c.iso_interval_ms,
        SynchronizationType::Asynchronous,
        UsageType::DataEndpoint,
        &[],
        options,
    );
    let iso_out = alt.endpoint_isochronous_out(
        None,
        c.iso_mps,
        c.iso_interval_ms,
        SynchronizationType::Asynchronous,
        UsageType::DataEndpoint,
        &[],
        options,
    );
    drop(func);
    let mut device = builder.build();

    let mut eps: Eps<'a, D> = Eps {
        bulk_in,
        bulk_out,
        int_in,
        int_out,
        iso_in,
        iso_out,
    };
    let mut addrs = [0; 6];
    addrs[BULK_IN] = eps.bulk_in.info().addr.into();
    addrs[BULK_OUT] = eps.bulk_out.info().addr.into();
    addrs[INT_IN] = eps.int_in.info().addr.into();
    addrs[INT_OUT] = eps.int_out.info().addr.into();
    addrs[ISO_IN] = eps.iso_in.info().addr.into();
    addrs[ISO_OUT] = eps.iso_out.info().addr.into();
    state.addrs.set(addrs);

    let r = {
        let [b0, b1, b2, b3, b4, b5] = bufs;
        let s = &state.slots;
        let tasks = join(
            join3(
                in_task(&mut eps.bulk_in, &s[BULK_IN], b0),
                in_task(&mut eps.int_in, &s[INT_IN], b1),
                in_task(&mut eps.iso_in, &s[ISO_IN], b2),
            ),
            join3(
                out_task(&mut eps.bulk_out, &s[BULK_OUT], b3),
                out_task(&mut eps.int_out, &s[INT_OUT], b4),
                out_task(&mut eps.iso_out, &s[ISO_OUT], b5),
            ),
        );
        let reconnect = async {
            let r = state.reconnect.wait().await;
            // Let the request's status stage finish.
            Timer::after_millis(10).await;
            r
        };
        match select3(device.run(), tasks, reconnect).await {
            Either3::Third(r) => r,
            _ => unreachable!(),
        }
    };
    device.disable().await;
    r
}

// ===== Jobs

type JobResult = Result<(), (JobError, u32)>;

fn ep_err(pos: usize) -> impl FnOnce(EndpointError) -> (JobError, u32) {
    move |e| {
        let e = match e {
            EndpointError::BufferOverflow => JobError::BufferOverflow,
            EndpointError::Disabled => JobError::Disabled,
            _ => JobError::Invalid,
        };
        (e, pos as u32)
    }
}

fn log_len(st: &mut JobStatus, len: usize) {
    if let Some(l) = st.lens.get_mut(st.transfers as usize) {
        *l = len as u16;
    }
    st.transfers += 1;
}

async fn in_task(ep: &mut impl EndpointIn, slot: &Slot, buf: &mut [u8]) -> ! {
    let mut job = slot.job.wait().await;
    loop {
        let id = slot.status.get().jobs;
        match select(run_in(ep, job, slot, id, buf), slot.job.wait()).await {
            Either::First(r) => {
                finish(slot, id, r);
                job = slot.job.wait().await;
            }
            Either::Second(j) => job = j,
        }
    }
}

async fn out_task(ep: &mut impl EndpointOut, slot: &Slot, buf: &mut [u8]) -> ! {
    let mut job = slot.job.wait().await;
    loop {
        let id = slot.status.get().jobs;
        match select(run_out(ep, job, slot, id, buf), slot.job.wait()).await {
            Either::First(r) => {
                finish(slot, id, r);
                job = slot.job.wait().await;
            }
            Either::Second(j) => job = j,
        }
    }
}

fn finish(slot: &Slot, id: u8, r: JobResult) {
    slot.update(id, |st| match r {
        Ok(()) => st.state = JobState::Done,
        Err((e, pos)) => {
            st.state = JobState::Failed;
            st.error = e;
            st.pos = pos;
        }
    });
    if let Err((e, pos)) = r {
        warn!("job failed: {} at {}: {}", e, pos, slot.status.get());
    }
}

async fn run_in(ep: &mut impl EndpointIn, job: Job, slot: &Slot, id: u8, buf: &mut [u8]) -> JobResult {
    if job.delay_ms > 0 {
        Timer::after_millis(job.delay_ms.into()).await;
    }
    let chunk = (job.chunk as usize).clamp(1, buf.len());
    let len = job.len as usize;
    match job.kind {
        JobKind::Idle => {}
        JobKind::Stall => ep.set_stalled(true).await,
        JobKind::Send => {
            if len == 0 {
                ep.write_transfer(&[], true).await.map_err(ep_err(0))?;
                slot.update(id, |st| log_len(st, 0));
            }
            let mut sent = 0;
            while sent < len {
                let n = chunk.min(len - sent);
                pattern(job.seed, sent, &mut buf[..n]);
                let zlp = job.flags & FLAG_ZLP != 0 && sent + n == len;
                ep.write_transfer(&buf[..n], zlp).await.map_err(ep_err(sent))?;
                sent += n;
                slot.update(id, |st| {
                    st.bytes = sent as u32;
                    log_len(st, n);
                });
                if job.gap_ms > 0 && sent < len {
                    Timer::after_millis(job.gap_ms.into()).await;
                }
            }
            if job.flags & FLAG_STALL_AFTER != 0 {
                // The write may return before the host collected the data: give it time.
                Timer::after_millis(job.gap_ms.into()).await;
                ep.set_stalled(true).await;
            }
        }
        JobKind::IsoSend => {
            let mps = ep.info().max_packet_size as usize;
            let mut seq = 0u32;
            while len == 0 || (seq as usize) < len {
                ep.wait_enabled().await;
                let l = iso_packet_len(seq, mps);
                iso_packet(job.seed, seq, &mut buf[..l]);
                match ep.write_transfer(&buf[..l], false).await {
                    Ok(()) => {
                        seq += 1;
                        slot.update(id, |st| {
                            st.bytes = seq;
                            st.transfers += 1;
                        });
                    }
                    Err(EndpointError::Disabled) => {}
                    Err(e) => return Err(ep_err(seq as usize)(e)),
                }
            }
        }
        _ => return Err((JobError::Invalid, 0)),
    }
    Ok(())
}

async fn run_out(ep: &mut impl EndpointOut, job: Job, slot: &Slot, id: u8, buf: &mut [u8]) -> JobResult {
    if job.delay_ms > 0 {
        Timer::after_millis(job.delay_ms.into()).await;
    }
    let chunk = (job.chunk as usize).clamp(1, buf.len());
    let len = job.len as usize;
    let mps = ep.info().max_packet_size as usize;
    match job.kind {
        JobKind::Idle => {}
        JobKind::Stall => ep.set_stalled(true).await,
        JobKind::Recv => {
            let mut prefix_open = job.flags & FLAG_PREFIX != 0;
            let mut prefix = 0;
            let mut got = 0;
            let mut last_full = true;
            // The reads are never larger than the data left, rounded up to a packet, unless
            // the transfer is known to end with a short packet, or the read would wait for
            // more.
            let ends_short = job.flags & FLAG_ZLP != 0 || len % mps != 0;
            while got < len {
                let n = if ends_short {
                    chunk
                } else {
                    chunk.min((len - got).next_multiple_of(mps))
                };
                let r = ep.read_transfer(&mut buf[..n]).await.map_err(ep_err(got))?;
                slot.update(id, |st| log_len(st, r));
                if prefix_open {
                    if r > 0
                        && check_pattern(job.seed2, job.seed2_offset as usize + prefix, &buf[..r]).is_ok()
                        && check_pattern(job.seed, got, &buf[..r]).is_err()
                    {
                        prefix += r;
                        slot.update(id, |st| st.prefix = prefix as u32);
                        continue;
                    }
                    prefix_open = false;
                }
                if r == 0 || got + r > len {
                    return Err((JobError::Length, (got + r) as u32));
                }
                check_pattern(job.seed, got, &buf[..r]).map_err(|p| (JobError::Mismatch, p as u32))?;
                got += r;
                last_full = r == n;
                slot.update(id, |st| st.bytes = got as u32);
                if job.gap_ms > 0 && got < len {
                    Timer::after_millis(job.gap_ms.into()).await;
                }
            }
            // A transfer that is a multiple of the max packet size ends with a ZLP. If the last
            // read ended early, that was it.
            if job.flags & FLAG_ZLP != 0 && len % mps == 0 && last_full {
                let r = ep
                    .read_transfer(&mut buf[..chunk.max(mps)])
                    .await
                    .map_err(ep_err(got))?;
                slot.update(id, |st| log_len(st, r));
                if r != 0 {
                    return Err((JobError::Length, (got + r) as u32));
                }
            }
            if job.flags & FLAG_STALL_AFTER != 0 {
                ep.set_stalled(true).await;
            }
        }
        JobKind::IsoRecv => {
            ep.wait_enabled().await;
            let mut last: Option<u32> = None;
            loop {
                let r = match ep.read_transfer(&mut buf[..chunk]).await {
                    Ok(r) => r,
                    Err(EndpointError::BufferOverflow) => {
                        slot.update(id, |st| st.iso_bad += 1);
                        continue;
                    }
                    Err(e) => return Err(ep_err(0)(e)),
                };
                if r == 0 {
                    continue;
                }
                match check_iso_packet(job.seed, &buf[..r]) {
                    Some(seq) if r == iso_packet_len(seq, mps) && last.is_none_or(|l| seq > l) => {
                        let missing = seq - last.map_or(seq, |l| l + 1);
                        last = Some(seq);
                        slot.update(id, |st| {
                            st.iso_missing += missing;
                            if st.iso_first == u32::MAX {
                                st.iso_first = seq;
                            }
                            st.bytes += 1;
                            log_len(st, r);
                        });
                    }
                    _ => slot.update(id, |st| {
                        st.iso_bad += 1;
                        log_len(st, r);
                    }),
                }
                if len != 0 && last == Some(job.len - 1) {
                    break;
                }
            }
        }
        _ => return Err((JobError::Invalid, 0)),
    }
    Ok(())
}
