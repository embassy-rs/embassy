# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

- Breaking: remove the `device`, `host` and `embassy-time` features. The device and host stacks and the app-mode DFU class are always available, and `embassy-time` is always a dependency. No time driver is needed if you only use the device stack without app-mode DFU. Remove these features and `default-features = false` from your `Cargo.toml`.
- Breaking: remove `host::HostClass`, `host::ClassError`, `host::descriptor::{ClassCode, ClassMatch}`, `ConfigurationDescriptorChain::{find_interface, find_interfaces}` and the host class matchers (`CdcAcmMatcher`, `HidMatcher`, ...). Open host drivers with their own constructors, such as `CdcAcmHost::new()` or `find_cdc_acm()` followed by `CdcAcmHost::new_with_info()`.
- Fix the frame descriptors of H.264 and other frame-based formats in the UVC device driver. They contained a `dwMaxVideoFrameBufferSize` field that these formats don't have, so hosts misread the frame intervals.
- Host: support SuperSpeed devices, with the `superspeed` feature.
- Breaking: with the `superspeed` feature, `host::descriptor::EndpointDescriptor` has fields for the SuperSpeed and SuperSpeedPlus companion descriptors that follow it, and `DescriptorVisitor::on_other` no longer gets those descriptors.

## 0.7.0 - 2026-12-07

USB host support, high-speed and SuperSpeed devices, and many new classes.

- Breaking: require `embassy-usb-driver` 0.3. ([#7472](https://github.com/embassy-rs/embassy/pull/7472), [#7543](https://github.com/embassy-rs/embassy/pull/7543), [#7544](https://github.com/embassy-rs/embassy/pull/7544), [#7558](https://github.com/embassy-rs/embassy/pull/7558), [#7598](https://github.com/embassy-rs/embassy/pull/7598))

### USB host

This replaces the `embassy-usb-host` crate, which is no longer maintained. To migrate, replace `embassy_usb_host::*` with `embassy_usb::host::*`, and `embassy_usb_host::class::<name>` with `embassy_usb::class::<name>::host`.

- The MSC host's LUNs implement the `block-device-driver` 0.2 `BlockDevice` trait, with `MscLun::as_block_device()`. ([#7158](https://github.com/embassy-rs/embassy/pull/7158), [#7694](https://github.com/embassy-rs/embassy/pull/7694))
- Add USB host support (`host` feature, on by default): enumeration, hubs, descriptor parsing, and host drivers for HID, CDC ACM, CP210x, MSC, UAC, MIDI, CCID and GIP devices. ([#7158](https://github.com/embassy-rs/embassy/pull/7158), [#7163](https://github.com/embassy-rs/embassy/pull/7163))
- Add `host::HostClass` and `host::descriptor::{ClassCode, ClassMatch, InterfaceAssociationDescriptor}`, with `ConfigurationDescriptorChain::{find_interface, find_interfaces, find_iad_group}`, to find and open the right class driver for a device. The host drivers provide matchers (`CdcAcmMatcher`, `HidMatcher`, `MscMatcher`, `MidiMatcher`, `UacMatcher`, `CcidMatcher`, `GipMatcher`, `Cp210xMatcher`, `HubMatcher`). ([#7488](https://github.com/embassy-rs/embassy/pull/7488), [#7490](https://github.com/embassy-rs/embassy/pull/7490))
- Fail pending transfers to a device when it, or the hub it's behind, is unplugged, instead of hanging or reaching a new device that got the same address. Hub port connections are debounced for 100 ms, and `HubHandler::set_port_power()` switches a port's power. ([#7204](https://github.com/embassy-rs/embassy/pull/7204), [#7212](https://github.com/embassy-rs/embassy/pull/7212))

Compared to `embassy-usb-host` 0.1.0:

- New host drivers: MIDI (with MIDI 2.0), CCID, Printer, CDC-ECM (with a `xarxa-driver` 0.2 network driver), and CH34x and FTDI USB-UART converters. ([#7158](https://github.com/embassy-rs/embassy/pull/7158), [#7495](https://github.com/embassy-rs/embassy/pull/7495), [#7496](https://github.com/embassy-rs/embassy/pull/7496), [#7497](https://github.com/embassy-rs/embassy/pull/7497), [#7498](https://github.com/embassy-rs/embassy/pull/7498))
- `HidHost::set_protocol()` takes a `HidProtocolMode`, and `get_report()`/`set_report()` take a `ReportId`. The keyboard and mouse reports are `class::hid::KeyboardReport` and `class::hid::MouseReport`, shared with the device side. ([#7163](https://github.com/embassy-rs/embassy/pull/7163), [#7312](https://github.com/embassy-rs/embassy/pull/7312))
- `host::descriptor::EndpointDescriptor` no longer converts into `EndpointInfo`: use `EndpointDescriptor::endpoint_info(speed)`. ([#7558](https://github.com/embassy-rs/embassy/pull/7558))
- Fix the UAC host failing in `UacHandler::output()` on devices with a Clock Selector. `get_sampling_freq()` takes a clock source ID, from `clock_source_id()`. ([#7596](https://github.com/embassy-rs/embassy/pull/7596))
- Fix the UAC host descriptor parser rejecting a whole device for a streaming interface with an unknown format type, or for more clocks, terminals or units than it can hold. ([#7596](https://github.com/embassy-rs/embassy/pull/7596))
- Fix the UAC host `get_curr_entity*()` and `get_range_entity*()` requests for a channel other than 0, such as the volume or mute of one channel, missing their control. ([#7596](https://github.com/embassy-rs/embassy/pull/7596))
- Fix MSC devices that drop the next command after a Bulk-Only Reset: the MSC host no longer resets the device when it opens it. ([#7325](https://github.com/embassy-rs/embassy/pull/7325))

### High speed and SuperSpeed

A device runs at the fastest speed its driver supports.

- Breaking: `Builder::new()` panics if the driver supports high speed, such as a USB OTG peripheral with a high-speed PHY, and the `high-speed` feature is not enabled. Enable `high-speed`. ([#7770](https://github.com/embassy-rs/embassy/pull/7770))
- Add high-speed (480 Mbit/s) device support with the `high-speed` feature. A high-speed device also works at full speed: it reports the configuration descriptor of the speed the bus runs at, the other one as `OTHER_SPEED_CONFIGURATION`, and a `DEVICE_QUALIFIER`, and its endpoints switch to their full-speed max packet size. ([#5776](https://github.com/embassy-rs/embassy/pull/5776), [#7337](https://github.com/embassy-rs/embassy/pull/7337), [#7478](https://github.com/embassy-rs/embassy/pull/7478), [#7543](https://github.com/embassy-rs/embassy/pull/7543), [#7758](https://github.com/embassy-rs/embassy/pull/7758), [#7770](https://github.com/embassy-rs/embassy/pull/7770))
- Add SuperSpeed (5 Gbit/s) device support with the `superspeed` feature, which enables `high-speed`: SuperSpeed descriptors, `SET_SEL`, `SET_ISOCH_DELAY` and the U1/U2/LTM requests. ([#7487](https://github.com/embassy-rs/embassy/pull/7487), [#7672](https://github.com/embassy-rs/embassy/pull/7672), [#7770](https://github.com/embassy-rs/embassy/pull/7770))
- Add `Builder::max_speed()`, so classes can size their endpoints for the speed the descriptors are built for, and `UsbDevice::speed()`, the speed negotiated at the last bus reset. ([#7337](https://github.com/embassy-rs/embassy/pull/7337), [#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Add `InterfaceAltBuilder` methods that take an `EndpointInterval` (`endpoint_in_interval()`, `endpoint_out_interval()`, `endpoint_interrupt_in_interval()`, `endpoint_interrupt_out_interval()`, `endpoint_isochronous_in_interval()`, `endpoint_isochronous_out_interval()`, `endpoint_descriptor_with_interval()`), for sub-millisecond polling periods. `EndpointInterval` is re-exported from `embassy-usb-driver`. ([#7478](https://github.com/embassy-rs/embassy/pull/7478), [#7558](https://github.com/embassy-rs/embassy/pull/7558), [#7730](https://github.com/embassy-rs/embassy/pull/7730))
- Add `endpoint_descriptor_raw()`, which writes a `bInterval` byte as is. ([#7478](https://github.com/embassy-rs/embassy/pull/7478))

### New classes

- Mass Storage Class (MSC) device (`class::msc::device::MscClass`): Bulk-Only Transport with SCSI transparent commands, backed by a `BlockDevice`, an `AsyncBlockDevice`, or a `block-device-driver` 0.2 `BlockDevice` with `BlockDeviceAdapter`. Transfers overlap with block device accesses, `SectorCache` avoids erasing a flash sector once per block, and `run()` returns `StopReason::Ejected` when the host ejects the medium. ([#7156](https://github.com/embassy-rs/embassy/pull/7156), [#7171](https://github.com/embassy-rs/embassy/pull/7171), [#7222](https://github.com/embassy-rs/embassy/pull/7222), [#7223](https://github.com/embassy-rs/embassy/pull/7223), [#7228](https://github.com/embassy-rs/embassy/pull/7228), [#7231](https://github.com/embassy-rs/embassy/pull/7231), [#7238](https://github.com/embassy-rs/embassy/pull/7238), [#7243](https://github.com/embassy-rs/embassy/pull/7243), [#7694](https://github.com/embassy-rs/embassy/pull/7694))
- CDC-ECM (Ethernet over USB), device (`class::cdc_ecm::device::CdcEcmClass`) and host (`class::cdc_ecm::host::EcmHost`), each with a network driver that implements the `xarxa-driver` 0.2 `Driver` trait, from `into_embassy_net_device()`. ([#7496](https://github.com/embassy-rs/embassy/pull/7496))
- Vendor-specific class (`class::vendor::VendorClass`) with bulk endpoints, optional WinUSB and WebUSB descriptors, and a sender/receiver split. ([#7494](https://github.com/embassy-rs/embassy/pull/7494))
- Printer class, device (`class::printer::device::PrinterClass`) and host (`class::printer::host::PrinterHost`), with IEEE 1284 device IDs, port status and soft reset. ([#7497](https://github.com/embassy-rs/embassy/pull/7497))
- USB Video Class 1.5 (UVC) camera (`class::uvc::device`): MJPEG, YUY2, NV12, I420, H.264 or other frame-based formats over an isochronous or bulk endpoint, with optional Processing Unit and Camera Terminal controls, still image capture and payload timestamps. ([#7447](https://github.com/embassy-rs/embassy/pull/7447), [#7605](https://github.com/embassy-rs/embassy/pull/7605))
- USB Audio Class 2.0 I/O box (`class::uac::device::uac2::io_box`): line out and line in with explicit feedback, one to ten sample rates, and optional mute and volume controls, at full or high speed. ([#7337](https://github.com/embassy-rs/embassy/pull/7337), [#7692](https://github.com/embassy-rs/embassy/pull/7692))
- UAC1 audio source (`class::uac::device::source::AudioSource`), for a microphone or line in. ([#5600](https://github.com/embassy-rs/embassy/pull/5600), [#6574](https://github.com/embassy-rs/embassy/pull/6574), [#6799](https://github.com/embassy-rs/embassy/pull/6799), [#7225](https://github.com/embassy-rs/embassy/pull/7225), [#7692](https://github.com/embassy-rs/embassy/pull/7692), [#7729](https://github.com/embassy-rs/embassy/pull/7729))
- USB Test & Measurement Class (USBTMC) and USB488 device (`class::usbtmc::device::UsbtmcClass`), for SCPI instruments that work with VISA without a custom driver. ([#7462](https://github.com/embassy-rs/embassy/pull/7462), [#7472](https://github.com/embassy-rs/embassy/pull/7472), [#7543](https://github.com/embassy-rs/embassy/pull/7543), [#7598](https://github.com/embassy-rs/embassy/pull/7598))
- Media Transfer Protocol (MTP/PTP) device (`class::mtp::device::MtpClass`), with the PIMA 15740 / MTP types in `class::mtp::types`. ([#7604](https://github.com/embassy-rs/embassy/pull/7604))
- Chip/Smart Card Interface Device (CCID) reader (`class::ccid::device::CcidDevice`), with APDUs longer than a packet. ([#7474](https://github.com/embassy-rs/embassy/pull/7474))
- Bluetooth HCI device (`class::bth::BluetoothHci`), to work as a standard USB Bluetooth adapter. ([#7475](https://github.com/embassy-rs/embassy/pull/7475))
- Generic USB Display (GUD) device (`class::gud::device::GudClass`), which a Linux host drives as a display. ([#7115](https://github.com/embassy-rs/embassy/pull/7115), [#7229](https://github.com/embassy-rs/embassy/pull/7229))
- MIDI 2.0: Universal MIDI Packets (`class::midi::ump`) and Group Terminal Blocks (`class::midi::gtb`). `MidiClassConfig::midi2` adds a MIDI 2.0 alternate setting, used with `MidiClass::read_ump()` and `write_ump()`. ([#7498](https://github.com/embassy-rs/embassy/pull/7498), [#7595](https://github.com/embassy-rs/embassy/pull/7595))
- HID report helpers: `class::hid::KeyboardReport`, `MouseReport`, `ConsumerReport` and `GamepadReport` with their report descriptors, `to_bytes()` and `parse()`, and `class::hid::composite` for a keyboard, mouse, consumer control and gamepad on one interface. ([#7312](https://github.com/embassy-rs/embassy/pull/7312), [#7473](https://github.com/embassy-rs/embassy/pull/7473))

### Changes

General:
- Breaking: organize classes as `class::<name>::{device, host}`. Device classes move to `class::<name>::device` (e.g. `class::cdc_acm::CdcAcmClass` is now `class::cdc_acm::device::CdcAcmClass`, and `class::uac1` is now `class::uac::device`), and items shared by both sides are at `class::<name>` (e.g. `cdc_acm::LineCoding`, `hid::ReportId`, `midi::MidiPacket`, `uac::terminal_type::TerminalType`). ([#7158](https://github.com/embassy-rs/embassy/pull/7158), [#7163](https://github.com/embassy-rs/embassy/pull/7163))
- Breaking: add the `device` and `host` features, both on by default. With `default-features = false`, enable `device` for `device`, `descriptor` and the device classes, and `host` for `host` and the host classes. ([#7488](https://github.com/embassy-rs/embassy/pull/7488), [#7688](https://github.com/embassy-rs/embassy/pull/7688))
- Breaking: make `embassy-time` optional, behind the `embassy-time` feature, which `host` enables. With `default-features = false`, enable `embassy-time` to use the app-mode DFU class. ([#7488](https://github.com/embassy-rs/embassy/pull/7488), [#7688](https://github.com/embassy-rs/embassy/pull/7688))
- Add the `test-utils` feature, with mock hosts and devices (`host::test_utils`, `device::test_utils`) to test class drivers. ([#7489](https://github.com/embassy-rs/embassy/pull/7489), [#7652](https://github.com/embassy-rs/embassy/pull/7652))
- Fix building for targets without 32-bit atomics, such as AVR. ([#7237](https://github.com/embassy-rs/embassy/pull/7237))
- Fix the generated configuration changing from one build to the next, which broke reproducible builds. ([#7398](https://github.com/embassy-rs/embassy/pull/7398))

Device:
- Breaking: `InterfaceAltBuilder::endpoint_bulk_in()` and `endpoint_bulk_out()` take an `EndpointOptions` instead of the max packet size. `EndpointOptions` sets the max packet size (the largest one the speed allows by default), the number of packet buffers the driver may use (e.g. 2 for double buffering), and the SuperSpeed burst size. ([#7216](https://github.com/embassy-rs/embassy/pull/7216), [#7507](https://github.com/embassy-rs/embassy/pull/7507))
- Breaking: `InterfaceAltBuilder::alloc_endpoint_in()` and `alloc_endpoint_out()` take an `EndpointInterval` instead of a `u8` of milliseconds, and an `EndpointOptions`. `endpoint_isochronous_in()` and `endpoint_isochronous_out()` take an `EndpointOptions`. ([#7507](https://github.com/embassy-rs/embassy/pull/7507), [#7558](https://github.com/embassy-rs/embassy/pull/7558))
- Add `InterfaceHandler` and `Builder::interface_handler()`, for handlers that only get the control requests addressed to their own interfaces and endpoints, and `Builder::try_handler()` and `Builder::try_interface_handler()`, which return `HandlerFull` instead of panicking when the handler list is full. ([#7489](https://github.com/embassy-rs/embassy/pull/7489), [#7490](https://github.com/embassy-rs/embassy/pull/7490))
- Add `InterfaceAltBuilder::endpoint_in()` and `endpoint_out()`, which allocate an endpoint and write its descriptor with extra class-specific fields. ([#7037](https://github.com/embassy-rs/embassy/pull/7037))
- Add `InterfaceAltBuilder::descriptors_then_patch()`, which writes descriptors and then lets the caller patch them, e.g. to fill in a total length. ([#7149](https://github.com/embassy-rs/embassy/pull/7149))
- Add `Handler::get_descriptor_requested()`, called for every `GET_DESCRIPTOR` request, e.g. to tell host operating systems apart. ([#5712](https://github.com/embassy-rs/embassy/pull/5712))
- Pass `GET_DESCRIPTOR(DEBUG)` and `SET_FEATURE(DEBUG_MODE)` requests to the handlers, so a USB 2.0 debug device can be implemented, and add the `descriptor_type::{INTERFACE_POWER, OTG, DEBUG}` and `control::Request::{FEATURE_DEVICE_TEST_MODE, FEATURE_DEVICE_DEBUG_MODE}` constants. ([#6408](https://github.com/embassy-rs/embassy/pull/6408))
- Change the standard requests to follow USB 2.0: remote wakeup is refused unless `Config::supports_remote_wakeup` is set, interface requests stall until the device is configured, device and configuration descriptor requests with a non-zero index are rejected, and `SET_ADDRESS(0)` returns the device to the default state. ([#7519](https://github.com/embassy-rs/embassy/pull/7519))
- Change interrupt and isochronous endpoints with `interval_ms` 0 to be polled every frame (every microframe at high speed). Before, they got an invalid `bInterval` of 0 at full speed. ([#7337](https://github.com/embassy-rs/embassy/pull/7337))
- Fix full-speed isochronous endpoints advertising the wrong polling period (4 ms came out as 8 ms). The interval is rounded up to a power of two, the period the host polls them with. ([#7478](https://github.com/embassy-rs/embassy/pull/7478), [#7730](https://github.com/embassy-rs/embassy/pull/7730))
- Fix full-speed devices answering `GET_DESCRIPTOR(DEVICE_QUALIFIER)`, which USB 2.0 requires them to reject. ([#5981](https://github.com/embassy-rs/embassy/pull/5981), [#7770](https://github.com/embassy-rs/embassy/pull/7770))
- Fix `GET_STATUS` reporting the device as bus-powered when `Config::self_powered` is set. ([#7519](https://github.com/embassy-rs/embassy/pull/7519))
- Fix a halted endpoint staying halted after `SET_CONFIGURATION` or `SET_INTERFACE`. ([#7519](https://github.com/embassy-rs/embassy/pull/7519))
- Fix interfaces keeping the alternate setting the host had selected when it sends `SET_CONFIGURATION` again, so a class could keep streaming. They go back to alternate setting 0, and `Handler::set_alternate_setting()` is called for each one that changed. ([#7595](https://github.com/embassy-rs/embassy/pull/7595))
- Fix the host being able to make the device panic with an endpoint `GET_STATUS`, `SET_FEATURE(ENDPOINT_HALT)` or `CLEAR_FEATURE(ENDPOINT_HALT)` for an endpoint that doesn't exist. ([#7148](https://github.com/embassy-rs/embassy/pull/7148))
- Fix control IN requests with `wLength` 0 not completing. ([#7731](https://github.com/embassy-rs/embassy/pull/7731))
- Fix a string descriptor that doesn't fit in the control buffer panicking, and one longer than 126 UTF-16 code units being sent with a wrong length. Long strings are cut to fit. ([#7595](https://github.com/embassy-rs/embassy/pull/7595), [#7596](https://github.com/embassy-rs/embassy/pull/7596))

CDC ACM:
- Breaking: `CdcAcmClass::new()` takes a `Config`, with the options of the data endpoints, instead of the max packet size. ([#7216](https://github.com/embassy-rs/embassy/pull/7216), [#7507](https://github.com/embassy-rs/embassy/pull/7507))
- Breaking: `line_coding()` on `CdcAcmClass`, `Sender`, `Receiver`, `BufferedReceiver` and `ControlChanged` returns an `Option<LineCoding>`, which is `None` until the host sends `SET_LINE_CODING`, and again after a bus reset. Use `line_coding().unwrap_or_default()` for the previous behavior. ([#7618](https://github.com/embassy-rs/embassy/pull/7618))
- Add `SEND_BREAK` support: set `Config::send_break`, and take each break with `take_break()`. ([#7624](https://github.com/embassy-rs/embassy/pull/7624))
- Add `SERIAL_STATE` notifications, to report DCD/DSR and UART errors to the host with `set_lines()` and `report()`, also on the `Notifier` from `split_with_notifier()`. The notification endpoint's max packet size grows from 8 to 16 bytes. ([#7629](https://github.com/embassy-rs/embassy/pull/7629))
- Add `ControlChanged::line_coding()`. ([#5756](https://github.com/embassy-rs/embassy/pull/5756))
- Add `Sender::write_transfer()` and `Receiver::read_transfer()`, which move more than one packet per call, and make the `embedded_io_async` implementations do the same, for higher throughput. ([#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Add `BufferedReceiver::read()` and `Sender::flush()` as inherent methods, so they work without importing the `embedded_io_async` traits. ([#7688](https://github.com/embassy-rs/embassy/pull/7688))
- Add `LineCoding::new()`, `LineCoding::from_bytes()` and `LineCoding::to_bytes()`. ([#7163](https://github.com/embassy-rs/embassy/pull/7163))
- Implement `defmt::Format` for `CdcAcmError`. ([#7631](https://github.com/embassy-rs/embassy/pull/7631))
- Fix `Sender::flush()` not sending a zero-length packet after a write that ended on a full packet, so the host didn't get the data until more was written. ([#7315](https://github.com/embassy-rs/embassy/pull/7315))

CDC NCM:
- Breaking: the network driver implements the `xarxa-driver` 0.2 `Driver` trait instead of `embassy-net-driver`'s, and takes the MTU at runtime: `embassy_net::State`, `Runner` and `Device` lose their `MTU` parameter, and `CdcNcmClass::into_embassy_net_device()` takes the MTU as an argument. ([#6860](https://github.com/embassy-rs/embassy/pull/6860))
- Breaking: `CdcNcmClass::new()` takes a `Config`, with the MAC address and the options of the data endpoints, instead of the MAC address and the max packet size. ([#7507](https://github.com/embassy-rs/embassy/pull/7507))
- Fix macOS intermittently leaving the data interface disabled, by accepting `SetEthernetPacketFilter`. ([#6844](https://github.com/embassy-rs/embassy/pull/6844))
- Fix `Receiver::read_packet()` panicking when the host sends a datagram longer than the buffer. The datagram is dropped. ([#7499](https://github.com/embassy-rs/embassy/pull/7499))
- Fix `GET_NTB_PARAMETERS` writing past the end of a control buffer shorter than 28 bytes. ([#7500](https://github.com/embassy-rs/embassy/pull/7500))
- Fix the NTB parameters and headers being sent in the wrong byte order on big-endian targets. ([#7500](https://github.com/embassy-rs/embassy/pull/7500))
- Fix the NetworkConnection notification naming the data interface instead of the communication interface. ([#7501](https://github.com/embassy-rs/embassy/pull/7501))

CMSIS-DAP v2:
- Breaking: `CmsisDapV2Class::new()` takes a `Config`, with the trace endpoint option and the options of the endpoints, instead of the max packet size and `trace`. ([#7507](https://github.com/embassy-rs/embassy/pull/7507))
- Fix `read_packet()` failing with `EndpointError::BufferOverflow` when a command filled the buffer exactly. ([#6217](https://github.com/embassy-rs/embassy/pull/6217))

DFU:
- Fix devices with neither `WILL_DETACH` nor `MANIFESTATION_TOLERANT` staying in the manifest state after a download, so the host never reset them. They report manifest-wait-reset and call `dfu_mode::Handler::system_reset()` on the host's bus reset. ([#6257](https://github.com/embassy-rs/embassy/pull/6257), [#6314](https://github.com/embassy-rs/embassy/pull/6314))
- Fix the app-mode DFU class answering `GET_STATUS` with the whole control buffer instead of the 6 status bytes. ([#6658](https://github.com/embassy-rs/embassy/pull/6658))

HID:
- Breaking: remove the `usbd-hid` feature, and `write_serialize()` from `HidWriter` and `HidReaderWriter`. Send the report bytes with `write()`, e.g. `write(&KeyboardReport::to_bytes())`. ([#7312](https://github.com/embassy-rs/embassy/pull/7312))
- Breaking: add `Config::interface_name`, which gives the HID interface a string descriptor. Set it to `None` for the previous descriptors. ([#7617](https://github.com/embassy-rs/embassy/pull/7617))
- Add `RequestHandler::reset()`, called on a bus reset, so a handler can go back to the Report protocol. ([#7477](https://github.com/embassy-rs/embassy/pull/7477))
- Add `HidReaderWriter::interface_number()`. ([#5527](https://github.com/embassy-rs/embassy/pull/5527))

MIDI:
- Breaking: `MidiClass::new()` takes a `MidiClassConfig` instead of `n_in_jacks`, `n_out_jacks` and `max_packet_size`. It panics if `MidiClassConfig::max_packet_size` isn't valid for the device speed (8, 16, 32 or 64 at full speed, 512 at high speed), so a high-speed device has to change it from the default of 64. ([#6945](https://github.com/embassy-rs/embassy/pull/6945), [#7595](https://github.com/embassy-rs/embassy/pull/7595), [#7770](https://github.com/embassy-rs/embassy/pull/7770))
- Breaking: `MidiClass::split()` returns `(Option<Sender>, Option<Receiver>)`, with `None` for a direction without jacks. ([#6824](https://github.com/embassy-rs/embassy/pull/6824))
- Add `MidiClass::new_with_names()` and `MidiClassState`, to name the interface and each jack. ([#7058](https://github.com/embassy-rs/embassy/pull/7058))
- Add `class::midi::MidiPacket`, `MidiPacketReader` and `MidiPacketWriter`, to encode and decode USB-MIDI event packets. ([#7124](https://github.com/embassy-rs/embassy/pull/7124), [#7163](https://github.com/embassy-rs/embassy/pull/7163))
- Fix sender-only and receiver-only MIDI devices writing incomplete descriptors. ([#6824](https://github.com/embassy-rs/embassy/pull/6824))
- Fix the endpoint descriptors missing the `bRefresh` and `bSynchAddress` fields that USB MIDI 1.0 requires. ([#7037](https://github.com/embassy-rs/embassy/pull/7037))

UAC:
- Breaking: `speaker::Speaker::new(builder, state, config)` takes a `speaker::Config` and returns `Self`, with `stream`, `feedback` and `control_monitor` fields, instead of taking positional arguments and returning a tuple. ([#6574](https://github.com/embassy-rs/embassy/pull/6574), [#6799](https://github.com/embassy-rs/embassy/pull/6799))
- Breaking: the speaker has no Feature Unit (mute and volume) by default. Set `speaker::Config::feature_unit` to one `FeatureUnitControls` entry for the master and each channel to get it back. ([#6799](https://github.com/embassy-rs/embassy/pull/6799), [#7225](https://github.com/embassy-rs/embassy/pull/7225))
- Breaking: `Speaker::stream` is the isochronous OUT endpoint instead of a `Stream`: read it with `read_transfer()`, and use `wait_enabled()` instead of `wait_connection()`. ([#7603](https://github.com/embassy-rs/embassy/pull/7603), [#7692](https://github.com/embassy-rs/embassy/pull/7692))
- Breaking: `Feedback::write()` takes the sample rate in samples per (micro)frame as 16.16 fixed point and encodes it for the bus speed, replacing `write_packet()`, which took raw bytes. Add `Feedback::packet_rate_hz()`. ([#7692](https://github.com/embassy-rs/embassy/pull/7692), [#7770](https://github.com/embassy-rs/embassy/pull/7770))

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
