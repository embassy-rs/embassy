//! This example implements a UDP server listening on port 1234 and echoing back the data.
//!
//! Example written for the [`WIZnet W6300-EVB-Pico2`](https://wiznet.io/products/evaluation-boards/w6300-evb-pico2) board.

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_net::udp::UdpSocket;
use embassy_net::wire::ListenSocketAddr;
use embassy_net::{StackStorage, StaticPool};
use embassy_net_wiznet::chip::W6300;
use embassy_net_wiznet::*;
use embassy_rp::clocks::RoscRng;
use embassy_rp::gpio::{self, Input, Level, Output, Pull};
use embassy_rp::mode::Async;
use embassy_rp::peripherals::{DMA_CH0, DMA_CH1, PIN_15, PIO0};
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::pio_programs::spi::Spi;
use embassy_rp::spi::Config as SpiConfig;
use embassy_rp::time::Hertz;
use embassy_rp::{bind_interrupts, dma};
use embassy_time::Delay;
use embedded_hal_bus::spi::ExclusiveDevice;
use panic_probe as _;
use static_cell::{ConstStaticCell, StaticCell};

bind_interrupts!(struct Irqs {
    IO_IRQ_BANK0 => gpio::InterruptHandler<PIN_15>;
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>, dma::InterruptHandler<DMA_CH1>;
});

#[embassy_executor::task]
async fn ethernet_task(
    runner: Runner<
        'static,
        W6300,
        ExclusiveDevice<Spi<'static, PIO0, 0, Async>, Output<'static>, Delay>,
        Input<'static, Async>,
        Output<'static>,
    >,
) -> ! {
    runner.run().await
}

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static>) -> ! {
    runner.run().await
}

#[embassy_executor::main(executor = "embassy_rp::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());

    let mut rng = RoscRng;
    let mut spi_cfg = SpiConfig::default();
    spi_cfg.frequency = Hertz(15_000_000);

    let Pio { mut common, sm0, .. } = Pio::new(p.PIO0, Irqs);

    let (miso, mosi, clk) = (p.PIN_19, p.PIN_18, p.PIN_17);

    let spi = Spi::new(&mut common, sm0, clk, mosi, miso, p.DMA_CH0, p.DMA_CH1, Irqs, spi_cfg);

    let cs = Output::new(p.PIN_16, Level::High);
    let w6300_int = Input::new_async(p.PIN_15, Irqs, Pull::Up);
    let w6300_reset = Output::new(p.PIN_22, Level::High);

    let mac_addr = [0x02, 0x00, 0x00, 0x00, 0x00, 0x00];

    static STATE: StaticCell<State<8, 8>> = StaticCell::new();
    let state = STATE.init(State::<8, 8>::new());

    let (device, runner) = embassy_net_wiznet::new(
        mac_addr,
        state,
        ExclusiveDevice::new(spi, cs, Delay).unwrap(),
        w6300_int,
        w6300_reset,
    )
    .await
    .unwrap();
    spawner.spawn(unwrap!(ethernet_task(runner)));

    // Generate random seed
    let seed = rng.next_u64();

    // Init network stack
    static STACK: StaticCell<StackStorage> = StaticCell::new();
    static POOL: ConstStaticCell<StaticPool> = ConstStaticCell::new(StaticPool::new());
    let (stack, runner) = embassy_net::Stack::new(STACK.init(StackStorage::new()), POOL.take(), seed);

    // Add the network interface to the stack.
    static DEVICE: StaticCell<Device<'static>> = StaticCell::new();
    let iface = unwrap!(stack.add_iface_borrowed(DEVICE.init(device)));
    unwrap!(iface.set_dhcpv4(Some(Default::default())));

    // Launch network task
    spawner.spawn(unwrap!(net_task(runner)));

    info!("Waiting for DHCP...");
    iface.wait_config_up().await;
    let lease = unwrap!(iface.dhcpv4_lease());
    let local_addr = lease.address.address();
    info!("IP address: {:?}", local_addr);

    // Then we can use it!
    loop {
        let mut socket = unwrap!(UdpSocket::new(stack));
        socket.bind(1234, ListenSocketAddr::UNSPECIFIED).unwrap();

        loop {
            let (buf, ep) = socket.recv().await.unwrap();
            if let Ok(s) = core::str::from_utf8(&buf) {
                info!("rxd from {}: {}", ep, s);
            }
            // Send the received buffer back, without copying it.
            socket.send(buf, ep).await.map_err(|(e, _)| e).unwrap();
        }
    }
}
