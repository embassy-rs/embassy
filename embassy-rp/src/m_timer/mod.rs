//! Machine timer driver for RP2350.
//!
//! This module is available on RP235x without enabling `_mtimer-time-driver`.
//! Counter and alarm values are expressed in microseconds.
//! With `_mtimer-time-driver`, conversions use the compile-time
//! `embassy_time_driver::TICK_HZ` value. Without it, call `init(tick_hz)` with the
//! hardware tick frequency.

use core::cell::Cell;
use core::marker::PhantomData;

use critical_section::Mutex;
use embassy_hal_internal::interrupt::InterruptExt;

use crate::{clocks, interrupt, pac};

const TIMER: pac::sio::Sio = pac::SIO;

#[cfg(feature = "_mtimer-time-driver")]
const fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(feature = "_mtimer-time-driver")]
const GCD_1M: u64 = gcd(embassy_time_driver::TICK_HZ, 1_000_000);
#[cfg(feature = "_mtimer-time-driver")]
const MICROS_TO_TICKS_NUMERATOR: u64 = embassy_time_driver::TICK_HZ / GCD_1M;
#[cfg(feature = "_mtimer-time-driver")]
const MICROS_TO_TICKS_DENOMINATOR: u64 = 1_000_000 / GCD_1M;
#[cfg(feature = "_mtimer-time-driver")]
const TICKS_TO_MICROS_NUMERATOR: u64 = 1_000_000 / GCD_1M;
#[cfg(feature = "_mtimer-time-driver")]
const TICKS_TO_MICROS_DENOMINATOR: u64 = embassy_time_driver::TICK_HZ / GCD_1M;

static ALARM_VALUE: Mutex<Cell<u64>> = Mutex::new(Cell::new(u64::MAX));
#[cfg(not(feature = "_mtimer-time-driver"))]
static TICK_HZ: Mutex<Cell<u32>> = Mutex::new(Cell::new(1_000_000));
static INTERRUPT_HANDLER: Mutex<Cell<Option<fn()>>> = Mutex::new(Cell::new(None));

const POWMAN_PASSWORD: u32 = 0x5AFE << 16;

impl<'d> crate::aon_timer::AonTimer<'d> {
    /// Read the AON timer counter in milliseconds.
    pub fn now_ms() -> u64 {
        loop {
            let upper1 = pac::POWMAN.read_time_upper().read();
            let lower = pac::POWMAN.read_time_lower().read();
            let upper2 = pac::POWMAN.read_time_upper().read();
            if upper1 == upper2 {
                return ((upper1 as u64) << 32) | lower as u64;
            }
        }
    }

    /// Set the AON timer counter value in milliseconds.
    pub fn set_counter_ms(value: u64) {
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

    /// Set the AON alarm value in milliseconds.
    pub fn set_alarm_ms(value: u64) {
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

    /// Disarm the AON alarm.
    pub fn static_disable_alarm() {
        pac::POWMAN.timer().modify(|w| {
            w.0 = (w.0 & 0x0000FFFF) | POWMAN_PASSWORD;
            w.set_alarm_enab(false);
        });
    }

    /// Arm the AON alarm.
    pub fn static_enable_alarm() {
        pac::POWMAN.timer().modify(|w| {
            w.0 = (w.0 & 0x0000FFFF) | POWMAN_PASSWORD;
            w.set_alarm_enab(true);
        });
    }

    /// Clear the AON alarm flag.
    pub fn static_clear_alarm() {
        pac::POWMAN.timer().modify(|w| {
            w.0 = (w.0 & 0x0000FFFF) | POWMAN_PASSWORD;
            w.set_alarm(true);
        });
    }

    /// Initialize the AON timer for use as the low-power time driver.
    pub unsafe fn init_time_driver() {
        let mut reset_timer = rp_pac::powman::regs::Timer(0);
        reset_timer.set_nonsec_write(true);
        pac::POWMAN
            .timer()
            .write_value(rp_pac::powman::regs::Timer(reset_timer.0 | POWMAN_PASSWORD));

        let mut clear_timer = rp_pac::powman::regs::Timer(0);
        clear_timer.set_clear(true);
        clear_timer.set_nonsec_write(true);
        pac::POWMAN
            .timer()
            .write_value(rp_pac::powman::regs::Timer(clear_timer.0 | POWMAN_PASSWORD));

        Self::set_counter_ms(0);

        let mut timer_value = pac::POWMAN.timer().read();
        timer_value.set_use_lposc(true);
        timer_value.set_nonsec_write(true);
        pac::POWMAN
            .timer()
            .write_value(rp_pac::powman::regs::Timer(timer_value.0 | POWMAN_PASSWORD));
        timer_value.set_run(true);
        timer_value.set_alarm_enab(true);
        timer_value.set_pwrup_on_alarm(true);
        pac::POWMAN
            .timer()
            .write_value(rp_pac::powman::regs::Timer(timer_value.0 | POWMAN_PASSWORD));

        pac::POWMAN.inte().modify(|w| w.set_timer(true));
    }
}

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
    critical_section::with(|cs| TICK_HZ.borrow(cs).set(tick_hz));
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
fn micros_to_ticks(microseconds: u64) -> u64 {
    let Some(value) = microseconds.checked_mul(MICROS_TO_TICKS_NUMERATOR) else {
        return u64::MAX;
    };
    u64::div_ceil(value, MICROS_TO_TICKS_DENOMINATOR)
}

#[cfg(not(feature = "_mtimer-time-driver"))]
fn micros_to_ticks(microseconds: u64) -> u64 {
    let tick_hz = critical_section::with(|cs| TICK_HZ.borrow(cs).get()) as u128;
    (((microseconds as u128).saturating_mul(tick_hz)).div_ceil(1_000_000)).min(u64::MAX as u128) as u64
}

#[cfg(feature = "_mtimer-time-driver")]
fn ticks_to_micros(ticks: u64) -> u64 {
    let Some(value) = ticks.checked_mul(TICKS_TO_MICROS_NUMERATOR) else {
        return u64::MAX;
    };
    value / TICKS_TO_MICROS_DENOMINATOR
}

#[cfg(not(feature = "_mtimer-time-driver"))]
fn ticks_to_micros(ticks: u64) -> u64 {
    let tick_hz = critical_section::with(|cs| TICK_HZ.borrow(cs).get()) as u128;
    (((ticks as u128).saturating_mul(1_000_000)) / tick_hz).min(u64::MAX as u128) as u64
}
