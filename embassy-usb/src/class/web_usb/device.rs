//! WebUSB API capability implementation.
//!
//! See <https://wicg.github.io/webusb>

use core::mem::MaybeUninit;

use crate::control::{InResponse, Recipient, Request, RequestType};
use crate::descriptor::capability_type;
use crate::driver::Driver;
use crate::{Builder, Handler};

const USB_CLASS_VENDOR: u8 = 0xff;
const USB_SUBCLASS_NONE: u8 = 0x00;
const USB_PROTOCOL_NONE: u8 = 0x00;

pub(crate) const WEB_USB_REQUEST_GET_URL: u16 = 0x02;
pub(crate) const WEB_USB_DESCRIPTOR_TYPE_URL: u8 = 0x03;
// WebUSB Platform Capability UUID: {3408b638-09a9-47a0-8bfd-a0768815b665}
const WEB_USB_PLATFORM_CAPABILITY_UUID: [u8; 16] = [
    0x38, 0xb6, 0x08, 0x34, 0xa9, 0x09, 0xa0, 0x47, 0x8b, 0xfd, 0xa0, 0x76, 0x88, 0x15, 0xb6, 0x65,
];

/// URL descriptor for WebUSB landing page.
///
/// An encoded URL descriptor to point to a website that is suggested to the user when the device is connected.
pub struct Url<'d>(&'d str, u8);

impl<'d> Url<'d> {
    /// Create a new WebUSB URL descriptor.
    pub fn new(url: &'d str) -> Self {
        let (prefix, stripped_url) = if let Some(stripped) = url.strip_prefix("https://") {
            (1, stripped)
        } else if let Some(stripped) = url.strip_prefix("http://") {
            (0, stripped)
        } else {
            (255, url)
        };
        assert!(
            stripped_url.len() <= 252,
            "URL too long. ({} bytes). Maximum length is 252 bytes.",
            stripped_url.len()
        );
        Self(stripped_url, prefix)
    }

    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    fn scheme(&self) -> u8 {
        self.1
    }
}

/// Configuration for WebUSB.
pub struct Config<'d> {
    /// Maximum packet size in bytes for the data endpoints.
    ///
    /// Valid values depend on the speed at which the bus is enumerated.
    /// - low speed: 8
    /// - full speed: 8, 16, 32, or 64
    /// - high speed: 64
    pub max_packet_size: u16,
    /// URL to navigate to when the device is connected.
    ///
    /// If defined, shows a landing page which the device manufacturer would like the user to visit in order to control their device.
    pub landing_url: Option<Url<'d>>,
    /// Vendor code for the WebUSB request.
    ///
    /// This value defines the request id (bRequest) the device expects the host to use when issuing control transfers these requests. This can be an arbitrary u8 and is not to be confused with the USB Vendor ID.
    pub vendor_code: u8,
}

pub(crate) struct Control<'d> {
    ep_buf: [u8; 128],
    vendor_code: u8,
    landing_url: Option<(&'d [u8], u8)>,
}

impl<'d> Control<'d> {
    pub(crate) fn new(vendor_code: u8, landing_url: Option<(&'d [u8], u8)>) -> Self {
        Self {
            ep_buf: [0; 128],
            vendor_code,
            landing_url,
        }
    }

    pub(crate) fn capability(&self) -> [u8; 21] {
        let mut data = [0; 21]; // bReserved = 0
        data[1..17].copy_from_slice(&WEB_USB_PLATFORM_CAPABILITY_UUID);
        data[18] = 1; // bcdVersion of WebUSB (1.0), little-endian at bytes 17 and 18
        data[19] = self.vendor_code; // bVendorCode
        data[20] = u8::from(self.landing_url.is_some()); // iLandingPage
        data
    }
}

impl Handler for Control<'_> {
    fn control_in<'a>(&'a mut self, req: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        let (url, scheme) = self.landing_url?;
        if req.request_type != RequestType::Vendor
            || req.recipient != Recipient::Device
            || req.request != self.vendor_code
            || req.value != 1
            || req.index != WEB_USB_REQUEST_GET_URL
        {
            return None;
        }

        let len = url.len() + 3;
        let Some(data) = self.ep_buf.get_mut(..len).or_else(|| buf.get_mut(..len)) else {
            return Some(InResponse::Rejected);
        };
        data[0] = len as u8;
        data[1] = WEB_USB_DESCRIPTOR_TYPE_URL;
        data[2] = scheme;
        data[3..].copy_from_slice(url);
        Some(InResponse::Accepted(data))
    }
}

/// Internal state for WebUSB
pub struct State<'d> {
    control: MaybeUninit<Control<'d>>,
}

impl<'d> Default for State<'d> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'d> State<'d> {
    /// Create a new `State`.
    pub const fn new() -> Self {
        State {
            control: MaybeUninit::uninit(),
        }
    }
}

/// WebUSB capability implementation.
///
/// WebUSB is a W3C standard that allows a web page to communicate with USB devices.
/// See <https://wicg.github.io/webusb> for more information and the browser API.
/// This implementation provides one read and one write endpoint.
pub struct WebUsb<'d, D: Driver<'d>> {
    _driver: core::marker::PhantomData<&'d D>,
}

impl<'d, D: Driver<'d>> WebUsb<'d, D> {
    /// Builder for the WebUSB capability implementation.
    ///
    /// Pass in a USB `Builder`, a `State`, which holds the control endpoint state, and a `Config` for the WebUSB configuration.
    pub fn configure(builder: &mut Builder<'d, D>, state: &'d mut State<'d>, config: &'d Config<'d>) {
        let mut func = builder.function(USB_CLASS_VENDOR, USB_SUBCLASS_NONE, USB_PROTOCOL_NONE);
        let mut iface = func.interface();
        let mut alt = iface.alt_setting(USB_CLASS_VENDOR, USB_SUBCLASS_NONE, USB_PROTOCOL_NONE, None);

        let control = state.control.write(Control::new(
            config.vendor_code,
            config.landing_url.as_ref().map(|url| (url.as_bytes(), url.scheme())),
        ));
        alt.bos_capability(capability_type::PLATFORM, &control.capability());

        drop(func);

        builder.handler(control);
    }
}
