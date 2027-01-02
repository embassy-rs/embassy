//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

fn cpu_frequency() -> Hertz {
    let frequency = crate::clocks::with_clocks(|clocks| {
        cfg_select! {
            feature = "_mcxn" => Some(clocks.cpu_system_clk.frequency),
            _ => clocks.cpu_system_clk.as_ref().map(|clk| clk.frequency),
        }
    });

    Hertz(frequency.flatten().expect("the clocks aren't initialized"))
}

embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
