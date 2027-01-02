# embassy-tick-counter

Platform-independent access to a free-running tick counter, to measure how long a piece of
code takes. It is the CPU's cycle counter where there is one, like
`cortex_m::peripheral::DWT::cycle_count()`.

```rust,no_run
use embassy_tick_counter::{TickCounter, Ticks};

# fn work() {}
TickCounter::enable();

let start = Ticks::now();
work();
let ticks = Ticks::now().since(start);

let us = u64::from(ticks) * 1_000_000 / u64::from(TickCounter::frequency().0);
```

The HAL provides the counter, with its `tick-counter` feature:

| HAL | Counter |
|---|---|
| `embassy-stm32` | DWT cycle counter, at the CPU clock. Not on Cortex-M0/M0+, which have none. |
| `embassy-rp`, RP235x | DWT cycle counter, at the CPU clock |
| `embassy-rp`, RP2040 | the 1 MHz timer, as the Cortex-M0+ has no cycle counter. It can't be stopped. |
| `embassy-nrf` | DWT cycle counter, at the CPU clock. Not on the nRF51, which has none. |
| `embassy-ambiq`, `embassy-imxrt`, `embassy-mcxa`, `embassy-microchip`, `embassy-nxp` | DWT cycle counter, at the CPU clock |
| none, on a PC | nanoseconds, with the `std` feature of this crate |

`embassy-msp` has none: the Cortex-M0+ of the MSPM0 has no cycle counter.

Things to know:

- The counter wraps around: a 32-bit one after 5.4 s at 800 MHz. `Ticks::since()` gives the right
  difference for anything shorter. `TickCounter::max()` is the highest value.
- A cycle counter may stand still while the CPU sleeps. To measure time, use `embassy-time`.
- Every core has a cycle counter of its own: enable and read it on the same core.
- Unless the program is built with link-time optimization, each call is a function call, which
  adds a few cycles.

## Implementing it for another platform

Implement `Driver`, and register it with `tick_counter_impl!` in exactly one crate of the program.
For a Cortex-M3 or newer, `dwt_tick_counter_impl!` does both, and only needs a function which
returns the frequency of the CPU.
