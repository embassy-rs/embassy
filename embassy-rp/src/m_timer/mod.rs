//! Machine timer driver for RP2350.
//!
//! This module is available on RP235x without enabling `_mtimer-time-driver`.
//! Counter and alarm values are expressed in microseconds.
//! With `_mtimer-time-driver`, conversions use the compile-time
//! `embassy_time_driver::TICK_HZ` value. Without it, call `init(tick_hz)` with the
//! hardware tick frequency.

use core::cell::Cell;
use core::marker::PhantomData;
#[cfg(not(feature = "_mtimer-time-driver"))]
use core::num::NonZeroU32;

use critical_section::Mutex;
use embassy_hal_internal::interrupt::InterruptExt;

use crate::{clocks, interrupt, pac};

const TIMER: pac::sio::Sio = pac::SIO;

const NATIVE_TICK_HZ: u64 = 1_000_000;
#[cfg(feature = "_mtimer-time-driver")]
const fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(feature = "_mtimer-time-driver")]
const GCD_TICK_HZ: u64 = gcd(embassy_time_driver::TICK_HZ, NATIVE_TICK_HZ);
#[cfg(feature = "_mtimer-time-driver")]
const NATIVE_TO_TICKS_NUMERATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;
#[cfg(feature = "_mtimer-time-driver")]
const NATIVE_TO_TICKS_DENOMINATOR: u64 = NATIVE_TICK_HZ / GCD_TICK_HZ;
#[cfg(feature = "_mtimer-time-driver")]
const TICKS_TO_NATIVE_NUMERATOR: u64 = NATIVE_TICK_HZ / GCD_TICK_HZ;
#[cfg(feature = "_mtimer-time-driver")]
const TICKS_TO_NATIVE_DENOMINATOR: u64 = embassy_time_driver::TICK_HZ / GCD_TICK_HZ;

static ALARM_VALUE: Mutex<Cell<u64>> = Mutex::new(Cell::new(u64::MAX));
#[cfg(not(feature = "_mtimer-time-driver"))]
static TICK_HZ: Mutex<Cell<Option<NonZeroU32>>> = Mutex::new(Cell::new(None));
static INTERRUPT_HANDLER: Mutex<Cell<Option<fn()>>> = Mutex::new(Cell::new(None));

/// MTimer configuration.
#[derive(Clone, Copy, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config {}

/// MTimer errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// The alarm time is in the past.
    AlarmInPast,
}

/// 64-bit SIO machine timer.
pub struct MTimer<'d> {
    _phantom: PhantomData<&'d ()>,
}

impl<'d> MTimer<'d> {
    /// Create a new MTimer instance.
    pub fn new(_config: Config, interrupt_handler: fn()) -> Self {
        critical_section::with(|cs| {
            INTERRUPT_HANDLER.borrow(cs).set(Some(interrupt_handler));
        });
        Self { _phantom: PhantomData }
    }

    /// Start the timer.
    pub fn start(&mut self) {
        pac::TICKS.riscv_ctrl().write(|w| w.0 = 1);
    }

    /// Stop the timer while retaining its current value.
    pub fn stop(&mut self) {
        pac::TICKS.riscv_ctrl().write(|w| w.0 = 0);
    }

    /// Check whether the timer is running.
    pub fn is_running(&self) -> bool {
        pac::TICKS.riscv_ctrl().read().0 != 0
    }

    /// Read the 64-bit counter value in microseconds.
    pub fn now(&self) -> u64 {
        ticks_to_micros(now_ticks())
    }

    /// Set the counter value in microseconds.
    pub fn set_counter(&mut self, value_us: u64) {
        if self.is_running() {
            panic!("timer must be stopped before setting counter");
        }
        set_counter_ticks(micros_to_ticks(value_us));
    }

    /// Set an alarm for a specific counter value in microseconds.
    pub fn set_alarm(&mut self, alarm_us: u64) -> Result<(), Error> {
        if alarm_us <= ticks_to_micros(now_ticks()) {
            return Err(Error::AlarmInPast);
        }
        set_alarm(alarm_us);
        self.enable_alarm_interrupt();
        Ok(())
    }

    fn enable_alarm_interrupt(&mut self) {
        unsafe { interrupt::SIO_IRQ_MTIMECMP.enable() };
    }

    /// Disable the alarm interrupt.
    pub fn disable_alarm_interrupt(&mut self) {
        unsafe { interrupt::SIO_IRQ_MTIMECMP.disable() };
    }

    /// Check whether the alarm has fired.
    pub fn alarm_fired(&self) -> bool {
        alarm_fired()
    }

    /// Clear the alarm flag and disarm it.
    pub fn clear_alarm(&mut self) {
        clear_alarm();
    }

    /// Disable the alarm.
    pub fn disable_alarm(&mut self) {
        disable_alarm();
    }

    /// Enable the alarm.
    pub fn enable_alarm(&mut self) {
        enable_alarm();
    }
}

/// Initialize the SIO machine timer.
#[cfg(feature = "_mtimer-time-driver")]
pub unsafe fn init() {
    let tick_hz = embassy_time_driver::TICK_HZ as u32;

    let timer_cycles = clocks::clk_ref_freq() / tick_hz;
    assert!(timer_cycles < 512);
    assert!(timer_cycles > 0);
    assert!(timer_cycles * tick_hz == clocks::clk_ref_freq());

    pac::TICKS.riscv_cycles().write(|w| w.0 = timer_cycles);
    pac::TICKS.riscv_ctrl().write(|w| w.0 = 1);
    TIMER.mtime().write_value(0);
    TIMER.mtimeh().write_value(0);
    unsafe { interrupt::SIO_IRQ_MTIMECMP.enable() };
}

/// Initialize the SIO machine timer with a custom tick frequency.
#[cfg(not(feature = "_mtimer-time-driver"))]
pub unsafe fn init(tick_hz: u32) {
    let tick_hz = NonZeroU32::new(tick_hz).expect("tick_hz must be non-zero");
    let tick_hz_value = tick_hz.get();
    critical_section::with(|cs| {
        TICK_HZ.borrow(cs).set(if tick_hz_value == NATIVE_TICK_HZ as u32 {
            None
        } else {
            Some(tick_hz)
        });
    });
    let timer_cycles = clocks::clk_ref_freq() / tick_hz_value;
    assert!(timer_cycles < 512);
    assert!(timer_cycles > 0);
    assert!(timer_cycles * tick_hz_value == clocks::clk_ref_freq());

    pac::TICKS.riscv_cycles().write(|w| w.0 = timer_cycles);
    pac::TICKS.riscv_ctrl().write(|w| w.0 = 1);
    TIMER.mtime().write_value(0);
    TIMER.mtimeh().write_value(0);
    unsafe { interrupt::SIO_IRQ_MTIMECMP.enable() };
}

#[cfg(feature = "rt")]
#[interrupt]
fn SIO_IRQ_MTIMECMP() {
    let handler = critical_section::with(|cs| INTERRUPT_HANDLER.borrow(cs).get());
    if let Some(handler) = handler {
        handler();
    }
}

pub(crate) fn now_ticks() -> u64 {
    loop {
        let hi = TIMER.mtimeh().read();
        let lo = TIMER.mtime().read();
        let hi2 = TIMER.mtimeh().read();
        if hi == hi2 {
            return ((hi as u64) << 32) | lo as u64;
        }
    }
}

/// Read the 64-bit counter value in microseconds.
pub fn now() -> u64 {
    ticks_to_micros(now_ticks())
}

fn set_counter_ticks(value_ticks: u64) {
    TIMER.mtime().write_value(value_ticks as u32);
    TIMER.mtimeh().write_value((value_ticks >> 32) as u32);
}

/// Set the counter value in microseconds.
pub fn set_counter(value_us: u64) {
    set_counter_ticks(micros_to_ticks(value_us));
}

pub(crate) fn set_alarm_value(alarm_ticks: u64) {
    critical_section::with(|cs| ALARM_VALUE.borrow(cs).set(alarm_ticks));
    TIMER.mtimecmp().write_value(u32::MAX);
    TIMER.mtimecmph().write_value((alarm_ticks >> 32) as u32);
    TIMER.mtimecmp().write_value(alarm_ticks as u32);
}

/// Arm an alarm for an absolute microsecond timestamp.
pub fn set_alarm(alarm_us: u64) -> bool {
    let alarm_ticks = micros_to_ticks(alarm_us);
    if alarm_ticks <= now_ticks() {
        disable_alarm();
        return false;
    }
    set_alarm_value(alarm_ticks);
    true
}

/// Check whether the alarm has elapsed.
pub fn alarm_fired() -> bool {
    critical_section::with(|cs| now_ticks() >= ALARM_VALUE.borrow(cs).get())
}

/// Clear the alarm state.
pub fn clear_alarm() {
    disable_alarm();
}

/// Disarm the alarm.
pub fn disable_alarm() {
    critical_section::with(|cs| ALARM_VALUE.borrow(cs).set(u64::MAX));
    TIMER.mtimecmp().write_value(u32::MAX);
    TIMER.mtimecmph().write_value(u32::MAX);
}

/// Re-arm the currently stored alarm.
pub fn enable_alarm() {
    let alarm = critical_section::with(|cs| ALARM_VALUE.borrow(cs).get());
    if alarm != u64::MAX {
        set_alarm_value(alarm);
    }
}

#[cfg(feature = "_mtimer-time-driver")]
pub(crate) fn micros_to_ticks(microseconds: u64) -> u64 {
    if embassy_time_driver::TICK_HZ == NATIVE_TICK_HZ {
        return microseconds;
    }
    let Some(value) = microseconds.checked_mul(NATIVE_TO_TICKS_NUMERATOR) else {
        return u64::MAX;
    };
    u64::div_ceil(value, NATIVE_TO_TICKS_DENOMINATOR)
}

#[cfg(not(feature = "_mtimer-time-driver"))]
fn micros_to_ticks(microseconds: u64) -> u64 {
    let Some(tick_hz) = critical_section::with(|cs| TICK_HZ.borrow(cs).get()) else {
        return microseconds;
    };
    let tick_hz = tick_hz.get() as u128;
    (((microseconds as u128).saturating_mul(tick_hz)).div_ceil(NATIVE_TICK_HZ as u128)).min(u64::MAX as u128) as u64
}

#[cfg(feature = "_mtimer-time-driver")]
pub(crate) fn ticks_to_micros(ticks: u64) -> u64 {
    if embassy_time_driver::TICK_HZ == NATIVE_TICK_HZ {
        return ticks;
    }
    let Some(value) = ticks.checked_mul(TICKS_TO_NATIVE_NUMERATOR) else {
        return u64::MAX;
    };
    value / TICKS_TO_NATIVE_DENOMINATOR
}

#[cfg(not(feature = "_mtimer-time-driver"))]
fn ticks_to_micros(ticks: u64) -> u64 {
    let Some(tick_hz) = critical_section::with(|cs| TICK_HZ.borrow(cs).get()) else {
        return ticks;
    };
    let tick_hz = tick_hz.get() as u128;
    (((ticks as u128).saturating_mul(NATIVE_TICK_HZ as u128)) / tick_hz).min(u64::MAX as u128) as u64
}
