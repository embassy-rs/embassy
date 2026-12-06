# Changelog for embassy-mspm0

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

- feat: Add `pac-defmt` Cargo feature, which implements `defmt::Format` for PAC types.
- feat: Add I2C Controller (blocking & async) + examples for mspm0l1306, mspm0g3507 (tested MCUs) (#4435)
- fix gpio interrupt not being set for mspm0l110x
- feat: Add window watchdog implementation based on WWDT0, WWDT1 peripherals (#4574)
- feat: Add MSPM0C1105/C1106 support
- feat: Add adc implementation (#4646)
- fix: gpio OutputOpenDrain config (#4735)
- fix: add MSPM0C1106 to build test matrix
- feat: add MSPM0H3216 support
- feat: Add i2c target implementation (#4605)
- fix: group irq handlers must check for NO_INTR (#4785)
- feat: Add read_reset_cause function
- feat: Add module Mathacl & example for mspm0g3507 (#4897)
- feat: Add MSPM0G5187 support
- feat: add CPU accelerated division function (#4966)
- feat: Add trng implementation (#5172)
- fix: feature guard pins used for NRST and SWD (#5257)
- feat: Move from GPIO waker arrays to maitake-sync wait map
- fix: Flush the I2C controller FIFOs on the NACK/error paths, to prevent stale data
- feat: Add inherent async `read`, `write`, `flush`, `fill_buf`, `consume` and `read_ready` methods to `BufferedUart`, `BufferedUartRx`, `BufferedUartTx`
- fix: `embedded_hal_nb::serial::Read` for `BufferedUart`/`BufferedUartRx` reads from the RX buffer instead of the hardware FIFO
- fix: `BufferedUart`/`BufferedUartTx` `flush` and `blocking_flush` wait until the last byte has been transmitted, not just until the TX buffer is empty
- feat: Add `adc::TempSenseInstance` and `factoryregion::read_temp_calibration_constant()` for the internal temperature sensor
