//! Low-power machine-timer time driver.

use core::cell::{Cell, RefCell};

use critical_section::{CriticalSection, Mutex};
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

use crate::m_timer::{Config, MTimer};
use crate::time_driver::AlarmState;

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
        crate::m_timer::now_ticks()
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

        crate::m_timer::disable_alarm();
        crate::m_timer::set_alarm_value(timestamp);
        crate::m_timer::clear_alarm();
        crate::m_timer::enable_alarm();

        if timestamp <= self.now() {
            crate::m_timer::disable_alarm();
            alarm.timestamp.set(u64::MAX);
            false
        } else {
            true
        }
    }

    fn check_alarm(&self) {
        crate::m_timer::clear_alarm();
        critical_section::with(|cs| {
            let alarm = &self.alarms.borrow(cs);
            let timestamp = alarm.timestamp.get();
            if timestamp <= self.now() {
                self.trigger_alarm(cs)
            } else {
                crate::m_timer::set_alarm_value(timestamp);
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
    fn mtime_interrupt() {
        DRIVER.check_alarm();
    }

    let _mtimer = MTimer::new(Config::default(), mtime_interrupt);
    unsafe { crate::m_timer::init(1_000_000) };

    critical_section::with(|cs| {
        let alarm = DRIVER.alarms.borrow(cs);
        alarm.timestamp.set(u64::MAX);
    });
}
