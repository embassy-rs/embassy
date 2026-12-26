//! USB Video Class (UVC) implementation.
//!
//! Supports Device mode (acting as a USB camera). This module holds the definitions that
//! don't depend on the mode.

/// USB Video base class code.
pub const USB_CLASS_VIDEO: u8 = 0x0E;
/// VideoControl interface subclass code.
pub const SC_VIDEOCONTROL: u8 = 0x01;
/// VideoStreaming interface subclass code.
pub const SC_VIDEOSTREAMING: u8 = 0x02;
/// Video interface collection subclass code, used by the interface association descriptor.
pub const SC_VIDEO_INTERFACE_COLLECTION: u8 = 0x03;
/// UVC 1.5 interface protocol code.
pub const PC_PROTOCOL_15: u8 = 0x01;
/// `bcdUVC` of UVC 1.5.
pub const BCD_UVC_15: u16 = 0x0150;

/// Class-specific interface descriptor type.
pub const CS_INTERFACE: u8 = 0x24;

/// VideoControl descriptor subtype: header.
pub const VC_HEADER: u8 = 0x01;
/// VideoControl descriptor subtype: input terminal.
pub const VC_INPUT_TERMINAL: u8 = 0x02;
/// VideoControl descriptor subtype: output terminal.
pub const VC_OUTPUT_TERMINAL: u8 = 0x03;
/// VideoControl descriptor subtype: processing unit.
pub const VC_PROCESSING_UNIT: u8 = 0x05;

/// VideoStreaming descriptor subtype: input header.
pub const VS_INPUT_HEADER: u8 = 0x01;
/// VideoStreaming descriptor subtype: still image frame.
pub const VS_STILL_IMAGE_FRAME: u8 = 0x03;
/// VideoStreaming descriptor subtype: uncompressed format.
pub const VS_FORMAT_UNCOMPRESSED: u8 = 0x04;
/// VideoStreaming descriptor subtype: uncompressed frame.
pub const VS_FRAME_UNCOMPRESSED: u8 = 0x05;
/// VideoStreaming descriptor subtype: MJPEG format.
pub const VS_FORMAT_MJPEG: u8 = 0x06;
/// VideoStreaming descriptor subtype: MJPEG frame.
pub const VS_FRAME_MJPEG: u8 = 0x07;
/// VideoStreaming descriptor subtype: frame-based format.
pub const VS_FORMAT_FRAME_BASED: u8 = 0x10;
/// VideoStreaming descriptor subtype: frame-based frame.
pub const VS_FRAME_FRAME_BASED: u8 = 0x11;

/// Input terminal type: camera sensor.
pub const ITT_CAMERA: u16 = 0x0201;
/// Terminal type: USB streaming.
pub const TT_STREAMING: u16 = 0x0101;

/// Class-specific request: set the current value.
pub const SET_CUR: u8 = 0x01;
/// Class-specific request: get the current value.
pub const GET_CUR: u8 = 0x81;
/// Class-specific request: get the minimum value.
pub const GET_MIN: u8 = 0x82;
/// Class-specific request: get the maximum value.
pub const GET_MAX: u8 = 0x83;
/// Class-specific request: get the resolution (step size).
pub const GET_RES: u8 = 0x84;
/// Class-specific request: get the length of the control, in bytes.
pub const GET_LEN: u8 = 0x85;
/// Class-specific request: get the capabilities of the control.
pub const GET_INFO: u8 = 0x86;
/// Class-specific request: get the default value.
pub const GET_DEF: u8 = 0x87;

/// VideoControl interface control selector: error code of the last failed request.
pub const VC_REQUEST_ERROR_CODE_CONTROL: u8 = 0x02;

/// Camera Terminal control selector: auto-exposure mode.
pub const CT_AE_MODE_CONTROL: u8 = 0x02;
/// Camera Terminal control selector: exposure time.
pub const CT_EXPOSURE_TIME_ABSOLUTE_CONTROL: u8 = 0x04;
/// Camera Terminal control selector: focus distance.
pub const CT_FOCUS_ABSOLUTE_CONTROL: u8 = 0x06;
/// Camera Terminal control selector: autofocus.
pub const CT_FOCUS_AUTO_CONTROL: u8 = 0x08;
/// Camera Terminal control selector: zoom (focal length).
pub const CT_ZOOM_ABSOLUTE_CONTROL: u8 = 0x0B;

/// Processing Unit control selector: backlight compensation.
pub const PU_BACKLIGHT_COMPENSATION_CONTROL: u8 = 0x01;
/// Processing Unit control selector: brightness.
pub const PU_BRIGHTNESS_CONTROL: u8 = 0x02;
/// Processing Unit control selector: contrast.
pub const PU_CONTRAST_CONTROL: u8 = 0x03;
/// Processing Unit control selector: gain.
pub const PU_GAIN_CONTROL: u8 = 0x04;
/// Processing Unit control selector: power line frequency.
pub const PU_POWER_LINE_FREQUENCY_CONTROL: u8 = 0x05;
/// Processing Unit control selector: hue.
pub const PU_HUE_CONTROL: u8 = 0x06;
/// Processing Unit control selector: saturation.
pub const PU_SATURATION_CONTROL: u8 = 0x07;
/// Processing Unit control selector: sharpness.
pub const PU_SHARPNESS_CONTROL: u8 = 0x08;
/// Processing Unit control selector: gamma.
pub const PU_GAMMA_CONTROL: u8 = 0x09;
/// Processing Unit control selector: white balance temperature.
pub const PU_WHITE_BALANCE_TEMPERATURE_CONTROL: u8 = 0x0A;
/// Processing Unit control selector: white balance temperature, automatic.
pub const PU_WHITE_BALANCE_TEMPERATURE_AUTO_CONTROL: u8 = 0x0B;
/// Processing Unit control selector: hue, automatic.
pub const PU_HUE_AUTO_CONTROL: u8 = 0x10;

/// Request error code: no error (UVC 1.5 §4.2.1.2).
pub const ERR_NO_ERROR: u8 = 0x00;
/// Request error code: value out of range (UVC 1.5 §4.2.1.2).
pub const ERR_OUT_OF_RANGE: u8 = 0x04;
/// Request error code: invalid unit or terminal ID (UVC 1.5 §4.2.1.2).
pub const ERR_INVALID_UNIT: u8 = 0x05;
/// Request error code: invalid control selector (UVC 1.5 §4.2.1.2).
pub const ERR_INVALID_CONTROL: u8 = 0x06;
/// Request error code: invalid request (UVC 1.5 §4.2.1.2).
pub const ERR_INVALID_REQUEST: u8 = 0x07;

/// VideoStreaming control selector: probe.
pub const VS_PROBE_CONTROL: u8 = 0x01;
/// VideoStreaming control selector: commit.
pub const VS_COMMIT_CONTROL: u8 = 0x02;
/// VideoStreaming control selector: still image probe.
pub const VS_STILL_PROBE_CONTROL: u8 = 0x03;
/// VideoStreaming control selector: still image commit.
pub const VS_STILL_COMMIT_CONTROL: u8 = 0x04;
/// VideoStreaming control selector: still image trigger.
pub const VS_STILL_IMAGE_TRIGGER_CONTROL: u8 = 0x05;

/// Size of the UVC 1.0 probe/commit control.
pub const STREAM_CONTROL_LEN_V10: usize = 26;
/// Size of the UVC 1.1 probe/commit control.
pub const STREAM_CONTROL_LEN_V11: usize = 34;
/// Size of the UVC 1.5 probe/commit control.
pub const STREAM_CONTROL_LEN: usize = 48;
/// Size of the UVC still image probe/commit control.
pub const STILL_CONTROL_LEN: usize = 11;

/// Length of a payload header without optional fields (UVC 1.5 §2.4.3.3).
pub const PAYLOAD_HEADER_LEN_MIN: usize = 2;
/// Length of a payload header with a presentation timestamp.
pub const PAYLOAD_HEADER_LEN_PTS: usize = 6;
/// Length of a payload header with a presentation timestamp and a source clock reference.
pub const PAYLOAD_HEADER_LEN_PTS_SCR: usize = 12;

/// Payload header flag: frame ID, toggles with every frame.
pub const HEADER_FID: u8 = 1 << 0;
/// Payload header flag: end of frame.
pub const HEADER_EOF: u8 = 1 << 1;
/// Payload header flag: presentation timestamp present.
pub const HEADER_PTS: u8 = 1 << 2;
/// Payload header flag: source clock reference present.
pub const HEADER_SCR: u8 = 1 << 3;
/// Payload header flag: still image.
pub const HEADER_STI: u8 = 1 << 5;
/// Payload header flag: error.
pub const HEADER_ERR: u8 = 1 << 6;
/// Payload header flag: end of header.
pub const HEADER_EOH: u8 = 1 << 7;

/// ID of the device driver's camera terminal.
#[cfg(feature = "device")]
const INPUT_TERMINAL_ID: u8 = 1;
/// ID of the device driver's processing unit.
#[cfg(feature = "device")]
const PROCESSING_UNIT_ID: u8 = 2;

/// `dwClockFrequency` reported in stream control and VC header.
#[cfg(feature = "device")]
const CLOCK_FREQUENCY_HZ: u32 = 48_000_000;

/// The input header lists one control byte per format, within the 255 byte descriptor limit.
#[cfg(feature = "device")]
const MAX_FORMATS: usize = 16;

/// Frame descriptors are at most 255 bytes: 26 (frame-based) plus four per frame interval.
#[cfg(feature = "device")]
const MAX_FRAME_INTERVALS: usize = (255 - 26) / 4;

/// Largest packet an isochronous endpoint takes without extra transactions per microframe.
#[cfg(feature = "device")]
const MAX_PACKET_SIZE_FULL_SPEED: u16 = 1023;
#[cfg(feature = "device")]
const MAX_PACKET_SIZE_HIGH_SPEED: u16 = 1024;
/// Largest packet a bulk endpoint takes.
#[cfg(feature = "device")]
const MAX_BULK_PACKET_SIZE_FULL_SPEED: u16 = 64;
#[cfg(feature = "device")]
const MAX_BULK_PACKET_SIZE_HIGH_SPEED: u16 = 512;

/// Frame interval in 100 ns units for a frame rate. Panics if `fps` is zero.
pub const fn interval_for_fps(fps: u32) -> u32 {
    10_000_000 / fps
}

/// Builds a standard UVC 16-byte GUID from a 4-character FourCC code.
pub const fn fourcc_guid(fourcc: [u8; 4]) -> [u8; 16] {
    [
        fourcc[0], fourcc[1], fourcc[2], fourcc[3], 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B,
        0x71,
    ]
}

const GUID_YUY2: [u8; 16] = fourcc_guid(*b"YUY2");
const GUID_NV12: [u8; 16] = fourcc_guid(*b"NV12");
const GUID_I420: [u8; 16] = fourcc_guid(*b"I420");
const GUID_H264: [u8; 16] = fourcc_guid(*b"H264");

/// The pixel format of a video stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PixelFormat {
    /// Motion JPEG: each frame is a complete JPEG image.
    Mjpeg,
    /// Uncompressed packed YUV 4:2:2, 16 bits per pixel (`Y0 U Y1 V`).
    Yuy2,
    /// Uncompressed planar YUV 4:2:0, 12 bits per pixel: the Y plane, then interleaved `U V`.
    Nv12,
    /// Uncompressed planar YUV 4:2:0, 12 bits per pixel: Y, then U, then V plane.
    I420,
    /// H.264 / AVC elementary stream using `VS_FORMAT_FRAME_BASED` (`H264` GUID).
    H264,
    /// Any other uncompressed format using `VS_FORMAT_UNCOMPRESSED`.
    Uncompressed {
        /// Format GUID (see [`fourcc_guid`]).
        guid: [u8; 16],
        /// Bits per pixel (e.g. 16).
        bits_per_pixel: u8,
    },
    /// Arbitrary frame-based payload format using `VS_FORMAT_FRAME_BASED`.
    FrameBased {
        /// Format GUID (see [`fourcc_guid`]).
        guid: [u8; 16],
        /// Nominal bits per pixel (e.g. 16).
        bits_per_pixel: u8,
        /// `true` for compressed / variable-size frames (`dwBytesPerLine = 0`).
        variable_size: bool,
    },
}

impl PixelFormat {
    /// Bits per pixel; nominal for compressed formats.
    pub const fn bits_per_pixel(self) -> u8 {
        match self {
            PixelFormat::Mjpeg | PixelFormat::Yuy2 | PixelFormat::H264 => 16,
            PixelFormat::Nv12 | PixelFormat::I420 => 12,
            PixelFormat::Uncompressed { bits_per_pixel, .. } | PixelFormat::FrameBased { bits_per_pixel, .. } => {
                bits_per_pixel
            }
        }
    }

    /// Whether the format uses the frame-based descriptors (`VS_FORMAT_FRAME_BASED`).
    pub const fn is_frame_based(self) -> bool {
        matches!(self, PixelFormat::H264 | PixelFormat::FrameBased { .. })
    }

    /// Format GUID, or `None` for MJPEG, which has none.
    pub const fn guid(self) -> Option<[u8; 16]> {
        match self {
            PixelFormat::Mjpeg => None,
            PixelFormat::Yuy2 => Some(GUID_YUY2),
            PixelFormat::Nv12 => Some(GUID_NV12),
            PixelFormat::I420 => Some(GUID_I420),
            PixelFormat::H264 => Some(GUID_H264),
            PixelFormat::Uncompressed { guid, .. } | PixelFormat::FrameBased { guid, .. } => Some(guid),
        }
    }

    #[cfg(feature = "device")]
    const fn variable_size(self) -> bool {
        match self {
            PixelFormat::H264 => true,
            PixelFormat::FrameBased { variable_size, .. } => variable_size,
            _ => false,
        }
    }
}

/// Reads a little-endian `u16` at `i`.
fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

/// Reads a little-endian `u32` at `i`.
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Probe/commit control (UVC 1.5 §4.3.1.1), with which host and camera negotiate a stream.
///
/// Older UVC versions only transfer the first [`STREAM_CONTROL_LEN_V10`] or
/// [`STREAM_CONTROL_LEN_V11`] bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StreamControl {
    /// `bmHint`: the fields the host wants kept fixed during negotiation.
    pub hint: u16,
    /// `bFormatIndex`.
    pub format_index: u8,
    /// `bFrameIndex`.
    pub frame_index: u8,
    /// `dwFrameInterval`, in 100 ns units.
    pub frame_interval: u32,
    /// `wKeyFrameRate`.
    pub key_frame_rate: u16,
    /// `wPFrameRate`.
    pub p_frame_rate: u16,
    /// `wCompQuality`.
    pub comp_quality: u16,
    /// `wCompWindowSize`.
    pub comp_window_size: u16,
    /// `wDelay`: latency from capture to USB, in milliseconds.
    pub delay: u16,
    /// `dwMaxVideoFrameSize`: the largest frame the camera will send, in bytes.
    pub max_video_frame_size: u32,
    /// `dwMaxPayloadTransferSize`: the largest payload per (micro)frame or bulk transfer, in bytes.
    pub max_payload_transfer_size: u32,
    /// `dwClockFrequency`, in Hz (UVC 1.1).
    pub clock_frequency: u32,
    /// `bmFramingInfo` (UVC 1.1).
    pub framing_info: u8,
    /// `bPreferedVersion` (UVC 1.1).
    pub preferred_version: u8,
    /// `bMinVersion` (UVC 1.1).
    pub min_version: u8,
    /// `bMaxVersion` (UVC 1.1).
    pub max_version: u8,
    /// `bUsage` (UVC 1.5).
    pub usage: u8,
    /// `bBitDepthLuma` (UVC 1.5).
    pub bit_depth_luma: u8,
    /// `bmSettings` (UVC 1.5).
    pub settings: u8,
    /// `bMaxNumberOfRefFramesPlus1` (UVC 1.5).
    pub max_number_of_ref_frames_plus1: u8,
    /// `bmRateControlModes` (UVC 1.5).
    pub rate_control_modes: u16,
    /// `bmLayoutPerStream` (UVC 1.5).
    pub layout_per_stream: u64,
}

impl StreamControl {
    /// Parses a 26, 34 or 48 byte control; fields it is too short for are zero. Returns `None`
    /// below 26 bytes.
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < STREAM_CONTROL_LEN_V10 {
            return None;
        }
        let v11 = data.len() >= STREAM_CONTROL_LEN_V11;
        let v15 = data.len() >= STREAM_CONTROL_LEN;
        Some(Self {
            hint: u16_at(data, 0),
            format_index: data[2],
            frame_index: data[3],
            frame_interval: u32_at(data, 4),
            key_frame_rate: u16_at(data, 8),
            p_frame_rate: u16_at(data, 10),
            comp_quality: u16_at(data, 12),
            comp_window_size: u16_at(data, 14),
            delay: u16_at(data, 16),
            max_video_frame_size: u32_at(data, 18),
            max_payload_transfer_size: u32_at(data, 22),
            clock_frequency: if v11 { u32_at(data, 26) } else { 0 },
            framing_info: if v11 { data[30] } else { 0 },
            preferred_version: if v11 { data[31] } else { 0 },
            min_version: if v11 { data[32] } else { 0 },
            max_version: if v11 { data[33] } else { 0 },
            usage: if v15 { data[34] } else { 0 },
            bit_depth_luma: if v15 { data[35] } else { 0 },
            settings: if v15 { data[36] } else { 0 },
            max_number_of_ref_frames_plus1: if v15 { data[37] } else { 0 },
            rate_control_modes: if v15 { u16_at(data, 38) } else { 0 },
            layout_per_stream: if v15 {
                u64::from_le_bytes(data[40..48].try_into().unwrap())
            } else {
                0
            },
        })
    }

    /// Encodes the control. Send only the bytes the UVC version in use defines.
    pub fn to_bytes(self) -> [u8; STREAM_CONTROL_LEN] {
        let mut b = [0u8; STREAM_CONTROL_LEN];
        b[0..2].copy_from_slice(&self.hint.to_le_bytes());
        b[2] = self.format_index;
        b[3] = self.frame_index;
        b[4..8].copy_from_slice(&self.frame_interval.to_le_bytes());
        b[8..10].copy_from_slice(&self.key_frame_rate.to_le_bytes());
        b[10..12].copy_from_slice(&self.p_frame_rate.to_le_bytes());
        b[12..14].copy_from_slice(&self.comp_quality.to_le_bytes());
        b[14..16].copy_from_slice(&self.comp_window_size.to_le_bytes());
        b[16..18].copy_from_slice(&self.delay.to_le_bytes());
        b[18..22].copy_from_slice(&self.max_video_frame_size.to_le_bytes());
        b[22..26].copy_from_slice(&self.max_payload_transfer_size.to_le_bytes());
        b[26..30].copy_from_slice(&self.clock_frequency.to_le_bytes());
        b[30] = self.framing_info;
        b[31] = self.preferred_version;
        b[32] = self.min_version;
        b[33] = self.max_version;
        b[34] = self.usage;
        b[35] = self.bit_depth_luma;
        b[36] = self.settings;
        b[37] = self.max_number_of_ref_frames_plus1;
        b[38..40].copy_from_slice(&self.rate_control_modes.to_le_bytes());
        b[40..48].copy_from_slice(&self.layout_per_stream.to_le_bytes());
        b
    }
}

#[cfg(feature = "device")]
pub mod device;
