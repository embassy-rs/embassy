# embassy-asr

[Embassy](https://embassy.dev/) support for ASR microcontrollers.

This branch is the minimal ASR6601 bring-up: the time driver and a defmt
logging example. The full set of peripheral drivers lives on the `asr` branch.

## Current support

- ASR6601, verified against the official `tremo.svd` v1.6.2 and the ASR6601
  Reference Manual v1.5.0
- Peripheral ownership and type-level interrupt infrastructure
- `embassy-time` driver using LPTIM0 at 32,768 Hz from XO32K
  (`time-driver-lptim0`, enabled by default)
- Cortex-M thread executor support through `embassy-executor`
- `examples/asr6601`: defmt/RTT logging on the Ai-Thinker Ra-08H

## Documentation

- [API documentation](https://docs.embassy.dev/embassy-asr/)
- [Source](https://github.com/embassy-rs/embassy/tree/asr-min/embassy-asr)

## Time driver

The default `time-driver-lptim0` feature uses LPTIM0 as Embassy's monotonic
clock. It requires a working 32.768 kHz crystal on XO32K, takes exclusive
ownership of LPTIM0, and enables the `LPTIM0` interrupt at NVIC priority 2.
Application code must not access LPTIM0 through the raw PAC.

Register programming follows the vendor `tremo_lptimer` / `tremo_rcc` drivers
and the SDK `lptimer_wakeup_stop` example. The PAC is `asr6601-pac` 0.1.2.

## Critical sections

The application must provide a `critical-section` implementation. For a
single-core Cortex-M application, enable `cortex-m`'s
`critical-section-single-core` feature.

## Hardware validation

The time driver and defmt logging example were exercised on the Ai-Thinker
Ra-08H (ASR6601CB). The full driver set and its hardware validation are
documented on the `asr` branch.

## Limitations

- The time driver requires an external 32.768 kHz crystal. Boards without one
  cannot use `time-driver-lptim0`.
- The LPTIM0 compare channel on this silicon can miss very short deadlines;
  sub-millisecond alarms may be deferred by up to one 16-bit counter period.
  See `src/time_driver.rs` for details.
