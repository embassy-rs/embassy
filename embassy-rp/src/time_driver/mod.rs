use core::cell::Cell;

#[cfg(all(
    feature = "rp2040",
    any(
        feature = "_timer1-time-driver",
        feature = "_lp-time-driver",
        feature = "_mtimer-time-driver"
    )
))]
compile_error!("alternative time drivers are only supported on RP235x");

#[cfg(any(
    all(feature = "_lp-time-driver", feature = "_mtimer-time-driver"),
    all(feature = "_lp-time-driver", feature = "_timer1-time-driver"),
    all(feature = "_mtimer-time-driver", feature = "_timer1-time-driver")
))]
compile_error!("_timer1-time-driver, _lp-time-driver, and _mtimer-time-driver are mutually exclusive");

//#[cfg(feature = "low-power")]
//use critical_section::CriticalSection;
//
// Common AlarmState struct used by both implementations
pub(crate) struct AlarmState {
    pub(crate) timestamp: Cell<u64>,
}
//
//unsafe impl Send for AlarmState {}
//
//impl AlarmState {
//    pub(crate) const fn new() -> Self {
//        Self {
//            timestamp: Cell::new(u64::MAX),
//        }
//    }
//}
//
//#[cfg(feature = "low-power")]
//pub(crate) trait LPTimeDriver {
//    /// Compute the approximate amount of time until the next alarm
//    fn time_until_next_alarm(&self, cs: CriticalSection) -> embassy_time::Duration;
//
//    /// Set the minimum pause time beyond which the executor will enter a low-power state.
//    fn set_min_stop_pause(&self, cs: CriticalSection, min_stop_pause: embassy_time::Duration);
//
//    /// Pause the timer if ready; return err if not
//    fn pause_time(&self, cs: CriticalSection) -> Result<(), ()>;
//
//    /// Resume the timer with the given offset
//    fn resume_time(&self, cs: CriticalSection);
//}
//
#[cfg_attr(
    all(
        feature = "_lp-time-driver",
        not(feature = "_mtimer-time-driver"),
        not(feature = "_timer1-time-driver")
    ),
    path = "time_driver_lp.rs"
)]
#[cfg_attr(
    all(
        feature = "_mtimer-time-driver",
        not(feature = "_lp-time-driver"),
        not(feature = "_timer1-time-driver")
    ),
    path = "time_driver_mtime.rs"
)]
#[cfg_attr(
    any(
        feature = "_timer1-time-driver",
        all(not(feature = "_lp-time-driver"), not(feature = "_mtimer-time-driver")),
        all(feature = "_lp-time-driver", feature = "_mtimer-time-driver")
    ),
    path = "time_driver_0_1.rs"
)]
mod driver;
pub(crate) use driver::*;
