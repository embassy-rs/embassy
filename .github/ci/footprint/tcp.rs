#![no_std]
#![no_main]

use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_net_wiznet::chip::W5500;
use embassy_net_wiznet::{Device, Runner, State};
use embassy_rp::gpio::{self, Input, Level, Output, Pull};
use embassy_rp::mode::Async;
use embassy_rp::peripherals::{DMA_CH0, DMA_CH1, PIN_21};
use embassy_rp::spi::{Config, Spi};
use embassy_rp::{bind_interrupts, dma};
use embassy_time::Delay;
use embedded_hal_bus::spi::ExclusiveDevice;
use panic_probe as _;
use static_cell::StaticCell;

mod server;

bind_interrupts!(struct Irqs {
    IO_IRQ_BANK0 => gpio::InterruptHandler<PIN_21>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>, dma::InterruptHandler<DMA_CH1>;
});

type Bus = ExclusiveDevice<Spi<'static, Async>, Output<'static>, Delay>;

#[embassy_executor::task]
async fn ethernet_task(runner: Runner<'static, W5500, Bus, Input<'static, Async>, Output<'static>>) -> ! {
    runner.run().await
}

#[embassy_executor::main(executor = "embassy_rp::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    let spi = Spi::new(
        p.SPI0,
        p.PIN_18,
        p.PIN_19,
        p.PIN_16,
        p.DMA_CH0,
        p.DMA_CH1,
        Irqs,
        Config::default(),
    )
    .unwrap();
    let cs = Output::new(p.PIN_17, Level::High);
    let bus = ExclusiveDevice::new(spi, cs, Delay).unwrap();
    let irq = Input::new_async(p.PIN_21, Irqs, Pull::Up);
    let reset = Output::new(p.PIN_20, Level::High);
    static STATE: StaticCell<State<4, 4>> = StaticCell::new();
    static DEVICE: StaticCell<Device> = StaticCell::new();
    let (device, runner) = embassy_net_wiznet::new(server::MAC, STATE.init(State::new()), bus, irq, reset)
        .await
        .unwrap();
    spawner.spawn(ethernet_task(runner).unwrap());
    server::run(spawner, DEVICE.init(device)).await
}
