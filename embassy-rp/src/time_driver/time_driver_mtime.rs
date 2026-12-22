//! Timer driver.
use core::cell::{Cell, RefCell};

use critical_section::{CriticalSection, Mutex};
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

use crate::m_timer::{Config, MTimer};
use crate::time_driver::AlarmState;

struct TimerDriver {
    alarms: Mutex<AlarmState>,
    queue: Mutex<RefCell<Queue>>,
    mtimer: Mutex<RefCell<Option<MTimer<'static>>>>,
}

embassy_time_driver::time_driver_impl!(static DRIVER: TimerDriver = TimerDriver{
    alarms: Mutex::new(AlarmState {
        timestamp: Cell::new(0),
    }),
    queue: Mutex::new(RefCell::new(Queue::new())),
    mtimer: Mutex::new(RefCell::new(None)),
});

impl Driver for TimerDriver {
    fn now(&self) -> u64 {
        critical_section::with(|cs| {
            let mtimer = self.mtimer.borrow(cs).borrow();
            let Some(mtimer) = mtimer.as_ref() else {
                return 0;
            };
            crate::m_timer::micros_to_ticks(mtimer.now())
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
        let mut mtimer = self.mtimer.borrow(cs).borrow_mut();
        let Some(mtimer) = mtimer.as_mut() else {
            alarm.timestamp.set(u64::MAX);
            return false;
        };
        let now = crate::m_timer::micros_to_ticks(mtimer.now());
        if timestamp <= now {
            alarm.timestamp.set(u64::MAX);
            false
        } else if mtimer.set_alarm(crate::m_timer::ticks_to_micros(timestamp)).is_ok() {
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
                let mtimer = self.mtimer.borrow(cs).borrow();
                match mtimer.as_ref() {
                    Some(mtimer) => crate::m_timer::micros_to_ticks(mtimer.now()),
                    None => u64::MAX,
                }
            };
            if timestamp <= now {
                self.trigger_alarm(cs)
            } else {
                let mut mtimer = self.mtimer.borrow(cs).borrow_mut();
                if let Some(mtimer) = mtimer.as_mut() {
                    let _ = mtimer.set_alarm(crate::m_timer::ticks_to_micros(timestamp));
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
pub unsafe fn init() {
    fn mtime_interrupt() {
        DRIVER.check_alarm();
    }

    let mut mtimer = MTimer::new(Config::default(), mtime_interrupt);
    unsafe { crate::m_timer::init() };
    mtimer.stop();
    mtimer.set_counter(0);
    mtimer.start();

    critical_section::with(|cs| {
        *DRIVER.mtimer.borrow(cs).borrow_mut() = Some(mtimer);
    });

    critical_section::with(|cs| {
        let alarm = DRIVER.alarms.borrow(cs);
        alarm.timestamp.set(u64::MAX);
    });
}
