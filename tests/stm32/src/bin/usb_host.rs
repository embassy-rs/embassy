// required-features: usb-host
//! USB host HIL tests. The board's USB host port must be plugged into a board running
//! `usb-host-peer` (`tests/usb-host-peer`).
#![no_std]
#![no_main]
#[path = "../common.rs"]
mod common;

use common::*;
use embassy_executor::Spawner;

teleprobe_meta::timeout!(120);

#[cfg(feature = "stm32f429i-disc1")]
mod board {
    use embassy_stm32::gpio::{Level, Output, Speed};
    use embassy_stm32::usb::{self, HostDriver};
    use embassy_stm32::{bind_interrupts, peripherals};
    use usb_host_client::Caps;

    bind_interrupts!(struct Irqs {
        OTG_HS => usb::HostInterruptHandler<peripherals::USB_OTG_HS>;
    });

    pub const CAPS: Caps = Caps {
        name: "stm32f429i-disc1",
        // The nRF52840 peer is the bottleneck, and with CI's trace logging the driver: OUT is
        // ~400 kB/s with info logging, ~240 with trace.
        min_bulk_kbytes_per_sec: 200,
        min_bulk_both_kbytes_per_sec: 100,
        min_pipes: 12,
    };

    pub async fn run(p: embassy_stm32::Peripherals) {
        // VBUS for the micro-AB connector (CN6) comes from a power switch enabled by PC4, low.
        let _vbus = Output::new(p.PC4, Level::Low, Speed::Low);
        let driver = HostDriver::new_fs_host(peri!(p, USB), peri!(p, USB_DP), peri!(p, USB_DM), Irqs);
        usb_host_client::run(driver, &CAPS).await;
    }
}

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let p = init();
    info!("Hello World!");

    board::run(p).await;

    info!("Test OK");
    cortex_m::asm::bkpt();
}
