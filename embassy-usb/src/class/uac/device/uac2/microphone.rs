//! USB Audio Class 2.0 - microphone
//!
//! Audio acquisition line in (device to host) advertising itself to the OS as a microphone.
//!
//! It works at full and high speed, whichever [`Config::max_speed`](crate::Config::max_speed)
//! builds the descriptors for: one packet per frame (1 ms) at full speed, one per microframe
//! (125 µs) at high speed.
//!
//! ```text
//! CLOCK_SOURCE (internal programmable)
//! └── CLOCK_SELECTOR (one input)
//!     └── IT (line connector) → [FU] → OT (USB streaming)   line in
//! ```
//!
//! It supports any number of channels the bandwidth allows. At high speed that's one
//! packet of up to 1024 bytes per microframe, so for example 13 channels of 24-bit audio at
//! 192 kHz, 26 at 96 kHz. At full speed it's one packet of up to 1023 bytes per frame, and all
//! periodic endpoints share 90 % of a frame (1350 bytes), so for example 3 24-bit audio channels at
//! 96 kHz.
//!
//! `N`, a const generic on the class's types, is the room for Feature Unit settings.
//! Without Feature Units it can be 0.
//!
//! Stereo in at 48 or 96 kHz, 24-bit:
//!
//! ```rust,ignore
//! use embassy_usb::class::uac::device::SampleWidth;
//! use embassy_usb::class::uac::device::uac2::microphone::{self, Channels, Config, FeatureUnitControls, Microphone, State};
//! use embassy_usb::UsbDeviceSpeed;
//!
//! const RATES: [u32; 2] = [48_000, 96_000];
//! const SPEED: UsbDeviceSpeed = UsbDeviceSpeed::High;
//! // the stream buffers: frames of one microframe at 96 kHz, plus one, 6 bytes each
//! const MAX_PACKET: usize = microphone::max_packet_size(SPEED, 96_000, SampleWidth::Width3Byte, 2);
//!
//! // room for the Feature Unit: the master and two channels
//! let mut config = Config::<3>::new(&RATES, SampleWidth::Width3Byte, Channels::Numbered(2));
//! let v = FeatureUnitControls::VOLUME;
//! config.line_in_feature_unit = [FeatureUnitControls::empty(), v, v].into_iter().collect();
//! let mut mic = Microphone::new(&mut builder, &mut state, config);
//!
//! // each in its own task, after `wait_enabled()`:
//! mic.line_in.write_transfer(&frames, false).await?; // what the device records, one packet's worth
//!
//! // the rate the host selected
//! let hz = mic.control_monitor.sample_rate_hz();
//! ```

use core::cell::RefCell;
#[cfg(target_has_atomic = "32")]
use core::sync::atomic::AtomicU32;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_sync::blocking_mutex::CriticalSectionMutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_usb_driver::EndpointInterval;
use heapless::Vec;
#[cfg(not(target_has_atomic = "32"))]
use portable_atomic::AtomicU32;

pub use super::super::Volume;
pub use super::super::function::FeatureUnitControls;
use super::super::{Channel, SampleWidth};
use super::channel_config;
use crate::class::uac::terminal_type::TerminalType;
use crate::class::uac::uac2_codes::{
    AUDIO_FUNCTION, FUNCTION_SUBCLASS_UNDEFINED, ac_descriptor, as_descriptor, control_selector, descriptor_type,
    endpoint_descriptor, format_type, function_category, function_protocol, interface, request_code,
};
use crate::control::{self, InResponse, OutResponse, Recipient, Request, RequestType};
use crate::descriptor::{SynchronizationType, UsageType};
use crate::driver::{Driver, Endpoint, EndpointType};
use crate::types::InterfaceNumber;
use crate::{Builder, EndpointOptions, Handler, UsbDeviceSpeed};

const CLOCK_SOURCE_ID: u8 = 0x01;
const CLOCK_SELECTOR_ID: u8 = 0x02;
const IN_INPUT_TERMINAL_ID: u8 = 0x03;
const IN_FEATURE_UNIT_ID: u8 = 0x04;
const IN_OUTPUT_TERMINAL_ID: u8 = 0x05;

/// Audio Device Class release number (bcdADC).
const ADC_VERSION: u16 = 0x0200;

// Clock source descriptor value ( 4.7.2.1 - bmAttributes)
const CLOCK_TYPE_INTERNAL_PROGRAMMABLE: u8 = 0x03;

// Control descriptor value (4.7.2.2 - bmControls)
// Read only
const CONTROL_RO: u8 = 0b01;
// Read and write
const CONTROL_RW: u8 = 0b11;

// Volume settings are 8q8 values in units of dB.
const VOLUME_STEPS_PER_DB: i16 = 256;

/// The CUR setting for silence (-∞ dB), which every volume control accepts
/// regardless of its advertised range.
const VOLUME_SILENCE_8Q8_DB: i16 = i16::MIN;

const MAX_SAMPLE_RATE_COUNT: usize = 10;

/// The isochronous packet limit: 1023 bytes at full speed, 1024 at high speed and SuperSpeed (one
/// transaction per (micro)frame or bus interval).
const fn max_iso_packet_size(speed: UsbDeviceSpeed) -> usize {
    match speed {
        UsbDeviceSpeed::Full => 1023,
        #[cfg(feature = "high-speed")]
        UsbDeviceSpeed::High => 1024,
        #[cfg(feature = "superspeed")]
        UsbDeviceSpeed::Super => 1024,
    }
}

/// A class-specific descriptor's body: bLength is a byte, and covers itself and bDescriptorType.
const MAX_DESCRIPTOR_BODY: usize = 255 - 2;

/// The channels as the host is told about them,
/// some OS might be able to make use of spatial channel declaration.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Channels<'d> {
    /// Channels without spatial positions (`bmChannelConfig` 0), one to 255: an interface's
    /// inputs and outputs. The host numbers them.
    Numbered(u8),
    /// One channel per spatial position, in stream order. Entries must be unique and follow
    /// `bmChannelConfig` bit order, as listed in [`Channel`].
    Spatial(&'d [Channel]),
}

impl Channels<'_> {
    /// The number of channels.
    pub const fn count(&self) -> usize {
        match self {
            Channels::Numbered(n) => *n as usize,
            Channels::Spatial(c) => c.len(),
        }
    }

    fn config(&self) -> u32 {
        match self {
            Channels::Numbered(_) => 0,
            Channels::Spatial(c) => channel_config(c),
        }
    }
}

/// Packets per second on each streaming endpoint: one per frame at full speed, one per
/// microframe at high speed, and one per 125 us bus interval at SuperSpeed.
pub const fn packet_rate_hz(speed: UsbDeviceSpeed) -> u32 {
    match speed {
        UsbDeviceSpeed::Full => 1000,
        #[cfg(feature = "high-speed")]
        UsbDeviceSpeed::High => 8000,
        #[cfg(feature = "superspeed")]
        UsbDeviceSpeed::Super => 8000,
    }
}

/// The isochronous packet size a direction needs: the audio frames of one packet at the highest
/// rate, plus one for the rate to drift, times the frame size. Size the stream buffers with it.
pub const fn max_packet_size(
    speed: UsbDeviceSpeed,
    max_rate_hz: u32,
    sample_width: SampleWidth,
    channels: usize,
) -> usize {
    (max_rate_hz.div_ceil(packet_rate_hz(speed)) as usize + 1) * sample_width as usize * channels
}

/// The volume range a Feature Unit advertises, in whole dB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct VolumeRange {
    /// Lowest volume.
    pub min_db: i8,
    /// Highest volume.
    pub max_db: i8,
    /// Step between settings.
    pub res_db: i8,
}

impl VolumeRange {
    /// -100 dB to 0 dB in steps of 1 dB.
    pub const DEFAULT: Self = Self {
        min_db: -100,
        max_db: 0,
        res_db: 1,
    };
}

impl Default for VolumeRange {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl VolumeRange {
    fn contains_8q8(&self, volume: i16) -> bool {
        (self.min_db as i16 * VOLUME_STEPS_PER_DB..=self.max_db as i16 * VOLUME_STEPS_PER_DB).contains(&volume)
    }
}

/// Returns the control selector, the high byte of `wValue`, as defined in `uac2_codes`.
fn selector(req: &Request) -> u16 {
    req.value & 0xFF00
}

/// Microphone stream settings and optional host controls.
#[derive(Clone)]
pub struct Config<'d, const N: usize> {
    /// Supported sample rates in Hz: one to ten discrete values, in
    /// any order. The first is reported before the host selects a rate.
    pub sample_rates_hz: &'d [u32],
    /// The audio sample resolution of the audio acquisition stream(s).
    pub sample_width: SampleWidth,
    /// Line in microphone channels.
    pub line_in_channels: Channels<'d>,
    /// Use `heapless::Vec::new()` to omit the Feature Unit. Otherwise, provide one entry more
    /// than there are channels: the master first, then each channel in stream order. Use
    /// [`FeatureUnitControls::empty`] for no controls on a channel. At most 62 entries (the
    /// descriptor's length is a byte).
    pub line_in_feature_unit: Vec<FeatureUnitControls, N, u8>,
    /// The volume range of the line in Feature Unit.
    pub line_in_volume_range: VolumeRange,
}

impl<'d, const N: usize> Config<'d, N> {
    /// Creates a Microphone configuration without Feature Unit.
    pub const fn new(sample_rates_hz: &'d [u32], sample_width: SampleWidth, line_in_channels: Channels<'d>) -> Self {
        Self {
            sample_rates_hz,
            sample_width,
            line_in_channels,
            line_in_feature_unit: Vec::new(),
            line_in_volume_range: VolumeRange::DEFAULT,
        }
    }
}

/// Internal state for the Microphone.
#[derive(Default)]
pub struct State<'d, const N: usize> {
    control: Option<Control<'d, N>>,
    shared: SharedControl<'d, N>,
}

impl<'d, const N: usize> State<'d, N> {
    /// Create a new `State`.
    pub fn new() -> Self {
        Self::default()
    }
}

/// USB Audio Class 2.0 Microphone.
pub struct Microphone<'d, D: Driver<'d>, const N: usize> {
    /// Line in stream: the isochronous IN endpoint that streams audio to the host. Write one
    /// packet per transfer: the frames captured since the previous one.
    pub line_in: D::EndpointIn,
    /// Control monitor.
    pub control_monitor: ControlMonitor<'d, N>,
}
impl<'d, D: Driver<'d>, const N: usize> Microphone<'d, D, N> {
    /// Creates a new [`Microphone`] function.
    ///
    /// # Panics
    ///
    /// If there is no sample rate or more than ten, no channel in a direction, a direction
    /// whose packets ([`max_packet_size`]) exceed the isochronous limit (1023 bytes at full
    /// speed, 1024 at high speed), a nonempty feature unit without one entry for the master and
    /// each channel, or with more than 62, unsupported control bits, or a `control_buf` too
    /// small for the sample rate list.
    pub fn new(builder: &mut Builder<'d, D>, state: &'d mut State<'d, N>, config: Config<'d, N>) -> Self {
        let Config {
            sample_rates_hz,
            sample_width,
            line_in_channels,
            line_in_feature_unit,
            line_in_volume_range,
        } = config;
        assert!(
            (1..=MAX_SAMPLE_RATE_COUNT).contains(&sample_rates_hz.len()),
            "between one and ten sample rates"
        );
        let speed = builder.max_speed();
        let max_rate_hz = sample_rates_hz.iter().copied().max().unwrap_or(0);

        assert!(line_in_channels.count() > 0, "at least one channel");
        assert!(
            max_packet_size(speed, max_rate_hz, sample_width, line_in_channels.count()) <= max_iso_packet_size(speed),
            "the channels don't fit an isochronous packet at the highest rate"
        );
        assert!(
            line_in_feature_unit.is_empty() || line_in_feature_unit.len() == line_in_channels.count() + 1,
            "a feature unit must be empty or contain the master and every audio channel"
        );
        assert!(
            feature_unit_len(line_in_feature_unit.len()) <= MAX_DESCRIPTOR_BODY,
            "at most 62 feature unit entries"
        );
        assert!(
            line_in_feature_unit
                .iter()
                .all(|controls| FeatureUnitControls::all().contains(*controls)),
            "unsupported Feature Unit controls"
        );
        assert!(
            line_in_volume_range.min_db < line_in_volume_range.max_db && line_in_volume_range.res_db > 0,
            "a volume range needs min < max and a positive step"
        );

        let line_in_max_packet_size =
            max_packet_size(speed, max_rate_hz, sample_width, line_in_channels.count()) as u16;
        // A high-speed device's packets while it runs at full speed.
        #[allow(unused_variables)]
        let stream_options = |channels: Channels| {
            #[allow(unused_mut)]
            let mut options = EndpointOptions::new();
            #[cfg(feature = "high-speed")]
            {
                let size = max_packet_size(UsbDeviceSpeed::Full, max_rate_hz, sample_width, channels.count());
                options.full_speed_max_packet_size = Some(size.min(max_iso_packet_size(UsbDeviceSpeed::Full)) as u16);
            }
            options
        };
        assert!(
            builder.control_buf_len() >= 2 + 12 * sample_rates_hz.len(),
            "control_buf too small for the sample rate RANGE reply"
        );

        let mut func = builder.function(
            AUDIO_FUNCTION,
            FUNCTION_SUBCLASS_UNDEFINED,
            function_protocol::AF_VERSION_02_00,
        );

        let mut iface = func.interface();
        let control_interface = iface.interface_number();
        let mut alt = iface.alt_setting(
            interface::AUDIO,
            interface::subclass::AUDIOCONTROL,
            interface::protocol::IP_VERSION_02_00,
            None,
        );

        let clock_source = [
            ac_descriptor::CLOCK_SOURCE,
            CLOCK_SOURCE_ID,
            CLOCK_TYPE_INTERNAL_PROGRAMMABLE,
            CONTROL_RW | (CONTROL_RO << 2), // bmControls: frequency R/W, validity R/O
            0x00,                           // bAssocTerminal
            0x00,                           // iClockSource
        ];
        let clock_selector = [
            ac_descriptor::CLOCK_SELECTOR,
            CLOCK_SELECTOR_ID,
            0x01, // bNrInPins
            CLOCK_SOURCE_ID,
            CONTROL_RW, // bmControls: clock selector R/W
            0x00,       // iClockSelector
        ];

        let in_has_fu = !line_in_feature_unit.is_empty();

        let in_input_terminal = input_terminal(IN_INPUT_TERMINAL_ID, TerminalType::InMicrophone, line_in_channels);
        let in_feature_unit = feature_unit(IN_FEATURE_UNIT_ID, IN_INPUT_TERMINAL_ID, &line_in_feature_unit);
        let in_output_terminal = output_terminal(
            IN_OUTPUT_TERMINAL_ID,
            TerminalType::UsbStreaming,
            if in_has_fu {
                IN_FEATURE_UNIT_ID
            } else {
                IN_INPUT_TERMINAL_ID
            },
        );

        let mut entities: Vec<&[u8], 8> = Vec::new();
        let _ = entities.push(&clock_source);
        let _ = entities.push(&clock_selector);
        let _ = entities.push(&in_input_terminal);
        if in_has_fu {
            let _ = entities.push(&in_feature_unit);
        }
        let _ = entities.push(&in_output_terminal);

        // The total length covers the header and every entity, each with bLength and bDescriptorType.
        const HEADER_BODY: usize = 7;
        let total_len: usize = 2 + HEADER_BODY + entities.iter().map(|e| e.len() + 2).sum::<usize>();

        alt.descriptor(
            descriptor_type::CS_INTERFACE,
            &[
                ac_descriptor::HEADER,
                ADC_VERSION as u8,
                (ADC_VERSION >> 8) as u8,
                function_category::MICROPHONE,
                total_len as u8,
                (total_len >> 8) as u8,
                0x00, // bmControls
            ],
        );
        for entity in entities {
            alt.descriptor(descriptor_type::CS_INTERFACE, entity);
        }
        let mut in_iface = func.interface();
        in_iface.alt_setting(
            interface::AUDIO,
            interface::subclass::AUDIOSTREAMING,
            interface::protocol::IP_VERSION_02_00,
            None,
        );
        let mut in_alt = in_iface.alt_setting(
            interface::AUDIO,
            interface::subclass::AUDIOSTREAMING,
            interface::protocol::IP_VERSION_02_00,
            None,
        );
        let in_ep = in_alt.alloc_endpoint_in(
            EndpointType::Isochronous,
            None,
            line_in_max_packet_size,
            EndpointInterval::NONE,
            stream_options(line_in_channels),
        );
        // Descriptors
        in_alt.descriptor(
            descriptor_type::CS_INTERFACE,
            &as_general(IN_OUTPUT_TERMINAL_ID, line_in_channels),
        );
        in_alt.descriptor(descriptor_type::CS_INTERFACE, &format_type_i(sample_width));
        in_alt.endpoint_descriptor(
            &in_ep.info(),
            SynchronizationType::Asynchronous,
            UsageType::DataEndpoint,
            &[],
        );
        in_alt.descriptor(descriptor_type::CS_ENDPOINT, &iso_data_endpoint());

        drop(func);

        let shared = &mut state.shared;
        shared.line_in_controls = line_in_feature_unit;
        shared.line_in_volume_range = line_in_volume_range;
        shared.sample_rates_hz = sample_rates_hz;
        shared.sample_rate_hz.store(sample_rates_hz[0], Ordering::Relaxed);

        state.control = Some(Control {
            shared: &state.shared,
            control_interface_number: control_interface,
        });
        builder.handler(state.control.as_mut().unwrap());

        Self {
            line_in: in_ep,
            control_monitor: ControlMonitor { shared: &state.shared },
        }
    }
}

// Descriptor bodies (without bLength / bDescriptorType).

fn input_terminal(id: u8, terminal_type: TerminalType, channels: Channels) -> [u8; 15] {
    let terminal_type: u16 = terminal_type.into();
    let cfg = channels.config();
    [
        ac_descriptor::INPUT_TERMINAL,
        id,
        terminal_type as u8,
        (terminal_type >> 8) as u8,
        0x00, // bAssocTerminal
        CLOCK_SELECTOR_ID,
        channels.count() as u8,
        cfg as u8,
        (cfg >> 8) as u8,
        (cfg >> 16) as u8,
        (cfg >> 24) as u8,
        0x00, // iChannelNames
        0x00,
        0x00, // bmControls
        0x00, // iTerminal
    ]
}

fn output_terminal(id: u8, terminal_type: TerminalType, source_id: u8) -> [u8; 10] {
    let terminal_type: u16 = terminal_type.into();
    [
        ac_descriptor::OUTPUT_TERMINAL,
        id,
        terminal_type as u8,
        (terminal_type >> 8) as u8,
        0x00, // bAssocTerminal
        source_id,
        CLOCK_SELECTOR_ID,
        0x00,
        0x00, // bmControls
        0x00, // iTerminal
    ]
}

/// A Feature Unit descriptor's body for `entries` (the master and each channel).
const fn feature_unit_len(entries: usize) -> usize {
    3 + 4 * entries + 1
}

/// Feature Unit descriptor, with the master's controls first. Empty if there are no controls.
fn feature_unit(id: u8, source_id: u8, controls: &[FeatureUnitControls]) -> Vec<u8, MAX_DESCRIPTOR_BODY> {
    let mut v = Vec::new();
    if controls.is_empty() {
        return v;
    }
    let _ = v.extend_from_slice(&[ac_descriptor::FEATURE_UNIT, id, source_id]);
    for c in controls {
        let mut bits = 0u32;
        if c.contains(FeatureUnitControls::MUTE) {
            bits |= CONTROL_RW as u32;
        }
        if c.contains(FeatureUnitControls::VOLUME) {
            bits |= (CONTROL_RW as u32) << 2;
        }
        let _ = v.extend_from_slice(&bits.to_le_bytes());
    }
    let _ = v.push(0x00); // iFeature
    v
}

fn as_general(terminal_link: u8, channels: Channels) -> [u8; 14] {
    let cfg = channels.config();
    let formats = format_type::Type1::PCM.bits();
    [
        as_descriptor::GENERAL,
        terminal_link,
        0x00, // bmControls
        format_type::I,
        formats as u8,
        (formats >> 8) as u8,
        (formats >> 16) as u8,
        (formats >> 24) as u8,
        channels.count() as u8,
        cfg as u8,
        (cfg >> 8) as u8,
        (cfg >> 16) as u8,
        (cfg >> 24) as u8,
        0x00, // iChannelNames
    ]
}

fn format_type_i(sample_width: SampleWidth) -> [u8; 4] {
    [
        as_descriptor::FORMAT_TYPE,
        format_type::I,
        sample_width as u8,
        sample_width.in_bit() as u8,
    ]
}

/// Lock delay of 8 samples.
fn iso_data_endpoint() -> [u8; 6] {
    [endpoint_descriptor::EP_GENERAL, 0x00, 0x00, 0x02, 0x08, 0x00]
}

/// Audio settings for a feature unit: mute and volume per channel, the master first.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
struct AudioSettings<const N: usize> {
    muted: [bool; N],
    volume_8q8_db: [i16; N],
}

impl<const N: usize> Default for AudioSettings<N> {
    fn default() -> Self {
        AudioSettings {
            muted: [false; N],
            volume_8q8_db: [0; N],
        }
    }
}

struct SharedControl<'d, const N: usize> {
    line_in_settings: CriticalSectionMutex<RefCell<AudioSettings<N>>>,
    line_in_controls: Vec<FeatureUnitControls, N, u8>,
    line_in_volume_range: VolumeRange,
    sample_rates_hz: &'d [u32],
    sample_rate_hz: AtomicU32,
    clock_valid: AtomicBool,
    changed: Signal<CriticalSectionRawMutex, ()>,
}

impl<'d, const N: usize> Default for SharedControl<'d, N> {
    fn default() -> Self {
        SharedControl {
            line_in_settings: CriticalSectionMutex::new(RefCell::new(AudioSettings::default())),
            line_in_controls: Vec::new(),
            line_in_volume_range: VolumeRange::DEFAULT,
            sample_rates_hz: &[],
            sample_rate_hz: AtomicU32::new(0),
            clock_valid: AtomicBool::new(true),
            changed: Signal::new(),
        }
    }
}

struct FeatureUnitRef<'a, const N: usize> {
    settings: &'a CriticalSectionMutex<RefCell<AudioSettings<N>>>,
    controls: &'a [FeatureUnitControls],
    range: VolumeRange,
}

impl<const N: usize> FeatureUnitRef<'_, N> {
    /// Controls for a USB channel number (0 = master). Missing entries have no controls.
    fn controls(&self, channel: u8) -> FeatureUnitControls {
        self.controls
            .get(channel as usize)
            .copied()
            .unwrap_or_else(FeatureUnitControls::empty)
    }
}

/// Control status change monitor.
///
/// Await [`Self::changed`], then read the updated settings. Channels are numbered from 0 in
/// stream order.
pub struct ControlMonitor<'d, const N: usize> {
    shared: &'d SharedControl<'d, N>,
}

impl<'d, const N: usize> ControlMonitor<'d, N> {
    fn volume(
        settings: &CriticalSectionMutex<RefCell<AudioSettings<N>>>,
        controls: &[FeatureUnitControls],
        channel: usize,
    ) -> Option<Volume> {
        // The logical channels start at one (zero is the master channel).
        let index = channel + 1;
        let has = |i: usize| controls.get(i).is_some_and(|c| !c.is_empty());
        if index >= controls.len() || (!has(0) && !has(index)) {
            return None;
        }
        // the two entries only: the lock holds interrupts off
        let (muted, volume) = settings.lock(|x| {
            let s = x.borrow();
            (
                [s.muted[0], s.muted[index]],
                [s.volume_8q8_db[0], s.volume_8q8_db[index]],
            )
        });
        if (0..2).any(|i| muted[i] || volume[i] == VOLUME_SILENCE_8Q8_DB) {
            return Some(Volume::Muted);
        }
        Some(Volume::DeciBel(
            (volume[0] as f32 + volume[1] as f32) / VOLUME_STEPS_PER_DB as f32,
        ))
    }

    /// A line in channel's volume with the master applied. `None` without a Feature Unit, for
    /// a channel past the last, or if neither the channel nor the master has controls.
    pub fn line_in_volume(&self, channel: usize) -> Option<Volume> {
        let s = self.shared;
        Self::volume(&s.line_in_settings, &s.line_in_controls, channel)
    }

    /// Get the sample rate in Hz. Before the host sets one, and again after a bus reset, it is
    /// the first advertised rate.
    pub fn sample_rate_hz(&self) -> u32 {
        self.shared.sample_rate_hz.load(Ordering::Relaxed)
    }

    /// Set the clock validity reported to the host (valid by default). Report the clock as
    /// invalid while it doesn't run at the selected rate, for example during a rate change.
    pub fn set_clock_valid(&self, valid: bool) {
        self.shared.clock_valid.store(valid, Ordering::Relaxed);
    }

    /// Wait for the sample rate, a volume or a mute state to change. Single consumer: await this
    /// from at most one task.
    pub async fn changed(&self) {
        self.shared.changed.wait().await;
    }
}

struct Control<'d, const N: usize> {
    control_interface_number: InterfaceNumber,
    shared: &'d SharedControl<'d, N>,
}

impl<'d, const N: usize> Control<'d, N> {
    fn feature_unit(&self, entity: u8) -> Option<FeatureUnitRef<'d, N>> {
        let s = self.shared;
        match entity {
            IN_FEATURE_UNIT_ID if !s.line_in_controls.is_empty() => Some(FeatureUnitRef {
                settings: &s.line_in_settings,
                controls: &s.line_in_controls,
                range: s.line_in_volume_range,
            }),
            _ => None,
        }
    }

    fn set_request(&mut self, req: Request, data: &[u8]) -> Option<OutResponse> {
        if req.index as u8 != u8::from(self.control_interface_number) {
            return None;
        }
        if req.request != request_code::CUR {
            return Some(OutResponse::Rejected);
        }
        let entity = (req.index >> 8) as u8;
        let channel = req.value as u8;

        match entity {
            CLOCK_SOURCE_ID => {
                if selector(&req) != control_selector::clock_source::SAMPLING_FREQ_CONTROL || data.len() < 4 {
                    return Some(OutResponse::Rejected);
                }
                let rate = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                if !self.shared.sample_rates_hz.contains(&rate) {
                    debug!("Unsupported sample rate {} Hz", rate);
                    return Some(OutResponse::Rejected);
                }
                self.shared.sample_rate_hz.store(rate, Ordering::Relaxed);
                debug!("Set sample rate to {} Hz", rate);
                self.shared.changed.signal(());
                Some(OutResponse::Accepted)
            }
            // There is one input, so pin 1 is the only valid selection.
            CLOCK_SELECTOR_ID => {
                if selector(&req) != control_selector::clock_selector::CLOCK_SELECTOR_CONTROL
                    || data.first() != Some(&1)
                {
                    return Some(OutResponse::Rejected);
                }
                Some(OutResponse::Accepted)
            }
            _ => {
                let Some(fu) = self.feature_unit(entity) else {
                    return Some(OutResponse::Rejected);
                };
                let (control, len) = match selector(&req) {
                    control_selector::feature_unit::MUTE_CONTROL => (FeatureUnitControls::MUTE, 1),
                    control_selector::feature_unit::VOLUME_CONTROL => (FeatureUnitControls::VOLUME, 2),
                    _ => return Some(OutResponse::Rejected),
                };
                if !fu.controls(channel).contains(control) || data.len() < len {
                    return Some(OutResponse::Rejected);
                }
                let accepted = fu.settings.lock(|x| {
                    let mut s = x.borrow_mut();
                    if control == FeatureUnitControls::MUTE {
                        s.muted[channel as usize] = data[0] != 0;
                    } else {
                        let volume = i16::from_le_bytes([data[0], data[1]]);
                        // CUR lies within the advertised range, except silence, which is always accepted.
                        if volume != VOLUME_SILENCE_8Q8_DB && !fu.range.contains_8q8(volume) {
                            return false;
                        }
                        s.volume_8q8_db[channel as usize] = volume;
                    }
                    true
                });
                if !accepted {
                    return Some(OutResponse::Rejected);
                }
                self.shared.changed.signal(());
                Some(OutResponse::Accepted)
            }
        }
    }

    fn get_request<'r>(&'r mut self, req: Request, buf: &'r mut [u8]) -> Option<InResponse<'r>> {
        if req.index as u8 != u8::from(self.control_interface_number) {
            return None;
        }
        let entity = (req.index >> 8) as u8;
        let channel = req.value as u8;

        match (entity, req.request, selector(&req)) {
            (CLOCK_SOURCE_ID, request_code::CUR, control_selector::clock_source::SAMPLING_FREQ_CONTROL)
                if buf.len() >= 4 =>
            {
                buf[..4].copy_from_slice(&self.shared.sample_rate_hz.load(Ordering::Relaxed).to_le_bytes());
                Some(InResponse::Accepted(&buf[..4]))
            }
            (CLOCK_SOURCE_ID, request_code::CUR, control_selector::clock_source::CLOCK_VALID_CONTROL)
                if !buf.is_empty() =>
            {
                buf[0] = self.shared.clock_valid.load(Ordering::Relaxed) as u8;
                Some(InResponse::Accepted(&buf[..1]))
            }
            (CLOCK_SOURCE_ID, request_code::RANGE, control_selector::clock_source::SAMPLING_FREQ_CONTROL) => {
                let rates = self.shared.sample_rates_hz;
                let len = 2 + 12 * rates.len();
                if buf.len() < len {
                    return Some(InResponse::Rejected);
                }
                buf[..2].copy_from_slice(&(rates.len() as u16).to_le_bytes());
                // Sub-ranges in ascending order, whatever the configured order.
                let mut sorted = [0u32; MAX_SAMPLE_RATE_COUNT];
                let sorted = &mut sorted[..rates.len()];
                sorted.copy_from_slice(rates);
                sorted.sort_unstable();
                for (i, &rate) in sorted.iter().enumerate() {
                    let sub = &mut buf[2 + 12 * i..2 + 12 * (i + 1)];
                    sub[..4].copy_from_slice(&rate.to_le_bytes()); // dMIN
                    sub[4..8].copy_from_slice(&rate.to_le_bytes()); // dMAX
                    sub[8..].copy_from_slice(&0u32.to_le_bytes()); // dRES
                }
                Some(InResponse::Accepted(&buf[..len]))
            }
            (CLOCK_SELECTOR_ID, request_code::CUR, control_selector::clock_selector::CLOCK_SELECTOR_CONTROL)
                if !buf.is_empty() =>
            {
                buf[0] = 1;
                Some(InResponse::Accepted(&buf[..1]))
            }
            (CLOCK_SOURCE_ID | CLOCK_SELECTOR_ID, _, _) => Some(InResponse::Rejected),
            _ => {
                let Some(fu) = self.feature_unit(entity) else {
                    return Some(InResponse::Rejected);
                };
                // a channel without controls (past the last, too) is rejected below
                let controls = fu.controls(channel);
                if controls.is_empty() {
                    return Some(InResponse::Rejected);
                }
                let (muted, volume) = fu.settings.lock(|x| {
                    let s = x.borrow();
                    (s.muted[channel as usize], s.volume_8q8_db[channel as usize])
                });
                match (req.request, selector(&req)) {
                    (request_code::CUR, control_selector::feature_unit::MUTE_CONTROL)
                        if controls.contains(FeatureUnitControls::MUTE) && !buf.is_empty() =>
                    {
                        buf[0] = muted as u8;
                        Some(InResponse::Accepted(&buf[..1]))
                    }
                    (request_code::CUR, control_selector::feature_unit::VOLUME_CONTROL)
                        if controls.contains(FeatureUnitControls::VOLUME) && buf.len() >= 2 =>
                    {
                        buf[..2].copy_from_slice(&volume.to_le_bytes());
                        Some(InResponse::Accepted(&buf[..2]))
                    }
                    // One sub-range: MIN, MAX, RES.
                    (request_code::RANGE, control_selector::feature_unit::VOLUME_CONTROL)
                        if controls.contains(FeatureUnitControls::VOLUME) && buf.len() >= 8 =>
                    {
                        buf[..2].copy_from_slice(&1u16.to_le_bytes());
                        let r = fu.range;
                        buf[2..4].copy_from_slice(&(r.min_db as i16 * VOLUME_STEPS_PER_DB).to_le_bytes());
                        buf[4..6].copy_from_slice(&(r.max_db as i16 * VOLUME_STEPS_PER_DB).to_le_bytes());
                        buf[6..8].copy_from_slice(&(r.res_db as i16 * VOLUME_STEPS_PER_DB).to_le_bytes());
                        Some(InResponse::Accepted(&buf[..8]))
                    }
                    _ => Some(InResponse::Rejected),
                }
            }
        }
    }
}

impl<'d, const N: usize> Handler for Control<'d, N> {
    fn reset(&mut self) {
        // Volume and mute stay as they are: the device may keep them itself (a front panel,
        // settings in flash), and the host reads them back after enumeration.
        let s = self.shared;
        if let Some(&rate) = s.sample_rates_hz.first() {
            s.sample_rate_hz.store(rate, Ordering::Relaxed);
        }
        s.changed.signal(());
    }

    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        match (req.request_type, req.recipient) {
            (RequestType::Class, Recipient::Interface) => self.get_request(req, buf),
            _ => None,
        }
    }

    fn control_out(&mut self, req: control::Request, data: &[u8]) -> Option<OutResponse> {
        match (req.request_type, req.recipient) {
            (RequestType::Class, Recipient::Interface) => self.set_request(req, data),
            _ => None,
        }
    }
}
