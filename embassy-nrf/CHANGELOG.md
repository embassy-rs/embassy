# Changelog for embassy-nrf

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

- added: the `tick-counter` feature, which provides the counter of the new `embassy-tick-counter` crate: the cycle counter of the CPU.
- changed: `time` and its `Hertz` come from `embassy-tick-counter`, shared with embassy-rp.
- fixed: `nfct`: `NfcT::receive` returns `Error::RxOverrun` instead of panicking when a frame is longer than the buffer.
- changed: `nfct`: cancelling an `NfcT` future or dropping `NfcT` disables the peripheral.
- changed: EGU: peripheral singletons replaced by EGUn_CHX allowing to pass individual EGU channels, and replace the `Trigger` type with `Egu` that operates on a single channel.
- fixed: `radio::ieee802154`: `Radio::receive` returns the new `Error::InvalidLength` for a received PHR outside 2..=127 instead of `Ok`, so `Packet::len` can no longer underflow and panic on a false `CrcOk` (#7816).
- added: `nfct::NfcT::halt()`, so the card stays reachable after a HLTA or S(DESELECT) without a field reset.
- changed: USB: the `usbhs` driver makes a high-speed device. It needs the `high-speed` feature of embassy-usb; without it `embassy_usb::Builder::new` panics.
- fixed: clear inherited GPIO wake sources in `init()` so unhandled pins do not block async GPIO PORT interrupts.
- added: support for nrf54lm20b (`nrf54lm20b-app-s` feature). It shares the nrf54lm20a drivers and additionally has the `AXONS` interrupt.

- added: nRF54L (secure): `config.grtc_reset_interrupts` clears GRTC compare interrupt enables and events at init, so compare interrupts left by the previous firmware (the GRTC survives a soft reset) cannot fire forever.
- changed: `uarte`, `buffered_uarte`: `Config::baudrate` is a `u32` in bits per second, and the `Baudrate` enum is removed. Any baud rate up to 1 Mbaud can be used, and up to 4 Mbaud on nRF54L UARTE00. The constructors of `Uarte`, `UarteTx`, `UarteRx`, `BufferedUarte`, `BufferedUarteTx` and `BufferedUarteRx` return `Result<Self, uarte::ConfigError>`, and `set_baudrate` takes a `u32` and returns `Result<(), uarte::ConfigError>`.
- fixed: `uarte`, `buffered_uarte`: on nRF54L, UARTE00 now runs at the configured baud rate when the CPU is at 64 or 128 MHz (#6214).
- fixed: `timer`: on nRF54L, TIMER00 now runs at the set frequency when the CPU is at 64 MHz. Its input frequency is read from `PLL.CURRENTFREQ` instead of being fixed at 128 MHz (#7630).
- changed: `timer`: `set_frequency()` now also panics in release builds if the desired frequency for the timer's input clock cannot be reached by dividing by 2^N, where N is from [0, 9]
- added: `uarte`, `buffered_uarte`: `Config` fields `stop_bits` for two stop bits (all chips except nRF52832) and `data_bits` for 4 to 8 data bits (nRF54L).
- changed: `uarte`, `buffered_uarte`: `uarte::Parity` is an enum with `ParityNone`, `ParityEven` and `ParityOdd` (nRF52820, nRF52833, nRF5340, nRF54L) instead of the PAC's `ConfigParity`: `Excluded` is now `ParityNone` and `Included` is `ParityEven`. `buffered_uarte::Parity` is removed, use `uarte::Parity`.
- fixed: `buffered_uarte`: RX no longer hangs if interrupts are delayed while both halves of the RX buffer fill up (nRF52, nRF53, nRF91).
- fixed: USB: clearing the halt of a bulk or interrupt endpoint that wasn't halted now resets its data toggle, so the next packet isn't lost.
- fixed: USB: isochronous OUT endpoints now receive data. Before, selecting an alternate setting with one panicked, and reads never returned.
- fixed: USB: isochronous IN packets are no longer corrupted on nRF52840 (erratum 166).
- fixed: USB: an isochronous IN endpoint with a service interval longer than a frame now sends one packet per interval, instead of one per frame that the host mostly didn't collect.
- fixed: USB: stalling a bulk or interrupt IN endpoint drops the packet it holds, so after the halt is cleared the host gets what is written next.
- changed: USB: on the isochronous endpoints, `read_transfer` receives one packet and `write_transfer` sends one packet per call, instead of packets of several service intervals. `write_transfer` returns `EndpointError::BufferOverflow` when `buf` is longer than `max_packet_size`, and ignores `needs_zlp`.
- changed: PAC types no longer implement `Debug` by default.
- added: `pac-defmt` and `pac-debug` Cargo features, which implement `defmt::Format` and `Debug` for PAC types.
- changed: usb: the control pipe is part of `Bus`, and a control transfer stage now ends when the bus is suspended, so the suspend is not missed.
- added: on nRF54L, `ppi::Ppi` constructors panic if an event or task is not in the channel's power domain, and `PpiGroup::add_channel`/`remove_channel` panic if the group and channel are in different power domains.
- removed: `gpio::AnyPin` is no longer public. Pass type-erased pins around as `gpio::Flex`, `gpio::Input` or `gpio::Output`.
- changed: `gpio` `persist()` no longer requires a `'static` pin.
- changed: drivers take per-signal pin traits instead of `gpio::Pin`: `spim::{SckPin, MosiPin, MisoPin}`, `spis::{SckPin, MosiPin, MisoPin, CsPin}`, `uarte::{TxPin, RxPin, CtsPin, RtsPin}` (also used by `buffered_uarte`), `twim::{SclPin, SdaPin}`, `twis::{SclPin, SdaPin}`, `pwm::OutPin`, `pdm::{ClkPin, DinPin}`, `i2s::{MckPin, SckPin, LrckPin}`, `qdec::{APin, BPin, LedPin}`, `qspi::{SckPin, CsPin, Io0Pin, Io1Pin, Io2Pin, Io3Pin}` and `sqspi::{SckPin, CsPin, Io0Pin, Io1Pin, Io2Pin, Io3Pin}`. They're implemented for all pins, except on nRF54L.
- added: nRF54L power domains: `domain` module with `Domain`, `Domain0`..`Domain3`, `DomainPeripheral` and `DomainPin`. Peripherals only accept pins in their own power domain, or their dedicated pins on P2.
- added: `cross-domain-pins` Cargo feature for nRF54L15, nRF54L10 and nRF54L05. It allows SERIAL20/SERIAL21 to use their dedicated pins on P2, and enables Constant Latency mode in `init()`.
- added: `spis` support for SERIAL00 on nRF54L.
- changed: `ppi::Ppi` and `ppi::PpiGroup` no longer have a channel or group type parameter.
- removed: `ppi::AnyStaticChannel`, `ppi::AnyConfigurableChannel` and `ppi::AnyGroup`. `Ppi` and `PpiGroup` are already type-erased.
- changed: `gpio::Input`, `gpio::Flex` and `gpio::OutputOpenDrain` have a `Mode` parameter, defaulting to `Blocking`. `new` creates a blocking driver; `new_async` creates an async driver and takes an interrupt binding to `gpio::InterruptHandler` for the pin. The `wait_for_*` methods only exist in async mode.
- changed: `gpiote::InputChannel` has a `Mode` parameter, defaulting to `Blocking`. `new` creates a channel without the `wait*` methods; `new_async` takes an interrupt binding to `gpiote::InterruptHandler` for the channel.
- added: `gpio::InterruptHandler` and `gpiote::InterruptHandler`. Each handler only services its own pin or channel, so several handlers, including your own, can be bound to the same GPIOTE interrupt.
- changed: `init()` no longer configures GPIOTE or enables its interrupts. Async GPIO drivers and async `InputChannel`s enable them when created.
- changed: `gpiote::GpiotePin` is implemented on all chips, and has an `Interrupt` associated type. `gpiote::Channel` has an `Interrupt` associated type.
- removed: the `gpiote` Cargo feature. The `gpiote` module is always available.
- removed: `config::Config::gpiote_interrupt_priority`. Set the priority on the GPIOTE interrupt instead.
- bugfix: apply the nRF52832 anomaly 108 and nRF52805/nRF52810/nRF52811 anomaly 217 RAM workarounds in `init()`, as Nordic's `SystemInit` does.
- bugfix: apply the anomaly 246 workaround in `init()` on all nRF52 chips except nRF52832, fixing intermittent extra current consumption (around 350 µA) in System ON Idle.
- added: `nfct` on the nRF54L family (nRF54L05, nRF54L10, nRF54L15, nRF54LM20).
- added: `i2s` on the nRF91 family (nRF9120, nRF9151, nRF9160, nRF9161).
- added: `gpio::Flex::is_input`, `Flex::is_output` and `Flex::is_disconnected`.
- added: inherent `read_ready` method on `BufferedUarte` and `BufferedUarteRx`.
- bugfix: buffered_uarte: `BufferedUarteRx::read_ready` no longer returns `true` when no data has been received, and returns overrun errors, like `BufferedUarte::read_ready`.
- bugfix: enforce each peripheral's own EasyDMA `MAXCNT` limit in uarte, buffered_uarte, spim, spis, twim, twis, i2s, pdm, pwm and saadc instead of the chip-wide `DMA_SIZE`.
- added: per-peripheral `DMA_SIZE` constants in the `uarte`, `spim`, `spis`, `twim`, `twis`, `i2s`, `pdm` and `saadc` modules, and `pwm::MAX_SEQUENCE_LEN`.
- removed: the crate-level `DMA_SIZE` constant. It was wrong because the max DMA size changes per peripheral.
- added: `crypto` module for the CryptoCell (nRF52840, nRF91, nRF5340) and CRACEN (nRF54L) accelerators, with the same API on both:
  - `crypto::symmetric::Symmetric`: AES in ECB, CBC, CTR, CMAC, CCM and, on nRF5340 and nRF54L, GCM; SHA-1/SHA-2 hash and HMAC; ChaCha20 and ChaCha20-Poly1305, plus ChaCha8/ChaCha12 and their Poly1305 AEADs on the CryptoCell
  - `crypto::pka::Pka`: ECDSA, ECDH and RSA, with NIST P-192/P-224/P-256/P-384/P-521 and secp256k1 curve parameters
  - `crypto::rng::Rng`
- changed: renamed crypto RNG drivers:
  - the CryptoCell RNG driver `cryptocell::rng::CcRng` is now `crypto::rng::Rng`.
  - The CRACEN RNG driver `cracen::Cracen` is now `crypto::rng::Rng`.
- removed: `cryptocell::activate`. The accelerator is powered while any `crypto` driver exists.
- added: `embassy-crypto` drivers behind one `embassy-crypto-<operation>` feature each: hash, HMAC, AES, ChaCha8/12/20 and ChaCha8/12/20-Poly1305, P-256 and P-384 arithmetic, ECDH and ECDSA, RNG.
  - Enabling any of these features takes over the peripheral, so the singleton disappears from `Peripherals`.
- added: System OFF support for the nRF54L series.
- bugfix: buffered_uarte: nRF54: reset the RX state when creating a `BufferedUarteRx`, so recreating one after dropping it receives data again.
- bugfix: buffered_uarte: nRF54: stop the RX DMA and resume it on `consume()` when the RX buffer fills up, instead of panicking.
- bugfix: usb: don't re-arm OUT endpoints twice per packet, which could silently drop received packets under load.
- bugfix: usb: apply the nRF52840 Erratum 199 workaround around USBD EasyDMA transfers.
- changed: allow configuring I2S in master mode without master clock output pin
- changed: `Spim`, `Spis`, `Twim`, `Twis`, `Uarte`, `UarteTx`, `UarteRx` and `UarteRxWithIdle` now have a `Mode` generic (`crate::mode::{Async, Blocking}`). `new*` constructors take the interrupt binding and return the `Async` driver, the new `new_blocking*` constructors take no binding and return the `Blocking` driver. Async methods are only available on `Async` drivers.
- changed: constructor argument order is now peripheral, pins, timer/PPI channels, interrupt binding, buffers, config in `spim`, `spis`, `twim`, `twis`, `uarte`, `buffered_uarte`, `i2s`, `pdm`, `qdec`, `qspi` and `sqspi`.
- changed: pins are now passed TX before RX: `Uarte`/`BufferedUarte` take `txd, rxd`, `Spim` takes `sck, mosi, miso`, `Spis` takes `sck, mosi, miso, cs`, `Twim`/`Twis` take `scl, sda`. `BufferedUarte` takes `tx_buffer, rx_buffer`.
- changed: `UarteTx::new_with_rtscts` and `UarteRx::new_with_rtscts` are now `new_with_cts` and `new_with_rts`.
- changed: `Uarte::split_by_ref` and `BufferedUarte::split_by_ref` are now `split_ref` and return owned halves borrowing the driver. `BufferedUarte::split` now returns `(BufferedUarteTx, BufferedUarteRx)`.
- changed: `BufferedUarte`, `BufferedUarteTx` and `BufferedUarteRx` on nRF54L no longer have an instance generic.
- changed: `Twis::respond_to_read` and its variants now return `ReadStatus` instead of the number of bytes sent. `twis::Error::OverRead` is removed.
- changed: `gpio::Input::get_level`, `Flex::get_level`, `Output::get_output_level` and `Flex::get_output_level` are now `level` and `output_level`.
- changed: `wdt::WatchdogHandle::pet` and `is_pet` are now `feed` and `is_fed`, `Watchdog::awaiting_pets` is now `awaiting_feeds`.
- changed: `pwm::SimplePwm` constructors take `SimpleConfig` by value, its setters take `&mut self`, `set_period`/`period` are now `set_frequency`/`frequency` taking and returning `time::Hertz`, and `duty`/`set_duty` moved to per-channel `SimplePwmChannel` handles obtained with `ch0()`..`ch3()` or `split()`.
- added: `time::Hertz`.
- added: `gpio::OutputOpenDrain`.
- added: `pwm::SimplePwmChannel` implementing `embedded_hal::pwm::SetDutyCycle`.
- added: `embedded_hal_02::blocking::i2c::Transactional` for `Twim`.
- added: `embedded_io::Write` for `Uarte` and `UarteTx`.
- added: `Spim::set_config`, `Spis::set_config` and `Twim::set_config` inherent methods.
- bugfix: twis: apply `scl_pullup` instead of `sda_pullup` to the SCL pin.
- changed: removed the `fixed` dependency. `temp::Temp::read` is renamed to `read_celsius_x4` and returns an `i32` in units of 0.25 °C. `pdm::Config::gain_left`, `gain_right` and `Pdm::set_gain` take an `i8` in units of 0.5 dB.
- removed: `rand_core` 0.6 and 0.9 trait impls for `rng::Rng`. It implements the `rand_core` 0.10 traits only.

## 0.11.0 - 2026-06-16

- added: support for the SQSPI peripheral for nRF54.
- added: support for the nRF54 VPR coprocessor, including loading and running programs and issuing bare opcodes
- added: USB support for nRF54LM20A (via embassy-usb-synopsys-otg)
- added: `nfc-pins-as-gpio` support for nrf54
- added: support for rand-core 0.10
- bugfix: fix cracen on nRF54LM20A
- bugfix: nrf91: fix erratum 36
- bugfix: fix GRTC time driver for nRF54L/LM series
- bugfix: fix GRTC syscounter reset on init and select the last GRTC CC channel
- bugfix: nrf54: provide explicit timer Capture/Compare channel numbers
- bugfix: pwm: put pins into high-z on drop
- changed: update nrf-pac

## 0.10.0 - 2026-03-10

- feat: implement CryptoCell RNG driver (nrf52840, nrf5340, nrf9120, nrf9160)
- bugfix: avoid hang if calling `now()` before syscounter is enabled on nrf54
- bugfix: use correct pin count for the nrf54 chip family
- bugfix: nrf54lm20 uses separate register for burst config
- bugfix: enable burst for nrf54 if oversampling
- bugfix: put SCL/SDA into high state during TWIM initialization
- Update to embedded-io 0.7
- Update embassy-sync to 0.8.0
- Update embassy-embedded-hal to 0.6.0
- Update embassy-net-driver-channel to 0.4.0

## 0.9.0 - 2025-12-15

- changed: apply trimming values from FICR.TRIMCNF on nrf53/54l
- changed: do not panic on BufferedUarte overrun
- added: allow direct access to the input pin of `gpiote::InputChannel`
- bugfix: use DETECTMODE_SEC in GPIOTE in secure mode
- added: allow configuring the idle state of GPIO pins connected to PWM channels
- changed: allow configuring the PWM peripheral in the constructor of `SimplePwm`
- changed: support setting duty cycles with inverted polarity in `SimplePwm`
- added: support setting the duty cycles of all channels at once in `SimplePwm`
- changed: updated to nrf-pac with nrf52/nrf53/nrf91 register layout more similar to nrf54
- added: support for nrf54l peripherals: uart, gpiote, twim, twis, spim, spis, dppi, pwm, saadc, cracen
- added: support for changing nrf54l clock speed
- bugfix: Do not write to UICR from non-secure code on nrf53
- bugfix: Add delay to uart init anomaly fix
- changed: `BufferedUarte::read_ready` now uses the same definition for 'empty' so following read calls will not block when true is returned
- added: add `gpiote::InputChannel::wait_for_high()` and `wait_for_low()` to wait for specific signal level
- changed: `gpiote::InputChannel::wait()` now takes a mutable reference to `self` to avoid interference from concurrent calls
- changed: `gpiote::InputChannel::wait()` now ensures events are seen as soon as the function is called, even if the future is not polled
- bugfix: use correct flash size for nRF54l
- changed: add workaround for anomaly 66 on nrf52
- added: expose PPI events available on SPIS peripheral
- added: add basic GRTC time driver support for nRF54L
* added: support for nrf54l10 and nrf54l05
* added: expose uicr write functions
* added: support for nrf54lm20a
- added: support buffered rram for nrf54
- changed: removed unused generic from `Saadc::run_timer_sample`

## 0.8.0 - 2025-09-30

- changed: Remove `T: Instance` generic params in all drivers.
- changed: nrf54l: Disable glitch detection and enable DC/DC in init.
- changed: Add embassy-net-driver-channel implementation for IEEE 802.15.4
- changed: add persist() method for gpio and ppi
- added: basic RTC driver
- changed: add persist() method for gpio, gpiote, timer and ppi
- changed: impl Drop for Timer
- added: expose `regs` for timer driver
- added: timer driver CC `clear_events` method
- changed: Saadc reset in Drop impl, anomaly 241 - high power usage

## 0.7.0 - 2025-08-26

- bugfix: use correct analog input SAADC pins on nrf5340

## 0.6.0 - 2025-08-04

- changed: update to latest embassy-time-queue-utils

## 0.5.0 - 2025-07-16

- changed: update to latest embassy-usb-driver

## 0.4.1 - 2025-07-14

- changed: nrf52833: configure internal LDO
- changed: nrf5340: add more options to clock config
- bugfix: clean the SAADC's register while dropping
- changed: Remove Peripheral trait, rename PeripheralRef->Peri.
- changed: take pins before interrupts in buffered uart init
- changed: nrf5340: add wdt support
- changed: remove nrf radio BLE
- changed: add Blocking/Async Mode param.
- bugfix: fix PWM loop count
- bugfix: fixing the nrf54l drive configuration bug
- changed: add temp driver for nrf5340
- changed: add support for rand 0.9

## 0.3.1 - 2025-01-09

- bugfix: nrf twim return errors in async\_wait instead of waiting indefinitely
- bugfix: fix missing setting input as disconnected.
- changed: Modify Uarte and BufferedUarte initialization to take pins before interrupts ([#3983](https://github.com/embassy-rs/embassy/pull/3983))


## 0.3.0 - 2025-01-06

Firstly, this release switches embassy-nrf to chiptool-based `nrf-pac`
implementations and lots of improvements, but also changes to API like
peripheral and interrupt naming.

Second big change is a refactoring of time driver contract with
embassy-time-driver. From now on, the timer queue is handled by the
time-driver implementation and `generic-queue` feature is provided by
the `embassy-time-queue-utils` crate. Newly required dependencies are
following:
  - embassy-time-0.4
  - embassy-time-driver-0.2
  - embassy-time-queue-utils-0.1

Add support for following NRF chips:
  - nRF54L15 (only gpio and timer support)

Support for chip-specific features:
  - RESET operations for nrf5340
  - POWER operations (system-off and wake-on-field) for nrf52840 and nrf9160

- nfc:
  - Adds support for NFC Tag emulator driver
- pwm:
  - Fix incorrect pin assignments
  - Properly disconnect inputs when pins are set as output
- uart:
  - `try_write` support for `BufferedUarte`
  - Support for `embedded_io_async` trait
- spim:
  - Support SPIM4 peripheral on nrf5340-app
- time:
  - Generic refactor of embassy-time-driver API
  - Fix for missed executor alarms in certain occasions (issue #3672, PR #3705).
- twim:
  - Implement support for transactions
  - Remove support for consecutive Read operations due to hardware limitations

## 0.2.0 - 2024-08-05

- Support for NRF chips:
  - nrf51
  - nrf9151
- Support for new peripherals:
  - EGU
  - radio - low-level support for IEEE 802.15.4 and BLE via radio peripheral
- Peripheral changes:
  - gpio: Drop GPIO Pin generics (API break)
  - pdm: Fix gain register value derivation
  - pwm:
    - Expose `duty` method
    - Expose `pwm::PWM_CLK_HZ` and add `is_enabled` method
    - Allow specifying OutputDrive for PWM channels
    - Fix infinite loop
  - spim:
    - Reduce trace-level messages ("Copying SPIM tx buffer..")
    - Support configuring bit order for bus
    - Allow specifying OutputDrive for SPI pins
    - Add bounds checks for EasyDMA buffer size
    - Implement chunked DMA transfers
  - uart:
    - Add support for rx- or tx-only BufferedUart
    - Implement splitting Rx/Tx
    - Add support for handling RX errors
- Miscellaneous changes:
  - Add `collapse_debuginfo` to fmt.rs macros.
  - Drop `sealed` mod
  - nrf52840: Add dcdc voltage parameter to configure REG0 regulator

## 0.1.0 - 2024-01-12

- First release with support for following NRF chips:
  - nrf52805
  - nrf52810
  - nrf52811
  - nrf52820
  - nrf52832
  - nrf52833
  - nrf52840
  - nrf5340
  - nrf9160
