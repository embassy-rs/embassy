#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_msp::Config;
use embassy_msp::gpio::{Level, Output};
use embassy_time::Timer;
use panic_probe as _;

#[embassy_executor::main]
async fn main(_spawner: Spawner) -> ! {
    info!("Hello world!");
    let p = embassy_msp::init(Config::default());

    let mut led1 = Output::new(p.PA22, Level::Low);
    led1.set_inversion(true);

    loop {
        Timer::after_millis(500).await;

        info!("Toggle");
        led1.toggle();
    }
}
