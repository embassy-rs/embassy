#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::gpio::Speed;
use embassy_stm32::rcc::{Mco, Mco1Source, McoConfig};
use panic_probe as _;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());

    /* Default "VeryHigh" drive strength and prescaler DIV1 */
    // let _mco = Mco::new(p.MCO, p.PA8, Mco2Source::Hsi, McoConfig::default());

    /* Choose Speed::High drive strength */
    let config = {
        let mut config = McoConfig::default();
        config.speed = Speed::High;
        config
    };

    let _mco = Mco::new(p.MCO1, p.PA8, Mco1Source::Hsi, config);

    info!("Clock out with high drive strength set on Master Clock Out pin as AF on PA8");

    loop {}
}
