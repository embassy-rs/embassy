# Changelog for embassy-time-driver

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

## 0.2.3 - 2026-12-07

Just adding some more tick rates.

- Add the 24.576 MHz, 25.6 MHz, 27 MHz, 38.4 MHz and 62.5 MHz tick rates (`tick-hz-24_576_000`, `tick-hz-25_600_000`, `tick-hz-27_000_000`, `tick-hz-38_400_000`, `tick-hz-62_500_000`). ([#6064](https://github.com/embassy-rs/embassy/pull/6064), [#6547](https://github.com/embassy-rs/embassy/pull/6547), [#7259](https://github.com/embassy-rs/embassy/pull/7259))

## 0.2.2 - 2026-03-20

- Add 375KHz tick rate support

## 0.2.1 - 2025-08-26

- Allow inlining on time driver boundary
- Add 133MHz tick rate to support PR2040 @ 133MHz when `TIMERx`'s `SOURCE` is set to `SYSCLK`

## 0.2.0 - 2025-01-02

- The `allocate_alarm`, `set_alarm_callback`, `set_alarm` functions have been removed.
- `schedule_wake` has been added to the `Driver` trait.

## 0.1.0 - 2024-01-11

Initial release
