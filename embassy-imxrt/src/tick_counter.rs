//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

/// `clocks::init` always runs the CPU from PFD0 of the system PLL, whose input is FFRO / 2.
fn cpu_frequency() -> Hertz {
    // SAFETY: only reads registers
    let clkctl0 = unsafe { crate::pac::Clkctl0::steal() };

    let ffro = if clkctl0.ffroctl0().read().trim_range().is_ffro_60mhz() {
        60_000_000
    } else {
        48_000_000
    };
    let pll = ffro / 2 * u64::from(clkctl0.syspll0ctl0().read().mult().bits());
    let main_clk = pll * 18 / u64::from(clkctl0.syspll0pfd().read().pfd0().bits());

    Hertz((main_clk / (u64::from(clkctl0.syscpuahbclkdiv().read().div().bits()) + 1)) as u32)
}

embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
