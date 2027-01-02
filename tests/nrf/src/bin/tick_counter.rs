// required-features: tick-counter
#![no_std]
#![no_main]

#[path = "../common.rs"]
mod common;

use defmt::{assert, assert_eq, info};
use embassy_executor::Spawner;
use embassy_tick_counter::TickCounter;
use embassy_time::{Duration, Instant, block_for};

/// The counter's rate, by the time driver, in Hz.
fn rate() -> u64 {
    let start = Instant::now();
    let start_ticks = TickCounter::now();
    block_for(Duration::from_millis(100));
    let ticks = TickCounter::now().since(start_ticks);
    u64::from(ticks) * 1_000_000 / start.elapsed().as_micros()
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let _p = embassy_nrf::init(Default::default());

    TickCounter::enable();
    let expected = u64::from(TickCounter::frequency().0);
    let measured = rate();
    info!("{} Hz, measured {} Hz", expected, measured);
    // The oscillators are RC ones, which aren't accurate.
    assert!(measured.abs_diff(expected) < expected / 10);

    TickCounter::disable();
    assert_eq!(rate(), 0);
    TickCounter::enable();
    assert!(rate().abs_diff(expected) < expected / 10);

    info!("Test OK");
    cortex_m::asm::bkpt();
}
