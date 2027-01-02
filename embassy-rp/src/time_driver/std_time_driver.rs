//! Timer driver.
use core::cell::{Cell, RefCell};
use core::marker::PhantomData;

use critical_section::{CriticalSection, Mutex};
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

use crate::interrupt::typelevel::Handler;
use crate::std_timer;

#[cfg(feature = "rp2040")]
type TimeDriverTimer = crate::peripherals::TIMER;
#[cfg(all(feature = "_rp235x", not(feature = "time-driver-timer1")))]
type TimeDriverTimer = crate::peripherals::TIMER0;
#[cfg(all(feature = "_rp235x", feature = "time-driver-timer1"))]
type TimeDriverTimer = crate::peripherals::TIMER1;

struct AlarmState {
    timestamp: Cell<u64>,
}
unsafe impl Send for AlarmState {}

struct TimerDriver {
    alarms: Mutex<AlarmState>,
    queue: Mutex<RefCell<Queue>>,
}

embassy_time_driver::time_driver_impl!(static DRIVER: TimerDriver = TimerDriver{
    alarms:  Mutex::new(AlarmState {
        timestamp: Cell::new(0),
    }),
    queue: Mutex::new(RefCell::new(Queue::new()))
});

impl Driver for TimerDriver {
    fn now(&self) -> u64 {
        std_timer::now::<TimeDriverTimer>()
    }

    fn schedule_wake(&self, at: u64, waker: &core::task::Waker) {
        critical_section::with(|cs| {
            let mut queue = self.queue.borrow(cs).borrow_mut();

            if queue.schedule_wake(at, waker) {
                let mut next = queue.next_expiration(self.now());
                while !self.set_alarm(cs, next) {
                    next = queue.next_expiration(self.now());
                }
            }
        })
    }
}

impl TimerDriver {
    fn set_alarm(&self, cs: CriticalSection, timestamp: u64) -> bool {
        let alarm = &self.alarms.borrow(cs);
        alarm.timestamp.set(timestamp);

        // Arm it.
        // Note that we're not checking the high bits at all. This means the irq may fire early
        // if the alarm is more than 72 minutes (2^32 us) in the future. This is OK, since on irq fire
        // it is checked if the alarm time has passed.
        std_timer::set_alarm::<TimeDriverTimer>(timestamp as u32);

        let now = self.now();
        if timestamp <= now {
            // If alarm timestamp has passed the alarm will not fire.
            // Disarm the alarm and return `false` to indicate that.
            std_timer::disable_alarm::<TimeDriverTimer>();

            alarm.timestamp.set(u64::MAX);

            false
        } else {
            true
        }
    }

    fn check_alarm(&self) {
        critical_section::with(|cs| {
            // clear the irq
            std_timer::clear_alarm_interrupt::<TimeDriverTimer>();

            let alarm = &self.alarms.borrow(cs);
            let timestamp = alarm.timestamp.get();
            if timestamp <= self.now() {
                self.trigger_alarm(cs)
            } else {
                // Not elapsed, arm it again.
                // This can happen if it was set more than 2^32 us in the future.
                std_timer::set_alarm::<TimeDriverTimer>(timestamp as u32);
            }
        });
    }

    fn trigger_alarm(&self, cs: CriticalSection) {
        let mut next = self.queue.borrow(cs).borrow_mut().next_expiration(self.now());
        while !self.set_alarm(cs, next) {
            next = self.queue.borrow(cs).borrow_mut().next_expiration(self.now());
        }
    }
}

/// Interrupt handler for the standard TIMER time driver.
pub struct InterruptHandler<T: std_timer::SealedInstance> {
    _phantom: PhantomData<T>,
}

impl<T: std_timer::SealedInstance> Handler<T::Interrupt> for InterruptHandler<T> {
    #[inline(always)]
    unsafe fn on_interrupt() {
        DRIVER.check_alarm();
    }
}

#[cfg(feature = "rt")]
crate::bind_interrupts!(struct Irqs {
    #[cfg(feature = "rp2040")]
    TIMER_IRQ_0 => InterruptHandler<crate::peripherals::TIMER>;
    #[cfg(all(feature = "_rp235x", not(feature = "time-driver-timer1")))]
    TIMER0_IRQ_0 => InterruptHandler<crate::peripherals::TIMER0>;
    #[cfg(all(feature = "_rp235x", feature = "time-driver-timer1"))]
    TIMER1_IRQ_0 => InterruptHandler<crate::peripherals::TIMER1>;
});

/// safety: must be called exactly once at bootup
pub unsafe fn init() {
    #[cfg(feature = "rt")]
    let _irq_binding = Irqs;

    #[cfg(feature = "rp2040")]
    std_timer::init::<TimeDriverTimer>(1_000_000);
    #[cfg(feature = "_rp235x")]
    std_timer::init::<TimeDriverTimer>(embassy_time_driver::TICK_HZ);

    // init alarms
    critical_section::with(|cs| {
        let alarm = DRIVER.alarms.borrow(cs);
        alarm.timestamp.set(u64::MAX);
    });

    // enable irq
    std_timer::enable_interrupt::<TimeDriverTimer>();
    std_timer::enable_irq::<TimeDriverTimer>();
}
