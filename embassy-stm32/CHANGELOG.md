# Changelog for embassy-stm32

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

D-cache:
- feat: stm32: new `dcache` feature. On chips whose core has a D-cache (F7, H7, H7RS, N6), while it is on, the drivers clean and invalidate the cache lines of the buffers their DMA reads and writes: the generic DMA transfers (also those of JPEG) and ring buffers, SDMMC, DMA2D, DCMIPP, LTDC, CRYP, UCPD, triggered SPI, the NPU and Ethernet (the packet buffers, and the descriptors, padded to 32 bytes; `DMACCR.DSL` skips the padding on ETH v2). A buffer a DMA writes should start and end at a 32-byte cache line. Without the feature, such buffers have to be in memory that isn't cached.
- breaking: stm32/eth: with the `dcache` feature, RX buffers must be 32-byte aligned (a pool with `ALIGN = 32`): the driver panics otherwise.

DCMIPP:
- breaking: stm32/dcmipp: `capture()` takes the frame buffer as `&mut [u8]` instead of a raw pointer.
- fix: stm32/dcmipp: `capture()` doesn't write past the buffer. Pipe0 sets its dump limit to the buffer's length and gives the new `Error::BufferTooSmall` for a frame that didn't fit; Pipe1 and Pipe2 give it without starting when crop or downsize sets a frame height whose pitch times lines exceeds the buffer. All pipes assert the documented 16-byte alignment.
- fix: stm32/dcmipp: a `capture()` whose future is dropped stops the pipe. Before, it went on writing the buffer after the caller got it back.

Executor:
- fix: stm32/executor: `InterruptExecutor::spawner()` no longer returns a spawner for an uninitialized executor when called while `start()` runs, for example from a higher-priority interrupt.

JPEG:
- fix: stm32/jpeg: `encode()` no longer loses the last words of the picture: it read how much the DMA had transferred while that was still running.

OPAMP:
- fix: stm32/opamp (L4, L5, U0, U3, U5): `buffer_ext` and `pga_ext` set `OPAMODE` to follower and PGA mode. Before, the opamp stayed in standalone mode with its inverting input unconnected.

H5:
- feat: stm32/usb (H5E/F): support the OTG_HS embedded high-speed PHY. Its reference clock (`mux.otghssel`) must be 16, 19.2, 20, 24, 26 or 32 MHz.
- feat: stm32/flash (H5E/F): support the EDATA area (16 sectors per bank) and the ECC-checked reads of EDATA and OTP.
- feat: stm32/octospi (H5E/F): the OCTOSPI1 and OCTOSPI2 pins are routed through OCTOSPIM v2, which stays in direct mode.
- feat: stm32/dma2d: support the STM32H5E/F DMA2D (`dma2d_v3`). Its interrupts are enabled in `DMA2D_IER`, `fill` converts the color to the ARGB8888 `DMA2D_OCOLR` format, and the background accepts YCbCr.
- feat: stm32/jpeg: enable the JPEG codec on STM32H5E/F. Its GPDMA transfers use 8-beat bursts on all GPDMA chips, as ST Cube does: with single beats the H5F5 codec stalled after a few hundred bytes.
- feat: stm32/adc: ADC3 of STM32H5E/F has `Temperature`, `VrefInt` and `Vbat` internal channels.

LTDC / DMA2D:
- fix: stm32/ltdc: `set_buffer` no longer panics (`unreachable!`) after `wait_line`. The line interrupt is now one-shot and `set_buffer` ignores the line flag.
- fix: stm32/dma2d: `PixelFormat::Rgb888` is 3 bytes (6 nibbles) per pixel, so `Buffer2D::region` points at the right pixel.
- fix: stm32/dma2d: a transfer whose future is dropped before it is done is aborted. Before, the DMA2D went on reading and writing the buffers after the caller got them back.

NPU:
- feat: stm32/npu: run a network compiled to streaming-engine epochs (without `--enable-epoch-controller`). `EpochBlock::streaming` carries the generated pre-op, post-op, and the output-engine wait mask. `Npu::run_streaming_epoch` arms that mask, runs the pre-op, and sleeps until those engines complete. `Npu::run_network` dispatches streaming-engine blocks the same way. The driver still does not program the NPU units; that sequence stays in the generated pre-op.
- change: stm32/npu: `EpochBlock` has a `streng_mask` field. `hw`, `hw_with`, and `sw` set it to 0. A struct literal must include it.

Low-power:
- change: stm32/low-power: `StopMode` is replaced by `rcc::PowerMode`, which has only the modes the chip has, ordered from shallowest to deepest and named as in the reference manual: `Sleep`, then `Stop0`..`Stop2`, `StopMr`/`StopLp` or `Stop`. `PowerMode::DEEPEST` is the deepest one. `low_power::StopMode` is removed.
- change: stm32/low-power: `WakeGuard::new(mode)` keeps the chip from sleeping deeper than `mode`. It always takes `mode`, also without the `low-power` feature. `WakeGuard::new(StopMode::Stop1)` becomes `WakeGuard::new(PowerMode::Sleep)`.
- change: stm32/low-power: `rcc::get_stop_mode` is replaced by `rcc::allowed_power_mode`, which returns `PowerMode::Sleep` instead of `None` when no Stop mode is allowed.
- change: stm32/low-power: Stop 3 (U3, U5, WBA2) is never entered.
- feat: stm32/low-power (L4, L5, U0, U3, U5, WB, WL, WBA): enabled peripherals that keep working in Stop 2 (for example LPUART1, LPTIM1, I2C3 and the comparators) no longer keep the chip out of Stop 2.
- change: stm32/low-power: DMA transfers and driver operations keep the chip in Sleep. Only USART reception with wake-up from Stop, I2C `listen_low_power` and HSEM/IPCC waits let it enter Stop, as deep as the peripheral keeps working with its kernel clock.
- fix: stm32/rng: async `fill_bytes` keeps the chip in Sleep while it waits. The RNG kernel clock (HSI48 or a PLL) is off in Stop, so a wait in Stop ended with a clock error.
- fix: stm32/dma2d: a transfer keeps the chip in Sleep, like a DMA transfer. Entering Stop during transfers made a 64 KiB fill on STM32H5F5 take 0.8 ms instead of 0.1 ms.
- fix: stm32/ltdc: an enabled LTDC keeps the chip in Sleep. In Stop the pixel clock stopped and the display froze.
- fix: stm32/aes, stm32/hash, stm32/saes, stm32/cryp: the drivers now disable their RCC clock on `Drop`, releasing the low-power Stop blocker. Previously a constructed driver (and, for `aes`, `hash`, `saes` and `cryp`, even one that had been dropped) kept `REFCOUNT_STOP2` elevated for the rest of the program, so the chip stayed in Stop1 instead of Stop2. `suspend` now gates the clock, and `resume` re-enables it without resetting the peripheral.
- fix: stm32/aes, stm32/hash, stm32/saes, stm32/cryp: a live driver no longer holds a Stop blocker; each operation's context holds a `WakeGuard` while work is in flight. PKA already resumes per operation.
- change: stm32/low-power: DMA transfers and driver operations keep the chip in Sleep. Only USART reception with wake-up from Stop, I2C `listen_low_power` and HSEM/IPCC waits let it enter Stop, as deep as the peripheral keeps working with its kernel clock.
- fix: stm32/aes, stm32/hash, stm32/saes, stm32/cryp: the drivers now disable their RCC clock on `Drop`, releasing the low-power Stop blocker. Previously a constructed driver (and, for `aes`, `hash`, `saes` and `cryp`, even one that had been dropped) kept `REFCOUNT_STOP2` elevated for the rest of the program, so the chip stayed in Stop1 instead of Stop2.
- fix: stm32/aes, stm32/hash, stm32/saes, stm32/cryp: neither a live driver nor an unfinished operation keeps the chip out of Stop 2. The peripheral is disabled between calls, and async calls keep the chip in Sleep while they wait.
- feat: stm32/low-power (WBA): add `Config::hsi_keron` to keep HSI running in Stop, and let the LPTIM time driver use HSI when it is set.
- fix: stm32/usb: the USB device driver keeps the chip in Sleep while the device is enabled, and the OTG host driver keeps it in Sleep while it exists. Before, the chip entered Stop and USB stopped working.
- fix: stm32/i2c: `listen_low_power` now requires a kernel clock that survives Stop, so it fails early instead of arming a wake source that cannot fire.
- fix: stm32/rng: the `embassy-crypto-rng` shared driver enables the RNG clock without a Stop blocker, so an idle RNG no longer holds `REFCOUNT_STOP2` for the life of the program. The RNG stays clocked between draws; when Stop is actually entered it is marked invalid and reinitialized on the next draw. This also lets the STM32WBA BLE stack, whose link layer draws random numbers through `embassy_crypto::rng_fill_bytes`, enter Stop2 while idle.
- change: stm32/low-power: `Config::min_stop_pause` defaults to `Duration::from_micros(0)` instead of 250 ms, so the executor enters Stop whenever the next alarm allows it, whatever the pause length. Raise it to bias towards lower power, and hold a `WakeGuard` around a region whose timing must be precise instead of tuning this value.
- fix: stm32/low-power (TIM+RTC time driver): a pause shorter than one RTC subsecond tick is no longer spent in Stop, and a Stop that comes back without advancing the clock is not retried. Neither can be measured from the RTC calendar, and one such Stop was accounted as ~100 ms: a 100 ms sleep took 199 ms on STM32G4 and failed the `timer` HIL test.

PAC:
- change: stm32: the `defmt` feature no longer enables `defmt` in `stm32-metapac`. PAC types, including the ones re-exported by the HAL (e.g. `rcc::AHBPrescaler`), no longer implement `defmt::Format` by default.
- change: stm32: PAC types no longer implement `Debug` by default.
- feat: stm32: add the `pac-defmt` and `pac-debug` features, which implement `defmt::Format` and `Debug` for PAC types.
- fix: stm32: the `memory-x` feature builds for the STM32N6, which has no flash.

Atomic:
- fix: stm32/atomic: make `AtomicClear::clear` atomic on targets without 8-bit atomic RMW (thumbv6m)
- fix: stm32/atomic: `Reg::set_bits`/`clear_bits` (used by the HSEM, IPCC, I2C and SDMMC drivers) no longer use core atomics for the read-modify-write. `LDREX`/`STREX` on peripheral registers is UNPREDICTABLE on Armv7-M, and when the write re-arms an interrupt whose handler runs between the `LDREX` and the `STREX` the retry loop never terminates. The update is now done in a critical section.

HSEM:
- fix: stm32/hsem: `blocking_listen` and `listen` no longer drop a notification that was sent before the call. The notification is consumed after it has been observed instead of being cleared before waiting for it, which deadlocked `init_secondary` when the other core had already completed `init_primary` (e.g. when starting or restarting the secondary core under a debugger).
- fix: stm32/hsem: `HardwareSemaphoreInterruptHandler` now consumes the notification flags with `HSEM_CnICR` and latches them in software before waking. The latched masked status keeps the interrupt line asserted until the flags are cleared, so masking `HSEM_CnIER` (the old behavior) did not deassert it: arming the interrupt with a notification pending re-entered the handler forever, starving the tasks supposed to consume the notification. The software latch also delivers a notification whose wake happens before the listener registers its waker.
- feat: stm32/hsem: add `HardwareSemaphoreChannel::is_notified` and `HardwareSemaphoreChannel::clear_notification`, which check and clear the notification without consuming it.
- fix: stm32: `init_primary` discards a stale HSEM notification from a previous run of the core before initializing the hardware, and `init_secondary`/`try_init_secondary` treat the notification as a level rather than an event. The secondary core can now be started (or restarted under a debugger) in any order relative to the primary core without deadlocking or consuming a stale notification.
- change: stm32: `try_init_secondary` no longer blocks when the other core is not done with its init (matching its documentation).

SUBGHZ:
- feat: stm32/subghz: add a driver for the on-chip sub-GHz radio of STM32WL and STM32WLE5 (`SubghzSpi`, `SubghzControl`). It covers the dedicated `SUBGHZSPI`, radio reset, `RFBUSY` waiting and the `SUBGHZ_RADIO` interrupt. The driver does not wrap the radio's command set: the caller sends the commands.
- feat: stm32/subghz: `SubghzControl::wait_on_busy_timeout` bounds the `RFBUSY` wait, `SubghzControl::wakeup` wakes the radio from sleep, and `SubghzControl::set_wakeup_sources` lets a radio interrupt or `RFBUSY` wake the CPU from Standby.
- change: stm32/subghz: `SubghzControl::wait_on_busy` sleeps on the `RFBUSY` falling edge (EXTI line 45, through the `SUBGHZ_RADIO` vector) instead of polling, once a wait outlasts a short spin. The executor can idle during calibration and wake from sleep.
- fix: stm32/subghz: an async `SubghzSpi` transaction that is cancelled releases `NSS` instead of leaving the radio selected.

UCPD:
- fix: stm32/ucpd: update the interrupt enable register atomically. The CC part, the PD part and the interrupt handler could overwrite each other's enable bits, leaving a waiting future without its interrupt.
- fix: stm32/ucpd: give `CcPhy::wait_for_vstate_change`, `PdPhy` receptions and `PdPhy` transmissions their own wakers. They shared one, so with `CcPhy` and `PdPhy` in different tasks one task's wake could be lost.
- fix: stm32/ucpd: `CcPhy::wait_for_vstate_change` no longer misses CC changes. It compared against a state read when it was called, so a change just before or at the start of the call was ignored, and so was a change that reverted before the task ran. It now uses the latched TYPECEVT flags, and returns immediately if a change happened since the previous call.
- change: stm32/ucpd: `CcPhy::wait_for_vstate_change` takes `&mut self`. Two concurrent waits disabled each other's interrupt when the first one finished.
- change: stm32/ucpd: `CcPhy::vstate` marks the state as seen, so `CcPhy::wait_for_vstate_change` reports changes since the last `vstate()` call instead of since its own last return ([#6394](https://github.com/embassy-rs/embassy/issues/6394)).
- fix: stm32/ucpd: when `CcPhy` and `PdPhy` were dropped at the same time from different priority levels, the peripheral could be left enabled.
- fix: stm32/ucpd: update the control register (CR) without lost updates or repeated commands. `CcPhy` and `PdPhy` could overwrite each other's settings, and any CR update could write back a `TXSEND` or `TXHRST` the hardware had just cleared, sending a message or Hard Reset twice.
- feat: stm32/ucpd: add `Ucpd::split_idle_pd_phy`, which keeps the `CcPhy` and an `IdlePdPhy` for the whole lifetime of the driver. `IdlePdPhy::activate` enables PD on a CC line and returns an `ActivePdPhy` guard that disables it again when dropped, so PD can be turned on and off on every attach and detach without recreating `Ucpd` or touching the CC terminations.
- fix: stm32/ucpd: enable SOP'_Debug and SOP''_Debug reception on the right `RXORDSETEN` bits. `sop_prime_debug` enabled Cable Reset detection and `sop_double_prime_debug` enabled SOP'_Debug.
- fix: stm32/ucpd: receive PD messages in the background ([#7527](https://github.com/embassy-rs/embassy/issues/7527)). The RX DMA only ran while `PdPhy::receive` was pending, so a message arriving between two calls was lost, and its first byte left a DMA request pending that put a stale byte in front of the next received message. The interrupt now restarts the DMA after every message, alternating between two buffers; one message can wait for `receive`.
- change: stm32/ucpd: `Ucpd::split_pd_phy` and `IdlePdPhy::activate` take the receive buffers, `&mut RxBuffers`.
- fix: stm32/ucpd: `PdPhy::transmit_with_sop` and `PdPhy::transmit_hardreset` return `TxError::HardReset` without transmitting if a Hard Reset was received that hasn't been reported yet. They started the transmission first, so a message was cut short when its DMA was stopped, or a Hard Reset was sent back.
- fix: stm32/ucpd: a transmission after a cancelled `PdPhy::transmit` no longer loses its first byte. The cancelled message ran out of data, which left the TX DMA request for its next byte pending, so the next transmission's DMA wrote its first byte before the message started. Every following message was sent corrupted.
- fix: stm32/ucpd: `PdPhy::transmit` no longer hangs after a cancelled `PdPhy::transmit_hardreset`. The Hard Reset is still sent, and while it is, the UCPD ignores a transmission request without reporting it. `transmit` now waits for the Hard Reset first.
- fix: stm32/ucpd: `PdPhy::transmit` no longer hangs after a Hard Reset aborted a message. The abort left TXMSGABT set, and while it is, the UCPD ignores TXSEND.
- fix: stm32/ucpd: a received frame longer than the receive buffer no longer costs the next message. It left a byte in RXDR, which the DMA put in front of the next message, so that one was dropped as `RxError::Overrun` too.
- change: stm32/ucpd: `PdPhy::transmit_with_sop` returns the new `TxError::InvalidLength` for a message shorter than 2 or longer than 264 bytes. A 0-byte message panicked in the DMA, a 1-byte message always ran out of data, and a length above 1023 was silently truncated by TX_PAYSZR (breaking change).

DTS:
- change: stm32/dts n6: the driver is no longer available on N6, whose DTS is a different peripheral (breaking change).

VREFBUF:
- feat: stm32/vrefbuf: enable the driver on STM32U0.

USB:
- fix: stm32/usb n6: write all of `USBPHYC_CR` (`RETENABLEN1`, `CMN`, `FSEL`, `OTGDISABLE0`) instead of only `FSEL`. The value read back could be 0, which left the PHY in retention mode: it did not clock the OTG core, so the core soft reset never finished and host mode never took effect.
- fix: stm32/usb g5: set usb33sv when using the USB peripheral.
- change: stm32/usb otg: a `Driver` with a high-speed PHY (`new_hs`, `new_hs_dedicated_pins`, `new_hs_ulpi`) makes a high-speed device. It needs the `high-speed` feature of embassy-usb; without it `embassy_usb::Builder::new` panics.
- fix: stm32/usb-host: all host channels of the OTG peripheral can be used: 8, 12 or 16 depending on the chip. Before, at most as many pipes as device endpoints could be open at once.
- fix: stm32/usb g0b0: enable the USB supply (`PWR_CR2.USV`); USB did not work without it.
- fix: stm32/usb wba2: use the USB register and packet memory layout of this chip (32-bit buffer descriptors).
- fix: stm32/usb-host: pipes now return `Disconnected` when their device is removed from a hub, including pending transfers.
- change: stm32/usb: on isochronous endpoints, `read_transfer` receives one packet and `write_transfer` sends one packet per call, instead of packets of several service intervals. `write_transfer` returns `EndpointError::BufferOverflow` when `buf` is longer than `max_packet_size`, and ignores `needs_zlp`. Applies to the USB and OTG peripherals.
- feat: stm32/usb: re-export `Endpoint`, `In` and `Out` for the OTG peripheral, so endpoint types can be named.
- fix: stm32/usb: `UsbDevice::disable` now drops the D+ pull-up of the non-OTG USB peripheral so the host sees the device disconnect.
- fix: stm32/usb: fix corrupted/repeated packets on in/out isochronous endpoints when the device is slow.
- fix: stm32/usb: isochronous IN with one buffer sends each write at the host's next poll, as embassy-usb-driver documents; with two or more buffers, writes queue as in [#7722](https://github.com/embassy-rs/embassy/pull/7722)
- change: stm32/usb: a control transfer stage now ends when the bus is suspended, or VBUS is removed (`exti`), so the event is not missed. The control pipe is part of `Bus`.
- feat: stm32/usb: add optional VBUS detection for the non-OTG USB peripheral. `Driver::new_with_vbus` takes an `ExtiInput`; when VBUS goes low `Bus::poll` reports `Event::PowerRemoved`, disables the endpoints so pending transfers return `EndpointError::Disabled`, and drops the D+ pull-up where the peripheral exposes it. `Event::PowerDetected` is reported when VBUS returns.
- fix: stm32/usb: bus suspend is no longer lost on the non-OTG USB peripheral (seen on L432 and G431). The interrupt handler set `LP_MODE` in the same write as `FSUSP`, which raises a wake-up at once, so `Bus::poll` reported `Event::Resume` and never `Event::Suspend`. `LP_MODE` is now set in a second step, once the suspend state is effective.

RCC:
- fix: stm32/rcc g5: timer kernel clocks are HCLK, prevents timer driver panicking on startup.
- feat: stm32/rcc g5: add `Config::hsi48` to start the HSI48 (not g53x, g54x, which do not have it).
- fix: stm32/rcc g53x, g54x: init does not attempt to configure a PLL2 that these variants do not have.
- fix: stm32/rcc g0: enable the flash prefetch after setting the latency; with 2 wait states at 64 MHz and prefetch off code ran 8-16% slower.
- fix: stm32/rcc g0: keep the flash prefetch off on G0B0/G0B1/G0C1 while the flash runs dual-bank (ES0547 2.2.8, ES0548/ES0549 2.2.10, prefetch fails on branches across the banks); `rcc::Config::flash_prefetch = FlashPrefetch::IfCodeInOneBank` turns it on for an application whose code stays in one bank.
- feat: stm32/rcc u5: backup SRAM; `BackupMemory::new` enables its clock
- feat: stm32/rcc: add `rcc::reset_flags()` to read what caused the last reset.
- change: stm32/rcc h7: remove `rcc::ResetReason`, use `rcc::reset_flags()` instead (breaking change).
- fix: stm32/rcc f2, f4, f7, g0, g4, h5, h7: report the LSE and LSI frequencies, so peripherals can use them as kernel clock
- fix: stm32/rcc u3: `LseConfig::peripherals_clocked` sets `LSESYSEN`; it was ignored
- feat: stm32/rcc g5: add `Config::ls` to configure the LSI, the LSE and the RTC clock.
- fix: stm32/rcc f412, f413, f446: the USB, SDIO and SAI kernel clocks use the right clock mux; F446 programs the PLLSAI input divider.
- fix: stm32/rcc f2, f401, f40x, f411: SDIO and RNG report the PLL48CK kernel clock instead of the bus clock.
- fix: stm32/rcc l5, wl5, g4, h7a3, h7b0, h7b3: the USART, LPUART, I2C, SAI, DFSDM, OCTOSPI and QUADSPI kernel clocks follow their clock mux.
- fix: stm32/rcc c0, c5, g5: the RTC kernel clock follows `RTCSEL`.
- fix: stm32/rcc wb: `mux::Usart1sel::Lse` and `mux::Lpuartsel::Lse` select the LSE; they were called `Hse`.
- fix: stm32/rcc n6: the HSE RTC clock divider is `(RTCPRE + 1)²`.
- fix: stm32/rcc n6: the VDDIO2/VDDIO3/VDDIO4 I/O compensation cells are configured; the code wrote the registers of other supplies.
- fix: stm32 h7a3, h7b0, h7b3: `Config::enable_analog_switch_booster` sets `PWR_CR1.BOOSTE`; it wrote a reserved SYSCFG bit.
- change: stm32/rcc: the HSE options of `RtcClockSource` are named after their divider: `HseDiv32`, `HseDiv128` or `HseDivRtcpre` (breaking change).
- change: stm32/rcc: the clock mux enums have the same name on all families: `mux::Lptimsel`, `mux::Lpuartsel`, `mux::I2csel`, `mux::Usartsel`, `mux::Timsel`, `mux::Clk48sel`, `mux::Fdcansel`. `config.rcc.mux.fdcan1sel` and `fdcan12sel` are now `fdcansel` (breaking change).
- change: stm32/rcc h723, h725, h730, h733, h735, h7a3, h7b0, h7b3: `config.rcc.mux.octospisel` takes `mux::Octospisel` (breaking change).
- change: stm32/rcc c0: `LseDrive::Low` and `LseDrive::MediumLow` are removed; C0 only has medium-high and high drive (breaking change).
- change: stm32/rcc wb: `HseMode::Bypass` is removed; WB has no HSE bypass (breaking change).
- change: stm32/rcc n6: `HsiCalibration` is removed, `Hsi::trim` is a `u8` (breaking change).
- change: stm32/rcc f334: `mux::Timsw::Pll1P` is now `Pll1PMul2` (breaking change).

LPTIM:
- fix: stm32/lptim: a period whose tick count is at least 65536 no longer panics when rounding the divider up to a power of two still leaves the reload above 65535. The prescaler is the smallest of /1, /2, ..., /128 for which the reload fits in 16 bits. A period that does not fit even at /128 still panics.

HRTIM:
- remove the `stm32-hrtim` crate integration

Time driver:
- fix: stm32/time-driver-lptim: arm alarms that fall in the current counter cycle; they fired at the overflow, up to a quarter cycle late
- fix: stm32/time-driver-lptim: on U5, U3 and WBA, clear the previous `CMPOK` before a compare write, as on WL, so the wait is for this write
- fix: stm32/low-power, stm32/time-driver-lptim: compile with the `log` feature
- fix: stm32/time-driver-lptim: the interrupt handler clears only the flags it read; it also cleared every enabled flag, so an overflow that arrived during the handler was lost and time fell back one counter period
- fix: stm32/time-driver-lptim: on U5, U3 and WBA, wait for `DIEROK` after each `DIER` change; a `CCIE` write still in flight when entering Stop lost the alarm wakeup until the next overflow
- fix: stm32/time-driver-lptim: `now()` retries if the update event flag changes while it reads the counter; a wrap between the two reads returned a time one counter period ahead, then time went backwards
- fix: stm32/time-driver-lptim: build on chips with LPTIM v1, v1a or v1b (F4, F7, G0, G4, H7, L0, L4, L4+, WB), which have no update event; the counter overflow is counted on `ARRM`
- fix: stm32/time-driver-lptim: build on C5, H5, L5, U0 and U3; `time-driver-lptim3` on U5 and U3 uses the shared LPTIM3/LPTIM4 kernel clock mux
- change: stm32/time-driver-lptim: `init` no longer changes `config.rcc`. The LPTIM kernel clock must be selected in `config.rcc.mux` and enabled in `config.rcc` (LSE with `peripherals_clocked: true` on L5, U0, U3, U5, WBA and WL); the reset value is no longer switched to LSI, and LSI and HSI are no longer enabled (breaking change).
- change: stm32/time-driver-lptim: panic at `init` if the LPTIM kernel clock is LSE not routed to peripherals, or a frequency that is not 1, 2, 4, ..., 128 times the tick rate.
- change: stm32/time-driver-lptim: with `low-power`, an LPTIM kernel clock other than LSI or LSE disables Stop mode and logs a warning.
- fix: stm32/time-driver-lptim: on U5, U3 and WBA, the wait for `CMPOK` after a compare write is bounded, as the `DIEROK` wait is, instead of spinning forever with interrupts masked; both bounds now count counter clock cycles, so a prescaled counter no longer gives up on a `DIEROK` that is only slow

I2C:
- fix: stm32/i2c v2: clamp SDADEL and SCLDEL to 15. They are 4-bit fields in TIMINGR and the computed values were often larger, so only their low 4 bits were written. With a 100 MHz I2C kernel clock, 400 kHz got a data setup time of 20 ns instead of at least 100 ns, and 100 kHz got 80 ns instead of at least 250 ns.
- fix: stm32/i2c v2: raise PRESC when needed so SCLDEL covers the maximum rise time plus the data setup time (1250 ns in Standard-mode, 400 ns in Fast-mode, 170 ns in Fast-mode Plus, RM0440), as far as the 4-bit fields allow (in Standard-mode, up to a 204.8 MHz kernel clock). With a 150 MHz I2C kernel clock, 100 kHz got 320 ns and 400 kHz 107 ns. Rescaled SCLH and SCLL, and SDADEL, are rounded up so SCL never runs faster than before and the data hold time never gets shorter.
- fix: stm32/i2c v2: disable own-address recognition before changing an enabled OA1/OA2 address, addressing mode, or OA2 mask.
- fix: stm32/i2c v2: a blocking controller transfer that times out (e.g. SCL held low by the target) now resets the peripheral (PE toggle, as for BERR/ARLO) instead of requesting STOP and abandoning the transfer. The abandoned transfer's NACKF/STOPF arrived later and the next call returned them after it had started its own transfer, which then ran unserved, so every later blocking transfer timed out until PE was toggled by hand.
- fix: stm32/i2c v2: an async slave `respond_to_write` that received more than its buffer holds timed out while discarding the extra bytes, because nothing woke it for them, and could leave the last one in RXDR. It now wakes on every byte and reads a byte that arrived with the STOP.
- fix: stm32/i2c v2: the async master and slave transfers of a driver from `I2c::new_no_dma` panicked on `Option::unwrap()` for its missing DMA channel whenever they moved data. They now move each byte on the TXIS/RXNE interrupt.
- fix: stm32/i2c v1: round CCR up instead of down, so SCL is never faster than the requested frequency. 400 kHz came out as 410 kHz with a 16 MHz APB1 clock and 444 kHz with 8 MHz. CCR is also limited to its 12-bit field instead of being truncated.
- fix: stm32/i2c v2: an async DMA master read now waits (interrupt-driven) for STOPF and clears it before returning, like the IRQ and blocking reads, instead of polling the BUSY flag. A read that began with a repeated start (e.g. in `write_read`) previously did not wait at all, and the leftover STOPF could let a following DMA write return before its own STOP was sent.

USART:
- fix: stm32/usart: `BufferedUartTx::flush` could return before the last bytes left the UART when a write wrapped around the end of the TX buffer. The TC interrupt now reports done only when the TX buffer is empty, and every write pends the interrupt.
- fix: stm32/usart v3/v4: a DMA `UartRx::read` or `read_until_idle` no longer clears TC along with its own flags, so a `UartTx::flush` running alongside it no longer hangs after the transmission completes.
- fix: stm32/usart: a DMA `UartRx::read` or `read_until_idle` no longer drops a byte received before it started: it takes the bytes already waiting (the RX FIFO's on v3/v4) into the front of its buffer and DMAs the rest, and `read_until_idle` returns them at once when their frame already ended. On v3/v4 it also no longer reads RDR while its DMA runs, which could take a byte from the DMA.
- fix: stm32/usart v4: `BufferedUart` programs `tx_fifo_threshold` and `rx_fifo_threshold` as the FIFO level at or below the given byte count. It wrote the byte count itself into the threshold field, so the default TX threshold of 6 selected a reserved value.
- fix: stm32/usart (USART v3/v4): `RingBufferedUartRx::start()` now discards pending hardware RX data when DMA requests are disabled.

SPI:
- fix: stm32/spi f2, f4, l0, l1: enabling a 16-bit CRC no longer switches the data frame to 16 bits.
- fix: stm32/spi: async slave `transfer`, `transfer_in_place` and `read` with an EXTI channel on NSS return when the master deselects, like `write`. Returning as soon as the buffers were full left that transaction's deselect edge to the next call, which then ended at once with nothing received, and the slave stayed one transaction behind.
- fix: stm32/spi: async slave transfers no longer busy-wait for TXC/BSY once their DMA completes. The master owns the clock, so the wait never ended if it stopped with frames left in the TX FIFO, and it starved the executor.

SAI:
- fix: stm32/sai l4p5, l4q5, l4r5, l4s5: `MasterClockDivider::DivN` divides the master clock by N; it divided by N/2.
- feat: stm32/sai l4p5, l4q5, l4r5, l4s5: add `SyncInput::External`.

TSC:
- fix: stm32/tsc: the available groups match the chip: 8 on F04x/F05x/F07x/F09x, F302/F303/F328/F358/F373/F378/F398, WBA6, U3B/U3C; 7 on L41x–L46x and U3; 6 on F301/F318/F334, WBA5 and U031.

Ethernet:
- change: constructors, `Phy::phy_reset` / `phy_init`, and `StationManagement::smi_read` / `smi_write` return `Result` with `eth::Error` when MAC reset, MDIO, or PHY initialization cannot complete. `GenericPhy::new_auto` returns `PhyNotFound` when no address completes a PHY reset; link polls report down on MDIO error.
- fix: bound v2 DMA shutdown waits and panic if DMA still owns descriptors, rather than releasing live buffers or waiting forever.
- fix: stm32/eth: with the `time` feature, the bounded MAC, MDIO, PHY and DMA waits use the time driver instead of a cycle-counted delay.
- fix: stm32/eth v2: advertise checksum offload on STM32C5 (eth_v2b).
- fix: stm32/eth v1: drop received frames whose descriptor has the error summary set or holds only part of a frame. An operator-precedence mistake made the check always pass.

Flash:
- fix: stm32/flash wl: writes to the secure flash area return `Error::Protected`; the secure-area check read a reserved bit and never triggered.
- change: `Flash::new` and `Flash::new_blocking` take a `flash::Config`. On STM32F2/F4/F7/H7, `Config::erase_parallelism` selects the erase parallelism (default x32).
- change: Use the `embassy_stm32::mode::{Blocking, Async}` markers, removed `flash::Blocking` and `flash::Async`.
- add: async support on all families.
- add: support for STM32H7R/S.
- add: `flash::banks_swapped()`.
- change: `flash::perform_bank_swap()` (H5, C5) is only available when the flash is in dual-bank mode.
- change: `flash::Error` variants are `OutOfBounds`, `Unaligned`, `Protected`, `NotErased` and `Hardware` (plus `Ecc` on chips with flash ECC). `Error` is `#[non_exhaustive]` and implements `Display` and `core::error::Error`.
- add: flash reads return `Error::Ecc` on an uncorrectable ECC error, instead of a bus fault (H7, H7A/B, H7R/S) or an NMI (L4, L4+, L5, G0, G4, WB, WL, WBA, U0, U3, U5, H5, C5).
- change: `WRITE_SIZE` is the native program unit: 2 on F0/F1/F3, 4 on F7, 16 on H7A/B.
- change: `FlashSector::index_in_bank` and `FlashRegion::sectors()` are `u32`.
- change: `FlashBank` is the physical bank. With the banks swapped (`SWAP_BANK`/`FB_MODE`), `FlashBank::base()` and `FlashRegion::base()` return the address where the bank is currently mapped.
- change: the data EEPROM (L0/L1) is accessed through `FlashLayout::eeprom`, an `Eeprom` driver with `blocking_read`/`blocking_write` and async `read`/`write`, which implements `embedded_storage::Storage`. Removed the `Flash::eeprom_*` methods.
- change: EEPROM writes program 32-bit words, and skip the words that already hold the data written.
- add: EDATA support (H5, C5): `FlashLayout::edata_bank1` and `FlashLayout::edata_bank2` are `Edata` drivers for the EDATA area of each bank, which implement `NorFlash`. Unwritten locations read as `0xFF`; uncorrectable ECC errors return `Error::Ecc`.
- fix: H5 OTP reads use 16-bit accesses and return `0xFF` for unwritten words, instead of faulting.
- change: chips whose flash bank mode is selectable by option byte (G0B0, U5, U3, WBA6, C5 half-flash parts, L47x/L49x with 256/512 KB, L552xC) require the `single-bank` or `dual-bank` feature.
- fix: H7, H7A/B and H5 clear the error flags after an error; before, every later operation failed until reset.
- fix: on F76x/F77x in dual-bank mode, erasing a bank 2 sector erased the bank 1 sector with the same number.
- fix: on U3B5/U3C5, erasing a page from 128 up erased the wrong page.
- fix: async operations on L4, G0 and G4 returned `Ok` when they failed.
- fix: the STM32F42x/F43x PA12 read corruption check (errata 2.2.11) panicked on reads from bank 1 too.
- fix: L1 locks the flash again after each operation, and page erase writes 0 to the first word of the page.
- fix: L0 returns `Error::NotErased` when programming a word that is not erased, which was silently dropped.
- fix: C0, G0, U0, WB, WL and WBA wait for all busy flags (`CFGBSY`, `PESD`, `WDW`) before writing `FLASH_CR`.
- fix: the STM32WL CM0+ core uses the `C2CR`/`C2SR` registers.
- fix: the L4+ dual-bank check reads `DBANK` or `DB1M` depending on the flash size.
- fix: G0 with swapped banks erases the requested bank.
- fix: the caches are flushed after program and erase operations: the `FLASH_ACR` caches (F2/F4, L4, G0/G4, C0, U0, WB, WL), the F7 ART, the ICACHE (L5, U5, U3, WBA, H5, C5) and the Cortex-M7 caches (F7, H7). The `FLASH_ACR` data cache, the F7 ART and the ICACHE are also disabled while the operation runs.
- fix: async operations prevent the low-power executor from entering Stop mode.
- fix: programming zeros over a word with an uncorrectable ECC error, as left behind by an interrupted program or erase, no longer panics in the NMI handler on chips that report ECC errors with an NMI.
- add: `flash::perform_bank_swap()` (U3), in dual-bank mode.

Low power:
- fix: stm32/low-power: fail to compile on chip families with no low-power implementation, instead of building a `sleep()` that set `SLEEPDEEP` and entered whatever `PWR` happened to default to, without clearing the wake-up flags or restoring the system clock on wake-up. Implemented families are F3, F4, F7, G0, G4, L0, L1, L4, L5, U0, U3, U5, H5, WB, WBA and WL.
- add: stm32/low-power: Stop mode support for STM32G4, entering the low-power-regulator stop (`PWR_CR1.LPMS = 0b001`).
- add: stm32/low-power: Stop mode support for STM32F3, F7, G0 and L1.
- fix: stm32: enable the DBGMCU clock on C0, F0, G0 and L0, so `enable_debug_during_sleep` and `freeze_iwdg_when_halted` take effect without a debugger enabling it.
- fix: stm32/low-power: build on L412/L422 and L4P5/L4Q5, on U3 with a TIM time driver, and on U0 with an LPTIM time driver
- fix: stm32/low-power: restore the clocks after Stop on L0, L4, L5, U0, WB and H5 (including the voltage scale and flash latency on H5), which kept running on the wake-up clock.
- change: stm32/low-power: after Stop, turn back on only the oscillators, PLLs and voltage settings that Stop turned off, instead of re-running the RCC init (U3, U5, WL, WBA, F4, G4).
- fix: stm32/low-power l0: only put the regulator in low-power mode for Stop, not for the `WFI` sleeps after it.
- fix: stm32/low-power u0: execute the `WFI` from RAM. With `enable_debug_during_sleep`, the chip HardFaulted on wake-up from Stop.
- fix: stm32/low-power g0: execute the `WFI` from RAM, like on U0. With `enable_debug_during_sleep`, the chip HardFaulted on wake-up from Stop, also with no debugger attached.
- fix: stm32/rcc l5: don't reset the backup domain when configuring LSE/LSI, which also erased SRAM2.
- change: stm32/rcc l5: `LsConfig::new()` and `LsConfig::default()` use LSI for the RTC, like the other families, instead of turning it off.
- change: stm32/low-power: remove the `low-power-debug-with-sleep` feature.

Align to API guidelines:
- change: stm32/gpio: rename `get_level()` to `level()` and `get_output_level()` to `output_level()` on `Input`, `Output`, `OutputOpenDrain`, `Flex` and `ExtiInput`.
- add: stm32/gpio: `Flex::set_as_disconnected`, `Flex::is_input`, `Flex::is_output` and `Flex::is_disconnected`.
- removal: stm32/gpio: `AnyPin` is no longer public. Hold a type-erased pin as a `Flex`, `Input` or `Output` instead. `gpio::Pin` no longer has an `Into<AnyPin>` bound.
- removal: stm32/gpio: the `gpio::PinNumber` type alias. `Pin::pin()`, `Pin::port()` and `exti::Channel::number()` return `u8`.
- feature: stm32/gpio: add `persist()` to `Flex`, `Input`, `Output` and `OutputOpenDrain`.
- removal: stm32/exti: the deprecated `exti::AnyChannel`.
- change: stm32/rng: `Rng` is now `Rng<'d, M: Mode>` with the instance type erased. Added `Rng::new_blocking` and `Rng::new_blocking_with_config`. The async `async_fill_bytes` is now `fill_bytes`; the blocking `fill_bytes`, `next_u32` and `next_u64` are now `blocking_fill_bytes`, `blocking_next_u32` and `blocking_next_u64`.
- change: stm32/usart: `Uart` and `BufferedUart` constructors take pins as `tx, rx` instead of `rx, tx`.
- change: stm32/usart: `BufferedUart::new` takes the interrupt binding before the buffers.
- change: stm32/usart: `Uart::split_ref` returns owned `(UartTx<'_, M>, UartRx<'_, M>)` halves instead of `&mut` references.
- change: stm32/usart: removed the `nb`-based `embedded_hal_02::serial::Read` and `embedded_hal_nb::serial::{Read, Write}` implementations.
- add: stm32/usart: inherent `read`, `blocking_read`, `fill_buf`, `consume`, `read_ready`, `write`, `flush`, `blocking_write`, `blocking_flush` and `write_ready` methods on `BufferedUart`, `BufferedUartRx` and `BufferedUartTx`.
- add: stm32/usart: inherent `read_ready` method on `RingBufferedUartRx`.
- add: stm32: `Config::enable_analog_switch_booster` enables the I/O analog switch voltage booster.
- change: stm32/adc: the interrupt-driven `irq_read` is now `read`; the DMA method previously named `read` is now `read_sequence`.
- change: stm32/adc: one `Adc<'d, T, M: Mode>` driver for every chip, with the same API everywhere. Methods and configuration options only exist on chips whose ADC supports them.
- change: stm32/adc: constructors are `Adc::new(adc, irqs, config)` and `Adc::new_blocking(adc, config)`. `Config` sets resolution, averaging/oversampling, clock and dual mode. Removed `new_with_config`, `new_with_clock`, `set_averaging`, `set_oversampling`, `AdcConfig`, `Presc`, `Ckmode`.
- change: stm32/adc: `enable_vref` is now `enable_vrefint`; `enable_temperature`, `enable_vbat`, `enable_vddcore`, `enable_dac` exist only on instances with that channel.
- change: stm32/adc: `SampleTime` and `Exten` are the PAC enums. `resolution_to_max_count` is replaced by `Resolution::max_count()`.
- change: stm32/adc: analog watchdogs are `Adc::enable_watchdog(...)` returning `AnalogWatchdog` with `is_triggered`, `wait`, `monitor`.
- change: stm32/adc: `setup_injected_conversions` and `into_ring_buffered_and_injected` take the interrupt binding first and a mode (`Async`/`Blocking`).
- feat: stm32/adc: DMA sequences, ring buffers, triggers, injected conversions, watchdogs, oversampling, differential inputs and `clock()` on every chip that has the hardware.
- fix: stm32/adc: G0/C0 DMA sequences kept the wrong sample time; F0/L0 multi-channel DMA sequences hung; H7 internal channels are on `ADC3` (`ADC2` on H7A3/B3); H5/L5/U5 ran the ADC above its maximum clock; U5 `ADC12_COMMON` was at the wrong address.
- fix: stm32/adc: `VrefInt::calibrated_value()` and `Calibration::read()` panicked in debug builds on U3, U5 and WBA, where `VREFINT_CAL` is at an odd address. It is now read unaligned.
- fix: stm32/adc: Add proper support for STM32H72x/H73x `ADC3` (it uses a different IP with different sample time and resolution choices)
- change: stm32/spi: `set_config` returns `Result<(), spi::ConfigError>` instead of `Result<(), ()>`.
- feat: stm32/i2c: implement `embedded_hal_02::blocking::i2c::Transactional` for `I2c`.
- change: stm32: the interrupt binding argument now comes after all peripheral arguments in `eth`, `usb`, `sdmmc`, `ltdc`, `ucpd`, `dac`, `dcmi`, `adf`, `mdf`, `spdifrx`, `i2s`, `sai`, `spi` and `tsc` constructors.

Crypto:
- feat: stm32/aes (WB30, WB35, WB50, WB55): add the `AES1` and `AES2` peripherals (`AES2` only on WB30 and WB50). The `embassy-crypto` AES driver uses `AES1` where the chip has it, since the wireless stack on CPU2 can lock `AES2`.
- feat: stm32/hash, stm32/aes, stm32/cryp: the `embassy-crypto` drivers are now registered per operation behind `embassy-crypto-<operation>` features (`embassy-crypto-sha256`, `embassy-crypto-aes128-gcm`, ...) instead of unconditionally. Enabling one for a chip whose peripheral cannot serve the operation is a compile error. `embassy-crypto` is a dependency only when one of these features is enabled, and each feature enlarges only the `embassy-crypto` context of its own operation, where the hardware driver needs it, instead of all of them.
- feat: stm32/aes: enable the driver on STM32U3 and STM32U5
- feat: stm32/aes f423, l4, l4+: support 256-bit keys, GCM, GMAC and CCM.
- feat: stm32/hash: enable the driver on STM32C5 and STM32H7P.
- feat: stm32/saes: enable the driver on STM32H7R/S.
- change: stm32/cryp h7a3, h7b0, h7b3, n6: the DES and TDES ciphers are removed; this CRYP has no DES (breaking change).
- change: stm32/aes, stm32/saes: an operation's state is kept in its `Context` between calls, and the peripheral is disabled between calls. Operations can be interleaved on one driver, and a `Context` can be cloned. The `Context` fields are private (breaking change).
- change: stm32/saes: GCM and GMAC operations, and operations on a hardware key, run in one call with `Saes::run_blocking` and `Saes::run_with_hw_key_blocking`. `Saes::start` only takes ECB, CBC, CTR and CCM (breaking change).
- change: stm32/saes: remove `Saes::start_with_hw_key`, `Saes::share_key_with`, `KeyMode` and `KeyShareTarget` (breaking change).

CAN:
- fix: stm32/fdcan: `set_bitrate` and `set_fd_data_bitrate` accepted prescalers up to 1024, the bxCAN limit, but NBRP holds 1 to 512 and DBRP 1 to 32, so a larger prescaler was cut to its low bits and the bus ran at a different bitrate (10 kbit/s nominal at a 100 MHz kernel clock became 55.3 kbit/s). They now fail like any other unreachable bitrate. The largest valid values of a `NominalBitTiming` or `DataBitTiming` (prescaler 512 or 32, and so on) no longer overflow when they are written.
- fix: stm32/can/fdcan: write `FilterType::Range` bounds in the correct order (`from`→SFID1/EFID1, `to`→SFID2/EFID2). The swapped order prevented normal multi-ID ranges from matching, breaking both accepting and rejecting range filters.
- fix: stm32/fdcan: apply `FdCanConfig::timestamp_source`. It was ignored and the timestamp counter always ran from the kernel clock, and `TimestampPrescaler` wrote the prescaler value instead of `TCP = prescaler - 1`.
- fix: stm32/fdcan: the TX buffer element kept only 7 of the 8 message marker bits.
- fix: stm32/fdcan: `Can::flush` shifted the mailbox index into a bit mask before reading `TXBRP.TRP`, which expects a buffer index. It waited on the wrong mailbox for index 0 or 1 and panicked for index 2 or 3.
- fix: stm32/fdcan: `set_fd_data_bitrate` computed the transceiver delay compensation offset in `u8` and could overflow. It is now computed in `u32`, and a secondary sample point that does not fit the 7-bit `TDCR.TDCO` field is refused rather than silently placed somewhere else.
- fix: stm32/fdcan: `DataBitTiming` clamped `tdc_offset` and `tdc_filter_window_length` to 63. Both `TDCR.TDCO` and `TDCR.TDCF` are 7 bits wide, so the valid range actually is 0 to 127.
- fix: stm32/can: `calc_can_timings` compared an always-zero sample point against `MAX_SAMPLE_POINT_PERMILL`, so the round-to-zero fallback never ran. Timings with 11 or 12 quanta per bit now keep the sample point below 90% instead of overshooting it. Affects bxCAN and FDCAN.
- fix: stm32/can: `Frame::new` and `FdFrame::new` return `FrameCreateError::NotEnoughData` when the header length exceeds the supplied payload, instead of building a frame whose `data()` panics out of bounds.
- feat: stm32/fdcan: with `TimestampSource::FromTIM3` and TIM3 as the embassy time driver, RX and TX event timestamps are the exact start-of-frame instants.
- feat: stm32/fdcan: `write_marked` / `write_fd_marked` store a TX event with a message marker; `dequeue_tx_event` reads the id, marker and timestamp back from the TX event FIFO.

Ethernet:
- fix: stm32/eth v2: place a memory barrier before handing a descriptor to the DMA, so the buffer address and the frame contents are visible to it first.
- fix: stm32/eth: Wait for DMA to stop on drop.
- fix: stm32/eth: skip MDIO addresses whose PHY ID registers both read all-ones when probing for a PHY, instead of resetting and waiting on every address that has no device.

USB:
- fix: stm32/usb h7/h7rs: with `Hsi48Config { sync_from_usb: true }`, the CRS now syncs to the SOFs of the OTG port in use. It was left at the SVD's `USB` value, which only covers USB1 (OTG_HS) on H7 and OTG_FS on H7R/S, so the other port never trimmed HSI48.
- perf: copy packet memory a word at a time instead of calling `memcpy` for every word.
- fix: OTG_FS on STM32F1 uses 4 endpoints and 320 FIFO words.
- fix: OTG_FS on STM32H7RS uses 6 endpoints and 320 FIFO words.
- fix: OTG_HS on STM32U5 sets the PHY's disconnect and squelch thresholds to the values RM0456 recommends before enabling the PHY, as on WBA. Applies to both device and host mode.
- fix: OTG_HS on STM32N6 no longer hangs the bus while bringing up the USB HS PHY: USBPHYC is now programmed with the OTG core clocked and the USBPHYC block out of reset, as in ST's own example.
- feat: the `usb` driver (not OTG) supports double-buffered bulk endpoints, allocated with `EndpointConfig::buffers` of 2 or more.
- change: the `usb` driver (not OTG) returns `EndpointAllocError` instead of panicking when an endpoint doesn't fit in the packet memory.
- fix: `ClearFeature(ENDPOINT_HALT)` on an endpoint that was not halted looped forever and hung the device; on a halted endpoint it left the halt set, and setting a halt while a transfer completed could disable the endpoint. Halt requests now apply only to bulk and interrupt endpoints.
- fix: reset the data toggle to DATA0 when a halt is cleared and when `SET_CONFIGURATION` or `SET_INTERFACE` enables an endpoint (USB 2.0 §9.4.5, §9.1.1.5).
- fix: the USB errata delay before reading a received packet now waits at least 800 ns, counted in CPU cycles, covers EP0 SETUP and control OUT data, and applies to every chip with the erratum: STM32C0, C5, G0, H5, U0, U3, U535/U545 (also G5 and WBA2, which have the same USB peripheral). On STM32H5 it could end after less than 800 ns with the `time` feature and busy-waited 800 µs on every packet without it.
- fix: a bus reset during a control transfer no longer wedges the device until power is removed. The EP0 data and status stages end on a bus reset as they do on a new SETUP, `SET_ADDRESS` keeps the old address when its status stage does not complete, and the reset discards a SETUP and a suspend received before it, so the device enumerates again.

DMA:
- change: stm32/gpdma: `LinearItem` no longer implements `Debug`, and `TransferOptions` no longer implements `Debug` or `defmt::Format`.
- fix: stm32/dma: fix HTIF masking TCIF in on_irq when both flags fire simultaneously
- fix: stm32/dma: defer read_index advance until after copy in read_raw to avoid partial-advance on overrun
- fix: stm32/dma: eliminate second sync_len() call in read_raw to prevent consuming a lap count mid-copy
- fix: stm32/dma: assert minimum buffer size of 2 frames in set_alignment
- fix: stm32/dma: fix read_latest incorrectly resetting read_index when diff == 0 (no data available)
- feat: stm32/dma: expose write_pos() on WritableRingBuffer for timing-safe TX frame alignment after overrun
- fix: stm32/dma: fix WritableDmaRingBuffer::new using out-of-range pos (cap) instead of {complete_count:1, pos:0}
- fix: stm32/dma: eliminate second sync_len() call in write_raw to prevent consuming a lap count mid-copy
- feat: stm32/dma: ungate `TransferOptions::burst_length` on GPDMA (was stm32n6-only)
- fix: stm32/dma: auto-set `TR1.PAM = Pack` on GPDMA when source and destination widths differ, instead of silently zero-extending one beat per destination beat
- fix: stm32/dma: compute GPDMA `BR1.BNDT` from the memory-side width regardless of direction, fixing destination overrun on reads with peripheral width > memory width
- feat: stm32/dma: GPDMA: allow access to construct custom LinkedList chains for scatter/gather DMA
- feat: stm32/dma: add `TwoDItem`, `TwoDConfig`, and `LinkedListItem` trait; `Table` is now generic over item type
- fix: stm32/dma: GPDMA: panic when a linked-list `Table` straddles a 64 KiB boundary
- feat: stm32/dma: GPDMA: per-item hardware triggers (`ItemConfig::trigger`)
- feat: stm32/dma: GPDMA: memory-to-memory linked-list items (`LinearItem::new_copy`), software-requested
- feat: stm32/dma: GPDMA: `LinkedListTransfer::trigger_overrun` and `clear_trigger_overrun`
- feat: stm32/dma: GPDMA: `LinkedListTransfer::completed_items` and `wait_completed_items`
- fix: stm32/dma: `ReadableRingBuffer::read` and `read_exact` as well as `WritableRingBuffer::write` and `write_exact` detect data the DMA overwrote/overread while it was copied. They check the DMA position again after the copy and return an overrun error; the returned remaining length is taken from that check
- perf: stm32/dma: ring buffers copy in at most two contiguous runs instead of computing a modulo for every word

I2S:
- feat: stm32/i2s: add `I2S::rx_len()` returning the number of samples buffered in the RX DMA ring buffer

I2C:
- feat: stm32/i2cv2: support zero-length transfers instead of returning `Error::ZeroLengthTransfer`, enabling bus scans via `transaction(addr, &mut [Operation::Write(&[])])`. On the slave side an empty `respond_to_write` accepts zero bytes and an empty `respond_to_read` sends `0xFF` filler, since I2C cannot encode "nothing to send"; both previously left ADDR set, holding SCL low and wedging the bus
- fix: stm32/i2cv2: handle a master RESTART during async slave `respond_to_read` instead of stalling until the transaction times out
- fix: stm32/i2cv2: re-enable TCIE after starting a DMA write group, so an async `transaction()` whose write group is not the first group completes instead of hanging until it times out
- fix: stm32/i2cv2: program `CR2.SADD` without the 7-bit left shift when addressing a 10-bit target, which was putting every `Address::TenBit` on the bus one bit too far left and so addressing a different device
- fix: stm32/i2cv2: wait asynchronously for STOPF and clear it before a DMA master write returns; disable STOPIE on cancellation.

ADC:
- feat: stm32/adc: add `VrefInt::calibrated_value()` for additional chips
- fix: stm32/adc: account for the fixed /2 in front of the H7 ADC1/ADC2/ADC3 converter in the automatic prescaler, `clock()`, the maximum-clock check and `BOOST`, and set the single `BOOST` bit of revision Y H742/H743/H750/H753 above 20 MHz.

RNG:
- fix: stm32/rng h7a3, h7b0, h7b3, l5: program the health test configuration value of the reference manual (`HTCR`).
- fix: stm32/rng h5, u0, u5, wba5, h7rs, n6: program the health test configuration value `0xAAC7` of the reference manual; it wrote the L4+ value.
- fix: stm32/rng wba6: the default configuration is configuration C of RM0515 (`RNG_CONFIG1` = 0x82).
- fix: stm32/rng h7: recover from a seed error as RM0433 34.3.7 says: clear SEIS, discard 12 words, check SEIS. A reset discarded only one word, so the next words could be ones generated before or during the error.
- fix: stm32/rng g4, wb: use that same seed-error recovery. RM0440 and the WB manuals (RM0434, RM0471, RM0473, RM0478) specify the same clear-SEIS, discard-12-words sequence.
- fix: stm32/rng h7, g4, wb: the seed-error recovery waits for DRDY before each of the 12 discards (bounded). Plain back-to-back reads return zero once the 8-word output buffer is empty and take nothing out, so the last 4 pipeline words reached the caller.
- fix: stm32/rng h7, g4, wb: the `embassy-crypto` RNG driver uses the seed-error recovery too. It still reset the RNG, which discards 1 word.
- change: stm32/rng: `Rng` implements the `rand_core` 0.10 traits instead of the 0.6 and 0.9 ones.

COMP:
- feat: stm32/comp: add support for comp_v1 (used on G0)

Timer:
- feat: stm32/time-driver: 32-bit timers now run the time driver with their full counter width instead of as 16-bit.
- feat: stm32/time-driver: `time-driver-any` prefers 32-bit timers over 16-bit timers.
- feat: stm32/time-driver: add `time-driver-tim19`, `time-driver-lptim4`, `time-driver-lptim5` and `time-driver-lptim6` features.
- feat: stm32/timer/input_capture: add per-channel split API for concurrent multi-channel capture
- feat: stm32/timer: add timer_v2 dithering APIs (`DitheringConfig`, ARR/CCR fractional nibble setters) in low-level, simple PWM, and complementary PWM drivers
- feat: stm32/timer: add low-level timer status helpers for UIF remap control and counting direction (`is_counting_up`/`is_counting_down`)
- feat: stm32/timer: add `low_level::Timer::get_counter()` to read the counter register as `T::Word`
- feat: stm32/timer/complementary_pwm: add `set_main_output_enable`, `set_complementary_output_enable`, `main_output_enabled` and `complementary_output_enabled` to switch and read a channel's `CCxE` and `CCxNE` independently; `enable`/`disable` still switch both. `low_level::Timer::get_complementary_channel_enable_state` reads `CCxNE`.
- fix: stm32/timer/input_capture: `receive_waveform` forced configuration of edges and source selection
- feat: stm32/timer: add `low_level::Timer::set_update_request_source()`, `get_update_interrupt()` and `clear_trigger_interrupt()`
- fix: stm32/timer/pwm_input: Fix `get_period_ticks`, `get_width_ticks` and `get_duty_cycle` returning the stale value after the input signal stopped. `get_period_ticks`, `get_width_ticks` and `get_duty_cycle` now return `Option`. Returns `None` if no edge has been captured for maximum ticks. (breaking change)

LPTIM:
- fix: stm32/lptim: `Timer::set_frequency` wrote `CFGR` and `ARR` in one call, but the RM requires `CFGR` to be written only while the timer is disabled and `ARR` only while it is enabled, so one write was always out of spec. It is replaced by `set_prescaler` (call while disabled) and `set_period` (call while enabled) (breaking change). `Pwm::new` now follows this order; `Pwm::set_frequency` briefly disables and restarts the timer.

QEI:
- fix: stm32/qei: `count()`, `reset()`, and `auto_reload` always used the 16-bit register view, so on 32-bit timers `reset()` only cleared the lower 16 bits of the counter (leaving the upper bits stale) and `auto_reload`/`count()` were truncated to `u16`; `Config`/`AdvancedConfig` are now generic over the timer instance and `auto_reload` uses `T::Word`, while `count()` returns `u32` so 32-bit timers work correctly across their full range (breaking change)

PKA:
- changed: stm32/pka: `Pka::ecdsa_sign` and `Pka::ecdsa_sign_blocking` draw the nonce from an `Rng` passed in; the forms taking it from the caller are `ecdsa_sign_with_nonce` and `ecdsa_sign_with_nonce_blocking`
- feat: stm32/pka: extend ECC point buffer support to 640-bit operands (80-byte coordinates) in public point types and Jacobian conversion paths
- feat: stm32/pka: register `embassy-crypto` P-256 and P-384 arithmetic drivers behind the `embassy-crypto-p256-arith` and `embassy-crypto-p384-arith` features
- feat: stm32/pka: add `EcdsaCurveParams::nist_p384()`
- feat: stm32/pka: add `Pka::is_limited()`, reporting a PKA that only verifies ECDSA signatures
- feat: stm32/pka: enable the driver on STM32U3 and STM32U5
- change: stm32/pka: the engine is only enabled during an operation, so an idle `Pka` no longer keeps the chip out of Stop 2. The RNG must be running during operations, not only when the driver is created.
- fix: stm32/pka: `point_check` writes the Montgomery parameter the operation needs, and no longer reports points off the curve as on it

CRYP:
- fix: stm32/cryp: set FFLUSH when flushing the FIFOs; GCM hung on the first operation.
- fix: stm32/cryp: clear NPBLB when an operation starts; a partial last block gave the next operation a wrong tag.
- feat: stm32/cryp: batch full-block DMA in payload and use 4-beat bursts on GPDMA
- perf: stm32/cryp: aad/payload async API takes a faster path when user buffers are 4-byte aligned

SAES:
- feat: stm32/saes: add async `aad`, `payload` and `finish` methods

OSPI:
- feat: stm32/ospi: add `Ospi::configure_hyperbus` + `HyperbusConfig`/`HyperbusLatencyMode` to program the HyperBus latency register (HLCR), enabling HyperBus/HyperRAM memory-mapped bring-up without reaching for `unstable-pac`
- change: stm32/hspi: `Config::delay_block_bypass`, `Config::max_transfer` and `Config::delay_hold_quarter_cycle` are removed; the HSPI has no such bits (breaking change).

RCC:
- feat: stm32/rcc/c0: add `Config::sys_div` to configure the SYSDIV divider on chips that have it (C051, C071, C091/C092). It was previously never programmed and not accounted for in the reported SYSCLK
- change: stm32/rcc/c0: rename `Hsi::sys_div` to `Hsi::div` and `HsiSysDiv` to `HsiDiv` (breaking change). The field sets HSIDIV, not SYSDIV; the old name suggested otherwise
- fix: stm32/rcc/c0: raise the flash read access latency before anything that can raise the core frequency, so a configuration handed over from a bootloader without a reset cannot run above 24 MHz with too few wait states
- fix: stm32/rcc/l: set the maximum flash latency before raising the MSI range, so MSI above the reset wait-state limit (e.g. 48 MHz) as sysclk no longer hardfaults in `init()` on L4, L5, WB and U0 (extends the WL-only fix from #2786; L0/L1 are unaffected, their MSI tops out at 4.194 MHz)
- fix: stm32/rcc/f247: report correct PLL output frequencies when the source clock is not evenly divisible by the PLL input divisor
- feat: stm32 u5/u3/wba: `Config::enable_io_compensation`

SPI:
- change: stm32/spi: `Config::frequency` is the highest SCK frequency. The driver selects the fastest SCK that does not exceed it, for the constructors and `set_config` alike; it used to round to the nearest divider (up to 50% above the request) with a special case at the /32 to /64 boundary. A request at or above half the kernel clock now gets half the kernel clock instead of `FrequencyTooHigh` (above the kernel clock) or a panic in the constructors. A request below the kernel clock / 256 returns the new `ConfigError::FrequencyTooLow` from `set_config`, which then leaves the driver unchanged, and panics in the constructors; it used to run at the kernel clock / 256, above the request.
- fix: stm32/spi: a slave no longer rejects a `frequency` below the kernel clock / 256. Its constructors panicked and `set_config` returned `FrequencyTooLow`, although the master's SCK clocks a slave and it never uses the divider. A slave takes any frequency; below the kernel clock / 256 it gets /256, as before.
- fix: stm32/spi v2/v3: async `write`, `read` and `transfer` no longer clear SPE at the start of every operation, matching the blocking paths. Clearing SPE released SCK between the operations of one `SpiDevice` transaction (CS asserted); with SCK pulled high, a mode-0 device saw an extra clock edge and misframed the transfer.
- change default NSS configuration from active-high to active-low
- change: sdmmc: removed the deprecated `sdmmc::sd` module (`StorageDevice`, `Card`, `Emmc`, `DataBlock`, `CmdBlock`). Use the `sdio` crate's `BlockDevice` with `Sdmmc` instead.
- change: sdmmc: removed `Config::use_cmd23` and `Config::use_acmd23`, which only affected the `sdmmc::sd` module.
- feat: stm32/spi v4+: `Spi::new_with_nss`, hardware NSS pulsed per transfer
- fix: stm32/spi v4+: set `CRCSIZE` and the polynomial's top bit; `Crc16` computed an 8-bit CRC
- feat: stm32/spi v4+: `Config::crc_init`

LCD:
- fix clock divider calculations when the target rate is not perfectly possible with ps+div registers

FMAC:
- fix: stm32/fmac: give the Y buffer one free slot on top of the stored outputs. With exactly M slots (`controller_2p2z`, `controller_3p3z`, or `iir` with `Data::Prefilled` of M values) the IIR outputs were wrong from the second sample on.
- fix: stm32/fmac: dropping an `Fmac` now turns its clock off, so the next `Fmac::new` resets the peripheral. Before, the dropped filter kept running and the new instance's coefficient loads were ignored. `FromAdc` takes the `Fmac` lifetime as a separate parameter so it still compiles with the new `Drop`.

CORDIC:
- fix: stm32/cordic: the q1.15 `blocking_calc` and `async_calc` sized the result slice from the argument buffer, so `ResultLengthNotEnough` was never returned and a result buffer shorter than the arguments was written past its end. The result slice now uses the length of the result buffer.

RTC:
- fix: stm32/rtc: compute the prescalers so the calendar advances once per second. PREDIV_A is 7 bits, but the asynchronous divider was taken as clock / `RtcConfig::frequency` without a limit, so with the default 256 Hz and a 40 kHz LSI (F0, F3) 155 was written as 27 and the RTC ran about 5.6 times too fast. A requested frequency the clock cannot produce exactly is now rounded to the nearest lower divider that divides the clock evenly.
- change: stm32/rtc: `DateTime` is renamed to `RawDateTime`. It has public fields that hold the calendar register values as stored (the year is within the century, the day of week is a `u8`, the subsecond is the raw `RTC_SSR` counter instead of microseconds), with no validation. `DayOfWeek` and `DateTimeError` are removed.
- change: stm32/rtc: `RtcTimeProvider` is renamed to `RtcReader` and its `now` method to `read_raw`, and `Rtc::set_datetime` is renamed to `set_raw`. They work with `RawDateTime` and do not return a `Result`. `RtcError` is removed.
- feat: stm32/rtc: add the `jiff` feature, with `RtcReader::read` and `Rtc::set` taking and returning `jiff::civil::DateTime`.
- change: stm32/rtc: `Rtc::new` returns only the `Rtc`, which has `read` and `read_raw` methods. Get an `RtcReader` to read the time from other tasks with `Rtc::reader`.
- change: stm32/rtc: `Rtc` and `RtcReader` have a `'d` lifetime, and `Rtc::new` takes a `Peri<'d, RTC>` instead of a `Peri<'static, RTC>`.
- change: stm32/rtc: with the `low-power` feature, `Rtc::new` takes an `RtcConfig` and returns an `Rtc`, the same as without it. `RtcContainer`, `RtcBorrow` and `AnyRtc` are removed.
- feat: stm32/rtc f1: add an RTC driver. The F1 RTC has no calendar: `Rtc` exposes its 32-bit counter, which increments once per second, with `Rtc::counter` and `Rtc::set_counter`.
- change: stm32/rtc: remove the `chrono` feature.
- fix: stm32/rtc: `Rtc::new` no longer enters init mode when the RTC already has the requested prescalers and the 24-hour format. Leaving init mode restarts the prescaler counters, so `Rtc::new` on a running RTC (e.g. after a reset with the backup domain kept) lost the elapsed fraction of the current second: always on RTC v2 (F0, F2, F3, F4, F7, H7, L0, L1, L4, WB), and on RTC v3 as long as the calendar had not been set to a year other than 2000.

SDMMC:
- fix: stm32/sdmmc v1: a divisor of 258 was accepted and written as CLKDIV 256, which the 8-bit field stores as 0, so the card clock ran at half the kernel clock instead of 1/258 of it. 257 is now the largest divisor.

Watchdog:
- fix: stm32/wdg: an `IndependentWatchdog` timeout shorter than one prescaled LSI tick (125 us with a 32 kHz LSI) made the reload value underflow, which panics in debug builds and in release wraps to the longest timeout (512 ms). It now gets the shortest timeout instead.
- feat: stm32: `Config::freeze_iwdg_when_halted`, stops the IWDG while a debugger halts the core

EXTI:
- feat: stm32/exti: `ExtiInput::enable_event`, `disable_event` and `line`, for EXTI events
- change: stm32/exti: `exti::InterruptHandler` is generic over the EXTI channel instead of the interrupt. Bind one handler per channel used with `ExtiInput<Async>`, e.g. `EXTI15_10 => exti::InterruptHandler<peripherals::EXTI13>;`. Several handlers, including your own, can be bound to the same vector.
- change: stm32/exti: the async `ExtiInput::new` is renamed to `ExtiInput::new_async`, and `ExtiInput::new_blocking` to `ExtiInput::new`. The `Mode` parameter of `ExtiInput` defaults to `Blocking`.
- change: stm32/exti: `ExtiInput::from_input` and `ExtiInput::from_flex` are no longer `const`.
- fix: stm32/exti: the EXTI interrupt handler only services its own line. It used to mask and clear every pending line 0-15, including lines handled by user code with `ExtiInput<Blocking>`.
- change: stm32/exti: wakers are only allocated for channels whose `InterruptHandler` is bound, instead of 16 for every program.
- change: stm32/exti: `embassy_stm32::init` no longer enables the EXTI interrupt vectors in the NVIC. `ExtiInput<Async>` constructors enable their channel's vector. With `ExtiInput<Blocking>` and your own interrupt handler, enable the vector yourself.
- change: stm32/exti: remove the `exti` Cargo feature. The `exti` module, `ExtiInput`, the async SPI slave constructors, `RingBufferedSpiRx` and USB VBUS detection are always available.

## 0.6.0 - 2026-03-10

ADC:
- feat: stm32/adc v2: add support for injected conversions
- feat: stm32/adc v2: add support for triggered ADC conversions
- feat: stm32/adc: add `read_latest()` to ring buffer
- feat: stm32/adc: expose `set_alignment()` on `RingBufferedAdc`
- fix: stm32/adc: align ring buffer reads to scan sequence length
- feat: stm32/adc: add low-power improvements for v1/v3
- feat: stm32/adc: add ADC4 circular DMA and temperature calibration for STM32WBA
- fix: stm32/adc/v3: correct VREF_CALIB_MV for H5 and H7RS chips
- fix: stm32/adc/g4: correct VREF_CALIB_MV
- feat: stm32/adc: add `SealedSpecialConverter` for STM32L0 temperature
- feat: stm32/adc: add triggers

I2C:
- fix: stm32/i2c v2: reset peripheral on BERR/ARLO in all paths (async DMA, blocking slave, blocking master)
- fix: stm32/i2c v2: Fix async slave by using DMA completion instead of TC flag for buffer-full detection
- change: stm32/i2c v2: slave `respond_to_write` and `respond_to_read` now return actual bytes transferred instead of buffer size (breaking change, matching v1 behavior)
- fix: stm32/i2c v1: `write_read` was losing last write byte before RESTART due to not waiting for BTF
- fix: stm32/i2c v1: slave: async `respond_to_write` and `respond_to_read` now return actual bytes transferred instead of buffer size

I2S:
- fix: stm32/i2s: fix frame misalignment after DMA ring buffer overrun recovery by adding alignment support to `ReadableDmaRingBuffer`
- fix: stm32/i2s: defer I2SE enable from constructor to `start()` for proper slave frame synchronization
- fix: stm32/i2s: Use correct PLLI2S clock source for STM32F2 and STM32F7 instead of APB clock
- fix: stm32/spi-i2s: Add dedicated I2sSdPin trait for I2S data pins to unlock previously unavailable I2S pin configurations
- feat: stm32/i2s: add `new_rxonly_nomck` and `new_full_duplex_nomck` constructors for use without master clock (e.g. slave mode)
- feat: add I2S to STM32G4 except G414

QEI:
- feat: stm32/qei: add counter reset
- feat: stm32/qei: add auto reload config

DAC:
- feat: stm32/dac: add sawtooth waveform for G4
- feat: stm32/dac: add HRTIM DAC triggers
- feat: stm32/dac: type-erase DAC
- feat: stm32/dac: add trigger trait impl
- feat: stm32/dac: add DAC v9 (STM32C5) support
- feat: stm32/dac: add DAC g5 (STM32G5) support

OPAMP:
- feat: stm32/opamp: allow VINM0 as bias input

New peripheral drivers:
- feat: stm32: add WWDG (window watchdog) driver
- feat: stm32: add COMP (Comparator) driver for STM32WBA/U5

DMA:
- feat: stm32/dma: add memory-to-memory transfers for BDMA/GPDMA
- feat: stm32/dma: add MDMA support for H7
- feat: stm32/dma: add `set_alignment` pass-through to GPDMA `ReadableRingBuffer`
- fix: stm32/xspi: fix DMA

Flash:
- feat: stm32/flash: add async support for L4
- feat: stm32/flash: add async support for G0/G4
- feat: stm32: support flash base address remapping

FDCAN:
- fix: stm32/fdcan: disable RCC when refcount reaches 0
- fix: stm32/fdcan: avoid ISR spin on persistent bus errors
- fix: stm32/fdcan: drain all RX FIFO frames per interrupt in buffered mode
- change: stm32/can: remove `BusOFF`, `BusPassive`, `BusWarning` from bus error enum (breaking change)

GPIO/EXTI:
- feat: stm32/gpio,exti: add `from_flex`/`from_input` constructors for `Input` and `ExtiInput`

SPI:
- fix: stm32/spi: wait for TXE/BSY before disabling SPE

Timer:
- feat: stm32/timer: add `set_period`, improve PSC/ARR calculation
- change: stm32/timer/input_capture: use timer word size for all outputs

HRTIM:
- change: stm32: Change HRTIM implementation to use stm32-hrtim driver for G474/484 and F334
- feat: stm32/hrtim: add master timer

SDMMC:
- fix: stm32/sdmmc: add WFE support

Crypto (WBA):
- feat: stm32/wba: add AES, SAES, and PKA cryptographic drivers
- feat: stm32/aes: add GMAC and CCM cipher modes
- fix: stm32/aes: fix CBC/CTR cipher modes to match ST HAL behavior
- fix: stm32/saes: fix multiple bugs in SAES driver for saes_v1a peripheral
- feat: stm32/pka: add full ECC support with ECDSA sign/verify and ECDH
- feat: stm32/pka: add Montgomery, arithmetic, and RSA operations

Low-power:
- feat: stm32/low-power: add WBA STOP mode support
- feat: stm32/low-power: add STM32WLEx LPTIM time driver
- feat: stm32/low-power: add STM32WL5x dual-core support

STM32F1:
- feat: stm32f1: add config option to remap JTAG pins

STM32N6:
- feat: stm32n6: add PLL3/4 support, configure all ICs and clock multiplexer
- feat: stm32n6: add LTDC support
- feat: stm32n6: rewrite RISAF access from raw pointer to PAC
- feat: stm32n6: implement ClockCalculations for IC1 and IC2

STM32H7RS:
- feat: stm32h7rs: add SYSCFG control for internal flash config
- feat: stm32h7rs: enable PLL2 S/T channels

QSPI:
- feat: stm32/xspi: add Hexadeca-SPI method for dual DQS pins

SMI:
- feat: stm32: expose `smi::Instance` publicly

RCC:
- fix: stm32/rcc: allow linker to optimize out expensive PLL init functions in binaries where the PLL is not used (e.g. most bootloaders)
- fix: stm32/bkpsram: Fix unsound Backup SRAM API (breaking change)

USB:
- fix: don't put USB pins into alternate mode on chips where USB is an additional function

Misc:
- change: `gpio-init-analog` is now a non-default feature
- fix: stm32/rng: panic if RNG clock not set

- Upgrade embassy-sync to 0.8.0
- Upgrade embassy-embedded-hal to 0.6.0
- Upgrade embassy-usb-synopsys-otg to 0.3.2
- Upgrade embassy-executor to 0.10.0
- Upgrade cyw43 to 0.7.0

## 0.5.0 - 2026-01-04
- Add `receive_waveform` method in `InputCapture`, allowing asynchronous input capture with DMA.
- fix: stm32: GPDMA driver reset ignored during channel configuration
- fix: stm32: SPI driver SSOE and SSM manegment, add `nss_output_disable` to SPI Config
- change: stm32: use typelevel timer type to allow dma for 32 bit timers
- fix: fix incorrect handling of split interrupts in timer driver
- feat: allow granular stop for regular usart
- feat: Add continuous waveform method to SimplePWM
- change: remove waveform timer method
- change: low power: store stop mode for dma channels
- fix: Fixed ADC4 enable() for WBA
- feat: allow use of anyadcchannel for adc4
- fix: fix incorrect logic for buffered usart transmission complete.
- feat: add poll_for methods to exti
- feat: implement stop for stm32wb.
- change: rework hsem and add HIL test for some chips.
- change: stm32/eth: ethernet no longer has a hard dependency on station management, and station management can be used independently ([#4871](https://github.com/embassy-rs/embassy/pull/4871))
- feat: allow embassy_executor::main for low power
- feat: Add waveform methods to ComplementaryPwm
- fix: Avoid generating timer update events when updating the frequency ([#4890](https://github.com/embassy-rs/embassy/pull/4890))
- chore: cleanup low-power add time
- fix: Allow setting SAI peripheral `frame_length` to `256`
- fix: stm32/i2c fix busy waiting on BUSY flag in v2
- fix: flash erase on dual-bank STM32Gxxx
- feat: Add support for STM32N657X0
- feat: timer: Add 32-bit timer support to SimplePwm waveform_up method following waveform pattern ([#4717](https://github.com/embassy-rs/embassy/pull/4717))
- feat: Add support for injected ADC measurements for g4 ([#4840](https://github.com/embassy-rs/embassy/pull/4840))
- feat: Implement into_ring_buffered for g4 ([#4840](https://github.com/embassy-rs/embassy/pull/4840))
- feat: Add support for 13-bit address and 16-bit data SDRAM chips
- feat: stm32/hrtim add new_chx_with_config to provide pin configuration
- fix flash erase on L4 & L5
- fix: Fixed STM32H5 builds requiring time feature
- feat: Derive Clone, Copy for QSPI Config
- fix: stm32/i2c in master mode (blocking): subsequent transmissions failed after a NACK was received
- feat: stm32/timer: add set_polarity functions for main and complementary outputs in complementary_pwm
- Add I2S support for STM32F1, STM32C0, STM32F0, STM32F3, STM32F7, STM32G0, STM32WL, STM32H5, STM32H7RS
- fix: STM32: Prevent dropped DacChannel from disabling Dac peripheral if another DacChannel is still in scope ([#4577](https://github.com/embassy-rs/embassy/pull/4577))
- feat: Added support for more OctoSPI configurations (e.g. APS6408 RAM) ([#4581](https://github.com/embassy-rs/embassy/pull/4581))
- fix: stm32/usart: fix bug with blocking flush in buffered uart ([#4648](https://github.com/embassy-rs/embassy/pull/4648))
- fix: stm32/(ospi/hspi/xspi): Fix the alternate bytes register config sticking around for subsequent writes
- feat: Configurable gpio speed for QSPI
- feat: derive Clone, Copy and defmt::Format for all *SPI-related configs
- fix: handle address and data-length errors in OSPI
- feat: Allow OSPI/HSPI/XSPI DMA writes larger than 64kB using chunking
- feat: More ADC enums for g0 PAC, API change for oversampling, allow separate sample times
- feat: Add USB CRS sync support for STM32C071
- fix: RTC register definition for STM32L4P5 and L4Q5 as they use v3 register map.
- fix: Cut down the capabilities of the STM32L412 and L422 RTC as those are missing binary timer mode and underflow interrupt.
- fix: Allow configuration of the internal pull up/down resistors on the pins for the Qei peripheral, as well as the Qei decoder mode.
- feat: stm32/rcc/mco: Added support for IO driver strength when using Master Clock Out IO. This changes signature on Mco::new taking a McoConfig struct ([#4679](https://github.com/embassy-rs/embassy/pull/4679))
- feat: derive Clone, Copy and defmt::Format for all SPI-related configs
- feat: stm32/usart: add `eager_reads` option to control if buffered readers return as soon as possible or after more data is available ([#4668](https://github.com/embassy-rs/embassy/pull/4668))
- feat: stm32/usart: add `de_assertion_time` and `de_deassertion_time` config options
- change: stm32/uart: BufferedUartRx now returns all available bytes from the internal buffer
- fix: Properly set the transfer size for OSPI/HSPI/XSPI transfers with word sizes other than 8 bits.
- fix: stm32/adc: Calculate the ADC prescaler in a way that it allows for the max frequency to be reached
- fix: Prevent a HardFault crash on STM32H5 devices by changing `uid()` to return `[u8; 12]` by value instead of a reference. (Fixes #2696)
- change: timer: added output compare values
- feat: timer: add ability to set master mode
- fix: sdmmc: don't wait for DBCKEND flag on sdmmc_v2 devices as it never fires (Fixes #4723)
- fix: usart: fix race condition in ringbuffered usart
- feat: Add backup_sram::init() for H5 devices to access BKPSRAM
- feat: stm32/i2c v1: Add I2C MultiMaster (Slave) support
- feat: stm32/i2c v2: Add transaction() and blocking_transaction() methods with contract-compliant operation merging
- feat: stm32/fdcan: add ability to control automatic recovery from bus off ([#4821](https://github.com/embassy-rs/embassy/pull/4821))
- low-power: update rtc api to allow reconfig
- adc: consolidate ringbuffer
- feat: Added RTC low-power support for STM32WLEx ([#4716](https://github.com/embassy-rs/embassy/pull/4716))
- feat: Added low-power support for STM32WL5x ([#5108](https://github.com/embassy-rs/embassy/pull/5108))
- fix: Correct STM32WBA VREFBUFTRIM values
- low_power: remove stop_with rtc and initialize in init if low-power feature enabled.
- feat: stm32/dsi support zero parameter commands in `write_cmd` ([#4847](https://github.com/embassy-rs/embassy/pull/4847))
- feat: stm32/spi: added support for slave mode ([#4388](https://github.com/embassy-rs/embassy/pull/4388))
- chore: Updated stm32-metapac and stm32-data dependencies
- adc: reogranize and cleanup somewhat. require sample_time to be passed on conversion
- fix: stm32/i2c v2 slave: prevent misaligned reads, error false positives, and incorrect counts of bytes read/written
- feat: add flash support for c0 family ([#4874](https://github.com/embassy-rs/embassy/pull/4874))
- fix: fixing channel numbers on vbat and vddcore for adc on adc
- adc: adding disable to vbat
- feat: stm32/flash: add async support for h7 family
- feat: exti brought in line with other drivers' interrupt rebinding system ([#4922](https://github.com/embassy-rs/embassy/pull/4922))
- removal: ExtiInput no longer accepts AnyPin/AnyChannel; AnyChannel removed entirely
- fix: build script ensures EXTI2_TSC is listed as the IRQ of EXTI2 even if the PAC doesn't
- feat: stm32/lcd: added implementation
- change: add error messages to can timing calculations ([#4961](https://github.com/embassy-rs/embassy/pull/4961))
- feat: stm32/spi bidirectional mode
- fix: stm32/i2c v2: add stop flag on stop received
- stm32: Add blocking_listen for blocking I2C driver
- fix: stm32l47*/stm32l48* adc analog pin setup
- fix: keep stm32/sai: make NODIV independent of MCKDIV
- fix: Source system clock from MSIS before (de)configuring PLLs on STM32U5
- feat: adc: allow DMA reads to loop through enabled channels
- chore: update to embedded-io 0.7

## 0.4.0 - 2025-08-26

- feat: stm32/sai: make NODIV independent of MCKDIV
- fix: stm32/sai: fix WB MCKDIV
- fix: stm32/i2c: pull-down was enabled instead of pull-none when no internal pull-up was needed.
- feat: Improve blocking hash speed
- fix: Fix vrefbuf building with log feature
- fix: Fix performing a hash after performing a hmac
- chore: Updated stm32-metapac and stm32-data dependencies
- feat: stm32/adc/v3: allow DMA reads to loop through enable channels
- fix: Fix XSPI not disabling alternate bytes when they were previously enabled
- feat: stm32/adc/v3: added support for Continuous DMA configuration
- fix: Fix stm32h7rs init when using external flash via XSPI
- feat: Add Adc::new_with_clock() to configure analog clock
- feat: Add GPDMA linked-list + ringbuffer support ([#3923](https://github.com/embassy-rs/embassy/pull/3923))
- feat: Added support for STM32F1 peripheral pin remapping (AFIO) ([#4430](https://github.com/embassy-rs/embassy/pull/4430))

## 0.3.0 - 2025-08-12

- feat: Added VREFBUF voltage reference buffer driver ([#4524](https://github.com/embassy-rs/embassy/pull/4524))
- feat: Added complementary PWM idle-state control methods ([#4522](https://github.com/embassy-rs/embassy/pull/4522))
- feat: Added hardware oversampling support for ADC v3 ([#4279](https://github.com/embassy-rs/embassy/pull/4279))
- feat: Added ADC4 support for STM32WBA devices
- feat: Added USB OTG HS support for STM32WBA devices
- feat: Added STM32C071 and STM32C051 RCC support
- feat: Added PWM pin configuration options for different GPIO modes
- feat: Added RTC low-power support for STM32WBA65 ([#4418](https://github.com/embassy-rs/embassy/pull/4418))
- feat: Added eMMC support for SDMMC
- feat: Added auto-calibration for MSI frequencies on U5 devices ([#4313](https://github.com/embassy-rs/embassy/pull/4313))
- feat: Added DAC::new_unbuffered method ([#4183](https://github.com/embassy-rs/embassy/pull/4183))
- feat: Added helper methods for low-power interrupt timer ([#4305](https://github.com/embassy-rs/embassy/pull/4305))
- feat: Added ADC v1 analog watchdog implementation ([#4330](https://github.com/embassy-rs/embassy/pull/4330))
- feat: Added OPAMP RCC initialization ([#4358](https://github.com/embassy-rs/embassy/pull/4358))
- feat: Added const constructors for RCC Config structs ([#4231](https://github.com/embassy-rs/embassy/pull/4231))
- feat: Added FDCAN/BXCAN RAII instance counters ([#4272](https://github.com/embassy-rs/embassy/pull/4272))
- fix: Fixed I2C slave blocking read/write support ([#4454](https://github.com/embassy-rs/embassy/pull/4454))
- fix: Fixed STM32WBA VDDIO2 configuration ([#4424](https://github.com/embassy-rs/embassy/pull/4424))
- fix: Fixed timer break input 2 trait naming
- fix: Fixed dead-time computation in complementary PWM
- fix: Fixed get_max_duty off-by-one error for center-aligned mode ([#4302](https://github.com/embassy-rs/embassy/pull/4302))
- fix: Fixed STM32C09x build issues
- fix: Fixed STM32G0B0 build issues
- fix: Fixed HSEM CPUID detection and added missing RCC initialization ([#4324](https://github.com/embassy-rs/embassy/pull/4324))
- fix: Enable autoreload preload for complementary PWM ([#4303](https://github.com/embassy-rs/embassy/pull/4303))
- fix: Fixed DMA packing/unpacking functionality
- fix: Added missing fence on BDMA start operations
- fix: Improve error handling for I2C v2 NACK conditions
- fix: Renamed frequency parameters for consistency (freq -> frequency)
- chore: Updated stm32-metapac and stm32-data dependencies
- chore: Modify BufferedUart initialization to take pins before interrupts ([#3983](https://github.com/embassy-rs/embassy/pull/3983))
- feat: Added a 'single-bank' and a 'dual-bank' feature so chips with configurable flash bank setups are be supported in embassy ([#4125](https://github.com/embassy-rs/embassy/pull/4125))
- feat: Add automatic setting of remap bits when using alternate DMA channels on STM32F0 and STM32F3 devices ([#3653](https://github.com/embassy-rs/embassy/pull/3653))

## 0.2.0 - 2025-01-10

Starting 2025 strong with a release packed with new, exciting good stuff! 🚀

### New chips

This release adds support for many newly-released STM32 chips.

- STM32H7[RS] "bootflash line" ([#2898](https://github.com/embassy-rs/embassy/pull/2898))
- STM32U0 ([#2809](https://github.com/embassy-rs/embassy/pull/2809) [#2813](https://github.com/embassy-rs/embassy/pull/2813))
- STM32H5[23] ([#2892](https://github.com/embassy-rs/embassy/pull/2892))
- STM32U5[FG] ([#2892](https://github.com/embassy-rs/embassy/pull/2892))
- STM32WBA5[045] ([#2892](https://github.com/embassy-rs/embassy/pull/2892))

### Simpler APIs with less generics

Many HAL APIs have been simplified thanks to reducing the amount of generic parameters. This helps with creating arrays of pins or peripherals, and for calling the same code with different pins/peripherals without incurring in code size penalties d

For GPIO, the pins have been eliminated. `Output<'_, PA4>` is now `Output<'_>`.

For peripherals, both pins and DMA channels have been eliminated. Peripherals now have a "mode" generic param that specifies whether it's capable of async operation. For example, `I2c<'_, I2C2, NoDma, NoDma>` is now `I2c<'_, Blocking>` and `I2c<'_, I2C2, DMA2_CH1, DMA2_CH2>` is now `I2c<'_, Async>`.

- Removed DMA channel generic params for UART ([#2821](https://github.com/embassy-rs/embassy/pull/2821)), I2C ([#2820](https://github.com/embassy-rs/embassy/pull/2820)), SPI ([#2819](https://github.com/embassy-rs/embassy/pull/2819)), QSPI ([#2982](https://github.com/embassy-rs/embassy/pull/2982)), OSPI ([#2941](https://github.com/embassy-rs/embassy/pull/2941)).
- Removed peripheral generic params for GPIO ([#2471](https://github.com/embassy-rs/embassy/pull/2471)), UART ([#2836](https://github.com/embassy-rs/embassy/pull/2836)), I2C ([#2974](https://github.com/embassy-rs/embassy/pull/2974)), SPI ([#2835](https://github.com/embassy-rs/embassy/pull/2835))
- Remove generics in CAN ([#3012](https://github.com/embassy-rs/embassy/pull/3012), [#3020](https://github.com/embassy-rs/embassy/pull/3020), [#3032](https://github.com/embassy-rs/embassy/pull/3032), [#3033](https://github.com/embassy-rs/embassy/pull/3033))

### More complete and consistent RCC

RCC support has been vastly expanded and improved.
- The API is now consistent across all STM32 families. Previously in some families you'd configure the desired target frequencies for `sysclk` and the buses and `embassy-stm32` would try to calculate dividers and muxes to hit them as close as possible. This has proved to be intractable in the general case and hard to extend to more exotic RCC configurations. So, we have standardized on an API where the user specifies the settings for dividers and muxes directly. It's lower level but gices more control to the user, supports all edge case exotic configurations, and makes it easier to translate a configuration from the STM32CubeMX tool. ([Tracking issue](https://github.com/embassy-rs/embassy/issues/2515). [#2624](https://github.com/embassy-rs/embassy/pull/2624). F0, F1 [#2564](https://github.com/embassy-rs/embassy/pull/2564), F3 [#2560](https://github.com/embassy-rs/embassy/pull/2560), U5 [#2617](https://github.com/embassy-rs/embassy/pull/2617), [#3514](https://github.com/embassy-rs/embassy/pull/3514), [#3513](https://github.com/embassy-rs/embassy/pull/3513), G4 [#2579](https://github.com/embassy-rs/embassy/pull/2579), [#2618](https://github.com/embassy-rs/embassy/pull/2618), WBA [#2520](https://github.com/embassy-rs/embassy/pull/2520), G0, C0 ([#2656](https://github.com/embassy-rs/embassy/pull/2656)).
- Added support for configuring all per-peripheral clock muxes (CCIPRx, DCKCFGRx registers) in `config.rcc.mux`. This was previously handled in an ad-hoc way in some drivers (e.g. USB) and not at all in others (causing e.g. wrong SPI frequency) ([#2521](https://github.com/embassy-rs/embassy/pull/2521), [#2583](https://github.com/embassy-rs/embassy/pull/2583), [#2634](https://github.com/embassy-rs/embassy/pull/2634), [#2626](https://github.com/embassy-rs/embassy/pull/2626), [#2815](https://github.com/embassy-rs/embassy/pull/2815), [#2517](https://github.com/embassy-rs/embassy/pull/2517)).
- Switch to a safe configuration before configuring RCC. This helps avoid crashes when RCC has been already configured previously (for example by a bootloader). (F2, F4, F7 [#2829](https://github.com/embassy-rs/embassy/pull/2829), C0, F0, F1, F3, G0, G4, H5, H7[#3008](https://github.com/embassy-rs/embassy/pull/3008))
- Some new nice features:
    - Expose RCC enable and disable in public API. ([#2807](https://github.com/embassy-rs/embassy/pull/2807))
    - Add `unchecked-overclocking` feature that disables all asserts, allowing running RCC out of spec. ([#3574](https://github.com/embassy-rs/embassy/pull/3574))
- Many fixes:
    - Workaround H5 errata that accidentally clears RAM on backup domain reset. ([#2616](https://github.com/embassy-rs/embassy/pull/2616))
    - Reset RTC on L0 ([#2597](https://github.com/embassy-rs/embassy/pull/2597))
    - Fix H7 to use correct unit in vco clock check ([#2537](https://github.com/embassy-rs/embassy/pull/2537))
    - Fix incorrect D1CPRE max for STM32H7 RM0468 ([#2518](https://github.com/embassy-rs/embassy/pull/2518))
    - WBA's high speed external clock has to run at 32 MHz ([#2511](https://github.com/embassy-rs/embassy/pull/2511))
    - Take into account clock propagation delay to peripherals after enabling a clock. ([#2677](https://github.com/embassy-rs/embassy/pull/2677))
    - Fix crash caused by using higher MSI range as sysclk on STM32WL ([#2786](https://github.com/embassy-rs/embassy/pull/2786))
    - fix using HSI48 as SYSCLK on F0 devices with CRS ([#3652](https://github.com/embassy-rs/embassy/pull/3652))
    - compute LSE and LSI frequency for STM32L and STM32U0 series ([#3554](https://github.com/embassy-rs/embassy/pull/3554))
    - Add support for LSESYS, used to pass LSE clock to peripherals ([#3518](https://github.com/embassy-rs/embassy/pull/3518))
    - H5: LSE low drive mode is not functional ([#2738](https://github.com/embassy-rs/embassy/pull/2738))

### New peripheral drivers

- Dual-core support. First core initializes RCC and writes a struct into shared memory that the second core uses, ensuring no conflicts. ([#3158](https://github.com/embassy-rs/embassy/pull/3158), [#3263](https://github.com/embassy-rs/embassy/pull/3263), [#3687](https://github.com/embassy-rs/embassy/pull/3687))
- USB Type-C/USB Power Delivery Interface (UCPD) ([#2652](https://github.com/embassy-rs/embassy/pull/2652), [#2683](https://github.com/embassy-rs/embassy/pull/2683), [#2701](https://github.com/embassy-rs/embassy/pull/2701), [#2925](https://github.com/embassy-rs/embassy/pull/2925), [#3084](https://github.com/embassy-rs/embassy/pull/3084), [#3271](https://github.com/embassy-rs/embassy/pull/3271), [#3678](https://github.com/embassy-rs/embassy/pull/3678), [#3714](https://github.com/embassy-rs/embassy/pull/3714))
- Touch sensing controller (TSC) ([#2853](https://github.com/embassy-rs/embassy/pull/2853), [#3111](https://github.com/embassy-rs/embassy/pull/3111), [#3163](https://github.com/embassy-rs/embassy/pull/3163), [#3274](https://github.com/embassy-rs/embassy/pull/3274))
- Display Serial Interface (DSI) [#2903](https://github.com/embassy-rs/embassy/pull/2903), ([#3082](https://github.com/embassy-rs/embassy/pull/3082))
- LCD/TFT Display Controller (LTDC) ([#3126](https://github.com/embassy-rs/embassy/pull/3126), [#3458](https://github.com/embassy-rs/embassy/pull/3458))
- SPDIF receiver (SPDIFRX) ([#3280](https://github.com/embassy-rs/embassy/pull/3280))
- CORDIC math accelerator ([#2697](https://github.com/embassy-rs/embassy/pull/2697))
- Digital Temperature Sensor (DTS) ([#3717](https://github.com/embassy-rs/embassy/pull/3717))
- HMAC accelerator ([#2565](https://github.com/embassy-rs/embassy/pull/2565))
- Hash accelerator ([#2528](https://github.com/embassy-rs/embassy/pull/2528))
- Crypto accelerator ([#2619](https://github.com/embassy-rs/embassy/pull/2619), [#2691](https://github.com/embassy-rs/embassy/pull/2691))
- Semaphore (HSEM) ([#2777](https://github.com/embassy-rs/embassy/pull/2777), [#3161](https://github.com/embassy-rs/embassy/pull/3161))

### Improvements to existing drivers

GPIO:
- Generate singletons only for pins that actually exist. ([#3738](https://github.com/embassy-rs/embassy/pull/3738))
- Add `set_as_analog` to Flex ([#3017](https://github.com/embassy-rs/embassy/pull/3017))
- Add `embedded-hal` v0.2 `InputPin` impls for `OutputOpenDrain`. ([#2716](https://github.com/embassy-rs/embassy/pull/2716))
- Add a config option to make the VDDIO2 supply line valid ([#2737](https://github.com/embassy-rs/embassy/pull/2737))
- Refactor AfType ([#3031](https://github.com/embassy-rs/embassy/pull/3031))
- Gpiov1: Do not call set_speed for AFType::Input ([#2996](https://github.com/embassy-rs/embassy/pull/2996))

UART:
- Add embedded-io impls ([#2739](https://github.com/embassy-rs/embassy/pull/2739))
- Add support for changing baud rate ([#3512](https://github.com/embassy-rs/embassy/pull/3512))
- Add split_ref ([#3500](https://github.com/embassy-rs/embassy/pull/3500))
- Add data bit selection ([#3595](https://github.com/embassy-rs/embassy/pull/3595))
- Add RX Pull configuration option ([#3415](https://github.com/embassy-rs/embassy/pull/3415))
- Add async flush ([#3379](https://github.com/embassy-rs/embassy/pull/3379))
- Add support for sending breaks ([#3286](https://github.com/embassy-rs/embassy/pull/3286))
- Disconnect pins on drop ([#3006](https://github.com/embassy-rs/embassy/pull/3006))
- Half-duplex improvements
    - Add half-duplex for all USART versions ([#2833](https://github.com/embassy-rs/embassy/pull/2833))
    - configurable readback for half-duplex. ([#3679](https://github.com/embassy-rs/embassy/pull/3679))
    - Convert uart half_duplex to use user configurable IO ([#3233](https://github.com/embassy-rs/embassy/pull/3233))
    - Fix uart::flush with FIFO at Half-Duplex mode ([#2895](https://github.com/embassy-rs/embassy/pull/2895))
    - Fix Half-Duplex sequential reads and writes ([#3089](https://github.com/embassy-rs/embassy/pull/3089))
    - disable transmitter during during half-duplex flush ([#3299](https://github.com/embassy-rs/embassy/pull/3299))
- Buffered UART improvements
    - Add embedded-io ReadReady impls ([#3179](https://github.com/embassy-rs/embassy/pull/3179), [#3451](https://github.com/embassy-rs/embassy/pull/3451))
    - Add constructors for RS485 ([#3441](https://github.com/embassy-rs/embassy/pull/3441))
    - Fix RingBufferedUartRx hard-resetting DMA after initial error ([#3356](https://github.com/embassy-rs/embassy/pull/3356))
    - Don't teardown during reconfigure ([#2989](https://github.com/embassy-rs/embassy/pull/2989))
    - Wake receive task for each received byte ([#2722](https://github.com/embassy-rs/embassy/pull/2722))
    - Fix dma and idle line detection in ringbuffereduartrx ([#3319](https://github.com/embassy-rs/embassy/pull/3319))

SPI:
- Add MISO pullup configuration option ([#2943](https://github.com/embassy-rs/embassy/pull/2943))
- Add slew rate configuration options ([#3669](https://github.com/embassy-rs/embassy/pull/3669))
- Fix blocking_write on nosck spi. ([#3035](https://github.com/embassy-rs/embassy/pull/3035))
- Restrict txonly_nosck to SPIv1, it hangs in other versions. ([#3028](https://github.com/embassy-rs/embassy/pull/3028))
- Fix non-u8 word sizes. ([#3363](https://github.com/embassy-rs/embassy/pull/3363))
- Issue correct DMA word length when reading to prevent hang. ([#3362](https://github.com/embassy-rs/embassy/pull/3362))
- Add proper rxonly support for spi_v3 and force tx dma stream requirements. ([#3007](https://github.com/embassy-rs/embassy/pull/3007))

I2C:
- Implement asynchronous transactions ([#2742](https://github.com/embassy-rs/embassy/pull/2742))
- Implement blocking transactions ([#2713](https://github.com/embassy-rs/embassy/pull/2713))
- Disconnect pins on drop ([#3006](https://github.com/embassy-rs/embassy/pull/3006))
- Ensure bus is free before master-write operation ([#3104](https://github.com/embassy-rs/embassy/pull/3104))
- Add workaround for STM32 i2cv1 errata ([#2887](https://github.com/embassy-rs/embassy/pull/2887))
- Fix disabling pullup accidentally enabling pulldown ([#3410](https://github.com/embassy-rs/embassy/pull/3410))

Flash:
- Add L5 support ([#3423](https://github.com/embassy-rs/embassy/pull/3423))
- Add H5 support ([#3305](https://github.com/embassy-rs/embassy/pull/3305))
- add F2 support ([#3303](https://github.com/embassy-rs/embassy/pull/3303))
- Add U5 support ([#2591](https://github.com/embassy-rs/embassy/pull/2591), [#2792](https://github.com/embassy-rs/embassy/pull/2792))
- Add H50x support ([#2600](https://github.com/embassy-rs/embassy/pull/2600), [#2808](https://github.com/embassy-rs/embassy/pull/2808))
- Fix flash erase on F3 ([#3744](https://github.com/embassy-rs/embassy/pull/3744))
- Support G0 second flash bank ([#3711](https://github.com/embassy-rs/embassy/pull/3711))
- F1, F3: wait for BSY flag to clear before flashing ([#3217](https://github.com/embassy-rs/embassy/pull/3217))
- H7: enhance resilience to program sequence errors (pgserr) ([#2539](https://github.com/embassy-rs/embassy/pull/2539))

ADC:
- Add `AnyAdcChannel` type. You can obtain it from a pin with `.degrade_adc()`. Useful for making arrays of ADC pins. ([#2985](https://github.com/embassy-rs/embassy/pull/2985))
- Add L0 support ([#2544](https://github.com/embassy-rs/embassy/pull/2544))
- Add U5 support ([#3688](https://github.com/embassy-rs/embassy/pull/3688))
- Add H5 support ([#2613](https://github.com/embassy-rs/embassy/pull/2613), [#3557](https://github.com/embassy-rs/embassy/pull/3557))
- Add G4 async support ([#3566](https://github.com/embassy-rs/embassy/pull/3566))
- Add G4 support for calibrating differential inputs ([#3735](https://github.com/embassy-rs/embassy/pull/3735))
- Add oversampling and differential support for G4 ([#3169](https://github.com/embassy-rs/embassy/pull/3169))
- Add DMA support for ADC v2 ([#3116](https://github.com/embassy-rs/embassy/pull/3116))
- Add DMA support for ADC v3 and v4 ([#3128](https://github.com/embassy-rs/embassy/pull/3128))
- Unify naming `blocking_read` for blocking, `read` for async. ([#3148](https://github.com/embassy-rs/embassy/pull/3148))
- Fix channel count for the STM32G4 ADCs. ([#2828](https://github.com/embassy-rs/embassy/pull/2828))
- Fix blocking_delay_us() overflowing when sys freq is high ([#2825](https://github.com/embassy-rs/embassy/pull/2825))
- Remove need for taking a `Delay` impl. ([#2797](https://github.com/embassy-rs/embassy/pull/2797))
- H5: set OR.OP0 to 1 when ADCx_INP0 is selected, per RM ([#2776](https://github.com/embassy-rs/embassy/pull/2776))
- Add oversampling support ([#3124](https://github.com/embassy-rs/embassy/pull/3124))
- Adc averaging support for ADC v4. ([#3110](https://github.com/embassy-rs/embassy/pull/3110))
- F2 ADC fixes ([#2513](https://github.com/embassy-rs/embassy/pull/2513))

DAC:
- Fix new_internal not setting mode as documented ([#2886](https://github.com/embassy-rs/embassy/pull/2886))

OPAMP:
- Add missing opamp external outputs for STM32G4 ([#3636](https://github.com/embassy-rs/embassy/pull/3636))
- Add extra lifetime to opamp-using structs ([#3207](https://github.com/embassy-rs/embassy/pull/3207))
- Make OpAmp usable in follower configuration for internal DAC channel ([#3021](https://github.com/embassy-rs/embassy/pull/3021))

CAN:
- Add FDCAN support. ([#2475](https://github.com/embassy-rs/embassy/pull/2475), [#2571](https://github.com/embassy-rs/embassy/pull/2571), [#2623](https://github.com/embassy-rs/embassy/pull/2623), [#2631](https://github.com/embassy-rs/embassy/pull/2631), [#2635](https://github.com/embassy-rs/embassy/pull/2635), [#2637](https://github.com/embassy-rs/embassy/pull/2637), [#2645](https://github.com/embassy-rs/embassy/pull/2645), [#2647](https://github.com/embassy-rs/embassy/pull/2647), [#2658](https://github.com/embassy-rs/embassy/pull/2658), [#2703](https://github.com/embassy-rs/embassy/pull/2703), [#3364](https://github.com/embassy-rs/embassy/pull/3364))
- Simplify BXCAN API, make BXCAN and FDCAN APIs consistent. ([#2760](https://github.com/embassy-rs/embassy/pull/2760), [#2693](https://github.com/embassy-rs/embassy/pull/2693), [#2744](https://github.com/embassy-rs/embassy/pull/2744))
- Add buffered mode support ([#2588](https://github.com/embassy-rs/embassy/pull/2588))
- Add support for modifying the receiver filters from `BufferedCan`, `CanRx`, and `BufferedCanRx` ([#3733](https://github.com/embassy-rs/embassy/pull/3733))
- Add support for optional FIFO scheduling for outgoing frames ([#2988](https://github.com/embassy-rs/embassy/pull/2988))
- fdcan: Properties for common runtime get/set operations ([#2840](https://github.com/embassy-rs/embassy/pull/2840))
- fdcan: implement bus-off recovery ([#2832](https://github.com/embassy-rs/embassy/pull/2832))
- Add BXCAN sleep/wakeup functionality ([#2854](https://github.com/embassy-rs/embassy/pull/2854))
- Fix BXCAN hangs ([#3468](https://github.com/embassy-rs/embassy/pull/3468))
- add RTR flag if it is remote frame ([#3421](https://github.com/embassy-rs/embassy/pull/3421))
- Fix log storm when no CAN is connected ([#3284](https://github.com/embassy-rs/embassy/pull/3284))
- Fix error handling ([#2850](https://github.com/embassy-rs/embassy/pull/2850))
- Give CAN a kick when writing into TX buffer via sender. ([#2646](https://github.com/embassy-rs/embassy/pull/2646))
- Preseve the RTR flag in messages. ([#2745](https://github.com/embassy-rs/embassy/pull/2745))

FMC:
- Add 13bit address sdram constructors ([#3189](https://github.com/embassy-rs/embassy/pull/3189))

xSPI:
- Add OCTOSPI support ([#2672](https://github.com/embassy-rs/embassy/pull/2672))
- Add OCTOSPIM support ([#3102](https://github.com/embassy-rs/embassy/pull/3102))
- Add HEXADECASPI support ([#3667](https://github.com/embassy-rs/embassy/pull/3667))
- Add memory mapping support for QSPI ([#3725](https://github.com/embassy-rs/embassy/pull/3725))
- Add memory mapping support for OCTOSPI ([#3456](https://github.com/embassy-rs/embassy/pull/3456))
- Add async support for QSPI ([#3475](https://github.com/embassy-rs/embassy/pull/3475))
- Fix QSPI synchronous read operation hangs when FIFO is not full ([#3724](https://github.com/embassy-rs/embassy/pull/3724))
- Stick to `blocking_*` naming convention for QSPI, OSPI ([#3661](https://github.com/embassy-rs/embassy/pull/3661))

SDMMC:
- Add `block-device-driver` impl for use with `embedded-fatfs` ([#2607](https://github.com/embassy-rs/embassy/pull/2607))
- Allow cmd block to be passed in for sdmmc dma transfers ([#3188](https://github.com/embassy-rs/embassy/pull/3188))

ETH:
- Fix reception of multicast packets ([#3488](https://github.com/embassy-rs/embassy/pull/3488), [#3707](https://github.com/embassy-rs/embassy/pull/3707))
- Add support for executing custom SMI commands ([#3355](https://github.com/embassy-rs/embassy/pull/3355))
- Add support for MII interface ([#2465](https://github.com/embassy-rs/embassy/pull/2465))

USB:
- Assert correct clock on init. ([#2711](https://github.com/embassy-rs/embassy/pull/2711))
- Set PWR_CR2 USV on STM32L4 ([#2605](https://github.com/embassy-rs/embassy/pull/2605))
- USBD driver improvements:
    - Add ISO endpoint support ([#3314](https://github.com/embassy-rs/embassy/pull/3314))
    - Add support for L1. ([#2452](https://github.com/embassy-rs/embassy/pull/2452))
    - set USB initialization delay to 1µs ([#3700](https://github.com/embassy-rs/embassy/pull/3700))
- OTG driver improvements:
    - Add ISO endpoint support ([#3314](https://github.com/embassy-rs/embassy/pull/3314))
    - Add support for U595, U5A5 ([#3613](https://github.com/embassy-rs/embassy/pull/3613))
    - Add support for STM32H7R/S ([#3337](https://github.com/embassy-rs/embassy/pull/3337))
    - Add support for full-speed ULPI mode ([#3281](https://github.com/embassy-rs/embassy/pull/3281))
    - Make max EP count configurable ([#2881](https://github.com/embassy-rs/embassy/pull/2881))
    - fix corruption in CONTROL OUT transfers in stm32f4. ([#3565](https://github.com/embassy-rs/embassy/pull/3565))
    - Extract Synopsys USB OTG driver to a separate crate ([#2871](https://github.com/embassy-rs/embassy/pull/2871))
    - Add critical sections to avoid USB OTG corruption Errata ([#2823](https://github.com/embassy-rs/embassy/pull/2823))
    - Fix support for OTG_HS in FS mode. ([#2805](https://github.com/embassy-rs/embassy/pull/2805))

I2S:
- Add SPIv3 support. ([#2992](https://github.com/embassy-rs/embassy/pull/2992))
- Add full-duplex support. ([#2992](https://github.com/embassy-rs/embassy/pull/2992))
- Add I2S ringbuffered DMA support ([#3023](https://github.com/embassy-rs/embassy/pull/3023))
- Fix STM32F4 I2S clock calculations ([#3716](https://github.com/embassy-rs/embassy/pull/3716))

SAI:
- Add a function that waits for any SAI/ringbuffer write error ([#3545](https://github.com/embassy-rs/embassy/pull/3545))
- Disallow start without an initial write ([#3541](https://github.com/embassy-rs/embassy/pull/3541))
- Flush FIFO on init and disable ([#3538](https://github.com/embassy-rs/embassy/pull/3538))
- Fix MCKDIV for SAI v3/v4 ([#2710](https://github.com/embassy-rs/embassy/pull/2710))
- Pull down clock and data lines in receive mode ([#3326](https://github.com/embassy-rs/embassy/pull/3326))
- Add function to check if SAI is muted ([#3282](https://github.com/embassy-rs/embassy/pull/3282))

Low-power support:
- Update `embassy-executor` to v0.7.
- Add support for U0 ([#3556](https://github.com/embassy-rs/embassy/pull/3556))
- Add support for U5 ([#3496](https://github.com/embassy-rs/embassy/pull/3496))
- Add support for H5 ([#2877](https://github.com/embassy-rs/embassy/pull/2877))
- Add support for L4 ([#3213](https://github.com/embassy-rs/embassy/pull/3213))
- Fix low-power EXTI IRQ handler dropped edges ([#3404](https://github.com/embassy-rs/embassy/pull/3404))
- Fix alarms not triggering in some cases ([#3592](https://github.com/embassy-rs/embassy/pull/3592))

Timer:
- Add Input Capture high-level driver ([#2912](https://github.com/embassy-rs/embassy/pull/2912))
- Add PWM Input high-level driver ([#3014](https://github.com/embassy-rs/embassy/pull/3014))
- Add support for splitting `SimplePwm` into channels ([#3317](https://github.com/embassy-rs/embassy/pull/3317))
- Fix `SimplePwm` not enabling output pin in some stm32 families ([#2670](https://github.com/embassy-rs/embassy/pull/2670))
- Add LPTIM low-level driver. ([#3310](https://github.com/embassy-rs/embassy/pull/3310))
- Low-level TIM driver improvements:
    - Simplify traits, convert from trait methods to struct. ([#2728](https://github.com/embassy-rs/embassy/pull/2728))
    - Add `low_level::Timer::get_clock_frequency()` ([#2908](https://github.com/embassy-rs/embassy/pull/2908))
    - Fix 32bit timer off by one ARR error ([#2876](https://github.com/embassy-rs/embassy/pull/2876))
    - Avoid max_compare_value >= u16::MAX ([#3549](https://github.com/embassy-rs/embassy/pull/3549))

DMA:
- Add `AnyChannel` type. Similar to `AnyPin`, it allows representing any DMA channel at runtime without needing generics. ([#2606](https://github.com/embassy-rs/embassy/pull/2606))
, Add support for BDMA on H7 ([#2606](https://github.com/embassy-rs/embassy/pull/2606))
- Add async `stop()` function to BDMA, DMA ([#2757](https://github.com/embassy-rs/embassy/pull/2757))
- Add configuration option for DMA Request Priority ([#2680](https://github.com/embassy-rs/embassy/pull/2680))
- Rewrite DMA ringbuffers ([#3336](https://github.com/embassy-rs/embassy/pull/3336))
- Enable half transfer IRQ when constructing a ReadableDmaRingBuffer ([#3093](https://github.com/embassy-rs/embassy/pull/3093))
- Right-align `write_immediate()` in ring buffers ([#3588](https://github.com/embassy-rs/embassy/pull/3588))

`embassy-time` driver:
- Update to `embassy-time` v0.4, `embassy-time-driver` v0.2. ([#3593](https://github.com/embassy-rs/embassy/pull/3593))
- Change preference order of `time-driver-any` to pick less-featureful timers first. ([#2570](https://github.com/embassy-rs/embassy/pull/2570))
- Allow using more TIMx timers for the time driver  of TIM1 ([#2570](https://github.com/embassy-rs/embassy/pull/2570), [#2614](https://github.com/embassy-rs/embassy/pull/2614))
- Correctly gate `time` feature of embassy-embedded-hal in embassy-stm32 ([#3359](https://github.com/embassy-rs/embassy/pull/3359))
- adds timer-driver for tim21 and tim22 (on L0) ([#2450](https://github.com/embassy-rs/embassy/pull/2450))

WDG:
- Allow higher PSC value for iwdg_v3 ... ([#2628](https://github.com/embassy-rs/embassy/pull/2628))

Misc:
- Allow `bind_interrupts!` to accept conditional compilation attrs ([#3444](https://github.com/embassy-rs/embassy/pull/3444))

## 0.1.0 - 2024-01-12

First release.
