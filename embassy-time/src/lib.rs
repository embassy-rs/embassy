#![cfg_attr(not(any(feature = "std", feature = "wasm", test)), no_std)]
#![allow(async_fn_in_trait)]
#![allow(unsafe_op_in_unsafe_fn)]
#![doc = include_str!("../README.md")]
#![allow(clippy::new_without_default)]
#![warn(missing_docs)]
#![deny(missing_debug_implementations)]

//! ## Feature flags
#![doc = document_features::document_features!(feature_label = r#"<span class="stab portability"><code>{feature}</code></span>"#)]

// This mod MUST go first, so that the others see its macros.
pub(crate) mod fmt;

mod delay;
mod duration;
mod instant;
mod timer;

#[cfg(feature = "mock-driver")]
mod driver_mock;

#[cfg(feature = "mock-driver")]
pub use driver_mock::MockDriver;

#[cfg(feature = "cmsdk")]
pub mod driver_cmsdk;
#[cfg(feature = "std")]
mod driver_std;
#[cfg(feature = "wasm")]
mod driver_wasm;

pub use delay::{Delay, block_for, try_block_for};
pub use duration::Duration;
pub use embassy_time_driver::TICK_HZ;
pub use instant::Instant;
pub use timer::{Ticker, TimeoutError, Timer, WithTimeout, try_with_timeout, with_deadline, with_timeout};

const fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

pub(crate) const GCD_1K: u64 = gcd(TICK_HZ, 1_000);
pub(crate) const GCD_1M: u64 = gcd(TICK_HZ, 1_000_000);
pub(crate) const GCD_1G: u64 = gcd(TICK_HZ, 1_000_000_000);

/// Compute `floor(x * num / den)` without intermediate `u64` overflow.
pub(crate) const fn mul_div_floor(x: u64, num: u64, den: u64) -> u64 {
    let q = x / den;
    let r = x % den;
    let lo = if (den - 1) as u128 * (num as u128) <= u64::MAX as u128 {
        (r * num) / den
    } else {
        ((r as u128 * num as u128) / den as u128) as u64
    };
    q * num + lo
}

/// Compute `ceil(x * num / den)` without intermediate `u64` overflow.
pub(crate) const fn mul_div_ceil(x: u64, num: u64, den: u64) -> u64 {
    let q = x / den;
    let r = x % den;
    let lo = if (den - 1) as u128 * (num as u128) <= u64::MAX as u128 {
        u64::div_ceil(r * num, den)
    } else {
        u128::div_ceil(r as u128 * num as u128, den as u128) as u64
    };
    q * num + lo
}

/// Compute `floor(x * num / den)`, returning `None` if the result overflows `u64`.
pub(crate) const fn checked_mul_div_floor(x: u64, num: u64, den: u64) -> Option<u64> {
    let q = x / den;
    let r = x % den;
    let Some(hi) = q.checked_mul(num) else {
        return None;
    };
    let lo = if (den - 1) as u128 * (num as u128) <= u64::MAX as u128 {
        (r * num) / den
    } else {
        ((r as u128 * num as u128) / den as u128) as u64
    };
    hi.checked_add(lo)
}

/// Compute `ceil(x * num / den)`, returning `None` if the result overflows `u64`.
pub(crate) const fn checked_mul_div_ceil(x: u64, num: u64, den: u64) -> Option<u64> {
    let q = x / den;
    let r = x % den;
    let Some(hi) = q.checked_mul(num) else {
        return None;
    };
    let lo = if (den - 1) as u128 * (num as u128) <= u64::MAX as u128 {
        u64::div_ceil(r * num, den)
    } else {
        u128::div_ceil(r as u128 * num as u128, den as u128) as u64
    };
    hi.checked_add(lo)
}

#[cfg(feature = "defmt-timestamp-uptime-s")]
defmt::timestamp! {"{=u64}", Instant::now().as_secs() }

#[cfg(feature = "defmt-timestamp-uptime-ms")]
defmt::timestamp! {"{=u64:ms}", Instant::now().as_millis() }

#[cfg(any(feature = "defmt-timestamp-uptime", feature = "defmt-timestamp-uptime-us"))]
defmt::timestamp! {"{=u64:us}", Instant::now().as_micros() }

#[cfg(feature = "defmt-timestamp-uptime-ts")]
defmt::timestamp! {"{=u64:ts}", Instant::now().as_secs() }

#[cfg(feature = "defmt-timestamp-uptime-tms")]
defmt::timestamp! {"{=u64:tms}", Instant::now().as_millis() }

#[cfg(feature = "defmt-timestamp-uptime-tus")]
defmt::timestamp! {"{=u64:tus}", Instant::now().as_micros() }
