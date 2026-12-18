//! Bluetooth Host Controller Interface (HCI) class.

#[cfg(feature = "device-base")]
pub mod device;

#[cfg(feature = "device-base")]
pub use device::*;
