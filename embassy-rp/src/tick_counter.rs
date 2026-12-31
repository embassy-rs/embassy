//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

#[cfg(feature = "_rp235x")]
fn cpu_frequency() -> Hertz {
    Hertz(crate::clocks::clk_sys_freq())
}

#[cfg(feature = "_rp235x")]
embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);

/// The 1 MHz timer, as the Cortex-M0+ has no cycle counter. The time driver uses it too, so it
/// always runs.
#[cfg(feature = "rp2040")]
struct TickCounterDriver;

#[cfg(feature = "rp2040")]
impl embassy_tick_counter::Driver for TickCounterDriver {
    fn enable() {}

    fn disable() {}

    #[inline(always)]
    fn now() -> embassy_tick_counter::Ticks {
        embassy_tick_counter::Ticks(crate::pac::TIMER.timerawl().read())
    }

    #[inline(always)]
    fn max() -> embassy_tick_counter::Ticks {
        embassy_tick_counter::Ticks(u32::MAX)
    }

    fn frequency() -> Hertz {
        Hertz::mhz(1)
    }
}

#[cfg(feature = "rp2040")]
embassy_tick_counter::tick_counter_impl!(TickCounterDriver);
