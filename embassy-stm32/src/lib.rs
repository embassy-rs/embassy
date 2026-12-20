#![cfg_attr(not(test), no_std)]
#![allow(async_fn_in_trait)]
#![allow(unsafe_op_in_unsafe_fn)]
#![cfg_attr(
    docsrs,
    doc = "<div style='padding:30px;background:#810;color:#fff;text-align:center;'><p>You might want to <a href='https://docs.embassy.dev/embassy-stm32'>browse the `embassy-stm32` documentation on the Embassy website</a> instead.</p><p>The documentation here on `docs.rs` is built for a single chip only (stm32h7, stm32h7rs55 in particular), while on the Embassy website you can pick your exact chip from the top menu. Available peripherals and their APIs change depending on the chip.</p></div>\n\n"
)]
#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

//! ## Feature flags
#![doc = document_features::document_features!(feature_label = r#"<span class="stab portability"><code>{feature}</code></span>"#)]

// This must go FIRST so that all the other modules see its macros.
mod fmt;
// workaround https://github.com/rust-lang/rust-analyzer/issues/23656
#[macro_use]
extern crate core;
include!(concat!(env!("OUT_DIR"), "/_macros.rs"));

// Utilities
mod atomic;
mod macros;
pub mod time;
mod wait;
/// Operating modes for peripherals.
pub mod mode {
    use core::marker::PhantomData;

    use crate::interrupt::typelevel::{Binding, Handler, Interrupt};

    /// Interrupt Handler with bindings autoimplemented for all Irq structs.
    #[derive(Clone, Copy)]
    pub struct NoHandler<I: Interrupt> {
        _marker: PhantomData<I>,
    }

    impl<I: Interrupt> Handler<I> for NoHandler<I> {
        unsafe fn on_interrupt() {}
    }

    unsafe impl<T: Copy, I: Interrupt> Binding<I, NoHandler<I>> for T {}

    pub(crate) trait SealedMode {
        #[allow(dead_code)]
        const ASYNC: bool;
        /// `T` in blocking mode, `()` in async mode.
        #[allow(dead_code)]
        type IfBlocking<T>;
        /// `T` in async mode, `()` in blocking mode.
        #[allow(dead_code)]
        type IfAsync<T>;
        /// `Some(v)` in async mode, `None` in blocking mode.
        #[allow(dead_code)]
        fn if_async_ref<T>(v: &Self::IfAsync<T>) -> Option<&T>;
    }

    /// Operating mode for a peripheral.
    #[allow(private_bounds)]
    pub trait Mode: SealedMode {}

    macro_rules! impl_mode {
        ($name:ident, $async: expr, $if_blocking:ty, $if_async:ty, |$v:ident| $if_async_ref:expr) => {
            impl SealedMode for $name {
                const ASYNC: bool = $async;
                type IfBlocking<T> = $if_blocking;
                type IfAsync<T> = $if_async;
                fn if_async_ref<T>($v: &Self::IfAsync<T>) -> Option<&T> {
                    $if_async_ref
                }
            }
            impl Mode for $name {}
        };
    }

    /// Blocking mode.
    #[derive(Clone, Copy)]
    pub struct Blocking;
    /// Async mode.
    #[derive(Clone, Copy)]
    pub struct Async;

    impl_mode!(Blocking, false, T, (), |_v| None);
    impl_mode!(Async, true, (), T, |v| Some(v));
}

// Always-present hardware
pub mod dma;
pub mod gpio;
pub mod rcc;
#[cfg(feature = "_time-driver")]
mod time_driver;
pub mod timer;

#[cfg(any(adf, mdf))]
pub(crate) mod dflt;

// Sometimes-present hardware

#[cfg(adc)]
pub mod adc;
#[cfg(adf)]
pub mod adf;
#[cfg(aes)]
pub mod aes;
#[cfg(backup_sram)]
pub mod backup_sram;
#[cfg(can)]
pub mod can;
#[cfg(any(comp_u5, comp_v1, comp_v2, comp_u0))]
pub mod comp;
#[cfg(all(cordic, not(stm32c5)))]
pub mod cordic;
#[cfg(any(aes, saes, cryp))]
mod crypto;
#[cfg(all(
    any(aes, cryp),
    any(
        feature = "embassy-crypto-aes128-ecb",
        feature = "embassy-crypto-aes128-cbc",
        feature = "embassy-crypto-aes128-ctr",
        feature = "embassy-crypto-aes128-gcm",
        feature = "embassy-crypto-aes128-ccm",
        feature = "embassy-crypto-aes128-cmac",
        feature = "embassy-crypto-aes256-ecb",
        feature = "embassy-crypto-aes256-cbc",
        feature = "embassy-crypto-aes256-ctr",
        feature = "embassy-crypto-aes256-gcm",
        feature = "embassy-crypto-aes256-ccm",
        feature = "embassy-crypto-aes256-cmac",
    )
))]
mod crypto_driver;

// Each `embassy-crypto-*` feature registers a hardware driver for one
// `embassy-crypto` operation. Enabling one the chip cannot serve is an error,
// not a silent fallback to nothing.
macro_rules! require_crypto_feature {
    ([$($feature:literal),* $(,)?], $cfg:meta, $msg:literal) => {
        $(
            #[cfg(all(feature = $feature, not($cfg)))]
            compile_error!(concat!("the `", $feature, "` feature is enabled, but ", $msg));
        )*
    };
}

// HASH. `hash_v1` (F2, F415, F417) has SHA-1 and MD5 only, `hash_v3` has no MD5.
require_crypto_feature!(
    ["embassy-crypto-md5"],
    any(hash_v1, hash_v2, hash_v4),
    "this chip has no HASH peripheral with MD5"
);
require_crypto_feature!(
    ["embassy-crypto-sha1", "embassy-crypto-hmac-sha1"],
    hash,
    "this chip has no HASH peripheral"
);
require_crypto_feature!(
    [
        "embassy-crypto-sha224",
        "embassy-crypto-sha256",
        "embassy-crypto-hmac-sha224",
        "embassy-crypto-hmac-sha256",
    ],
    any(hash_v2, hash_v3, hash_v4),
    "this chip has no HASH peripheral with SHA-224 and SHA-256"
);
require_crypto_feature!(
    [
        "embassy-crypto-sha384",
        "embassy-crypto-sha512",
        "embassy-crypto-sha512-224",
        "embassy-crypto-sha512-256",
        "embassy-crypto-hmac-sha384",
        "embassy-crypto-hmac-sha512",
        "embassy-crypto-hmac-sha512-224",
        "embassy-crypto-hmac-sha512-256",
    ],
    hash_v3,
    "this chip has no HASH peripheral with SHA-512"
);
require_crypto_feature!(
    [
        "embassy-crypto-sha3-224",
        "embassy-crypto-sha3-256",
        "embassy-crypto-sha3-384",
        "embassy-crypto-sha3-512",
        "embassy-crypto-hmac-sha3-224",
        "embassy-crypto-hmac-sha3-256",
        "embassy-crypto-hmac-sha3-384",
        "embassy-crypto-hmac-sha3-512",
        "embassy-crypto-shake128",
        "embassy-crypto-shake256",
    ],
    stm32h5ef,
    "this chip has no HASH peripheral with SHA-3"
);

require_crypto_feature!(
    ["embassy-crypto-saes"],
    all(aes, saes),
    "this chip does not have both an AES and a SAES peripheral"
);
require_crypto_feature!(
    [
        "embassy-crypto-aes128-ecb",
        "embassy-crypto-aes128-cbc",
        "embassy-crypto-aes128-ctr",
        "embassy-crypto-aes128-gcm",
        "embassy-crypto-aes128-ccm",
        "embassy-crypto-aes128-cmac",
        "embassy-crypto-aes256-ecb",
        "embassy-crypto-aes256-cbc",
        "embassy-crypto-aes256-ctr",
        "embassy-crypto-aes256-gcm",
        "embassy-crypto-aes256-ccm",
        "embassy-crypto-aes256-cmac",
    ],
    any(aes, cryp),
    "this chip has no AES or CRYP peripheral"
);
require_crypto_feature!(
    [
        "embassy-crypto-aes256-ecb",
        "embassy-crypto-aes256-cbc",
        "embassy-crypto-aes256-ctr",
        "embassy-crypto-aes256-gcm",
        "embassy-crypto-aes256-ccm",
        "embassy-crypto-aes256-cmac",
    ],
    not(aes_v1),
    "the AES peripheral of this chip has no 256-bit keys"
);
require_crypto_feature!(
    [
        "embassy-crypto-aes128-gcm",
        "embassy-crypto-aes128-ccm",
        "embassy-crypto-aes256-gcm",
        "embassy-crypto-aes256-ccm",
    ],
    not(any(aes_v1, cryp_v1)),
    "the AES or CRYP peripheral of this chip has no GCM or CCM"
);
require_crypto_feature!(
    [
        "embassy-crypto-aes128-gcm",
        "embassy-crypto-aes128-ccm",
        "embassy-crypto-aes256-gcm",
        "embassy-crypto-aes256-ccm",
        "embassy-crypto-aes128-ctr",
        "embassy-crypto-aes256-ctr",
    ],
    not(all(feature = "embassy-crypto-saes", saes_v1b)),
    "the SAES peripheral of this chip has no GCM, CCM or CTR (without `embassy-crypto-saes` the AES peripheral serves them)"
);

// RNG and PKA.
require_crypto_feature!(["embassy-crypto-rng"], rng, "this chip has no RNG peripheral");
require_crypto_feature!(
    [
        "embassy-crypto-p256-arith",
        "embassy-crypto-p256-ecdh",
        "embassy-crypto-p256-ecdsa",
        "embassy-crypto-p384-arith",
        "embassy-crypto-p384-ecdh",
        "embassy-crypto-p384-ecdsa",
    ],
    pka,
    "this chip has no PKA peripheral"
);

#[cfg(not(any(comp_u5, comp_v1, comp_v2, comp_u0)))]
pub mod comp {
    //! Comp stub module to provide consistent API

    /// Comp stub peripheral type
    pub trait Instance: embassy_hal_internal::PeripheralType + 'static {}
    impl<T: embassy_hal_internal::PeripheralType + 'static> Instance for T {}

    pin_trait!(OutputPin, Instance);
}

// Stub macros for COMP pin implementations when comp module is not compiled.
// These are needed because build.rs generates macro calls for all chips with COMP,
// but the actual macros are only defined in the comp module.
#[cfg(all(comp, not(any(comp_u5, comp_v1, comp_v2, comp_u0))))]
#[allow(unused_macros)]
macro_rules! impl_comp_inp_pin {
    ($inst:ident, $pin:ident, $ch:expr) => {};
}
#[cfg(all(comp, not(any(comp_u5, comp_v1, comp_v2, comp_u0))))]
#[allow(unused_macros)]
macro_rules! impl_comp_inm_pin {
    ($inst:ident, $pin:ident, $ch:expr) => {};
}
#[cfg(any(ipcc, hsem))]
pub mod cpu;
#[cfg(crc)]
pub mod crc;
#[cfg(cryp)]
pub mod cryp;
#[cfg(csi)]
pub mod csi;
#[cfg(dac)]
pub mod dac;
#[cfg(dcmi)]
pub mod dcmi;
#[cfg(dcmipp)]
pub mod dcmipp;
#[cfg(dlybsd)]
pub mod dlyb;
#[cfg(dma2d)]
pub mod dma2d;
#[cfg(dsihost)]
pub mod dsihost;
#[cfg(all(dts, not(stm32g5)))]
pub mod dts;
#[cfg(eth)]
pub mod eth;
pub mod exti;
#[cfg(flash)]
pub mod flash;
#[cfg(fmac)]
pub mod fmac;
#[cfg(any(fmc, fsmc))]
pub mod fmc;
#[cfg(any(gfxmmu_v2, gfxmmu_n6))]
pub mod gfxmmu;
#[cfg(hash)]
pub mod hash;
#[cfg(hrtim)]
pub mod hrtim;
#[cfg(hsem)]
pub mod hsem;
#[cfg(hspi)]
pub mod hspi;
#[cfg(i2c)]
pub mod i2c;
#[cfg(any(spi_v1_i2s, spi_v2_i2s, spi_v3_i2s, spi_v4_i2s, spi_v5_i2s))]
pub mod i2s;
#[cfg(all(icache, not(stm32c5)))]
pub mod icache;
#[cfg(any(stm32wb, stm32wl5x))]
pub mod ipcc;
// JPEG is unavailable on some families (e.g. H7 uses different DMA signal names).
#[cfg(all(jpeg, any(stm32h5, stm32n6, stm32u5f9, stm32u5g9)))]
pub mod jpeg;
#[cfg(lcd)]
pub mod lcd;
#[cfg(feature = "low-power")]
pub mod low_power;
#[cfg(lptim)]
pub mod lptim;
#[cfg(ltdc)]
pub mod ltdc;
#[cfg(mdf)]
pub mod mdf;
#[cfg(npu)]
pub mod npu;
#[cfg(opamp)]
pub mod opamp;
#[cfg(octospi)]
pub mod ospi;
#[cfg(pka)]
pub mod pka;
#[cfg(quadspi)]
pub mod qspi;
#[cfg(rifsc)]
pub mod rif;
#[cfg(rng)]
pub mod rng;
#[cfg(rtc)]
#[cfg_attr(rtc_v1, path = "rtc/v1.rs")]
pub mod rtc;
#[cfg(saes)]
pub mod saes;
#[cfg(sai)]
pub mod sai;
#[cfg(any(sdmmc_v1, sdmmc_v2, sdmmc_v3))]
pub mod sdmmc;
#[cfg(spdifrx)]
pub mod spdifrx;
#[cfg(spi)]
pub mod spi;
#[cfg(all(stm32wl, not(feature = "_core-cm0p"), feature = "time"))]
pub mod subghz;
#[cfg(any(
    tamp_g0, tamp_g4, tamp_g5, tamp_h5, tamp_l5, tamp_u3, tamp_u5, tamp_wba, tamp_wl, tamp_n6
))]
pub mod tamp;
#[cfg(tsc)]
pub mod tsc;
#[cfg(ucpd)]
pub mod ucpd;
#[cfg(uid)]
pub mod uid;
#[cfg(usart)]
pub mod usart;
#[cfg(any(usb, otg))]
pub mod usb;
#[cfg(vrefbuf)]
pub mod vrefbuf;
#[cfg(iwdg)]
pub mod wdg;
#[cfg(xspi)]
pub mod xspi;

#[cfg(feature = "_executor")]
pub mod executor;

// This must go last, so that it sees all the impl_foo! macros defined earlier.
pub(crate) mod _generated {
    #![allow(dead_code)]
    #![allow(unused_imports)]
    #![allow(non_snake_case)]
    #![allow(missing_docs)]

    include!(concat!(env!("OUT_DIR"), "/_generated.rs"));
}

pub use crate::_generated::interrupt;

/// Generated list of triggers to use in the `timer`, `adc`, `dac`, and other modules.
pub mod triggers {
    #[allow(unused_imports)]
    pub use crate::_generated::triggers::*;
}

/// Macro to bind interrupts to handlers.
///
/// This defines the right interrupt handlers, and creates a unit struct (like `struct Irqs;`)
/// and implements the right [`Binding`](crate::interrupt::typelevel::Binding)s for it. You can pass this struct to drivers to
/// prove at compile-time that the right interrupts have been bound.
///
/// Example of how to bind one interrupt:
///
/// ```rust,ignore
/// use embassy_stm32::{bind_interrupts, usb, peripherals};
///
/// bind_interrupts!(struct Irqs {
///     OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
/// });
/// ```
///
/// Example of how to bind multiple interrupts, and multiple handlers to each interrupt, in a single macro invocation:
///
/// ```rust,ignore
/// use embassy_stm32::{bind_interrupts, i2c, peripherals};
///
/// bind_interrupts!(
///     /// Binds the I2C interrupts.
///     struct Irqs {
///         I2C1 => i2c::EventInterruptHandler<peripherals::I2C1>, i2c::ErrorInterruptHandler<peripherals::I2C1>;
///         I2C2_3 => i2c::EventInterruptHandler<peripherals::I2C2>, i2c::ErrorInterruptHandler<peripherals::I2C2>,
///             i2c::EventInterruptHandler<peripherals::I2C3>, i2c::ErrorInterruptHandler<peripherals::I2C3>;
///     }
/// );
/// ```
///
/// Some chips collate multiple interrupt signals into a single interrupt vector. In the above example, I2C2_3 is a
/// single vector which is activated by events and errors on both peripherals I2C2 and I2C3. Check your chip's list
/// of interrupt vectors if you get an unexpected compile error trying to bind the standard name.
// developer note: this macro can't be in `embassy-hal-internal` due to the use of `$crate`.
#[macro_export]
macro_rules! bind_interrupts {
    ($(#[$outer:meta])* $vis:vis struct $name:ident {
        $(
            $(#[doc = $doc:literal])*
            $(#[cfg($cond_irq:meta)])?
            $irq:ident => $(
                $(#[cfg($cond_handler:meta)])?
                $handler:ty
            ),*;
        )*
    }) => {
        #[derive(Copy, Clone)]
        $(#[$outer])*
        $vis struct $name;

        $(
            #[allow(non_snake_case)]
            #[unsafe(no_mangle)]
            $(#[cfg($cond_irq)])?
            $(#[doc = $doc])*
            unsafe extern "C" fn $irq() {
                unsafe {
                    $(
                        $(#[cfg($cond_handler)])?
                        <$handler as $crate::interrupt::typelevel::Handler<$crate::interrupt::typelevel::$irq>>::on_interrupt();

                    )*
                }
            }

            $(#[cfg($cond_irq)])?
            $crate::bind_interrupts!(@inner
                $(
                    $(#[cfg($cond_handler)])?
                    unsafe impl $crate::interrupt::typelevel::Binding<$crate::interrupt::typelevel::$irq, $handler> for $name {}
                )*
            );
        )*
    };
    (@inner $($t:tt)*) => {
        $($t)*
    }
}

// Reexports
pub use _generated::{Peripherals, peripherals};
pub use embassy_hal_internal::{Peri, PeripheralType};
#[cfg(feature = "unstable-pac")]
pub use stm32_metapac as pac;
#[cfg(not(feature = "unstable-pac"))]
pub(crate) use stm32_metapac as pac;

use crate::interrupt::Priority;
#[cfg(feature = "rt")]
pub use crate::pac::NVIC_PRIO_BITS;

/// `embassy-stm32` global configuration.
#[non_exhaustive]
#[derive(Clone, Copy)]
pub struct Config {
    /// RCC config.
    pub rcc: rcc::Config,

    #[cfg(feature = "low-power")]
    /// RTC config.
    ///
    /// Unless a low-power timer is the time driver, the RTC measures the time spent in Stop mode,
    /// and `init` configures it with this. Pass the same config to [`rtc::Rtc::new`].
    pub rtc: rtc::RtcConfig,

    #[cfg(feature = "low-power")]
    /// Minimum time to stop.
    ///
    /// Stop mode is only entered if the next timer alarm is further away than this duration
    /// (plus the time-driver wakeup margin). Defaults to `0` (`Duration::from_micros(0)`),
    /// meaning Stop mode is entered whenever peripherals permit it.
    ///
    /// This trades energy against latency; it is not an accuracy guarantee. Unless a low-power
    /// timer is the time driver, time spent in Stop is measured at the RTC subsecond
    /// resolution, so a Stop shorter than one tick is refused and spent in `WFI` instead. For a
    /// region whose timing must be precise, hold a [`rcc::WakeGuard`] instead of tuning this.
    pub min_stop_pause: embassy_time::Duration,

    /// Enable debug during sleep and stop.
    ///
    /// May increase power consumption. Defaults to true.
    #[cfg(dbgmcu)]
    pub enable_debug_during_sleep: bool,

    /// Stop the IWDG while a debugger halts the core. Defaults to false.
    #[cfg(dbgmcu)]
    pub freeze_iwdg_when_halted: bool,

    /// On low-power boards (eg. `stm32l4`, `stm32l5`, `stm32wba` and `stm32u5`),
    /// some GPIO pins are powered by an auxiliary, independent power supply (`VDDIO2`),
    /// which needs to be enabled before these pins can be used.
    ///
    /// May increase power consumption. Defaults to true.
    #[cfg(any(stm32l4, stm32l5, stm32u5, stm32u3, stm32wba))]
    pub enable_independent_io_supply: bool,

    /// Enable the I/O compensation cells for the VDD pins, and for the VDDIO2 pins with
    /// [`enable_independent_io_supply`](Self::enable_independent_io_supply). For pins switching
    /// at high speed. Defaults to false.
    #[cfg(any(stm32u5, stm32u3, stm32wba))]
    pub enable_io_compensation: bool,

    /// Enable ultra-low-power BOR0 mode (discontinuous BOR monitoring) in
    /// Stop 1 and Standby modes.
    ///
    /// This must be set to reach the lowest power consumption in low-power modes.
    ///
    /// **Constraints:**
    /// - Must not be set when autonomous peripherals use HSI as kernel clock.
    /// - Only effective when BOR levels 1-4 and PVD are disabled; when they
    ///   are enabled, continuous mode applies regardless of this setting.
    ///
    /// Defaults to `false` (disabled).
    #[cfg(stm32wba)]
    pub enable_ulpmen: bool,

    /// Supply Vcore from the SMPS instead of the LDO.
    #[cfg(stm32wba)]
    pub enable_smps: bool,

    /// Supply the radio PA regulator from VDD11 and bypass it (requires `enable_smps`).
    #[cfg(stm32wba)]
    pub radio_pa_from_vdd11: bool,

    /// Enable flash fast wakeup from Stop 0/1 modes.
    ///
    /// When `true`, flash stays in normal mode during stop (faster wakeup,
    /// higher power). When `false` (default), flash enters low-power mode
    /// (slower wakeup, lower power).
    ///
    /// Defaults to `false`.
    #[cfg(stm32wba)]
    pub flash_fast_wakeup: bool,

    /// SRAM power-down configuration for Stop modes.
    ///
    /// Controls which SRAM pages are powered down when entering Stop 0 or
    /// Stop 1 modes. Powered-down pages lose their content but reduce
    /// current draw.
    ///
    /// Defaults to all SRAM retained.
    #[cfg(stm32wba)]
    pub stop_mode_sram: rcc::StopModeSramConfig,

    /// Enable the I/O analog switch voltage booster.
    ///
    /// The analog switch between a GPIO and the ADC (or comparator, or operational amplifier) has
    /// a much higher resistance when the analog supply is low, which distorts conversions of pin
    /// channels unless they are given a much longer sample time. The reference manuals ask for
    /// this booster below 2.4 V (2.7 V on the H5, H7 and H7RS). It draws extra current, so it is
    /// off by default.
    ///
    /// On boards where only VDDA is low and VDD is not, the analog switches can instead be
    /// supplied from VDD, which this option does not do.
    #[cfg(any(
        stm32g0,
        stm32g4,
        stm32l4,
        stm32l4_plus,
        stm32l5,
        stm32u0,
        stm32u3,
        stm32u5,
        stm32wb,
        stm32wba,
        stm32wl,
        stm32h5,
        stm32h7,
        stm32h7rs
    ))]
    pub enable_analog_switch_booster: bool,

    /// On the U5 series all analog peripherals are powered by a separate supply.
    #[cfg(any(stm32u5, stm32u3))]
    pub enable_independent_analog_supply: bool,

    /// BDMA interrupt priority.
    ///
    /// Defaults to P0 (highest).
    #[cfg(bdma)]
    pub bdma_interrupt_priority: Priority,

    /// DMA interrupt priority.
    ///
    /// Defaults to P0 (highest).
    #[cfg(dma)]
    pub dma_interrupt_priority: Priority,

    /// GPDMA interrupt priority.
    ///
    /// Defaults to P0 (highest).
    #[cfg(any(gpdma, lpdma))]
    pub gpdma_interrupt_priority: Priority,

    /// MDMA interrupt priority.
    ///
    /// Defaults to P0 (highest).
    #[cfg(mdma)]
    pub mdma_interrupt_priority: Priority,

    /// Enables UCPD1 dead battery functionality.
    ///
    /// Defaults to false (disabled).
    #[cfg(peri_ucpd1)]
    pub enable_ucpd1_dead_battery: bool,

    /// Enables UCPD2 dead battery functionality.
    ///
    /// Defaults to false (disabled).
    #[cfg(peri_ucpd2)]
    pub enable_ucpd2_dead_battery: bool,

    /// Allows JTAG pins to be used for GPIO
    #[cfg(stm32f1)]
    pub swj: gpio::SwjCfg,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            rcc: Default::default(),
            #[cfg(feature = "low-power")]
            rtc: Default::default(),
            #[cfg(feature = "low-power")]
            min_stop_pause: embassy_time::Duration::from_micros(0),
            #[cfg(dbgmcu)]
            enable_debug_during_sleep: true,
            #[cfg(dbgmcu)]
            freeze_iwdg_when_halted: false,
            #[cfg(any(stm32l4, stm32l5, stm32u5, stm32u3, stm32wba))]
            enable_independent_io_supply: true,
            #[cfg(any(stm32u5, stm32u3, stm32wba))]
            enable_io_compensation: false,
            #[cfg(stm32wba)]
            enable_ulpmen: false,
            #[cfg(stm32wba)]
            enable_smps: false,
            #[cfg(stm32wba)]
            radio_pa_from_vdd11: false,
            #[cfg(stm32wba)]
            flash_fast_wakeup: false,
            #[cfg(stm32wba)]
            stop_mode_sram: rcc::StopModeSramConfig::default(),
            #[cfg(any(
                stm32g0,
                stm32g4,
                stm32l4,
                stm32l4_plus,
                stm32l5,
                stm32u0,
                stm32u3,
                stm32u5,
                stm32wb,
                stm32wba,
                stm32wl,
                stm32h5,
                stm32h7,
                stm32h7rs
            ))]
            enable_analog_switch_booster: false,
            #[cfg(any(stm32u5, stm32u3))]
            enable_independent_analog_supply: true,
            #[cfg(bdma)]
            bdma_interrupt_priority: Priority::P0,
            #[cfg(dma)]
            dma_interrupt_priority: Priority::P0,
            #[cfg(any(gpdma, lpdma))]
            gpdma_interrupt_priority: Priority::P0,
            #[cfg(mdma)]
            mdma_interrupt_priority: Priority::P0,
            #[cfg(peri_ucpd1)]
            enable_ucpd1_dead_battery: false,
            #[cfg(peri_ucpd2)]
            enable_ucpd2_dead_battery: false,
            #[cfg(stm32f1)]
            swj: Default::default(),
        }
    }
}

/// Initialize the `embassy-stm32` HAL with the provided configuration.
///
/// This returns the peripheral singletons that can be used for creating drivers.
///
/// This should only be called once at startup, otherwise it panics.
#[cfg(not(feature = "_dual-core"))]
pub fn init(config: Config) -> Peripherals {
    init_hw(config)
}

#[cfg(feature = "_dual-core")]
mod dual_core {
    use core::cell::UnsafeCell;
    use core::mem::MaybeUninit;

    use rcc::Clocks;

    use super::*;

    /// Object containing data that embassy needs to share between cores.
    ///
    /// It cannot be initialized by the user. The intended use is:
    ///
    /// ```
    /// use core::mem::MaybeUninit;
    /// use embassy_stm32::{init_secondary, SharedData};
    ///
    /// #[link_section = ".ram_d3"]
    /// static SHARED_DATA: MaybeUninit<SharedData> = MaybeUninit::uninit();
    ///
    /// init_secondary(&SHARED_DATA);
    /// ```
    ///
    /// This static must be placed in the same position for both cores. How and where this is done is left to the user.
    #[repr(C)]
    pub struct SharedData {
        clocks: UnsafeCell<MaybeUninit<Clocks>>,
        config: UnsafeCell<MaybeUninit<SharedConfig>>,
        #[cfg(feature = "low-power")]
        stop_restore: UnsafeCell<MaybeUninit<Option<rcc::StopRestore>>>,
    }

    unsafe impl Sync for SharedData {}

    /// Initialize the `embassy-stm32` HAL with the provided configuration.
    /// This function does the actual initialization of the hardware, in contrast to [init_secondary] or [try_init_secondary].
    /// Any core can do the init, but it's important only one core does it.
    ///
    /// This returns the peripheral singletons that can be used for creating drivers.
    ///
    /// This should only be called once at startup, otherwise it panics.
    ///
    /// A hardware semaphore is used to coordinate the init with the second core.
    /// The notification sent at the end of this function is a level, not an event:
    /// a secondary core that starts (or restarts) after this function has completed
    /// observes it immediately. Any stale notification from a previous run of this
    /// core is discarded before the hardware is initialized, so a secondary core
    /// cannot mistake it for this run's notification.
    pub fn init_primary(config: Config, shared_data: &'static MaybeUninit<SharedData>) -> Peripherals {
        let shared_data = unsafe { shared_data.assume_init_ref() };

        // Enable hardware semaphore.
        critical_section::with(|cs| crate::hsem::init_hsem(cs, true));

        // Discard any notification left over from a previous run of this core (e.g.
        // when restarting only this core under a debugger).
        hsem::get_hsem(1).clear_notification();

        #[cfg(stm32h7)]
        {
            use stm32_metapac::RCC;

            use super::cpu::CoreId;

            // Wait for secondary core clocks
            match CoreId::current() {
                CoreId::Core0 => while RCC.cr().read().d2ckrdy() == false {},
                CoreId::Core1 => while RCC.cr().read().d1ckrdy() == false {},
            }
        }

        rcc::set_freqs_ptr(shared_data.clocks.get());
        #[cfg(feature = "low-power")]
        rcc::set_stop_restore_ptr(shared_data.stop_restore.get());
        let p = init_hw(config);

        hsem::get_hsem(1).blocking_notify();

        p
    }

    /// Try to initialize the `embassy-stm32` HAL based on the init done by the other core using [init_primary].
    ///
    /// This returns the peripheral singletons that can be used for creating drivers if the other core is done with its init.
    /// If the other core is not done yet, this will return `None`. It never blocks:
    /// call it repeatedly (as [init_secondary] does) until it returns `Some`.
    ///
    /// The notification from the other core is consumed as a level rather than an
    /// event, so this core can be restarted (e.g. under a debugger) while the other
    /// core keeps running, and still proceed.
    ///
    /// This can only succeed once per boot, otherwise it may panic.
    ///
    /// A hardware semaphore is used to coordinate the init with the second core.
    pub fn try_init_secondary(shared_data: &'static MaybeUninit<SharedData>) -> Option<Peripherals> {
        // The HSEM peripheral must be clocked before its registers can be used.
        //
        // The RCC enable registers are banked per core on these parts: each
        // core gates its own peripheral clocks and cannot enable a peripheral
        // for the other core, so this core enables HSEM in its own bank.
        critical_section::with(|cs| {
            rcc::enable_with_cs_no_refcount::<peripherals::HSEM>(cs);
        });

        // Wait for the primary core to complete its init. The notification is not
        // consumed here, so a notification sent before this call (or before this
        // core was restarted) is not lost.
        if !hsem::get_hsem(1).is_notified() {
            return None;
        }

        // Ensure the notification is observed before the shared data written by
        // the other core is read.
        cortex_m::asm::dmb();

        let shared_data = unsafe { shared_data.assume_init_ref() };

        Some(init_secondary_hw(shared_data))
    }

    /// Initialize the `embassy-stm32` HAL based on the init done by the other core using [init_primary].
    ///
    /// This returns the peripheral singletons that can be used for creating drivers when the other core is done with its init.
    /// If the other core is not done yet, this will spinloop wait on it.
    ///
    /// This can be called again if this core is restarted while the other core
    /// keeps running; the notification from [init_primary] is not consumed, so a
    /// restart does not miss it.
    ///
    /// This should only be called once at startup, otherwise it may panic.
    ///
    /// The `shared_data` is used to coordinate the init with the second core. Read the [SharedData] docs
    /// for more information on its requirements.
    pub fn init_secondary(shared_data: &'static MaybeUninit<SharedData>) -> Peripherals {
        loop {
            if let Some(p) = try_init_secondary(shared_data) {
                return p;
            }
        }
    }

    fn init_secondary_hw(shared_data: &'static SharedData) -> Peripherals {
        rcc::set_freqs_ptr(shared_data.clocks.get());
        #[cfg(feature = "low-power")]
        rcc::set_stop_restore_ptr(shared_data.stop_restore.get());

        let config = unsafe { (*shared_data.config.get()).assume_init() };

        // We use different timers on the different cores, so we have to still initialize one here
        critical_section::with(|cs| {
            unsafe {
                dma::init(
                    cs,
                    #[cfg(bdma)]
                    config.bdma_interrupt_priority,
                    #[cfg(dma)]
                    config.dma_interrupt_priority,
                    #[cfg(gpdma)]
                    config.gpdma_interrupt_priority,
                    #[cfg(mdma)]
                    config.mdma_interrupt_priority,
                );
            }

            #[cfg(feature = "_time-driver")]
            // must be after rcc init
            time_driver::init(cs);
        });

        Peripherals::take()
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SharedConfig {
        #[cfg(bdma)]
        bdma_interrupt_priority: Priority,
        #[cfg(dma)]
        dma_interrupt_priority: Priority,
        #[cfg(gpdma)]
        gpdma_interrupt_priority: Priority,
        #[cfg(mdma)]
        mdma_interrupt_priority: Priority,
    }

    impl From<Config> for SharedConfig {
        fn from(value: Config) -> Self {
            let Config {
                #[cfg(bdma)]
                bdma_interrupt_priority,
                #[cfg(dma)]
                dma_interrupt_priority,
                #[cfg(gpdma)]
                gpdma_interrupt_priority,
                #[cfg(mdma)]
                mdma_interrupt_priority,
                ..
            } = value;

            SharedConfig {
                #[cfg(bdma)]
                bdma_interrupt_priority,
                #[cfg(dma)]
                dma_interrupt_priority,
                #[cfg(gpdma)]
                gpdma_interrupt_priority,
                #[cfg(mdma)]
                mdma_interrupt_priority,
            }
        }
    }
}

#[cfg(feature = "_dual-core")]
pub use dual_core::*;

fn init_hw(config: Config) -> Peripherals {
    let p = critical_section::with(|cs| {
        let p = Peripherals::take_with_cs(cs);

        #[cfg(dbgmcu_n6)]
        {
            crate::pac::RCC.miscensr().write(|w| w.set_dbgens(true));
            crate::pac::RCC.miscenr().read(); // volatile read
            crate::pac::DBGMCU.cr().modify(|w| w.set_dbgclken(true));
            crate::pac::DBGMCU.cr().read();
        }

        // The DBGMCU registers are on APB and need their bus clock (RM0091 6.4.7, RM0490 6.4.14,
        // RM0444 5.4.15, RM0377 7.3.13).
        #[cfg(any(dbgmcu_f0, dbgmcu_g0, dbgmcu_l0))]
        rcc::enable_with_cs_no_refcount::<peripherals::DBGMCU>(cs);

        #[cfg(dbgmcu)]
        crate::pac::DBGMCU.cr().modify(|cr| {
            #[cfg(not(any(dbgmcu_h7, dbgmcu_h7rm0399)))]
            {
                // These families can't stop the debug clock in Sleep, there is no DBG_SLEEP.
                #[cfg(not(any(
                    dbgmcu_f0, dbgmcu_g0, dbgmcu_g5, dbgmcu_h5, dbgmcu_l5, dbgmcu_u0, dbgmcu_u3, dbgmcu_u5, dbgmcu_wba
                )))]
                cr.set_dbg_sleep(config.enable_debug_during_sleep);
                cr.set_dbg_stop(config.enable_debug_during_sleep);
                cr.set_dbg_standby(config.enable_debug_during_sleep);
            }
            #[cfg(dbgmcu_h7rs)]
            cr.set_dbgcken(config.enable_debug_during_sleep);
            #[cfg(any(dbgmcu_h7, dbgmcu_h7rm0399))]
            {
                cr.set_d1dbgcken(config.enable_debug_during_sleep);
                cr.set_d3dbgcken(config.enable_debug_during_sleep);
                cr.set_dbgsleep_d1(config.enable_debug_during_sleep);
                cr.set_dbgstby_d1(config.enable_debug_during_sleep);
                cr.set_dbgstop_d1(config.enable_debug_during_sleep);
            }
        });

        // Only ever set, so a freeze set by a debugger is kept.
        #[cfg(dbgmcu)]
        if config.freeze_iwdg_when_halted {
            #[cfg(any(
                dbgmcu_f0, dbgmcu_f3, dbgmcu_f4, dbgmcu_f7, dbgmcu_g0, dbgmcu_g5, dbgmcu_l0, dbgmcu_l1, dbgmcu_u0
            ))]
            crate::pac::DBGMCU.apb1fzr().modify(|w| w.set_iwdg(true));
            #[cfg(any(dbgmcu_c5, dbgmcu_g4, dbgmcu_h5, dbgmcu_u3, dbgmcu_u5, dbgmcu_wba, dbgmcu_wba2))]
            crate::pac::DBGMCU.apb1lfzr().modify(|w| w.set_iwdg(true));
            #[cfg(any(dbgmcu_l4, dbgmcu_l5, dbgmcu_wb))]
            crate::pac::DBGMCU.apb1fzr1().modify(|w| w.set_iwdg(true));
            #[cfg(dbgmcu_f1)]
            crate::pac::DBGMCU.cr().modify(|w| w.set_iwdg(true));
            #[cfg(any(dbgmcu_h7, dbgmcu_h7rm0399))]
            crate::pac::DBGMCU.apb4fzr1().modify(|w| w.set_iwdg1(true));
            #[cfg(any(dbgmcu_h7rs, dbgmcu_n6))]
            crate::pac::DBGMCU.apb4fzr().modify(|w| w.set_iwdg(true));
        }

        #[cfg(any(stm32h7rs))]
        // On the H7RS the SYSCFG should not be reset if it is already enabled. This is typically the case when running from external flash and the bootloader enables the SYSCFG.
        rcc::enable_with_cs_no_refcount::<peripherals::SYSCFG>(cs);
        #[cfg(not(any(stm32f1, stm32wb, stm32wl, stm32h7rs, stm32c5, stm32g5)))]
        rcc::enable_and_reset_with_cs_no_refcount::<peripherals::SYSCFG>(cs);
        #[cfg(not(any(stm32h5, stm32h7, stm32h7rs, stm32wb, stm32wl, stm32c5, stm32g5)))]
        rcc::enable_and_reset_with_cs_no_refcount::<peripherals::PWR>(cs);
        #[cfg(all(
            flash,
            not(any(stm32f2, stm32f4, stm32f7, stm32l0, stm32h5, stm32h7, stm32h7rs, stm32c5))
        ))]
        rcc::enable_and_reset_with_cs_no_refcount::<peripherals::FLASH>(cs);

        // Enable the VDDIO2 power supply on chips that have it.
        // Note that this requires the PWR peripheral to be enabled first.
        #[cfg(any(stm32l4, stm32l5))]
        {
            crate::pac::PWR.cr2().modify(|w| {
                // The official documentation states that we should ideally enable VDDIO2
                // through the PVME2 bit, but it looks like this isn't required,
                // and CubeMX itself skips this step.
                w.set_iosv(config.enable_independent_io_supply);
            });
        }
        #[cfg(stm32wba)]
        {
            use crate::pac::pwr::vals;
            crate::pac::PWR.svmcr().modify(|w| {
                w.set_io2sv(config.enable_independent_io_supply);
            });

            if config.enable_smps {
                crate::pac::PWR.cr3().modify(|w| w.set_regsel(vals::Regsel::Smps));
                let mut timeout = 20_000u32;
                while crate::pac::PWR.svmsr().read().regs() != vals::Regsel::Smps && timeout != 0 {
                    timeout -= 1;
                }
                if crate::pac::PWR.svmsr().read().regs() != vals::Regsel::Smps {
                    crate::pac::PWR.cr3().modify(|w| w.set_regsel(vals::Regsel::Ldo));
                    warn!("SMPS did not become the Vcore supply in time, staying on the LDO");
                }
            }

            if config.radio_pa_from_vdd11 {
                if crate::pac::PWR.svmsr().read().regs() == vals::Regsel::Smps {
                    crate::pac::PWR
                        .radioscr()
                        .modify(|w| w.set_regpasel(vals::Regpasel::Auto));
                    crate::pac::PWR.radioscr().modify(|w| w.set_regpabypen(true));
                } else {
                    warn!("radio_pa_from_vdd11 ignored: the SMPS is not the Vcore supply");
                }
            }

            // Ultra-low-power BOR0 mode for lowest Stop 1 / Standby consumption.
            crate::pac::PWR.cr1().modify(|w| w.set_ulpmen(config.enable_ulpmen));

            // Flash fast wakeup and SRAM page power-down in Stop modes.
            crate::pac::PWR.cr2().modify(|w| {
                w.set_flashfwu(if config.flash_fast_wakeup {
                    vals::Flashfwu::Normal
                } else {
                    vals::Flashfwu::LowPower
                });

                let sram = &config.stop_mode_sram;
                w.set_sram1pds(
                    0,
                    if sram.sram1_page0 {
                        vals::Pds::Lost
                    } else {
                        vals::Pds::Retained
                    },
                );
                w.set_sram1pds(
                    1,
                    if sram.sram1_page1 {
                        vals::Pds::Lost
                    } else {
                        vals::Pds::Retained
                    },
                );
                w.set_sram1pds(
                    2,
                    if sram.sram1_page2 {
                        vals::Pds::Lost
                    } else {
                        vals::Pds::Retained
                    },
                );
                w.set_sram1pds(
                    3,
                    if sram.sram1_page3 {
                        vals::Pds::Lost
                    } else {
                        vals::Pds::Retained
                    },
                );
                w.set_sram2pds1(if sram.sram2 {
                    vals::Pds::Lost
                } else {
                    vals::Pds::Retained
                });
                w.set_sram1pds567(if sram.sram1_pages567 {
                    vals::Pds::Lost
                } else {
                    vals::Pds::Retained
                });
                w.set_icrampds(if sram.icache_sram {
                    vals::Pds::Lost
                } else {
                    vals::Pds::Retained
                });
                w.set_prampds(if sram.otg_sram {
                    vals::Pds::Lost
                } else {
                    vals::Pds::Retained
                });
                w.set_pkarampds(if sram.pka_sram {
                    vals::Pds::Lost
                } else {
                    vals::Pds::Retained
                });
            });
        }
        #[cfg(any(stm32u5, stm32u3))]
        {
            crate::pac::PWR.svmcr().modify(|w| {
                w.set_io2sv(config.enable_independent_io_supply);
            });
            if config.enable_independent_analog_supply {
                crate::pac::PWR.svmcr().modify(|w| {
                    w.set_avm1en(true);
                });
                while !crate::pac::PWR.svmsr().read().vdda1rdy() {}
                crate::pac::PWR.svmcr().modify(|w| {
                    w.set_asv(true);
                });
            } else {
                crate::pac::PWR.svmcr().modify(|w| {
                    w.set_avm1en(false);
                    w.set_avm2en(false);
                });
            }
        }

        // RDY1/RDY2 not waited for, as in ST's HAL.
        #[cfg(any(stm32u5, stm32u3, stm32wba))]
        if config.enable_io_compensation {
            crate::pac::SYSCFG.cccsr().modify(|w| {
                w.set_en1(true);
                w.set_en2(config.enable_independent_io_supply);
            });
        }

        // I/O analog switch voltage booster. The bit lives in a different peripheral on almost
        // every family: SYSCFG on most, SBS on the H7RS, PWR on the H5 (where it additionally
        // only takes effect once software declares the analog supply good, RM0481 §10.11).
        #[cfg(any(
            stm32g0,
            stm32g4,
            stm32l4,
            stm32l4_plus,
            stm32l5,
            stm32u0,
            stm32u3,
            stm32u5,
            stm32wb,
            stm32wba,
            stm32wl
        ))]
        crate::pac::SYSCFG
            .cfgr1()
            .modify(|w| w.set_boosten(config.enable_analog_switch_booster));
        #[cfg(any(stm32h7rs, all(stm32h7, not(pwr_h7rm0455))))]
        crate::pac::SYSCFG
            .pmcr()
            .modify(|w| w.set_boosten(config.enable_analog_switch_booster));
        // H7A3/B3/B0 have the booster in PWR, like H5 (RM0455 PWR_CR1).
        #[cfg(pwr_h7rm0455)]
        crate::pac::PWR.cr1().modify(|w| {
            w.set_avd_ready(config.enable_analog_switch_booster);
            w.set_booste(config.enable_analog_switch_booster);
        });
        #[cfg(stm32h5)]
        crate::pac::PWR.pmcr().modify(|w| {
            w.set_avd_ready(config.enable_analog_switch_booster);
            w.set_booste(config.enable_analog_switch_booster);
        });

        // dead battery functionality is still present on these
        // chips despite them not having UCPD- disable it
        #[cfg(any(stm32g070, stm32g0b0))]
        {
            crate::pac::SYSCFG.cfgr1().modify(|w| {
                w.set_ucpd1_strobe(true);
                w.set_ucpd2_strobe(true);
            });
        }

        unsafe {
            #[cfg(ucpd)]
            ucpd::init(
                cs,
                #[cfg(all(peri_ucpd1, not(stm32n6)))]
                config.enable_ucpd1_dead_battery,
                #[cfg(peri_ucpd2)]
                config.enable_ucpd2_dead_battery,
            );

            #[cfg(feature = "_split-pins-enabled")]
            crate::pac::SYSCFG.pmcr().modify(|pmcr| {
                #[cfg(feature = "split-pa0")]
                pmcr.set_pa0so(true);
                #[cfg(feature = "split-pa1")]
                pmcr.set_pa1so(true);
                #[cfg(feature = "split-pc2")]
                pmcr.set_pc2so(true);
                #[cfg(feature = "split-pc3")]
                pmcr.set_pc3so(true);
            });

            gpio::init(cs);

            #[cfg(stm32f1)]
            crate::pac::AFIO.mapr().modify(|w| w.set_swj_cfg(config.swj.into()));

            dma::init(
                cs,
                #[cfg(bdma)]
                config.bdma_interrupt_priority,
                #[cfg(dma)]
                config.dma_interrupt_priority,
                #[cfg(any(gpdma, lpdma))]
                config.gpdma_interrupt_priority,
                #[cfg(mdma)]
                config.mdma_interrupt_priority,
            );
            rcc::init_rcc(cs, config.rcc);

            // must be before time_driver init to allow refcount reset
            #[cfg(all(any(stm32wb, stm32wl5x), feature = "low-power"))]
            hsem::init_hsem(cs, true);

            // must be after rcc init
            #[cfg(feature = "_time-driver")]
            crate::time_driver::init(cs);

            // must be after time-driver init
            #[cfg(all(feature = "low-power", not(feature = "_lp-time-driver")))]
            rtc::init_low_power(cs, config.rtc);
            #[cfg(feature = "low-power")]
            crate::time_driver::LPTimeDriver::set_min_stop_pause(
                crate::time_driver::get_driver(),
                cs,
                config.min_stop_pause,
            );
        }

        p
    });

    // The STM32N6 boot ROM can hand over to the application with PRIMASK set (interrupts
    // masked), e.g. when a debugger loads it into SRAM in development boot mode. Armv8-M
    // resets PRIMASK to 0, so clear it here to give `main` the state it expects; otherwise
    // no interrupt, including the time driver's, is ever taken. Do it only after the
    // critical section, so no interrupt runs while the hardware is still being set up.
    #[cfg(stm32n6)]
    unsafe {
        cortex_m::interrupt::enable()
    };

    p
}
