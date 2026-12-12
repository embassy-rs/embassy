// required-features: usb
#![no_std]
#![no_main]
#[path = "../common.rs"]
mod common;

use common::*;
use embassy_executor::Spawner;
#[cfg(feature = "stop")]
use embassy_stm32::rcc::{PowerMode, WakeGuard};

teleprobe_meta::timeout!(60);

#[cfg(feature = "stm32f429i-disc1")]
mod board {
    use embassy_stm32::Peri;
    use embassy_stm32::usb::{self, Driver};
    use usb_client::{Caps, DriverFactory};

    use crate::common::*;

    pub const CAPS: Caps = Caps {
        name: "stm32f429i-disc1",
        high_speed: false,
        min_bulk_kbytes_per_sec: 700,
        bulk_max_packet_size: None,
        interrupt_max_packet_size: 64,
        iso_max_packet_size: Some(192),
    };

    pub struct Factory {
        usb: Peri<'static, peris::USB>,
        dp: Peri<'static, peris::USB_DP>,
        dm: Peri<'static, peris::USB_DM>,
        ep_out_buffer: [u8; 1024],
    }

    impl Factory {
        pub fn new(p: embassy_stm32::Peripherals) -> Self {
            Self {
                usb: peri!(p, USB),
                dp: peri!(p, USB_DP),
                dm: peri!(p, USB_DM),
                ep_out_buffer: [0; 1024],
            }
        }
    }

    impl DriverFactory for Factory {
        type Driver<'a> = Driver<'a, peris::USB>;

        fn create(&mut self) -> Self::Driver<'_> {
            let mut config = usb::Config::default();
            config.vbus_detection = false;
            Driver::new_fs(
                self.usb.reborrow(),
                self.dp.reborrow(),
                self.dm.reborrow(),
                irqs!(USB),
                &mut self.ep_out_buffer,
                config,
            )
        }
    }
}

#[cfg(feature = "stm32h5f5j-dk")]
mod board {
    use embassy_stm32::Peri;
    use embassy_stm32::usb::{self, Driver};
    use usb_client::{Caps, DriverFactory};

    use crate::common::*;

    pub const CAPS: Caps = Caps {
        name: "stm32h5f5j-dk",
        high_speed: true,
        min_bulk_kbytes_per_sec: 2000,
        bulk_max_packet_size: None,
        interrupt_max_packet_size: 512,
        iso_max_packet_size: Some(512),
    };

    pub struct Factory {
        usb: Peri<'static, peris::USB>,
        ep_out_buffer: [u8; 2048],
    }

    impl Factory {
        pub fn new(p: embassy_stm32::Peripherals) -> Self {
            Self {
                usb: peri!(p, USB),
                ep_out_buffer: [0; 2048],
            }
        }
    }

    impl DriverFactory for Factory {
        type Driver<'a> = Driver<'a, peris::USB>;

        fn create(&mut self) -> Self::Driver<'_> {
            let mut config = usb::Config::default();
            config.vbus_detection = false;
            Driver::new_hs_dedicated_pins(self.usb.reborrow(), irqs!(USB), &mut self.ep_out_buffer, config)
        }
    }
}

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let p = init();
    info!("Hello World!");

    // The USB driver doesn't keep the chip out of Stop, where the USB clocks are off.
    #[cfg(feature = "stop")]
    let _guard = WakeGuard::new(PowerMode::Sleep);

    let mut factory = board::Factory::new(p);
    usb_client::run(&mut factory, &board::CAPS).await;

    info!("Test OK");
    cortex_m::asm::bkpt();
}
