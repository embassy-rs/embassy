#![allow(unused)]

use crate::pac::crs::vals::Syncsrc;
use crate::pac::{CRS, RCC};
use crate::rcc::{self, SealedRccPeripheral};
use crate::time::Hertz;

/// HSI48 speed
pub const HSI48_FREQ: Hertz = Hertz(48_000_000);

/// Configuration for the HSI48 clock
#[derive(Clone, Copy, Debug)]
pub struct Hsi48Config {
    /// Enable CRS Sync from USB Start Of Frame (SOF) events.
    /// Required if HSI48 is going to be used as USB clock.
    ///
    /// This selects the SVD's `USB` input, which is only one of the two OTG ports: USB1
    /// (OTG_HS) on STM32H7, OTG_FS on STM32H7R/S. The OTG driver switches the CRS to the
    /// other port when that is the one started.
    ///
    /// Other use cases of CRS are not supported yet.
    pub sync_from_usb: bool,
}

impl Hsi48Config {
    pub const fn new() -> Self {
        Self { sync_from_usb: false }
    }
}

impl Default for Hsi48Config {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn init_hsi48(config: Hsi48Config) -> Hertz {
    // Enable VREFINT reference for HSI48 oscillator
    #[cfg(stm32l0)]
    crate::pac::SYSCFG.cfgr3().modify(|w| {
        w.set_enref_hsi48(true);
        w.set_en_vrefint(true);
    });

    // Enable HSI48
    #[cfg(not(any(
        stm32u5, stm32u3, stm32g0, stm32h5, stm32h7, stm32h7rs, stm32u5, stm32wba, stm32f0, stm32c071, stm32g5
    )))]
    let r = RCC.crrcr();
    #[cfg(any(
        stm32u5, stm32u3, stm32g0, stm32h5, stm32h7, stm32h7rs, stm32u5, stm32wba, stm32c071, stm32g5
    ))]
    let r = RCC.cr();
    #[cfg(any(stm32f0))]
    let r = RCC.cr2();

    r.modify(|w| w.set_hsi48on(true));
    while !r.read().hsi48rdy() {}

    if config.sync_from_usb {
        rcc::enable_and_reset::<crate::peripherals::CRS>();

        CRS.cfgr().modify(|w| {
            w.set_syncsrc(Syncsrc::Usb);
        });

        // These are the correct settings for standard USB operation. If other settings
        // are needed there will need to be additional config options for the CRS.
        crate::pac::CRS.cr().modify(|w| {
            w.set_autotrimen(true);
            w.set_cen(true);
        });
    }

    HSI48_FREQ
}

pub(crate) fn disable_hsi48() {
    // disable CRS if it is enabled
    rcc::disable::<crate::peripherals::CRS>();

    // Disable HSI48
    #[cfg(not(any(
        stm32u5, stm32g0, stm32h5, stm32h7, stm32h7rs, stm32u3, stm32wba, stm32f0, stm32c071, stm32g5
    )))]
    let r = RCC.crrcr();
    #[cfg(any(stm32u5, stm32g0, stm32h5, stm32h7, stm32h7rs, stm32u3, stm32wba, stm32c071, stm32g5))]
    let r = RCC.cr();
    #[cfg(any(stm32f0))]
    let r = RCC.cr2();

    r.modify(|w| w.set_hsi48on(false));

    // Disable VREFINT reference for HSI48 oscillator
    #[cfg(stm32l0)]
    crate::pac::SYSCFG.cfgr3().modify(|w| {
        w.set_enref_hsi48(false);
    });
}

macro_rules! hsi48_reg {
    () => {{
        #[cfg(not(any(
            stm32u5, stm32u3, stm32g0, stm32h5, stm32h7, stm32h7rs, stm32wba, stm32f0, stm32c071, stm32g5
        )))]
        let r = RCC.crrcr();
        #[cfg(any(stm32u5, stm32u3, stm32g0, stm32h5, stm32h7, stm32h7rs, stm32wba, stm32c071, stm32g5))]
        let r = RCC.cr();
        #[cfg(any(stm32f0))]
        let r = RCC.cr2();
        r
    }};
}

/// Whether HSI48 is on.
#[cfg(feature = "low-power")]
pub(crate) fn hsi48_enabled() -> bool {
    hsi48_reg!().read().hsi48on()
}

/// Turn HSI48 back on after Stop, without waiting for it. Its configuration is kept.
#[cfg(feature = "low-power")]
pub(crate) fn hsi48_enable() {
    hsi48_reg!().modify(|w| w.set_hsi48on(true));
}

#[cfg(feature = "low-power")]
pub(crate) fn hsi48_wait_ready() {
    while !hsi48_reg!().read().hsi48rdy() {}
}
