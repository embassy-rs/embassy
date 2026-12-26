//! Low-power AON timer time driver.

use core::cell::{Cell, RefCell};

use critical_section::{CriticalSection, Mutex};
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

use crate::aon_timer::AonTimer;
use crate::time_driver::AlarmState;

const NATIVE_TICK_HZ: u64 = 1_000;

// TODO: activate when ci errors are fixed
// const _: () = core::assert!(
//     embassy_time_driver::TICK_HZ == NATIVE_TICK_HZ,
//     "tick frequency must be 1 KHz for lp_timer, since the hardware always is clocked at 1 KHz"
// );

const fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

const GCD_TICK_HZ: u64 = gcd(embassy_time_driver::TICK_HZ, NATIVE_TICK_HZ);
const TICKS_TO_NATIVE_NUMERATOR: u64 = NATIVE_TICK_HZ / GCD_TICK_HZ;
const TICKS_TO_NATIVE_DENOMINATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;
const NATIVE_TO_TICKS_NUMERATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;
const NATIVE_TO_TICKS_DENOMINATOR: u64 = NATIVE_TICK_HZ / GCD_TICK_HZ;

fn ticks_to_native(timestamp_ticks: u64) -> u64 {
    let Some(value) = timestamp_ticks.checked_mul(TICKS_TO_NATIVE_NUMERATOR) else {
        return u64::MAX;
    };
    u64::div_ceil(value, TICKS_TO_NATIVE_DENOMINATOR)
}

fn native_to_ticks(timestamp_native: u64) -> u64 {
    let Some(value) = timestamp_native.checked_mul(NATIVE_TO_TICKS_NUMERATOR) else {
        return u64::MAX;
    };
    u64::div_ceil(value, NATIVE_TO_TICKS_DENOMINATOR)
}

struct TimerDriver {
    alarms: Mutex<AlarmState>,
    queue: Mutex<RefCell<Queue>>,
    timer: Mutex<RefCell<Option<AonTimer<'static>>>>,
}

embassy_time_driver::time_driver_impl!(static DRIVER: TimerDriver = TimerDriver {
    alarms: Mutex::new(AlarmState {
        timestamp: Cell::new(0),
    }),
    queue: Mutex::new(RefCell::new(Queue::new())),
    timer: Mutex::new(RefCell::new(None)),
});

impl Driver for TimerDriver {
    fn now(&self) -> u64 {
        critical_section::with(|cs| {
            let timer = self.timer.borrow(cs).borrow();
            let Some(timer) = timer.as_ref() else {
                return 0;
            };
            native_to_ticks(timer.now())
        })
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

        let mut timer = self.timer.borrow(cs).borrow_mut();
        let Some(timer) = timer.as_mut() else {
            alarm.timestamp.set(u64::MAX);
            return false;
        };
        let now = native_to_ticks(timer.now());

        if timestamp <= now {
            alarm.timestamp.set(u64::MAX);
            false
        } else if timer.set_alarm(ticks_to_native(timestamp)).is_ok() {
            true
        } else {
            alarm.timestamp.set(u64::MAX);
            false
        }
    }

    fn check_alarm(&self) {
        critical_section::with(|cs| {
            let alarm = &self.alarms.borrow(cs);
            let timestamp = alarm.timestamp.get();
            let now = {
                let timer = self.timer.borrow(cs).borrow();
                match timer.as_ref() {
                    Some(timer) => native_to_ticks(timer.now()),
                    None => u64::MAX,
                }
            };
            if timestamp <= now {
                self.trigger_alarm(cs)
            } else {
                let mut timer = self.timer.borrow(cs).borrow_mut();
                if let Some(timer) = timer.as_mut() {
                    let _ = timer.set_alarm(ticks_to_native(timestamp));
                }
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

/// safety: must be called exactly once at bootup
pub(crate) unsafe fn init() {
    let mut timer = AonTimer::new_for_time_driver();
    timer.set_counter(0);
    timer.start();

    critical_section::with(|cs| {
        *DRIVER.timer.borrow(cs).borrow_mut() = Some(timer);
    });

    critical_section::with(|cs| {
        let alarm = DRIVER.alarms.borrow(cs);
        alarm.timestamp.set(u64::MAX);
    });
}

pub(crate) fn check_alarm() {
    DRIVER.check_alarm();
}
