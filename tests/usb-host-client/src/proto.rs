//! Protocol between the USB host test firmware and the device peer, `usb-host-peer`.
//!
//! Shared by both sides: `usb-host-peer` includes this file with `#[path]`, so it must not
//! depend on anything but `core` and `defmt`.
//!
//! The host firmware is in control. It tells the peer what to do with vendor requests on the
//! control endpoint: answer control requests in some way, or run a [`Job`] on one of its
//! endpoints (send or receive data, stall), and reads back how the job went with
//! [`REQ_STATUS`]. The host checks both its own side and the peer's, so all pass/fail decisions
//! are made in the host firmware.

#![allow(dead_code)]

/// Vendor ID of the peer.
pub const VID: u16 = 0xc0de;
/// Product ID of the peer.
pub const PID: u16 = 0x7e58;

/// Protocol version, in [`REQ_INFO`]. Bumped on any incompatible change.
pub const VERSION: u8 = 1;

/// Vendor request (device recipient, IN): [`INFO_LEN`] bytes, [`VERSION`] then the encoded
/// [`PeerConfig`] the peer runs with.
pub const REQ_INFO: u8 = 0x01;
/// Vendor request (device recipient, OUT): data is [`pattern`] with seed `wValue`. The peer
/// records it, see [`REQ_CTRL_LOG`].
pub const REQ_CTRL_OUT: u8 = 0x10;
/// Vendor request (device recipient, IN): the peer answers with `wIndex` bytes of [`pattern`]
/// with seed `wValue`, truncated to `wLength`.
pub const REQ_CTRL_IN: u8 = 0x11;
/// Vendor request (device recipient, IN or OUT): the peer rejects it with a STALL.
pub const REQ_CTRL_STALL: u8 = 0x12;
/// Vendor request (device recipient, OUT, no data): the peer takes `wValue` ms to handle the
/// next [`REQ_CTRL_IN`], [`REQ_CTRL_OUT`] or [`REQ_CTRL_STALL`], so the data stage of an IN
/// request, or the status stage of an OUT request, is NAKed for that long.
pub const REQ_CTRL_DELAY: u8 = 0x13;
/// Vendor request (device recipient, IN): [`CtrlLog`] of the [`REQ_CTRL_OUT`]s, [`CTRL_LOG_LEN`]
/// bytes.
pub const REQ_CTRL_LOG: u8 = 0x14;
/// Vendor request (device recipient, OUT): data is an encoded [`PeerConfig`]. After the status
/// stage, the peer disconnects, stays disconnected for `wValue` ms, and connects again with
/// that configuration.
pub const REQ_RECONNECT: u8 = 0x15;
/// Vendor request (device recipient, OUT): data is an encoded [`Job`] for the endpoint with
/// address `wIndex`. It replaces the job running there, if any.
pub const REQ_JOB: u8 = 0x20;
/// Vendor request (device recipient, IN): the [`JobStatus`] of the endpoint with address
/// `wIndex`, [`STATUS_LEN`] bytes.
pub const REQ_STATUS: u8 = 0x21;

pub const INFO_LEN: usize = 16;
pub const CONFIG_LEN: usize = 8;
pub const JOB_LEN: usize = 28;
pub const STATUS_LEN: usize = 48;
pub const CTRL_LOG_LEN: usize = 12;

/// Size of the peer's control buffer, and the largest control transfer it handles.
pub const CONTROL_BUF_LEN: usize = 1024;
/// Largest `chunk` of a [`Job`].
pub const PEER_BUF_LEN: usize = 1024;

/// How the peer enumerates.
///
/// Interface 0 has a bulk and an interrupt endpoint in each direction. Interface 1 has no
/// endpoints in alternate setting 0, and an isochronous endpoint in each direction in alternate
/// setting 1.
#[derive(Clone, Copy, PartialEq, Eq, Debug, defmt::Format)]
pub struct PeerConfig {
    /// Max packet size of the control endpoint.
    pub mps0: u8,
    /// Max packet size of the bulk endpoints.
    pub bulk_mps: u8,
    /// Max packet size of the interrupt endpoints.
    pub int_mps: u8,
    /// Service interval of the interrupt endpoints, in ms.
    pub int_interval_ms: u8,
    /// Max packet size of the isochronous endpoints.
    pub iso_mps: u16,
    /// Service interval of the isochronous endpoints, in ms: 1, 2, 4, ..., 32.
    pub iso_interval_ms: u8,
}

impl PeerConfig {
    pub const DEFAULT: Self = Self {
        mps0: 64,
        bulk_mps: 64,
        int_mps: 64,
        int_interval_ms: 1,
        iso_mps: 192,
        iso_interval_ms: 1,
    };

    pub fn encode(&self) -> [u8; CONFIG_LEN] {
        let mut b = [0; CONFIG_LEN];
        b[0] = self.mps0;
        b[1] = self.bulk_mps;
        b[2] = self.int_mps;
        b[3] = self.int_interval_ms;
        b[4..6].copy_from_slice(&self.iso_mps.to_le_bytes());
        b[6] = self.iso_interval_ms;
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < CONFIG_LEN {
            return None;
        }
        Some(Self {
            mps0: b[0],
            bulk_mps: b[1],
            int_mps: b[2],
            int_interval_ms: b[3],
            iso_mps: u16::from_le_bytes([b[4], b[5]]),
            iso_interval_ms: b[6],
        })
    }
}

/// What a [`Job`] does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, defmt::Format)]
#[repr(u8)]
pub enum JobKind {
    /// Nothing. Ends the job in progress.
    Idle = 0,
    /// IN endpoint: write `len` bytes of [`pattern`] `seed`, `chunk` bytes per write. With
    /// `len` 0, a single zero-length write.
    Send = 1,
    /// OUT endpoint: read `len` bytes, into a buffer of `chunk` bytes per read, and check they
    /// are [`pattern`] `seed`. Without [`FLAG_ZLP`], a read is never larger than the data left,
    /// rounded up to a packet, unless the data ends with a short packet.
    Recv = 2,
    /// Stall the endpoint.
    Stall = 3,
    /// Isochronous IN endpoint: write [`iso_packet`]s with sequence numbers 0.., of
    /// [`iso_packet_len`] bytes, one per write, `len` of them, or forever if `len` is 0.
    IsoSend = 4,
    /// Isochronous OUT endpoint: read [`iso_packet`]s, one per read into a `chunk` bytes buffer,
    /// until the one with sequence number `len - 1`.
    IsoRecv = 5,
}

impl JobKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Idle,
            1 => Self::Send,
            2 => Self::Recv,
            3 => Self::Stall,
            4 => Self::IsoSend,
            5 => Self::IsoRecv,
            _ => return None,
        })
    }
}

/// [`Job`] flag. [`JobKind::Send`]: the last write ends with a zero-length packet if it's a
/// multiple of the max packet size. [`JobKind::Recv`]: after the data, a read must return a
/// zero-length packet.
pub const FLAG_ZLP: u8 = 1 << 0;
/// [`Job`] flag, [`JobKind::Recv`]: the data may start with whole packets of pattern `seed2`,
/// from stream position `seed2_offset` on (the rest of a transfer the host gave up on, or that
/// was stalled), which are counted in [`JobStatus::prefix`].
pub const FLAG_PREFIX: u8 = 1 << 1;
/// [`Job`] flag, [`JobKind::Send`] and [`JobKind::Recv`]: stall the endpoint after the data.
/// [`JobKind::Send`] waits `gap_ms` first, so the host gets the data before the stall.
pub const FLAG_STALL_AFTER: u8 = 1 << 2;

/// Something for the peer to do on one of its endpoints.
#[derive(Clone, Copy, PartialEq, Eq, Debug, defmt::Format)]
pub struct Job {
    pub kind: JobKind,
    pub flags: u8,
    /// How long to wait before starting, in ms.
    pub delay_ms: u16,
    /// How long to wait between reads or writes, in ms.
    pub gap_ms: u16,
    pub len: u32,
    pub chunk: u32,
    pub seed: u32,
    pub seed2: u32,
    pub seed2_offset: u32,
}

impl Job {
    pub const fn new(kind: JobKind) -> Self {
        Self {
            kind,
            flags: 0,
            delay_ms: 0,
            gap_ms: 0,
            len: 0,
            chunk: 0,
            seed: 0,
            seed2: 0,
            seed2_offset: 0,
        }
    }

    pub fn encode(&self) -> [u8; JOB_LEN] {
        let mut b = [0; JOB_LEN];
        b[0] = self.kind as u8;
        b[1] = self.flags;
        b[2..4].copy_from_slice(&self.delay_ms.to_le_bytes());
        b[4..6].copy_from_slice(&self.gap_ms.to_le_bytes());
        b[8..12].copy_from_slice(&self.len.to_le_bytes());
        b[12..16].copy_from_slice(&self.chunk.to_le_bytes());
        b[16..20].copy_from_slice(&self.seed.to_le_bytes());
        b[20..24].copy_from_slice(&self.seed2.to_le_bytes());
        b[24..28].copy_from_slice(&self.seed2_offset.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < JOB_LEN {
            return None;
        }
        Some(Self {
            kind: JobKind::from_u8(b[0])?,
            flags: b[1],
            delay_ms: u16::from_le_bytes([b[2], b[3]]),
            gap_ms: u16::from_le_bytes([b[4], b[5]]),
            len: u32_at(b, 8),
            chunk: u32_at(b, 12),
            seed: u32_at(b, 16),
            seed2: u32_at(b, 20),
            seed2_offset: u32_at(b, 24),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, defmt::Format)]
#[repr(u8)]
pub enum JobState {
    /// No job since the peer connected.
    Idle = 0,
    Running = 1,
    Done = 2,
    Failed = 3,
    /// Replaced by another job before it was done.
    Canceled = 4,
}

impl JobState {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Idle,
            1 => Self::Running,
            2 => Self::Done,
            4 => Self::Canceled,
            _ => Self::Failed,
        }
    }
}

/// Why a job failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, defmt::Format)]
#[repr(u8)]
pub enum JobError {
    None = 0,
    /// Wrong data at stream position [`JobStatus::pos`].
    Mismatch = 1,
    /// A read returned more data than expected, or a zero-length packet where data was
    /// expected, or data where a zero-length packet was expected. [`JobStatus::pos`] is the
    /// stream position.
    Length = 2,
    BufferOverflow = 3,
    Disabled = 4,
    /// The job doesn't make sense, like sending on an OUT endpoint.
    Invalid = 5,
}

impl JobError {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::None,
            1 => Self::Mismatch,
            2 => Self::Length,
            3 => Self::BufferOverflow,
            4 => Self::Disabled,
            _ => Self::Invalid,
        }
    }
}

/// Number of transfer lengths in [`JobStatus::lens`].
pub const LOG_LENS: usize = 8;

/// How the job of an endpoint went, or is going.
#[derive(Clone, Copy, PartialEq, Eq, Debug, defmt::Format)]
pub struct JobStatus {
    /// Number of jobs started on this endpoint since the peer connected.
    pub jobs: u8,
    pub state: JobState,
    pub error: JobError,
    /// Bytes sent or received, without the prefix. Isochronous: packets.
    pub bytes: u32,
    /// Completed reads or writes.
    pub transfers: u32,
    /// [`JobKind::Recv`] with [`FLAG_PREFIX`]: bytes of the prefix.
    pub prefix: u32,
    /// Stream position of the error.
    pub pos: u32,
    /// Lengths returned by the first [`LOG_LENS`] reads.
    pub lens: [u16; LOG_LENS],
    /// [`JobKind::IsoRecv`]: packets missing between the first and the last one received.
    pub iso_missing: u32,
    /// [`JobKind::IsoRecv`]: invalid packets: bad data, wrong length or out of order.
    pub iso_bad: u32,
    /// [`JobKind::IsoRecv`]: sequence number of the first packet received, `u32::MAX` if none.
    pub iso_first: u32,
}

impl JobStatus {
    pub const fn new() -> Self {
        Self {
            jobs: 0,
            state: JobState::Idle,
            error: JobError::None,
            bytes: 0,
            transfers: 0,
            prefix: 0,
            pos: 0,
            lens: [0; LOG_LENS],
            iso_missing: 0,
            iso_bad: 0,
            iso_first: u32::MAX,
        }
    }

    pub fn encode(&self) -> [u8; STATUS_LEN] {
        let mut b = [0; STATUS_LEN];
        b[0] = self.jobs;
        b[1] = self.state as u8;
        b[2] = self.error as u8;
        b[4..8].copy_from_slice(&self.bytes.to_le_bytes());
        b[8..12].copy_from_slice(&self.transfers.to_le_bytes());
        b[12..16].copy_from_slice(&self.prefix.to_le_bytes());
        b[16..20].copy_from_slice(&self.pos.to_le_bytes());
        for (i, l) in self.lens.iter().enumerate() {
            b[20 + 2 * i..22 + 2 * i].copy_from_slice(&l.to_le_bytes());
        }
        b[36..40].copy_from_slice(&self.iso_missing.to_le_bytes());
        b[40..44].copy_from_slice(&self.iso_bad.to_le_bytes());
        b[44..48].copy_from_slice(&self.iso_first.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < STATUS_LEN {
            return None;
        }
        let mut lens = [0; LOG_LENS];
        for (i, l) in lens.iter_mut().enumerate() {
            *l = u16::from_le_bytes([b[20 + 2 * i], b[21 + 2 * i]]);
        }
        Some(Self {
            jobs: b[0],
            state: JobState::from_u8(b[1]),
            error: JobError::from_u8(b[2]),
            bytes: u32_at(b, 4),
            transfers: u32_at(b, 8),
            prefix: u32_at(b, 12),
            pos: u32_at(b, 16),
            lens,
            iso_missing: u32_at(b, 36),
            iso_bad: u32_at(b, 40),
            iso_first: u32_at(b, 44),
        })
    }
}

/// What the peer got from [`REQ_CTRL_OUT`]s.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, defmt::Format)]
pub struct CtrlLog {
    /// Number of requests.
    pub count: u32,
    /// Data length of the last one.
    pub len: u32,
    /// Whether the data of the last one was the pattern, with the length of `wLength`.
    pub ok: bool,
}

impl CtrlLog {
    pub fn encode(&self) -> [u8; CTRL_LOG_LEN] {
        let mut b = [0; CTRL_LOG_LEN];
        b[0..4].copy_from_slice(&self.count.to_le_bytes());
        b[4..8].copy_from_slice(&self.len.to_le_bytes());
        b[8] = self.ok as u8;
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < CTRL_LOG_LEN {
            return None;
        }
        Some(Self {
            count: u32_at(b, 0),
            len: u32_at(b, 4),
            ok: b[8] != 0,
        })
    }
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Word `idx` of the test pattern with `seed`.
fn pattern_word(seed: u32, idx: u32) -> u32 {
    // murmur3 finalizer
    let mut x = seed ^ idx.wrapping_mul(0x9e37_79b9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    x = x.wrapping_mul(0xc2b2_ae35);
    x ^= x >> 16;
    x
}

/// Fills `buf` with the test pattern with `seed`, starting at byte `offset` of the stream.
///
/// Every byte depends on its position, so lost, repeated or reordered packets are detected.
pub fn pattern(seed: u32, offset: usize, buf: &mut [u8]) {
    for (i, b) in buf.iter_mut().enumerate() {
        let pos = offset + i;
        *b = pattern_word(seed, (pos / 4) as u32).to_le_bytes()[pos % 4];
    }
}

/// Checks that `buf` is the test pattern with `seed` starting at byte `offset` of the stream.
/// Returns the stream position of the first wrong byte.
pub fn check_pattern(seed: u32, offset: usize, buf: &[u8]) -> Result<(), usize> {
    for (i, b) in buf.iter().enumerate() {
        let pos = offset + i;
        if *b != pattern_word(seed, (pos / 4) as u32).to_le_bytes()[pos % 4] {
            return Err(pos);
        }
    }
    Ok(())
}

/// Length of isochronous packet `seq` on an endpoint with a max packet size of `max`, which must
/// be more than 4.
///
/// Half of the packets are max-size, and they come in pairs, so merged packets are caught. The
/// others are shorter, down to 4 bytes.
pub fn iso_packet_len(seq: u32, max: usize) -> usize {
    match seq % 4 {
        0 | 1 => max,
        2 => max - 1,
        _ => 4 + (seq as usize / 4) % (max - 4),
    }
}

/// Fills `buf` with isochronous packet `seq`: the sequence number, then the pattern.
pub fn iso_packet(seed: u32, seq: u32, buf: &mut [u8]) {
    buf[..4].copy_from_slice(&seq.to_le_bytes());
    pattern(seed ^ seq, 4, &mut buf[4..]);
}

/// Checks that `buf` is an isochronous packet made by [`iso_packet`], and returns its sequence
/// number.
pub fn check_iso_packet(seed: u32, buf: &[u8]) -> Option<u32> {
    if buf.len() < 4 {
        return None;
    }
    let seq = u32_at(buf, 0);
    check_pattern(seed ^ seq, 4, &buf[4..]).ok()?;
    Some(seq)
}
