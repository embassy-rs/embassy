# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

## 0.5.0 - 2026-12-07

Moved to the `xarxa-driver` trait, and hardware multicast filter support.

- Breaking: `Device` implements the `xarxa-driver` 0.2 `Driver` trait instead of `embassy-net-driver`'s, and `driver` re-exports `xarxa-driver`. The `MTU` const generic of `State`, `Runner`, `RxRunner`, `TxRunner` and `Device` is gone: pass the MTU to `new()`. Runners receive by taking an empty buffer with `rx_buf()`, filling it and pushing it with `rx()`, and transmit the packets they get from `tx()`; `rx_done()`, `tx_buf()` and `tx_done()` and their `try_`/`poll_` variants are removed. Packets come from the stack's packet pool, so `State` no longer holds a packet buffer per queue slot. ([#6860](https://github.com/embassy-rs/embassy/pull/6860), [#7164](https://github.com/embassy-rs/embassy/pull/7164), [#7627](https://github.com/embassy-rs/embassy/pull/7627), [#7725](https://github.com/embassy-rs/embassy/pull/7725))
- Add hardware multicast filter support: `StateRunner::multicast_filter()`, `StateRunner::multicast_filter_changed()` and `StateRunner::poll_multicast_filter_changed()` give the multicast addresses the stack listens on, as a `MulticastFilter`, so the runner can program them into the hardware filter. `StateRunner::mark_multicast_filter_changed()` makes them be reported again, for example after the hardware lost them in a reset. ([#6921](https://github.com/embassy-rs/embassy/pull/6921))
- Add `StateRunner::get_hardware_address()`. ([#6154](https://github.com/embassy-rs/embassy/pull/6154))

## 0.4.0 - 2026-03-11

- Update embassy-sync to 0.8.0

## 0.3.2 - 2025-08-26

## 0.3.1 - 2025-07-16

- Update `embassy-sync` to v0.7.0

## 0.3.0 - 2024-08-05

- Add collapse_debuginfo to fmt.rs macros.
- Update embassy-sync version

## 0.2.0 - 2023-10-18

- Update `embassy-net-driver` to v0.2
- `Runner::new` now takes an `embassy_net_driver::HardwareAddress` parameter.
- `Runner::set_ethernet_address` is now `set_hardware_address`.

## 0.1.0 - 2023-06-29

- First release
