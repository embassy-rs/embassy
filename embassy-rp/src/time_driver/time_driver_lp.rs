//! Low-power AON timer time driver.

use core::cell::{Cell, RefCell};

use critical_section::{CriticalSection, Mutex};
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

use crate::aon_timer::AonTimer;
use crate::time_driver::AlarmState;

const AON_TICK_HZ: u64 = 1_000;

const fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

const GCD_TICK_HZ: u64 = gcd(embassy_time_driver::TICK_HZ, AON_TICK_HZ);
const TICKS_TO_MS_NUMERATOR: u64 = AON_TICK_HZ / GCD_TICK_HZ;
const TICKS_TO_MS_DENOMINATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;
const MS_TO_TICKS_NUMERATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;
const MS_TO_TICKS_DENOMINATOR: u64 = AON_TICK_HZ / GCD_TICK_HZ;

fn ticks_to_ms(timestamp_ticks: u64) -> u64 {
    let Some(value) = timestamp_ticks.checked_mul(TICKS_TO_MS_NUMERATOR) else {
        return u64::MAX;
    };
    u64::div_ceil(value, TICKS_TO_MS_DENOMINATOR)
}

fn ms_to_ticks(timestamp_ms: u64) -> u64 {
    let Some(value) = timestamp_ms.checked_mul(MS_TO_TICKS_NUMERATOR) else {
        return u64::MAX;
    };
    u64::div_ceil(value, MS_TO_TICKS_DENOMINATOR)
}

struct TimerDriver {
    alarms: Mutex<AlarmState>,
    queue: Mutex<RefCell<Queue>>,
}

embassy_time_driver::time_driver_impl!(static DRIVER: TimerDriver = TimerDriver {
    alarms: Mutex::new(AlarmState {
        timestamp: Cell::new(0),
    }),
    queue: Mutex::new(RefCell::new(Queue::new()))
});

impl Driver for TimerDriver {
    fn now(&self) -> u64 {
        ms_to_ticks(AonTimer::now_ms())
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

        AonTimer::static_disable_alarm();
        AonTimer::set_alarm_ms(ticks_to_ms(timestamp));
        AonTimer::static_clear_alarm();
        AonTimer::static_enable_alarm();

        if timestamp <= self.now() {
            AonTimer::static_disable_alarm();
            alarm.timestamp.set(u64::MAX);
            false
        } else {
            true
        }
    }

    #[allow(dead_code)]
    fn check_alarm(&self) {
        AonTimer::static_clear_alarm();
        critical_section::with(|cs| {
            let alarm = &self.alarms.borrow(cs);
            let timestamp = alarm.timestamp.get();
            if timestamp <= self.now() {
                self.trigger_alarm(cs)
            } else {
                AonTimer::set_alarm_ms(ticks_to_ms(timestamp));
            }
        });
    }

    #[allow(dead_code)]
    fn trigger_alarm(&self, cs: CriticalSection) {
        let mut next = self.queue.borrow(cs).borrow_mut().next_expiration(self.now());
        while !self.set_alarm(cs, next) {
            next = self.queue.borrow(cs).borrow_mut().next_expiration(self.now());
        }
    }
}

/// safety: must be called exactly once at bootup
pub(crate) unsafe fn init() {
    unsafe { AonTimer::init_time_driver() };

    critical_section::with(|cs| {
        let alarm = DRIVER.alarms.borrow(cs);
        alarm.timestamp.set(u64::MAX);
    });
}
