//! Host driver for USB hubs.
#![allow(missing_docs)]
//!
//! Handles the deferred bus reset and port state/speed detection required for hub enumeration.
//! Requires the USB driver to support Interrupt IN pipes.

use core::num::NonZeroU8;
use core::ops::Deref;

use bitflags::bitflags;
use embassy_time::Timer;
use embassy_usb_driver::host::{HostError, SplitInfo, SplitSpeed, TimeoutConfig, UsbHostAllocator, UsbPipe, pipe};
use embassy_usb_driver::{Direction, EndpointInfo, EndpointInterval, EndpointType, Speed};

use crate::control::Request;
use crate::host::class::ClassMatch;
use crate::host::control::{ControlPipeExt, ControlType, Recipient, RequestType, SetupPacket};
use crate::host::descriptor::{
    ClassCode, DEFAULT_MAX_DESCRIPTOR_SIZE, DescriptorError, InterfaceDescriptor, USBDescriptor,
    VariableSizeDescriptor, WritableDescriptor,
};
use crate::host::handler::{BusRoute, EnumerationInfo, HandlerEvent, RegisterError};
use crate::host::{BusHandle, EnumerationError};
use crate::{DEVICE_DEBOUNCE_STABLE, DEVICE_DEBOUNCE_TIMEOUT};

/// Matcher for the standard hub interface class.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct HubMatcher;

impl ClassMatch for HubMatcher {
    const NAME: &'static str = "HUB";
    const CODE: Option<ClassCode> = Some(ClassCode::new(0x09, 0, 0));

    fn matches(iface: &InterfaceDescriptor) -> bool {
        iface.interface_class == 0x09
    }
}

/// How many times a port is polled for `ENABLED` after a reset before
/// enumeration gives up waiting and proceeds with the speed it has.
const PORT_ENABLE_POLLS: u32 = 10;

/// Milliseconds between those polls.
const PORT_ENABLE_POLL_MS: u64 = 10;

pub struct HubHandler<'d, A: UsbHostAllocator<'d>, const MAX_PORTS: usize> {
    bus: BusHandle<'d, A>,
    interrupt_channel: A::Pipe<pipe::Interrupt, pipe::In>,
    control_channel: A::Pipe<pipe::Control, pipe::InOut>,
    desc: HubDescriptor,
    device_address: u8,
    device_lut: [Option<NonZeroU8>; MAX_PORTS],
    fast_reconnect_port: Option<u8>,
    /// Port being debounced, so a dropped `wait_for_event` can resume it.
    debouncing_port: Option<u8>,
    route: BusRoute,
}

#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HubEvent {
    DeviceDetected { port: u8, speed: Speed },
    DeviceRemoved { address: Option<NonZeroU8>, port: u8 },
}

impl<'d, A: UsbHostAllocator<'d>, const MAX_PORTS: usize> HubHandler<'d, A, MAX_PORTS> {
    /// Attempt to register a hub handler for the given device.
    pub async fn try_register(bus: &BusHandle<'d, A>, enum_info: &EnumerationInfo) -> Result<Self, RegisterError> {
        let ls_over_fs = matches!(enum_info.split(), Some(s) if s.device_speed() == SplitSpeed::Low);
        let mut control_channel = bus.alloc_pipe::<pipe::Control, pipe::InOut>(
            enum_info.device_address,
            &EndpointInfo::new(
                0.into(),
                EndpointType::Control,
                enum_info
                    .device_desc
                    .max_packet_size0
                    .min(if ls_over_fs { 8 } else { 64 }) as u16,
                EndpointInterval::NONE,
            ),
            enum_info.split(),
        )?;

        let mut cfg_desc_buf = [0u8; DEFAULT_MAX_DESCRIPTOR_SIZE];
        let configuration = enum_info
            .active_config_or_set_default(&mut control_channel, &mut cfg_desc_buf)
            .await?;

        let iface = configuration
            .iter_interface()
            .find(|v| {
                matches!(
                    v.deref(),
                    InterfaceDescriptor {
                        interface_class: 0x09,
                        interface_subclass: 0x0,
                        // Match a protocol of either 0x00 or 0x01. Per USB 2.0
                        // §11.23.1 a full-speed hub and a high-speed hub with a
                        // single transaction translator both report 0x00 here,
                        // while a hub with multiple TTs instead exposes two
                        // alternate settings: 0x01 for single-TT operation on
                        // alt 0, and 0x02 for multi-TT operation on alt 1. So
                        // accepting 0x00 alone rejects every multi-TT hub.
                        //
                        // 0x02 is deliberately not matched. Alt 0 is the setting
                        // the hub is already in, as this driver issues no
                        // SET_INTERFACE, so matching 0x02 would take endpoints
                        // from a setting the device is not using. Driving a
                        // multi-TT hub in multi-TT mode, for more full/low-speed
                        // bandwidth across its ports, would need that request.
                        interface_protocol: 0x00 | 0x01,
                        ..
                    }
                )
            })
            .ok_or(RegisterError::NoSupportedInterface)?;

        let interrupt_ep = iface
            .iter_endpoints()
            .find(|v| v.ep_type() == EndpointType::Interrupt && v.ep_dir() == Direction::In)
            .ok_or(RegisterError::NoSupportedInterface)?;

        let interrupt_channel = bus.alloc_pipe::<pipe::Interrupt, pipe::In>(
            enum_info.device_address,
            &interrupt_ep.endpoint_info(enum_info.speed()),
            enum_info.split(),
        )?;

        // Hub requests like SET_FEATURE(PORT_RESET / PORT_POWER) can hold STATUS NAK longer than
        // the default 50 ms no-data timeout (USB 2.0 §9.2.6.4 allows up to 500 ms / 5 s).
        let mut timeout = TimeoutConfig::default();
        timeout.no_data_timeout = core::time::Duration::from_millis(500);
        control_channel.set_timeout(timeout);

        let desc = crate::host::handler::retry_descriptor(async || {
            control_channel
                .request_descriptor::<HubDescriptor, { HubDescriptor::BUF_SIZE }>(0, true)
                .await
        })
        .await?;

        let mut hub = HubHandler {
            bus: bus.clone(),
            interrupt_channel,
            control_channel,
            desc,
            device_address: enum_info.device_address,
            device_lut: [None; MAX_PORTS],
            fast_reconnect_port: None,
            debouncing_port: None,
            route: enum_info.route,
        };

        for port in 0..hub.desc.port_num {
            hub.port_feature(true, PortFeature::Power, port, 0).await?;
        }
        Timer::after_millis(hub.desc.power_on_delay as u64 * 2).await;

        Ok(hub)
    }

    /// Wait for a hub port status change event.
    pub async fn wait_for_event(&mut self) -> Result<HandlerEvent<HubEvent>, HostError> {
        if let Some(port) = self.debouncing_port.take()
            && let Some(speed) = self.debounce_port(port).await?
        {
            return Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { port, speed }));
        }
        loop {
            // 1 hub + maximum of 255 ports (USB 2.0 Spec 11.12.3 and 11.23.2.1)
            let mut buf = [0u8; (1 + 255) / u8::BITS as usize];
            let slice = &mut buf[..(self.desc.port_num as usize / 8) + 1];
            // Fast path - device disconnected and reconnected between polls
            match self.fast_reconnect_port.take() {
                Some(port) => {
                    // Forge a status change for the port, avoiding polling interrupt ep
                    slice[(port as usize + 1) / 8] |= 1 << ((port as usize + 1) % 8)
                }
                None => {
                    self.interrupt_channel.request_in(slice).await?;
                }
            }

            let mut hub_changes = HubInterrupt(slice);
            if hub_changes.take_hub_change() {
                trace!("HUB {}: hub changed, requesting status", self.device_address);

                let (status, mut change) = self.get_hub_status().await?;
                debug!(
                    "HUB {}: hub status: {:?} change: {:?}",
                    self.device_address, status, change
                );

                if change.contains(HubStatusChange::LOCAL_POWER) {
                    change.toggle(HubStatusChange::LOCAL_POWER);
                    self.hub_feature(false, HubFeature::ChangeHubLocalPower).await?;
                }

                if change.contains(HubStatusChange::OVERCURRENT) {
                    change.toggle(HubStatusChange::OVERCURRENT);
                    self.hub_feature(false, HubFeature::ChangeHubOverCurrent).await?;
                    warn!("HUB {}: hub over-current", self.device_address);
                }

                if !change.is_empty() {
                    return Err(HostError::Other("Unhandled hub status change"));
                }
            }
            while let Some(port) = hub_changes.take_port_change() {
                trace!("HUB {}: port {} changed, requesting status", self.device_address, port);

                let (status, mut change) = self.get_port_status(port).await?;
                debug!(
                    "HUB {}: port {} status: {:?} change: {:?}",
                    self.device_address, port, status, change
                );

                if change.contains(PortStatusChange::RESET) {
                    change.toggle(PortStatusChange::RESET);
                    self.port_feature(false, PortFeature::ChangeReset, port, 0).await?;
                }

                if change.contains(PortStatusChange::ENABLE) {
                    change.toggle(PortStatusChange::ENABLE);
                    self.port_feature(false, PortFeature::ChangeEnable, port, 0).await?;
                }

                if change.contains(PortStatusChange::SUSPEND) {
                    change.toggle(PortStatusChange::SUSPEND);
                    self.port_feature(false, PortFeature::ChangeSuspend, port, 0).await?;
                }

                if change.contains(PortStatusChange::OVERCURRENT) {
                    change.toggle(PortStatusChange::OVERCURRENT);
                    self.port_feature(false, PortFeature::ChangeOverCurrent, port, 0)
                        .await?;
                    warn!("HUB {}: over-current on port {}", self.device_address, port);
                }

                if change.contains(PortStatusChange::CONNECT) {
                    change.toggle(PortStatusChange::CONNECT);
                    let connected = status.contains(PortStatus::CONNECTED);
                    if connected && let Some(address) = self.device_lut.get_mut(port as usize).and_then(|v| v.take()) {
                        // The device disconnected and reconnected between two polls.
                        // Report removal and prime fast path to report reconnect on next poll.
                        self.fast_reconnect_port = Some(port);
                        self.bus.free_address(address.get());
                        return Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceRemoved {
                            address: Some(address),
                            port,
                        }));
                    }
                    self.port_feature(false, PortFeature::ChangeConnection, port, 0).await?;
                    match connected {
                        true => {
                            let Some(speed) = self.debounce_port(port).await? else {
                                continue;
                            };
                            debug!(
                                "HUB {}: Device connected to port {} at {:?}",
                                self.device_address, port, speed
                            );
                            return Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { port, speed }));
                        }
                        false => {
                            debug!("HUB {}: Device disconnected from port {}", self.device_address, port);
                            let address = self.device_lut.get_mut(port as usize).and_then(|v| v.take());
                            if let Some(address) = address {
                                self.bus.free_address(address.get());
                            }
                            return Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceRemoved { address, port }));
                        }
                    }
                }

                if !change.is_empty() {
                    return Err(HostError::Other("Unhandled port status change"));
                }
            }
        }
    }

    async fn hub_feature(&mut self, set: bool, feature: HubFeature) -> Result<(), HostError> {
        let setup = SetupPacket {
            request_type: RequestType {
                direction: Direction::Out,
                control_type: ControlType::Class,
                recipient: Recipient::Device,
            },
            request: if set {
                Request::SET_FEATURE
            } else {
                Request::CLEAR_FEATURE
            },
            value: feature as u16,
            index: 0,
            length: 0,
        };
        self.control_channel.control_out(&setup.to_bytes(), &[]).await?;
        Ok(())
    }

    async fn get_hub_status(&mut self) -> Result<(HubStatus, HubStatusChange), HostError> {
        let setup = SetupPacket {
            request_type: RequestType {
                direction: Direction::In,
                control_type: ControlType::Class,
                recipient: Recipient::Device,
            },
            request: Request::GET_STATUS,
            value: 0,
            index: 0,
            length: 4,
        };
        let mut buf = [0u8; 4];
        self.control_channel.control_in(&setup.to_bytes(), &mut buf).await?;
        Ok((
            HubStatus::from_bits_truncate(u16::from_le_bytes(buf[..2].try_into().unwrap())),
            HubStatusChange::from_bits_truncate(u16::from_le_bytes(buf[2..].try_into().unwrap())),
        ))
    }

    /// Reset a port and enumerate the device attached to it.
    ///
    /// `port` and `speed` are the 0-based port index and device speed as
    /// reported by [`HubEvent::DeviceDetected`]. Enumeration uses the
    /// [`BusHandle`] the hub was registered with.
    ///
    /// Returns the [`EnumerationInfo`] for the device and bytes written
    /// to `config_buffer`.
    ///
    /// The route included in the [`EnumerationInfo`] is computed per
    /// USB 2.0 §11.14:
    ///
    /// - If this hub is itself reached through a split transaction (e.g. a
    ///   full-speed hub behind a high-speed hub's Transaction Translator),
    ///   the child inherits the parent's TT address and port, with the
    ///   `device_speed` updated to match the attached device. This is
    ///   correct because the topmost high-speed hub in the chain owns the TT
    ///   that services the entire subtree below it.
    /// - Otherwise, if this hub introduces a speed mismatch with the child
    ///   (HS hub with an LS/FS child, or FS hub with an LS child, where the
    ///   latter uses the legacy `PRE` prefix on full-speed buses), a new
    ///   [`SplitInfo`] is constructed pointing at this hub.
    /// - Otherwise the child is reached directly at its native speed.
    pub async fn enumerate_port(
        &mut self,
        config_buffer: &mut [u8],
        port: u8,
        speed: Speed,
    ) -> Result<(EnumerationInfo, usize), EnumerationError> {
        self.port_feature(true, PortFeature::Reset, port, 0).await?;
        // USB 2.0 §7.1.7.5: TDRSTR ≥ 10 ms. Match the 50 ms margin used in similar drivers.
        Timer::after_millis(50).await;
        self.port_feature(false, PortFeature::ChangeReset, port, 0).await?;

        // Re-read the port now that it has been reset, and route on *this*
        // speed rather than the caller's.
        //
        // The speed passed in was sampled when the device was detected,
        // which is before the reset, and at that point it is not final. A
        // hub tells low from full speed by which line carries the pull-up,
        // so those two are known at connect — but high speed is only
        // established by the reset handshake, and until that completes the
        // hub reports a high-speed device as full speed (USB 2.0 §11.8.2,
        // §11.24.2.7.1).
        //
        // Routing on the stale value sends every high-speed device behind a
        // hub through the parent's transaction translator as if it were
        // full speed. The device answers at 480 Mbit/s to a split
        // transaction never meant for it, and the transfer fails with a
        // transaction error that names nothing useful.
        let speed = {
            let mut speed = speed;
            for _ in 0..PORT_ENABLE_POLLS {
                let (status, _) = self.get_port_status(port).await?;
                if status.contains(PortStatus::ENABLED) {
                    speed = status.into();
                    break;
                }
                Timer::after_millis(PORT_ENABLE_POLL_MS).await;
            }
            speed
        };

        let route = match self.route.split() {
            Some(parent_split) => match speed {
                Speed::Low => BusRoute::Translated(SplitInfo::new(
                    parent_split.hub_addr(),
                    parent_split.port(),
                    SplitSpeed::Low,
                )),
                Speed::Full => BusRoute::Translated(SplitInfo::new(
                    parent_split.hub_addr(),
                    parent_split.port(),
                    SplitSpeed::Full,
                )),
                _ => BusRoute::Direct(speed),
            },
            None => {
                let split_speed = match (speed, self.route.device_speed()) {
                    (Speed::Low, Speed::Full | Speed::High) => Some(SplitSpeed::Low),
                    (Speed::Full, Speed::High) => Some(SplitSpeed::Full),
                    _ => None,
                };
                match split_speed {
                    Some(ss) => BusRoute::Translated(SplitInfo::new(self.device_address, port + 1, ss)),
                    None => BusRoute::Direct(speed),
                }
            }
        };

        let (info, config_len) = self.bus.enumerate(route, config_buffer).await?;
        self.bus.state().set_parent(info.device_address, self.device_address);

        // Store the device address in the LUT for later retrieval on disconnect.
        // A hub may report more ports than MAX_PORTS; devices on the excess
        // ports still enumerate, but their [`HubEvent::DeviceRemoved`] carries
        // no address (the caller cannot free it).
        if let Some(device_ref) = self.device_lut.get_mut(port as usize) {
            *device_ref = NonZeroU8::new(info.device_address);
        }

        Ok((info, config_len))
    }

    /// Debounce `port` connection, waiting to ensure stable. Returns `None` if the device went away.
    async fn debounce_port(&mut self, port: u8) -> Result<Option<Speed>, HostError> {
        self.debouncing_port = Some(port);
        let mut elapsed = 0;
        let speed = loop {
            Timer::after_millis(DEVICE_DEBOUNCE_STABLE).await;
            elapsed += DEVICE_DEBOUNCE_STABLE;

            // The change bit latches glitches since it was last cleared.
            let (status, change) = self.get_port_status(port).await?;
            if !status.contains(PortStatus::CONNECTED) {
                break None;
            }
            if !change.contains(PortStatusChange::CONNECT) || elapsed >= DEVICE_DEBOUNCE_TIMEOUT {
                break Some(status.into());
            }
            self.port_feature(false, PortFeature::ChangeConnection, port, 0).await?;
        };
        self.port_feature(false, PortFeature::ChangeConnection, port, 0).await?;
        self.debouncing_port = None;
        Ok(speed)
    }

    pub async fn set_port_power(&mut self, port: u8, on: bool) -> Result<(), HostError> {
        self.port_feature(on, PortFeature::Power, port, 0).await
    }

    async fn port_feature(&mut self, set: bool, feature: PortFeature, port: u8, selector: u8) -> Result<(), HostError> {
        let setup = SetupPacket {
            request_type: RequestType {
                direction: Direction::Out,
                control_type: ControlType::Class,
                recipient: Recipient::Other,
            },
            request: if set {
                Request::SET_FEATURE
            } else {
                Request::CLEAR_FEATURE
            },
            value: feature as u16,
            index: ((selector as u16) << 8) | (port + 1) as u16,
            length: 0,
        };
        self.control_channel.control_out(&setup.to_bytes(), &[]).await?;
        Ok(())
    }

    async fn get_port_status(&mut self, port: u8) -> Result<(PortStatus, PortStatusChange), HostError> {
        let setup = SetupPacket {
            request_type: RequestType {
                direction: Direction::In,
                control_type: ControlType::Class,
                recipient: Recipient::Other,
            },
            request: Request::GET_STATUS,
            value: 0,
            index: (port + 1) as u16,
            length: 4,
        };
        let mut buf = [0u8; 4];
        self.control_channel.control_in(&setup.to_bytes(), &mut buf).await?;
        Ok((
            PortStatus::from_bits_truncate(u16::from_le_bytes(buf[..2].try_into().unwrap())),
            PortStatusChange::from_bits_truncate(u16::from_le_bytes(buf[2..].try_into().unwrap())),
        ))
    }
}

/// Helper to interpret the data of the interrupt channel.
struct HubInterrupt<'a>(&'a mut [u8]);

impl HubInterrupt<'_> {
    /// Returns `true` if the hub has a status change, consuming it.
    /// Returns `false` if the hub does not have a status change.
    fn take_hub_change(&mut self) -> bool {
        let mut hub_change = false;
        // The hub is in idx 0 bit 0.
        if let Some(b) = self.0.get_mut(0)
            && *b & 1 != 0
        {
            *b &= !1;
            hub_change = true;
        }
        hub_change
    }
    /// Returns the 0-based port number of the first port that has a status change, consuming it.
    /// Returns `None` if no port has a status change.
    ///
    /// ### Panic
    /// Panics if the hub status change has not been taken.
    fn take_port_change(&mut self) -> Option<u8> {
        self.0
            .iter_mut()
            .enumerate()
            .find(|(_, v)| v.trailing_zeros() < u8::BITS)
            .map(|(idx, v)| {
                let bit = v.trailing_zeros() as usize;
                if idx == 0 && bit == 0 {
                    panic!("the hub change must be taken before a port change is taken");
                }
                *v &= !(1 << bit);
                // The first port is in idx 0 bit 1.
                // This code starts port numbers at 0, so it needs a `- 1`.
                // On the other hand, the usb spec starts port numbers at 1,
                // so this number will be increased by 1 for `SetupPacket`.
                (bit + idx * 8 - 1) as u8
            })
    }
}

/// USB Hub class descriptor (USB 2.0 §11.23.2.1)
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HubDescriptor {
    /// Number of ports.
    pub port_num: u8,
    /// Characteristics bitmap.
    pub characteristics: u16,
    /// Power-on delay in units of 2ms.
    pub power_on_delay: u8,
    /// Maximum current requirements of the hub.
    pub max_current: u8,
    /// Device removable bitmap (variable size).
    ///
    /// Meaning of bit values:
    /// - 0 if the device is removable
    /// - 1 if the device is not removable
    ///
    /// Bit 0 is reserved.
    pub device_removable: [u8; 32],
    /// Port power control mask bitmap (variable size).
    ///
    /// All bits should be 1 for compatibility with USB 1.0 code.
    pub port_power_ctrl_mask: [u8; 32],
}

/// Size in bytes of the bitmaps of a hub descriptor for a hub with `port_num` ports.
///
/// Bit 0 is reserved and bit n is port n (USB 2.0 §11.23.2.1), so there are `port_num + 1` bits.
const fn bitmap_len(port_num: u8) -> usize {
    (port_num as usize + 1).div_ceil(u8::BITS as usize)
}

impl HubDescriptor {
    /// Current size of (device_removable)[Self::device_removable] and (port_power_ctrl_mask)[Self::port_power_ctrl_mask].
    pub fn variable_bitmap_size(&self) -> usize {
        bitmap_len(self.port_num)
    }
}

impl VariableSizeDescriptor for HubDescriptor {
    const MIN_LEN: u8 = 7 + 2 * bitmap_len(0) as u8;
    const MAX_LEN: u8 = 7 + 2 * bitmap_len(255) as u8;

    /// Matches length with the number of ports.
    fn match_bytes_len(bytes: &[u8]) -> bool {
        if bytes.len() < 3 {
            return false;
        }
        let len = bytes[0] as usize;
        let port_num = bytes[2] as usize;
        len == 7 + 2 * bitmap_len(port_num as u8)
    }
}

impl USBDescriptor for HubDescriptor {
    const BUF_SIZE: usize = Self::MAX_LEN as usize;
    const DESC_TYPE: u8 = 0x29;
    type Error = DescriptorError;

    fn try_from_bytes(bytes: &[u8]) -> Result<Self, Self::Error> {
        Self::match_bytes(bytes)?;
        let port_num = bytes[2];
        let n = bitmap_len(port_num);
        let mut device_removable = [0u8; _];
        let mut port_power_ctrl_mask = [0u8; _];
        if let Some(data) = bytes.get(7..) {
            device_removable[..n]
                .iter_mut()
                .zip(data.iter())
                .for_each(|(v, d)| *v = *d);
        }
        if let Some(data) = bytes.get(7 + n..) {
            port_power_ctrl_mask[..n]
                .iter_mut()
                .zip(data.iter())
                .for_each(|(v, d)| *v = *d);
        }
        Ok(Self {
            port_num,
            characteristics: u16::from_le_bytes([bytes[3], bytes[4]]),
            power_on_delay: bytes[5],
            max_current: bytes[6],
            device_removable,
            port_power_ctrl_mask,
        })
    }
}

impl WritableDescriptor for HubDescriptor {
    fn write_to_bytes(&self, bytes: &mut [u8]) -> Result<usize, Self::Error> {
        let n = self.variable_bitmap_size();
        Self::prepare_bytes(bytes, (7 + 2 * n) as u8)?;
        bytes[2] = self.port_num;
        [bytes[3], bytes[4]] = self.characteristics.to_le_bytes();
        bytes[5] = self.power_on_delay;
        bytes[6] = self.max_current;
        bytes[7..7 + n].copy_from_slice(&self.device_removable[..n]);
        bytes[7 + n..7 + 2 * n].copy_from_slice(&self.port_power_ctrl_mask[..n]);
        Ok(bytes[0] as usize)
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(u8)]
enum HubFeature {
    ChangeHubLocalPower = 0,
    ChangeHubOverCurrent,
}

bitflags! {
    /// USB 2.0 Spec 11.24.2.6
    #[derive(Debug)]
    struct HubStatus: u16 {
        const LOCAL_POWER = 1 << 0;
        const OVERCURRENT = 1 << 1;
    }
}

bitflags! {
    /// USB 2.0 Spec 11.24.2.6
    #[derive(Debug)]
    struct HubStatusChange: u16 {
        const LOCAL_POWER = 1 << 0;
        const OVERCURRENT = 1 << 1;
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for HubStatus {
    fn format(&self, fmt: defmt::Formatter) {
        defmt::write!(fmt, "HubStatus({=u16:b})", self.bits());
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for HubStatusChange {
    fn format(&self, fmt: defmt::Formatter) {
        defmt::write!(fmt, "HubStatusChange({=u16:b})", self.bits());
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(u8)]
enum PortFeature {
    Connection = 0,
    Enable,
    Suspend,
    OverCurrent,
    Reset,
    Power = 8,
    LowSpeed,
    ChangeConnection = 16,
    ChangeEnable,
    ChangeSuspend,
    ChangeOverCurrent,
    ChangeReset,
    Test,
    Indicator,
}

bitflags! {
    /// USB 2.0 Spec 11.24.2.7.1
    #[derive(Debug)]
    struct PortStatus: u16 {
        const CONNECTED   = 1 << 0;
        const ENABLED     = 1 << 1;
        const SUSPENDED   = 1 << 2;
        const OVERCURRENT = 1 << 3;
        const RESET       = 1 << 4;
        const POWERED     = 1 << 8;
        const LOW_SPEED   = 1 << 9;
        const HIGH_SPEED  = 1 << 10;
        const TEST_MODE   = 1 << 11;
        const INDICATOR_CUSTOM_COLOR = 1 << 12;
    }
}

bitflags! {
    /// USB 2.0 Spec 11.24.2.7.2
    #[derive(Debug)]
    struct PortStatusChange: u16 {
        const CONNECT     = 1 << 0;
        const ENABLE      = 1 << 1;
        const SUSPEND     = 1 << 2;
        const OVERCURRENT = 1 << 3;
        const RESET       = 1 << 4;
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for PortStatus {
    fn format(&self, fmt: defmt::Formatter) {
        defmt::write!(fmt, "PortStatus({=u16:b})", self.bits());
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for PortStatusChange {
    fn format(&self, fmt: defmt::Formatter) {
        defmt::write!(fmt, "PortStatusChange({=u16:b})", self.bits());
    }
}

impl From<PortStatus> for Speed {
    fn from(value: PortStatus) -> Self {
        match (
            value.contains(PortStatus::LOW_SPEED),
            value.contains(PortStatus::HIGH_SPEED),
        ) {
            (true, _) => Speed::Low,
            (false, false) => Speed::Full,
            (false, true) => Speed::High,
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn test_hub_interrupt_0() {
        let mut buf: [u8; _] = [];
        let mut changes = HubInterrupt(&mut buf);
        assert_eq!(changes.take_hub_change(), false);
        assert_eq!(changes.take_port_change(), None);
    }

    #[test]
    fn test_hub_interrupt_1_empty() {
        let mut buf: [u8; _] = [0b0000_0000];
        let mut changes = HubInterrupt(&mut buf);
        assert_eq!(changes.take_hub_change(), false);
        assert_eq!(changes.take_port_change(), None);
    }

    #[test]
    fn test_hub_interrupt_1_hub() {
        let mut buf: [u8; _] = [0b0000_0001];
        let mut changes = HubInterrupt(&mut buf);
        assert_eq!(changes.take_hub_change(), true);
        assert_eq!(changes.take_port_change(), None);
    }

    #[test]
    fn test_hub_interrupt_1_port() {
        let mut buf: [u8; _] = [0b0000_0010];
        let mut changes = HubInterrupt(&mut buf);
        assert_eq!(changes.take_hub_change(), false);
        assert_eq!(changes.take_port_change(), Some(0));
        assert_eq!(changes.take_port_change(), None);
    }

    #[test]
    fn test_hub_interrupt_1_full() {
        let mut buf: [u8; _] = [0b1111_1111];
        let mut changes = HubInterrupt(&mut buf);
        assert_eq!(changes.take_hub_change(), true);
        assert_eq!(changes.take_port_change(), Some(0));
        assert_eq!(changes.take_port_change(), Some(1));
        assert_eq!(changes.take_port_change(), Some(2));
        assert_eq!(changes.take_port_change(), Some(3));
        assert_eq!(changes.take_port_change(), Some(4));
        assert_eq!(changes.take_port_change(), Some(5));
        assert_eq!(changes.take_port_change(), Some(6));
        assert_eq!(changes.take_port_change(), None);
    }

    #[test]
    fn test_hub_interrupt_3_hub_empty_port() {
        let mut buf: [u8; _] = [0b0000_0001, 0b0000_0000, 0b1000_0000];
        let mut changes = HubInterrupt(&mut buf);
        assert_eq!(changes.take_hub_change(), true);
        // empty byte
        assert_eq!(changes.take_port_change(), Some(22));
        assert_eq!(changes.take_port_change(), None);
    }

    #[test]
    fn roundtrip_hub_descriptor() {
        let descriptor = HubDescriptor {
            port_num: 0x11,
            characteristics: 0x2233,
            power_on_delay: 0x44,
            max_current: 0x55,
            device_removable: {
                let mut device_removable = [0u8; _];
                device_removable[0] = 0b1111_1110; // 0x1-0x7
                device_removable[1] = 0b1111_1111; // 0x8-0xf
                device_removable[2] = 0b0000_0011; // 0x10-0x11
                device_removable
            },
            port_power_ctrl_mask: {
                let mut port_power_ctrl_mask = [0u8; _];
                port_power_ctrl_mask[0] = 0b1111_1111; // 0x0-0x7
                port_power_ctrl_mask[1] = 0b1111_1111; // 0x8-0xf
                port_power_ctrl_mask[2] = 0b0000_0011; // 0x10-0x11
                port_power_ctrl_mask
            },
        };
        let mut bytes = [0u8; HubDescriptor::BUF_SIZE];
        assert_eq!(
            descriptor.write_to_bytes(&mut bytes),
            Ok(7 + 2 * 0x11usize.div_ceil(u8::BITS as usize))
        );
        assert_eq!(HubDescriptor::try_from_bytes(&bytes), Ok(descriptor));
    }

    /// The bitmaps have a bit per port plus the reserved bit 0 (USB 2.0 §11.23.2.1),
    /// so an 8 port hub needs 2 bytes for each, not 1.
    #[test]
    fn hub_descriptor_bitmaps_include_reserved_bit() {
        for (port_num, bitmap_len) in [
            (1u8, 1usize),
            (7, 1),
            (8, 2),
            (15, 2),
            (16, 3),
            (31, 4),
            (32, 5),
            (255, 32),
        ] {
            let len = 7 + 2 * bitmap_len;
            let mut bytes = [0u8; HubDescriptor::BUF_SIZE];
            bytes[0] = len as u8;
            bytes[1] = HubDescriptor::DESC_TYPE;
            bytes[2] = port_num;
            // The last port's bit is the last bit of each bitmap.
            let last = 7 + bitmap_len - 1;
            bytes[last] = 0x80 >> (7 - (port_num % 8));
            bytes[last + bitmap_len] = 0x80 >> (7 - (port_num % 8));

            let descriptor = HubDescriptor::try_from_bytes(&bytes[..len]).unwrap();
            assert_eq!(descriptor.variable_bitmap_size(), bitmap_len);
            assert_eq!(descriptor.device_removable[bitmap_len - 1], bytes[last]);
            assert_eq!(descriptor.port_power_ctrl_mask[bitmap_len - 1], bytes[last]);

            let mut written = [0u8; HubDescriptor::BUF_SIZE];
            assert_eq!(descriptor.write_to_bytes(&mut written), Ok(len));
            assert_eq!(written[..len], bytes[..len]);
        }
    }
}
