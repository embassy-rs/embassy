# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

- Breaking: fix `BssInfo::ie_length` and `BssInfo::snr` being read 2 bytes too early; `BssInfo::SIZE` (and the `from_bytes`/`from_bytes_mut`/`to_bytes` array length) is now 128 (was 124).
- Breaking: `Control::init` takes a `Config`, whose `country` sets the radio's rules (channels and transmit power) instead of the worldwide ones; `countries` is public. Pass `Config::default()` to keep the worldwide rules.
- Add the `host-auth` feature: `Control::start_ap_wpa2_host_auth` runs the WPA2-PSK 4-way handshake on the host, for firmware without an authenticator of its own (such as Raspberry Pi's builds for Linux); `wpa2_pmk` derives its key.
- Add support for the CYW43455 over SDIO (`Cyw43455`, `new_43455_sdio`).
- Add support for the BCM43430 over SDIO (`Cyw43430`, `new_43430_sdio`), as on the Raspberry Pi Zero 2 W.
- `State` takes the receive and transmit queue lengths as const generics, `State<N_RX, N_TX>`, defaulting to the 4 each it had; a busy link wants more, since a full receive queue drops packets.
- Fix `reset_core` waiting for the backplane to be busy instead of idle, which timed out on SDIO chips with a Cortex-R4.
- `State` is now `Send`, so it can be stored in a `ConstStaticCell`.
- Clear the scan event mask and subscription on cancellation.
- Keep WiFi responsive when the Bluetooth RX queue is full; resume queued records when space frees.
- Disassociate before retrying a failed or cancelled join.
- Fix SDIO ioctls hanging now and then: clear the interrupt status before reading the frames, not after, which also cleared the indication of a frame that arrived meanwhile and left it unread.
- `RX_BUF_SIZE` leaves room for a BDC data offset of up to 8 words, not one: the BCM43430's firmware sends some full-size frames with three, and they were dropped.
- Return `JoinError::InvalidPassphrase` instead of panicking when joining with an invalid passphrase.
- Add WPA3 and WPA2/WPA3 transition-mode SoftAP support.
- The multicast hardware address filter is now managed automatically by `embassy-net`/`xarxa` through the driver trait. `Control::(add|remove)_multicast_address` is removed.
- Add `bt-hci-transport` 0.1.0 support.
- Preserve host-owned Bluetooth control bits under simultaneous WiFi and Bluetooth load.
- Bluetooth uses interrupts instead of SPI polling
- Split SPI backplane transfers at 4 KiB page boundaries. A Bluetooth ring read crossing one could leave every backplane read stale until the chip was power-cycled.

## 0.7.0 - 2026-03-10

- Reset WPA security before creating secure AP
- Add `get_rssi()` to `Controller`
- Implement link state monitoring
- Always unsubscribe to cyw43 events (fix event leak)
- Add SDIO support for STM32
- Allow specifying nvram, get LWB+ working
- Improve join handling with better error reporting
- Replace `num_enum` dependency with internal macro
- Bump bt-hci to 0.8.0.
- Update to embedded-io 0.7
- Update embassy-sync to 0.8.0
- Update embassy-net-driver-channel to 0.4.0

## 0.6.0 - 2025-11-27

- Updated documentation for Control::join() #4678
- Bump bt-hci to 0.6.0.
- Add error handling to HCI transport implementation.
- Reset WPA security on AP creation #4709

## 0.5.0 - 2025-08-28

- bump bt-hci to 0.4.0

## 0.4.1 - 2025-08-26 (yanked)

- bump bt-hci to 0.4.0

## 0.4.0 - 2025-07-15

- bump embassy-sync to 0.7.0
- bump bt-hci to 0.3.0
- make State::new const fn

## 0.3.0 - 2025-01-05

- Update `embassy-time` to 0.4.0
- Add Bluetooth support.
- Add WPA3 support.
- Expand wifi security configuration options.

## 0.2.0 - 2024-08-05

- Update to new versions of embassy-{time,sync}
- Add more fields to the BssInfo packet struct #2461
- Extend the Scan API #2282
- Reuse buf to reduce stack usage #2580
- Add MAC address getter to cyw43 controller #2818
- Add function to join WPA2 network with precomputed PSK. #2885
- Add function to close soft AP. #3042
- Fixing missing re-export #3211

## 0.1.0 - 2024-01-11

- First release
