//! Timer driver.

use core::cell::{Cell, RefCell};

use critical_section::Mutex;
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

#[path = "time_driver_0_1.rs"]
mod time_driver_0_1;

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
        // call appropriate timer function
        self.now_timer_0_1()
    }
    fn schedule_wake(&self, at: u64, waker: &core::task::Waker) {
       // call appropriate timer function
       self.schedule_wake_timer_0_1(at, waker);
    }
}


/// Safety: must be called exactly once at bootup.
pub unsafe fn init() {
    time_driver_0_1::init();
}