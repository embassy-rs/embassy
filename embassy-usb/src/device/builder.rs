use heapless::Vec;

use super::{
    Handler, HandlerFull, HandlerSlot, Inner, Interface, InterfaceHandler, MAX_INTERFACE_COUNT,
    STRING_INDEX_CUSTOM_START, UsbDevice, UsbDeviceState,
};
use crate::config::MAX_HANDLER_COUNT;
#[cfg(feature = "bos")]
use crate::descriptor::BosWriter;
use crate::descriptor::{self, DescriptorWriter, SynchronizationType, UsageType};
use crate::driver::{Driver, Endpoint, EndpointAddress, EndpointInfo, EndpointInterval, EndpointType, Speed};
#[cfg(feature = "msos")]
use crate::msos::{DeviceLevelDescriptor, FunctionLevelDescriptor, MsOsDescriptorWriter};
use crate::types::{InterfaceNumber, StringIndex};

#[derive(Debug, Copy, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
/// The USB specification release (`bcdUSB`) reported in the device descriptor.
pub enum UsbVersion {
    /// Usb version 2.0
    Two = 0x0200,
    /// Usb version 2.1
    TwoOne = 0x0210,
    /// Usb version 3.0
    Three = 0x0300,
    /// Usb version 3.1
    ThreeOne = 0x0310,
    /// Usb version 3.2
    ThreeTwo = 0x0320,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, PartialOrd)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
/// The fastest speed a device runs at: the fastest one its driver supports.
///
/// See [`Builder::max_speed`].
pub enum UsbDeviceSpeed {
    /// Full speed (12 Mbit/s) only.
    Full,
    /// High speed (480 Mbit/s). The device also works at full speed: it reports the descriptors
    /// of whichever speed the bus runs at, and the other one as `OTHER_SPEED_CONFIGURATION`.
    ///
    /// Requires the `high-speed` feature.
    #[cfg(feature = "high-speed")]
    High,
    /// SuperSpeed (5 Gbit/s).
    ///
    /// Requires the `superspeed` feature.
    #[cfg(feature = "superspeed")]
    Super,
}

/// Endpoint settings chosen by the user rather than by the class.
///
/// These trade throughput for hardware resources, and don't change how a class works. Classes take
/// them in their configuration for the endpoints where they matter, and pass them to the
/// [`InterfaceAltBuilder`] methods that allocate those endpoints. Other endpoints use
/// [`EndpointOptions::new()`].
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct EndpointOptions {
    /// Max packet size of a bulk endpoint, in bytes, or `None` for the largest one the device speed
    /// allows: 64 at full speed, 512 at high speed and 1024 at SuperSpeed. Ignored for endpoints
    /// that aren't bulk.
    ///
    /// A smaller one saves packet memory. Only full speed allows that, with 8, 16 or 32.
    ///
    /// Default: `None`
    pub max_packet_size: Option<u16>,

    /// Number of packets the hardware may buffer for each endpoint.
    ///
    /// More buffers let the hardware move the next packet while software is still busy with the
    /// previous one, which improves throughput, at the cost of more packet memory. Drivers use as
    /// many buffers as they support, up to this number.
    ///
    /// Default: 1
    pub buffers: u8,

    /// Maximum burst size at SuperSpeed, in packets minus one. Ignored for endpoints that aren't
    /// bulk, and at lower speeds.
    ///
    /// Default: 0
    /// Max: 15
    pub max_burst: u8,

    /// Additional transaction opportunities per microframe at high speed (`wMaxPacketSize` bits
    /// 12..11). Ignored for non-periodic endpoints and at other speeds.
    ///
    /// Default: 0
    /// Max: 2
    pub additional_transactions: u8,

    /// Max packet size of an interrupt or isochronous endpoint of a high-speed device while the
    /// device runs at full speed, or `None` to derive it from the high-speed one:
    /// - interrupt: the high-speed max packet size, capped at 64.
    /// - isochronous: the high-speed max packet size, if the endpoint moves at most one packet per
    ///   millisecond: its interval is at least 1 ms and it has no additional transactions. Other
    ///   isochronous endpoints must set it, since at full speed the same data rate needs larger
    ///   packets.
    ///
    /// At most 64 for interrupt endpoints and 1023 for isochronous ones. Bulk endpoints are always
    /// 64 bytes at full speed. Ignored on devices that aren't high-speed.
    ///
    /// Default: `None`
    #[cfg(feature = "high-speed")]
    pub full_speed_max_packet_size: Option<u16>,
}

impl EndpointOptions {
    /// Create the default endpoint options.
    pub const fn new() -> Self {
        Self {
            max_packet_size: None,
            buffers: 1,
            max_burst: 0,
            additional_transactions: 0,
            #[cfg(feature = "high-speed")]
            full_speed_max_packet_size: None,
        }
    }

    fn check(&self) {
        assert!(self.buffers >= 1, "`buffers` must be at least 1");
        assert!(self.max_burst <= 15, "The maximum allowed value for `max_burst` is 15");
        assert!(
            self.additional_transactions <= 2,
            "The maximum allowed value for `additional_transactions` is 2"
        );
    }
}

impl Default for EndpointOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// The max packet size of a bulk endpoint at a speed that has only `size`.
#[cfg(feature = "high-speed")]
fn fixed_bulk_max_packet_size(options: EndpointOptions, size: u16) -> u16 {
    if let Some(requested) = options.max_packet_size {
        assert!(
            requested == size,
            "bulk endpoints require a max_packet_size of {} at this speed",
            size
        );
    }
    size
}

#[derive(Debug, Copy, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
/// Configuration used when creating [`UsbDevice`].
pub struct Config<'a> {
    pub(crate) vendor_id: u16,
    pub(crate) product_id: u16,

    /// Device BCD USB version.
    ///
    /// Default: `0x0210` (2.1) with `bos`, `0x0200` (2.0) without it.
    pub bcd_usb: UsbVersion,

    /// Device class code assigned by USB.org. Set to `0xff` for vendor-specific
    /// devices that do not conform to any class.
    ///
    /// Default: `0xEF`
    /// See also: `composite_with_iads`
    pub device_class: u8,

    /// Device sub-class code. Depends on class.
    ///
    /// Default: `0x02`
    /// See also: `composite_with_iads`
    pub device_sub_class: u8,

    /// Device protocol code. Depends on class and sub-class.
    ///
    /// Default: `0x01`
    /// See also: `composite_with_iads`
    pub device_protocol: u8,

    /// Device release version in BCD.
    ///
    /// Default: `0x0010` ("0.1")
    pub device_release: u16,

    /// Maximum packet size in bytes for the control endpoint 0.
    ///
    /// Valid values depend on the speed at which the bus is enumerated.
    /// - low speed: 8
    /// - full speed: 8, 16, 32, or 64
    /// - high speed: 64
    /// - super speed: 9, an exponent of base 2
    ///
    /// Default: 64 bytes
    pub max_packet_size_0: u8,

    /// The fastest speed the device runs at, from [`Driver::max_speed`].
    pub(crate) max_speed: UsbDeviceSpeed,

    /// Whether the device can send Latency Tolerance Messages at SuperSpeed.
    ///
    /// Default: `false`
    pub ltm_capable: bool,

    /// Manufacturer name string descriptor.
    ///
    /// Default: (none)
    pub manufacturer: Option<&'a str>,

    /// Product name string descriptor.
    ///
    /// Default: (none)
    pub product: Option<&'a str>,

    /// Serial number string descriptor.
    ///
    /// Default: (none)
    pub serial_number: Option<&'a str>,

    /// Whether the device supports remotely waking up the host is requested.
    ///
    /// Default: `false`
    pub supports_remote_wakeup: bool,

    /// Configures the device as a composite device with interface association descriptors.
    ///
    /// If set to `true` (default), the following fields should have the given values:
    ///
    /// - `device_class` = `0xEF`
    /// - `device_sub_class` = `0x02`
    /// - `device_protocol` = `0x01`
    ///
    /// If set to `false`, those fields must be set correctly for the classes that will be
    /// installed on the USB device.
    pub composite_with_iads: bool,

    /// Whether the device has its own power source.
    ///
    /// This should be set to `true` even if the device is sometimes self-powered and may not
    /// always draw power from the USB bus.
    ///
    /// Default: `false`
    ///
    /// See also: `max_power`
    pub self_powered: bool,

    /// Maximum current drawn from the USB bus by the device, in milliamps.
    ///
    /// The default is 100 mA. If your device always uses an external power source and never draws
    /// power from the USB bus, this can be set to 0.
    ///
    /// See also: `self_powered`
    ///
    /// Default: 100mA
    /// Max: 500mA, or 900mA at SuperSpeed
    pub max_power: u16,
}

impl<'a> Config<'a> {
    /// Create default configuration with the provided vid and pid values.
    pub const fn new(vid: u16, pid: u16) -> Self {
        Self {
            device_class: 0xEF,
            device_sub_class: 0x02,
            device_protocol: 0x01,
            max_packet_size_0: 64,
            max_speed: UsbDeviceSpeed::Full,
            ltm_capable: false,
            vendor_id: vid,
            product_id: pid,
            device_release: 0x0010,
            bcd_usb: if cfg!(feature = "bos") {
                UsbVersion::TwoOne
            } else {
                UsbVersion::Two
            },
            manufacturer: None,
            product: None,
            serial_number: None,
            self_powered: false,
            supports_remote_wakeup: false,
            composite_with_iads: true,
            max_power: 100,
        }
    }
}

/// [`UsbDevice`] builder.
pub struct Builder<'d, D: Driver<'d>> {
    config: Config<'d>,
    handlers: Vec<HandlerSlot<'d>, MAX_HANDLER_COUNT>,
    interfaces: Vec<Interface, MAX_INTERFACE_COUNT>,
    control_buf: &'d mut [u8],

    driver: D,
    next_string_index: u8,

    config_descriptor: DescriptorWriter<'d>,
    #[cfg(feature = "bos")]
    bos_descriptor: BosWriter<'d>,
    #[cfg(feature = "msos")]
    msos_descriptor: MsOsDescriptorWriter<'d>,
}

impl<'d, D: Driver<'d>> Builder<'d, D> {
    /// Creates a builder for constructing a new [`UsbDevice`].
    ///
    /// `control_buf` is a buffer used for USB control request data. It should be sized
    /// large enough for the length of the largest control request (in or out)
    /// anticipated by any class added to the device.
    ///
    /// # Panics
    ///
    /// If the driver supports high speed and embassy-usb was built without the `high-speed`
    /// feature, or SuperSpeed without the `superspeed` feature, or if it only supports low speed.
    pub fn new(
        driver: D,
        mut config: Config<'d>,
        config_descriptor_buf: &'d mut [u8],
        bos_descriptor_buf: &'d mut [u8],
        msos_descriptor_buf: &'d mut [u8],
        control_buf: &'d mut [u8],
    ) -> Self {
        // Magic values specified in USB-IF ECN on IADs.
        if config.composite_with_iads
            && (config.device_class != 0xEF || config.device_sub_class != 0x02 || config.device_protocol != 0x01)
        {
            panic!(
                "if composite_with_iads is set, you must set device_class = 0xEF, device_sub_class = 0x02, device_protocol = 0x01"
            );
        }

        config.max_speed = match driver.max_speed() {
            Speed::Full => UsbDeviceSpeed::Full,
            #[cfg(feature = "high-speed")]
            Speed::High => UsbDeviceSpeed::High,
            #[cfg(feature = "superspeed")]
            Speed::Super | Speed::SuperPlus => UsbDeviceSpeed::Super,
            #[cfg(not(feature = "high-speed"))]
            Speed::High => {
                panic!("the USB driver supports high speed, which needs the `high-speed` feature of embassy-usb")
            }
            #[cfg(not(feature = "superspeed"))]
            Speed::Super | Speed::SuperPlus => {
                panic!("the USB driver supports SuperSpeed, which needs the `superspeed` feature of embassy-usb")
            }
            _ => panic!("low-speed USB devices are not supported"),
        };

        #[cfg(feature = "superspeed")]
        let superspeed = config.max_speed == UsbDeviceSpeed::Super;
        #[cfg(not(feature = "superspeed"))]
        let superspeed = false;

        #[cfg(feature = "high-speed")]
        if config.max_speed == UsbDeviceSpeed::High {
            assert!(
                config.max_packet_size_0 == 64,
                "high-speed USB requires max_packet_size_0 = 64"
            );
            // DEVICE_QUALIFIER is written into the control buffer.
            assert!(
                control_buf.len() >= descriptor::DEVICE_QUALIFIER_LEN,
                "high-speed devices need a control buffer of at least 10 bytes"
            );
        }

        if superspeed {
            #[cfg(feature = "superspeed")]
            {
                assert!(
                    config.max_power <= 900,
                    "The maximum allowed value for `max_power` is 900mA at SuperSpeed"
                );
                assert!(
                    config.max_packet_size_0 == 9,
                    "SuperSpeed USB requires max_packet_size_0 = 9"
                );
                assert!(
                    config.bcd_usb as u16 >= UsbVersion::Three as u16,
                    "SuperSpeed USB requires bcd_usb = UsbVersion::Three or later"
                );
            }
        } else {
            assert!(
                config.max_power <= 500,
                "The maximum allowed value for `max_power` is 500mA"
            );

            match config.max_packet_size_0 {
                8 | 16 | 32 | 64 => {}
                _ => panic!("invalid max_packet_size_0, the allowed values are 8, 16, 32 or 64"),
            }
        }

        if !cfg!(feature = "bos") || bos_descriptor_buf.len() < descriptor::BOS_HEADER_LEN {
            config.bcd_usb = UsbVersion::Two;
        }

        let mut config_descriptor = DescriptorWriter::new(config_descriptor_buf);
        config_descriptor.configuration(&config);

        #[cfg(feature = "bos")]
        let bos_descriptor = {
            let mut bos = BosWriter::new(DescriptorWriter::new(bos_descriptor_buf));
            bos.bos();
            #[cfg(feature = "superspeed")]
            if superspeed {
                bos.superspeed_capabilities(&config);
            }
            bos
        };
        #[cfg(not(feature = "msos"))]
        let _ = msos_descriptor_buf;

        Builder {
            driver,
            config,
            interfaces: Vec::new(),
            handlers: Vec::new(),
            control_buf,
            next_string_index: STRING_INDEX_CUSTOM_START,

            config_descriptor,
            #[cfg(feature = "bos")]
            bos_descriptor,
            #[cfg(feature = "msos")]
            msos_descriptor: MsOsDescriptorWriter::new(msos_descriptor_buf),
        }
    }

    /// Creates the [`UsbDevice`] instance with the configuration in this builder.
    pub fn build(self) -> UsbDevice<'d, D> {
        let Self {
            config,
            handlers,
            interfaces,
            control_buf,
            driver,
            next_string_index: _,
            mut config_descriptor,
            #[cfg(feature = "bos")]
            mut bos_descriptor,
            #[cfg(feature = "msos")]
            msos_descriptor,
        } = self;

        #[cfg(feature = "msos")]
        let msos_descriptor = msos_descriptor.build(&mut bos_descriptor);

        config_descriptor.end_configuration();
        #[cfg(feature = "high-speed")]
        let (config_descriptor, other_speed_fields) = config_descriptor.into_parts();
        #[cfg(not(feature = "high-speed"))]
        let config_descriptor = config_descriptor.into_buf();

        #[cfg(feature = "bos")]
        let bos_descriptor = {
            bos_descriptor.end_bos();
            bos_descriptor.writer.into_buf()
        };

        // Log the number of allocator bytes actually used in descriptor buffers
        trace!("USB: config_descriptor used: {}", config_descriptor.len());
        #[cfg(feature = "high-speed")]
        trace!("USB: other-speed fields used: {}", other_speed_fields.len());
        #[cfg(feature = "bos")]
        trace!("USB: bos_descriptor used: {}", bos_descriptor.len());
        #[cfg(feature = "msos")]
        trace!("USB: msos_descriptor used: {}", msos_descriptor.len());
        trace!("USB: control_buf size: {}", control_buf.len());

        // Start the USB bus.
        // This prevent further allocation by consuming the driver.
        let bus = driver.start(descriptor::control_max_packet_size(&config));
        let device_descriptor = descriptor::device_descriptor(&config);

        UsbDevice {
            control_buf,
            bus,
            inner: Inner {
                config,
                device_descriptor,
                config_descriptor,
                #[cfg(feature = "high-speed")]
                other_speed_fields,
                #[cfg(feature = "high-speed")]
                full_speed_fields: false,
                #[cfg(feature = "bos")]
                bos_descriptor,
                #[cfg(feature = "msos")]
                msos_descriptor,

                device_state: UsbDeviceState::Unpowered,
                speed: None,
                suspended: false,
                remote_wakeup_enabled: false,
                #[cfg(feature = "superspeed")]
                u1_enabled: false,
                #[cfg(feature = "superspeed")]
                u2_enabled: false,
                #[cfg(feature = "superspeed")]
                ltm_enabled: false,
                self_powered: config.self_powered,
                address: 0,
                set_address_pending: false,
                interfaces,
                handlers,
            },
        }
    }

    /// Returns the size of the control request data buffer. Can be used by
    /// classes to validate the buffer is large enough for their needs.
    pub fn control_buf_len(&self) -> usize {
        self.control_buf.len()
    }

    /// Returns the fastest speed the device runs at, the fastest one the driver supports
    /// ([`Driver::max_speed`]), so that classes can size their endpoints for it.
    ///
    /// The configuration descriptor is built for this speed. A high-speed device also works at
    /// full speed.
    pub fn max_speed(&self) -> UsbDeviceSpeed {
        self.config.max_speed
    }

    /// The max packet size of a bulk endpoint with `options` at the device speed.
    pub(crate) fn bulk_max_packet_size(&self, options: EndpointOptions) -> u16 {
        match self.config.max_speed {
            UsbDeviceSpeed::Full => {
                let size = options.max_packet_size.unwrap_or(64);
                assert!(
                    matches!(size, 8 | 16 | 32 | 64),
                    "full-speed bulk endpoints require a max_packet_size of 8, 16, 32 or 64"
                );
                size
            }
            #[cfg(feature = "high-speed")]
            UsbDeviceSpeed::High => fixed_bulk_max_packet_size(options, 512),
            #[cfg(feature = "superspeed")]
            UsbDeviceSpeed::Super => fixed_bulk_max_packet_size(options, 1024),
        }
    }

    /// Records the full-speed fields of the endpoint descriptor that was just written at `offset`,
    /// for a high-speed device.
    #[cfg(feature = "high-speed")]
    fn full_speed_endpoint_fields(&mut self, offset: usize, endpoint: &EndpointInfo, b_interval: u8) {
        if self.config.max_speed == UsbDeviceSpeed::High {
            self.config_descriptor
                .other_speed_fields(offset, endpoint.full_speed_max_packet_size, b_interval);
        }
    }

    /// Add an USB function.
    ///
    /// If [`Config::composite_with_iads`] is set, this will add an IAD descriptor
    /// with the given class/subclass/protocol, associating all the child interfaces.
    ///
    /// If it's not set, no IAD descriptor is added.
    pub fn function(&mut self, class: u8, subclass: u8, protocol: u8) -> FunctionBuilder<'_, 'd, D> {
        let first_interface = InterfaceNumber::new(self.interfaces.len() as u8);
        let iface_count_index = if self.config.composite_with_iads {
            self.config_descriptor
                .iad(first_interface, 0, class, subclass, protocol);

            Some(self.config_descriptor.position() - 5)
        } else {
            None
        };

        FunctionBuilder {
            builder: self,
            iface_count_index,
            #[cfg(feature = "msos")]
            first_interface,
        }
    }

    /// Add a raw [`Handler`].
    ///
    /// The handler is called on USB bus events and for every control request
    /// that reaches application handlers.
    ///
    /// Panics if `max_handler_count` is exhausted. Use
    /// [`try_handler`](Self::try_handler) for a fallible version.
    pub fn handler(&mut self, handler: &'d mut dyn Handler) {
        if self.try_handler(handler).is_err() {
            panic!(
                "embassy-usb: handler list full. Increase the `max_handler_count` compile-time setting. Current value: {}",
                MAX_HANDLER_COUNT
            );
        }
    }

    /// Fallible variant of [`handler`](Self::handler).
    pub fn try_handler(&mut self, handler: &'d mut dyn Handler) -> Result<(), HandlerFull> {
        self.handlers.push(HandlerSlot::raw(handler)).map_err(|_| HandlerFull)
    }

    /// Add an [`InterfaceHandler`].
    ///
    /// Unlike [`handler`](Self::handler), the handler only receives control
    /// requests addressed to interfaces it owns.
    ///
    /// Panics if `max_handler_count` is exhausted. Use
    /// [`try_interface_handler`](Self::try_interface_handler) for a fallible version.
    pub fn interface_handler(&mut self, handler: &'d mut dyn InterfaceHandler) {
        if self.try_interface_handler(handler).is_err() {
            panic!(
                "embassy-usb: handler list full. Increase the `max_handler_count` compile-time setting. Current value: {}",
                MAX_HANDLER_COUNT
            );
        }
    }

    /// Fallible variant of [`interface_handler`](Self::interface_handler).
    pub fn try_interface_handler(&mut self, handler: &'d mut dyn InterfaceHandler) -> Result<(), HandlerFull> {
        self.handlers
            .push(HandlerSlot::routed(handler))
            .map_err(|_| HandlerFull)
    }

    /// Allocates a new string index.
    pub fn string(&mut self) -> StringIndex {
        let index = self.next_string_index;
        self.next_string_index += 1;
        StringIndex::new(index)
    }

    /// Add an MS OS 2.0 Descriptor Set.
    ///
    /// Panics if called more than once.
    #[cfg(feature = "msos")]
    pub fn msos_descriptor(&mut self, windows_version: u32, vendor_code: u8) {
        self.msos_descriptor.header(windows_version, vendor_code);
    }

    /// Add an MS OS 2.0 Device Level Feature Descriptor.
    #[cfg(feature = "msos")]
    pub fn msos_feature<T: DeviceLevelDescriptor>(&mut self, desc: T) {
        self.msos_descriptor.device_feature(desc);
    }

    /// Gets the underlying [`MsOsDescriptorWriter`] to allow adding subsets and features for classes that
    /// do not add their own.
    #[cfg(feature = "msos")]
    pub fn msos_writer(&mut self) -> &mut MsOsDescriptorWriter<'d> {
        &mut self.msos_descriptor
    }
}

/// Function builder.
///
/// A function is a logical grouping of interfaces that perform a given USB function.
/// If [`Config::composite_with_iads`] is set, each function will have an IAD descriptor.
/// If not, functions will not be visible as descriptors.
pub struct FunctionBuilder<'a, 'd, D: Driver<'d>> {
    builder: &'a mut Builder<'d, D>,
    iface_count_index: Option<usize>,

    #[cfg(feature = "msos")]
    first_interface: InterfaceNumber,
}

impl<'a, 'd, D: Driver<'d>> Drop for FunctionBuilder<'a, 'd, D> {
    fn drop(&mut self) {
        #[cfg(feature = "msos")]
        self.builder.msos_descriptor.end_function();
    }
}

impl<'a, 'd, D: Driver<'d>> FunctionBuilder<'a, 'd, D> {
    /// Add an interface to the function.
    ///
    /// Interface numbers are guaranteed to be allocated consecutively, starting from 0.
    pub fn interface(&mut self) -> InterfaceBuilder<'_, 'd, D> {
        if let Some(i) = self.iface_count_index {
            self.builder.config_descriptor.buf[i] += 1;
        }

        let number = self.builder.interfaces.len() as _;
        let iface = Interface {
            current_alt_setting: 0,
            num_alt_settings: 0,
        };

        assert!(
            self.builder.interfaces.push(iface).is_ok(),
            "embassy-usb: interface list full. Increase the `max_interface_count` compile-time setting. Current value: {}",
            MAX_INTERFACE_COUNT
        );

        InterfaceBuilder {
            builder: self.builder,
            interface_number: InterfaceNumber::new(number),
            next_alt_setting_number: 0,
        }
    }

    /// Add an MS OS 2.0 Function Level Feature Descriptor.
    #[cfg(feature = "msos")]
    pub fn msos_feature<T: FunctionLevelDescriptor>(&mut self, desc: T) {
        if !self.builder.msos_descriptor.is_in_config_subset() {
            self.builder.msos_descriptor.configuration(0);
        }

        if !self.builder.msos_descriptor.is_in_function_subset() {
            self.builder.msos_descriptor.function(self.first_interface);
        }

        self.builder.msos_descriptor.function_feature(desc);
    }
}

/// Interface builder.
pub struct InterfaceBuilder<'a, 'd, D: Driver<'d>> {
    builder: &'a mut Builder<'d, D>,
    interface_number: InterfaceNumber,
    next_alt_setting_number: u8,
}

impl<'a, 'd, D: Driver<'d>> InterfaceBuilder<'a, 'd, D> {
    /// Get the interface number.
    pub const fn interface_number(&self) -> InterfaceNumber {
        self.interface_number
    }

    /// Allocates a new string index.
    pub fn string(&mut self) -> StringIndex {
        self.builder.string()
    }

    /// Add an alternate setting to the interface and write its descriptor.
    ///
    /// Alternate setting numbers are guaranteed to be allocated consecutively, starting from 0.
    ///
    /// The first alternate setting, with number 0, is the default one.
    pub fn alt_setting(
        &mut self,
        class: u8,
        subclass: u8,
        protocol: u8,
        interface_string: Option<StringIndex>,
    ) -> InterfaceAltBuilder<'_, 'd, D> {
        let number = self.next_alt_setting_number;
        self.next_alt_setting_number += 1;
        self.builder.interfaces[self.interface_number.0 as usize].num_alt_settings += 1;

        self.builder.config_descriptor.interface_alt(
            self.interface_number,
            number,
            class,
            subclass,
            protocol,
            interface_string,
        );

        InterfaceAltBuilder {
            builder: self.builder,
            interface_number: self.interface_number,
            alt_setting_number: number,
        }
    }
}

/// Interface alternate setting builder.
pub struct InterfaceAltBuilder<'a, 'd, D: Driver<'d>> {
    builder: &'a mut Builder<'d, D>,
    interface_number: InterfaceNumber,
    alt_setting_number: u8,
}

impl<'a, 'd, D: Driver<'d>> InterfaceAltBuilder<'a, 'd, D> {
    /// Get the interface number.
    pub const fn interface_number(&self) -> InterfaceNumber {
        self.interface_number
    }

    /// Get the alternate setting number.
    pub const fn alt_setting_number(&self) -> u8 {
        self.alt_setting_number
    }

    /// Add a custom descriptor to this alternate setting.
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    pub fn descriptor(&mut self, descriptor_type: u8, descriptor: &[u8]) {
        self.builder.config_descriptor.write(descriptor_type, descriptor, &[]);
    }

    /// Add one of more custom descriptors to this alternate setting, and then patch the written bytes.
    pub fn descriptors_then_patch<R>(&mut self, add: impl FnOnce(&mut Self) -> R, patch: impl FnOnce(&mut [u8])) -> R {
        let mark = self.builder.config_descriptor.mark();

        let result = add(self);

        self.builder.config_descriptor.patch(mark, patch);

        result
    }

    /// Add a custom Binary Object Store (BOS) descriptor to this alternate setting.
    #[cfg(feature = "bos")]
    pub fn bos_capability(&mut self, capability_type: u8, capability: &[u8]) {
        self.builder.bos_descriptor.capability(capability_type, capability);
    }

    /// Write a custom endpoint descriptor for a certain endpoint.
    ///
    /// This can be necessary, if the endpoint descriptors can only be written
    /// after the endpoint was created. As an example, an endpoint descriptor
    /// may contain the address of an endpoint that was allocated earlier.
    pub fn endpoint_descriptor(
        &mut self,
        endpoint: &EndpointInfo,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
    ) {
        self.endpoint_descriptor_with_interval(
            endpoint,
            endpoint.interval,
            synchronization_type,
            usage_type,
            extra_fields,
        );
    }

    /// Write a custom endpoint descriptor for a certain endpoint with a specific [`EndpointInterval`].
    pub fn endpoint_descriptor_with_interval(
        &mut self,
        endpoint: &EndpointInfo,
        interval: EndpointInterval,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
    ) {
        let b_interval = match self.builder.config.max_speed {
            UsbDeviceSpeed::Full => interval.full_speed_b_interval(endpoint.ep_type),
            #[cfg(feature = "high-speed")]
            UsbDeviceSpeed::High => interval.high_speed_b_interval(endpoint.ep_type),
            // SuperSpeed periodic endpoints use the high-speed `bInterval` encoding, in 125 us bus intervals.
            #[cfg(feature = "superspeed")]
            UsbDeviceSpeed::Super => interval.high_speed_b_interval(endpoint.ep_type),
        };

        #[cfg(feature = "high-speed")]
        let offset = self.builder.config_descriptor.position();

        self.builder.config_descriptor.endpoint_raw(
            endpoint,
            b_interval,
            synchronization_type,
            usage_type,
            extra_fields,
        );

        #[cfg(feature = "high-speed")]
        self.builder
            .full_speed_endpoint_fields(offset, endpoint, interval.full_speed_b_interval(endpoint.ep_type));
    }

    /// Write a custom endpoint descriptor with a raw `bInterval` byte.
    ///
    /// The `bInterval` byte is written to the descriptor as is, and is the same at every speed.
    /// The max packet size is still [`EndpointInfo::full_speed_max_packet_size`] while a
    /// high-speed device runs at full speed.
    pub fn endpoint_descriptor_raw(
        &mut self,
        endpoint: &EndpointInfo,
        b_interval: u8,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
    ) {
        #[cfg(feature = "high-speed")]
        let offset = self.builder.config_descriptor.position();

        self.builder.config_descriptor.endpoint_raw(
            endpoint,
            b_interval,
            synchronization_type,
            usage_type,
            extra_fields,
        );

        #[cfg(feature = "high-speed")]
        self.builder.full_speed_endpoint_fields(offset, endpoint, b_interval);
    }

    /// Allocate an IN endpoint, without writing its descriptor.
    ///
    /// Used for granular control over the order of endpoint and descriptor creation.
    pub fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        options: EndpointOptions,
    ) -> D::EndpointIn {
        options.check();
        let config =
            self.builder
                .config_descriptor
                .endpoint_config(ep_addr, ep_type, max_packet_size, interval, options);
        self.builder
            .driver
            .alloc_endpoint_in(&config)
            .expect("alloc_endpoint_in failed")
    }

    /// Allocate an IN endpoint and write its descriptor with a specific [`EndpointInterval`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_in_interval(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointIn {
        let ep = self.alloc_endpoint_in(ep_type, ep_addr, max_packet_size, interval, options);
        self.endpoint_descriptor_with_interval(&ep.info(), interval, synchronization_type, usage_type, extra_fields);

        ep
    }

    /// Allocate an IN endpoint and write its descriptor.
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointIn {
        self.endpoint_in_interval(
            ep_type,
            ep_addr,
            max_packet_size,
            EndpointInterval::from_ms(interval_ms),
            synchronization_type,
            usage_type,
            extra_fields,
            options,
        )
    }

    /// Allocate an OUT endpoint, without writing its descriptor.
    ///
    /// Used for granular control over the order of endpoint and descriptor creation.
    pub fn alloc_endpoint_out(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        options: EndpointOptions,
    ) -> D::EndpointOut {
        options.check();
        let config =
            self.builder
                .config_descriptor
                .endpoint_config(ep_addr, ep_type, max_packet_size, interval, options);
        self.builder
            .driver
            .alloc_endpoint_out(&config)
            .expect("alloc_endpoint_out failed")
    }

    /// Allocate an OUT endpoint and write its descriptor with a specific [`EndpointInterval`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_out_interval(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointOut {
        let ep = self.alloc_endpoint_out(ep_type, ep_addr, max_packet_size, interval, options);
        self.endpoint_descriptor_with_interval(&ep.info(), interval, synchronization_type, usage_type, extra_fields);

        ep
    }

    /// Allocate an OUT endpoint and write its descriptor.
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_out(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointOut {
        self.endpoint_out_interval(
            ep_type,
            ep_addr,
            max_packet_size,
            EndpointInterval::from_ms(interval_ms),
            synchronization_type,
            usage_type,
            extra_fields,
            options,
        )
    }

    /// Allocate a BULK IN endpoint and write its descriptor.
    ///
    /// Its max packet size is [`EndpointOptions::max_packet_size`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    pub fn endpoint_bulk_in(&mut self, ep_addr: Option<EndpointAddress>, options: EndpointOptions) -> D::EndpointIn {
        let max_packet_size = self.builder.bulk_max_packet_size(options);
        self.endpoint_in(
            EndpointType::Bulk,
            ep_addr,
            max_packet_size,
            0,
            SynchronizationType::NoSynchronization,
            UsageType::DataEndpoint,
            &[],
            options,
        )
    }

    /// Allocate a BULK OUT endpoint and write its descriptor.
    ///
    /// Its max packet size is [`EndpointOptions::max_packet_size`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    pub fn endpoint_bulk_out(&mut self, ep_addr: Option<EndpointAddress>, options: EndpointOptions) -> D::EndpointOut {
        let max_packet_size = self.builder.bulk_max_packet_size(options);
        self.endpoint_out(
            EndpointType::Bulk,
            ep_addr,
            max_packet_size,
            0,
            SynchronizationType::NoSynchronization,
            UsageType::DataEndpoint,
            &[],
            options,
        )
    }

    /// Allocate an INTERRUPT IN endpoint and write its descriptor with a specific [`EndpointInterval`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    pub fn endpoint_interrupt_in_interval(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
    ) -> D::EndpointIn {
        self.endpoint_in_interval(
            EndpointType::Interrupt,
            ep_addr,
            max_packet_size,
            interval,
            SynchronizationType::NoSynchronization,
            UsageType::DataEndpoint,
            &[],
            EndpointOptions::new(),
        )
    }

    /// Allocate an INTERRUPT IN endpoint and write its descriptor.
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    pub fn endpoint_interrupt_in(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> D::EndpointIn {
        self.endpoint_interrupt_in_interval(ep_addr, max_packet_size, EndpointInterval::from_ms(interval_ms))
    }

    /// Allocate an INTERRUPT OUT endpoint and write its descriptor with a specific [`EndpointInterval`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    pub fn endpoint_interrupt_out_interval(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
    ) -> D::EndpointOut {
        self.endpoint_out_interval(
            EndpointType::Interrupt,
            ep_addr,
            max_packet_size,
            interval,
            SynchronizationType::NoSynchronization,
            UsageType::DataEndpoint,
            &[],
            EndpointOptions::new(),
        )
    }

    /// Allocate an INTERRUPT OUT endpoint and write its descriptor.
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    pub fn endpoint_interrupt_out(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> D::EndpointOut {
        self.endpoint_interrupt_out_interval(ep_addr, max_packet_size, EndpointInterval::from_ms(interval_ms))
    }

    /// Allocate an ISOCHRONOUS IN endpoint and write its descriptor with a specific [`EndpointInterval`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_isochronous_in_interval(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointIn {
        self.endpoint_in_interval(
            EndpointType::Isochronous,
            ep_addr,
            max_packet_size,
            interval,
            synchronization_type,
            usage_type,
            extra_fields,
            options,
        )
    }

    /// Allocate an ISOCHRONOUS IN endpoint and write its descriptor.
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_isochronous_in(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointIn {
        self.endpoint_isochronous_in_interval(
            ep_addr,
            max_packet_size,
            EndpointInterval::from_ms(interval_ms),
            synchronization_type,
            usage_type,
            extra_fields,
            options,
        )
    }

    /// Allocate an ISOCHRONOUS OUT endpoint and write its descriptor with a specific [`EndpointInterval`].
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_isochronous_out_interval(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval: EndpointInterval,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointOut {
        self.endpoint_out_interval(
            EndpointType::Isochronous,
            ep_addr,
            max_packet_size,
            interval,
            synchronization_type,
            usage_type,
            extra_fields,
            options,
        )
    }

    /// Allocate an ISOCHRONOUS OUT endpoint and write its descriptor.
    ///
    /// Descriptors are written in the order builder functions are called. Note that some
    /// classes care about the order.
    #[allow(clippy::too_many_arguments)]
    pub fn endpoint_isochronous_out(
        &mut self,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
        synchronization_type: SynchronizationType,
        usage_type: UsageType,
        extra_fields: &[u8],
        options: EndpointOptions,
    ) -> D::EndpointOut {
        self.endpoint_isochronous_out_interval(
            ep_addr,
            max_packet_size,
            EndpointInterval::from_ms(interval_ms),
            synchronization_type,
            usage_type,
            extra_fields,
            options,
        )
    }
}
