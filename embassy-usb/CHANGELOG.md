# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

- **Breaking:** USB 3.x device support (SuperSpeed/SuperSpeedPlus descriptors, `SET_SEL`, `SET_ISOCH_DELAY` and the U1/U2/LTM requests) now requires the `superspeed` feature. It is off by default, so full- and high-speed builds no longer carry the USB 3.x code (about 900 bytes on a Cortex-M0+ CDC-ACM firmware, more on larger builds). Setting `Config::max_speed` to `Super` or `SuperSpeedPlus` without the feature panics in `Builder::new` with an explicit message.
- High-speed descriptor support (`DEVICE_QUALIFIER`, `OTHER_SPEED_CONFIGURATION` and the `Builder::other_speed_config_descriptor()` buffer) is behind a new `high-speed` feature, which is in the default features and is implied by `superspeed`. Full-speed-only parts can build it out by using `default-features = false` and selecting the roles and classes they need; `Config::max_speed` must then stay `Full`, and `Builder::new` panics otherwise. The `other_speed_patches` table behind it was ~132 bytes of static RAM per device.
- `UsbDevice` now enables and disables the endpoints of a configuration from a `u32` mask instead of a `heapless::Vec` held across `.await`, shrinking its future by ~176 bytes of static RAM.
- **Breaking:** `HID`: `Config` has a new `interface_name` field. When set, the interface gets a string descriptor with this name, like the vendor class. `None` keeps the previous descriptors.
- **Breaking:** `UAC`: isochronous IN endpoints now require `D::EndpointIn: IsoEndpointIn`.
- **Breaking:** `UAC`: Endpoints are now returned directly without wrapper structs.
- **Breaking:** `CDC-ACM`: `line_coding()` on `CdcAcmClass`, `Sender`, `Receiver`, `BufferedReceiver` and `ControlChanged` returns `Option<LineCoding>`. It is `None` until the host sends `SET_LINE_CODING`, and again after a bus reset.
### General

- **Breaking:** Add per-class Cargo features (`class-<name>`) and independent `device`/`host` role features. The default features are `device`, `host`, and `class-all`, preserving the previous full-class build. With `default-features = false`, `embassy_usb::device`, `embassy_usb::descriptor`, and `embassy_usb::host` are only available when the `device` or `host` feature is enabled, and each class requires its `class-<name>` feature
- **Breaking:** Organize classes as `class::<name>::{device, host}`. Device implementations move to `class::<name>::device` (e.g. `class::cdc_acm::CdcAcmClass` is now `class::cdc_acm::device::CdcAcmClass`, `class::uac1` is now `class::uac::device`); items shared by both sides stay at `class::<name>` (e.g. `cdc_acm::LineCoding`, `hid::ReportId`, `midi::MidiPacket`, `uac::terminal_type::TerminalType`). Host drivers move from `embassy_usb_host::class::<name>` to `embassy_usb::class::<name>::host`
- Make `embassy-net-driver-channel`, `embassy-time`, and `embedded-io-async` optional; they are now pulled only by the features that use them
- Add the `embedded-io` feature, which implements `embedded_io_async::Error` for `ClassError`; `class-cdc-acm` and `class-vcp` enable it
- Add the `test-utils` feature with `MockHost`, `MockState`, loopback pipes, `CDC_ACM_CONFIG`, and `enumeration_info`; add a CDC ACM host loopback test
- Added portable-atomic for targets not supporting core::sync::AtomicU32
- Generate `config.rs` in a deterministic order, so builds of the same source produce the same crate

### Device

- **Breaking:** `InterfaceAltBuilder::endpoint_bulk_in()` and `endpoint_bulk_out()` take an `EndpointOptions`, with the max packet size, the number of packet buffers and the SuperSpeed burst size of the endpoint, instead of the max packet size. The max packet size defaults to the largest one the device speed allows (64 at full speed, 512 at high speed, 1024 at SuperSpeed)
- **Breaking:** `InterfaceAltBuilder::alloc_endpoint_in()` and `alloc_endpoint_out()` take an `EndpointInterval` instead of a `u8` of milliseconds, and an `EndpointOptions`. The isochronous endpoint methods take an `EndpointOptions`
- Add SuperSpeed (5 Gbit/s) and SuperSpeedPlus (10 Gbit/s) support: SuperSpeed/SuperSpeedPlus descriptors, `SET_SEL`, `SET_ISOCH_DELAY` and the U1/U2/LTM requests. It requires the `superspeed` feature, which is off by default. Without the feature, setting `Config::max_speed` to `Super` or `SuperSpeedPlus` panics in `Builder::new`
- Add builder methods on `InterfaceAltBuilder` that take an `EndpointInterval` (`endpoint_in_interval`, `endpoint_out_interval`, `endpoint_interrupt_in_interval`, `endpoint_interrupt_out_interval`, `endpoint_isochronous_in_interval`, `endpoint_isochronous_out_interval`, `endpoint_descriptor_with_interval`), which allows sub-millisecond polling periods for high-speed endpoints. `EndpointInterval` is defined in `embassy-usb-driver` and re-exported. `endpoint_descriptor_raw` writes a `bInterval` byte as is, without rewriting it for other speeds.
- Make `InterfaceAltBuilder::endpoint_in` and `InterfaceAltBuilder::endpoint_out` public. They, `endpoint_in_interval` and `endpoint_out_interval` take an `EndpointOptions`
- Add `Builder::other_speed_config_descriptor()`, allowing high-speed devices to generate and respond to `GET_DESCRIPTOR` for `OTHER_SPEED_CONFIGURATION` descriptors.
- Add `Builder::max_speed()`, so classes can size their endpoints for the speed the descriptors are built for
- Add `InterfaceHandler` and `Builder::{interface_handler, try_interface_handler}`, with `HandlerFull` for fallible registration; interface- and endpoint-recipient control requests are routed only to the owning handler. The device classes except DFU, MIDI, UAC and WebUSB register through `interface_handler`
- Add `Endpoint::set_stalled()` and `Endpoint::is_stalled()`, so a class driver can stall or unstall its own endpoint. Until now the device stack could only be stalled by the host, via `SET_FEATURE(ENDPOINT_HALT)`
- Endpoint `interval_ms` 0 on an interrupt or isochronous endpoint now means every frame: `bInterval` 1 at full speed (was 0, invalid) and every microframe at high speed (was 1 ms)
- Standard Chapter 9 requests follow USB 2.0. Remote wakeup is refused unless the configuration supports it, `GET_STATUS` reports `Config::self_powered`, interface requests stall until the device is configured, device and configuration descriptors reject a non-zero index, `SET_ADDRESS(0)` returns an addressed device to the default state, and `SET_CONFIGURATION` / `SET_INTERFACE` clear endpoint halt
- `UsbDevice` handles a control request when the driver's `Bus::poll()` returns `Event::Setup`, instead of selecting between `Bus::poll()` and `ControlPipe::setup()`.
- `UsbDevice` now enables and disables the endpoints of a configuration from a `u32` mask instead of a `heapless::Vec` held across `.await`, shrinking its future by ~176 bytes of static RAM.
- Fixed: a control request without a data stage, such as `SET_ADDRESS`, no longer calls the driver's `control_data_out()`. Drivers wait there for a packet the host never sends, so enumeration did not complete.
- Fixed: `SET_CONFIGURATION` returns every interface to alternate setting 0 and calls `Handler::set_alternate_setting()` for the ones that changed. Before, an interface kept the alternate setting the host had selected until the next bus reset, so a class could keep streaming after the host re-selected the configuration.
- Fixed: a string descriptor longer than 126 UTF-16 code units no longer gets a wrapped `bLength`. It is cut at 254 bytes, or at the size of the control buffer if that is smaller, without splitting a surrogate pair. Before, a string that did not fit the control buffer panicked.
- Fix full-speed isochronous `bInterval` encoding to use exponential format ($2^{bInterval-1}$ frames) per USB 2.0 §9.6.6 instead of linear milliseconds.

### Host

- Add USB host support in the `host` module, migrated from `embassy-usb-host` 0.1.0: enumeration, hubs, descriptor parsing, and HID, CDC ACM, CP210x, MSC, MIDI, UAC, CCID and GIP class drivers
- Deprecate `embassy-usb-host`: it is superseded by this crate and is no longer maintained. Migrate to `embassy_usb::host` and `embassy_usb::class::<name>::host`. The host `EndpointDescriptor` no longer converts `Into<EndpointInfo>`, because its `bInterval` cannot be decoded without the bus speed; use `EndpointDescriptor::endpoint_info(speed)`
- Add `host::class::{ClassError, HostClass}` and `host::descriptor::{ClassCode, ClassMatch, InterfaceAssociationDescriptor}`; add `ConfigurationDescriptorChain::{find_interface, find_interfaces, find_iad_group}`. The CDC ACM, HID, MSC, CCID and GIP host drivers implement `HostClass`, through the new `CdcAcmMatcher`, `HidMatcher`, `MscMatcher`, `CcidMatcher` and `GipMatcher`. Add `MidiMatcher`, `UacMatcher`, `Cp210xMatcher` and `HubMatcher`. The CDC ACM, HID, MSC, CCID and GIP info types are `Copy`, and `CdcAcmHost::new_with_info` opens from an already-probed info
- Debounce hub port connections, clean up addresses after hub removal, and call `UsbHostAllocator::device_removed` for each address freed on device removal
- Fixed: the hub descriptor bitmaps have a bit per port plus the reserved bit 0, so a hub with 8, 16 or 24 ports was rejected as an invalid descriptor.

### CDC-ACM

- **Breaking:** `line_coding()` on `CdcAcmClass`, `Sender`, `Receiver`, `BufferedReceiver` and `ControlChanged` returns `Option<LineCoding>`. It is `None` until the host sends `SET_LINE_CODING`, and again after a bus reset.
- **Breaking:** `CdcAcmClass::new()` takes a `Config`, with the options of the data endpoints, instead of the max packet size
- Add support for `SEND_BREAK`, and for `SERIAL_STATE` notifications, with a 16-byte notification endpoint

### CDC-NCM

- **Breaking:** `CdcNcmClass::new()` takes a `Config`, with the MAC address and the options of the data endpoints, instead of the MAC address and the max packet size
- Handle `SetEthernetPacketFilter` and advertise it in `bmNetworkCapabilities`, which also works around a macOS bug that intermittently left the data interface disabled
- The NetworkConnection notification names the communication interface in `wIndex`, not the data interface
- Serialize the NTB parameters and the NTB header field by field in little-endian, instead of copying `repr(packed)` structs; a control buffer shorter than the 28-byte NTB parameters is now refused instead of written past
- `Receiver::read_packet` drops a received datagram longer than `buf`, with a warning, instead of panicking

### CMSIS-DAP v2

- **Breaking:** `CmsisDapV2Class::new()` takes a `Config`, with whether to add the trace endpoint and the options of the endpoints, instead of the max packet size and `trace`

### HID

- **Breaking:** `Config` has a new `interface_name` field. When set, the interface gets a string descriptor with this name, like the vendor class. `None` keeps the previous descriptors.
- **Breaking:** Remove the `usbd-hid` feature, and `write_serialize()` from `HidWriter` and `HidReaderWriter`
- Add `KeyboardReport`, `MouseReport`, `GamepadReport` and `ConsumerReport` at `class::hid`, with report descriptors (`DESCRIPTOR`) and `to_bytes()` for sending them from a device, and composite multi-report presets (`COMPOSITE_DESCRIPTOR`, `IdKeyboardReport`, `IdMouseReport`, `IdConsumerReport`, `IdGamepadReport`)
- Notify `RequestHandler::reset()` on USB bus reset, allowing handlers to restore default Report protocol mode

### MIDI

- **Breaking:** `MidiClass::new()` takes a `MidiClassConfig` instead of discrete arguments, which allows sender-only or receiver-only configuration. `new_with_names()` adds optional names for the jacks. Both panic if `MidiClassConfig::max_packet_size` is not valid for `Config::max_speed` (8, 16, 32 or 64 at full speed, 512 at high speed), so a high-speed device has to change it from the default of 64
- Add extra fields to endpoint descriptors
- Add packet encoding and decoding

### UAC

- **Breaking:** `Speaker::new(builder, state, config)` takes a `speaker::Config` and returns `Self`, with the endpoints in `stream` and `feedback` and the `control_monitor`, instead of a tuple of wrapper structs. `Volume` moved to `class::uac::device`. The speaker has no Feature Unit by default: set `Config::feature_unit` to a vector of `FeatureUnitControls` flags, with one entry for the master and each audio channel, to enable mute or volume controls
- Add `AudioSource`, a UAC1 audio source. `AudioSource::new(builder, state, config)` returns it with `stream` and `control_monitor` (with `muted()`). Like the speaker, it has no Feature Unit by default
- Add `class::uac::device::uac2::io_box`, a USB Audio Class 2.0 I/O box (line out + line in, explicit feedback, optional feature units with an interrupt endpoint), at full or high speed
- Fixed: the host reads the sampling frequency from the Clock Source behind the output terminal's clock, following Clock Selectors, and addresses the request to the AudioControl interface instead of interface 0. Before, a device with a Clock Selector failed in `UacHandler::output()`.
- Fixed: the host descriptor parser no longer rejects a whole device for a streaming interface with an unknown format type, or for more clocks, terminals or units than its tables hold. It leaves those out and logs a warning.
- Fixed: the host `get_curr_entity*` and `get_range_entity*` put the channel number in the high byte of `wValue` and the control selector in the low byte, the wrong way around. Requests for a channel other than 0, such as the volume or mute of one channel, did not reach the right control.

### New classes

- Add the CDC-ECM class (device and host) for Ethernet-over-USB networking
- Add the USB Mass Storage Class (MSC) device (Bulk-Only Transport + SCSI transparent commands), with `SectorCache`, optimizing read-erase-write cycles in large block devices (flash). The `block-device-driver` feature adds `BlockDeviceAdapter` for `block_device_driver::BlockDevice`, and implements `BlockDevice` for the host MSC class
- Add CH34x and FTDI VCP host drivers. `class-vcp` enables `class-cdc-acm`, because the CP210x driver reuses the CDC ACM line coding types
- Add a generic vendor-specific bulk class (`class-vendor`) with WinUSB and WebUSB support
- Add the USB Printer class (device and host) supporting IEEE 1284 device IDs and bidirectional raw print streams
- Add `class::ccid::device`, implementing USB Chip/Smart Card Interface Device (CCID) with 54-byte functional descriptor, APDU transfer chunking, and reader/writer split, and `class::ccid::types` with the CCID constants, commands, responses, and status types
- Add `class::bth::device`, implementing USB Bluetooth Host Controller Interface (HCI) device class conforming to Bluetooth Core Specification (Commands on EP0, Events on Interrupt IN, ACL data on Bulk IN/OUT)
- Add `class::uvc::device`, a USB Video Class 1.1 camera: MJPEG, YUY2 or NV12 over an isochronous IN endpoint, with probe/commit negotiation of format, frame size and frame interval
- Add `class::usbtmc::device`, a USB Test & Measurement Class (USBTMC) and USB488 device. It stalls Bulk-OUT when a message cannot be parsed, so the host aborts the transfer; `UsbtmcClass::stall()`, `clear_stall()` and `is_stalled()` are exposed for applications, `check_clear()` recovers the endpoint on `viClear()`, and a message that ends early is reported as `UsbtmcError::MessageTruncated`
- Add `class::mtp::device`, a Media Transfer Protocol (MTP / PTP) device that exposes storages, folders and file objects to the host
- Add Generic USB Display (GUD) support.

## 0.6.0 - 2026-03-10

- Add support for USB HID Boot Protocol Mode
- Bump usbd-hid from 0.8.1 to 0.9.0
- Fix a bug where CDC ACM BufferedReceiver repeats data when its future is dropped
- Expose `dtr()` and `rts()` on `cdc_acm::ControlChanged`
- Add standalone DFU class implementation
- Add method to signal firmware error in DFU
- Allow `dfu_mode::Handler::start` to return a `Result` (fail gracefully)
- Fix bug in USB DFU transition
- Fix DFU GetStatus handler
- Upgrade embassy-sync to 0.8.0
- Upgrade embassy-net-driver-channel to 0.4.0

## 0.5.1 - 2025-08-26

## 0.5.0 - 2025-07-16

- `UAC1`: unmute by default ([#3992](https://github.com/embassy-rs/embassy/pull/3992))
- `cdc_acm`: `State::new` is now `const` ([#4000](https://github.com/embassy-rs/embassy/pull/4000))
- Add support for CMSIS-DAP v2 USB class ([#4107](https://github.com/embassy-rs/embassy/pull/4107))
- Reduce `UsbDevice` builder logs to `trace` ([#4130](https://github.com/embassy-rs/embassy/pull/4130))
- Implement `embedded-io-async` traits for USB CDC ACM ([#4176](https://github.com/embassy-rs/embassy/pull/4176))
- Update `embassy-sync` to v0.7.0
- Fix CDC ACM BufferedReceiver buffer calculation

## 0.4.0 - 2025-01-15

- Change config defaults to to composite with IADs. This ensures embassy-usb Just Works in more cases when using classes with multiple interfaces, or multiple classes. (breaking change)
    - `composite_with_iads` = `true`
    - `device_class` = `0xEF`
    - `device_sub_class` = `0x02`
    - `device_protocol` = `0x01`
- Add support for USB Audio Class 1.
- Add support for isochronous endpoints.
- Add support for setting the USB version number.
- Add support for device qualifier descriptors.
- Allow `bos_descriptor_buf` to be a zero length if BOS descriptors aren't used.

## 0.3.0 - 2024-08-05

- bump usbd-hid from 0.7.0 to 0.8.1
- Add collapse_debuginfo to fmt.rs macros.
- update embassy-sync dependency

## 0.2.0 - 2024-05-20

- [#2862](https://github.com/embassy-rs/embassy/pull/2862) WebUSB implementation by @chmanie
- Removed dynamically sized `device_descriptor` fields

## 0.1.0 - 2024-01-11

- Initial Release
