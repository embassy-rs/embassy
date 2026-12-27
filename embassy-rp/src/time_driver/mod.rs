//! Embassy-time timer driver support.
//! -
//! Enable `time-driver` to use a timer as the global [`embassy-time`](https://docs.embassy.dev/embassy-time/)
//! time driver. On RP2040 and RP235x, the default is TIMER(0).
//! On RP235x, `_timer1-time-driver`, `_mtimer-time-driver`, and `_lp-time-driver`
//! select TIMER1, the SIO machine timer, or the always-on timer, respectively.
//! The three selection features are mutually exclusive.
//! `_lp-time-driver` requires the tick frequency to be 1 KHz, since the hardware always is clocked at 1 KHz.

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
