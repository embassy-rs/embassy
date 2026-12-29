//! Embassy time driver implementation.

#[cfg(feature = "time-driver-aon")]
#[path = "aon_time_driver.rs"]
mod aon_time_driver;

#[cfg(feature = "time-driver-mtime")]
#[path = "mtime_time_driver.rs"]
mod mtime_time_driver;

#[cfg(not(any(
    feature = "time-driver-aon",
    feature = "time-driver-mtime"
)))]
#[path = "std_time_driver.rs"]
mod std_time_driver;

/// Initialize the configured embassy-time driver.
pub unsafe fn init() {
    #[cfg(feature = "time-driver-aon")]
    unsafe {
        aon_time_driver::init();
    }

    #[cfg(feature = "time-driver-mtime")]
    unsafe {
        mtime_time_driver::init();
    }

    #[cfg(not(any(
        feature = "time-driver-aon",
        feature = "time-driver-mtime"
    )))]
    unsafe {
        std_time_driver::init();
    }
}
