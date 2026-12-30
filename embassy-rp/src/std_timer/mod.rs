//! Standard 64-bit TIMER driver.
//!
//! This module provides an interface similar to the RP2350 `aon_timer` module for the
//! RP2040 `TIMER` peripheral and the RP2350 `TIMER0`/`TIMER1` peripherals.
//! The counter tick frequency is configurable on RP2350 and fixed at 1 MHz on RP2040.

use core::cell::Cell;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, Ordering, compiler_fence};
use core::task::Poll;

use critical_section::Mutex;
use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;
use embassy_time::Duration;

use crate::interrupt::typelevel::{Binding, Interrupt};
use crate::interrupt::{InterruptExt, typelevel};
use crate::pac;

static WAKER: AtomicWaker = AtomicWaker::new();
static ALARM_OCCURRED: AtomicBool = AtomicBool::new(false);

struct AlarmState {
    timestamp: Cell<u64>,
    origin_hw: Cell<u64>,
    origin_value: Cell<u64>,
}

static ALARM_STATE: Mutex<AlarmState> = Mutex::new(AlarmState {
    timestamp: Cell::new(u64::MAX),
    origin_hw: Cell::new(0),
    origin_value: Cell::new(0),
});

/// Initialize RP2350 TIMER0 with the requested tick frequency.
#[cfg(feature = "_rp235x")]
pub fn init_timer0(tick_hz: u64) {
    assert!(tick_hz > 0);
    let tick_hz_u32: u32 = tick_hz.try_into().expect("tick_hz must fit in u32");
    let timer0_cycles = crate::clocks::clk_ref_freq() / tick_hz_u32;
    assert!(timer0_cycles < 512);
    assert!(timer0_cycles > 0);
    assert!(timer0_cycles * tick_hz_u32 == crate::clocks::clk_ref_freq());
    pac::TICKS.timer0_cycles().write(|w| w.0 = timer0_cycles);
    pac::TICKS.timer0_ctrl().write(|w| w.set_enable(true));
}

/// Initialize RP2350 TIMER1 with the requested tick frequency.
#[cfg(feature = "_rp235x")]
pub fn init_timer1(tick_hz: u64) {
    assert!(tick_hz > 0);
    let tick_hz_u32: u32 = tick_hz.try_into().expect("tick_hz must fit in u32");
    let timer1_cycles = crate::clocks::clk_ref_freq() / tick_hz_u32;
    assert!(timer1_cycles < 512);
    assert!(timer1_cycles > 0);
    assert!(timer1_cycles * tick_hz_u32 == crate::clocks::clk_ref_freq());
    pac::TICKS.timer1_cycles().write(|w| w.0 = timer1_cycles);
    pac::TICKS.timer1_ctrl().write(|w| w.set_enable(true));
}

/// Initialize RP2040 TIMER with the fixed 1 MHz tick frequency.
#[cfg(feature = "rp2040")]
pub fn init_timer(tick_hz: u64) {
    if tick_hz != 1_000_000 {
        panic!("RP2040 TIMER only supports tick_hz = 1_000_000");
    }
}

/// Initialize a standard TIMER peripheral.
#[cfg(all(
    feature = "time-driver",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
))]
pub(crate) fn init<T: SealedInstance>(tick_hz: u64) {
    T::init(tick_hz);
}

/// Read the current value of a standard TIMER peripheral.
#[cfg(all(
    feature = "time-driver",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
))]
pub(crate) fn now<T: SealedInstance>() -> u64 {
    T::now()
}

/// Set alarm 0 on a standard TIMER peripheral.
#[cfg(all(
    feature = "time-driver",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
))]
pub(crate) fn set_alarm<T: SealedInstance>(value: u32) {
    T::set_alarm(value);
}

/// Disable alarm 0 on a standard TIMER peripheral.
#[cfg(all(
    feature = "time-driver",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
))]
pub(crate) fn disable_alarm<T: SealedInstance>() {
    T::disable_alarm();
}

/// Enable the alarm interrupt on a standard TIMER peripheral.
#[cfg(all(
    feature = "time-driver",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
))]
pub(crate) fn enable_interrupt<T: SealedInstance>() {
    T::enable_interrupt();
}

/// Unpend and enable the NVIC interrupt for a standard TIMER peripheral.
#[cfg(all(
    feature = "time-driver",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
))]
pub(crate) fn enable_irq<T: SealedInstance>() {
    let interrupt = T::info().interrupt;
    interrupt.unpend();
    unsafe { interrupt.enable() };
}

/// Clear alarm 0's interrupt flag on a standard TIMER peripheral.
#[cfg(all(
    feature = "time-driver",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
))]
pub(crate) fn clear_alarm_interrupt<T: SealedInstance>() {
    T::clear_alarm_interrupt();
}

/// Alarm wake mode configuration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AlarmWakeMode {
    /// Enable the timer interrupt for wake from WFI/WFE.
    WfiOnly,
    /// Not applicable to the standard TIMER peripheral.
    DormantOnly,
    /// Enable the timer interrupt; dormant wake is not supported.
    Both,
    /// Do not enable the timer interrupt.
    Disabled,
}

/// Clock source configuration.
///
/// The standard TIMER peripherals do not expose a clock-source selection.
/// This type is provided to keep configuration source-compatible with the AON timer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ClockSource {
    /// XOSC (accepted for interface compatibility).
    Xosc,
    /// LPOSC (accepted for interface compatibility).
    Lposc,
}

/// Standard TIMER configuration.
#[derive(Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config {
    /// Accepted for interface compatibility; ignored by the standard TIMER.
    pub clock_source: ClockSource,
    /// Accepted for interface compatibility; ignored by the standard TIMER.
    pub clock_freq_khz: u32,
    /// Alarm wake mode.
    pub alarm_wake_mode: AlarmWakeMode,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            clock_source: ClockSource::Xosc,
            clock_freq_khz: 12000,
            alarm_wake_mode: AlarmWakeMode::WfiOnly,
        }
    }
}

/// Standard TIMER errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// The alarm time is in the past.
    AlarmInPast,
}

/// A 64-bit standard TIMER peripheral.
pub struct StdTimer<'d, T: Instance> {
    _inner: Peri<'d, T>,
    _phantom: PhantomData<&'d ()>,
    config: Config,
    tick_hz: u64,
    running: bool,
    origin_hw: u64,
    origin_value: u64,
}

/// Alias for a shorter standard TIMER name.
pub type Timer<'d, T> = StdTimer<'d, T>;

impl<'d, T: Instance> StdTimer<'d, T> {
    /// Create a new standard TIMER instance.
    pub fn new(
        inner: Peri<'d, T>,
        _irq: impl Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: Config,
        tick_hz: u64,
    ) -> Self {
        T::init(tick_hz);
        let info = T::info();
        info.interrupt.unpend();
        unsafe { info.interrupt.enable() };

        let origin_hw = T::now();
        let mut timer = Self {
            _inner: inner,
            _phantom: PhantomData,
            config,
            tick_hz,
            running: true,
            origin_hw,
            origin_value: 0,
        };
        timer.apply_wake_mode(config.alarm_wake_mode);
        timer
    }

    /// Start the counter.
    ///
    /// The hardware counter is always running. This updates the software running state.
    pub fn start(&mut self) {
        if !self.running {
            let now = T::now();
            self.origin_hw = now;
            self.origin_value = self.logical_now_stopped(now);
            self.running = true;
        }
    }

    /// Stop the counter.
    ///
    /// The hardware counter is always running. This updates the software running state.
    pub fn stop(&mut self) {
        if self.running {
            self.origin_value = self.now();
            self.origin_hw = T::now();
            self.running = false;
        }
    }

    /// Check if the counter is running.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Read the current counter value in ticks.
    pub fn now(&self) -> u64 {
        if self.running {
            self.origin_value.wrapping_add(T::now().wrapping_sub(self.origin_hw))
        } else {
            self.origin_value
        }
    }

    fn logical_now_stopped(&self, _now: u64) -> u64 {
        self.origin_value
    }

    /// Set the counter value in ticks.
    ///
    /// The hardware counter is read-only, so this requires the timer to be stopped
    /// and creates a software counter offset.
    pub fn set_counter(&mut self, value_ticks: u64) {
        if self.is_running() {
            panic!("timer must be stopped before setting counter");
        }
        self.origin_value = value_ticks;
        self.origin_hw = T::now();
    }

    /// Set an alarm for a specific counter value (in ticks).
    pub fn set_alarm(&mut self, alarm_ticks: u64) -> Result<(), Error> {
        let current_ticks = self.now();
        if alarm_ticks <= current_ticks {
            return Err(Error::AlarmInPast);
        }

        self.disable_alarm();
        T::clear_alarm_interrupt();

        let hardware_target = self.origin_hw.wrapping_add(alarm_ticks.wrapping_sub(self.origin_value));
        critical_section::with(|cs| {
            let state = ALARM_STATE.borrow(cs);
            state.timestamp.set(alarm_ticks);
            state.origin_hw.set(self.origin_hw);
            state.origin_value.set(self.origin_value);
        });

        T::set_alarm(hardware_target as u32);
        self.apply_wake_mode(self.config.alarm_wake_mode);
        T::enable_alarm();
        Ok(())
    }

    fn apply_wake_mode(&mut self, mode: AlarmWakeMode) {
        match mode {
            AlarmWakeMode::WfiOnly | AlarmWakeMode::Both => T::enable_interrupt(),
            AlarmWakeMode::DormantOnly | AlarmWakeMode::Disabled => T::disable_interrupt(),
        }
    }

    /// Enable the alarm interrupt.
    pub fn enable_alarm_interrupt(&mut self) {
        T::enable_interrupt();
    }

    /// Disable the alarm interrupt.
    pub fn disable_alarm_interrupt(&mut self) {
        T::disable_interrupt();
    }

    /// Set the alarm wake mode.
    pub fn set_wake_mode(&mut self, mode: AlarmWakeMode) {
        self.apply_wake_mode(mode);
        self.config.alarm_wake_mode = mode;
    }

    /// Enable dormant wake (not supported by the standard TIMER).
    pub fn enable_dormant_wake(&mut self) {}

    /// Disable dormant wake (not supported by the standard TIMER).
    pub fn disable_dormant_wake(&mut self) {}

    /// Check if the alarm has fired.
    pub fn alarm_fired(&self) -> bool {
        T::alarm_fired()
    }

    /// Clear the alarm flag.
    pub fn clear_alarm(&mut self) {
        T::clear_alarm_interrupt();
        ALARM_OCCURRED.store(false, Ordering::SeqCst);
    }

    /// Disable the alarm.
    pub fn disable_alarm(&mut self) {
        T::disable_alarm();
    }

    /// Enable the alarm.
    pub fn enable_alarm(&mut self) {
        T::enable_alarm();
    }

    /// Set an alarm to fire after a duration from now.
    pub fn set_alarm_after(&mut self, duration: Duration) -> Result<(), Error> {
        let duration_ticks = duration.as_micros().saturating_mul(self.tick_hz) / 1_000_000;
        let alarm_ticks = self.now().saturating_add(duration_ticks);
        self.set_alarm(alarm_ticks)
    }

    /// Get the current counter value as a duration.
    pub fn elapsed(&self) -> Duration {
        let micros = self.now().saturating_mul(1_000_000) / self.tick_hz;
        Duration::from_micros(micros)
    }

    /// Wait asynchronously for the alarm to fire.
    pub async fn wait_for_alarm(&mut self) {
        poll_fn(|cx| {
            WAKER.register(cx.waker());

            if ALARM_OCCURRED.load(Ordering::SeqCst) {
                ALARM_OCCURRED.store(false, Ordering::SeqCst);
                self.clear_alarm();
                compiler_fence(Ordering::SeqCst);
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

/// Interrupt handler for standard TIMER alarms.
pub struct InterruptHandler<T: Instance> {
    _phantom: PhantomData<T>,
}

impl<T: Instance> InterruptHandler<T> {
    fn check_alarm() {
        T::clear_alarm_interrupt();

        critical_section::with(|cs| {
            let state = ALARM_STATE.borrow(cs);
            let timestamp = state.timestamp.get();
            if timestamp == u64::MAX {
                return;
            }

            let origin_hw = state.origin_hw.get();
            let origin_value = state.origin_value.get();
            let now = origin_value.wrapping_add(T::now().wrapping_sub(origin_hw));

            if timestamp <= now {
                T::disable_alarm();
                state.timestamp.set(u64::MAX);
                ALARM_OCCURRED.store(true, Ordering::SeqCst);
                WAKER.wake();
            } else {
                let hardware_target = origin_hw.wrapping_add(timestamp.wrapping_sub(origin_value));
                T::set_alarm(hardware_target as u32);
            }
        });
    }
}

impl<T: Instance> typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    #[inline(always)]
    unsafe fn on_interrupt() {
        InterruptHandler::<T>::check_alarm();
    }
}

#[doc(hidden)]
pub struct Info {
    pub(crate) interrupt: crate::interrupt::Interrupt,
}

pub(crate) trait SealedInstance {
    fn info() -> &'static Info;
    fn init(tick_hz: u64);
    fn now() -> u64;
    fn set_alarm(value: u32);
    fn enable_alarm();
    fn disable_alarm();
    fn enable_interrupt();
    fn disable_interrupt();
    fn clear_alarm_interrupt();
    fn alarm_fired() -> bool;
}

/// Standard TIMER peripheral instance.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType {
    /// Interrupt for this TIMER instance.
    type Interrupt: Interrupt;
}

macro_rules! impl_instance {
    ($inst:ident, $irq:ident, $timer:path, $init:ident) => {
        impl SealedInstance for crate::peripherals::$inst {
            fn info() -> &'static Info {
                static INFO: Info = Info {
                    interrupt: crate::interrupt::typelevel::$irq::IRQ,
                };
                &INFO
            }

            fn init(tick_hz: u64) {
                $init(tick_hz);
            }

            fn now() -> u64 {
                let timer = $timer;
                loop {
                    let hi = timer.timerawh().read();
                    let lo = timer.timerawl().read();
                    let hi2 = timer.timerawh().read();
                    if hi == hi2 {
                        return ((hi as u64) << 32) | lo as u64;
                    }
                }
            }

            fn set_alarm(value: u32) {
                $timer.alarm(0).write_value(value);
            }

            fn enable_alarm() {
                // RP2040/RP2350 TIMER alarms are armed by writing ALARM0.
            }

            fn disable_alarm() {
                $timer.armed().write(|w| w.set_armed(1 << 0));
            }

            fn enable_interrupt() {
                $timer.inte().write(|w| w.set_alarm(0, true));
            }

            fn disable_interrupt() {
                $timer.inte().write(|w| w.set_alarm(0, false));
            }

            fn clear_alarm_interrupt() {
                $timer.intr().write(|w| w.set_alarm(0, true));
            }

            fn alarm_fired() -> bool {
                $timer.intr().read().alarm(0)
            }
        }
    };
}

#[allow(unused_macros)]
macro_rules! impl_public_instance {
    ($inst:ident, $irq:ident) => {
        impl Instance for crate::peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
}

#[cfg(feature = "rp2040")]
impl_instance!(TIMER, TIMER_IRQ_0, pac::TIMER, init_timer);

#[cfg(feature = "_rp235x")]
impl_instance!(TIMER0, TIMER0_IRQ_0, pac::TIMER0, init_timer0);

#[cfg(feature = "_rp235x")]
impl_instance!(TIMER1, TIMER1_IRQ_0, pac::TIMER1, init_timer1);

#[cfg(feature = "rp2040")]
impl_public_instance!(TIMER, TIMER_IRQ_0);

#[cfg(feature = "_rp235x")]
#[cfg(not(all(
    feature = "time-driver",
    not(feature = "time-driver-timer1"),
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
)))]
impl_public_instance!(TIMER0, TIMER0_IRQ_0);

#[cfg(feature = "_rp235x")]
#[cfg(not(all(
    feature = "time-driver",
    feature = "time-driver-timer1",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime")
)))]
impl_public_instance!(TIMER1, TIMER1_IRQ_0);
