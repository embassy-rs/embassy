extern crate std;

use core::cell::Cell;

use embassy_futures::block_on;

use super::*;
use crate::control::{OutResponse, Recipient};
use crate::descriptor::{SynchronizationType, UsageType};
#[cfg(feature = "high-speed")]
use crate::device::test_utils::TestBus;
#[cfg(feature = "superspeed")]
use crate::device::test_utils::TestEndpoint;
use crate::device::test_utils::{Response, TestDriver};
#[cfg(feature = "superspeed")]
use crate::driver::EndpointAllocError;
#[cfg(feature = "high-speed")]
use crate::driver::EndpointConfig;
use crate::driver::{Direction, Endpoint, EndpointInterval, Speed};
use crate::types::InterfaceNumber;

fn with_device_fullspeed(f: impl FnOnce(&mut UsbDevice<'_, TestDriver>)) {
    with_config(Config::new(0x1234, 0x5678), f)
}

#[cfg(feature = "superspeed")]
fn with_device_superspeed(f: impl FnOnce(&mut UsbDevice<'_, TestDriver>)) {
    with_config_burst(superspeed(UsbDeviceSpeed::Super, UsbVersion::ThreeTwo), 15, f)
}

fn with_config(config: Config<'_>, f: impl FnOnce(&mut UsbDevice<'_, TestDriver>)) {
    with_config_burst(config, 0, f)
}

/// The driver speed for a test configuration: tests set `Config::max_speed` to the speed the
/// driver should support.
fn driver_speed(config: &Config<'_>) -> Speed {
    match config.max_speed {
        UsbDeviceSpeed::Full => Speed::Full,
        #[cfg(feature = "high-speed")]
        UsbDeviceSpeed::High => Speed::High,
        #[cfg(feature = "superspeed")]
        UsbDeviceSpeed::Super => Speed::Super,
    }
}

/// Endpoint options with the given SuperSpeed burst.
fn burst(max_burst: u8) -> EndpointOptions {
    let mut options = EndpointOptions::new();
    options.max_burst = max_burst;
    options
}

/// Builds a device with two bulk endpoints with `max_burst`, an interrupt and an isochronous one.
fn with_config_burst(config: Config<'_>, max_burst: u8, f: impl FnOnce(&mut UsbDevice<'_, TestDriver>)) {
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&config)),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_bulk_out(Some(0x01.into()), burst(max_burst));
    alt.endpoint_bulk_in(Some(0x82.into()), burst(max_burst));
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_interrupt_in(Some(0x83.into()), 64, 1);
    alt.endpoint_isochronous_out(
        Some(0x04.into()),
        64,
        1,
        SynchronizationType::Asynchronous,
        UsageType::DataEndpoint,
        &[],
        EndpointOptions::new(),
    );
    drop(function);
    f(&mut builder.build());
}

fn request(
    usb: &mut UsbDevice<'_, TestDriver>,
    request_type: u8,
    request: u8,
    value: u16,
    index: u16,
    length: u16,
) -> Response {
    let value = value.to_le_bytes();
    let index = index.to_le_bytes();
    let length = length.to_le_bytes();
    block_on(usb.handle_control([
        request_type,
        request,
        value[0],
        value[1],
        index[0],
        index[1],
        length[0],
        length[1],
    ]));
    usb.bus.response.take().unwrap()
}

fn endpoint_request(usb: &mut UsbDevice<'_, TestDriver>, code: u8, index: u16) -> Response {
    if code == Request::GET_STATUS {
        request(usb, 0x82, code, 0, index, 2)
    } else {
        request(usb, 0x02, code, 0, index, 0)
    }
}

fn assert_rejected(usb: &mut UsbDevice<'_, TestDriver>, code: u8, index: u16) {
    let calls = usb.bus.halt_calls;
    assert_eq!(endpoint_request(usb, code, index), Response::Rejected);
    assert_eq!(usb.bus.halt_calls, calls);
}

fn configure(usb: &mut UsbDevice<'_, TestDriver>) {
    block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerDetected));
    block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::Full)));
    assert_eq!(request(usb, 0, Request::SET_ADDRESS, 1, 0, 0), Response::Accepted);
    assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 1, 0, 0), Response::Accepted);
}

#[test]
fn setup_event_from_poll_runs_the_control_request() {
    with_device_fullspeed(|usb| {
        // GET_STATUS of the device, then a suspend that ends `run_until_suspend()`.
        usb.bus.events.extend([
            Event::Setup([0x80, Request::GET_STATUS, 0, 0, 0, 0, 2, 0]),
            Event::Suspend,
        ]);
        block_on(usb.run_until_suspend());
        assert_eq!(usb.bus.response.take(), Some(Response::Status(0)));
        assert!(usb.inner.suspended);
        assert!(usb.bus.events.is_empty());
    });
}

#[test]
fn test_handle_control_endpoint_out_of_range() {
    with_device_fullspeed(|usb| {
        configure(usb);
        // Endpoint 9 is outside the controller's register array.
        block_on(usb.handle_control([0x82, 0, 0, 0, 0x89, 0, 2, 0]));
        assert_eq!(usb.bus.response.take(), Some(Response::Rejected));
        // SET_CONFIGURATION clears halt on the two bulk endpoints of alternate setting 0.
        assert_eq!(usb.bus.halt_calls, 2);
    });
}

#[test]
fn test_handle_control_endpoint_index() {
    with_device_fullspeed(|usb| {
        configure(usb);
        for index in 0..=u16::MAX {
            // Only these endpoints exist in the default alternate setting.
            if matches!(index, 0 | 0x80 | 1 | 0x82) {
                continue;
            }
            for code in [Request::GET_STATUS, Request::SET_FEATURE, Request::CLEAR_FEATURE] {
                assert_rejected(usb, code, index);
            }
        }
    });
}

#[test]
fn test_handle_control_endpoint_halt() {
    with_device_fullspeed(|usb| {
        configure(usb);
        for index in [1, 0x82] {
            assert_eq!(endpoint_request(usb, Request::GET_STATUS, index), Response::Status(0));
            assert_eq!(endpoint_request(usb, Request::SET_FEATURE, index), Response::Accepted);
            assert_eq!(endpoint_request(usb, Request::GET_STATUS, index), Response::Status(1));
            assert_eq!(endpoint_request(usb, Request::CLEAR_FEATURE, index), Response::Accepted);
            assert_eq!(endpoint_request(usb, Request::GET_STATUS, index), Response::Status(0));
        }
        // 2 clears from SET_CONFIGURATION, then 5 halt operations on each of the 2 bulk endpoints.
        assert_eq!(usb.bus.halt_calls, 12);
    });
}

#[test]
fn test_handle_control_endpoint_state() {
    with_device_fullspeed(|usb| {
        let assert_unconfigured = |usb: &mut UsbDevice<'_, TestDriver>| {
            for index in [1, 0x82, 0x83, 4] {
                for code in [Request::GET_STATUS, Request::SET_FEATURE, Request::CLEAR_FEATURE] {
                    assert_rejected(usb, code, index);
                }
            }
        };
        assert_unconfigured(usb);
        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerDetected));
        assert_unconfigured(usb);
        assert_eq!(request(usb, 0, Request::SET_ADDRESS, 1, 0, 0), Response::Accepted);
        assert_unconfigured(usb);
        assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 1, 0, 0), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 1), Response::Status(0));
        assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 0, 0, 0), Response::Accepted);
        assert_unconfigured(usb);
        configure(usb);
        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::Full)));
        assert_unconfigured(usb);
        configure(usb);
        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerRemoved));
        assert_unconfigured(usb);
        configure(usb);
        block_on(usb.disable());
        assert_unconfigured(usb);
    });
}

#[test]
fn test_handle_control_endpoint_alt_setting() {
    with_device_fullspeed(|usb| {
        configure(usb);
        assert_eq!(request(usb, 1, Request::SET_INTERFACE, 1, 0, 0), Response::Accepted);
        for code in [Request::GET_STATUS, Request::SET_FEATURE, Request::CLEAR_FEATURE] {
            for index in [1, 0x82, 3, 0x84] {
                assert_rejected(usb, code, index);
            }
        }
        assert_eq!(endpoint_request(usb, Request::SET_FEATURE, 0x83), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 0x83), Response::Status(1));
        assert_eq!(endpoint_request(usb, Request::CLEAR_FEATURE, 0x83), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 0x83), Response::Status(0));

        // Isochronous endpoints exist, but have no halt feature.
        let calls = usb.bus.halt_calls;
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 4), Response::Status(0));
        assert_rejected(usb, Request::SET_FEATURE, 4);
        assert_rejected(usb, Request::CLEAR_FEATURE, 4);
        assert_eq!(usb.bus.halt_calls, calls);

        assert_eq!(request(usb, 1, Request::SET_INTERFACE, 0, 0, 0), Response::Accepted);
        for code in [Request::GET_STATUS, Request::SET_FEATURE, Request::CLEAR_FEATURE] {
            assert_rejected(usb, code, 0x83);
            assert_rejected(usb, code, 4);
        }
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 1), Response::Status(0));
    });
}

#[test]
fn test_handle_control_endpoint_zero() {
    with_device_fullspeed(|usb| {
        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerDetected));
        for index in [0, 0x80] {
            assert_rejected(usb, Request::GET_STATUS, index);
        }
        assert_eq!(request(usb, 0, Request::SET_ADDRESS, 1, 0, 0), Response::Accepted);
        for configuration in [0, 1] {
            assert_eq!(
                request(usb, 0, Request::SET_CONFIGURATION, configuration, 0, 0),
                Response::Accepted
            );
            for index in [0, 0x80] {
                assert_eq!(endpoint_request(usb, Request::GET_STATUS, index), Response::Status(0));
                assert_rejected(usb, Request::SET_FEATURE, index);
                assert_rejected(usb, Request::CLEAR_FEATURE, index);
            }
        }
        // SET_CONFIGURATION(0) disables endpoints. SET_CONFIGURATION(1) clears the two bulk endpoints.
        // Endpoint 0 does not take part.
        assert_eq!(usb.bus.halt_calls, 2);
    });
}

#[test]
fn test_handle_control_endpoint_request_fields() {
    with_device_fullspeed(|usb| {
        configure(usb);
        for (value, length) in [(1, 2), (0, 0), (0, 1), (0, 3)] {
            assert_eq!(
                request(usb, 0x82, Request::GET_STATUS, value, 1, length),
                Response::Rejected
            );
        }
        for code in [Request::SET_FEATURE, Request::CLEAR_FEATURE] {
            for (value, length) in [(1, 0), (0, 1)] {
                assert_eq!(request(usb, 0x02, code, value, 1, length), Response::Rejected);
            }
        }
        // The rejected requests do not touch halt. The 2 calls are the clears from SET_CONFIGURATION.
        assert_eq!(usb.bus.halt_calls, 2);
    });
}

struct AddressHandler<'a>(&'a Cell<Option<u8>>);

impl Handler for AddressHandler<'_> {
    fn addressed(&mut self, addr: u8) {
        self.0.set(Some(addr));
    }
}

#[test]
fn remote_wakeup_follows_configuration_support() {
    with_device_fullspeed(|usb| {
        configure(usb);
        assert_eq!(
            request(
                usb,
                0,
                Request::SET_FEATURE,
                Request::FEATURE_DEVICE_REMOTE_WAKEUP,
                0,
                0
            ),
            Response::Rejected
        );
        assert_eq!(
            request(
                usb,
                0,
                Request::CLEAR_FEATURE,
                Request::FEATURE_DEVICE_REMOTE_WAKEUP,
                0,
                0
            ),
            Response::Rejected
        );
        assert_eq!(request(usb, 0x80, Request::GET_STATUS, 0, 0, 2), Response::Status(0));
    });

    let mut config = Config::new(0x1234, 0x5678);
    config.supports_remote_wakeup = true;
    with_config(config, |usb| {
        configure(usb);
        assert_eq!(
            request(
                usb,
                0,
                Request::SET_FEATURE,
                Request::FEATURE_DEVICE_REMOTE_WAKEUP,
                0,
                0
            ),
            Response::Accepted
        );
        assert_eq!(
            request(usb, 0x80, Request::GET_STATUS, 0, 0, 2),
            Response::Status(0x0002)
        );
        assert_eq!(
            request(
                usb,
                0,
                Request::CLEAR_FEATURE,
                Request::FEATURE_DEVICE_REMOTE_WAKEUP,
                0,
                0
            ),
            Response::Accepted
        );
        assert_eq!(request(usb, 0x80, Request::GET_STATUS, 0, 0, 2), Response::Status(0));
    });
}

#[test]
fn get_status_reports_self_powered() {
    let mut config = Config::new(0x1234, 0x5678);
    config.self_powered = true;
    with_config(config, |usb| {
        configure(usb);
        assert_eq!(
            request(usb, 0x80, Request::GET_STATUS, 0, 0, 2),
            Response::Status(0x0001)
        );
    });
}

#[test]
fn interface_requests_require_configured_state() {
    with_device_fullspeed(|usb| {
        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerDetected));
        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::Full)));
        assert_eq!(request(usb, 0, Request::SET_ADDRESS, 1, 0, 0), Response::Accepted);

        assert_eq!(request(usb, 0x01, Request::SET_INTERFACE, 1, 0, 0), Response::Rejected);
        assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Rejected);
        assert_eq!(request(usb, 0x81, Request::GET_STATUS, 0, 0, 2), Response::Rejected);
        // The rejected SET_INTERFACE must not enable alternate setting 1.
        assert!(!usb.bus.io.is_enabled(0x83));

        assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 1, 0, 0), Response::Accepted);
        assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Status(0));
        assert_eq!(request(usb, 0x81, Request::GET_STATUS, 0, 0, 2), Response::Status(0));
        assert_eq!(request(usb, 0x01, Request::SET_INTERFACE, 1, 0, 0), Response::Accepted);
        assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Status(1));

        // The high byte of an interface wIndex is reserved.
        assert_eq!(
            request(usb, 0x01, Request::SET_INTERFACE, 0, 0x0100, 0),
            Response::Rejected
        );
        assert_eq!(
            request(usb, 0x81, Request::GET_INTERFACE, 0, 0x0100, 1),
            Response::Rejected
        );
        assert_eq!(
            request(usb, 0x81, Request::GET_STATUS, 0, 0x0100, 2),
            Response::Rejected
        );
        assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Status(1));
    });
}

#[test]
fn get_descriptor_rejects_nonzero_index() {
    with_device_fullspeed(|usb| {
        configure(usb);
        for dtype in [
            descriptor_type::DEVICE,
            descriptor_type::CONFIGURATION,
            descriptor_type::BOS,
        ] {
            assert_eq!(
                request(usb, 0x80, Request::GET_DESCRIPTOR, u16::from(dtype) << 8 | 1, 0, 18),
                Response::Rejected
            );
        }

        let mut buf = [0u8; 32];
        let req = Request {
            direction: Direction::In,
            request_type: RequestType::Standard,
            recipient: Recipient::Device,
            request: Request::GET_DESCRIPTOR,
            value: u16::from(descriptor_type::CONFIGURATION) << 8,
            index: 0,
            length: 9,
        };
        assert!(matches!(
            block_on(usb.inner.handle_control_in(&mut usb.bus, req, &mut buf)),
            InResponse::Accepted(_)
        ));
    });

    #[cfg(feature = "high-speed")]
    with_config(high_speed(), |usb| {
        configure(usb);
        assert_eq!(
            request(
                usb,
                0x80,
                Request::GET_DESCRIPTOR,
                u16::from(descriptor_type::DEVICE_QUALIFIER) << 8 | 1,
                0,
                10
            ),
            Response::Rejected
        );
        let mut buf = [0u8; 16];
        let req = Request {
            direction: Direction::In,
            request_type: RequestType::Standard,
            recipient: Recipient::Device,
            request: Request::GET_DESCRIPTOR,
            value: u16::from(descriptor_type::DEVICE_QUALIFIER) << 8,
            index: 0,
            length: 10,
        };
        match block_on(usb.inner.handle_control_in(&mut usb.bus, req, &mut buf)) {
            InResponse::Accepted(data) => assert_eq!(data.len(), 10),
            InResponse::Rejected => panic!("device qualifier index 0 should be accepted"),
        }
    });
}

#[test]
fn set_address_zero_returns_to_default() {
    let seen = Cell::new(None);
    let mut handler = AddressHandler(&seen);
    let mut config_descriptor = [0; 64];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    builder.handler(&mut handler);
    let usb = &mut builder.build();

    block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerDetected));
    block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::Full)));

    assert_eq!(request(usb, 0, Request::SET_ADDRESS, 0, 0, 0), Response::Accepted);
    assert_eq!(seen.get(), None);
    assert_eq!(usb.inner.device_state, UsbDeviceState::Default);
    assert_eq!(endpoint_request(usb, Request::GET_STATUS, 0), Response::Rejected);

    assert_eq!(request(usb, 0, Request::SET_ADDRESS, 4, 0, 0), Response::Accepted);
    assert_eq!(seen.get(), Some(4));
    assert_eq!(usb.inner.device_state, UsbDeviceState::Addressed);
    assert_eq!(endpoint_request(usb, Request::GET_STATUS, 0), Response::Status(0));

    assert_eq!(request(usb, 0, Request::SET_ADDRESS, 0, 0, 0), Response::Accepted);
    assert_eq!(seen.get(), Some(0));
    assert_eq!(usb.inner.address, 0);
    assert_eq!(usb.inner.device_state, UsbDeviceState::Default);
    assert_eq!(endpoint_request(usb, Request::GET_STATUS, 0), Response::Rejected);

    with_device_fullspeed(|usb| {
        configure(usb);
        assert_eq!(request(usb, 0, Request::SET_ADDRESS, 0, 0, 0), Response::Rejected);
        assert_eq!(usb.inner.device_state, UsbDeviceState::Configured);
        assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Status(0));
    });
}

#[test]
fn configuration_and_alt_setting_clear_halt() {
    with_device_fullspeed(|usb| {
        configure(usb);
        assert_eq!(endpoint_request(usb, Request::SET_FEATURE, 1), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 1), Response::Status(1));

        assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 1, 0, 0), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 1), Response::Status(0));

        assert_eq!(endpoint_request(usb, Request::SET_FEATURE, 1), Response::Accepted);
        assert_eq!(request(usb, 0x01, Request::SET_INTERFACE, 0, 0, 0), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 1), Response::Status(0));

        // Alternate setting 1 also has an isochronous endpoint. Clearing halt must skip it.
        assert_eq!(request(usb, 0x01, Request::SET_INTERFACE, 1, 0, 0), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::SET_FEATURE, 0x83), Response::Accepted);
        assert_eq!(request(usb, 0x01, Request::SET_INTERFACE, 1, 0, 0), Response::Accepted);
        assert_eq!(endpoint_request(usb, Request::GET_STATUS, 0x83), Response::Status(0));
    });
}

/// The manufacturer string descriptor the device returns for `manufacturer`.
fn manufacturer_string_descriptor(manufacturer: &str) -> std::vec::Vec<u8> {
    let mut control_buf = [0; 512];
    manufacturer_string_descriptor_with_control_buf(manufacturer, &mut control_buf)
}

/// The manufacturer string descriptor the device returns when its control buffer is `control_buf` bytes.
fn manufacturer_string_descriptor_with_control_buf(manufacturer: &str, control_buf: &mut [u8]) -> std::vec::Vec<u8> {
    // The real driver hands its control buffer to the descriptor code as the scratch buffer, so
    // size the scratch buffer the same way.
    let control_buf_len = control_buf.len();
    let mut config = Config::new(0x1234, 0x5678);
    config.manufacturer = Some(manufacturer);
    let mut config_descriptor = [0; 64];
    let mut bos_descriptor = [0; 64];
    let builder = Builder::new(
        TestDriver::new(driver_speed(&config)),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        control_buf,
    );
    let mut usb = builder.build();

    let req = Request::parse(&[
        0x80,
        Request::GET_DESCRIPTOR,
        1,
        descriptor_type::STRING,
        0x09,
        0x04,
        0xff,
        0,
    ]);
    let mut buf = std::vec![0; control_buf_len];
    match usb.inner.handle_get_descriptor(req, &mut buf) {
        InResponse::Accepted(data) => data.to_vec(),
        InResponse::Rejected => panic!("manufacturer string should be accepted"),
    }
}

#[test]
fn long_string_descriptor_is_truncated_to_fit_blength() {
    // bLength is one byte, so a string descriptor holds at most 126 UTF-16 code units.
    let data = manufacturer_string_descriptor(&"a".repeat(200));
    assert_eq!(data.len(), 254);
    assert_eq!(data[0], 254);
    assert_eq!(data[1], descriptor_type::STRING);
    assert!(data[2..].chunks(2).all(|c| c == [b'a', 0]));

    // A string that fits is not changed.
    let data = manufacturer_string_descriptor(&"a".repeat(126));
    assert_eq!(data.len(), 254);

    // A character outside the BMP is two code units. It is dropped, not split, when only one fits.
    let data = manufacturer_string_descriptor(&("a".repeat(125) + "\u{1F600}"));
    assert_eq!(data.len(), 252);
    assert_eq!(data[0], 252);
}

#[test]
fn long_string_descriptor_is_truncated_to_fit_a_small_control_buffer() {
    // A control buffer below 255 bytes cannot hold a full-length descriptor. The string is cut to
    // the buffer instead of overrunning it, so a short control buffer does not panic.
    let mut control_buf = [0; 64];
    let data = manufacturer_string_descriptor_with_control_buf(&"a".repeat(200), &mut control_buf);
    assert_eq!(data.len(), 62);
    assert_eq!(data[0], 62);
    assert_eq!(data[1], descriptor_type::STRING);
    assert!(data[2..].chunks(2).all(|c| c == [b'a', 0]));

    // The same holds for the 7-byte control buffers the examples use.
    let mut control_buf = [0; 7];
    let data = manufacturer_string_descriptor_with_control_buf(&"a".repeat(200), &mut control_buf);
    assert_eq!(data.len(), 6);
    assert_eq!(data[0], 6);
    assert!(data[2..].chunks(2).all(|c| c == [b'a', 0]));
}

struct AltSettingHandler<'a>(&'a Cell<Option<(u8, u8)>>);

impl Handler for AltSettingHandler<'_> {
    fn set_alternate_setting(&mut self, iface: InterfaceNumber, alternate_setting: u8) {
        self.0.set(Some((iface.0, alternate_setting)));
    }
}

#[test]
fn set_configuration_resets_alt_settings() {
    let seen = Cell::new(None);
    let mut handler = AltSettingHandler(&seen);
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_bulk_out(Some(0x01.into()), EndpointOptions::new());
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_interrupt_in(Some(0x83.into()), 64, 1);
    drop(function);
    builder.handler(&mut handler);
    let usb = &mut builder.build();

    configure(usb);
    assert_eq!(request(usb, 0x01, Request::SET_INTERFACE, 1, 0, 0), Response::Accepted);
    assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Status(1));
    assert_eq!(seen.get(), Some((0, 1)));

    // USB 2.0 §9.1.1.5: a (re)configured device is in alternate setting zero,
    // even if the host selects the configuration that is already active.
    assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 1, 0, 0), Response::Accepted);
    assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Status(0));
    assert_eq!(seen.get(), Some((0, 0)));
    assert!(usb.bus.io.is_enabled(0x01));
    assert!(!usb.bus.io.is_enabled(0x83));

    // Deconfiguring and configuring again also starts from alternate setting zero.
    assert_eq!(request(usb, 0x01, Request::SET_INTERFACE, 1, 0, 0), Response::Accepted);
    assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 0, 0, 0), Response::Accepted);
    assert_eq!(seen.get(), Some((0, 0)));
    assert_eq!(request(usb, 0, Request::SET_CONFIGURATION, 1, 0, 0), Response::Accepted);
    assert_eq!(request(usb, 0x81, Request::GET_INTERFACE, 0, 0, 1), Response::Status(0));
    assert!(usb.bus.io.is_enabled(0x01));
    assert!(!usb.bus.io.is_enabled(0x83));
}

#[cfg(feature = "host")]
#[test]
fn test_ccid_device_and_host_interop() {
    let driver = TestDriver::default();
    let config = Config::new(0x1209, 0x0001);
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 256];
    let mut control_buf = [0; 64];

    let mut state = crate::class::ccid::device::State::new();
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let ccid_config = crate::class::ccid::device::Config { ..Default::default() };
    let _ccid = crate::class::ccid::device::CcidDevice::new(&mut builder, &mut state, ccid_config);
    let usb = builder.build();
    drop(usb);

    let info = crate::class::ccid::host::find_ccid(&config_descriptor).expect("CCID interface should be found");
    assert_eq!(info.interface_number, 0);
    assert_eq!(info.slots, 1);
    assert_eq!(info.bulk_in.1, 64);
    assert_eq!(info.bulk_out.1, 64);
}

#[test]
fn test_endpoint_stall_from_class() {
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    let mut ep_out = alt.endpoint_bulk_out(Some(0x01.into()), EndpointOptions::new());
    drop(function);
    let mut usb = builder.build();

    configure(&mut usb);
    assert!(!ep_out.is_stalled());

    // A class driver can reject traffic on its own endpoint, and the host sees the halt.
    block_on(ep_out.set_stalled(true));
    assert!(ep_out.is_stalled());
    assert_eq!(endpoint_request(&mut usb, Request::GET_STATUS, 1), Response::Status(1));

    // The host clearing the halt recovers the endpoint, without the class doing anything.
    assert_eq!(
        endpoint_request(&mut usb, Request::CLEAR_FEATURE, 1),
        Response::Accepted
    );
    assert!(!ep_out.is_stalled());
    assert_eq!(endpoint_request(&mut usb, Request::GET_STATUS, 1), Response::Status(0));

    // The class can also clear its own stall.
    block_on(ep_out.set_stalled(true));
    assert_eq!(endpoint_request(&mut usb, Request::GET_STATUS, 1), Response::Status(1));
    block_on(ep_out.set_stalled(false));
    assert_eq!(endpoint_request(&mut usb, Request::GET_STATUS, 1), Response::Status(0));
}

#[test]
fn test_bluetooth_hci_device_descriptors() {
    let mut state = crate::class::bth::State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let bth = crate::class::bth::BluetoothHci::new(&mut builder, &mut state, crate::class::bth::Config::default());
    let _ = bth;
    let usb = builder.build();
    drop(usb);

    let desc = &config_descriptor[..];
    // Find Interface descriptor (bLength = 9, bDescriptorType = 4, class = 0xE0, subclass = 0x01, proto = 0x01)
    let iface = desc
        .windows(9)
        .find(|w| w[0] == 9 && w[1] == 4 && w[5] == 0xE0 && w[6] == 0x01 && w[7] == 0x01)
        .expect("Bluetooth HCI interface descriptor not found");
    assert_eq!(iface[4], 3); // 3 endpoints (Event IN, ACL OUT, ACL IN)
}

#[test]
fn test_cdc_ecm_device_descriptors() {
    let mut state = crate::class::cdc_ecm::device::State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let ecm = crate::class::cdc_ecm::device::CdcEcmClass::new(
        &mut builder,
        &mut state,
        crate::class::cdc_ecm::device::Config::new([0x02, 0x00, 0x00, 0x00, 0x00, 0x01]),
    );
    let _ = ecm;
    let usb = builder.build();
    drop(usb);

    let desc = &config_descriptor[..];
    // Find CDC ECM Control Interface (bLength = 9, bDescriptorType = 4, class = 0x02, subclass = 0x06, proto = 0x00)
    let iface = desc
        .windows(9)
        .find(|w| w[0] == 9 && w[1] == 4 && w[5] == 0x02 && w[6] == 0x06 && w[7] == 0x00)
        .expect("CDC ECM control interface descriptor not found");
    assert_eq!(iface[4], 1); // 1 interrupt endpoint

    // Find Ethernet functional descriptor (bLength = 13, bDescriptorType = 0x24, subtype = 0x0F)
    let eth_desc = desc
        .windows(13)
        .find(|w| w[0] == 13 && w[1] == 0x24 && w[2] == 0x0F)
        .expect("Ethernet functional descriptor not found");
    // wMaxSegmentSize = 1514 (0x05ea)
    assert_eq!(eth_desc[8], 0xea);
    assert_eq!(eth_desc[9], 0x05);
}

#[test]
fn cdc_acm_send_break_is_advertised_and_reported_when_enabled() {
    use crate::class::cdc_acm::device::{Break, CdcAcmClass, Config as AcmConfig, State};

    let mut state = State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut acm_config = AcmConfig::new();
    acm_config.send_break = true;
    let class = CdcAcmClass::new(&mut builder, &mut state, acm_config);
    let mut usb = builder.build();

    // `configure()` resets the bus, so the class reports a `Stop` first.
    configure(&mut usb);
    assert_eq!(class.take_break(), Some(Break::Stop));
    // Start a break that lasts until the host stops it.
    assert_eq!(request(&mut usb, 0x21, 0x23, 0xFFFF, 0, 0), Response::Accepted);
    assert_eq!(class.take_break(), Some(Break::UntilStopped));
    block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerRemoved));
    assert_eq!(class.take_break(), Some(Break::Stop));

    drop(class);
    drop(usb);
    // D1 and D2 set: line coding and SEND_BREAK.
    assert!(config_descriptor.windows(4).any(|w| w == [4, 0x24, 0x02, 0x06]));
}

#[test]
fn cdc_acm_send_break_is_rejected_by_default() {
    use crate::class::cdc_acm::device::{CdcAcmClass, Config as AcmConfig, State};

    let mut state = State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let class = CdcAcmClass::new(&mut builder, &mut state, AcmConfig::new());
    let mut usb = builder.build();

    configure(&mut usb);
    assert_eq!(request(&mut usb, 0x21, 0x23, 0xFFFF, 0, 0), Response::Rejected);
    assert_eq!(class.take_break(), None);

    drop(class);
    drop(usb);
    // Only D1 set: no SEND_BREAK.
    assert!(config_descriptor.windows(4).any(|w| w == [4, 0x24, 0x02, 0x02]));
}

#[test]
fn cdc_acm_notification_endpoint_fits_serial_state() {
    use crate::class::cdc_acm::device::{CdcAcmClass, Config as AcmConfig, State};

    let mut state = State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let class = CdcAcmClass::new(&mut builder, &mut state, AcmConfig::new());
    let (_sender, _receiver, _control, _notifier) = class.split_with_notifier();
    drop(builder.build());

    // The 10-byte SERIAL_STATE notification has to fit in one packet.
    let endpoint = config_descriptor
        .windows(7)
        .find(|w| w[0] == 7 && w[1] == 5 && w[3] == 0x03)
        .expect("interrupt endpoint descriptor not found");
    // wMaxPacketSize 16, bInterval 255.
    assert_eq!(endpoint[4..7], [16, 0, 255]);
}

#[test]
fn test_printer_device_descriptors() {
    let mut state = crate::class::printer::device::State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let printer = crate::class::printer::device::PrinterClass::new(
        &mut builder,
        &mut state,
        crate::class::printer::device::Config {
            device_id: Some("MFG:Generic;MDL:ThermalPrinter;CMD:ESC/POS;CLS:PRINTER;"),
            initial_status: crate::class::printer::PortStatus::default(),
            ..Default::default()
        },
    );
    let _ = printer;
    let usb = builder.build();
    drop(usb);

    let desc = &config_descriptor[..];
    // Find Printer Interface descriptor (bLength = 9, bDescriptorType = 4, class = 0x07, subclass = 0x01, proto = 0x02)
    let iface = desc
        .windows(9)
        .find(|w| w[0] == 9 && w[1] == 4 && w[5] == 0x07 && w[6] == 0x01 && w[7] == 0x02)
        .expect("Printer interface descriptor not found");
    assert_eq!(iface[4], 2); // 2 bulk endpoints (OUT and IN)
}

#[test]
fn test_vendor_device_descriptors() {
    let mut state = crate::class::vendor::State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 256];
    let mut msos_descriptor = [0; 256];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );

    let config = crate::class::vendor::Config::new().with_interface_name("Vendor Bulk Interface");
    #[cfg(feature = "msos")]
    let config = config.with_winusb(&["{12345678-1234-1234-1234-123456789ABC}"]);
    #[cfg(feature = "webusb")]
    let config = config.with_webusb(Some(crate::class::vendor::Url::new("https://example.com")), 0x42);

    let vendor = crate::class::vendor::VendorClass::new(&mut builder, &mut state, config);
    assert_eq!(vendor.max_packet_size(), 64);
    assert_eq!(vendor.interface().0, 0);

    let mut usb = builder.build();
    let usage = usb.buffer_usage();
    let device = get_descriptor(&mut usb, descriptor_type::DEVICE).unwrap();
    let bos = get_descriptor(&mut usb, descriptor_type::BOS);
    assert_eq!(&device[2..4], &[if bos.is_some() { 0x10 } else { 0 }, 2]);
    assert_eq!(usage.bos_descriptor_used, bos.as_ref().map_or(0, |b| b.len()));
    #[cfg(feature = "bos")]
    {
        let bos = bos.unwrap();
        assert_eq!(u16::from_le_bytes([bos[2], bos[3]]) as usize, bos.len());
        assert_eq!(
            bos[4],
            1 + u8::from(cfg!(feature = "msos")) + u8::from(cfg!(feature = "webusb"))
        );
    }
    #[cfg(not(feature = "bos"))]
    assert_eq!(bos, None);

    let url = request(&mut usb, 0xc0, 0x42, 1, 2, 255);
    #[cfg(feature = "webusb")]
    assert_eq!(url, Response::Data(b"\x0e\x03\x01example.com".to_vec()));
    #[cfg(not(feature = "webusb"))]
    assert_eq!(url, Response::Rejected);

    let msos = request(&mut usb, 0xc0, 2, 0, 7, 255);
    #[cfg(feature = "msos")]
    {
        let Response::Data(data) = msos else { panic!() };
        assert_eq!(usage.msos_descriptor_used, data.len());
        assert_eq!(u16::from_le_bytes([data[8], data[9]]) as usize, data.len());
        // Check the MS OS 2.0 descriptor contains WINUSB.
        assert!(data.windows(6).any(|w| w == b"WINUSB"));
    }
    #[cfg(not(feature = "msos"))]
    {
        assert_eq!(usage.msos_descriptor_used, 0);
        assert_eq!(msos, Response::Rejected);
    }
    drop(usb);

    let desc = &config_descriptor[..];
    // Find Interface descriptor (bLength = 9, bDescriptorType = 4, class = 0xFF, subclass = 0x00, proto = 0x00)
    let iface = desc
        .windows(9)
        .find(|w| w[0] == 9 && w[1] == 4 && w[5] == 0xFF && w[6] == 0x00 && w[7] == 0x00)
        .expect("Vendor interface descriptor not found");
    assert_eq!(iface[4], 2); // 2 endpoints (Bulk OUT, Bulk IN)

    #[cfg(feature = "webusb")]
    {
        // Check the BOS descriptor header (bLength and type) and WebUSB platform capability UUID.
        assert_eq!(&bos_descriptor[..2], &[5, descriptor_type::BOS]);
        assert!(bos_descriptor.windows(16).any(|w| w
            == [
                0x38, 0xB6, 0x08, 0x34, 0xA9, 0x09, 0xA0, 0x47, 0x8B, 0xFD, 0xA0, 0x76, 0x88, 0x15, 0xB6, 0x65,
            ]));
    }
}

#[cfg(all(feature = "msos", feature = "webusb"))]
#[test]
fn mtp_and_vendor_route_shared_code_by_index() {
    use crate::class::{mtp, vendor};

    const CODE: u8 = 0x42;
    let mut mtp_state = mtp::State::new();
    let mut vendor_state = vendor::State::new();
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 128];
    let mut msos_descriptor = [0; 256];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    builder.msos_descriptor(msos::windows_version::WIN8_1, CODE);
    let mtp = mtp::MtpClass::new(&mut builder, &mut mtp_state, mtp::Config::new().with_msos(true));
    let config = vendor::Config::new()
        .with_winusb(&["{12345678-1234-1234-1234-123456789ABC}"])
        .with_webusb(Some(vendor::Url::new("https://example.com")), CODE);
    let vendor = vendor::VendorClass::new(&mut builder, &mut vendor_state, config);
    assert_eq!((mtp.interface().0, vendor.interface().0), (0, 1));

    let mut usb = builder.build();
    assert_eq!(
        request(&mut usb, 0xc0, CODE, 1, 2, 255),
        Response::Data(b"\x0e\x03\x01example.com".to_vec())
    );
    for value in [0, 1] {
        assert_eq!(request(&mut usb, 0xc0, CODE, value, 3, 255), Response::Rejected);
    }

    let Response::Data(data) = request(&mut usb, 0xc0, CODE, 0, 7, 255) else {
        panic!("MS OS descriptor request rejected")
    };
    assert_eq!(u16::from_le_bytes([data[8], data[9]]) as usize, data.len());
    let configuration = &data[10..];
    assert_eq!(configuration[..4], [8, 0, 1, 0]);
    assert_eq!(
        u16::from_le_bytes([configuration[6], configuration[7]]) as usize,
        configuration.len()
    );
    let mut functions = &configuration[8..];
    for (interface, id) in [(0, b"MTP\0\0\0\0\0"), (1, b"WINUSB\0\0")] {
        let len = u16::from_le_bytes([functions[6], functions[7]]) as usize;
        let (subset, rest) = functions.split_at(len);
        assert_eq!(subset[..6], [8, 0, 2, 0, interface, 0]);
        assert_eq!(subset[8..12], [20, 0, 3, 0]);
        assert_eq!(&subset[12..20], id);
        functions = rest;
    }
    assert!(functions.is_empty());
}

#[cfg(feature = "webusb")]
#[test]
fn webusb_maximum_landing_url() {
    use crate::class::web_usb::device::{Config as WebConfig, State, Url, WebUsb};

    let url = "x".repeat(252);
    let config = WebConfig {
        max_packet_size: 64,
        landing_url: Some(Url::new(&url)),
        vendor_code: 0x41,
    };
    let mut state = State::new();
    let mut config_descriptor = [0; 64];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 255];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    WebUsb::configure(&mut builder, &mut state, &config);
    let mut usb = builder.build();
    let bos = get_descriptor(&mut usb, descriptor_type::BOS).unwrap();
    assert_eq!(&bos[34..], &[0x41, 1]);
    let Response::Data(data) = request(&mut usb, 0xc0, 0x41, 1, 2, 255) else {
        panic!("WebUSB GET_URL rejected")
    };
    assert_eq!(&data[..3], &[255, 3, 255]);
    assert_eq!(&data[3..], url.as_bytes());
}

#[test]
fn cmsis_dap_descriptors() {
    use crate::class::cmsis_dap_v2::device::{CmsisDapV2Class, State};

    let mut state = State::new();
    let mut config_descriptor = [0; 64];
    let mut bos_descriptor = [0; 64];
    let mut msos_descriptor = [0; 256];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    #[cfg(feature = "msos")]
    builder.msos_descriptor(msos::windows_version::WIN8_1, 0x51);
    let _dap = CmsisDapV2Class::new(&mut builder, &mut state, Default::default());
    let mut usb = builder.build();
    let config = get_descriptor(&mut usb, descriptor_type::CONFIGURATION).unwrap();
    assert!(config.windows(8).any(|w| w == [9, 4, 0, 0, 2, 0xff, 0, 0]));
    let response = request(&mut usb, 0xc0, 0x51, 0, 7, 255);
    #[cfg(feature = "msos")]
    assert!(matches!(response, Response::Data(bytes) if bytes.windows(6).any(|w| w == b"WINUSB")));
    #[cfg(not(feature = "msos"))]
    assert_eq!(response, Response::Rejected);
}

struct RecordingHandler<'a> {
    iface: InterfaceNumber,
    calls: &'a Cell<u32>,
    alt_calls: &'a Cell<u32>,
}

impl Handler for RecordingHandler<'_> {
    fn control_out(&mut self, req: Request, _data: &[u8]) -> Option<OutResponse> {
        if req.recipient == Recipient::Interface {
            self.calls.set(self.calls.get() + 1);
            Some(OutResponse::Accepted)
        } else {
            None
        }
    }

    fn set_alternate_setting(&mut self, iface: InterfaceNumber, _alternate_setting: u8) {
        if iface == self.iface {
            self.alt_calls.set(self.alt_calls.get() + 1);
        }
    }
}

impl InterfaceHandler for RecordingHandler<'_> {
    fn owns(&self, iface: InterfaceNumber) -> bool {
        iface == self.iface
    }
}

#[test]
fn routed_handlers_only_see_their_interfaces() {
    let a_calls = Cell::new(0);
    let b_calls = Cell::new(0);
    let a_alts = Cell::new(0);
    let b_alts = Cell::new(0);
    let mut a = RecordingHandler {
        iface: InterfaceNumber::new(0),
        calls: &a_calls,
        alt_calls: &a_alts,
    };
    let mut b = RecordingHandler {
        iface: InterfaceNumber::new(1),
        calls: &b_calls,
        alt_calls: &b_alts,
    };

    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let (iface_a, iface_b) = {
        let mut function = builder.function(0xff, 0, 0);
        let iface_a = {
            let mut iface = function.interface();
            let number = iface.interface_number();
            iface.alt_setting(0xff, 0, 0, None);
            number
        };
        let iface_b = {
            let mut iface = function.interface();
            let number = iface.interface_number();
            iface.alt_setting(0xff, 0, 0, None);
            number
        };
        (iface_a, iface_b)
    };

    builder.interface_handler(&mut a);
    builder.interface_handler(&mut b);
    let mut usb = builder.build();
    configure(&mut usb);

    a_calls.set(0);
    b_calls.set(0);
    a_alts.set(0);
    b_alts.set(0);

    assert_eq!(
        request(&mut usb, 0x21, 0x01, 0, iface_a.0 as u16, 0),
        Response::Accepted
    );
    assert_eq!(a_calls.get(), 1);
    assert_eq!(b_calls.get(), 0);

    assert_eq!(
        request(&mut usb, 0x21, 0x01, 0, iface_b.0 as u16, 0),
        Response::Accepted
    );
    assert_eq!(a_calls.get(), 1);
    assert_eq!(b_calls.get(), 1);

    // Device-recipient requests must not reach interface handlers.
    assert_eq!(request(&mut usb, 0x40, 0x01, 0, 0, 0), Response::Rejected);
    assert_eq!(a_calls.get(), 1);
    assert_eq!(b_calls.get(), 1);

    // A bus reset delivers set_alternate_setting only to the owning handler.
    block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::Full)));
    assert_eq!(a_alts.get(), 1);
    assert_eq!(b_alts.get(), 1);
}

/// A high-speed device configuration.
#[cfg(feature = "high-speed")]
fn high_speed() -> Config<'static> {
    let mut config = Config::new(0x1234, 0x5678);
    config.max_speed = UsbDeviceSpeed::High;
    config
}

/// `wMaxPacketSize` and `bInterval` of the endpoint descriptor of `ep_addr` in `desc`.
#[cfg(feature = "high-speed")]
fn endpoint_fields(desc: &[u8], ep_addr: u8) -> (u16, u8) {
    desc.windows(7)
        .find(|w| w[0] == 7 && w[1] == descriptor_type::ENDPOINT && w[2] == ep_addr)
        .map(|w| (u16::from_le_bytes([w[4], w[5]]), w[6]))
        .expect("endpoint not found")
}

/// The descriptor `GET_DESCRIPTOR` returns for `dtype`, through the whole control request path.
fn get_descriptor(usb: &mut UsbDevice<'_, TestDriver>, dtype: u8) -> Option<std::vec::Vec<u8>> {
    match request(usb, 0x80, Request::GET_DESCRIPTOR, u16::from(dtype) << 8, 0, 255) {
        Response::Data(data) => Some(data),
        Response::Rejected => None,
        other => panic!("unexpected response {:?}", other),
    }
}

/// Builds a high-speed device with endpoints whose fields differ at full speed, and some that don't.
#[cfg(feature = "high-speed")]
fn with_high_speed_endpoints(f: impl FnOnce(&mut UsbDevice<'_, TestDriver>)) {
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&high_speed())),
        high_speed(),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);

    // 0x81: interrupt IN, 4 ms.
    alt.endpoint_interrupt_in(Some(0x81.into()), 64, 4);

    // 0x82: isochronous IN, 250 µs: 2 packets per ms at high speed, so 4 times the data per packet at full speed.
    let mut options = EndpointOptions::new();
    options.full_speed_max_packet_size = Some(256);
    alt.endpoint_isochronous_in_interval(
        Some(0x82.into()),
        64,
        EndpointInterval::from_microframes(2),
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
        options,
    );

    // 0x03: isochronous OUT, 4 ms: the same packets at both speeds, but a different bInterval.
    alt.endpoint_isochronous_out(
        Some(0x03.into()),
        64,
        4,
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
        EndpointOptions::new(),
    );

    // 0x04: interrupt OUT described with a raw bInterval of 42, the same at both speeds.
    let raw_ep = alt.alloc_endpoint_out(
        EndpointType::Interrupt,
        Some(0x04.into()),
        512,
        EndpointInterval::NONE,
        EndpointOptions::new(),
    );
    alt.endpoint_descriptor_raw(
        &raw_ep.info(),
        42,
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
    );

    // 0x85: isochronous IN allocated first and described later, from the interval it was allocated with.
    let mut options = EndpointOptions::new();
    options.full_speed_max_packet_size = Some(200);
    let late_ep = alt.alloc_endpoint_in(
        EndpointType::Isochronous,
        Some(0x85.into()),
        64,
        EndpointInterval::from_microframes(2),
        options,
    );
    assert_eq!(late_ep.info().interval, EndpointInterval::from_microframes(2));
    alt.endpoint_descriptor(
        &late_ep.info(),
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
    );

    // 0x86: isochronous IN, 3 ms: the driver gets the 4 ms the host polls with.
    let iso_3ms = alt.endpoint_isochronous_in(
        Some(0x86.into()),
        64,
        3,
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
        EndpointOptions::new(),
    );
    assert_eq!(iso_3ms.info().interval, EndpointInterval::from_ms(4));

    // 0x07 and 0x87: bulk.
    alt.endpoint_bulk_out(Some(0x07.into()), EndpointOptions::new());
    alt.endpoint_bulk_in(Some(0x87.into()), EndpointOptions::new());

    drop(function);
    f(&mut builder.build());
}

#[cfg(feature = "high-speed")]
const ENDPOINTS: [u8; 8] = [0x81, 0x82, 0x03, 0x04, 0x85, 0x86, 0x07, 0x87];

/// The endpoint fields of a configuration from `with_high_speed_endpoints` at high speed.
#[cfg(feature = "high-speed")]
const HIGH_SPEED_FIELDS: [(u16, u8); 8] = [
    (64, 6), // 4 ms = 2^(6-1) microframes
    (64, 2), // 2 microframes
    (64, 6), // 4 ms
    (512, 42),
    (64, 2),
    (64, 6),  // 3 ms, rounded up to 4 ms
    (512, 0), // bulk
    (512, 0),
];

/// The endpoint fields of a configuration from `with_high_speed_endpoints` at full speed.
#[cfg(feature = "high-speed")]
const FULL_SPEED_FIELDS: [(u16, u8); 8] = [
    (64, 4),  // 4 ms, linear
    (256, 1), // one frame
    (64, 3),  // 4 ms = 2^(3-1) frames
    (64, 42), // capped at 64, raw bInterval unchanged
    (200, 1),
    (64, 3),
    (64, 0),
    (64, 0),
];

#[cfg(feature = "high-speed")]
fn all_endpoint_fields(desc: &[u8]) -> [(u16, u8); 8] {
    ENDPOINTS.map(|addr| endpoint_fields(desc, addr))
}

#[cfg(feature = "high-speed")]
#[test]
fn high_speed_device_reports_the_descriptors_of_the_current_speed() {
    with_high_speed_endpoints(|usb| {
        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerDetected));

        for (speed, current, other) in [
            (Speed::High, HIGH_SPEED_FIELDS, FULL_SPEED_FIELDS),
            (Speed::Full, FULL_SPEED_FIELDS, HIGH_SPEED_FIELDS),
            (Speed::High, HIGH_SPEED_FIELDS, FULL_SPEED_FIELDS),
        ] {
            block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(speed)));

            let config = get_descriptor(usb, descriptor_type::CONFIGURATION).unwrap();
            let other_speed = get_descriptor(usb, descriptor_type::OTHER_SPEED_CONFIGURATION).unwrap();
            assert_eq!(config[1], descriptor_type::CONFIGURATION);
            assert_eq!(other_speed[1], descriptor_type::OTHER_SPEED_CONFIGURATION);
            assert_eq!(all_endpoint_fields(&config), current, "{:?}", speed);
            assert_eq!(all_endpoint_fields(&other_speed), other, "{:?}", speed);
            // Everything else is the same.
            assert_eq!(config.len(), other_speed.len());

            // The configuration descriptor is the current speed's again after an OTHER_SPEED_CONFIGURATION reply.
            let again = get_descriptor(usb, descriptor_type::CONFIGURATION).unwrap();
            assert_eq!(again, config);
        }
    });
}

#[cfg(feature = "high-speed")]
#[test]
fn high_speed_device_endpoint_configs() {
    with_high_speed_endpoints(|usb| {
        let sizes = allocated(usb, ENDPOINTS).map(|c| (c.max_packet_size, c.full_speed_max_packet_size));
        assert_eq!(
            sizes,
            [
                (64, 64),
                (64, 256),
                (64, 64),
                (512, 64),
                (64, 200),
                (64, 64),
                (512, 64),
                (512, 64)
            ]
        );
    });
}

#[cfg(feature = "high-speed")]
#[test]
fn high_speed_device_buffer_usage_includes_other_speed_fields() {
    with_high_speed_endpoints(|usb| {
        // Every endpoint has a field that differs.
        let fields = ENDPOINTS.len() * crate::descriptor::OTHER_SPEED_FIELDS_LEN;
        assert_eq!(
            usb.buffer_usage().config_descriptor_used,
            usb.inner.config_descriptor.len() + fields
        );
    });
}

#[cfg(feature = "high-speed")]
#[test]
fn device_qualifier() {
    with_config(high_speed(), |usb| {
        configure(usb);
        assert_eq!(
            get_descriptor(usb, descriptor_type::DEVICE_QUALIFIER).unwrap(),
            [
                10,
                descriptor_type::DEVICE_QUALIFIER,
                if cfg!(feature = "bos") { 0x10 } else { 0 },
                0x02,
                0xef,
                0x02,
                0x01,
                64,
                1,
                0
            ]
        );
        assert_eq!(
            request(
                usb,
                0x80,
                Request::GET_DESCRIPTOR,
                u16::from(descriptor_type::OTHER_SPEED_CONFIGURATION) << 8 | 1,
                0,
                255
            ),
            Response::Rejected
        );
    });
}

#[test]
fn missing_bos_reports_usb_2_0_and_stalls() {
    use crate::class::cmsis_dap_v2::device::{CmsisDapV2Class, State};

    let mut config = Config::new(0x1234, 0x5678);
    config.bcd_usb = UsbVersion::TwoOne;
    let mut state = State::new();
    let mut config_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        config,
        &mut config_descriptor,
        &mut [],
        &mut [],
        &mut control_buf,
    );
    let _dap = CmsisDapV2Class::new(&mut builder, &mut state, Default::default());
    let mut usb = builder.build();
    let device = get_descriptor(&mut usb, descriptor_type::DEVICE).unwrap();
    assert_eq!(&device[2..4], &[0, 2]);
    assert_eq!(get_descriptor(&mut usb, descriptor_type::BOS), None);
    assert_eq!(usb.buffer_usage().bos_descriptor_used, 0);
    assert_eq!(usb.buffer_usage().msos_descriptor_used, 0);
}

#[test]
fn full_speed_device_has_no_other_speed() {
    with_device_fullspeed(|usb| {
        configure(usb);
        for dtype in [
            descriptor_type::DEVICE_QUALIFIER,
            descriptor_type::OTHER_SPEED_CONFIGURATION,
        ] {
            assert_eq!(
                request(usb, 0x80, Request::GET_DESCRIPTOR, u16::from(dtype) << 8, 0, 255),
                Response::Rejected
            );
        }
    });
}

#[cfg(feature = "high-speed")]
#[test]
#[should_panic(expected = "needs `EndpointOptions::full_speed_max_packet_size`")]
fn high_speed_isochronous_endpoint_needs_full_speed_size() {
    let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 128], [0; 64], [0; 64]);
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&high_speed())),
        high_speed(),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_isochronous_in_interval(
        None,
        64,
        EndpointInterval::NONE,
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
        EndpointOptions::new(),
    );
}

#[cfg(feature = "high-speed")]
#[test]
#[should_panic(expected = "Descriptor buffer full")]
fn other_speed_fields_share_the_descriptor_buffer() {
    // The configuration descriptor (9) and interface descriptor (9) leave room for one endpoint
    // descriptor (7), but not for its 5 bytes of full-speed fields.
    let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 9 + 9 + 7], [0; 64], [0; 64]);
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&high_speed())),
        high_speed(),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_bulk_in(None, EndpointOptions::new());
}

#[cfg(feature = "high-speed")]
#[test]
fn test_manual_raw_descriptor_opt_out() {
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];

    let mut config = Config::new(0x1234, 0x5678);
    config.max_speed = UsbDeviceSpeed::High;
    config.max_packet_size_0 = 64;

    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&config)),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);

    // Manually write an endpoint descriptor with raw descriptor() call
    alt.descriptor(
        descriptor_type::ENDPOINT,
        &[0x81, 0x03, 64, 0, 99], // Interrupt IN with bInterval = 99
    );

    drop(function);
    let usb = builder.build();

    let desc = &*usb.inner.config_descriptor;
    let find_interval = |desc: &[u8], ep_addr: u8| -> u8 {
        desc.windows(7)
            .find(|w| w[0] == 7 && w[1] == descriptor_type::ENDPOINT && w[2] == ep_addr)
            .map(|w| w[6])
            .expect("endpoint not found")
    };

    // The manual endpoint descriptor's bInterval must NOT be rewritten!
    assert_eq!(find_interval(desc, 0x81), 99);
}

#[cfg(feature = "superspeed")]
fn superspeed(speed: UsbDeviceSpeed, bcd_usb: UsbVersion) -> Config<'static> {
    let mut config = Config::new(0x1234, 0x5678);
    config.max_speed = speed;
    config.max_packet_size_0 = 9;
    config.bcd_usb = bcd_usb;
    config.max_power = 900;
    config
}

#[cfg(feature = "superspeed")]
#[test]
fn test_superspeed_descriptors() {
    // SuperSpeed USB Device Capability
    const SS_CAP: [u8; 10] = [
        10, 0x10, 0x03, // bLength, bDescriptorType, bDevCapabilityType
        0x00, // bmAttributes
        0x08, 0x00, // wSpeedsSupported: Gen 1
        0x03, // bFunctionalitySupport
        0x0a, // bU1DevExitLat
        0xff, 0x07, // wU2DevExitLat
    ];
    // SuperSpeedPlus USB Device Capability

    with_device_superspeed(|usb| {
        let b = get_descriptor(usb, descriptor_type::BOS).unwrap();
        let (d, c) = (&usb.inner.device_descriptor, &*usb.inner.config_descriptor);
        // Device: bcdUSB = 3.2, bMaxPacketSize0 = 9; the driver is started with 512.
        assert_eq!((&d[2..4], d[7], usb.bus.started_with), (&[0x20, 0x03][..], 9, 512));
        // Configuration: wTotalLength, bMaxPower = 113 (900 mA in 8 mA units).
        assert_eq!((u16::from_le_bytes([c[2], c[3]]) as usize, c[8]), (c.len(), 113));
        // Alternate setting 0, after the configuration, IAD and interface descriptors.
        assert_eq!(
            &c[26..52],
            &[
                7, 5, 0x01, 2, 0, 4, 0, // endpoint: bulk OUT, wMaxPacketSize = 1024
                6, 0x30, 15, 0, 0, 0, // SS endpoint companion: bMaxBurst = 15
                7, 5, 0x82, 2, 0, 4, 0, // endpoint: bulk IN, wMaxPacketSize = 1024
                6, 0x30, 15, 0, 0, 0, // SS endpoint companion: bMaxBurst = 15
            ]
        );
        // Alternate setting 1, after its interface descriptor.
        assert_eq!(
            &c[61..],
            &[
                7, 5, 0x83, 3, 64, 0, 4, // endpoint: interrupt IN, bInterval = 4
                6, 0x30, 0, 0, 64, 0, // SS endpoint companion: wBytesPerInterval = 64
                7, 5, 0x04, 5, 64, 0, 4, // endpoint: isochronous OUT, bInterval = 4
                6, 0x30, 0, 0, 64, 0, // SS endpoint companion: wBytesPerInterval = 64
            ]
        );
        // BOS: wTotalLength = 22, bNumDeviceCaps = 2; SS capability after the USB 2.0 extension.
        assert_eq!((&b[2..5], &b[12..]), (&[22, 0, 2][..], &SS_CAP[..]));
        // The driver allocated each endpoint with the bMaxBurst and wBytesPerInterval of its
        // companion descriptor.
        assert_eq!(
            superspeed_fields(usb, [0x01, 0x82, 0x83, 0x04]),
            [(15, 0), (15, 0), (0, 64), (0, 64)]
        );
    });
}

#[cfg(feature = "superspeed")]
#[test]
fn test_superspeed_requests() {
    let qualifier = u16::from(descriptor_type::DEVICE_QUALIFIER) << 8;
    with_device_superspeed(|usb| {
        configure(usb);
        assert_eq!(
            request(usb, 0x80, Request::GET_DESCRIPTOR, qualifier, 0, 10),
            Response::Rejected
        );
        assert_eq!(request(usb, 0, Request::SET_SEL, 0, 0, 6), Response::Accepted);
        assert_eq!(request(usb, 0, Request::SET_SEL, 0, 0, 5), Response::Rejected);
        assert_eq!(request(usb, 0, Request::SET_ISOCH_DELAY, 40, 0, 0), Response::Accepted);
        let ltm = Request::FEATURE_DEVICE_LTM_ENABLE;
        assert_eq!(request(usb, 0, Request::SET_FEATURE, ltm, 0, 0), Response::Rejected);
        assert_eq!(request(usb, 0, Request::CLEAR_FEATURE, ltm, 0, 0), Response::Rejected);
    });
    with_device_fullspeed(|usb| {
        configure(usb);
        assert_eq!(request(usb, 0, Request::SET_SEL, 0, 0, 6), Response::Rejected);
        assert_eq!(request(usb, 0, Request::SET_ISOCH_DELAY, 40, 0, 0), Response::Rejected);
    });
}

#[cfg(feature = "high-speed")]
fn allocated<'d, D: Driver<'d, Bus = TestBus>, const N: usize>(
    usb: &UsbDevice<'d, D>,
    endpoints: [u8; N],
) -> [EndpointConfig; N] {
    endpoints.map(|addr| usb.bus.configs[TestBus::slot(addr.into())].unwrap())
}

/// `max_burst` and `bytes_per_interval` of the configuration the driver allocated each endpoint with.
#[cfg(feature = "superspeed")]
fn superspeed_fields<const N: usize>(usb: &UsbDevice<'_, TestDriver>, endpoints: [u8; N]) -> [(u8, u32); N] {
    allocated(usb, endpoints).map(|config| {
        assert_eq!((config.max_streams, config.mult), (0, 0));
        (config.max_burst, config.bytes_per_interval)
    })
}

/// `bMaxBurst` of each SuperSpeed Endpoint Companion descriptor in `desc`, in order.
#[cfg(feature = "superspeed")]
fn companion_bursts<const N: usize>(desc: &[u8]) -> [u8; N] {
    let mut bursts = [None; N];
    let mut companions = bursts.iter_mut();
    let mut pos = 0;
    while pos < desc.len() {
        if desc[pos + 1] == descriptor_type::SS_ENDPOINT_COMPANION {
            *companions.next().unwrap() = Some(desc[pos + 2]);
        }
        pos += desc[pos] as usize;
    }
    assert!(companions.next().is_none());
    bursts.map(Option::unwrap)
}

#[cfg(feature = "superspeed")]
#[test]
fn test_superspeed_endpoint_config() {
    // Below SuperSpeed there are no companion descriptors and no SuperSpeed fields.
    with_config_burst(Config::new(0x1234, 0x5678), 15, |usb| {
        // 63 bytes without the four 6-byte companion descriptors.
        assert_eq!(usb.inner.config_descriptor.len(), 63);
        assert_eq!(superspeed_fields(usb, [0x01, 0x82, 0x83, 0x04]), [(0, 0); 4]);
    });

    // Every way to allocate a bulk endpoint gives the driver the requested burst.
    for max_burst in [0, 7] {
        let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 128], [0; 64], [0; 64]);
        let mut builder = Builder::new(
            TestDriver::new(driver_speed(&superspeed(UsbDeviceSpeed::Super, UsbVersion::Three))),
            superspeed(UsbDeviceSpeed::Super, UsbVersion::Three),
            &mut config_descriptor,
            &mut bos_descriptor,
            &mut [],
            &mut control_buf,
        );
        let mut function = builder.function(0xff, 0, 0);
        let mut interface = function.interface();
        let mut alt = interface.alt_setting(0xff, 0, 0, None);
        alt.endpoint_bulk_out(Some(0x01.into()), burst(max_burst));
        alt.endpoint_bulk_in(Some(0x81.into()), burst(max_burst));
        let endpoint = alt.alloc_endpoint_out(
            EndpointType::Bulk,
            Some(0x02.into()),
            1024,
            EndpointInterval::NONE,
            burst(max_burst),
        );
        alt.endpoint_descriptor(
            &endpoint.info(),
            SynchronizationType::NoSynchronization,
            UsageType::DataEndpoint,
            &[],
        );
        drop(function);
        let usb = builder.build();
        assert_eq!(companion_bursts(&usb.inner.config_descriptor), [max_burst; 3]);
        assert_eq!(superspeed_fields(&usb, [0x01, 0x81, 0x02]), [(max_burst, 0); 3]);
    }
}

#[cfg(feature = "superspeed")]
#[test]
fn test_endpoint_options() {
    let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 256], [0; 64], [0; 64]);
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&superspeed(UsbDeviceSpeed::Super, UsbVersion::Three))),
        superspeed(UsbDeviceSpeed::Super, UsbVersion::Three),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    let mut out_options = burst(3);
    out_options.buffers = 2;
    let mut in_options = burst(15);
    in_options.buffers = 4;
    let mut iso_options = burst(7);
    iso_options.buffers = 2;
    alt.endpoint_bulk_out(Some(0x01.into()), out_options);
    alt.endpoint_bulk_in(Some(0x81.into()), in_options);
    alt.endpoint_bulk_in(Some(0x82.into()), EndpointOptions::new());
    alt.endpoint_interrupt_in(Some(0x83.into()), 64, 1);
    alt.endpoint_isochronous_in(
        Some(0x84.into()),
        64,
        1,
        SynchronizationType::Asynchronous,
        UsageType::DataEndpoint,
        &[],
        iso_options,
    );
    drop(function);
    let usb = builder.build();
    // Each endpoint gets its own options. `max_burst` only applies to bulk endpoints.
    assert_eq!(
        allocated(&usb, [0x01, 0x81, 0x82, 0x83, 0x84]).map(|config| (config.buffers, config.max_burst)),
        [(2, 3), (4, 15), (1, 0), (1, 0), (2, 0)]
    );
    assert_eq!(companion_bursts(&usb.inner.config_descriptor), [3, 15, 0, 0, 0]);
}

#[cfg(feature = "superspeed")]
#[test]
fn test_bulk_max_packet_size() {
    let full_32 = || {
        let mut options = EndpointOptions::new();
        options.max_packet_size = Some(32);
        options
    };
    for (speed, bcd_usb, max_packet_size_0, expected) in [
        (UsbDeviceSpeed::Full, UsbVersion::TwoOne, 64, [64, 32]),
        (UsbDeviceSpeed::High, UsbVersion::TwoOne, 64, [512, 512]),
        (UsbDeviceSpeed::Super, UsbVersion::Three, 9, [1024, 1024]),
    ] {
        let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 128], [0; 64], [0; 64]);
        let mut config = Config::new(0x1234, 0x5678);
        config.max_speed = speed;
        config.bcd_usb = bcd_usb;
        config.max_packet_size_0 = max_packet_size_0;
        config.max_power = 100;
        let mut builder = Builder::new(
            TestDriver::new(driver_speed(&config)),
            config,
            &mut config_descriptor,
            &mut bos_descriptor,
            &mut [],
            &mut control_buf,
        );
        let mut function = builder.function(0xff, 0, 0);
        let mut interface = function.interface();
        let mut alt = interface.alt_setting(0xff, 0, 0, None);
        let out_ep = alt.endpoint_bulk_out(None, EndpointOptions::new());
        // Only full speed allows a smaller max packet size.
        let in_options = if speed == UsbDeviceSpeed::Full {
            full_32()
        } else {
            EndpointOptions::new()
        };
        let in_ep = alt.endpoint_bulk_in(None, in_options);
        assert_eq!([out_ep.info().max_packet_size, in_ep.info().max_packet_size], expected);
    }
}

#[cfg(feature = "high-speed")]
#[test]
#[should_panic(expected = "bulk endpoints require a max_packet_size of 512")]
fn test_bulk_max_packet_size_high_speed() {
    let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 128], [0; 64], [0; 64]);
    let mut config = Config::new(0x1234, 0x5678);
    config.max_speed = UsbDeviceSpeed::High;
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&config)),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    let mut options = EndpointOptions::new();
    options.max_packet_size = Some(64);
    alt.endpoint_bulk_in(None, options);
}

/// Supports bursts of at most 4 packets.
#[derive(Default)]
#[cfg(feature = "superspeed")]
struct BurstLimitDriver(TestDriver);

#[cfg(feature = "superspeed")]
impl<'d> Driver<'d> for BurstLimitDriver {
    type EndpointOut = TestEndpoint;
    type EndpointIn = TestEndpoint;
    type Bus = TestBus;

    fn max_speed(&self) -> Speed {
        Speed::Super
    }

    fn alloc_endpoint_in(&mut self, config: &EndpointConfig) -> Result<TestEndpoint, EndpointAllocError> {
        let mut config = *config;
        config.max_burst = config.max_burst.min(3);
        self.0.alloc_endpoint_in(&config)
    }

    fn alloc_endpoint_out(&mut self, config: &EndpointConfig) -> Result<TestEndpoint, EndpointAllocError> {
        let mut config = *config;
        config.max_burst = config.max_burst.min(3);
        self.0.alloc_endpoint_out(&config)
    }

    fn start(self, control_max_packet_size: u16) -> TestBus {
        self.0.start(control_max_packet_size)
    }
}

#[cfg(feature = "superspeed")]
#[test]
fn test_endpoint_burst_limited_by_driver() {
    // The companion descriptor has the burst the driver allocated the endpoint with.
    let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 128], [0; 64], [0; 64]);
    let mut builder = Builder::new(
        BurstLimitDriver::default(),
        superspeed(UsbDeviceSpeed::Super, UsbVersion::Three),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_bulk_out(Some(0x01.into()), burst(15));
    alt.endpoint_bulk_in(Some(0x81.into()), burst(2));
    drop(function);
    let usb = builder.build();
    assert_eq!(companion_bursts(&usb.inner.config_descriptor), [3, 2]);
}

#[cfg(feature = "superspeed")]
#[test]
#[should_panic(expected = "SuperSpeed USB requires bcd_usb")]
fn test_superspeed_requires_usb3() {
    with_config(superspeed(UsbDeviceSpeed::Super, UsbVersion::TwoOne), |_| {});
}

#[cfg(feature = "superspeed")]
#[test]
#[should_panic(expected = "max_burst")]
fn test_superspeed_max_burst_limit() {
    with_config_burst(superspeed(UsbDeviceSpeed::Super, UsbVersion::Three), 16, |_| {});
}

#[test]
#[should_panic(expected = "buffers")]
fn test_endpoint_options_buffers_limit() {
    let mut options = EndpointOptions::new();
    options.buffers = 0;
    let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 128], [0; 64], [0; 64]);
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(0xff, 0, 0, None);
    alt.endpoint_bulk_out(None, options);
}

#[cfg(feature = "superspeed")]
#[test]
#[should_panic(expected = "SuperSpeed USB requires max_packet_size_0 = 9")]
fn test_superspeed_requires_max_packet_size_0_9() {
    let mut config = superspeed(UsbDeviceSpeed::Super, UsbVersion::Three);
    config.max_packet_size_0 = 64;
    with_config(config, |_| {});
}

#[cfg(feature = "superspeed")]
#[test]
fn test_superspeed_callbacks() {
    #[derive(Default)]
    struct State {
        sel: Cell<Option<(u8, u8, u16, u16)>>,
        isoch_delay: Cell<Option<u16>>,
        u1: Cell<Option<bool>>,
        ltm: Cell<Option<bool>>,
    }
    struct LinkHandler<'a>(&'a State);
    impl Handler for LinkHandler<'_> {
        fn set_sel(&mut self, u1_sel: u8, u1_pel: u8, u2_sel: u16, u2_pel: u16) {
            self.0.sel.set(Some((u1_sel, u1_pel, u2_sel, u2_pel)));
        }
        fn set_isoch_delay(&mut self, delay_ns: u16) {
            self.0.isoch_delay.set(Some(delay_ns));
        }
        fn u1_enabled(&mut self, enabled: bool) -> bool {
            self.0.u1.set(Some(enabled));
            true
        }
        fn ltm_enabled(&mut self, enabled: bool) -> bool {
            self.0.ltm.set(Some(enabled));
            true
        }
    }

    let state = State::default();
    let mut handler = LinkHandler(&state);
    let mut config_descriptor = [0; 64];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut config = superspeed(UsbDeviceSpeed::Super, UsbVersion::Three);
    config.ltm_capable = true;
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&config)),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    builder.handler(&mut handler);
    let usb = &mut builder.build();
    configure(usb);
    assert_eq!(usb.inner.bos_descriptor[15], 0x02); // SS capability bmAttributes: LTM capable

    usb.bus.out_data = [1, 2, 0x34, 0x12, 0x78, 0x56, 0, 0];
    assert_eq!(request(usb, 0, Request::SET_SEL, 0, 0, 6), Response::Accepted);
    assert_eq!(state.sel.get(), Some((1, 2, 0x1234, 0x5678)));
    assert_eq!(request(usb, 0, Request::SET_ISOCH_DELAY, 40, 0, 0), Response::Accepted);
    assert_eq!(state.isoch_delay.get(), Some(40));

    // The handler accepts U1 but leaves U2 at the default, which refuses it.
    let (u1, u2) = (Request::FEATURE_DEVICE_U1_ENABLE, Request::FEATURE_DEVICE_U2_ENABLE);
    assert_eq!(request(usb, 0, Request::SET_FEATURE, u1, 0, 0), Response::Accepted);
    assert_eq!(state.u1.get(), Some(true));
    assert_eq!(request(usb, 0, Request::SET_FEATURE, u2, 0, 0), Response::Rejected);
    let ltm = Request::FEATURE_DEVICE_LTM_ENABLE;
    assert_eq!(request(usb, 0, Request::SET_FEATURE, ltm, 0, 0), Response::Accepted);
    assert_eq!(state.ltm.get(), Some(true));
    assert_eq!(
        request(usb, 0x80, Request::GET_STATUS, 0, 0, 2),
        Response::Status(0x0014)
    );

    assert_eq!(request(usb, 0, Request::CLEAR_FEATURE, u1, 0, 0), Response::Accepted);
    assert_eq!(request(usb, 0, Request::CLEAR_FEATURE, u2, 0, 0), Response::Accepted);
    assert_eq!(request(usb, 0, Request::CLEAR_FEATURE, ltm, 0, 0), Response::Accepted);
    assert_eq!((state.u1.get(), state.ltm.get()), (Some(false), Some(false)));
    assert_eq!(request(usb, 0x80, Request::GET_STATUS, 0, 0, 2), Response::Status(0));

    // A bus reset clears U1.
    assert_eq!(request(usb, 0, Request::SET_FEATURE, u1, 0, 0), Response::Accepted);
    block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::Full)));
    assert_eq!(request(usb, 0x80, Request::GET_STATUS, 0, 0, 2), Response::Status(0));
}
#[test]
fn shared_endpoints_stay_enabled_across_alternate_settings() {
    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let mut function = builder.function(0xff, 0, 0);
    let mut interface = function.interface();

    // Alternate setting 0 references only the shared IN endpoint.
    let mut alt0 = interface.alt_setting(0xff, 0, 0, None);
    let shared_in = alt0.alloc_endpoint_in(
        EndpointType::Bulk,
        None,
        64,
        EndpointInterval::NONE,
        EndpointOptions::new(),
    );
    alt0.endpoint_descriptor(
        &shared_in.info(),
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
    );

    // Alternate setting 1 reuses it and adds an OUT endpoint of its own.
    let mut alt1 = interface.alt_setting(0xff, 0, 0, None);
    alt1.endpoint_descriptor(
        &shared_in.info(),
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
    );
    let alt1_out = alt1.alloc_endpoint_out(
        EndpointType::Bulk,
        None,
        64,
        EndpointInterval::NONE,
        EndpointOptions::new(),
    );
    alt1.endpoint_descriptor(
        &alt1_out.info(),
        SynchronizationType::NoSynchronization,
        UsageType::DataEndpoint,
        &[],
    );

    drop(function);
    let mut usb = builder.build();

    let in_addr = shared_in.info().addr;
    let out_addr = alt1_out.info().addr;

    // Enumeration selects alternate setting 0: only the shared endpoint is enabled.
    configure(&mut usb);
    assert!(usb.bus.io.is_enabled(in_addr));
    assert!(!usb.bus.io.is_enabled(out_addr));

    // Selecting alternate setting 1 enables both endpoints.
    assert_eq!(
        request(&mut usb, 1, Request::SET_INTERFACE, 1, 0, 0),
        Response::Accepted
    );
    assert!(usb.bus.io.is_enabled(in_addr));
    assert!(usb.bus.io.is_enabled(out_addr));

    // Going back to alternate setting 0 must keep the shared endpoint enabled and
    // disable the endpoint that only exists in alternate setting 1.
    assert_eq!(
        request(&mut usb, 1, Request::SET_INTERFACE, 0, 0, 0),
        Response::Accepted
    );
    assert!(usb.bus.io.is_enabled(in_addr));
    assert!(!usb.bus.io.is_enabled(out_addr));
}

/// Builds a MIDI 1.0 class with the given bulk packet size at `max_speed`.
fn build_midi_with_packet_size(max_speed: UsbDeviceSpeed, max_packet_size: u16) {
    use crate::class::midi::device::{MidiClass, MidiClassConfig};

    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut config = Config::new(0x1234, 0x5678);
    config.max_speed = max_speed;
    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&config)),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let midi_config = MidiClassConfig {
        max_packet_size,
        ..MidiClassConfig::default()
    };
    let _midi = MidiClass::new(&mut builder, midi_config);
}

#[test]
fn midi_bulk_packet_size_follows_the_device_speed() {
    build_midi_with_packet_size(UsbDeviceSpeed::Full, 64);
    build_midi_with_packet_size(UsbDeviceSpeed::Full, 8);
    #[cfg(feature = "high-speed")]
    build_midi_with_packet_size(UsbDeviceSpeed::High, 512);
}

#[cfg(feature = "high-speed")]
#[test]
#[should_panic(expected = "bulk endpoints require a max_packet_size of 512")]
fn midi_default_packet_size_is_refused_at_high_speed() {
    build_midi_with_packet_size(UsbDeviceSpeed::High, 64);
}

#[test]
#[should_panic(expected = "full-speed bulk endpoints require a max_packet_size of 8, 16, 32 or 64")]
fn midi_odd_packet_size_is_refused_at_full_speed() {
    build_midi_with_packet_size(UsbDeviceSpeed::Full, 100);
}

#[test]
fn test_midi2_device_enumeration_and_control() {
    use crate::class::midi::device::{Midi2Config, MidiClass, MidiClassConfig, MidiClassState};
    use crate::class::midi::{
        CS_GR_TRM_BLOCK, GroupTerminalBlockConfig, GroupTerminalBlockType, MidiProtocol, parse_gtb_descriptors,
    };

    static GTBS: &[GroupTerminalBlockConfig<'static>] = &[
        GroupTerminalBlockConfig {
            block_id: 1,
            block_type: GroupTerminalBlockType::Bidirectional,
            first_group: 0,
            num_groups: 2,
            protocol: MidiProtocol::Midi2_0,
            name: Some("Synth Ports 1-2"),
            max_input_bandwidth: 0,
            max_output_bandwidth: 0,
        },
        GroupTerminalBlockConfig {
            block_id: 2,
            block_type: GroupTerminalBlockType::InputOnly,
            first_group: 2,
            num_groups: 1,
            protocol: MidiProtocol::Midi1_0_64,
            name: Some("Legacy DIN In"),
            max_input_bandwidth: 3125,
            max_output_bandwidth: 0,
        },
    ];

    let mut state = MidiClassState::new();
    let mut config_descriptor = [0; 512];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 256];

    let mut config = Config::new(0x1234, 0x5678);
    config.max_packet_size_0 = 64;

    let mut builder = Builder::new(
        TestDriver::new(driver_speed(&config)),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );

    let midi_config = MidiClassConfig {
        n_in_jacks: 1,
        n_out_jacks: 1,
        max_packet_size: 64,
        interface_name: Some("MIDI 2.0 Interface"),
        in_jack_names: &[Some("MIDI In")],
        out_jack_names: &[Some("MIDI Out")],
        midi2: Some(Midi2Config {
            group_terminal_blocks: GTBS,
        }),
    };

    let _midi = MidiClass::new_with_names(&mut builder, &mut state, midi_config);
    let mut usb = builder.build();

    // Both alternate settings must reference the same bulk endpoints. The
    // MIDI 2.0 spec expects Alt 1 to reuse Alt 0's endpoints, and a second
    // pair would waste scarce endpoint hardware on most MCUs.
    let desc = usb.inner.config_descriptor.to_vec();
    let desc = &desc[..];
    let mut endpoints_by_alt = [[None; 2]; 2];
    let mut current_alt = None;
    let mut midi2_endpoint_blocks = heapless::Vec::<&[u8], 2>::new();
    let mut offset = 0;
    while offset + 1 < desc.len() {
        let len = desc[offset] as usize;
        if len < 2 || offset + len > desc.len() {
            break;
        }
        match desc[offset + 1] {
            descriptor_type::INTERFACE => {
                current_alt = (desc[offset + 2] == 1).then_some(desc[offset + 3] as usize);
            }
            // MS_GENERAL_2_0 endpoint descriptor: bNumGrpTrmBlock, then the block IDs.
            0x25 if desc[offset + 2] == 2 => midi2_endpoint_blocks.push(&desc[offset + 4..offset + len]).unwrap(),
            descriptor_type::ENDPOINT => {
                if let Some(alt) = current_alt {
                    let addr = desc[offset + 2];
                    let direction = if addr & 0x80 != 0 { 0 } else { 1 };
                    endpoints_by_alt[alt][direction] = Some(addr);
                    // USB MIDI 2.0 §5.3.1 Table 5-3 and Appendix B.7.1/B.8.1: bLength is 7.
                    // Alternate setting 0 is MIDI 1.0, which adds bRefresh and bSynchAddress.
                    assert_eq!(len, if alt == 1 { 7 } else { 9 });
                }
            }
            _ => {}
        }
        offset += len;
    }
    assert_eq!(
        endpoints_by_alt[0], endpoints_by_alt[1],
        "Alt 0 and Alt 1 must share the same endpoint addresses"
    );
    assert_eq!(endpoints_by_alt[0], [Some(0x81), Some(0x01)]);
    // The OUT endpoint carries the bidirectional and input-only blocks, the IN endpoint the bidirectional one.
    assert_eq!(midi2_endpoint_blocks.as_slice(), &[&[1u8, 2][..], &[1u8][..]]);

    // Enumerate the device. Alternate Setting 0 is selected by default, and the
    // endpoints it shares with Alternate Setting 1 must be enabled.
    let set_config_req = Request {
        direction: Direction::Out,
        request_type: RequestType::Standard,
        recipient: Recipient::Device,
        request: Request::SET_CONFIGURATION,
        value: 1,
        index: 0,
        length: 0,
    };
    assert_eq!(
        block_on(usb.inner.handle_control_out(&mut usb.bus, set_config_req, &[])),
        OutResponse::Accepted
    );

    assert!(usb.bus.io.is_enabled(0x81));
    assert!(usb.bus.io.is_enabled(0x01));

    // Switch interface 1 to Alternate Setting 1 (MIDI 2.0)
    let set_alt_req = Request {
        direction: Direction::Out,
        request_type: RequestType::Standard,
        recipient: Recipient::Interface,
        request: Request::SET_INTERFACE,
        value: 1,
        index: 1,
        length: 0,
    };
    assert_eq!(
        block_on(usb.inner.handle_control_out(&mut usb.bus, set_alt_req, &[])),
        OutResponse::Accepted
    );
    assert!(usb.bus.io.is_enabled(0x81));
    assert!(usb.bus.io.is_enabled(0x01));

    // Switching back to MIDI 1.0 must not disable the shared endpoints.
    let set_alt0_req = Request {
        value: 0,
        ..set_alt_req
    };
    assert_eq!(
        block_on(usb.inner.handle_control_out(&mut usb.bus, set_alt0_req, &[])),
        OutResponse::Accepted
    );
    assert!(usb.bus.io.is_enabled(0x81));
    assert!(usb.bus.io.is_enabled(0x01));

    // Switch interface 1 to invalid Alternate Setting 2
    let set_alt_invalid = Request {
        direction: Direction::Out,
        request_type: RequestType::Standard,
        recipient: Recipient::Interface,
        request: Request::SET_INTERFACE,
        value: 2,
        index: 1,
        length: 0,
    };
    assert_eq!(
        block_on(usb.inner.handle_control_out(&mut usb.bus, set_alt_invalid, &[])),
        OutResponse::Rejected
    );

    // Query Group Terminal Block descriptors with the standard GET_DESCRIPTOR
    // request: wValue = CS_GR_TRM_BLOCK in the high byte, alternate setting in
    // the low byte; wIndex = interface number.
    let get_gtb_req = Request {
        direction: Direction::In,
        request_type: RequestType::Standard,
        recipient: Recipient::Interface,
        request: Request::GET_DESCRIPTOR,
        value: ((CS_GR_TRM_BLOCK as u16) << 8) | 1,
        index: 1,
        length: 256,
    };
    let mut resp_buf = [0u8; 256];

    // A class-specific request must not return the GTB descriptors.
    let class_gtb_req = Request {
        request_type: RequestType::Class,
        ..get_gtb_req
    };
    assert!(matches!(
        block_on(usb.inner.handle_control_in(&mut usb.bus, class_gtb_req, &mut resp_buf)),
        InResponse::Rejected
    ));

    // The alternate setting in wValue must be the MIDI 2.0 one (1).
    let wrong_alt_gtb_req = Request {
        value: (CS_GR_TRM_BLOCK as u16) << 8,
        ..get_gtb_req
    };
    assert!(matches!(
        block_on(
            usb.inner
                .handle_control_in(&mut usb.bus, wrong_alt_gtb_req, &mut resp_buf)
        ),
        InResponse::Rejected
    ));

    match block_on(usb.inner.handle_control_in(&mut usb.bus, get_gtb_req, &mut resp_buf)) {
        InResponse::Accepted(data) => {
            let blocks: heapless::Vec<_, 4> = parse_gtb_descriptors(data).expect("valid GTB descriptors");
            assert_eq!(blocks.len(), 2);
            assert_eq!(blocks[0].block_id, 1);
            assert_eq!(blocks[0].first_group, 0);
            assert_eq!(blocks[0].num_groups, 2);
            assert_eq!(blocks[0].protocol, MidiProtocol::Midi2_0);
            assert_eq!(blocks[1].block_id, 2);
            assert_eq!(blocks[1].first_group, 2);
            assert_eq!(blocks[1].num_groups, 1);
            assert_eq!(blocks[1].protocol, MidiProtocol::Midi1_0_64);
        }
        InResponse::Rejected => panic!("GET_DESCRIPTOR for GTB was rejected"),
    }
}

#[test]
fn midi2_output_only_omits_the_unused_endpoint() {
    use crate::class::midi::device::{Midi2Config, MidiClass, MidiClassConfig, MidiClassState};
    use crate::class::midi::{GroupTerminalBlockConfig, GroupTerminalBlockType, MidiProtocol};

    // USB MIDI 2.0 §4: a function may have one endpoint. An output-only block is the IN endpoint.
    static GTBS: &[GroupTerminalBlockConfig<'static>] = &[GroupTerminalBlockConfig {
        block_id: 1,
        block_type: GroupTerminalBlockType::OutputOnly,
        first_group: 0,
        num_groups: 1,
        protocol: MidiProtocol::Midi2_0,
        name: None,
        max_input_bandwidth: 0,
        max_output_bandwidth: 1,
    }];

    let mut state = MidiClassState::new();
    let mut config_descriptor = [0; 512];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; 64];
    let mut builder = Builder::new(
        TestDriver::default(),
        Config::new(0x1234, 0x5678),
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let _midi = MidiClass::new_with_names(
        &mut builder,
        &mut state,
        MidiClassConfig {
            n_in_jacks: 0,
            n_out_jacks: 0,
            max_packet_size: 64,
            interface_name: None,
            in_jack_names: &[],
            out_jack_names: &[],
            midi2: Some(Midi2Config {
                group_terminal_blocks: GTBS,
            }),
        },
    );
    let usb = builder.build();
    let desc = &*usb.inner.config_descriptor;

    let mut alt1_endpoints = heapless::Vec::<(u8, usize), 4>::new();
    let mut on_alt1 = false;
    let mut offset = 0;
    while offset + 1 < desc.len() {
        let len = desc[offset] as usize;
        if len < 2 || offset + len > desc.len() {
            break;
        }
        match desc[offset + 1] {
            descriptor_type::INTERFACE if desc[offset + 5] == 1 && desc[offset + 6] == 3 => {
                on_alt1 = desc[offset + 3] == 1;
            }
            descriptor_type::ENDPOINT if on_alt1 => {
                alt1_endpoints.push((desc[offset + 2], len)).unwrap();
            }
            _ => {}
        }
        offset += len;
    }
    // One IN endpoint, standard descriptor length 7 (Table 5-3).
    assert_eq!(alt1_endpoints.as_slice(), &[(0x81, 7)]);
}

#[cfg(feature = "high-speed")]
#[test]
fn test_high_speed_additional_transactions_descriptor() {
    let mut options = EndpointOptions::new();
    options.additional_transactions = 2;
    options.full_speed_max_packet_size = Some(1023);

    let build = |speed, bcd_usb| {
        let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 128], [0; 64], [0; 64]);
        let mut config = Config::new(0x1234, 0x5678);
        config.max_speed = speed;
        config.bcd_usb = bcd_usb;
        config.max_packet_size_0 = 64;
        let mut builder = Builder::new(
            TestDriver::new(driver_speed(&config)),
            config,
            &mut config_descriptor,
            &mut bos_descriptor,
            &mut [],
            &mut control_buf,
        );
        let mut function = builder.function(0xff, 0, 0);
        let mut interface = function.interface();
        let mut alt = interface.alt_setting(0xff, 0, 0, None);
        alt.endpoint_isochronous_in(
            Some(0x81.into()),
            1024,
            1,
            SynchronizationType::NoSynchronization,
            UsageType::DataEndpoint,
            &[],
            options,
        );
        alt.endpoint_bulk_out(Some(0x02.into()), options);
        drop(function);
        let usb = builder.build();

        let mut eps = heapless::Vec::<(u8, u16), 4>::new();
        let mut pos = 0;
        let desc = &*usb.inner.config_descriptor;
        while pos < desc.len() {
            if desc[pos + 1] == descriptor_type::ENDPOINT {
                let w_mps = u16::from_le_bytes([desc[pos + 4], desc[pos + 5]]);
                eps.push((desc[pos + 2], w_mps)).unwrap();
            }
            pos += desc[pos] as usize;
        }
        (eps, allocated(&usb, [0x81, 0x02]).map(|c| c.additional_transactions))
    };

    // High-speed encodes bits 12..11 for periodic endpoints, but ignores options on bulk endpoints.
    let (hs_eps, hs_alloc) = build(UsbDeviceSpeed::High, UsbVersion::TwoOne);
    assert_eq!(hs_eps.as_slice(), &[(0x81, (2 << 11) | 1024), (0x02, 512)]);
    assert_eq!(hs_alloc, [2, 0]);

    // Full-speed ignores additional_transactions even on periodic endpoints.
    let (fs_eps, fs_alloc) = build(UsbDeviceSpeed::Full, UsbVersion::Two);
    assert_eq!(fs_eps.as_slice(), &[(0x81, 1024), (0x02, 64)]);
    assert_eq!(fs_alloc, [0, 0]);
}

#[test]
fn negotiated_speed_updates_on_reset() {
    with_device_fullspeed(|usb| {
        assert_eq!(usb.speed(), None);

        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerDetected));
        assert_eq!(usb.speed(), None);

        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::High)));
        assert_eq!(usb.speed(), Some(Speed::High));

        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::Full)));
        assert_eq!(usb.speed(), Some(Speed::Full));

        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::PowerRemoved));
        assert_eq!(usb.speed(), None);

        block_on(usb.inner.handle_bus_event(&mut usb.bus, Event::Reset(Speed::High)));
        assert_eq!(usb.speed(), Some(Speed::High));

        block_on(usb.disable());
        assert_eq!(usb.speed(), None);
    });
}

/// Builds a device whose driver supports up to `speed`, and returns its speed.
fn device_speed_for_driver(speed: Speed) -> UsbDeviceSpeed {
    let (mut config_descriptor, mut bos_descriptor, mut control_buf) = ([0; 64], [0; 64], [0; 64]);
    let mut config = Config::new(0x1234, 0x5678);
    if speed == Speed::Super {
        config.max_packet_size_0 = 9;
        config.bcd_usb = UsbVersion::Three;
    }
    let builder = Builder::new(
        TestDriver::new(speed),
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    builder.max_speed()
}

#[test]
fn device_speed_follows_the_driver() {
    assert_eq!(device_speed_for_driver(Speed::Full), UsbDeviceSpeed::Full);
    #[cfg(feature = "high-speed")]
    assert_eq!(device_speed_for_driver(Speed::High), UsbDeviceSpeed::High);
    #[cfg(feature = "superspeed")]
    assert_eq!(device_speed_for_driver(Speed::Super), UsbDeviceSpeed::Super);
}

#[cfg(not(feature = "high-speed"))]
#[test]
#[should_panic(expected = "needs the `high-speed` feature")]
fn high_speed_driver_needs_the_high_speed_feature() {
    device_speed_for_driver(Speed::High);
}

#[cfg(not(feature = "superspeed"))]
#[test]
#[should_panic(expected = "needs the `superspeed` feature")]
fn superspeed_driver_needs_the_superspeed_feature() {
    device_speed_for_driver(Speed::Super);
}
