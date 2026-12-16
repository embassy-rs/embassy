//! This example shows how to use SPI (Serial Peripheral Interface) master and slave in the RP235x chip.
//! The example uses SPI mode 1 for a multi-byte transfer under one CS assertion.
//!
//! No specific hardware is specified in this example.
//! Connect the following pins:
//! Master (MISO/RX) PIN 12 <- PIN 3 (MISO/TX) Slave
//! Master (MOSI/TX) PIN 11 -> PIN 0 (MOSI/RX) Slave
//! Master (CLK)  PIN 10 -> PIN 2  (CLK) Slave
//! Master (CS)   PIN 13 -> PIN 1   (CS) Slave
//!
//! You should receive the tx in rx of the other.
//! Sample output:
//! 0.008 [INFO ] Master: TX: [1, 2, 3, 4, 5, 6] RX: [a, b, c, d, e, f]
//! 0.009 [INFO ] Slave: TX: [a, b, c, d, e, f] RX: [1, 2, 3, 4, 5, 6]

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, DMA_CH1, DMA_CH2, DMA_CH3, PIN_1, SPI0};
use embassy_rp::{bind_interrupts, dma, spi, spi_slave};
use embassy_time::Timer;
use panic_probe as _;

bind_interrupts!(struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>, dma::InterruptHandler<DMA_CH1>, dma::InterruptHandler<DMA_CH2>, dma::InterruptHandler<DMA_CH3>;
    IO_IRQ_BANK0 => spi_slave::InterruptHandler<SPI0, PIN_1>;
});

#[embassy_executor::main(executor = "embassy_rp::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!("Starting up!");

    // Master wiring on SPI1
    let master_miso = p.PIN_12;
    let master_mosi = p.PIN_11;
    let master_clk = p.PIN_10;
    let master_cs = Output::new(p.PIN_13, Level::High);

    // Allow time for the CS pin to get to High.
    Timer::after_millis(1).await;

    // Slave wiring on SPI0
    let slave_miso = p.PIN_3; // SPI0 TX
    let slave_mosi = p.PIN_0; // SPI0 RX
    let slave_clk = p.PIN_2;
    let slave_cs_pin = p.PIN_1;

    let mut master_config = spi::Config::default();
    master_config.phase = spi::Phase::CaptureOnSecondTransition;
    let master_spi = spi::Spi::new(
        p.SPI1,
        master_clk,
        master_mosi,
        master_miso,
        p.DMA_CH0,
        p.DMA_CH1,
        Irqs,
        master_config,
    )
    .unwrap();

    let mut slave_config = spi_slave::Config::default();
    slave_config.phase = spi::Phase::CaptureOnSecondTransition;
    let slave_spi = spi_slave::SpiSlave::new(
        p.SPI0,
        slave_clk,
        slave_mosi,
        slave_miso,
        slave_cs_pin,
        p.DMA_CH2,
        p.DMA_CH3,
        Irqs,
        slave_config,
    );

    let master_fut = async move {
        let mut spi = master_spi;
        let mut cs = master_cs;

        // Allow the slave operation to arm before asserting CS.
        Timer::after_millis(1).await;

        loop {
            let tx_buf = [1_u8, 2, 3, 4, 5, 6];
            let mut rx_buf = [0_u8; 6];

            cs.set_low();
            spi.transfer(&mut rx_buf, &tx_buf).await.unwrap();
            cs.set_high();
            info!("Master: TX: {:x} RX: {:x}", tx_buf, rx_buf);

            // Give time to the slave to start a new transfer.
            Timer::after_millis(500).await;
        }
    };

    let slave_fut = async move {
        let mut spi = slave_spi;
        let tx_buf = [0xA_u8, 0xB, 0xC, 0xD, 0xE, 0xF];
        let mut rx_buf = [0_u8; 6];

        loop {
            let received = spi.transfer(&mut rx_buf, &tx_buf).await.unwrap();
            info!("Slave: RX: {:x} TX: {:x}", &rx_buf[..received], &tx_buf[..received]);
        }
    };

    join(slave_fut, master_fut).await;
}
