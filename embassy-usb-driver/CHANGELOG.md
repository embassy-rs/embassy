# Changelog for embassy-usb-driver

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

- Breaking: replace `EndpointInfo::max_burst` and `EndpointConfig::{max_burst, max_streams, mult, bytes_per_interval}` with `companion`, the endpoint's `SuperSpeedEndpointCompanionInfo`, behind the new `superspeed` feature.
- Add `ssp_isochronous_companion`, behind the `superspeed` feature, and `eusb2_isochronous_companion`, behind the new `eusb2` feature, to `EndpointInfo` and `EndpointConfig`.
- Add `EndpointInfo::max_bytes_per_interval()`.
- Add `Speed::is_super()` and `Speed::uses_microframes()`.

## 0.3.0 - 2026-12-07

Significantly reworked driver traits, and high speed and SuperSpeed support.

- Breaking: remove the `embedded_io_async::Error` implementations for `EndpointError`, and the `embedded-io-async` dependency. ([#7598](https://github.com/embassy-rs/embassy/pull/7598))
- Breaking: `EndpointOut::read_transfer()` and `EndpointIn::write_transfer()` are required methods that move a whole transfer, so drivers can use multi-packet DMA and hardware FIFOs. `EndpointOut::read()` and `EndpointIn::write()` are removed: use `read_transfer()` and `write_transfer()`. ([#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Breaking: merge `ControlPipe` into `Bus`. `Driver::start()` returns only the `Bus`, which has `control_max_packet_size()`, `control_data_out()`, `control_data_in()`, `control_accept()`, `control_reject()` and `control_accept_set_address()`, and `Bus::poll()` returns `Event::Setup` for a SETUP packet instead of `ControlPipe::setup()`. The data stage methods move the whole data stage, and the control methods must return early without consuming the event when the transfer can no longer complete (reset, suspend, power removed, new SETUP). ([#7558](https://github.com/embassy-rs/embassy/pull/7558))
- Breaking: `Bus::endpoint_set_enabled()`, `Bus::endpoint_set_stalled()` and `Bus::force_reset()` are async, so drivers for controllers behind SPI or I2C can access their registers. ([#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Breaking: add required `Bus::endpoint_is_enabled()` and `Endpoint::is_enabled()`. ([#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Breaking: add required `Endpoint::set_stalled()` and `Endpoint::is_stalled()`, so a class can stall its own endpoint without access to the `Bus`. ([#7472](https://github.com/embassy-rs/embassy/pull/7472), [#7598](https://github.com/embassy-rs/embassy/pull/7598))
- Breaking: `Endpoint::info()` returns the `EndpointInfo` by value. ([#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Breaking: `Driver::alloc_endpoint_in()` and `Driver::alloc_endpoint_out()` take an `&EndpointConfig`, with the endpoint's address, type, max packet size and interval, the number of packet buffers to use (`buffers`, e.g. 2 for double buffering) and the SuperSpeed fields. ([#7216](https://github.com/embassy-rs/embassy/pull/7216), [#7487](https://github.com/embassy-rs/embassy/pull/7487), [#7507](https://github.com/embassy-rs/embassy/pull/7507))
- Breaking: add `EndpointInterval`, the polling period of an endpoint, and use it for `EndpointInfo::interval` and `EndpointConfig::interval` instead of the `u8` `interval_ms`. It converts to and from the descriptor `bInterval` with `b_interval()` and `from_b_interval()`; use `EndpointInterval::NONE` for bulk and control endpoints. ([#7543](https://github.com/embassy-rs/embassy/pull/7543), [#7558](https://github.com/embassy-rs/embassy/pull/7558))
- Breaking: make `EndpointInfo` `#[non_exhaustive]`; create it with `EndpointInfo::new()`. It has new `max_burst` and `additional_transactions` fields for SuperSpeed bursts and high-bandwidth high-speed endpoints. ([#7507](https://github.com/embassy-rs/embassy/pull/7507), [#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Breaking: add required `Driver::max_speed()`, the fastest speed the peripheral can run at with its PHY. ([#7758](https://github.com/embassy-rs/embassy/pull/7758), [#7770](https://github.com/embassy-rs/embassy/pull/7770))
- Breaking: `Event::Reset` carries the `Speed` the bus was reset to. ([#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Breaking: add `Speed::Super` and `Speed::SuperPlus`, and make `Speed` `#[non_exhaustive]`. ([#7543](https://github.com/embassy-rs/embassy/pull/7543))
- Breaking: make `Event` and `EndpointError` `#[non_exhaustive]`. ([#7598](https://github.com/embassy-rs/embassy/pull/7598))
- Breaking: on isochronous endpoints, `EndpointOut::read_transfer()` and `EndpointIn::write_transfer()` move one service interval's data per call, and `write_transfer()` ignores `needs_zlp` and returns `EndpointError::BufferOverflow` when `buf` is longer than a service interval's data. ([#7704](https://github.com/embassy-rs/embassy/pull/7704))
- Add `EndpointConfig::full_speed_max_packet_size` and `EndpointInfo::full_speed_max_packet_size`, the max packet size of a high-speed device's endpoint while the bus runs at full speed. Drivers that support high speed switch to it after a bus reset that negotiates full speed, and report the max packet size in use in `EndpointInfo::max_packet_size`. ([#7770](https://github.com/embassy-rs/embassy/pull/7770))
- Add `UsbHostAllocator::device_removed()`, which the host stack calls with a `host::AddressSet` when devices are unplugged, so the driver can fail their pending transfers. It has a default implementation that does nothing. ([#7212](https://github.com/embassy-rs/embassy/pull/7212))
- Make the `EndpointAddress` methods `from_parts()`, `direction()`, `is_in()`, `is_out()` and `index()` `const`. ([#6670](https://github.com/embassy-rs/embassy/pull/6670))

## 0.2.2 - 2026-05-28

- **Un-breaking change**: Re-add embedded-io-async 0.6.1 support.

## 0.2.1 - 2026-05-04

- Add `EndpointOut::read_transfer()` and `EndpointIn::write_transfer()` provided methods.
- USB host-side driver traits and types

## 0.2.0 - 2025-07-16

- Make USB endpoint allocator methods accept an optional `EndpointAddress`.

## 0.1.1 - 2025-07-15

- Add `embedded_io_async::Error` implementation for `EndpointError` ([#4176](https://github.com/embassy-rs/embassy/pull/4176))
