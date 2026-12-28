//! LPUART DMA example for MCXA276.
//!
//! This example demonstrates using DMA for UART TX and RX operations.
//! It sends a message using DMA, then waits for 16 characters to be received
//! via DMA and echoes them back.
//!
//! The DMA request sources are automatically derived from the LPUART instance type.
//! DMA clock/reset/init is handled automatically by the HAL.

#![no_std]
#![no_main]

use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_mcxa as hal;
use embassy_mcxa::clocks::config::Div8;
use embassy_mcxa::lpuart::{Config, Lpuart};
use panic_probe as _;

#[embassy_executor::main(executor = "embassy_mcxa::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let mut cfg = hal::config::Config::default();
    cfg.clock_cfg.sirc.fro_12m_enabled = true;
    cfg.clock_cfg.sirc.fro_lf_div = Some(Div8::no_div());
    let p = hal::init(cfg);

    defmt::info!("LPUART DMA example starting...");

    // Create UART configuration
    let config = Config {
        baudrate_bps: 115_200,
        rx_fifo_watermark: 0, // Drain every received byte.
        ..Default::default()
    };

    // Create UART instance with DMA channels
    let mut lpuart = Lpuart::new_async_with_dma(
        p.LPUART2,  // Instance
        p.P2_2,     // TX pin
        p.P2_3,     // RX pin
        p.DMA0_CH0, // TX DMA channel
        p.DMA0_CH1, // RX DMA channel
        config,
    )
    .unwrap();

    // Send a message using DMA (DMA request source is automatically derived from LPUART2)
    let tx_msg = b"Hello from LPUART2 DMA TX!\r\n";
    lpuart.write(tx_msg).await.unwrap();

    defmt::info!("TX DMA complete");

    // Send prompt
    let prompt = b"Type 16 characters to echo via DMA:\r\n";
    lpuart.write(prompt).await.unwrap();

    // Receive 16 characters using DMA
    let mut rx_buf = [0u8; 16];
    lpuart.read(&mut rx_buf).await.unwrap();

    defmt::info!("RX DMA complete");

    // Echo back the received data
    let echo_prefix = b"\r\nReceived: ";
    lpuart.write(echo_prefix).await.unwrap();
    lpuart.write(&rx_buf).await.unwrap();
    let done_msg = b"\r\nDone!\r\n";
    lpuart.write(done_msg).await.unwrap();

    defmt::info!("Example complete");
}
