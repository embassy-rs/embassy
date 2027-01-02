//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

fn cpu_frequency() -> Hertz {
    Hertz(crate::rcc::core_freq().0)
}

embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
