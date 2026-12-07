# Changelog for embassy-usb-synopsys-otg

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->

## Unreleased - ReleaseDate

- `Driver::max_speed()` reports high speed when the driver uses a high-speed PHY.
- Fixed: a high-speed device's endpoints use their full-speed max packet size (`EndpointConfig::full_speed_max_packet_size`) while the bus runs at full speed.
- Fixed: a device's control IN transfers hung after the host abandoned one.
- Fixed: 2 ms full-speed frames on hosts with a 16-bit UTMI+ PHY interface.
- Fixed: device endpoint allocation failing with "Not enough FIFO capacity" on cores with a small FIFO.
- Fixed: a new isochronous IN stream missed the host's first polls when the endpoint's interval is longer than one (micro)frame.
- Fixed: an isochronous IN packet that the host collected late in its frame could be sent twice.
- Fixed: host `request_out()` sends a ZLP after a full-packet OUT transfer when `ensure_transaction_end` is set. Isochronous pipes ignore it.
- Fixed: USB host pipes now return `Disconnected` when their device is removed from a hub, including pending transfers.
- Fixed: host control requests without a data stage have an IN status stage, whatever their direction. Before, a control IN request with `wLength` 0 hung.
- Fixed: the host data toggle after an IN transfer that ends with a zero-length packet. The next transfer failed with `DataToggleError`.
- Fixed: dropping a host transfer before it completes stops it. Before, the channel kept polling and took the data of the next transfer, the interrupt handler could write into the dropped buffer, and the data toggle could get out of sync with the device.
- Fixed: host transfers on several pipes at once could hang when the controller's request queue was full.
- Fixed: a host IN transfer fails with `BufferOverflow` when a packet doesn't fit in the buffer, instead of returning the truncated data.
- Fixed: host transactions are retried up to three times on transaction errors, instead of failing the transfer with `BadResponse` on the first one.
- Fixed: host isochronous pipes transfer once per service interval, instead of in every frame, and always use DATA0.
- Added: host control pipes fail with `Timeout` after the time set with `set_timeout()`.


- Fixed: the host waits for a connection to be stable for 100 ms before it resets the port (USB 2.0 §7.1.7.3). Before, it reset on the first connect event, so a device that bounced while plugged in could be reset mid-bounce. A device that goes away during that 100 ms is reported as disconnected, so transfers in flight are woken.
- Fixed: control transfers longer than 127 bytes. The size registers of EP0 are only 7 bits wide, so a 128 byte IN data stage was sent as 0 bytes, and a longer OUT data stage did not complete. EP0 now does one packet per transfer.
- **Breaking:** `ControlPipe` is no longer public, the control pipe is part of `Bus`, and `Driver::start()` returns just the `Bus`. A control transfer stage now also ends when the bus is suspended, or VBUS is removed with VBUS detection enabled.
- **Breaking:** Add `tx_fifo_count` to `OtgInstance`. This is the number of TX FIFOs. If there is no free TX FIFO, allocation of an IN endpoint fails. The TX FIFO number is not the endpoint number.
- Changed: `embassy-time` is now an optional feature for device mode. Remote wakeup is now supported via `embassy-time`.
- **Breaking:** The driver types are generic over a `SharedRawMutex`: `CriticalSectionRawMutex` by default, or a reference to any `embassy_sync` raw mutex. `State`, `HostState`, `OtgInstance`, `OtgHostInstance` and `OtgHostAllocator` implement `Clone` instead of `Copy`.
- Fixed: Clearing an endpoint halt now resets the data toggle to DATA0, as does enabling an endpoint for a new configuration or alternate setting.
- Fixed: Stalling an IN endpoint with a transfer in flight no longer leaves it permanently unusable.
- Fixed: Disabling an endpoint now waits for the core to acknowledge, and OUT endpoints are disabled under global OUT NAK.
- Fixed: A suspend latched before a bus reset no longer wedges enumeration.
- Fixed: A bus reset now wakes endpoint futures so they observe the endpoint being disabled, and discards data received before the reset.
- Fixed: Periodic IN transfer future can no longer park forever.
- Fixed: Later events no longer override earlier ones.
- Fixed: Correctly work with low-speed devices over high-speed hubs.
- Fixed: A driver created after a previous one was dropped no longer panics at start.
- Fixed: An isochronous IN packet is sent at the host's next poll, also at high speed, and dropped if the host doesn't poll for it. Before, a packet the host did not poll for in its frame stayed in the FIFO with the frame parity flipped, which left the FIFO and the core out of step on some cores, and the writer could wait for room in the FIFO forever.
- Changed: `write_transfer` on an isochronous IN endpoint returns once the host has collected the packet, or it was dropped.
- Changed: on isochronous endpoints, `read_transfer` receives one packet and `write_transfer` sends one packet per call, instead of packets of several service intervals. `write_transfer` returns `EndpointError::BufferOverflow` when `buf` is longer than `max_packet_size`.
- Fixed: An isochronous OUT endpoint receives packets in any frame. Before, it only took them in frames of the parity it was armed for, so with a service interval of an even number of frames it stopped after the first packet, and with one frame the first packet was lost half of the time.
- Fixed: A bus reset or a new SETUP during a control transfer no longer leaves the device unresponsive.
- Fixed: The status stage of a control transfer no longer clears NAK on EP0 OUT while the next SETUP is in the RX FIFO, which made the interrupt handler panic.

## 0.4.0 - 2026-05-28

- **Breaking:** type-erased `State`/`HostState`, non-generic `OtgInstance`/`OtgHostInstance`, endpoint allocation in `State`, const generics removed from device/host drivers. Static state now needs to be constructed as `StateStorage::new()`/`HostStateStorage::new()` and then `as_state()`/`as_host_state()` must be called to obtain the state reference.
- **Breaking:** type-erased `OtgState`/`OtgHostState`, non-generic `OtgInstance`/`OtgHostInstance`, endpoint allocation in `State`, const generics removed from device/host drivers.
- **Breaking:** `OtgInstance::endpoint_count`, `OtgHostInstance::channel_count` have been removed.
- **Breaking:** `endpoint_count`, and `channel_count` parameters have been removed from the interrupt handler functions.
- Allow using 16 host channels

## 0.3.3 - 2026-05-04

- New feature: "host" for embassy-usb-host support
- Implemented remote wakeup support

## 0.3.2 - 2026-03-10

- Disabling an OUT endpoint no longer flushes the TX FIFO of the corresponding IN endpoint
- Upgrade embassy-sync to 0.8.0

## 0.3.1 - 2025-08-26

- Improve receive performance, more efficient copy from FIFO

## 0.3.0 - 2025-07-22

- Bump `embassy-usb-driver` to v0.2.0

## 0.2.0 - 2024-12-06

- Fix corruption in CONTROL OUT transfers (and remove `quirk_setup_late_cnak`)
- Fix build with `defmt` enabled
- Add USBPHYC clock configuration for H7RS series
- Add support for ISO endpoints
- Add support for a full-speed ULPI mode
- Add OTG core DMA address registers
- Ensure endpoint allocation fails when `endpoint_count < MAX_EP_COUNT`.
- New configuration option: `xcvrdly` (transceiver delay).
- `EpState` now implements `Send` and `Sync`.
- The default value of `vbus_detection` is now `false`.

## 0.1.0 - 2024-04-30

Initial release.
