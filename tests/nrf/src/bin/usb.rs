// required-features: usb
//! embassy-usb HIL tests. The board's USB port must be plugged into a host running `usb-server`.
#![no_std]
#![no_main]

#[path = "../common.rs"]
mod common;

use defmt::info;
use embassy_executor::Spawner;
use embassy_nrf::peripherals::USBD;
use embassy_nrf::usb::vbus_detect::{self, HardwareVbusDetect};
use embassy_nrf::usb::{self, Driver};
use embassy_nrf::{Peri, bind_interrupts, pac};
use usb_client::{Caps, DriverFactory};

teleprobe_meta::timeout!(60);

bind_interrupts!(struct Irqs {
    USBD => usb::InterruptHandler<USBD>;
    CLOCK_POWER => vbus_detect::InterruptHandler;
});

struct Factory {
    usbd: Peri<'static, USBD>,
}

impl DriverFactory for Factory {
    type Driver<'a> = Driver<'a, HardwareVbusDetect>;

    fn create(&mut self) -> Self::Driver<'_> {
        Driver::new(self.usbd.reborrow(), Irqs, HardwareVbusDetect::new(Irqs))
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_nrf::init(Default::default());
    info!("Hello World!");

    // USB needs the crystal oscillator.
    pac::CLOCK.tasks_hfclkstart().write_value(1);
    while pac::CLOCK.events_hfclkstarted().read() != 1 {}

    let mut factory = Factory { usbd: p.USBD };
    let caps = Caps {
        name: "nrf52840",
        high_speed: false,
        min_bulk_kbytes_per_sec: 300,
        bulk_max_packet_size: None,
        interrupt_max_packet_size: 64,
        iso_max_packet_size: Some(192),
    };
    usb_client::run(&mut factory, &caps).await;

    info!("Test OK");
    cortex_m::asm::bkpt();
}
