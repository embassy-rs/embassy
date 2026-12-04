//! embassy-usb HIL tests. The board's USB port must be plugged into a host running `usb-server`.
#![no_std]
#![no_main]
#[cfg(feature = "rp2040")]
teleprobe_meta::target!(b"rpi-pico");
#[cfg(feature = "rp235xb")]
teleprobe_meta::target!(b"pimoroni-pico-plus-2");
teleprobe_meta::timeout!(60);

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::peripherals::USB;
use embassy_rp::usb::{Driver, InterruptHandler};
use embassy_rp::{Peri, bind_interrupts};
use panic_probe as _;
use usb_client::{Caps, DriverFactory};

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => InterruptHandler<USB>;
});

struct Factory {
    usb: Peri<'static, USB>,
}

impl DriverFactory for Factory {
    type Driver<'a> = Driver<'a, USB>;

    fn create(&mut self) -> Self::Driver<'_> {
        Driver::new(self.usb.reborrow(), Irqs)
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!("Hello World!");

    let mut factory = Factory { usb: p.USB };
    let caps = Caps {
        #[cfg(feature = "rp2040")]
        name: "rpi-pico",
        #[cfg(feature = "rp235xb")]
        name: "pimoroni-pico-plus-2",
        high_speed: false,
        min_bulk_kbytes_per_sec: 500,
        bulk_max_packet_size: None,
        interrupt_max_packet_size: 64,
        iso_max_packet_size: Some(192),
    };
    usb_client::run(&mut factory, &caps).await;

    info!("Test OK");
    cortex_m::asm::bkpt();
}
