//! Two async pins and a pin serviced by a user interrupt handler, sharing the `GPIO1` interrupt.
//! The HAL handlers must not take the user pin's events, and the user's edges must not complete the
//! async waits.
//!
//! `P1_0` is wired to `P1_8`, and `P1_1` to `P1_9`.
#![no_std]
#![no_main]

teleprobe_meta::target!(b"frdm-mcx-a266");

use core::sync::atomic::{AtomicU32, Ordering};

use defmt::{assert, assert_eq, *};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_mcxa as hal;
use embassy_time::{Duration, Instant, Timer, WithTimeout};
use hal::gpio::{self, DriveStrength, Input, Level, Output, PeriGpioExt, Pull, SlewRate};
use hal::interrupt::typelevel::{GPIO1, Handler};
use hal::pac::gpio::Irqc;
use hal::peripherals::{P1_0, P1_8};
use hal::{bind_interrupts, pac};
use panic_probe as _;

const ASYNC_PIN: usize = 8;
const USER_PIN: usize = 9;

static USER_EDGES: AtomicU32 = AtomicU32::new(0);
static IRQS: AtomicU32 = AtomicU32::new(0);

struct UserHandler;

impl Handler<GPIO1> for UserHandler {
    unsafe fn on_interrupt() {
        IRQS.fetch_add(1, Ordering::Relaxed);
        if pac::GPIO1.isfr(0).read().0 & (1 << USER_PIN) != 0 {
            pac::GPIO1.isfr(0).write(|w| w.0 = 1 << USER_PIN);
            USER_EDGES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

bind_interrupts!(struct Irqs {
    GPIO1 => gpio::InterruptHandler<P1_0>, gpio::InterruptHandler<P1_8>, UserHandler;
});

async fn pulse(out: &mut Output<'_>) {
    out.set_high();
    Timer::after_millis(1).await;
    out.set_low();
    Timer::after_millis(1).await;
}

fn user_armed() -> bool {
    pac::GPIO1.icr(USER_PIN).read().irqc() == Irqc::Irqc9
}

fn async_disarmed() -> bool {
    let icr = pac::GPIO1.icr(ASYNC_PIN).read();
    icr.irqc() == Irqc::Irqc0 && !icr.isf()
}

fn output<'d>(pin: hal::Peri<'d, impl gpio::GpioPin>) -> Output<'d> {
    Output::new(pin, Level::Low, DriveStrength::Normal, SlewRate::Slow)
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut p = hal::init(hal::config::Config::default());
    info!("gpio_irq_mixed test");

    let mut async_out = output(p.P1_0.reborrow());
    let mut user_out = output(p.P1_1);
    let _user_in = Input::new(p.P1_9, Pull::Disabled);
    let mut async_in = Input::new_async(p.P1_8.reborrow(), Irqs, Pull::Disabled);
    Timer::after_millis(1).await;

    // Arm the user pin for rising edges. `Input::new_async` above already enabled the interrupt.
    pac::GPIO1.icr(USER_PIN).write(|w| w.set_isf(true));
    pac::GPIO1.icr(USER_PIN).write(|w| w.set_irqc(Irqc::Irqc9));

    info!("user edges, no async wait");
    for _ in 0..3 {
        pulse(&mut user_out).await;
    }
    assert_eq!(USER_EDGES.load(Ordering::Relaxed), 3);
    assert!(user_armed());

    info!("user edges during an async wait");
    let wait = async {
        async_in.wait_for_rising_edge().await;
        Instant::now()
    };
    let stimulus = async {
        for _ in 0..3 {
            pulse(&mut user_out).await;
        }
        assert_eq!(USER_EDGES.load(Ordering::Relaxed), 6);
        assert!(user_armed());

        Timer::after_millis(10).await;
        let raised = Instant::now();
        async_out.set_high();
        raised
    };
    let (woken, raised) = join(wait, stimulus).await;
    assert!(woken >= raised, "async wait completed before its pin rose");
    assert!(async_disarmed());
    assert!(user_armed());

    info!("level that is already active");
    let irqs = IRQS.load(Ordering::Relaxed);
    async_in
        .wait_for_high()
        .with_timeout(Duration::from_millis(10))
        .await
        .unwrap();
    Timer::after_millis(5).await;
    assert!(async_disarmed());
    // The level is still active, but the interrupt must not keep firing.
    assert_eq!(IRQS.load(Ordering::Relaxed), irqs + 1);

    info!("cancelled wait");
    let irqs = IRQS.load(Ordering::Relaxed);
    let res = async_in
        .wait_for_falling_edge()
        .with_timeout(Duration::from_millis(5))
        .await;
    assert!(res.is_err());
    assert!(async_disarmed());
    async_out.set_low();
    Timer::after_millis(5).await;
    assert_eq!(IRQS.load(Ordering::Relaxed), irqs);
    // The edge above happened before this wait, so it doesn't count.
    let res = async_in
        .wait_for_falling_edge()
        .with_timeout(Duration::from_millis(5))
        .await;
    assert!(res.is_err());

    info!("user edges after the async waits");
    for _ in 0..3 {
        pulse(&mut user_out).await;
    }
    assert_eq!(USER_EDGES.load(Ordering::Relaxed), 9);
    assert!(user_armed());

    info!("two async pins on the same interrupt");
    drop(async_out);
    let mut other_in = Input::new_async(p.P1_0, Irqs, Pull::Disabled);
    // Both see the same wire, held high by a pull-up.
    async { join(async_in.wait_for_high(), other_in.wait_for_high()).await }
        .with_timeout(Duration::from_millis(10))
        .await
        .unwrap();
    drop(async_in);

    info!("type-erased pin");
    assert!(Input::async_from_anypin(p.P1_8.reborrow().into(), Pull::Disabled).is_err());
    let mut erased = unwrap!(Input::async_from_anypin(p.P1_8.degrade_async(Irqs), Pull::Disabled));
    erased
        .wait_for_high()
        .with_timeout(Duration::from_millis(10))
        .await
        .unwrap();

    info!("Test OK");
    cortex_m::asm::bkpt();
}
