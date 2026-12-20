//! Machine timer driver for RP2350.
//!
//! This module is available on RP235x without enabling `_mtimer-time-driver`.
//! Counter and alarm values are expressed in microseconds.

use core::cell::Cell;
use core::marker::PhantomData;

use critical_section::Mutex;
use embassy_hal_internal::interrupt::InterruptExt;

use crate::{clocks, interrupt, pac};

const TIMER: pac::sio::Sio = pac::SIO;

static ALARM_VALUE: Mutex<Cell<u64>> = Mutex::new(Cell::new(u64::MAX));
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
        now()
    }

    /// Set the counter value in microseconds.
    pub fn set_counter(&mut self, value_us: u64) {
        if self.is_running() {
            panic!("timer must be stopped before setting counter");
        }
        set_counter(value_us);
    }

    /// Set an alarm for a specific counter value in microseconds.
    pub fn set_alarm(&mut self, alarm_us: u64) -> Result<(), Error> {
        if alarm_us <= now() {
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
pub unsafe fn init() {
    const TICK_HZ: u32 = 1_000_000;

    let timer_cycles = clocks::clk_ref_freq() / TICK_HZ;
    assert!(timer_cycles < 512);
    assert!(timer_cycles > 0);
    assert!(timer_cycles * TICK_HZ == clocks::clk_ref_freq());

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

/// Read the 64-bit counter value in microseconds.
pub fn now() -> u64 {
    loop {
        let hi = TIMER.mtimeh().read();
        let lo = TIMER.mtime().read();
        let hi2 = TIMER.mtimeh().read();
        if hi == hi2 {
            return ((hi as u64) << 32) | lo as u64;
        }
    }
}

/// Set the counter value in microseconds.
pub fn set_counter(value_us: u64) {
    TIMER.mtime().write_value(value_us as u32);
    TIMER.mtimeh().write_value((value_us >> 32) as u32);
}

/// Set the machine-timer compare value.
pub fn set_alarm_value(alarm_us: u64) {
    critical_section::with(|cs| ALARM_VALUE.borrow(cs).set(alarm_us));
    TIMER.mtimecmp().write_value(u32::MAX);
    TIMER.mtimecmph().write_value((alarm_us >> 32) as u32);
    TIMER.mtimecmp().write_value(alarm_us as u32);
}

/// Arm an alarm for an absolute microsecond timestamp.
pub fn set_alarm(alarm_us: u64) -> bool {
    if alarm_us <= now() {
        disable_alarm();
        return false;
    }
    set_alarm_value(alarm_us);
    true
}

/// Check whether the alarm has elapsed.
pub fn alarm_fired() -> bool {
    critical_section::with(|cs| now() >= ALARM_VALUE.borrow(cs).get())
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
