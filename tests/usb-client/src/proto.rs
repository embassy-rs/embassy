//! Protocol between the test firmware and `usb-server`.
//!
//! Shared by both sides: `usb-server` includes this file with `#[path]`, so it must not depend on
//! anything but `core`.
//!
//! The firmware is in control. It puts one operation at a time up for the server, which polls it
//! with the [`REQ_GET_OP`] vendor request, performs it as the USB host, and reports how it went
//! with [`REQ_PUT_RESULT`]. The firmware checks both its own side and the result, so all pass/fail
//! decisions are made in the firmware. When an operation fails, the server follows the result with
//! a message saying why, which the firmware logs.

#![allow(dead_code)]

/// Vendor ID of the test device.
pub const VID: u16 = 0xc0de;
/// Product ID of the test device.
pub const PID: u16 = 0x7e57;

/// Protocol version, the first byte of every operation. Bumped on any incompatible change.
pub const VERSION: u8 = 2;

/// Vendor request (device recipient, IN): get the pending operation, [`OP_LEN`] bytes.
pub const REQ_GET_OP: u8 = 0x01;
/// Vendor request (device recipient, OUT): the result of an operation, [`RESULT_LEN`] bytes.
pub const REQ_PUT_RESULT: u8 = 0x02;
/// Vendor request (device recipient, OUT): data is [`pattern`] with seed `wValue`.
pub const REQ_CTRL_OUT: u8 = 0x10;
/// Vendor request (device recipient, IN): the device answers with `wIndex` bytes of [`pattern`]
/// with seed `wValue`, truncated to `wLength`.
pub const REQ_CTRL_IN: u8 = 0x11;
/// Vendor request (device recipient, IN or OUT): the device rejects it with a STALL.
pub const REQ_CTRL_STALL: u8 = 0x12;

/// Encoded size of an [`Op`].
pub const OP_LEN: usize = 32;
/// Encoded size of an [`OpResult`].
pub const RESULT_LEN: usize = 16;
/// Most bytes of the UTF-8 message that can follow an encoded [`OpResult`], explaining a failure.
pub const MAX_MSG_LEN: usize = 112;

/// `Op::arg` flag of [`OpKind::Out`], [`OpKind::In`] and [`OpKind::InOut`]: the data is followed
/// by a zero-length packet.
pub const FLAG_ZLP: u32 = 1 << 0;

/// What the server is asked to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum OpKind {
    /// Nothing to do yet, poll again.
    None = 0,
    /// Read the device, configuration and string descriptors, with several `wLength`s, and check
    /// they are consistent. Result: `actual` = `bMaxPacketSize0`, `arg` = [`speed`] code.
    GetDescriptors = 1,
    /// [`REQ_CTRL_OUT`] with `len` bytes of data, `wValue` = `seed`.
    CtrlOut = 2,
    /// [`REQ_CTRL_IN`] with `wValue` = `seed`, `wIndex` = `len` and `wLength` = `arg`. The server
    /// checks the data. Result: `actual` = bytes received.
    CtrlIn = 3,
    /// [`REQ_CTRL_STALL`], IN if `arg` is 1, OUT otherwise. The status is [`Status::Stall`] if
    /// the device stalled it.
    CtrlStall = 4,
    /// Send `len` bytes of pattern `seed` to OUT endpoint `ep`, as transfers of at most `chunk`
    /// bytes. Result: `actual` = bytes sent.
    Out = 5,
    /// Receive `len` bytes from IN endpoint `ep`, as transfers of at most `chunk` bytes, and check
    /// they are pattern `seed`. Result: `actual` = bytes received.
    In = 6,
    /// [`OpKind::Out`] to `ep` and [`OpKind::In`] from `ep2` at the same time, with `seed` and
    /// `seed + 1`. Result: `actual` = bytes sent, `arg` = bytes received.
    InOut = 7,
    /// Select alternate setting `arg` of interface `ep`.
    SetAlt = 8,
    /// Clear the halt of endpoint `ep`, and reset the host's data toggle.
    ClearHalt = 9,
    /// Send SET_FEATURE(ENDPOINT_HALT) to endpoint `ep`.
    SetHalt = 10,
    /// Reset the port and wait for the device to be configured again.
    Reset = 11,
    /// The test is over: release the device and stop polling it.
    Done = 12,
    /// Select alternate setting `arg` of interface `ep2`, send `len` [`iso_packet`]s with
    /// sequence numbers 0.. and [`iso_packet_len`] bytes of at most `chunk` each to isochronous
    /// OUT endpoint `ep`, one per service interval, then select alternate setting 0 again. Result: `actual` = packets sent,
    /// `arg` = packets the host controller failed to send.
    IsoOut = 13,
    /// Select alternate setting `arg` of interface `ep2`, receive `len` service intervals of
    /// [`iso_packet`]s of [`iso_packet_len`] bytes of at most `chunk` from isochronous IN endpoint
    /// `ep`, then select alternate setting 0 again. The status is [`Status::Mismatch`] if a packet
    /// isn't valid, has the wrong length, or the sequence numbers don't increase. Result: `actual` = packets received, `arg` = packets missing between
    /// the first and the last one received, `arg2` = zero-length packets received after the first
    /// packet.
    IsoIn = 14,
}

impl OpKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::None,
            1 => Self::GetDescriptors,
            2 => Self::CtrlOut,
            3 => Self::CtrlIn,
            4 => Self::CtrlStall,
            5 => Self::Out,
            6 => Self::In,
            7 => Self::InOut,
            8 => Self::SetAlt,
            9 => Self::ClearHalt,
            10 => Self::SetHalt,
            11 => Self::Reset,
            12 => Self::Done,
            13 => Self::IsoOut,
            14 => Self::IsoIn,
            _ => return None,
        })
    }
}

/// An operation for the server.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Op {
    pub seq: u8,
    pub kind: OpKind,
    pub ep: u8,
    pub ep2: u8,
    pub len: u32,
    pub chunk: u32,
    pub seed: u32,
    pub arg: u32,
    /// How long the server waits for each transfer.
    pub timeout_ms: u32,
}

impl Op {
    pub const fn new(kind: OpKind) -> Self {
        Self {
            seq: 0,
            kind,
            ep: 0,
            ep2: 0,
            len: 0,
            chunk: 0,
            seed: 0,
            arg: 0,
            timeout_ms: 1000,
        }
    }

    pub fn encode(&self) -> [u8; OP_LEN] {
        let mut b = [0; OP_LEN];
        b[0] = VERSION;
        b[1] = self.seq;
        b[2] = self.kind as u8;
        b[3] = self.ep;
        b[4] = self.ep2;
        b[8..12].copy_from_slice(&self.len.to_le_bytes());
        b[12..16].copy_from_slice(&self.chunk.to_le_bytes());
        b[16..20].copy_from_slice(&self.seed.to_le_bytes());
        b[20..24].copy_from_slice(&self.arg.to_le_bytes());
        b[24..28].copy_from_slice(&self.timeout_ms.to_le_bytes());
        b
    }

    /// Decodes an operation. Fails if the version or the kind is unknown.
    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        if b.len() < OP_LEN {
            return Err(DecodeError::Length);
        }
        if b[0] != VERSION {
            return Err(DecodeError::Version(b[0]));
        }
        Ok(Self {
            seq: b[1],
            kind: OpKind::from_u8(b[2]).ok_or(DecodeError::Kind(b[2]))?,
            ep: b[3],
            ep2: b[4],
            len: u32_at(b, 8),
            chunk: u32_at(b, 12),
            seed: u32_at(b, 16),
            arg: u32_at(b, 20),
            timeout_ms: u32_at(b, 24),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecodeError {
    Length,
    Version(u8),
    Kind(u8),
}

/// How an operation went.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Status {
    Ok = 0,
    /// A transfer was answered with STALL.
    Stall = 1,
    /// A transfer timed out.
    Timeout = 2,
    /// Received data is not the expected pattern.
    Mismatch = 3,
    /// Received the wrong amount of data.
    Length = 4,
    /// The device went away.
    Disconnected = 5,
    /// Any other error.
    Error = 6,
    /// The server does not understand the operation.
    Unsupported = 7,
}

impl Status {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Ok,
            1 => Self::Stall,
            2 => Self::Timeout,
            3 => Self::Mismatch,
            4 => Self::Length,
            5 => Self::Disconnected,
            7 => Self::Unsupported,
            _ => Self::Error,
        }
    }
}

/// The result of an operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OpResult {
    pub seq: u8,
    pub status: Status,
    pub actual: u32,
    pub arg: u32,
    pub arg2: u32,
}

impl OpResult {
    pub fn encode(&self) -> [u8; RESULT_LEN] {
        let mut b = [0; RESULT_LEN];
        b[0] = self.seq;
        b[1] = self.status as u8;
        b[4..8].copy_from_slice(&self.actual.to_le_bytes());
        b[8..12].copy_from_slice(&self.arg.to_le_bytes());
        b[12..16].copy_from_slice(&self.arg2.to_le_bytes());
        b
    }

    /// Decodes a result. The message after it, if any, is ignored.
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < RESULT_LEN {
            return None;
        }
        Some(Self {
            seq: b[0],
            status: Status::from_u8(b[1]),
            actual: u32_at(b, 4),
            arg: u32_at(b, 8),
            arg2: u32_at(b, 12),
        })
    }
}

/// Speed codes in the result of [`OpKind::GetDescriptors`].
pub mod speed {
    pub const UNKNOWN: u32 = 0;
    pub const LOW: u32 = 1;
    pub const FULL: u32 = 2;
    pub const HIGH: u32 = 3;
    pub const SUPER: u32 = 4;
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
/// Half of the packets are max-size, and they come in pairs, so a driver that merges the packets
/// of several service intervals is caught. The others are shorter, down to 4 bytes.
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
