# embassy-cores

The number of CPU cores, and which one is running, independent of the platform.

```rust
use core::sync::atomic::{AtomicU32, Ordering};

use embassy_cores::{PROGRAM_CORES, program_core_id};

static EVENTS: [AtomicU32; PROGRAM_CORES] = [const { AtomicU32::new(0) }; PROGRAM_CORES];

EVENTS[program_core_id()].store(1, Ordering::Relaxed);
```

There are two numbers, because the cores of a chip don't always run the same program:

| | Counts | The current core |
|---|---|---|
| `PROGRAM_CORES` | the cores that run this program, and share its `static`s | `program_core_id()` |
| `CHIP_CORES` | all cores of the chip, also those that run another program | `chip_core_id()` |

The HAL sets them for the selected chip. The other HALs in the Embassy repository only have chips
with one core.

| Chip | `PROGRAM_CORES` | `CHIP_CORES` |
|---|---|---|
| RP2040, RP235x | 2 | 2 |
| STM32H745/747/755/757, STM32WL5x, STM32WB | 1 | 2 |
| nRF5340, nRF54L (with the FLPR) | 1 | 2 |
| LPC55S69 | 1 | 2 |
| MCXN5xx, MCXN9xx | 1 | 2 |

Things to know:

- `PROGRAM_CORES` is what the chip and its HAL can do: it is also 2 if the program never starts the
  second core.
- Cores that can't run at the same time count once: the RP235x has two Arm and two RISC-V cores,
  but only two of them can run.
- DSPs, and the closed modem of the nRF91, don't count.

## Using it in a library

Depend on this crate without any features: they come from the HAL, and enabling them in a library
is wrong for other chips. Without a HAL, for example in the tests of the library, there is one core.

If the HAL of a chip with more cores doesn't support this crate, there is also only one core, and
`program_core_id()` is 0 on all of them. So `unsafe` code must not rely on every core having an
element of its own, unless it knows that the HAL supports this crate.

## Implementing it for another platform

For a chip with 2 to 8 cores, enable the feature `chip-cores-*` with their number. If more than one
of them runs the same program, also enable `program-cores-*` with the number of those. Then
implement `Driver`, and register it with `cores_impl!` in exactly one crate of the program. A chip
with one core needs none of this.
