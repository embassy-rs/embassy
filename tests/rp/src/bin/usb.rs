//! embassy-usb HIL tests. The board's USB port must be plugged into a host running `usb-server`.
#![no_std]
#![no_main]
#[cfg(feature = "rp2040")]
teleprobe_meta::target!(b"rpi-pico");
#[cfg(feature = "rp235xb")]
teleprobe_meta::target!(b"pimoroni-pico-plus-2");
teleprobe_meta::timeout!(60);

use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{RawWaker, RawWakerVTable, Waker};

use cortex_m::peripheral::SCB;
use cortex_m::peripheral::scb::VectActive;
use defmt::{assert, assert_eq, info, panic};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::peripherals::USB;
use embassy_rp::usb::{Driver, InterruptHandler};
use embassy_rp::{Peri, bind_interrupts, pac};
use embassy_usb_driver::{
    Direction, Driver as _, Endpoint as _, EndpointAddress, EndpointConfig, EndpointInfo, EndpointInterval,
    EndpointType,
};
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

fn test_allocations(mut driver: Driver<'_, USB>, count: usize) {
    let mut cfg = EndpointConfig::new(None, EndpointType::Bulk, 64, EndpointInterval::NONE);
    for n in core::iter::once(0).chain(count..=16) {
        cfg.addr = Some(EndpointAddress::from_parts(n, Direction::In));
        assert!(driver.alloc_endpoint_in(&cfg).is_err());
        cfg.addr = Some(EndpointAddress::from_parts(n, Direction::Out));
        assert!(driver.alloc_endpoint_out(&cfg).is_err());
    }

    let mut seen_in = 0u16;
    let mut seen_out = 0u16;
    let record = |addr: EndpointAddress, dir, seen: &mut u16| {
        assert_eq!(addr.direction(), dir);
        assert!((1..count).contains(&addr.index()));
        let bit = 1 << addr.index();
        assert_eq!(*seen & bit, 0);
        *seen |= bit;
    };
    for _ in 1..count {
        cfg.addr = None;
        let input = driver.alloc_endpoint_in(&cfg).unwrap().info().addr;
        let output = driver.alloc_endpoint_out(&cfg).unwrap().info().addr;
        record(input, Direction::In, &mut seen_in);
        record(output, Direction::Out, &mut seen_out);
        cfg.addr = Some(input);
        assert!(driver.alloc_endpoint_in(&cfg).is_err());
        cfg.addr = Some(output);
        assert!(driver.alloc_endpoint_out(&cfg).is_err());
    }
    cfg.addr = None;
    assert!(driver.alloc_endpoint_in(&cfg).is_err());
    assert!(driver.alloc_endpoint_out(&cfg).is_err());
    info!("USB capacity OK: {} endpoint numbers", count);
}

fn reset_waker(slot: usize) -> (Waker, &'static AtomicBool) {
    static WOKEN: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];
    static VTABLE: RawWakerVTable = RawWakerVTable::new(|p| RawWaker::new(p, &VTABLE), wake, wake, |_| {});

    fn wake(p: *const ()) {
        if matches!(SCB::vect_active(), VectActive::Interrupt { .. }) && pac::USB.sie_status().read().bus_reset() {
            WOKEN[p.addr()].store(true, Ordering::Release);
        }
    }

    let flag = &WOKEN[slot];
    flag.store(false, Ordering::Relaxed);
    let waker = unsafe { Waker::new(core::ptr::without_provenance(slot), &VTABLE) };
    (waker, flag)
}

fn check_buffers(ep: EndpointInfo, requested: u8) -> u8 {
    let double = match option_env!("EXPECT_DOUBLE") {
        None | Some("yes") => true,
        Some("no") => false,
        _ => panic!("EXPECT_DOUBLE must be yes or no"),
    };
    let n = ep.addr.index() - 1;
    let ctrl = if ep.addr.is_in() {
        pac::USB_DPRAM.ep_in_control(n)
    } else {
        pac::USB_DPRAM.ep_out_control(n)
    };
    let eligible = ep.ep_type == EndpointType::Bulk || (ep.ep_type == EndpointType::Isochronous && ep.addr.is_in());
    let actual = ctrl.read().double_buffered();
    assert_eq!(actual, double && requested == 2 && eligible, "buffering on {}", ep.addr);
    1 + u8::from(actual)
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!("Hello World!");

    let mut factory = Factory { usb: p.USB };
    let count = option_env!("EXPECTED_EP_COUNT").unwrap_or("16").parse().unwrap();
    assert!((4..=16).contains(&count));
    test_allocations(factory.create(), count);
    let caps = Caps {
        last_endpoint: count - 1,
        reset_waker,
        check_buffers,
        iso_in_armed: |addr| pac::USB_DPRAM.ep_in_buffer_control(addr.index()).read().available(0),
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
