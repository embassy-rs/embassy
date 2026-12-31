#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::play::{self, Channel, Input, InputConfig, lut};
use embassy_stm32::{Config, gpio, rcc};
use panic_probe as _;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let config = {
        let mut config = Config::default();
        config.rcc.sys = rcc::Sysclk::Hsi;
        config.rcc.mux.play1sel = rcc::mux::Playsel::Hsi; // Only needed for synchronized inputs, registered outputs and software inputs

        config
    };

    let p = embassy_stm32::init(config);

    let mut builder = play::Builder::new(p.PLAY1);
    let button = builder.input_pin(p.PC13, gpio::Pull::Down, InputConfig::direct_unfiltered());
    let b = builder.input_pin(p.PB11, gpio::Pull::Up, InputConfig::direct_unfiltered());
    let lut = builder.lut(
        Channel::Ch0,
        button,
        b,
        Input::dont_care(),
        Input::dont_care(),
        lut::A | !lut::B,
    );
    builder.output_pin_direct(lut, p.PC1, gpio::OutputType::PushPull, gpio::Speed::Low);

    let _play = builder.build();

    info!("PLAY example");
    info!("  PC1(A5) := PC13(button) | !PB11(A4)");

    loop {}
}
