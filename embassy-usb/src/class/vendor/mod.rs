//! Generic Vendor-specific bulk USB class with optional WinUSB and WebUSB support.

#[cfg(feature = "device-base")]
pub mod device;

#[cfg(feature = "device-base")]
pub use device::*;
