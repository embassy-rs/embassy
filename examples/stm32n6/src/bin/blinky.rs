#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::{bind_interrupts, peripherals};
use embassy_time::Timer;
use panic_probe as _;

bind_interrupts!(
    pub struct Irqs{
        EXTI13 => exti::InterruptHandler<peripherals::EXTI13>;
});

#[embassy_executor::task]
async fn button_task(mut button: ExtiInput<'static, Async>) {
    loop {
        button.wait_for_any_edge().await;
        info!("button pressed!");
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    // the N6 bootloader boots the app with interrupts disabled
    unsafe { cortex_m::interrupt::enable() }

    // DK uses external SMPS (UM3300 Tab.6); embassy default = internal SMPS hangs init() at VOSRDY.
    let mut config = embassy_stm32::Config::default();
    config.rcc.supply_config = embassy_stm32::rcc::SupplyConfig::External;
    let p = embassy_stm32::init(config);
    info!("Hello World!");

    let mut led = Output::new(p.PG10, Level::High, Speed::Low);
    // Note: On STM32N6570-DK, the USER button (BP1) connects to 3.3V when pressed
    // (active high), so we need Pull::Down
    let button = ExtiInput::new_async(p.PC13, p.EXTI13, Pull::Down, Irqs);

    spawner.spawn(button_task(button).unwrap());

    loop {
        info!("led on!");
        led.set_high();
        Timer::after_millis(500).await;

        info!("led off!");
        led.set_low();
        Timer::after_millis(500).await;
    }
}
