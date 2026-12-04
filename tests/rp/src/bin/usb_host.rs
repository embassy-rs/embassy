// required-features: usb-host
//! USB host HIL tests. The board's USB port must be plugged into a board running
//! `usb-host-peer` (`tests/usb-host-peer`).
#![no_std]
#![no_main]
#[cfg(feature = "rp2040")]
teleprobe_meta::target!(b"rpi-pico");
#[cfg(feature = "rp235xb")]
teleprobe_meta::target!(b"pimoroni-pico-plus-2");
teleprobe_meta::timeout!(120);

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::peripherals::USB;
use embassy_rp::usb::host::{Driver, InterruptHandler};
use panic_probe as _;
use usb_host_client::Caps;

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => InterruptHandler<USB>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!("Hello World!");

    let caps = Caps {
        #[cfg(feature = "rp2040")]
        name: "rpi-pico",
        #[cfg(feature = "rp235xb")]
        name: "pimoroni-pico-plus-2",
        // The nRF52840 peer is the bottleneck.
        min_bulk_kbytes_per_sec: 200,
        // All bulk pipes share EPX. With no stop-on-NAK on RP2040, a NAKing transfer gives it
        // up to a waiting one only after two SOFs.
        #[cfg(feature = "rp2040")]
        min_bulk_both_kbytes_per_sec: 50,
        #[cfg(feature = "rp235xb")]
        min_bulk_both_kbytes_per_sec: 100,
        min_pipes: 16,
    };
    usb_host_client::run(Driver::new(p.USB, Irqs), &caps).await;

    info!("Test OK");
    cortex_m::asm::bkpt();
}
