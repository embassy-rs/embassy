#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_mcxa as hal;
use embassy_time::Timer;
use hal::bind_interrupts;
use hal::clocks::config::Div8;
use hal::config::Config;
use hal::peripherals::LPSPI2;
use hal::spi::controller::{self, InterruptHandler, Spi};
use panic_probe as _;

bind_interrupts!(
    struct Irqs {
        LPSPI2 => InterruptHandler<LPSPI2>;
    }
);

#[embassy_executor::main(executor = "embassy_mcxa::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let mut config = Config::default();
    config.clock_cfg.sirc.fro_lf_div = Div8::from_divisor(1);

    let p = hal::init(config);

    info!("SPI example");

    let mut config = controller::Config::default();
    config.frequency = 1_000_000;
    let mut spi =
        Spi::new_async_with_dma(p.LPSPI2, p.P4_3, p.P4_5, p.P4_4, p.DMA0_CH0, p.DMA0_CH1, Irqs, config).unwrap();

    let mut rx_buf = [0u8; 32];
    let tx_buf = [0xa5u8; 32];

    loop {
        // Same sized buffers
        spi.async_transfer(&mut rx_buf, &tx_buf).await.unwrap();

        // TX buffer larger than RX buffer
        spi.async_transfer(&mut rx_buf[..31], &tx_buf).await.unwrap();

        // RX buffer larger than TX buffer
        spi.async_transfer(&mut rx_buf, &tx_buf[..31]).await.unwrap();

        Timer::after_secs(1).await;
    }
}
