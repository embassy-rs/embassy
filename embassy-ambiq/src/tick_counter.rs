//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

fn cpu_frequency() -> Hertz {
    use crate::pac::clkgen::vals::Coresel;

    let clkgen = crate::pac::CLKGEN;
    if clkgen.freqctrl().read().burststatus() {
        return Hertz::mhz(96);
    }
    match clkgen.cctrl().read().coresel() {
        Coresel::Hfrc => Hertz::mhz(48),
        Coresel::HfrcDiv2 => Hertz::mhz(24),
    }
}

embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
