#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_nrf::egu::{self, Egu};
use embassy_nrf::gpio::{Level, OutputDrive, Pull};
use embassy_nrf::gpiote::{InputChannel, InputChannelPolarity, OutputChannel, OutputChannelPolarity};
use embassy_nrf::ppi::Ppi;
use embassy_nrf::{bind_interrupts, peripherals};
use panic_probe as _;

bind_interrupts!(struct Irqs {
    EGU20 => egu::InterruptHandler<peripherals::EGU20_CH1>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_nrf::init(Default::default());
    info!("Starting!");

    let led = OutputChannel::new(
        p.GPIOTE20_CH0,
        p.P1_10,
        Level::Low,
        OutputDrive::Standard,
        OutputChannelPolarity::Toggle,
    );
    let button = InputChannel::new(p.GPIOTE20_CH1, p.P1_13, Pull::Up, InputChannelPolarity::HiToLo);

    let trigger0 = Egu::new(p.EGU20_CH0);
    let mut trigger1 = Egu::new_async(p.EGU20_CH1, Irqs);

    let mut ppi0 = Ppi::new_one_to_one(p.PPI20_CH0, button.event_in(), trigger0.task());
    ppi0.enable();
    let mut ppi1 = Ppi::new_one_to_one(p.PPI20_CH1, trigger0.event(), trigger1.task());
    ppi1.enable();
    let mut ppi2 = Ppi::new_one_to_one(p.PPI20_CH2, trigger1.event(), led.task_out());
    ppi2.enable();

    info!("Push button 0 to toggle LED 1");
    loop {
        trigger1.wait().await;
        info!("EGU20 channel 1 triggered");
    }
}
