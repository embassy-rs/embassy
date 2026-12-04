#![no_std]
#![no_main]
#[path = "../common.rs"]
mod common;

use common::*;
use defmt::assert;
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_time::{Instant, Timer};

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let _p = init();
    info!("Hello World!");

    let start = Instant::now();
    Timer::after_millis(100).await;
    let end = Instant::now();
    let ms = (end - start).as_millis();
    info!("slept for {} ms", ms);
    assert!(ms >= 99);
    assert!(ms < 110);

    let start = Instant::now();
    match select(Timer::at(Instant::MAX), yield_now()).await {
        Either::First(_) => assert!(false),
        Either::Second(_) => (),
    }
    info!("Testing timer after never-ending timer");
    Timer::after_millis(100).await;
    let end = Instant::now();
    let ms = (end - start).as_millis();
    info!("slept for {} ms", ms);
    assert!(ms >= 99);
    assert!(ms < 110);

    // A sleep whose remainder after the wakeup alarm is shorter than the RTC subsecond tick.
    // Stop time is measured from the RTC, so such a remainder cannot be resolved: entering a
    // second Stop for it must be refused, or the sleep is accounted as up to twice its length.
    for _ in 0..5 {
        let start = Instant::now();
        Timer::after_millis(100).await;
        let ms = (Instant::now() - start).as_millis();
        info!("slept for {} ms", ms);
        assert!(ms >= 99);
        assert!(ms < 110);
    }

    // Short sleeps stay short: they are shorter than the RTC resolution, so they never stop.
    let start = Instant::now();
    for _ in 0..10 {
        Timer::after_millis(3).await;
    }
    let ms = (Instant::now() - start).as_millis();
    info!("10 x 3 ms took {} ms", ms);
    assert!(ms >= 30);
    assert!(ms < 80);

    info!("Test OK");
    cortex_m::asm::bkpt();
}
