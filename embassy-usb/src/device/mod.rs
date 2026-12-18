//! USB device stack.

mod builder;
mod descriptor_reader;
pub mod msos;
#[cfg(feature = "high-speed")]
pub(crate) mod other_speed;

#[cfg(any(test, all(feature = "test-utils", not(target_os = "none"))))]
pub mod test_utils;
#[cfg(test)]
mod tests;

use heapless::Vec;

pub use self::builder::{
    Builder, Config, EndpointOptions, FunctionBuilder, InterfaceAltBuilder, InterfaceBuilder, UsbDeviceSpeed,
    UsbVersion,
};
use self::descriptor_reader::foreach_endpoint;
use crate::config::{MAX_HANDLER_COUNT, MAX_INTERFACE_COUNT};
use crate::control::{InResponse, OutResponse, Recipient, Request, RequestType};
use crate::descriptor::{descriptor_type, lang_id};
use crate::driver::{self, Bus, Direction, Driver, EndpointAddress, EndpointType, Event, Speed};
use crate::types::{InterfaceNumber, StringIndex};

/// The global state of the USB device.
///
/// In general class traffic is only possible in the `Configured` state.
#[repr(u8)]
#[derive(PartialEq, Eq, Copy, Clone, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum UsbDeviceState {
    /// The USB device has no power.
    Unpowered,

    /// The USB device is disabled.
    Disabled,

    /// The USB device has just been enabled or reset.
    Default,

    /// The USB device has received an address from the host.
    Addressed,

    /// The USB device has been configured and is fully functional.
    Configured,
}

/// Error returned by [`UsbDevice::remote_wakeup`].
#[derive(PartialEq, Eq, Copy, Clone, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RemoteWakeupError {
    /// The USB device is not suspended, or remote wakeup was not enabled.
    InvalidState,
    /// The underlying driver doesn't support remote wakeup.
    Unsupported,
}

impl From<driver::Unsupported> for RemoteWakeupError {
    fn from(_: driver::Unsupported) -> Self {
        RemoteWakeupError::Unsupported
    }
}

/// The bConfiguration value for the not configured state.
pub const CONFIGURATION_NONE: u8 = 0;

/// The bConfiguration value for the single configuration supported by this device.
pub const CONFIGURATION_VALUE: u8 = 1;

const STRING_INDEX_MANUFACTURER: u8 = 1;
const STRING_INDEX_PRODUCT: u8 = 2;
const STRING_INDEX_SERIAL_NUMBER: u8 = 3;
const STRING_INDEX_CUSTOM_START: u8 = 4;
/// The most bytes a string descriptor can hold: `bLength` is one byte, and UTF-16 code units take two.
const MAX_STRING_DESCRIPTOR_LEN: usize = 254;

/// Handler for device events and control requests.
///
/// All methods are optional callbacks that will be called by
/// [`UsbDevice::run()`](crate::UsbDevice::run)
pub trait Handler {
    /// Called when the USB device has been enabled or disabled.
    fn enabled(&mut self, _enabled: bool) {}

    /// Called after a USB reset after the bus reset sequence is complete.
    fn reset(&mut self) {}

    /// Called when the host has set the address of the device to `addr`.
    fn addressed(&mut self, _addr: u8) {}

    /// Called when the host has enabled or disabled the configuration of the device.
    fn configured(&mut self, _configured: bool) {}

    /// Called when the bus has entered or exited the suspend state.
    fn suspended(&mut self, _suspended: bool) {}

    /// Called when remote wakeup feature is enabled or disabled.
    fn remote_wakeup_enabled(&mut self, _enabled: bool) {}

    /// Called when the host sets the U1 and U2 system exit latencies, in microseconds (USB 3.x).
    fn set_sel(&mut self, _u1_sel: u8, _u1_pel: u8, _u2_sel: u16, _u2_pel: u16) {}

    /// Called when the host sets the isochronous delay, in nanoseconds (USB 3.x).
    fn set_isoch_delay(&mut self, _delay_ns: u16) {}

    /// Called when the host enables or disables device-initiated U1 entry (USB 3.x).
    ///
    /// Return `true` to accept enabling it. If no handler does, the request is rejected. The
    /// return value is ignored when disabling.
    fn u1_enabled(&mut self, _enabled: bool) -> bool {
        false
    }

    /// Called when the host enables or disables device-initiated U2 entry (USB 3.x).
    ///
    /// Return `true` to accept enabling it. If no handler does, the request is rejected. The
    /// return value is ignored when disabling.
    fn u2_enabled(&mut self, _enabled: bool) -> bool {
        false
    }

    /// Called when the host enables or disables Latency Tolerance Messaging (USB 3.x).
    ///
    /// Only sent when [`Config::ltm_capable`](crate::Config::ltm_capable) is set. Return `true` to
    /// accept enabling it. If no handler does, the request is rejected. The return value is ignored
    /// when disabling.
    fn ltm_enabled(&mut self, _enabled: bool) -> bool {
        false
    }

    /// Called when a "set alternate setting" control request is done on the interface.
    fn set_alternate_setting(&mut self, iface: InterfaceNumber, alternate_setting: u8) {
        let _ = iface;
        let _ = alternate_setting;
    }

    /// Called when a control request is received with direction HostToDevice.
    ///
    /// # Arguments
    ///
    /// * `req` - The request from the SETUP packet.
    /// * `data` - The data from the request.
    ///
    /// # Returns
    ///
    /// If you didn't handle this request (for example if it's for the wrong interface), return
    /// `None`. In this case, the USB stack will continue calling the other handlers, to see
    /// if another handles it.
    ///
    /// If you did, return `Some` with either `Accepted` or `Rejected`. This will make the USB stack
    /// respond to the control request, and stop calling other handlers.
    fn control_out(&mut self, req: Request, data: &[u8]) -> Option<OutResponse> {
        let _ = (req, data);
        None
    }

    /// Called when a control request is received with direction DeviceToHost.
    ///
    /// You should write the response somewhere (usually to `buf`, but you may use another buffer
    /// owned by yourself, or a static buffer), then return `InResponse::Accepted(data)`.
    ///
    /// # Arguments
    ///
    /// * `req` - The request from the SETUP packet.
    ///
    /// # Returns
    ///
    /// If you didn't handle this request (for example if it's for the wrong interface), return
    /// `None`. In this case, the USB stack will continue calling the other handlers, to see
    /// if another handles it.
    ///
    /// If you did, return `Some` with either `Accepted` or `Rejected`. This will make the USB stack
    /// respond to the control request, and stop calling other handlers.
    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        let _ = (req, buf);
        None
    }

    /// Called when a GET_DESCRIPTOR STRING control request is received.
    fn get_string(&mut self, index: StringIndex, lang_id: u16) -> Option<&str> {
        let _ = (index, lang_id);
        None
    }

    /// Called when a GET_DESCRIPTOR control request is received, before the
    /// descriptor is sent.
    ///
    /// This is an observer callback: it cannot influence the response.
    /// The default implementation does nothing.
    ///
    /// `descriptor_type` and `index` are the high/low bytes of wValue.
    /// `wlength` is the maximum number of bytes the host is willing to
    /// receive.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// impl Handler for MyHandler {
    ///     fn get_descriptor_requested(&mut self, descriptor_type: u8, _index: u8, wlength: u16) {
    ///         // Log or collect per-request wLength for diagnostics
    ///         if descriptor_type == 3 {
    ///             self.string_wlengths.push(wlength);
    ///         }
    ///     }
    /// }
    /// ```
    fn get_descriptor_requested(&mut self, _descriptor_type: u8, _index: u8, _wlength: u16) {}
}

/// A [`Handler`] that owns one or more USB interfaces.
///
/// The device stack routes interface-recipient control requests only to
/// handlers that claim the addressed interface, and endpoint-recipient
/// requests only to handlers that claim the endpoint.
pub trait InterfaceHandler: Handler {
    /// Return true when this handler owns `iface`.
    fn owns(&self, iface: InterfaceNumber) -> bool;

    /// Return true when this handler owns `ep` for endpoint-recipient requests.
    ///
    /// Most classes do not handle endpoint-recipient requests and can keep the
    /// default `false`.
    fn owns_endpoint(&self, _ep: EndpointAddress) -> bool {
        false
    }
}

/// Error returned by fallible handler registration.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HandlerFull;

impl core::fmt::Display for HandlerFull {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "handler list full")
    }
}

impl core::error::Error for HandlerFull {}

/// Internal storage for raw and routed handlers.
pub(crate) enum HandlerSlot<'d> {
    Raw(&'d mut dyn Handler),
    Routed(RoutedHandler<'d>),
}

impl<'d> HandlerSlot<'d> {
    pub(crate) fn raw(handler: &'d mut dyn Handler) -> Self {
        Self::Raw(handler)
    }

    pub(crate) fn routed(handler: &'d mut dyn InterfaceHandler) -> Self {
        Self::Routed(RoutedHandler { inner: handler })
    }
}

impl<'d> core::ops::Deref for HandlerSlot<'d> {
    type Target = dyn Handler + 'd;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Raw(handler) => &**handler,
            Self::Routed(handler) => handler,
        }
    }
}

impl<'d> core::ops::DerefMut for HandlerSlot<'d> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Raw(handler) => &mut **handler,
            Self::Routed(handler) => handler,
        }
    }
}

pub(crate) struct RoutedHandler<'d> {
    inner: &'d mut dyn InterfaceHandler,
}

impl RoutedHandler<'_> {
    fn owns_request(&self, req: &Request) -> bool {
        match req.recipient {
            Recipient::Interface => self.inner.owns(InterfaceNumber::new(req.index as u8)),
            Recipient::Endpoint => {
                let direction = if req.index & 0x80 != 0 {
                    Direction::In
                } else {
                    Direction::Out
                };
                self.inner
                    .owns_endpoint(EndpointAddress::from_parts((req.index & 0x0f) as usize, direction))
            }
            _ => false,
        }
    }
}

impl Handler for RoutedHandler<'_> {
    fn enabled(&mut self, enabled: bool) {
        self.inner.enabled(enabled)
    }

    fn reset(&mut self) {
        self.inner.reset()
    }

    fn addressed(&mut self, addr: u8) {
        self.inner.addressed(addr)
    }

    fn configured(&mut self, configured: bool) {
        self.inner.configured(configured)
    }

    fn suspended(&mut self, suspended: bool) {
        self.inner.suspended(suspended)
    }

    fn remote_wakeup_enabled(&mut self, enabled: bool) {
        self.inner.remote_wakeup_enabled(enabled)
    }

    fn set_alternate_setting(&mut self, iface: InterfaceNumber, alternate_setting: u8) {
        if self.inner.owns(iface) {
            self.inner.set_alternate_setting(iface, alternate_setting);
        }
    }

    fn control_out(&mut self, req: Request, data: &[u8]) -> Option<OutResponse> {
        if self.owns_request(&req) {
            self.inner.control_out(req, data)
        } else {
            None
        }
    }

    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        if self.owns_request(&req) {
            self.inner.control_in(req, buf)
        } else {
            None
        }
    }

    fn get_string(&mut self, index: StringIndex, lang_id: u16) -> Option<&str> {
        self.inner.get_string(index, lang_id)
    }

    fn get_descriptor_requested(&mut self, descriptor_type: u8, index: u8, wlength: u16) {
        self.inner.get_descriptor_requested(descriptor_type, index, wlength)
    }
}

struct Interface {
    current_alt_setting: u8,
    num_alt_settings: u8,
}

/// A report of the used size of the runtime allocated buffers
#[derive(PartialEq, Eq, Copy, Clone, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct UsbBufferReport {
    /// Number of config descriptor bytes used, including the endpoint fields a high-speed device
    /// keeps for the other speed
    pub config_descriptor_used: usize,
    /// Number of bos descriptor bytes used
    pub bos_descriptor_used: usize,
    /// Number of msos descriptor bytes used
    pub msos_descriptor_used: usize,
    /// Size of the control buffer
    pub control_buffer_size: usize,
}

/// Main struct for the USB device stack.
pub struct UsbDevice<'d, D: Driver<'d>> {
    control_buf: &'d mut [u8],
    bus: D::Bus,
    inner: Inner<'d>,
}

struct Inner<'d> {
    config: Config<'d>,
    device_descriptor: [u8; 18],
    /// The configuration descriptor. A high-speed device keeps it in the form for the speed of the
    /// last bus reset, see [`other_speed`].
    config_descriptor: &'d mut [u8],
    /// The endpoint fields of the configuration descriptor that differ at the other speed.
    #[cfg(feature = "high-speed")]
    other_speed_fields: &'d mut [u8],
    /// true  => `config_descriptor` is FS, `other_speed_fields` is HS.
    /// false => `config_descriptor` is HS, `other_speed_fields` is FS.
    #[cfg(feature = "high-speed")]
    full_speed_fields: bool,
    bos_descriptor: &'d [u8],
    msos_descriptor: crate::msos::MsOsDescriptorSet<'d>,

    device_state: UsbDeviceState,
    speed: Option<Speed>,
    suspended: bool,
    remote_wakeup_enabled: bool,
    #[cfg(feature = "superspeed")]
    u1_enabled: bool,
    #[cfg(feature = "superspeed")]
    u2_enabled: bool,
    #[cfg(feature = "superspeed")]
    ltm_enabled: bool,
    self_powered: bool,

    /// Our device address, or 0 if none.
    address: u8,

    interfaces: Vec<Interface, MAX_INTERFACE_COUNT>,
    handlers: Vec<HandlerSlot<'d>, MAX_HANDLER_COUNT>,
}

enum ControlAction {
    Accept,
    Reject,
    /// SET_ADDRESS needs `Bus::control_accept_set_address()` instead of `Bus::control_accept()`.
    SetAddress,
    SetHalt(EndpointAddress, bool),
    SetEndpoints(Option<InterfaceNumber>),
}

/// Bit identifying an endpoint address in a 32-bit endpoint set.
fn endpoint_bit(addr: EndpointAddress) -> u32 {
    1 << (addr.index() * 2 + usize::from(addr.is_in()))
}

/// Endpoints to enable, disable and clear halt on for one interface or the whole configuration.
/// With no alternate setting selected, disable all affected endpoints.
///
/// An endpoint shared by alternate settings (for example the MIDI 1.0 and 2.0 bulk endpoints)
/// stays enabled if any descriptor in the selected setting references it. Collecting masks
/// before changing endpoints makes this independent of descriptor order and keeps only three
/// `u32`s across the bus awaits instead of a `heapless::Vec` of addresses.
fn endpoint_masks(config_descriptor: &[u8], only: Option<InterfaceNumber>, alt: Option<u8>) -> (u32, u32, u32) {
    let mut enable = 0;
    let mut disable = 0;
    let mut clear = 0;
    foreach_endpoint(config_descriptor, |ep| {
        if only.is_some_and(|iface| iface != ep.interface) {
            return;
        }
        let bit = endpoint_bit(ep.ep_address);
        if alt == Some(ep.interface_alt) {
            enable |= bit;
            if matches!(ep.ep_type, EndpointType::Bulk | EndpointType::Interrupt) {
                clear |= bit;
            }
        } else {
            disable |= bit;
        }
    })
    .unwrap();
    (enable, disable & !enable, clear)
}

/// Remove the lowest set bit of a nonempty [`endpoint_bit`] mask and return its endpoint address.
fn take_endpoint(mask: &mut u32) -> EndpointAddress {
    let bit = mask.trailing_zeros();
    *mask &= *mask - 1;
    EndpointAddress::from_parts(
        (bit / 2) as usize,
        if bit % 2 == 0 { Direction::Out } else { Direction::In },
    )
}

impl<'d, D: Driver<'d>> UsbDevice<'d, D> {
    /// Returns the bus speed negotiated on the most recent USB reset, or `None` if no reset has
    /// occurred since power-on / disable.
    pub fn speed(&self) -> Option<Speed> {
        self.inner.speed
    }

    /// Returns a report of the consumed buffers
    ///
    /// Useful for tuning buffer sizes for actual usage
    pub fn buffer_usage(&self) -> UsbBufferReport {
        UsbBufferReport {
            config_descriptor_used: self.inner.config_descriptor_used(),
            bos_descriptor_used: self.inner.bos_descriptor.len(),
            msos_descriptor_used: self.inner.msos_descriptor.len(),
            control_buffer_size: self.control_buf.len(),
        }
    }

    /// Runs the `UsbDevice` forever.
    ///
    /// This future may leave the bus in an invalid state if it is dropped.
    /// After dropping the future, [`UsbDevice::disable()`] should be called
    /// before calling any other `UsbDevice` methods to fully reset the
    /// peripheral.
    pub async fn run(&mut self) -> ! {
        loop {
            self.handle_event().await;
        }
    }

    /// Runs the `UsbDevice` until the bus is suspended.
    ///
    /// This future may leave the bus in an invalid state if it is dropped.
    /// After dropping the future, [`UsbDevice::disable()`] should be called
    /// before calling any other `UsbDevice` methods to fully reset the
    /// peripheral.
    pub async fn run_until_suspend(&mut self) {
        while !self.inner.suspended {
            self.handle_event().await;
        }
    }

    async fn handle_event(&mut self) {
        match self.bus.poll().await {
            Event::Setup(req) => self.handle_control(req).await,
            evt => self.inner.handle_bus_event(&mut self.bus, evt).await,
        }
    }

    /// Disables the USB peripheral.
    pub async fn disable(&mut self) {
        if self.inner.device_state != UsbDeviceState::Disabled {
            self.bus.disable().await;
            self.inner.reset_features();
            self.inner.set_bus_state(UsbDeviceState::Disabled);
        }
    }

    /// Waits for a resume condition on the USB bus.
    ///
    /// This future is cancel-safe, except that it handles a control request that arrives while it
    /// waits, for example when the `Resume` event was missed. Dropping it in the middle of one
    /// leaves that transfer unfinished until the host sends its next SETUP.
    pub async fn wait_resume(&mut self) {
        while self.inner.suspended {
            self.handle_event().await;
        }
    }

    /// Initiates a device remote wakeup on the USB bus.
    ///
    /// If the bus is not suspended or remote wakeup is not enabled, an error
    /// will be returned.
    ///
    /// This future may leave the bus in an inconsistent state if dropped.
    /// After dropping the future, [`UsbDevice::disable()`] should be called
    /// before calling any other `UsbDevice` methods to fully reset the peripheral.
    pub async fn remote_wakeup(&mut self) -> Result<(), RemoteWakeupError> {
        if self.inner.suspended && self.inner.remote_wakeup_enabled {
            self.bus.remote_wakeup().await?;
            self.inner.set_suspended(false);

            Ok(())
        } else {
            Err(RemoteWakeupError::InvalidState)
        }
    }

    async fn handle_control(&mut self, req: [u8; 8]) {
        let req = Request::parse(&req);

        // Every request sees the configuration descriptor for the current speed. This also
        // undoes the last `OTHER_SPEED_CONFIGURATION` reply, which may not have finished.
        #[cfg(feature = "high-speed")]
        self.inner.config_descriptor_for_current_speed();

        trace!("control request: {:?}", req);

        let req_length = req.length as usize;
        let action = match req.direction {
            Direction::In => {
                let max_packet_size = self.bus.control_max_packet_size();
                let resp_length = self.control_in_length(req_length, max_packet_size);
                match self.inner.handle_control_in(&mut self.bus, req, self.control_buf) {
                    // No data stage: only the status stage, as for an OUT request without data.
                    InResponse::Accepted(_) if resp_length == 0 => ControlAction::Accept,
                    InResponse::Accepted(data) => {
                        let len = data.len().min(resp_length);
                        let needs_zlp = len != resp_length && (len % max_packet_size) == 0;
                        if let Err(e) = self.bus.control_data_in(&data[..len], needs_zlp).await {
                            warn!("control accept_in failed: {:?}", e);
                        }
                        return;
                    }
                    InResponse::Rejected => ControlAction::Reject,
                }
            }
            Direction::Out if req_length > self.control_buf.len() => {
                warn!(
                    "got CONTROL OUT with length {} higher than the control_buf len {}, rejecting.",
                    req_length,
                    self.control_buf.len()
                );
                ControlAction::Reject
            }
            Direction::Out => {
                // SET_ADDRESS and SET_CONFIGURATION have no data stage. Calling `control_data_out`
                // for them would wait for a packet the host never sends.
                let total = if req_length == 0 {
                    0
                } else {
                    match self.bus.control_data_out(&mut self.control_buf[..req_length]).await {
                        Ok(total) => total,
                        Err(e) => {
                            warn!("usb: failed to receive CONTROL OUT data stage: {:?}", e);
                            return;
                        }
                    }
                };

                let data = &self.control_buf[..total];
                #[cfg(feature = "defmt")]
                trace!("  control out data: {:02x}", data);
                #[cfg(not(feature = "defmt"))]
                trace!("  control out data: {:02x?}", data);
                self.inner.handle_control_out(req, data)
            }
        };

        match action {
            ControlAction::Accept => {}
            ControlAction::Reject => return self.bus.control_reject().await,
            ControlAction::SetAddress => return self.bus.control_accept_set_address(self.inner.address).await,
            ControlAction::SetHalt(addr, halt) => self.bus.endpoint_set_stalled(addr, halt).await,
            ControlAction::SetEndpoints(only) => self.inner.set_endpoints(&mut self.bus, only).await,
        }
        self.bus.control_accept().await;
    }

    fn control_in_length(&self, mut resp_length: usize, max_packet_size: usize) -> usize {
        const DEVICE_DESCRIPTOR_LEN: usize = 18;

        // If we don't have an address yet, respond with max 1 packet.
        // The host doesn't know our EP0 max packet size yet, and might assume
        // a full-length packet is a short packet, thinking we're done sending data.
        // See https://github.com/hathach/tinyusb/issues/184
        if self.inner.address == 0 && max_packet_size < DEVICE_DESCRIPTOR_LEN && max_packet_size < resp_length {
            trace!("received control req while not addressed: capping response to 1 packet.");
            resp_length = max_packet_size;
        }

        resp_length
    }
}

// Offers a U1, U2 or LTM enable change to the handlers. Enabling needs one of them to accept.
#[cfg(feature = "superspeed")]
macro_rules! set_link_feature {
    ($self:ident, $name:ident, $enable:expr) => {{
        let enable = $enable;
        let mut accepted = !enable;
        for h in &mut $self.handlers {
            accepted |= h.$name(enable);
        }
        if accepted {
            $self.$name = enable;
            ControlAction::Accept
        } else {
            ControlAction::Reject
        }
    }};
}

impl<'d> Inner<'d> {
    /// Bytes of the configuration descriptor buffer in use.
    fn config_descriptor_used(&self) -> usize {
        #[cfg(feature = "high-speed")]
        return self.config_descriptor.len() + self.other_speed_fields.len();
        #[cfg(not(feature = "high-speed"))]
        return self.config_descriptor.len();
    }

    /// Whether the last bus reset negotiated full (or low) speed.
    #[cfg(feature = "high-speed")]
    fn at_full_speed(&self) -> bool {
        matches!(self.speed, Some(Speed::Low | Speed::Full))
    }

    /// Puts the full-speed (`true`) or high-speed endpoint fields in the configuration descriptor.
    #[cfg(feature = "high-speed")]
    fn set_full_speed_fields(&mut self, full_speed: bool) {
        if self.full_speed_fields != full_speed {
            other_speed::swap(self.config_descriptor, self.other_speed_fields);
            self.full_speed_fields = full_speed;
        }
    }

    /// Makes the configuration descriptor the one for the speed of the last bus reset.
    #[cfg(feature = "high-speed")]
    fn config_descriptor_for_current_speed(&mut self) {
        if self.config.max_speed == UsbDeviceSpeed::High {
            self.set_full_speed_fields(self.at_full_speed());
            self.config_descriptor[1] = descriptor_type::CONFIGURATION;
        }
    }

    fn endpoint_for_request(&self, index: u16) -> Option<(EndpointAddress, EndpointType)> {
        // wIndex contains an endpoint number and direction; all other bits are reserved.
        if index & !0x8f != 0 {
            return None;
        }
        if !matches!(
            self.device_state,
            UsbDeviceState::Addressed | UsbDeviceState::Configured
        ) {
            return None;
        }

        let address = EndpointAddress::from(index as u8);
        // The default control pipe is not part of an interface descriptor. Accept either direction.
        if address.index() == 0 {
            return Some((address, EndpointType::Control));
        }
        if self.device_state != UsbDeviceState::Configured {
            return None;
        }

        let mut endpoint = None;
        foreach_endpoint(self.config_descriptor, |ep| {
            if ep.configuration == CONFIGURATION_VALUE
                && ep.ep_address == address
                && self.interfaces[ep.interface.0 as usize].current_alt_setting == ep.interface_alt
            {
                endpoint = Some((ep.ep_address, ep.ep_type));
            }
        })
        .unwrap();
        endpoint
    }

    /// Interface named by a standard request, when one may be addressed.
    ///
    /// USB 2.0 §9.3.4 reserves the high byte of an interface `wIndex`.
    /// §9.4.4, §9.4.5 and §9.4.10 make these requests a Request Error until
    /// the device is configured.
    fn configured_interface(&self, index: u16) -> Option<InterfaceNumber> {
        if self.device_state != UsbDeviceState::Configured || index > u8::MAX as u16 {
            return None;
        }
        let number = InterfaceNumber::new(index as u8);
        self.interfaces.get(number.0 as usize).map(|_| number)
    }

    /// Apply the selected alternate settings. `only` limits SET_INTERFACE to one interface.
    ///
    /// USB 2.0 §9.1.1.5 and §9.4.5: SET_CONFIGURATION and SET_INTERFACE clear halt and
    /// reset the data toggle to DATA0 on affected bulk and interrupt endpoints, even
    /// when the host selects the setting already in use.
    async fn set_endpoints(&mut self, bus: &mut impl Bus, only: Option<InterfaceNumber>) {
        let configured = self.device_state == UsbDeviceState::Configured;
        let setting = only.map_or(0, |iface| self.interfaces[iface.0 as usize].current_alt_setting);
        let (mut enable, mut disable, mut clear) =
            endpoint_masks(self.config_descriptor, only, configured.then_some(setting));

        while enable != 0 || disable != 0 {
            let enabled = enable != 0;
            let addr = take_endpoint(if enabled { &mut enable } else { &mut disable });
            bus.endpoint_set_enabled(addr, enabled).await;
        }
        // Clear halt after enabling the endpoints so the driver also resets the data toggle.
        while clear != 0 {
            bus.endpoint_set_stalled(take_endpoint(&mut clear), false).await;
        }

        // Notify handlers after the endpoint changes are complete.
        for h in &mut self.handlers {
            if let Some(iface) = only {
                h.set_alternate_setting(iface, setting);
            } else {
                h.configured(configured);
            }
        }
    }

    fn set_bus_state(&mut self, state: UsbDeviceState) {
        self.device_state = state;
        let enabled = state == UsbDeviceState::Default;
        if !enabled {
            self.speed = None;
        }
        for h in &mut self.handlers {
            h.enabled(enabled);
        }
    }

    fn set_suspended(&mut self, suspended: bool) {
        self.suspended = suspended;
        for h in &mut self.handlers {
            h.suspended(suspended);
        }
    }

    fn reset_features(&mut self) {
        self.suspended = false;
        self.remote_wakeup_enabled = false;
        #[cfg(feature = "superspeed")]
        {
            self.u1_enabled = false;
            self.u2_enabled = false;
            self.ltm_enabled = false;
        }
    }

    /// Return every interface to alternate setting zero. Notify handlers of changes,
    /// or of every interface on a bus reset.
    ///
    /// USB 2.0 §9.1.1.5: the default setting when a device is configured is alternate
    /// setting zero. This holds for SET_CONFIGURATION even when the host selects the
    /// configuration that is already active.
    fn reset_alt_settings(&mut self, notify_all: bool) {
        for (i, iface) in self.interfaces.iter_mut().enumerate() {
            if !notify_all && iface.current_alt_setting == 0 {
                continue;
            }
            iface.current_alt_setting = 0;

            for h in &mut self.handlers {
                h.set_alternate_setting(InterfaceNumber::new(i as _), 0);
            }
        }
    }

    async fn handle_bus_event(&mut self, bus: &mut impl Bus, evt: Event) {
        match evt {
            Event::Reset(speed) => {
                trace!("usb: reset (speed: {:?})", speed);
                self.device_state = UsbDeviceState::Default;
                self.speed = Some(speed);
                self.reset_features();
                self.address = 0;

                for h in &mut self.handlers {
                    h.reset();
                }

                self.reset_alt_settings(true);
            }
            Event::Resume => {
                trace!("usb: resume");
                self.set_suspended(false);
            }
            Event::Suspend => {
                trace!("usb: suspend");
                self.set_suspended(true);
            }
            Event::PowerDetected => {
                trace!("usb: power detected");
                bus.enable().await;
                self.set_bus_state(UsbDeviceState::Default);
            }
            // Handled by `UsbDevice::handle_event()`, which owns the control request handling.
            Event::Setup(_) => {}
            Event::PowerRemoved => {
                trace!("usb: power removed");
                bus.disable().await;
                self.set_bus_state(UsbDeviceState::Unpowered);
            }
            _ => {}
        }
    }

    fn handle_control_out(&mut self, req: Request, data: &[u8]) -> ControlAction {
        const CONFIGURATION_NONE_U16: u16 = CONFIGURATION_NONE as u16;
        const CONFIGURATION_VALUE_U16: u16 = CONFIGURATION_VALUE as u16;

        match (req.request_type, req.recipient) {
            (RequestType::Standard, Recipient::Device) => match (req.request, req.value) {
                (Request::SET_FEATURE | Request::CLEAR_FEATURE, Request::FEATURE_DEVICE_REMOTE_WAKEUP) => {
                    // USB 2.0 §9.4.1 and §9.4.9: a feature the device does not
                    // support is a Request Error. The configuration descriptor
                    // reports support in bmAttributes D5.
                    if !self.config.supports_remote_wakeup {
                        return ControlAction::Reject;
                    }
                    let enabled = req.request == Request::SET_FEATURE;
                    self.remote_wakeup_enabled = enabled;
                    for h in &mut self.handlers {
                        h.remote_wakeup_enabled(enabled);
                    }
                    ControlAction::Accept
                }
                // USB 2.0 §9.4.6: address 0 in Default stays there. Address 0 in
                // Address returns the device to Default. The response from
                // Configured is not specified, so it stalls.
                (Request::SET_ADDRESS, addr @ 0..=127) => {
                    if addr == 0 {
                        match self.device_state {
                            UsbDeviceState::Default => {
                                self.address = 0;
                                return ControlAction::SetAddress;
                            }
                            UsbDeviceState::Addressed => self.device_state = UsbDeviceState::Default,
                            _ => return ControlAction::Reject,
                        }
                    } else {
                        self.device_state = UsbDeviceState::Addressed;
                    }
                    self.address = addr as u8;
                    for h in &mut self.handlers {
                        h.addressed(self.address);
                    }
                    ControlAction::SetAddress
                }
                (Request::SET_CONFIGURATION, CONFIGURATION_VALUE_U16 | CONFIGURATION_NONE_U16) => {
                    if req.value == CONFIGURATION_VALUE_U16 {
                        debug!("SET_CONFIGURATION: configured");
                        self.device_state = UsbDeviceState::Configured;
                    } else if self.device_state == UsbDeviceState::Default {
                        return ControlAction::Accept;
                    } else {
                        debug!("SET_CONFIGURATION: unconfigured");
                        self.device_state = UsbDeviceState::Addressed;
                    }
                    self.reset_alt_settings(false);
                    ControlAction::SetEndpoints(None)
                }
                // USB 2.0 debug devices use a standard device feature selector,
                // but the actual mode transition is device-specific.
                (Request::SET_FEATURE, Request::FEATURE_DEVICE_DEBUG_MODE) => {
                    self.handle_control_out_delegated(req, data)
                }
                #[cfg(feature = "superspeed")]
                (Request::SET_SEL, 0)
                    if self.config.max_speed == UsbDeviceSpeed::Super && req.index == 0 && req.length == 6 =>
                {
                    let &[u1_sel, u1_pel, u2_sel_lo, u2_sel_hi, u2_pel_lo, u2_pel_hi] = data else {
                        return ControlAction::Reject;
                    };
                    let u2_sel = u16::from_le_bytes([u2_sel_lo, u2_sel_hi]);
                    let u2_pel = u16::from_le_bytes([u2_pel_lo, u2_pel_hi]);
                    for h in &mut self.handlers {
                        h.set_sel(u1_sel, u1_pel, u2_sel, u2_pel);
                    }
                    ControlAction::Accept
                }
                #[cfg(feature = "superspeed")]
                (Request::SET_ISOCH_DELAY, delay_ns)
                    if self.config.max_speed == UsbDeviceSpeed::Super && req.index == 0 && req.length == 0 =>
                {
                    for h in &mut self.handlers {
                        h.set_isoch_delay(delay_ns);
                    }
                    ControlAction::Accept
                }
                #[cfg(feature = "superspeed")]
                (Request::SET_FEATURE | Request::CLEAR_FEATURE, Request::FEATURE_DEVICE_U1_ENABLE)
                    if self.config.max_speed == UsbDeviceSpeed::Super =>
                {
                    set_link_feature!(self, u1_enabled, req.request == Request::SET_FEATURE)
                }
                #[cfg(feature = "superspeed")]
                (Request::SET_FEATURE | Request::CLEAR_FEATURE, Request::FEATURE_DEVICE_U2_ENABLE)
                    if self.config.max_speed == UsbDeviceSpeed::Super =>
                {
                    set_link_feature!(self, u2_enabled, req.request == Request::SET_FEATURE)
                }
                #[cfg(feature = "superspeed")]
                (Request::SET_FEATURE | Request::CLEAR_FEATURE, Request::FEATURE_DEVICE_LTM_ENABLE)
                    if self.config.max_speed == UsbDeviceSpeed::Super && self.config.ltm_capable =>
                {
                    set_link_feature!(self, ltm_enabled, req.request == Request::SET_FEATURE)
                }
                _ => ControlAction::Reject,
            },
            (RequestType::Standard, Recipient::Interface) => {
                let Some(iface_num) = self.configured_interface(req.index) else {
                    return ControlAction::Reject;
                };
                if req.request != Request::SET_INTERFACE {
                    return ControlAction::Reject;
                }

                let iface = &mut self.interfaces[iface_num.0 as usize];
                let setting = req.value as u8;
                if setting >= iface.num_alt_settings {
                    warn!("SET_INTERFACE: trying to select alt setting out of range.");
                    return ControlAction::Reject;
                }
                iface.current_alt_setting = setting;
                ControlAction::SetEndpoints(Some(iface_num))
            }
            (RequestType::Standard, Recipient::Endpoint) => match (req.request, req.value) {
                (Request::SET_FEATURE | Request::CLEAR_FEATURE, Request::FEATURE_ENDPOINT_HALT) if req.length == 0 => {
                    let Some((ep_addr, EndpointType::Bulk | EndpointType::Interrupt)) =
                        self.endpoint_for_request(req.index)
                    else {
                        // Control pipes do not implement the optional halt feature, and isochronous
                        // endpoints cannot halt.
                        return ControlAction::Reject;
                    };
                    ControlAction::SetHalt(ep_addr, req.request == Request::SET_FEATURE)
                }
                _ => ControlAction::Reject,
            },
            _ => self.handle_control_out_delegated(req, data),
        }
    }

    fn handle_control_in<'a>(&'a mut self, bus: &mut impl Bus, req: Request, buf: &'a mut [u8]) -> InResponse<'a> {
        match (req.request_type, req.recipient) {
            (RequestType::Standard, Recipient::Device) => match req.request {
                Request::GET_STATUS => {
                    let mut status: u16 = 0x0000;
                    if self.self_powered {
                        status |= 0x0001;
                    }
                    if self.remote_wakeup_enabled {
                        status |= 0x0002;
                    }
                    #[cfg(feature = "superspeed")]
                    {
                        if self.u1_enabled {
                            status |= 0x0004;
                        }
                        if self.u2_enabled {
                            status |= 0x0008;
                        }
                        if self.ltm_enabled {
                            status |= 0x0010;
                        }
                    }
                    buf[..2].copy_from_slice(&status.to_le_bytes());
                    InResponse::Accepted(&buf[..2])
                }
                Request::GET_DESCRIPTOR => self.handle_get_descriptor(req, buf),
                Request::GET_CONFIGURATION => {
                    let status = match self.device_state {
                        UsbDeviceState::Configured => CONFIGURATION_VALUE,
                        _ => CONFIGURATION_NONE,
                    };
                    buf[0] = status;
                    InResponse::Accepted(&buf[..1])
                }
                _ => InResponse::Rejected,
            },
            (RequestType::Standard, Recipient::Interface) => match req.request {
                Request::GET_STATUS | Request::GET_INTERFACE => {
                    let Some(number) = self.configured_interface(req.index) else {
                        return InResponse::Rejected;
                    };
                    let iface = &self.interfaces[number.0 as usize];
                    match req.request {
                        Request::GET_STATUS => {
                            buf[..2].copy_from_slice(&0u16.to_le_bytes());
                            InResponse::Accepted(&buf[..2])
                        }
                        Request::GET_INTERFACE => {
                            buf[0] = iface.current_alt_setting;
                            InResponse::Accepted(&buf[..1])
                        }
                        _ => unreachable!(),
                    }
                }
                _ => self.handle_control_in_delegated(req, buf),
            },
            (RequestType::Standard, Recipient::Endpoint) => match req.request {
                Request::GET_STATUS if req.value == 0 && req.length == 2 => {
                    let Some((ep_addr, ep_type)) = self.endpoint_for_request(req.index) else {
                        return InResponse::Rejected;
                    };
                    let mut status: u16 = 0x0000;
                    // Control-pipe protocol stalls are not the optional endpoint halt feature.
                    if matches!(ep_type, EndpointType::Bulk | EndpointType::Interrupt)
                        && bus.endpoint_is_stalled(ep_addr)
                    {
                        status |= 0x0001;
                    }
                    buf[..2].copy_from_slice(&status.to_le_bytes());
                    InResponse::Accepted(&buf[..2])
                }
                _ => InResponse::Rejected,
            },

            (RequestType::Vendor, Recipient::Device) => {
                if !self.msos_descriptor.is_empty()
                    && req.request == self.msos_descriptor.vendor_code()
                    && req.index == 7
                {
                    // Index 7 retrieves the MS OS Descriptor Set
                    InResponse::Accepted(self.msos_descriptor.descriptor())
                } else {
                    self.handle_control_in_delegated(req, buf)
                }
            }
            _ => self.handle_control_in_delegated(req, buf),
        }
    }

    fn handle_control_out_delegated(&mut self, req: Request, data: &[u8]) -> ControlAction {
        for h in &mut self.handlers {
            match h.control_out(req, data) {
                Some(OutResponse::Accepted) => return ControlAction::Accept,
                Some(OutResponse::Rejected) => return ControlAction::Reject,
                None => {}
            }
        }
        ControlAction::Reject
    }

    fn handle_control_in_delegated<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> InResponse<'a> {
        unsafe fn extend_lifetime<'y>(r: InResponse<'_>) -> InResponse<'y> {
            core::mem::transmute(r)
        }

        for h in &mut self.handlers {
            if let Some(res) = h.control_in(req, buf) {
                // safety: the borrow checker isn't smart enough to know this pattern (returning a
                // borrowed value from inside the loop) is sound. Workaround by unsafely extending lifetime.
                // Also, Polonius (the WIP new borrow checker) does accept it.

                return unsafe { extend_lifetime(res) };
            }
        }
        InResponse::Rejected
    }

    fn handle_get_descriptor<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> InResponse<'a> {
        let (dtype, index) = req.descriptor_type_index();

        for handler in &mut self.handlers {
            handler.get_descriptor_requested(dtype, index, req.length);
        }

        match dtype {
            descriptor_type::BOS => InResponse::Accepted(self.bos_descriptor),
            // USB 2.0 §9.4.3: device and configuration descriptors use index 0.
            // Any other index does not exist.
            descriptor_type::DEVICE if index == 0 => InResponse::Accepted(&self.device_descriptor),
            descriptor_type::CONFIGURATION if index == 0 => InResponse::Accepted(self.config_descriptor),
            descriptor_type::STRING => {
                if index == 0 {
                    buf[0] = 4; // len
                    buf[1] = descriptor_type::STRING;
                    buf[2] = lang_id::ENGLISH_US as u8;
                    buf[3] = (lang_id::ENGLISH_US >> 8) as u8;
                    InResponse::Accepted(&buf[..4])
                } else {
                    let s = match index {
                        STRING_INDEX_MANUFACTURER => self.config.manufacturer,
                        STRING_INDEX_PRODUCT => self.config.product,
                        STRING_INDEX_SERIAL_NUMBER => self.config.serial_number,
                        _ => {
                            let mut s = None;
                            for handler in &mut self.handlers {
                                let index = StringIndex::new(index);
                                let lang_id = req.index;
                                if let Some(res) = handler.get_string(index, lang_id) {
                                    s = Some(res);
                                    break;
                                }
                            }
                            s
                        }
                    };

                    if let Some(s) = s {
                        assert!(buf.len() >= 2, "control buffer too small");

                        buf[1] = descriptor_type::STRING;
                        let mut pos = 2;
                        for ch in s.chars() {
                            // `bLength` is one byte, so the descriptor holds 126 UTF-16 code units at
                            // most. The control buffer can be smaller than that, so stop at whichever
                            // limit comes first instead of letting the length wrap or the write overrun.
                            // A character outside the BMP takes two code units, and is never split.
                            let need = 2 * ch.len_utf16();
                            if pos + need > MAX_STRING_DESCRIPTOR_LEN || pos + need >= buf.len() {
                                warn!("string descriptor too long, truncating");
                                break;
                            }

                            let mut units = [0; 2];
                            for c in ch.encode_utf16(&mut units) {
                                buf[pos..pos + 2].copy_from_slice(&c.to_le_bytes());
                                pos += 2;
                            }
                        }

                        buf[0] = pos as u8;
                        InResponse::Accepted(&buf[..pos])
                    } else {
                        InResponse::Rejected
                    }
                }
            }
            #[cfg(feature = "high-speed")]
            descriptor_type::DEVICE_QUALIFIER if self.config.max_speed == UsbDeviceSpeed::High && index == 0 => {
                let len = crate::descriptor::DEVICE_QUALIFIER_LEN;
                buf[..len].copy_from_slice(&crate::descriptor::device_qualifier_descriptor(&self.config));
                InResponse::Accepted(&buf[..len])
            }
            #[cfg(feature = "high-speed")]
            descriptor_type::OTHER_SPEED_CONFIGURATION
                if self.config.max_speed == UsbDeviceSpeed::High && index == 0 =>
            {
                // The next request turns the descriptor back, see `handle_control`.
                self.set_full_speed_fields(!self.at_full_speed());
                self.config_descriptor[1] = descriptor_type::OTHER_SPEED_CONFIGURATION;
                InResponse::Accepted(self.config_descriptor)
            }
            // USB_DT_DEBUG is a standard descriptor, but its endpoint contents
            // are supplied by a special-purpose debug device implementation.
            descriptor_type::DEBUG => self.handle_control_in_delegated(req, buf),
            _ => InResponse::Rejected,
        }
    }
}
