#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_time::Timer;
use panic_probe as _;

#[embassy_executor::main(executor = "embassy_stm32::executor::Executor", entry = "cortex_m_rt::entry")]
async fn async_main(_spawner: Spawner) {
    let mut config = embassy_stm32::Config::default();
    // The time driver runs from LSI (on by default) so it keeps counting in Stop mode.
    config.rcc.mux.lptim1sel = embassy_stm32::rcc::mux::Lptimsel::Lsi;
    config.rcc.msi = Some(embassy_stm32::rcc::MSIRange::Range4m);
    config.rcc.sys = embassy_stm32::rcc::Sysclk::Msi;
    // Initialize STM32WL peripherals (use default config like wio-e5-async example)
    let p = embassy_stm32::init(config);

    info!("Hello World!");

    let mut led = Output::new(p.PB5, Level::High, Speed::Low);

    loop {
        info!("low");
        led.set_low();
        Timer::after_millis(5000).await;

        info!("high");
        led.set_high();
        Timer::after_millis(5000).await;
    }
}
