//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

/// Whether the CPU runs at 128 MHz, which only some chips can, instead of 64 MHz.
fn is_128mhz() -> bool {
    cfg_select! {
        feature = "_nrf5340-app" => crate::pac::CLOCK.hfclkctrl().read().hclk() == crate::pac::clock::vals::Hclk::Div1,
        feature = "_nrf54l" => {
            let regs = cfg_select! {
                feature = "_s" => crate::pac::OSCILLATORS_S,
                feature = "_ns" => crate::pac::OSCILLATORS_NS,
            };
            regs.pll().currentfreq().read().currentfreq() == crate::pac::oscillators::vals::Currentfreq::Ck128m
        }
        _ => false,
    }
}

fn cpu_frequency() -> Hertz {
    Hertz::mhz(if is_128mhz() { 128 } else { 64 })
}

embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
