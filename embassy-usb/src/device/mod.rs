//! USB device stack.

mod builder;
mod descriptor_reader;
#[cfg(feature = "msos")]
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
    #[cfg(feature = "bos")]
    bos_descriptor: &'d [u8],
    #[cfg(feature = "msos")]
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
    /// SET_ADDRESS requests have special handling depending on the driver.
    /// This flag indicates that requests must be handled by `Bus::control_accept_set_address()`
    /// instead of regular `control_accept()`.
    set_address_pending: bool,

    interfaces: Vec<Interface, MAX_INTERFACE_COUNT>,
    handlers: Vec<HandlerSlot<'d>, MAX_HANDLER_COUNT>,
}

/// Bit identifying an endpoint address in a 32-bit endpoint set.
fn endpoint_bit(addr: EndpointAddress) -> u32 {
    1 << (addr.index() * 2 + usize::from(addr.is_in()))
}

/// Set of endpoint addresses referenced by `interface` in `alt_setting`.
///
/// An address is included if any descriptor in that alternate setting references it.
/// Endpoints can be shared by several alternate settings (for example the MIDI 1.0
/// and MIDI 2.0 bulk endpoints), and must stay enabled whenever one of those settings
/// is selected.
fn active_endpoints(config_descriptor: &[u8], interface: InterfaceNumber, alt_setting: u8) -> u32 {
    let mut active = 0;
    foreach_endpoint(config_descriptor, |ep| {
        if ep.interface == interface && ep.interface_alt == alt_setting {
            active |= endpoint_bit(ep.ep_address);
        }
    })
    .unwrap();
    active
}

/// Enables exactly the endpoints of `interface` that are in `active`, disabling the rest.
///
/// Going through every descriptor of the interface (rather than deciding per descriptor
/// from its own alternate setting) keeps shared endpoints enabled when a different
/// alternate setting that also references them is selected.
async fn set_interface_endpoints(
    config_descriptor: &[u8],
    bus: &mut impl Bus,
    interface: InterfaceNumber,
    active: u32,
) {
    // Masks rather than a list of endpoints: this future is polled from the main
    // control loop, and a `heapless::Vec` would be spilled into its state at every
    // `.await`. An endpoint referenced by several descriptors of the interface gets
    // the same `enabled` value each time, so the masks need no ordering.
    let mut enable = 0u32;
    let mut disable = 0u32;
    foreach_endpoint(config_descriptor, |ep| {
        if ep.interface == interface {
            let bit = endpoint_bit(ep.ep_address);
            if active & bit != 0 {
                enable |= bit;
            } else {
                disable |= bit;
            }
        }
    })
    .unwrap();
    set_endpoints(bus, enable, true).await;
    set_endpoints(bus, disable & !enable, false).await;
}

/// Enables or disables every endpoint in `mask`.
///
/// Only a `u32` is held across the `.await`, not a collection of addresses.
async fn set_endpoints(bus: &mut impl Bus, mask: u32, enabled: bool) {
    let mut mask = mask;
    while mask != 0 {
        let bit = mask.trailing_zeros();
        mask &= mask - 1;
        bus.endpoint_set_enabled(address_of_bit(bit), enabled).await;
    }
}

/// Address of the endpoint selected by bit `n` of an [`endpoint_bit`] mask.
fn address_of_bit(bit: u32) -> EndpointAddress {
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
            #[cfg(feature = "bos")]
            bos_descriptor_used: self.inner.bos_descriptor.len(),
            #[cfg(not(feature = "bos"))]
            bos_descriptor_used: 0,
            #[cfg(feature = "msos")]
            msos_descriptor_used: self.inner.msos_descriptor.len(),
            #[cfg(not(feature = "msos"))]
            msos_descriptor_used: 0,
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
            self.run_until_suspend().await;
            self.wait_resume().await;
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
            let evt = self.bus.poll().await;
            self.handle_event(evt).await;
        }
    }

    async fn handle_event(&mut self, evt: Event) {
        match evt {
            Event::Setup(req) => self.handle_control(req).await,
            evt => self.inner.handle_bus_event(&mut self.bus, evt).await,
        }
    }

    /// Disables the USB peripheral.
    pub async fn disable(&mut self) {
        if self.inner.device_state != UsbDeviceState::Disabled {
            self.bus.disable().await;
            self.inner.device_state = UsbDeviceState::Disabled;
            self.inner.speed = None;
            self.inner.suspended = false;
            self.inner.remote_wakeup_enabled = false;
            #[cfg(feature = "superspeed")]
            {
                self.inner.u1_enabled = false;
                self.inner.u2_enabled = false;
                self.inner.ltm_enabled = false;
            }

            for h in &mut self.inner.handlers {
                h.enabled(false);
            }
        }
    }

    /// Waits for a resume condition on the USB bus.
    ///
    /// This future is cancel-safe, except that it handles a control request that arrives while it
    /// waits, for example when the `Resume` event was missed. Dropping it in the middle of one
    /// leaves that transfer unfinished until the host sends its next SETUP.
    pub async fn wait_resume(&mut self) {
        while self.inner.suspended {
            let evt = self.bus.poll().await;
            self.handle_event(evt).await;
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
            self.inner.suspended = false;

            for h in &mut self.inner.handlers {
                h.suspended(false);
            }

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

        match req.direction {
            Direction::In => self.handle_control_in(req).await,
            Direction::Out => self.handle_control_out(req).await,
        }
    }

    async fn handle_control_in(&mut self, req: Request) {
        const DEVICE_DESCRIPTOR_LEN: usize = 18;

        let mut resp_length = req.length as usize;
        let max_packet_size = self.bus.control_max_packet_size();

        // If we don't have an address yet, respond with max 1 packet.
        // The host doesn't know our EP0 max packet size yet, and might assume
        // a full-length packet is a short packet, thinking we're done sending data.
        // See https://github.com/hathach/tinyusb/issues/184
        if self.inner.address == 0 && max_packet_size < DEVICE_DESCRIPTOR_LEN && max_packet_size < resp_length {
            trace!("received control req while not addressed: capping response to 1 packet.");
            resp_length = max_packet_size;
        }

        match self.inner.handle_control_in(&mut self.bus, req, self.control_buf).await {
            // No data stage: only the status stage, as for an OUT request without data.
            InResponse::Accepted(_) if resp_length == 0 => self.bus.control_accept().await,
            InResponse::Accepted(data) => {
                let len = data.len().min(resp_length);
                let needs_zlp = len != resp_length && (len % max_packet_size) == 0;

                if let Err(e) = self.bus.control_data_in(&data[0..len], needs_zlp).await {
                    warn!("control accept_in failed: {:?}", e);
                }
            }
            InResponse::Rejected => self.bus.control_reject().await,
        }
    }

    async fn handle_control_out(&mut self, req: Request) {
        let req_length = req.length as usize;

        if req_length > self.control_buf.len() {
            warn!(
                "got CONTROL OUT with length {} higher than the control_buf len {}, rejecting.",
                req_length,
                self.control_buf.len()
            );
            self.bus.control_reject().await;
            return;
        }

        // A request without a data stage, for example SET_ADDRESS or SET_CONFIGURATION, has
        // nothing to receive. `control_data_out` is only for requests with a data stage, and
        // drivers wait for a packet that the host never sends.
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

        let data = &self.control_buf[0..total];
        #[cfg(feature = "defmt")]
        trace!("  control out data: {:02x}", data);
        #[cfg(not(feature = "defmt"))]
        trace!("  control out data: {:02x?}", data);

        match self.inner.handle_control_out(&mut self.bus, req, data).await {
            OutResponse::Accepted => {
                if self.inner.set_address_pending {
                    self.bus.control_accept_set_address(self.inner.address).await;
                    self.inner.set_address_pending = false;
                } else {
                    self.bus.control_accept().await;
                }
            }
            OutResponse::Rejected => self.bus.control_reject().await,
        }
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
            OutResponse::Accepted
        } else {
            OutResponse::Rejected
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

    /// Clear halt on the bulk and interrupt endpoints of the selected alternate settings.
    ///
    /// USB 2.0 §9.1.1.5 and §9.4.5: `SET_CONFIGURATION` and `SET_INTERFACE` return
    /// every affected endpoint to its default, including halt clear and data
    /// toggle `DATA0`, even when the host selects the setting already in use.
    /// `only` limits that to one interface for `SET_INTERFACE`.
    async fn clear_enabled_halts(&mut self, bus: &mut impl Bus, only: Option<InterfaceNumber>) {
        let mut alts = [None; MAX_INTERFACE_COUNT];
        for (i, iface) in self.interfaces.iter().enumerate() {
            if only.is_some_and(|number| number.0 as usize != i) {
                continue;
            }
            alts[i] = Some(iface.current_alt_setting);
        }

        let mut clear = 0u32;
        foreach_endpoint(self.config_descriptor, |ep| {
            let Some(alt) = alts.get(ep.interface.0 as usize).copied().flatten() else {
                return;
            };
            if ep.interface_alt != alt {
                return;
            }
            if matches!(ep.ep_type, EndpointType::Bulk | EndpointType::Interrupt) {
                clear |= endpoint_bit(ep.ep_address);
            }
        })
        .unwrap();

        for bit in 0..32u32 {
            if clear & (1 << bit) != 0 {
                bus.endpoint_set_stalled(address_of_bit(bit), false).await;
            }
        }
    }

    /// Return every interface to alternate setting zero and tell the handlers about the ones that changed.
    ///
    /// USB 2.0 §9.1.1.5: the default setting when a device is configured is alternate
    /// setting zero. This holds for SET_CONFIGURATION even when the host selects the
    /// configuration that is already active.
    fn reset_alt_settings(&mut self) {
        for (i, iface) in self.interfaces.iter_mut().enumerate() {
            if iface.current_alt_setting == 0 {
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
                self.suspended = false;
                self.remote_wakeup_enabled = false;
                #[cfg(feature = "superspeed")]
                {
                    self.u1_enabled = false;
                    self.u2_enabled = false;
                    self.ltm_enabled = false;
                }
                self.address = 0;

                for h in &mut self.handlers {
                    h.reset();
                }

                for (i, iface) in self.interfaces.iter_mut().enumerate() {
                    iface.current_alt_setting = 0;

                    for h in &mut self.handlers {
                        h.set_alternate_setting(InterfaceNumber::new(i as _), 0);
                    }
                }
            }
            Event::Resume => {
                trace!("usb: resume");
                self.suspended = false;
                for h in &mut self.handlers {
                    h.suspended(false);
                }
            }
            Event::Suspend => {
                trace!("usb: suspend");
                self.suspended = true;
                for h in &mut self.handlers {
                    h.suspended(true);
                }
            }
            Event::PowerDetected => {
                trace!("usb: power detected");
                bus.enable().await;
                self.device_state = UsbDeviceState::Default;

                for h in &mut self.handlers {
                    h.enabled(true);
                }
            }
            // Handled by `UsbDevice::handle_event()`, which owns the control request handling.
            Event::Setup(_) => {}
            Event::PowerRemoved => {
                trace!("usb: power removed");
                bus.disable().await;
                self.device_state = UsbDeviceState::Unpowered;
                self.speed = None;

                for h in &mut self.handlers {
                    h.enabled(false);
                }
            }
            _ => {}
        }
    }

    async fn handle_control_out(&mut self, bus: &mut impl Bus, req: Request, data: &[u8]) -> OutResponse {
        const CONFIGURATION_NONE_U16: u16 = CONFIGURATION_NONE as u16;
        const CONFIGURATION_VALUE_U16: u16 = CONFIGURATION_VALUE as u16;

        match (req.request_type, req.recipient) {
            (RequestType::Standard, Recipient::Device) => match (req.request, req.value) {
                (Request::SET_FEATURE | Request::CLEAR_FEATURE, Request::FEATURE_DEVICE_REMOTE_WAKEUP) => {
                    // USB 2.0 §9.4.1 and §9.4.9: a feature the device does not
                    // support is a Request Error. The configuration descriptor
                    // reports support in bmAttributes D5.
                    if !self.config.supports_remote_wakeup {
                        return OutResponse::Rejected;
                    }
                    let enabled = req.request == Request::SET_FEATURE;
                    self.remote_wakeup_enabled = enabled;
                    for h in &mut self.handlers {
                        h.remote_wakeup_enabled(enabled);
                    }
                    OutResponse::Accepted
                }
                // USB 2.0 §9.4.6: address 0 in Default stays there. Address 0 in
                // Address returns the device to Default. The response from
                // Configured is not specified, so it stalls.
                (Request::SET_ADDRESS, 0) => match self.device_state {
                    UsbDeviceState::Default => {
                        self.address = 0;
                        self.set_address_pending = true;
                        OutResponse::Accepted
                    }
                    UsbDeviceState::Addressed => {
                        self.address = 0;
                        self.set_address_pending = true;
                        self.device_state = UsbDeviceState::Default;
                        for h in &mut self.handlers {
                            h.addressed(0);
                        }
                        OutResponse::Accepted
                    }
                    _ => OutResponse::Rejected,
                },
                (Request::SET_ADDRESS, addr @ 1..=127) => {
                    self.address = addr as u8;
                    self.set_address_pending = true;
                    self.device_state = UsbDeviceState::Addressed;
                    for h in &mut self.handlers {
                        h.addressed(self.address);
                    }
                    OutResponse::Accepted
                }
                (Request::SET_CONFIGURATION, CONFIGURATION_VALUE_U16) => {
                    debug!("SET_CONFIGURATION: configured");
                    self.device_state = UsbDeviceState::Configured;
                    self.reset_alt_settings();

                    // Enable the endpoints belonging to each interface's selected
                    // alternate setting. An endpoint shared by several alternate
                    // settings stays enabled as long as the selected setting
                    // references it.
                    let mut active = [0u32; MAX_INTERFACE_COUNT];
                    foreach_endpoint(self.config_descriptor, |ep| {
                        let iface = &self.interfaces[ep.interface.0 as usize];
                        if ep.interface_alt == iface.current_alt_setting {
                            active[ep.interface.0 as usize] |= endpoint_bit(ep.ep_address);
                        }
                    })
                    .unwrap();
                    let mut enable = 0u32;
                    let mut disable = 0u32;
                    foreach_endpoint(self.config_descriptor, |ep| {
                        let bit = endpoint_bit(ep.ep_address);
                        if active[ep.interface.0 as usize] & bit != 0 {
                            enable |= bit;
                        } else {
                            disable |= bit;
                        }
                    })
                    .unwrap();
                    set_endpoints(bus, enable, true).await;
                    set_endpoints(bus, disable & !enable, false).await;
                    // Halt is cleared after the endpoints are enabled. Drivers are
                    // not required to drop STALL just because an endpoint is enabled.
                    self.clear_enabled_halts(bus, None).await;

                    // Notify handlers.
                    for h in &mut self.handlers {
                        h.configured(true);
                    }

                    OutResponse::Accepted
                }
                (Request::SET_CONFIGURATION, CONFIGURATION_NONE_U16) => {
                    if self.device_state != UsbDeviceState::Default {
                        debug!("SET_CONFIGURATION: unconfigured");
                        self.device_state = UsbDeviceState::Addressed;
                        self.reset_alt_settings();

                        // Disable all endpoints.
                        let mut disable = 0u32;
                        foreach_endpoint(self.config_descriptor, |ep| {
                            disable |= endpoint_bit(ep.ep_address);
                        })
                        .unwrap();
                        set_endpoints(bus, disable, false).await;

                        // Notify handlers.
                        for h in &mut self.handlers {
                            h.configured(false);
                        }
                    }
                    OutResponse::Accepted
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
                        return OutResponse::Rejected;
                    };
                    let u2_sel = u16::from_le_bytes([u2_sel_lo, u2_sel_hi]);
                    let u2_pel = u16::from_le_bytes([u2_pel_lo, u2_pel_hi]);
                    for h in &mut self.handlers {
                        h.set_sel(u1_sel, u1_pel, u2_sel, u2_pel);
                    }
                    OutResponse::Accepted
                }
                #[cfg(feature = "superspeed")]
                (Request::SET_ISOCH_DELAY, delay_ns)
                    if self.config.max_speed == UsbDeviceSpeed::Super && req.index == 0 && req.length == 0 =>
                {
                    for h in &mut self.handlers {
                        h.set_isoch_delay(delay_ns);
                    }
                    OutResponse::Accepted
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
                _ => OutResponse::Rejected,
            },
            (RequestType::Standard, Recipient::Interface) => {
                let Some(iface_num) = self.configured_interface(req.index) else {
                    return OutResponse::Rejected;
                };
                let iface = &mut self.interfaces[iface_num.0 as usize];

                match req.request {
                    Request::SET_INTERFACE => {
                        let new_altsetting = req.value as u8;

                        if new_altsetting >= iface.num_alt_settings {
                            warn!("SET_INTERFACE: trying to select alt setting out of range.");
                            return OutResponse::Rejected;
                        }

                        iface.current_alt_setting = new_altsetting;

                        // Enable the endpoints referenced by the new alternate setting
                        // and disable those only used by other settings. Endpoints shared
                        // between settings (for example MIDI 1.0 and 2.0) stay enabled.
                        let active = active_endpoints(self.config_descriptor, iface_num, new_altsetting);
                        set_interface_endpoints(self.config_descriptor, &mut *bus, iface_num, active).await;
                        self.clear_enabled_halts(bus, Some(iface_num)).await;

                        for h in &mut self.handlers {
                            h.set_alternate_setting(iface_num, new_altsetting);
                        }
                        OutResponse::Accepted
                    }
                    _ => OutResponse::Rejected,
                }
            }
            (RequestType::Standard, Recipient::Endpoint) => match (req.request, req.value) {
                (Request::SET_FEATURE | Request::CLEAR_FEATURE, Request::FEATURE_ENDPOINT_HALT) if req.length == 0 => {
                    let Some((ep_addr, EndpointType::Bulk | EndpointType::Interrupt)) =
                        self.endpoint_for_request(req.index)
                    else {
                        // Control pipes do not implement the optional halt feature, and isochronous
                        // endpoints cannot halt.
                        return OutResponse::Rejected;
                    };
                    bus.endpoint_set_stalled(ep_addr, req.request == Request::SET_FEATURE)
                        .await;
                    OutResponse::Accepted
                }
                _ => OutResponse::Rejected,
            },
            _ => self.handle_control_out_delegated(req, data),
        }
    }

    async fn handle_control_in<'a>(
        &'a mut self,
        bus: &mut impl Bus,
        req: Request,
        buf: &'a mut [u8],
    ) -> InResponse<'a> {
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

            #[cfg(feature = "msos")]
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

    fn handle_control_out_delegated(&mut self, req: Request, data: &[u8]) -> OutResponse {
        for h in &mut self.handlers {
            if let Some(res) = h.control_out(req, data) {
                return res;
            }
        }
        OutResponse::Rejected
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
            #[cfg(feature = "bos")]
            descriptor_type::BOS if index == 0 && req.index == 0 && !self.bos_descriptor.is_empty() => {
                InResponse::Accepted(self.bos_descriptor)
            }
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
