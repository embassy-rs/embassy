// required-features: tick-counter
#![no_std]
#![no_main]
#[path = "../common.rs"]
mod common;

use common::*;
use defmt::{assert, assert_eq};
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

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let _p = init();

    TickCounter::enable();
    let expected = u64::from(TickCounter::frequency().0);
    let measured = rate();
    info!("{} Hz, measured {} Hz", expected, measured);
    // The HSI of some chips is only good to a few percent, but the time driver runs from the same
    // clock, unless it uses the RTC's.
    assert!(measured.abs_diff(expected) < expected / 20);

    TickCounter::disable();
    let stopped = TickCounter::now();
    assert_eq!(rate(), 0);
    assert_eq!(TickCounter::now().since(stopped), 0);

    // It goes on from where it was.
    TickCounter::enable();
    assert!(TickCounter::now().since(stopped) < 10_000);
    assert!(rate().abs_diff(expected) < expected / 20);

    info!("Test OK");
    cortex_m::asm::bkpt();
}
