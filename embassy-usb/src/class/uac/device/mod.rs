//! USB Audio Class 1.0 implementations for different applications.
//!
//! Contains:
//! - The `speaker` class with a single audio streaming interface (host to device)
//! - Audio `source` device implementation with isochronous endpoints (device to host)
//! - USB Audio Class 2.0 classes in [`uac2`]

pub mod speaker;

pub mod source;

pub mod uac2;

mod function;

use crate::class::NoOverflow;
use crate::driver::{Driver, Endpoint, EndpointDisabledError, EndpointIn, EndpointInfo};
use crate::{EndpointOptions, UsbDeviceSpeed};

/// Explicit feedback endpoint [USB 2.0 5.12.4.2]: tells the host the device's sample rate, so
/// it can adjust how many samples it sends to the device.
pub struct Feedback<'d, D: Driver<'d>> {
    ep: D::EndpointIn,
}

impl<'d, D: Driver<'d>> Feedback<'d, D> {
    /// Wraps a feedback endpoint allocated with [`feedback_len`] and [`feedback_options`].
    pub(crate) fn new(ep: D::EndpointIn) -> Self {
        Self { ep }
    }

    /// Writes one feedback value: the device's sample rate in samples per frame at full speed,
    /// or per microframe at high speed (see [`packet_rate_hz`](Self::packet_rate_hz)), in 16.16
    /// fixed point.
    ///
    /// At full speed it is sent as 10.14 in 3 bytes, at high speed and above as 16.16 in 4 bytes.
    pub async fn write(&mut self, value: u32) -> Result<(), EndpointDisabledError> {
        // The endpoint's max packet size is the feedback size at the speed the bus runs at.
        let len = usize::from(self.ep.info().max_packet_size);
        let value = if len == 3 { value >> 2 } else { value };
        self.ep
            .write_transfer(&value.to_le_bytes()[..len], false)
            .await
            .no_overflow()
    }

    /// The (micro)frames per second that a feedback value counts samples in: 1000 while the bus
    /// runs at full speed, 8000 above.
    pub fn packet_rate_hz(&self) -> u32 {
        if self.ep.info().max_packet_size == 3 {
            1000
        } else {
            8000
        }
    }

    /// Waits for the host to select the streaming alternate setting.
    pub async fn wait_enabled(&mut self) {
        self.ep.wait_enabled().await;
    }

    /// The endpoint's address and attributes.
    pub fn info(&self) -> EndpointInfo {
        self.ep.info()
    }
}

/// The feedback endpoint's max packet size at `speed`: 10.14 in 3 bytes at full speed, 16.16 in
/// 4 at high speed and above.
pub(crate) const fn feedback_len(speed: UsbDeviceSpeed) -> u16 {
    match speed {
        UsbDeviceSpeed::Full => 3,
        #[cfg(feature = "high-speed")]
        UsbDeviceSpeed::High => 4,
        #[cfg(feature = "superspeed")]
        UsbDeviceSpeed::Super => 4,
    }
}

/// The feedback endpoint's options: 3 bytes while a high-speed device runs at full speed.
pub(crate) fn feedback_options() -> EndpointOptions {
    #[allow(unused_mut)]
    let mut options = EndpointOptions::new();
    #[cfg(feature = "high-speed")]
    {
        options.full_speed_max_packet_size = Some(feedback_len(UsbDeviceSpeed::Full));
    }
    options
}

/// The maximum supported audio channel index (corresponds to `Top`).
/// FIXME: Use `core::mem::variant_count(...)` when stabilized.
const MAX_AUDIO_CHANNEL_INDEX: usize = 12;

/// The maximum number of supported audio channels.
///
/// Includes all twelve channels from `Channel`, plus the Master channel.
const MAX_AUDIO_CHANNEL_COUNT: usize = MAX_AUDIO_CHANNEL_INDEX + 1;

/// The volume of an audio channel.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Volume {
    /// The channel is muted.
    Muted,
    /// The channel volume in dB, with the master volume applied.
    DeciBel(f32),
}

/// USB Audio Channel
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(missing_docs)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Channel {
    LeftFront,
    RightFront,
    CenterFront,
    Lfe,
    LeftSurround,
    RightSurround,
    LeftOfCenter,
    RightOfCenter,
    Surround,
    SideLeft,
    SideRight,
    Top,
}

impl Channel {
    /// Map a `Channel` to its corresponding USB Audio `ChannelConfig`.
    fn get_channel_config(&self) -> ChannelConfig {
        match self {
            Channel::LeftFront => ChannelConfig::LeftFront,
            Channel::RightFront => ChannelConfig::RightFront,
            Channel::CenterFront => ChannelConfig::CenterFront,
            Channel::Lfe => ChannelConfig::Lfe,
            Channel::LeftSurround => ChannelConfig::LeftSurround,
            Channel::RightSurround => ChannelConfig::RightSurround,
            Channel::LeftOfCenter => ChannelConfig::LeftOfCenter,
            Channel::RightOfCenter => ChannelConfig::RightOfCenter,
            Channel::Surround => ChannelConfig::Surround,
            Channel::SideLeft => ChannelConfig::SideLeft,
            Channel::SideRight => ChannelConfig::SideRight,
            Channel::Top => ChannelConfig::Top,
        }
    }
}

/// USB Audio Channel configuration
#[repr(u16)]
#[non_exhaustive]
// #[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum ChannelConfig {
    None = 0x0000,
    LeftFront = 0x0001,
    RightFront = 0x0002,
    CenterFront = 0x0004,
    Lfe = 0x0008,
    LeftSurround = 0x0010,
    RightSurround = 0x0020,
    LeftOfCenter = 0x0040,
    RightOfCenter = 0x0080,
    Surround = 0x0100,
    SideLeft = 0x0200,
    SideRight = 0x0400,
    Top = 0x0800,
}

impl From<ChannelConfig> for u16 {
    fn from(t: ChannelConfig) -> u16 {
        t as u16
    }
}

/// Feedback period adjustment `bRefresh` [UAC 3.7.2.2]
///
/// From the specification: "A new Ff value is available every 2^(10 – P) frames with P ranging from 1 to 9. The
/// bRefresh field of the synch standard endpoint descriptor is used to report the exponent (10-P) to the Host."
///
/// This means:
/// - 512 ms (2^9 frames) to 2 ms (2^1 frames) for USB full-speed
/// - 64 ms (2^9 microframes) to 0.25 ms (2^1 microframes) for USB high-speed
#[repr(u8)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub enum FeedbackRefresh {
    Period2Frames = 1,
    Period4Frames = 2,
    Period8Frames = 3,
    Period16Frames = 4,
    Period32Frames = 5,
    Period64Frames = 6,
    Period128Frames = 7,
    Period256Frames = 8,
    Period512Frames = 9,
}

impl FeedbackRefresh {
    /// Gets the number of frames, after which a new feedback frame is returned.
    pub const fn frame_count(&self) -> usize {
        1 << (*self as usize)
    }
}

/// Audio sample width.
///
/// Stored in number of bytes per sample.
#[repr(u8)]
#[derive(Clone, Copy)]
pub enum SampleWidth {
    /// 16 bit audio
    Width2Byte = 2,
    /// 24 bit audio
    Width3Byte = 3,
    /// 32 bit audio
    Width4Byte = 4,
}

impl SampleWidth {
    /// Get the audio sample resolution in number of bit.
    pub const fn in_bit(self) -> usize {
        8 * self as usize
    }
}
