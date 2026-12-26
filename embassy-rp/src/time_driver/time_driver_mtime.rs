//! Timer driver.
use core::cell::{Cell, RefCell};

use critical_section::{CriticalSection, Mutex};
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

use crate::m_timer::{Config, MTimer};
use crate::time_driver::AlarmState;

// TODO: implement here
fn ticks_to_native(timestamp_ticks: u64) -> u64 {
    crate::m_timer::ticks_to_micros(timestamp_ticks)
}

fn native_to_ticks(timestamp_native: u64) -> u64 {
    crate::m_timer::micros_to_ticks(timestamp_native)
}

struct TimerDriver {
    alarms: Mutex<AlarmState>,
    queue: Mutex<RefCell<Queue>>,
    timer: Mutex<RefCell<Option<MTimer<'static>>>>,
}

embassy_time_driver::time_driver_impl!(static DRIVER: TimerDriver = TimerDriver{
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
pub unsafe fn init() {
    fn mtime_interrupt() {
        DRIVER.check_alarm();
    }

    let mut timer = MTimer::new(Config::default(), mtime_interrupt);
    unsafe { crate::m_timer::init() };
    timer.stop();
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
