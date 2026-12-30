# Changelog for embassy-rp

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->

## Unreleased - ReleaseDate
- Fix `InterruptExecutor::spawner()` returning a spawner for an uninitialized executor when called while `start()` runs, for example from a higher-priority interrupt.
- UART: remove `UartTx::into_buffered`, `UartRx::into_buffered` and `Uart::into_buffered`. Use `BufferedUart::new`, `BufferedUartTx::new` or `BufferedUartRx::new` instead.
- `SpinlockRawMutex` implements `ScopedRawMutex` and `ConstInit` from `mutex-traits`, for the new embassy-sync mutex trait.
- UART: fix baud rates whose divisor fraction rounded up to 64, which does not fit in UARTFBRD and was written as 0.
- PAC types no longer implement `Debug` by default.
- Add `pac-defmt` and `pac-debug` Cargo features, which implement `defmt::Format` and `Debug` for PAC types.
- USB host: isochronous pipes transfer one packet per request, once per service interval, instead of several packets per request as fast as possible. `request_out` no longer sends a zero-length packet on them.
- USB host: a multi-packet bulk OUT transfer fails with `Disconnected` when the device is removed, instead of retrying forever.
- USB host: `bus_reset` fails the transfers in progress on pipes to addressed devices, which waited forever.
- USB host: an IN transfer fails with `BufferOverflow` when a packet doesn't fit in the buffer, instead of returning it truncated.
- USB host: a bulk IN transfer of more than one packet fails with `Stall` when the device stalls it, instead of returning the data received so far.
- USB host: a bulk transfer of more than one packet could fail with `BadResponse` when the task was slow to look at its progress.
- USB device: a control transfer stage now ends when the bus is suspended, so the suspend is not missed.
- USB device: honour `EndpointConfig::buffers >= 2` on bulk endpoints of up to 64 bytes with hardware double buffering.
- USB device: fix control transfers with a control endpoint max packet size below 64.
- USB device: isochronous IN packets are always sent with DATA0, instead of alternating DATA0 and DATA1.
- USB device: on isochronous endpoints, `read_transfer` receives one packet and `write_transfer` sends one packet per call, instead of packets of several service intervals. `write_transfer` returns `EndpointError::BufferOverflow` when `buf` is longer than `max_packet_size`, and ignores `needs_zlp`.
- All drivers now use the shared `embassy_rp::mode::{Mode, Blocking, Async}` instead of per-module copies.
- Add `embassy_rp::time::Hertz`.
- GPIO: rename `get_level` to `level` and `get_output_level` to `output_level`.
- GPIO: add `persist()` to `Flex`, `Input`, `Output` and `OutputOpenDrain`.
- GPIO: add `Flex::set_as_disconnected`, `Flex::is_input` and `Flex::is_disconnected`.
- GPIO: add `is_input_inverted` and `is_output_inverted` on `Flex` methods.
- GPIO: `Flex` now considers the inversion state of input on `wait_for_*` methods.
- GPIO: `Flex::new` leaves the pin disconnected, with the input buffer and output driver off. `set_as_input` and `set_as_output` turn the input buffer on; `set_pull` no longer does.
- GPIO: `Input`, `OutputOpenDrain` and `Flex` are now generic over the driver mode, defaulting to `Blocking`. `new` creates a blocking driver; `new_async` creates an async one and takes an interrupt binding for the pin. The `wait_for_*` methods are only available in async mode.
- GPIO: the HAL no longer defines the `IO_IRQ_BANK0`/`IO_IRQ_QSPI` handlers. Bind `gpio::InterruptHandler<PIN_x>` for each async pin with `bind_interrupts!`; the same interrupt can also be bound to your own handler.
- GPIO: `embassy_rp::init` no longer enables the GPIO interrupts. The async constructors enable them on the core they run on.
- GPIO: remove `AnyPin`.
- GPIO: GPIO wakers are only allocated for pins used in async mode.
- GPIO: dropping a `wait_for_*` future disables the pin's interrupt.
- I2C, I2C slave, SPI, UART and buffered UART: pins are disconnected when the driver is dropped.
- UART: dropping the receiver (`Uart`, `UartRx`, `BufferedUart`, `BufferedUartRx`) disables reception.
- ADC: dropping a pin `Channel` disconnects the pin instead of re-enabling its input buffer and pull-down.
- PWM: input mode enables the pin's input buffer on RP2040 too.
- SPI: `Config::frequency` is now `Hertz`.
- SPI: add `ConfigError`; constructors, `set_config` and `set_frequency` now return `Result`.
- SPI: rename `flush` to `blocking_flush`.
- I2C: rename `I2c::new_async` to `I2c::new`.
- I2C: rename `read_async`, `write_async` and `write_read_async` to `read`, `write` and `write_read`.
- I2C: `write` and `write_read` now take `&[u8]` instead of `impl IntoIterator<Item = u8>`.
- I2C: add `transaction` and `blocking_transaction`, and re-export `Operation`.
- I2C: addresses are now `impl Into<Address>` with a dedicated `Address` type instead of `impl Into<u16>`.
- I2C: `Config::frequency` is now `Hertz`.
- I2C slave: `I2cSlave` is now generic over the driver mode, with a `new_blocking` constructor and `blocking_listen`, `blocking_respond_to_read`, `blocking_respond_till_stop` and `blocking_respond_and_fill` methods.
- UART: the interrupt binding now comes after the DMA channels in `Uart::new`, `Uart::new_with_rtscts` and `UartRx::new`, and after the pins in the `BufferedUartTx`/`BufferedUartRx` constructors.
- UART: rename `new_with_rtscts_blocking` to `new_blocking_with_rtscts`.
- UART: `split_ref` now returns owned halves borrowed for the duration instead of `&mut`.
- UART: remove the `nb`-based `embedded-hal` 0.2 and `embedded-hal-nb` `serial` impls.
- UART: add inherent `read`, `fill_buf`, `consume`, `read_ready`, `write` and `flush` methods to `BufferedUart`, and the matching ones to `BufferedUartRx`/`BufferedUartTx`.
- UART: fix TX-Only `BufferedUartTx` locking the core in the UART interrupt (also uniformity for RX-Only `BufferedUartRx`)
- PIO UART: add inherent `write` and `flush` methods to `PioUartTx`, and `read` to `PioUartRx`.
- UART: `BufferedUart`/`BufferedUartTx` `flush` and `blocking_flush` wait until the last byte has been transmitted, not just until the TX buffer is empty.
- PIO UART: `flush` waits until the last byte has been transmitted.
- Flash: remove the instance generic; `Flash<'d, T, M, FLASH_SIZE>` is now `Flash<'d, M, FLASH_SIZE>`.
- TRNG: remove the instance generic and add a `Mode` generic with a `new_blocking` constructor.
- Watchdog: add a lifetime parameter, and rename `get_scratch` to `scratch`.
- Watchdog: fix `PSM.WDSEL` on RP235x, which used RP2040 bit positions; a watchdog reset now also resets the OTP block, as the bootrom's `reboot()` does.
- PIO programs: the interrupt binding and DMA channel now come after the pins in `PioI2sIn::new`, `PioWs2812::new`, `PioWs2812::with_color_order`, `PioStepper::new` and `PioStepDir::new`.
- TRNG: retry failed health checks instead of hanging or panicking, panic only after 1000 consecutive failures.
- TRNG: wait for the soft reset to complete before applying the configuration.
- TRNG: stop the block and disable the interrupt when `fill_bytes` is dropped.
- TRNG: `Config::default()` now uses `sample_count: 200` (was 25).
- TRNG: register the `embassy-crypto` random number driver behind the `embassy-crypto-rng` feature.
- `Trng` and `RoscRng` implement the `rand_core` 0.10 traits instead of the 0.6 and 0.9 ones.
- USB: support device-initiated remote wakeup on RP2040 and RP235x
- USB device: clearing an endpoint halt now resets the data toggle to DATA0.
- USB device: stalling an endpoint with a transfer in flight no longer lets that transfer complete, and the queued packet is no longer delivered once the halt is cleared.
- USB device: a suspend latched before a bus reset no longer produces a spurious Suspend event that wedges enumeration.
- USB device: `Driver::new` now resets the controller instead of zeroing its registers, so RP235x keeps the `LINESTATE_TUNING` controller fixes, among them the hardware fix for RP2040-E15, enabled.
- USB device: writes on an isochronous IN endpoint now return once the host has collected the last packet, so a packet written after it goes out in the next frame instead of a frame later.
- Fix i2c_slave respond_to_read for buffers larger than one chunk
- Add `uid`, returns device's unique ID as bytes or hexadecimal, using either OTP chip ID on RP235x or SPI flash chip's unique ID on RP2040.
- Update `fixed` dependency
- DMA: clear channel `EN` bit before `chan_abort` on RP2350, per errata RP2350-E5 (see pico-sdk `dma_channel_abort` docs). Prevents the aborted channel from re-triggering.
- PIO: add `Config::set_input_sync_bypass` to declare input synchronizer bypass pins; the bypass is applied inside `StateMachine::set_config` once `GPIOBASE` is established, fixing bypass for pins >= 32 on RP2350B.
- breaking: Remove `<T: Instance>` from `Spi`, `I2c` and `I2cSlave` ([#4900](https://github.com/embassy-rs/embassy/pull/4900))
- Add set_baudrate() to BufferedUartTx.
- USB host: debounce root-port connections and fail pending interrupt transfers on disconnect
- I2C: reject zero-length operations instead of hanging or leaving the bus locked.
- I2C: add `Config::timeout` (default 1 s) and return `Error::Timeout` on timeout.
- I2C: transfers started immediately after cancel now wait for bus to be released.
- I2C: a blocking operation that times out aborts the transfer and releases the bus.
- I2C: Ensure NACK during `blocking_write` is reported correctly.
- PIO: Fix PIO programs driving pins above 31 on RP235xB, call `StateMachine::set_config` before `set_pin_dirs` and `set_pins`. These now panic when given a pin outside the PIO's GPIOBASE window, rather than failing silently.
- UART: add `read_ready` to `Uart` and `UartRx`, reporting whether the RX FIFO holds data.
- Removed the `fixed` dependency. Clock dividers are now plain integers holding the fixed-point bits:
  - PWM: `pwm::Config::divider` is renamed to `divider_x16`, a `u16` with 8 integer and 4 fractional bits (the divider multiplied by 16).
  - PIO: `pio::Config::clock_divider`, `StateMachine::set_clock_divider`, `calculate_pio_clock_divider` and `calculate_pio_clock_divider_value` are renamed to `clock_divider_x256`, `set_clock_divider_x256`, `calculate_pio_clock_divider_x256` and `calculate_pio_clock_divider_value_x256`, and use a `u32` with 16 integer and 8 fractional bits (the divider multiplied by 256).
- PIO: Bypass the input synchroniser on MISO when driving a WizNet W6300 IC.
- RP235x: enable the RCP and initialize its salt at startup if the bootrom didn't. Fixes flash and multicore if a debugger starts the program directly after a reset.
- RP235x: with the `run-from-ram` feature, the flash driver restores XIP with the bootrom's `flash_enter_cmd_xip` instead of the XIP setup function in boot RAM.
- RTC: `DateTime` is replaced by `RawDateTime`, which has public fields that hold the RTC register values with no validation. The day of week is a `u8`, 0 is Sunday. `DayOfWeek` and `DateTimeError` are removed.
- RTC: `Rtc::now` is renamed to `read_raw` and `Rtc::set_datetime` to `set_raw`. They work with `RawDateTime` and do not return a `Result`. `RtcError` is removed.
- RTC: `DateTimeFilter::day_of_week` is a `u8`, 0 is Sunday.
- RTC: remove `Rtc::save` and `Rtc::restore`. Use `read_raw` and `set_raw`.
- RTC: add the `jiff` feature, with `Rtc::read` and `Rtc::set` taking and returning `jiff::civil::DateTime`.
- AON timer: remove `set_datetime`, `now_as_datetime` and `set_alarm_at_datetime`, the `DateTime`, `DayOfWeek` and `DateTimeError` re-exports, and `Error::DateTime`.
- Remove the `chrono` feature.
- USB host: implement `UsbHostAllocator::device_removed` to fail pending transfers of removed devices.
- RP235x: add `dcp-intrinsics` feature, which implements the `f64` compiler intrinsics with the double-precision coprocessor (DCP). The DCP is now enabled on both cores at startup.
- UART: add `RingBufferedUartRx`, a continuous DMA RX driver using two chained DMA channels (a data channel plus a control channel that reloads it from a segment pointer table). No per-byte interrupt and no CPU involvement between buffers.
- UART: add `RingBufferedUartTx`, a DMA TX driver that sends from a circular pool one contiguous run at a time, restarting the channel from its completion interrupt. No per-byte interrupt. Bind the channel to `dma_ring_tx::TxInterruptHandler`.
- UART: add `RingBufferedUart`, a `RingBufferedUartRx` and `RingBufferedUartTx` on one UART, with `split` and `split_ref`.

## 0.10.0 - 2026-03-10
- Add AON Timer driver for RP2350 with configurable clock sources and alarm wake modes
- Add output enable inversion API (gpio, pio)
- Add PIO clock generator
- Change PioBatch interface
- Add custom multicore-ready executors
- breaking: Change watchdog interface — `feed` now takes a duration argument, added `stop`
- Add DMA `Channel` driver struct
- breaking: DMA renames — `read_repeated`→`read_discard`, `write_repeated`→`write_zeros`, `dma_push_repeated`→`dma_push_zeros`, `dma_pull_repeated`→`dma_pull_discard`
- DMA: add byte swap option
- DMA: made `Channel::regs` private
- DMA: disallow construction of `Transfer` outside dma.rs
- Fix race in DMA IRQ handler
- Add PIO StateMachine `rx_fifo_ptr`, `tx_fifo_ptr`, `rx_treq`, `tx_treq` functions
- Add I2S start/stop functions
- Fix onewire bug with multiple family codes
- Fix PIO freeze regression
- Increase VCO max frequency to 1600 MHz
- Allow sourcing gpout clock from LPOSC
- Complete missing Gpin/GpoutPin impls for RP235x
- Improve PIO clock divider math
- Fix chrono compilation
- Update embassy-sync to 0.8.0
- Update embassy-embedded-hal to 0.6.0
- Add PIO NEC ir tx and rx
- Add I2C async bus lockup detection and recovery

## 0.9.0 - 2025-11-27

- Add documentation for pio `get_x` about autopush.
- Fix several minor typos in documentation
- Add PIO SPI
- Add PIO I2S input
- Add PIO onewire parasite power strong pullup
- add `wait_for_alarm` and `alarm_scheduled` methods to rtc module ([#4216](https://github.com/embassy-rs/embassy/pull/4216))
- rp235x: use msplim for stack guard instead of MPU
- Add reset_to_usb_boot for rp235x ([#4705](https://github.com/embassy-rs/embassy/pull/4705))
- Add fix #4822 in PIO onewire. Change to disable the state machine before setting y register ([#4824](https://github.com/embassy-rs/embassy/pull/4824))
- Add PIO::Ws2812 color order support
- Fix configuration of embassy_rp adc div register ([#4815](https://github.com/embassy-rs/embassy/pull/4815))
- Add TX-only, no SCK SPI support
- Remove atomic-polyfill with critical-section instead ([#4948](https://github.com/embassy-rs/embassy/pull/4948))

## 0.8.0 - 2025-08-26

## 0.7.1 - 2025-08-26

- add `i2c` internal pullup options ([#4564](https://github.com/embassy-rs/embassy/pull/4564))

## 0.7.0 - 2025-08-04

- changed: update to latest embassy-time-queue-utils

## 0.6.0 - 2025-07-16

- update to latest embassy-usb-driver

## 0.5.0 - 2025-07-15

- Fix wrong `funcsel` on RP2350 gpout/gpin ([#3975](https://github.com/embassy-rs/embassy/pull/3975))
- Fix potential race condition in `ADC::wait_for_ready` ([#4012](https://github.com/embassy-rs/embassy/pull/4012))
- `flash`: rename `BOOTROM_BASE` to `BOOTRAM_BASE` ([#4014](https://github.com/embassy-rs/embassy/pull/4014))
- Remove `Peripheral` trait & rename `PeripheralRef` to `Peri` ([#3999](https://github.com/embassy-rs/embassy/pull/3999))
- Fix watchdog count on RP235x ([#4021](https://github.com/embassy-rs/embassy/pull/4021))
- I2C: ensure that wakers are registered before checking status of `wait_on` helpers ([#4043](https://github.com/embassy-rs/embassy/pull/4043))
- Modify `Uarte` and `BufferedUarte` initialization to take pins before interrupts ([#3983](https://github.com/embassy-rs/embassy/pull/3983))
- `uart`: increase RX FIFO watermark from 1/8 to 7/8 ([#4055](https://github.com/embassy-rs/embassy/pull/4055))
- Add `spinlock_mutex` ([#4017](https://github.com/embassy-rs/embassy/pull/4017))
- Enable input mode for PWM pins on RP235x and disable it on drop ([#4093](https://github.com/embassy-rs/embassy/pull/4093))
- Add `impl rand_core::CryptoRng for Trng` ([#4096](https://github.com/embassy-rs/embassy/pull/4096))
- `pwm`: enable pull-down resistors for pins in `Drop` implementation ([#4115](https://github.com/embassy-rs/embassy/pull/4115))
- Rewrite PIO onewire implementation ([#4128](https://github.com/embassy-rs/embassy/pull/4128))
- Implement RP2040 overclocking ([#4150](https://github.com/embassy-rs/embassy/pull/4150))
- Implement RP235x overclocking ([#4187](https://github.com/embassy-rs/embassy/pull/4187))
- `trng`: improve error handling ([#4139](https://github.com/embassy-rs/embassy/pull/4139))
- Remove `<T: Instance>` from `Uart` and `BufferedUart` ([#4155](https://github.com/embassy-rs/embassy/pull/4155))
- Make bit-depth of I2S PIO program configurable ([#4193](https://github.com/embassy-rs/embassy/pull/4193))
- Add the possibility to document `bind_interrupts` `struct`s ([#4206](https://github.com/embassy-rs/embassy/pull/4206))
- Add missing `Debug` and `defmt::Format` `derive`s for ADC & `AnyPin` ([#4205](https://github.com/embassy-rs/embassy/pull/4205))
- Add `rand-core` v0.9 support ([#4217](https://github.com/embassy-rs/embassy/pull/4217))
- Update `embassy-sync` to v0.7.0 ([#4234](https://github.com/embassy-rs/embassy/pull/4234))
- Add compatibility with ws2812 leds that have 4 addressable lights ([#4236](https://github.com/embassy-rs/embassy/pull/4236))
- Implement input/output inversion ([#4237](https://github.com/embassy-rs/embassy/pull/4237))
- Add `multicore::current_core` API ([#4362](https://github.com/embassy-rs/embassy/pull/4362))

## 0.4.0 - 2025-03-09

- Add PIO functions. ([#3857](https://github.com/embassy-rs/embassy/pull/3857))
  The functions added in this change are `get_addr` `get_tx_threshold`, `set_tx_threshold`, `get_rx_threshold`, `set_rx_threshold`, `set_thresholds`.
- Expose the watchdog reset reason. ([#3877](https://github.com/embassy-rs/embassy/pull/3877))
- Update pio-rs, reexport, move instr methods to SM. ([#3865](https://github.com/embassy-rs/embassy/pull/3865))
- rp235x: add ImageDef features. ([#3890](https://github.com/embassy-rs/embassy/pull/3890))
- doc: Fix "the the" ([#3903](https://github.com/embassy-rs/embassy/pull/3903))
- pio: Add access to DMA engine byte swapping ([#3935](https://github.com/embassy-rs/embassy/pull/3935))
- Modify BufferedUart initialization to take pins before interrupts ([#3983](https://github.com/embassy-rs/embassy/pull/3983))

## 0.3.1 - 2025-02-06

Small release fixing a few gnarly bugs, upgrading is strongly recommended.

- Fix a race condition in the time driver that could cause missed interrupts. ([#3758](https://github.com/embassy-rs/embassy/issues/3758), [#3763](https://github.com/embassy-rs/embassy/pull/3763))
- rp235x: Make atomics work across cores. ([#3851](https://github.com/embassy-rs/embassy/pull/3851))
- rp235x: add workaround "SIO spinlock stuck after reset" bug, same as RP2040 ([#3851](https://github.com/embassy-rs/embassy/pull/3851))
- rp235x: Ensure core1 is reset if core0 resets. ([#3851](https://github.com/embassy-rs/embassy/pull/3851))
- rp235xb: correct ADC channel numbers. ([#3823](https://github.com/embassy-rs/embassy/pull/3823))
- rp235x: enable watchdog tick generator. ([#3777](https://github.com/embassy-rs/embassy/pull/3777))
- Relax I2C address validity check to allow using 7-bit addresses that would be reserved for 10-bit addresses. ([#3809](https://github.com/embassy-rs/embassy/issues/3809), [#3810](https://github.com/embassy-rs/embassy/pull/3810))

## 0.3.0 - 2025-01-05

- Updated `embassy-time` to v0.4
- Initial rp235x support
- Setup timer0 tick when initializing clocks
- Allow separate control of duty cycle for each channel in a pwm slice by splitting the Pwm driver.
- Implement `embedded_io::Write` for Uart<'d, T: Instance, Blocking> and UartTx<'d, T: Instance, Blocking>
- Add `set_pullup()` to OutputOpenDrain.

## 0.2.0 - 2024-08-05

- Add read_to_break_with_count
- add option to provide your own boot2
- Add multichannel ADC
- Add collapse_debuginfo to fmt.rs macros.
- Use raw slices .len() method instead of unsafe hacks.
- Add missing word "pin" in rp pwm documentation
- Add Clone and Copy to Error types
- fix spinlocks staying locked after reset.
- wait until read matches for PSM accesses.
- Remove generics
- fix drop implementation of BufferedUartRx and BufferedUartTx
- implement `embedded_storage_async::nor_flash::MultiwriteNorFlash`
- rp usb: wake ep-wakers after stalling
- rp usb: add stall implementation
- Add parameter for enabling pull-up and pull-down in RP PWM input mode
- rp: remove mod sealed.
- rename pins data type and the macro
- rename pwm channels to pwm slices, including in documentation
- rename the Channel trait to Slice and the PwmPin to PwmChannel
- i2c: Fix race condition that appears on fast repeated transfers.
- Add a basic "read to break" function
