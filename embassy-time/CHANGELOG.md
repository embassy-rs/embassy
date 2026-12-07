# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

## 0.5.2 - 2026-12-07

This release adds panic-free variants of the timer, ticker, timeout and delay functions, a time driver for the ARM CMSDK timer, and tickers that fire immediately.

- `Timer::after`, `Ticker::every`, `Ticker::reset_after`, `with_timeout` and `WithTimeout::with_timeout` take `impl Into<Duration>` instead of `Duration`. Where the argument's type was inferred from the parameter, as in `Timer::after(d.try_into().unwrap())`, name the type: `Timer::after(Duration::try_from(d).unwrap())`. ([#6192](https://github.com/embassy-rs/embassy/pull/6192), [#6157](https://github.com/embassy-rs/embassy/pull/6157))
- Add `Timer::try_after`, `Timer::try_after_ticks`, `Timer::try_after_nanos`, `Timer::try_after_micros`, `Timer::try_after_millis`, `Timer::try_after_secs`, `Ticker::try_every`, `Ticker::checked_reset`, `Ticker::checked_reset_at`, `Ticker::checked_reset_after`, `try_with_timeout`, `WithTimeout::try_with_timeout` and `try_block_for`, which return `None` where their panicking counterparts would overflow the deadline. ([#6157](https://github.com/embassy-rs/embassy/pull/6157))
- Add `Ticker::now_and_every`, which creates a ticker whose first tick fires immediately. ([#6660](https://github.com/embassy-rs/embassy/pull/6660))
- Add `Ticker::reset_to_now`, which makes the next tick fire immediately. ([#6660](https://github.com/embassy-rs/embassy/pull/6660))
- Add a time driver for the ARM CMSDK timer (`cmsdk` feature, `driver_cmsdk` module). With the `cortex-m` feature, `driver_cmsdk::init_cortex_m` also unmasks the timer interrupts. ([#6114](https://github.com/embassy-rs/embassy/pull/6114))
- Add the 24.576 MHz, 25.6 MHz, 27 MHz, 38.4 MHz and 62.5 MHz tick rates (`tick-hz-24_576_000`, `tick-hz-25_600_000`, `tick-hz-27_000_000`, `tick-hz-38_400_000`, `tick-hz-62_500_000`). ([#6064](https://github.com/embassy-rs/embassy/pull/6064), [#6547](https://github.com/embassy-rs/embassy/pull/6547), [#7259](https://github.com/embassy-rs/embassy/pull/7259))
- Make `Instant::checked_duration_since`, `Instant::saturating_duration_since`, `Instant::saturating_add` and `Instant::saturating_sub` usable in `const` contexts. ([#6671](https://github.com/embassy-rs/embassy/pull/6671))
- Implement `Display` and `core::error::Error` for `TimeoutError`. ([#5968](https://github.com/embassy-rs/embassy/pull/5968))
- Fix the `wasm` time driver failing in Node.js and web workers, which have no `window`. ([#6938](https://github.com/embassy-rs/embassy/pull/6938))
- Fix the `std` time driver deadlocking when a waker calls `Instant::now()`. ([#4978](https://github.com/embassy-rs/embassy/pull/4978))
- Change the `std` time driver to wake a waker scheduled for a time that already passed right away, inside `schedule_wake`, like the other time drivers do. ([#4978](https://github.com/embassy-rs/embassy/pull/4978))

## 0.5.1 - 2026-03-11

- Add `as_nanos` and `from_nanos` where missing
- Add `Instant::try_from_nanos`
- Added 375KHz tick rate support
- Upgrade embassy-executor to 0.10.0

## 0.5.0 - 2025-08-26

- Allow inlining on time driver boundary
- Add `saturating_add` and `saturating_sub` to `Instant`
- Add `Instant::try_from_*` constructor functions
- Add `Duration::try_from_*` constructor functions
- Don't select `critical-section` impl for `std`
- Manually implement the future for `with_timeout`
- Add 133MHz tick rate to support PR2040 @ 133MHz when `TIMERx`'s `SOURCE` is set to `SYSCLK`
- Implement Sum for Duration

## 0.4.0 - 2025-01-02

- `embassy-time-driver` updated from v0.1 to v0.2.
- embassy-time no longer provides an `embassy-time-queue-driver` implementation

## 0.3.2 - 2024-08-05

- Implement with_timeout()/with_deadline() method style call on Future
- Add collapse_debuginfo to fmt.rs macros.

## 0.3.1 - 2024-01-11

- Add with\_deadline convenience function and example
- Implement Clone for Delay
- Make Ticker::next Send+Sync
- Add timestamp features

## 0.3.0 - 2024-01-11

- Update `embedded-hal-async` to `1.0.0`
- Update `embedded-hal v1` to `1.0.0`
- Split the time driver to a separate `embassy-time-driver` crate.

## 0.2.0 - 2023-12-04

- Added tick rates in multiples of 10 kHz
- Remove nightly and unstable-traits features in preparation for 1.75.
- Update heapless to 0.8.

## 0.1.5 - 2023-10-16

- Added `links` key to Cargo.toml, to prevent multiple copies of this crate in the same binary.
  Needed because different copies might get different tick rates, causing
  wrong delays if the time driver is using one copy and user code is using another.
  This is especially common when mixing crates from crates.io and git.

## 0.1.4 - 2023-10-12

- Added more tick rates

## 0.1.3 - 2023-08-28

- Update `embedded-hal-async` to `1.0.0-rc.2`
- Update `embedded-hal v1` to `1.0.0-rc.2`

## 0.1.2 - 2023-07-05

- Update `embedded-hal-async` to `0.2.0-alpha.2`.
- Update `embedded-hal v1` to `1.0.0-alpha.11`. (Note: v0.2 support is kept unchanged).

## 0.1.1 - 2023-04-13

- Update `embedded-hal-async` to `0.2.0-alpha.1` (uses `async fn` in traits).
- Update `embedded-hal v1` to `1.0.0-alpha.10`. (Note: v0.2 support is kept unchanged).
- Remove dep on `embassy-sync`.
- Fix reentrancy issues in the `std` time driver (#1177)
- Add `Duration::from_hz()`.
- impl `From` conversions to/from `core::time::Duration`.
- Add `#[must_use]` to all futures.
- Add inherent `async fn tick()` to `Ticker`, so you can use it directly without the `Stream` trait.
- Add more tick rates.
- impl `Default` for `Signal`
- Remove unnecessary uses of `atomic-polyfill`

## 0.1.0 - 2022-08-26

- First release
