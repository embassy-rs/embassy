//! Low-power AON timer time driver.

use core::cell::{Cell, RefCell};

use critical_section::{CriticalSection, Mutex};
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

use crate::interrupt::InterruptExt;
use crate::time_driver::AlarmState;
use crate::{interrupt, pac};

const POWMAN_PASSWORD: u32 = 0x5AFE << 16;
const AON_TICK_HZ: u64 = 1_000;

fn write_timer_key(value: rp_pac::powman::regs::Timer) {
    pac::POWMAN
        .timer()
        .write_value(rp_pac::powman::regs::Timer(value.0 | POWMAN_PASSWORD));
}

const fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

const GCD_TICK_HZ: u64 = gcd(embassy_time_driver::TICK_HZ, AON_TICK_HZ);
const TICKS_TO_MS_NUMERATOR: u64 = AON_TICK_HZ / GCD_TICK_HZ;
const TICKS_TO_MS_DENOMINATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;
const MS_TO_TICKS_NUMERATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;
const MS_TO_TICKS_DENOMINATOR: u64 = AON_TICK_HZ / GCD_TICK_HZ;

fn aon_now_ms() -> u64 {
    loop {
        let upper1 = pac::POWMAN.read_time_upper().read();
        let lower = pac::POWMAN.read_time_lower().read();
        let upper2 = pac::POWMAN.read_time_upper().read();
        if upper1 == upper2 {
            return ((upper1 as u64) << 32) | lower as u64;
        }
    }
}

fn aon_set_counter_ms(value: u64) {
    pac::POWMAN
        .set_time_15to0()
        .write(|w| w.0 = ((value & 0xFFFF) as u32) | POWMAN_PASSWORD);
    pac::POWMAN
        .set_time_31to16()
        .write(|w| w.0 = (((value >> 16) & 0xFFFF) as u32) | POWMAN_PASSWORD);
    pac::POWMAN
        .set_time_47to32()
        .write(|w| w.0 = (((value >> 32) & 0xFFFF) as u32) | POWMAN_PASSWORD);
    pac::POWMAN
        .set_time_63to48()
        .write(|w| w.0 = (((value >> 48) & 0xFFFF) as u32) | POWMAN_PASSWORD);
}

fn aon_set_alarm_ms(value: u64) {
    pac::POWMAN
        .alarm_time_15to0()
        .write(|w| w.0 = ((value & 0xFFFF) as u32) | POWMAN_PASSWORD);
    pac::POWMAN
        .alarm_time_31to16()
        .write(|w| w.0 = (((value >> 16) & 0xFFFF) as u32) | POWMAN_PASSWORD);
    pac::POWMAN
        .alarm_time_47to32()
        .write(|w| w.0 = (((value >> 32) & 0xFFFF) as u32) | POWMAN_PASSWORD);
    pac::POWMAN
        .alarm_time_63to48()
        .write(|w| w.0 = (((value >> 48) & 0xFFFF) as u32) | POWMAN_PASSWORD);
}

fn aon_disable_alarm() {
    pac::POWMAN.timer().modify(|w| {
        w.0 = (w.0 & 0x0000FFFF) | POWMAN_PASSWORD;
        w.set_alarm_enab(false);
    });
}

fn aon_enable_alarm() {
    pac::POWMAN.timer().modify(|w| {
        w.0 = (w.0 & 0x0000FFFF) | POWMAN_PASSWORD;
        w.set_alarm_enab(true);
    });
}

fn aon_clear_alarm() {
    pac::POWMAN.timer().modify(|w| {
        w.0 = (w.0 & 0x0000FFFF) | POWMAN_PASSWORD;
        w.set_alarm(true);
    });
}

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
        ms_to_ticks(aon_now_ms())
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

        aon_disable_alarm();
        aon_set_alarm_ms(ticks_to_ms(timestamp));
        aon_clear_alarm();
        aon_enable_alarm();

        if timestamp <= self.now() {
            aon_disable_alarm();
            alarm.timestamp.set(u64::MAX);
            false
        } else {
            true
        }
    }

    fn check_alarm(&self) {
        aon_clear_alarm();
        critical_section::with(|cs| {
            let alarm = &self.alarms.borrow(cs);
            let timestamp = alarm.timestamp.get();
            if timestamp <= self.now() {
                self.trigger_alarm(cs)
            } else {
                aon_set_alarm_ms(ticks_to_ms(timestamp));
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
    let mut reset_timer = rp_pac::powman::regs::Timer(0);
    reset_timer.set_nonsec_write(true);
    write_timer_key(reset_timer);

    let mut clear_timer = rp_pac::powman::regs::Timer(0);
    clear_timer.set_clear(true);
    clear_timer.set_nonsec_write(true);
    write_timer_key(clear_timer);

    aon_set_counter_ms(0);

    let mut timer_value = pac::POWMAN.timer().read();
    timer_value.set_use_lposc(true);
    timer_value.set_nonsec_write(true);
    write_timer_key(timer_value);
    timer_value.set_run(true);
    timer_value.set_alarm_enab(true);
    timer_value.set_pwrup_on_alarm(true);
    write_timer_key(timer_value);

    critical_section::with(|cs| {
        let alarm = DRIVER.alarms.borrow(cs);
        alarm.timestamp.set(u64::MAX);
    });

    pac::POWMAN.inte().modify(|w| w.set_timer(true));
    unsafe { interrupt::POWMAN_IRQ_TIMER.enable() };
}

#[cfg(feature = "rt")]
#[interrupt]
fn POWMAN_IRQ_TIMER() {
    DRIVER.check_alarm();
}
