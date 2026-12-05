#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::Pull;
use embassy_stm32::{bind_interrupts, peripherals};
use panic_probe as _;

bind_interrupts!(
    pub struct Irqs{
        EXTI8 => exti::InterruptHandler<peripherals::EXTI8>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());
    info!("Hello World!");

    // User button on STM32H5F5J-DK
    let mut button = ExtiInput::new_async(p.PI8, p.EXTI8, Pull::Down, Irqs);

    info!("Press the USER button...");

    loop {
        button.wait_for_rising_edge().await;
        info!("Pressed!");
        button.wait_for_falling_edge().await;
        info!("Released!");
    }
}
