# Embassy RP HAL

HALs implement safe, idiomatic Rust APIs to use the hardware capabilities, so raw register manipulation is not needed.

The embassy-rp HAL targets the Raspberry Pi RP2040 as well as RP235x microcontroller. The HAL implements both blocking and async APIs
for many peripherals. The benefit of using the async APIs is that the HAL takes care of waiting for peripherals to
complete operations in low power mode and handling interrupts, so that applications can focus on more important matters.

* [embassy-rp on crates.io](https://crates.io/crates/embassy-rp)
* [Documentation](https://docs.embassy.dev/embassy-rp/)
* [Source](https://github.com/embassy-rs/embassy/tree/main/embassy-rp)
* [Examples](https://github.com/embassy-rs/embassy/tree/main/examples/rp/src/bin)

## `embassy-time` time driver

If the `time-driver` feature is enabled, the HAL provides a global time driver for [embassy-time](https://crates.io/crates/embassy-time).
The default setting uses TIMER on RP2040 and always runs at 1 MHz.
The default setting uses TIMER0 on RP250.

On RP235x, the following mutually exclusive features select a different timer:

- `_timer1-time-driver` uses TIMER1 .
- `_mtimer-time-driver` uses the SIO machine timer.
- `_lp-time-driver` uses the always-on timer.

For `_mtimer-time-driver` and `_lp-time-driver`, configure the desired
`embassy-time` tick rate with the matching `embassy-time/tick-hz-*` feature.
The machine timer and always-on timer drivers convert between that tick rate
and their low-level-implementation-native microsecond and millisecond counters.

## RP235x machine timer

The `m_timer` module provides direct access to the RP235x 64-bit SIO machine timer.
It is available without enabling `_mtimer-time-driver` or `time-driver`.
Counter and alarm values in this module are expressed in microseconds.
When `_mtimer-time-driver` is enabled, the timer uses the compile-time
`embassy_time_driver::TICK_HZ` value for microsecond conversions.
Without `_mtimer-time-driver`, initialize it with the desired hardware tick frequency
through `m_timer::init(tick_hz)`.

## Embedded-hal

The `embassy-rp` HAL implements the traits from [embedded-hal](https://crates.io/crates/embedded-hal) (v0.2 and 1.0) and [embedded-hal-async](https://crates.io/crates/embedded-hal-async), as well as [embedded-io](https://crates.io/crates/embedded-io) and [embedded-io-async](https://crates.io/crates/embedded-io-async).

## Interoperability

This crate can run on any executor.

Optionally, some features requiring [`embassy-time`](https://crates.io/crates/embassy-time) can be activated with the `time-driver` feature. If you enable it,
the HAL provides the required `embassy-time` driver implementation.
