// required-features: nrf52840
//! Inherited wake sources without handlers must not block async GPIO after HAL initialization.
#![no_std]
#![no_main]

#[path = "../common.rs"]
mod common;

use defmt::{assert, assert_eq, assert_ne, info, unwrap};
use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_nrf::gpio::{self, Input, Level, Output, OutputDrive, Pin as _, Port, Pull};
use embassy_nrf::pac::gpio::vals;
use embassy_nrf::pac::{self};
use embassy_nrf::peripherals;
use embassy_time::{Duration, Timer, with_timeout};

fn seed_wake_source(port: pac::gpio::Gpio, pin: usize, active: bool) {
    let cnf = port.pin_cnf(pin);
    cnf.modify(|w| w.set_sense(vals::Sense::Disabled));
    port.latch().write(|w| w.0 = 1 << pin);
    port.detectmode().write(|w| w.set_detectmode(vals::Detectmode::Ldetect));
    cnf.write(|w| {
        w.set_dir(vals::Dir::Input);
        w.set_input(vals::Input::Connect);
        w.set_pull(vals::Pull::Pulldown);
        w.set_sense(vals::Sense::Low);
    });
    // The HAL time driver is not initialized yet. Let the pull and detection logic settle.
    cortex_m::asm::delay(1024);
    assert_ne!(port.latch().read().0 & (1 << pin), 0);
    if !active {
        cnf.modify(|w| w.set_sense(vals::Sense::Disabled));
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let (wake_port, wake_pin) = {
        // SAFETY: init has not run and no driver owns PIN_X. The temporary
        // singleton is discarded before init hands out the real singletons.
        let pin = unsafe { common::peris::PIN_X::steal() };
        let port = match pin.port() {
            Port::Port0 => pac::P0,
            Port::Port1 => pac::P1,
        };
        (port, usize::from(pin.pin()))
    };

    // P0.19 has no handler or driver in this test. PIN_X is also unbound.
    // Together they cover a stale latch with SENSE disabled and an asserted
    // SENSE condition, including the P0-orphan/P1-input case seen on hardware.
    seed_wake_source(pac::P0, 19, false);
    seed_wake_source(wake_port, wake_pin, true);

    let unlatched_cnf = pac::P0.pin_cnf(20);
    unlatched_cnf.modify(|w| w.set_sense(vals::Sense::Disabled));
    pac::P0.latch().write(|w| w.0 = 1 << 20);
    unlatched_cnf.write(|w| {
        w.set_dir(vals::Dir::Input);
        w.set_input(vals::Input::Connect);
        w.set_pull(vals::Pull::Pulldown);
        w.set_sense(vals::Sense::High);
    });
    cortex_m::asm::delay(1024);
    assert_eq!(pac::P0.latch().read().0 & (1 << 20), 0);

    let p = embassy_nrf::init(Default::default());
    assert!(unlatched_cnf.read().sense() == vals::Sense::Disabled);
    assert!(unlatched_cnf.read().pull() == vals::Pull::Pulldown);
    assert!(wake_port.pin_cnf(wake_pin).read().sense() == vals::Sense::Disabled);
    assert_eq!(pac::P0.latch().read().0, 0);
    assert_eq!(pac::P1.latch().read().0, 0);
    assert_eq!(pac::GPIOTE.events_port(0).read(), 0);
    let mut input = Input::new_async(peri!(p, PIN_A), irqs!(PIN_A), Pull::None);
    let mut output = Output::new(peri!(p, PIN_B), Level::Low, OutputDrive::Standard);

    // Do not repair wake registers after init: success must come from the HAL.
    for _ in 0..4 {
        let wait = async {
            input.wait_for_high().await;
            input.wait_for_low().await;
        };
        let drive = async {
            Timer::after_millis(10).await;
            output.set_high();
            Timer::after_millis(10).await;
            output.set_low();
        };
        unwrap!(with_timeout(Duration::from_millis(100), join(wait, drive)).await);
    }

    info!("Test OK");
    cortex_m::asm::bkpt();
}
