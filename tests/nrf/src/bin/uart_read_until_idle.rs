// required-features: nrf54l15
//! Checks `UarteRx::read_until_idle`, which uses the nRF54L UARTE frame timeout (no TIMER or PPI):
//! - a read started before any data arrives waits for the data, and ends when the line goes idle
//! - a full buffer ends the read before the line goes idle
//! - two bursts separated by an idle gap are returned by two reads
//! - afterwards, `read` still reads until the buffer is filled
#![no_std]
#![no_main]

#[path = "../common.rs"]
mod common;

use defmt::{assert_eq, *};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_nrf::uarte::Uarte;
use embassy_nrf::{peripherals, uarte};
use embassy_time::Timer;
use panic_probe as _;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut p = embassy_nrf::init(Default::default());
    let mut config = uarte::Config::default();
    config.parity = uarte::Parity::ParityNone;
    config.baudrate = 115_200;

    let uarte = Uarte::new(
        peri!(p, UART0).reborrow(),
        peri!(p, PIN_B).reborrow(),
        peri!(p, PIN_A).reborrow(),
        irqs!(UART0),
        config.clone(),
    )
    .unwrap();
    let (mut tx, mut rx) = uarte.split();

    let data = [
        0x42, 0x43, 0x44, 0x45, 0x66, 0x12, 0x23, 0x34, 0x45, 0x19, 0x91, 0xaa, 0xff, 0xa5, 0x5a, 0x77,
    ];

    // The read starts long before the data (10 ms is ~58 idle bytes at 115200), so the frame
    // timeout must only count idle time after a byte has been received
    info!("burst after a long idle");
    let tx_fut = async {
        Timer::after_millis(10).await;
        tx.write(&data[..5]).await.unwrap();
    };
    let rx_fut = async {
        let mut buf = [0u8; 16];
        let n = rx.read_until_idle(&mut buf).await.unwrap();
        assert_eq!(n, 5);
        assert_eq!(data[..5], buf[..n]);
    };
    join(rx_fut, tx_fut).await;

    info!("full buffer before idle");
    let tx_fut = async {
        Timer::after_millis(10).await;
        tx.write(&data).await.unwrap();
    };
    let rx_fut = async {
        let mut buf = [0u8; 8];
        let n = rx.read_until_idle(&mut buf).await.unwrap();
        assert_eq!(n, 8);
        assert_eq!(data[..8], buf);
        // The rest of the burst, up to the idle
        let mut buf = [0u8; 16];
        let n = rx.read_until_idle(&mut buf).await.unwrap();
        assert_eq!(n, 8);
        assert_eq!(data[8..], buf[..n]);
    };
    join(rx_fut, tx_fut).await;

    info!("two bursts separated by idle");
    let tx_fut = async {
        Timer::after_millis(10).await;
        tx.write(&data[..6]).await.unwrap();
        Timer::after_millis(10).await;
        tx.write(&data[6..]).await.unwrap();
    };
    let rx_fut = async {
        let mut buf = [0u8; 16];
        let n = rx.read_until_idle(&mut buf).await.unwrap();
        assert_eq!(n, 6);
        assert_eq!(data[..6], buf[..n]);
        let n = rx.read_until_idle(&mut buf).await.unwrap();
        assert_eq!(n, 10);
        assert_eq!(data[6..], buf[..n]);
    };
    join(rx_fut, tx_fut).await;

    // `read_until_idle` must not leave the frame timeout stopping RX
    info!("read still fills the buffer across idle");
    let tx_fut = async {
        Timer::after_millis(10).await;
        tx.write(&data[..8]).await.unwrap();
        Timer::after_millis(10).await;
        tx.write(&data[8..]).await.unwrap();
    };
    let rx_fut = async {
        let mut buf = [0u8; 16];
        rx.read(&mut buf).await.unwrap();
        assert_eq!(data, buf);
    };
    join(rx_fut, tx_fut).await;

    info!("Test OK");
    cortex_m::asm::bkpt();
}
