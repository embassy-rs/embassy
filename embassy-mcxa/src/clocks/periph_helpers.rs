//! Peripheral Helpers
//!
//! The purpose of this module is to define the per-peripheral special handling
//! required from a clocking perspective. Different peripherals have different
//! selectable source clocks, and some peripherals have additional pre-dividers
//! that can be used.
//!
//! See the docs of [`SPConfHelper`] for more details.

use super::{ClockError, Clocks, PoweredClock, WakeGuard};
use crate::clocks::VddLevel;
#[cfg(mcxa_espi)]
use crate::pac::mrcc::EspiClkselMux;
#[cfg(feature = "_mcxa5xx")]
use crate::pac::mrcc::FlexspiClkselMux;
#[cfg(feature = "_mcxa5xx")]
use crate::pac::mrcc::WwdtClkselMux;
use crate::pac::mrcc::{
    AdcClkselMux, CtimerClkselMux, FlexcanClkselMux, LpuartClkselMux, OstimerClkselMux, RrClkselMux as DacClkselMux,
    RrClkselMux as FclkClkselMux, RrClkselMux as Lpi2cClkselMux, RrClkselMux as LpspiClkselMux,
};
#[cfg(all(mcxa_usbhs, not(feature = "sosc-as-gpio")))]
use crate::pac::mrcc::{PhyClkselMux, UsbClkselMux};

#[must_use]
pub struct PreEnableParts {
    /// The frequency fed into the peripheral, taking into account the selected
    /// source clock, as well as any pre-divisors.
    pub freq: u32,
    /// The wake guard, if necessary for the selected clock source
    pub wake_guard: Option<WakeGuard>,
}

impl PreEnableParts {
    pub fn empty() -> Self {
        Self {
            freq: 0,
            wake_guard: None,
        }
    }
}

/// Sealed Peripheral Configuration Helper
///
/// NOTE: the name "sealed" doesn't *totally* make sense because its not sealed yet in the
/// embassy-mcxa project, but it derives from embassy-imxrt where it is. We should
/// fix the name, or actually do the sealing of peripherals.
///
/// This trait serves to act as a per-peripheral customization for clocking behavior.
///
/// This trait should be implemented on a configuration type for a given peripheral, and
/// provide the methods that will be called by the higher level operations like
/// `embassy_mcxa::clocks::enable_and_reset()`.
pub trait SPConfHelper {
    /// This method is called AFTER a given MRCC peripheral has been disabled, and BEFORE
    /// the peripheral is to be enabled.
    ///
    /// This function SHOULD NOT make any changes to the system clock configuration, even
    /// unsafely, as this should remain static for the duration of the program.
    ///
    /// This function should check that any relevant upstream clocks are enabled, are in a
    /// reasonable power state, and that the requested configuration can be made. If any of
    /// these checks fail, an `Err(ClockError)` should be returned, likely `ClockError::BadConfig`.
    ///
    /// This function WILL be called in a critical section, care should be taken not to delay
    /// for an unreasonable amount of time.
    ///
    /// On success, this function MUST return an `Ok(parts)`.
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError>;
}

/// Copy and paste macro that:
///
/// * Resets and halts the div, and applies the calculated div4 bits
/// * Releases reset + halt
/// * Waits for the div to stabilize
/// * Returns `Ok($freq / $conf.div.into_divisor())`
///
/// This is the half of [`apply_div4!`] that does not touch a clocksel mux.
/// Use it directly for peripherals that have a `CLKDIV` register but no
/// `CLKSEL` register - MCXA WWDT0 is one - and prefer [`apply_div4!`] for
/// everything else.
///
/// Assumes:
///
/// * self is a configuration struct that has fields called:
///   * `div`, which is a `Div4`
///   * `power`, which is a `PoweredClock`
///
/// usage:
///
/// ```rust,ignore
/// apply_div4_no_sel!(self, clkdiv, freq)
/// ```
#[doc(hidden)]
#[macro_export]
macro_rules! apply_div4_no_sel {
    ($conf:ident, $divreg:ident, $freq:ident) => {{
        // Set up clkdiv
        $divreg.modify(|w| {
            w.set_div($conf.div.into_bits());
            w.set_halt(true);
            w.set_reset(true);
        });
        $divreg.modify(|w| {
            w.set_halt(false);
            w.set_reset(false);
        });

        while $divreg.read().unstab() {}

        Ok(PreEnableParts {
            freq: $freq / $conf.div.into_divisor(),
            wake_guard: WakeGuard::for_power(&$conf.power),
        })
    }};
}

/// Copy and paste macro that:
///
/// * Sets the clocksel mux to `$selvar`
/// * Resets and halts the div, and applies the calculated div4 bits
/// * Releases reset + halt
/// * Waits for the div to stabilize
/// * Returns `Ok($freq / $conf.div.into_divisor())`
///
/// Assumes:
///
/// * self is a configuration struct that has fields called:
///   * `div`, which is a `Div4`
///   * `power`, which is a `PoweredClock`
///
/// usage:
///
/// ```rust,ignore
/// apply_div4!(self, clksel, clkdiv, variant, freq)
/// ```
///
/// In the future if we make all the clksel+clkdiv pairs into commonly derivedFrom
/// registers, or if we put some kind of simple trait around those regs, we could
/// do this with something other than a macro, but for now, this is harm-reduction
/// to avoid incorrect copy + paste
#[doc(hidden)]
#[macro_export]
macro_rules! apply_div4 {
    ($conf:ident, $selreg:ident, $divreg:ident, $selvar:ident, $freq:ident) => {{
        // set clksel
        $selreg.modify(|w| w.set_mux($selvar));

        $crate::apply_div4_no_sel!($conf, $divreg, $freq)
    }};
}

// config types

/// This type represents a divider in the range 1..=16.
///
/// At a hardware level, this is an 8-bit register from 0..=15,
/// which adds one.
///
/// While the *clock* domain seems to use 8-bit dividers, the *peripheral* domain
/// seems to use 4 bit dividers!
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Div4(pub(super) u8);

impl Div4 {
    /// Divide by one, or no division
    pub const fn no_div() -> Self {
        Self(0)
    }

    /// Store a "raw" divisor value that will divide the source by
    /// `(n + 1)`, e.g. `Div4::from_raw(0)` will divide the source
    /// by 1, and `Div4::from_raw(15)` will divide the source by
    /// 16.
    pub const fn from_raw(n: u8) -> Option<Self> {
        if n > 0b1111 { None } else { Some(Self(n)) }
    }

    /// Store a specific divisor value that will divide the source
    /// by `n`. e.g. `Div4::from_divisor(1)` will divide the source
    /// by 1, and `Div4::from_divisor(16)` will divide the source
    /// by 16.
    ///
    /// Will return `None` if `n` is not in the range `1..=16`.
    /// Consider [`Self::from_raw`] for an infallible version.
    pub const fn from_divisor(n: u8) -> Option<Self> {
        let Some(n) = n.checked_sub(1) else {
            return None;
        };
        if n > 0b1111 {
            return None;
        }
        Some(Self(n))
    }

    /// Convert into "raw" bits form
    #[inline(always)]
    pub const fn into_bits(self) -> u8 {
        self.0
    }

    /// Convert into "divisor" form, as a u32 for convenient frequency math
    #[inline(always)]
    pub const fn into_divisor(self) -> u32 {
        self.0 as u32 + 1
    }
}

/// Selectable eSPI functional clocks.
#[cfg(mcxa_espi)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum EspiClockSel {
    /// Undivided FRO_HF clock.
    FroHf,
    /// External oscillator clock.
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// Divided PLL1 clock.
    Pll1ClkDiv,
}

/// Functional clock configuration for the eSPI target controller.
#[cfg(mcxa_espi)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EspiConfig {
    /// Required clock power state.
    pub power: PoweredClock,
    /// Functional clock source (the serial clock is provided by the host).
    pub source: EspiClockSel,
    /// Functional clock divider.
    pub div: Div4,
}

#[cfg(mcxa_espi)]
impl Default for EspiConfig {
    fn default() -> Self {
        Self {
            power: PoweredClock::NormalEnabledDeepSleepDisabled,
            source: EspiClockSel::FroHf,
            div: Div4::no_div(),
        }
    }
}

#[cfg(all(mcxa_espi, feature = "defmt"))]
impl defmt::Format for EspiConfig {
    fn format(&self, f: defmt::Formatter) {
        defmt::write!(
            f,
            "EspiConfig {{ power: {:?}, source: {:?}, div: {=u32} }}",
            self.power,
            self.source,
            self.div.into_divisor()
        );
    }
}

#[cfg(mcxa_espi)]
impl SPConfHelper for EspiConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let clksel = crate::pac::MRCC0.mrcc_espi0_clksel();
        let clkdiv = crate::pac::MRCC0.mrcc_espi0_clkdiv();
        let (freq, variant) = match self.source {
            EspiClockSel::FroHf => (
                clocks.ensure_fro_hf_active(&self.power)?,
                EspiClkselMux::I1ClkrootFircGated,
            ),
            #[cfg(not(feature = "sosc-as-gpio"))]
            EspiClockSel::ClkIn => (clocks.ensure_clk_in_active(&self.power)?, EspiClkselMux::I3ClkrootSosc),
            EspiClockSel::Pll1ClkDiv => (
                clocks.ensure_pll1_clk_div_active(&self.power)?,
                EspiClkselMux::I6ClkrootSpllDiv,
            ),
        };
        // RM 52.5: PCLK must not be slower than espi_fast_clk.
        let pclk = clocks.ensure_cpu_system_clk_active(&self.power)?;
        if u64::from(freq) > u64::from(pclk) * u64::from(self.div.into_divisor()) {
            return Err(ClockError::BadConfig {
                clock: "espi fast clock",
                reason: "must not exceed PCLK",
            });
        }
        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// USBHS
//

/// Clock configuration for the MCXA5xx USBHS controller and PHY.
#[cfg(mcxa_usbhs)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsbhsConfig {
    /// Power state required for the SOSC reference clock.
    pub power: PoweredClock,
    /// USB PHY reference clock divider.
    pub phy_div: Div4,
}

#[cfg(mcxa_usbhs)]
impl Default for UsbhsConfig {
    fn default() -> Self {
        Self {
            power: PoweredClock::NormalEnabledDeepSleepDisabled,
            phy_div: Div4::no_div(),
        }
    }
}

#[cfg(all(mcxa_usbhs, feature = "defmt"))]
impl defmt::Format for UsbhsConfig {
    fn format(&self, f: defmt::Formatter) {
        defmt::write!(
            f,
            "UsbhsConfig {{ power: {:?}, phy_div: {=u32} }}",
            self.power,
            self.phy_div.into_divisor()
        )
    }
}

#[cfg(mcxa_usbhs)]
impl SPConfHelper for UsbhsConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        #[cfg(feature = "sosc-as-gpio")]
        {
            let _ = clocks;
            Err(ClockError::BadConfig {
                clock: "usbhs phy",
                reason: "requires SOSC pins",
            })
        }

        #[cfg(not(feature = "sosc-as-gpio"))]
        {
            let freq = clocks.ensure_clk_in_active(&self.power)?;
            if freq != 24_000_000 {
                return Err(ClockError::BadConfig {
                    clock: "usbhs phy",
                    reason: "requires a 24 MHz SOSC reference",
                });
            }

            let mrcc0 = crate::pac::MRCC0;
            mrcc0
                .mrcc_usb1_clksel()
                .write(|w| w.set_mux(UsbClkselMux::I2ClkUsbhs0PhyClkXtal));
            mrcc0
                .mrcc_usb1_phy_clksel()
                .write(|w| w.set_mux(PhyClkselMux::I2ClkrootSosc));

            let clkdiv = mrcc0.mrcc_usb1_phy_clkdiv();
            clkdiv.modify(|w| {
                w.set_div(self.phy_div.into_bits());
                w.set_halt(true);
                w.set_reset(true);
            });
            clkdiv.modify(|w| {
                w.set_halt(false);
                w.set_reset(false);
            });
            while clkdiv.read().unstab() {}

            Ok(PreEnableParts {
                freq: freq / self.phy_div.into_divisor(),
                wake_guard: WakeGuard::for_power(&self.power),
            })
        }
    }
}

/// A basic type that always returns an error when `post_enable_config` is called.
///
/// Should only be used as a placeholder.
pub struct UnimplementedConfig;

impl SPConfHelper for UnimplementedConfig {
    fn pre_enable_config(&self, _clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        Err(ClockError::UnimplementedConfig)
    }
}

/// A basic type that always returns `Ok` when `PreEnableParts` is called.
///
/// This should only be used for peripherals that are "ambiently" clocked, like `PORTn`
/// peripherals, which have no selectable/configurable source clock.
pub struct NoConfig;
impl SPConfHelper for NoConfig {
    fn pre_enable_config(&self, _clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        Ok(PreEnableParts::empty())
    }
}

/// A basic type that always returns `Ok` when `PreEnableParts` is called.
///
/// This should only be used for peripherals that are clocked only by
/// the CLK1M clock and have no other selectable/configurable source
/// clock.
pub struct Clk1MConfig;
impl SPConfHelper for Clk1MConfig {
    fn pre_enable_config(&self, _clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        Ok(PreEnableParts {
            freq: 1_000_000,
            wake_guard: None,
        })
    }
}

//
// CMP
//

/// Comparator instance; its FRO16K input belongs to a chip-specific domain.
#[derive(Debug, Copy, Clone)]
pub enum CmpInstance {
    /// CMP0 uses the VSYS FRO16K output.
    Cmp0,
    /// CMP1 uses the VDD_CORE FRO16K output on A2 devices.
    #[cfg(feature = "_mcxa2xx")]
    Cmp1,
}

/// Comparator clock validation. Only FRO16K filtering is currently supported.
pub struct CmpConfig {
    /// Comparator whose clock domain is checked.
    pub instance: CmpInstance,
    /// Whether the digital filter needs a functional clock.
    pub filtered: bool,
}

impl SPConfHelper for CmpConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let freq = if self.filtered {
            let power = PoweredClock::NormalEnabledDeepSleepDisabled;
            match self.instance {
                CmpInstance::Cmp0 => clocks.ensure_clk_16k_vsys_active(&power)?,
                #[cfg(feature = "_mcxa2xx")]
                CmpInstance::Cmp1 => clocks.ensure_clk_16k_vdd_core_active(&power)?,
            }
        } else {
            0 // The continuous, unfiltered signal path is unclocked.
        };
        if self.filtered && freq == 0 {
            return Err(ClockError::BadConfig {
                clock: "cmp filter",
                reason: "FRO16K functional clock is not running",
            });
        }
        Ok(PreEnableParts {
            freq,
            // This first driver does not implement deep-sleep/wakeup sequencing.
            wake_guard: Some(WakeGuard::new()),
        })
    }
}

//
// FREQME
//

/// Internal clock routed to the FREQME reference input.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum FreqmeClockSel {
    /// Gated FRO12M peripheral output, not the ungated oscillator root.
    Fro12m,
    /// Divided FRO180M (MCXA2) or FRO192M (MCXA5) output.
    FroHfDiv,
    /// FRO16K output to the VDD_CORE domain (`clk_16k[1]`).
    Clk16k,
}

impl FreqmeClockSel {
    fn frequency(self, clocks: &Clocks, power: &PoweredClock) -> Result<u32, ClockError> {
        let freq = match self {
            Self::Fro12m => clocks.ensure_fro_12m_active(power)?,
            Self::FroHfDiv => clocks.ensure_fro_hf_div_active(power)?,
            Self::Clk16k => clocks.ensure_clk_16k_vdd_core_active(power)?,
        };
        if freq == 0 {
            return Err(ClockError::BadConfig {
                clock: "freqme",
                reason: "input frequency is zero",
            });
        }
        Ok(freq)
    }

    fn selector(self) -> u8 {
        match self {
            Self::Fro12m => 2,
            Self::FroHfDiv => 3,
            Self::Clk16k => 5,
        }
    }
}

/// Signal whose frequency FREQME measures, independent of its reference input.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum FreqmeTargetClockSel {
    /// Gated FRO12M peripheral output.
    Fro12m,
    /// Divided FRO180M (MCXA2) or FRO192M (MCXA5) output.
    FroHfDiv,
    /// FRO16K output to the VDD_CORE domain (`clk_16k[1]`).
    Clk16k,
    /// System/CPU clock divided by six (the default SLOWCLKDIV setting).
    /// This source is not available in deep sleep.
    SlowClk,
}

impl FreqmeTargetClockSel {
    fn frequency(self, clocks: &Clocks, power: &PoweredClock) -> Result<u32, ClockError> {
        let freq = match self {
            Self::Fro12m => clocks.ensure_fro_12m_active(power)?,
            Self::FroHfDiv => clocks.ensure_fro_hf_div_active(power)?,
            Self::Clk16k => clocks.ensure_clk_16k_vdd_core_active(power)?,
            Self::SlowClk => clocks.ensure_slow_clk_active(power)?,
        };
        if freq == 0 {
            return Err(ClockError::BadConfig {
                clock: "freqme target",
                reason: "input frequency is zero",
            });
        }
        Ok(freq)
    }

    fn selector(self) -> u8 {
        match self {
            Self::Fro12m => 2,
            Self::FroHfDiv => 3,
            Self::Clk16k => 5,
            Self::SlowClk => 6,
        }
    }
}

/// Clock and measurement-window configuration for FREQME.
pub struct FreqmeConfig {
    /// Required power state of both inputs.
    pub power: PoweredClock,
    /// Reference clock whose configured frequency is returned in `PreEnableParts`.
    pub reference: FreqmeClockSel,
    /// Target clock to measure.
    pub target: FreqmeTargetClockSel,
    /// Window used to validate the nominal 31-bit counter capacity.
    pub reference_scale: crate::freqme::ReferenceScale,
}

impl SPConfHelper for FreqmeConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let reference = self.reference.frequency(clocks, &self.power)?;
        let target = self.target.frequency(clocks, &self.power)?;
        if !crate::freqme::window_fits(reference, target, self.reference_scale) {
            return Err(ClockError::BadConfig {
                clock: "freqme",
                reason: "nominal measurement exceeds the 31-bit target counter",
            });
        }
        crate::inputmux::configure_freqme(self.reference.selector(), self.target.selector())?;
        Ok(PreEnableParts {
            freq: reference,
            wake_guard: WakeGuard::for_power(&self.power),
        })
    }
}

//
// Wwdt
//

/// Selectable clocks for the WWDT peripheral.
///
/// Only WWDT1, and only on MCXA5xx, has a source mux; its encodings are
/// mirrored one-for-one from `MRCC_WWDT1_CLKSEL[MUX]` (MCXA5xx RM Rev 1
/// 22.5.2.36). WWDT0 has no `CLKSEL` register on either family and is
/// hardwired to `clk_1m` (MCXA5xx RM Rev 1 28.3.3, Figure 123), so
/// [`Clk1M`][Self::Clk1M] is the only selection it accepts; asking WWDT0 for
/// any other source is a [`ClockError::BadConfig`] rather than a silently
/// ignored request.
///
/// Whether a selection is legal also depends on the configured clock tree,
/// and is decided by validating the resolved frequency against the rating in
/// 28.3.2 rather than by omitting variants here: `FroHfDiv` is inside that
/// rating when `fro_hf_div` is divided far enough, and outside it otherwise.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WwdtClockSel {
    /// `CLK_16K`, the FRO16K VDD_CORE output (`MUX` = 00b).
    ///
    /// Runs through deep sleep unconditionally. Because the WWDT counter is
    /// 24-bit, this reaches far longer timeouts than `CLK_1M` can.
    ///
    /// WWDT1 only.
    #[cfg(feature = "_mcxa5xx")]
    Clk16kVddCore,
    /// `FRO_HF_DIV` (`MUX` = 01b).
    ///
    /// WWDT1 only.
    #[cfg(feature = "_mcxa5xx")]
    FroHfDiv,
    /// `CLK_1M` (`MUX` = 10b).
    ///
    /// This is the source WWDT0 is hardwired to. `MUX` = 11b is a second
    /// encoding of the same source and is not represented separately.
    Clk1M,
}

/// Which WWDT instance a given configuration applies to
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WwdtInstance {
    /// Instance 0
    Wwdt0,
    /// Instance 1
    #[cfg(feature = "_mcxa5xx")]
    Wwdt1,
}

/// Top level configuration for `Wwdt` instances.
pub struct WwdtConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Selected clock-source for this peripheral
    pub source: WwdtClockSel,
    /// Pre-divisor, applied to the upstream clock output
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: WwdtInstance,
}

impl SPConfHelper for WwdtConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let mrcc0 = crate::pac::MRCC0;

        // WWDT0 has a divider - `MRCC_WWDT0_CLKDIV`, at offset 0xD4 on
        // MCXA2xx and 0x13C on MCXA5xx - but no CLKSEL, so its source is
        // resolved without touching a mux. WWDT1 has both (MCXA5xx RM Rev 1
        // 22.5.2.36, 22.5.2.37).
        let (freq, clkdiv) = match self.instance {
            WwdtInstance::Wwdt0 => {
                // WWDT0 has no CLKSEL, so `Clk1M` is the only selection it can
                // honour. Reject anything else rather than silently ignoring
                // it. On MCXA2xx the other variants do not exist, so this
                // match is exhaustive with a single arm.
                let freq = match self.source {
                    WwdtClockSel::Clk1M => clocks.ensure_clk_1m_active(&self.power)?,
                    #[cfg(feature = "_mcxa5xx")]
                    WwdtClockSel::Clk16kVddCore | WwdtClockSel::FroHfDiv => {
                        return Err(ClockError::BadConfig {
                            clock: "wwdt0 clk",
                            reason: "hardwired to clk_1m, no other source selectable",
                        });
                    }
                };

                (freq, mrcc0.mrcc_wwdt0_clkdiv())
            }
            #[cfg(feature = "_mcxa5xx")]
            WwdtInstance::Wwdt1 => {
                let clksel = mrcc0.mrcc_wwdt1_clksel();
                let clkdiv = mrcc0.mrcc_wwdt1_clkdiv();

                // Mux encodings: MCXA5xx 22.5.2.36. MUX = 11b is a second
                // encoding of CLK_1M and is not offered separately.
                let (freq, variant) = match self.source {
                    WwdtClockSel::Clk16kVddCore => (
                        clocks.ensure_clk_16k_vdd_core_active(&self.power)?,
                        WwdtClkselMux::I0Clkroot16k,
                    ),
                    WwdtClockSel::FroHfDiv => (
                        clocks.ensure_fro_hf_div_active(&self.power)?,
                        WwdtClkselMux::I1ClkrootFircDiv,
                    ),
                    WwdtClockSel::Clk1M => (clocks.ensure_clk_1m_active(&self.power)?, WwdtClkselMux::I2Clkroot1m),
                };

                clksel.modify(|w| w.set_mux(variant));

                (freq, clkdiv)
            }
        };

        // Check clock speed is reasonable
        let div = self.div.into_divisor();

        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2,
        // MCXA5xx 28.3.2. The "WWDT0/1 Clock" row is 1 MHz in every run mode,
        // so unlike most peripherals this does not vary with the power state.
        let fmax: u32 = 1_000_000;

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "wwdt clk",
                reason: "exceeds max rating",
            });
        }

        apply_div4_no_sel!(self, clkdiv, freq)
    }
}

//
// Dac
//

/// Selectable clocks for the DAC peripheral
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DacClockSel {
    /// Divided `fro_lf`/`clk_12m`/FRO12M source
    FroLfDiv,
    /// Divided `fro_hf`/`FRO180M` source
    FroHfDiv,
    /// External Clock Source
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// 1MHz clock sourced by a divided `fro_lf`/`clk_12m`
    Clk1M,
    /// Internal PLL output, with configurable divisor
    Pll1ClkDiv,
    /// No clock/disabled
    None,
}

/// Which DAC instance a given configuration applies to
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DacInstance {
    /// Instance 0
    Dac0,
    /// Instance 1
    #[cfg(feature = "_mcxa5xx")]
    Dac1,
}

/// Top level configuration for `Dac` instances.
pub struct DacConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Selected clock-source for this peripheral
    pub source: DacClockSel,
    /// Pre-divisor, applied to the upstream clock output
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: DacInstance,
}

impl SPConfHelper for DacConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let mrcc0 = crate::pac::MRCC0;

        let (clksel, clkdiv) = match self.instance {
            DacInstance::Dac0 => (mrcc0.mrcc_dac0_clksel(), mrcc0.mrcc_dac0_clkdiv()),
            #[cfg(feature = "_mcxa5xx")]
            DacInstance::Dac1 => (mrcc0.mrcc_dac1_clksel(), mrcc0.mrcc_dac1_clkdiv()),
        };

        // Mux encodings: MCXA5xx 22.5.2.89 (DAC0) / 22.5.2.91 (DAC1),
        // MCXA2xx 14.5.2.66 (DAC0). All three are identical. NOTE that mux
        // value 2 is `FRO_HF_DIV` (divided) and mux value 6 is `PLL1_CLK_DIV`
        // (divided) - this differs from the ADC mux, do not copy that one.
        let (freq, variant) = match self.source {
            DacClockSel::FroLfDiv => {
                let freq = clocks.ensure_fro_lf_div_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = DacClkselMux::ClkrootFunc0;
                #[cfg(feature = "_mcxa5xx")]
                let mux = DacClkselMux::I0ClkrootFunc0;

                (freq, mux)
            }
            DacClockSel::FroHfDiv => {
                let freq = clocks.ensure_fro_hf_div_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = DacClkselMux::ClkrootFunc2;
                #[cfg(feature = "_mcxa5xx")]
                let mux = DacClkselMux::I2ClkrootFunc2;

                (freq, mux)
            }
            #[cfg(not(feature = "sosc-as-gpio"))]
            DacClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = DacClkselMux::ClkrootFunc3;
                #[cfg(feature = "_mcxa5xx")]
                let mux = DacClkselMux::I3ClkrootFunc3;

                (freq, mux)
            }
            DacClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = DacClkselMux::ClkrootFunc5;
                #[cfg(feature = "_mcxa5xx")]
                let mux = DacClkselMux::I5ClkrootFunc5;

                (freq, mux)
            }
            DacClockSel::Pll1ClkDiv => {
                let freq = clocks.ensure_pll1_clk_div_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = DacClkselMux::ClkrootFunc6;
                #[cfg(feature = "_mcxa5xx")]
                let mux = DacClkselMux::I6ClkrootFunc6;

                (freq, mux)
            }
            DacClockSel::None => {
                clksel.write(|w| w.set_mux(DacClkselMux::_RESERVED_7));
                // PAC enum names are inverted: `Off` is the asserted (1) state.
                // HALT=1 stops the divider, RESET=1 holds it in reset, matching
                // the CLKDIV reset value of 0x4000_0000.
                clkdiv.modify(|w| {
                    w.set_reset(true);
                    w.set_halt(true);
                });
                return Ok(PreEnableParts::empty());
            }
        };

        // Check clock speed is reasonable
        let div = self.div.into_divisor();

        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2, MCXA5xx 28.3.2
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };

        #[cfg(feature = "_mcxa2xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 24_000_000,
            VddLevel::OverDriveMode => 60_000_000,
        };

        #[cfg(feature = "_mcxa5xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 24_000_000,
            VddLevel::NormalMode | VddLevel::OverDriveMode => 64_000_000,
        };

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "dac fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// Adc
//

/// Selectable clocks for the ADC peripheral
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AdcClockSel {
    /// Divided `fro_lf`/`clk_12m`/FRO12M source
    FroLfDiv,
    /// Gated `fro_hf`/`FRO180M` source
    FroHf,
    /// External Clock Source
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    // /// USB PLL Clk
    // #[cfg(feature = "_mcxa5xx")]
    // UsbPllClk,
    /// 1MHz clock sourced by a divided `fro_lf`/`clk_12m`
    Clk1M,
    /// Internal PLL output, with configurable divisor
    Pll1ClkDiv,
    /// No clock/disabled
    None,
}

/// Top level configuration for the ADC peripheral
pub struct AdcConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Selected clock-source for this peripheral
    pub source: AdcClockSel,
    /// Pre-divisor, applied to the upstream clock output
    pub div: Div4,
}

impl SPConfHelper for AdcConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let mrcc0 = crate::pac::MRCC0;

        let (freq, variant) = match self.source {
            AdcClockSel::FroLfDiv => {
                let freq = clocks.ensure_fro_lf_div_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = AdcClkselMux::ClkrootFunc0;
                #[cfg(feature = "_mcxa5xx")]
                let mux = AdcClkselMux::I0ClkrootSircDiv;

                (freq, mux)
            }
            AdcClockSel::FroHf => {
                let freq = clocks.ensure_fro_hf_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = AdcClkselMux::ClkrootFunc1;
                #[cfg(feature = "_mcxa5xx")]
                let mux = AdcClkselMux::I1ClkrootFircGated;

                (freq, mux)
            }
            #[cfg(not(feature = "sosc-as-gpio"))]
            AdcClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = AdcClkselMux::ClkrootFunc3;
                #[cfg(feature = "_mcxa5xx")]
                let mux = AdcClkselMux::I3ClkrootSosc;

                (freq, mux)
            }
            // #[cfg(feature = "_mcxa5xx")]
            // AdcClockSel::UsbPllClk => {
            //     let freq = clocks.ensure_usb_pll_clk_active(&self.power)?;
            //     let mux = AdcClkselMux::I4_CLKROOT_USBPFD;
            //     (freq, mux)
            // }
            AdcClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = AdcClkselMux::ClkrootFunc5;
                #[cfg(feature = "_mcxa5xx")]
                let mux = AdcClkselMux::I5Clkroot1m;

                (freq, mux)
            }
            AdcClockSel::Pll1ClkDiv => {
                let freq = clocks.ensure_pll1_clk_div_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = AdcClkselMux::ClkrootFunc6;
                #[cfg(feature = "_mcxa5xx")]
                let mux = AdcClkselMux::I6ClkrootSpllDiv;

                (freq, mux)
            }
            AdcClockSel::None => {
                mrcc0.mrcc_adc_clksel().write(|w| {
                    // no ClkrootFunc7, just write manually for now
                    w.set_mux(AdcClkselMux::_RESERVED_7)
                });
                mrcc0.mrcc_adc_clkdiv().modify(|w| {
                    w.set_reset(false);
                    w.set_halt(false);
                });
                return Ok(PreEnableParts::empty());
            }
        };
        let clksel = mrcc0.mrcc_adc_clksel();
        let clkdiv = mrcc0.mrcc_adc_clkdiv();

        // Check clock speed is reasonable
        let div = self.div.into_divisor();
        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2, MCXA5xx 28.3.2
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };

        #[cfg(feature = "_mcxa2xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 24_000_000,
            VddLevel::OverDriveMode => 64_000_000,
        };

        #[cfg(feature = "_mcxa5xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 24_000_000,
            VddLevel::NormalMode | VddLevel::OverDriveMode => 64_000_000,
        };

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "adc fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// OSTimer
//

/// Selectable functional clocks for LPTMR.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LptmrClockSel {
    /// Direct FRO16K input (PSR.PCS = 1), independent of the MRCC divider.
    Clk16K,
    /// Divided low-frequency FRO through MRCC (PSR.PCS = 3).
    FroLfDiv,
    /// Divided high-frequency FRO through MRCC.
    FroHfDiv,
    /// External clock through MRCC.
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// 1 MHz clock through MRCC.
    Clk1M,
    /// Divided PLL1 output through MRCC.
    Pll1ClkDiv,
}

/// LPTMR clock configuration. LPTMR has no MRCC bus gate or reset line.
pub(crate) struct LptmrConfig {
    /// Required power state.
    pub power: PoweredClock,
    /// Functional clock source.
    pub source: LptmrClockSel,
    /// MRCC divider; must be divide-by-one for the direct FRO16K input.
    pub div: Div4,
    /// Counter prescaler.
    pub prescaler: crate::lptmr::Prescaler,
}

impl SPConfHelper for LptmrConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        use crate::pac::mrcc::RrClkselMux as LptmrClkselMux;

        let freq = match self.source {
            LptmrClockSel::Clk16K => {
                if self.div != Div4::no_div() {
                    return Err(ClockError::BadConfig {
                        clock: "lptmr",
                        reason: "FRO16K bypasses the MRCC divider",
                    });
                }
                clocks.ensure_clk_16k_vsys_active(&self.power)?
            }
            LptmrClockSel::FroLfDiv => clocks.ensure_fro_lf_div_active(&self.power)?,
            LptmrClockSel::FroHfDiv => clocks.ensure_fro_hf_div_active(&self.power)?,
            #[cfg(not(feature = "sosc-as-gpio"))]
            LptmrClockSel::ClkIn => clocks.ensure_clk_in_active(&self.power)?,
            LptmrClockSel::Clk1M => clocks.ensure_clk_1m_active(&self.power)?,
            LptmrClockSel::Pll1ClkDiv => clocks.ensure_pll1_clk_div_active(&self.power)?,
        };
        let input = freq / self.div.into_divisor();
        let counter = input / self.prescaler.divisor();
        let total_divisor = self.div.into_divisor() as u64 * self.prescaler.divisor() as u64;
        if freq as u64 % total_divisor != 0 {
            return Err(ClockError::BadConfig {
                clock: "lptmr",
                reason: "fractional-Hz counter clocks are not supported",
            });
        }
        // Use the stricter chip clocking tables (MCXA2 21.3.2, MCXA5
        // 28.3.2), not the generic LPTMR chapter's 25MHz limit. Both limits
        // are independent of run mode. Counter reads also require bus >=2x
        // the increment rate (MCXA2 35.3.5, MCXA5 40.3.5).
        #[cfg(feature = "_mcxa2xx")]
        let max_input: u64 = 22_500_000;
        #[cfg(feature = "_mcxa5xx")]
        let max_input: u64 = 24_000_000;
        let bus = clocks.ensure_slow_clk_active(&PoweredClock::NormalEnabledDeepSleepDisabled)?;
        let divisor = self.div.into_divisor() as u64;
        if input == 0
            || (freq as u64) > max_input * divisor
            || counter == 0
            || (freq as u64) * 2 > (bus as u64) * divisor * self.prescaler.divisor() as u64
        {
            return Err(ClockError::BadConfig {
                clock: "lptmr",
                reason: "input or counter frequency exceeds hardware limits",
            });
        }
        if self.source == LptmrClockSel::Clk16K {
            return Ok(PreEnableParts {
                freq: counter,
                wake_guard: WakeGuard::for_power(&self.power),
            });
        }
        // Encodings are identical across families; PAC variant names differ.
        let bits = match self.source {
            LptmrClockSel::FroLfDiv => 0,
            LptmrClockSel::FroHfDiv => 2,
            #[cfg(not(feature = "sosc-as-gpio"))]
            LptmrClockSel::ClkIn => 3,
            LptmrClockSel::Clk1M => 5,
            LptmrClockSel::Pll1ClkDiv => 6,
            LptmrClockSel::Clk16K => unreachable!(),
        };
        let clksel = crate::pac::MRCC0.mrcc_lptmr0_clksel();
        let clkdiv = crate::pac::MRCC0.mrcc_lptmr0_clkdiv();
        clksel.write(|w| w.set_mux(LptmrClkselMux::from_bits(bits)));
        clkdiv.modify(|w| {
            w.set_halt(true);
            w.set_reset(true);
        });
        clkdiv.write(|w| {
            w.set_div(self.div.into_bits());
            w.set_halt(false);
            w.set_reset(false);
        });
        while clkdiv.read().unstab() {}
        Ok(PreEnableParts {
            freq: counter,
            wake_guard: WakeGuard::for_power(&self.power),
        })
    }
}

/// Selectable clocks for the OSTimer peripheral
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OstimerClockSel {
    /// 16k clock, sourced from FRO16K (Vdd Core)
    Clk16kVddCore,
    /// 1 MHz Clock sourced from FRO12M
    Clk1M,
    /// Disabled
    None,
}

/// Top level configuration for the `OSTimer` peripheral
pub struct OsTimerConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Selected clock source for this peripheral
    pub source: OstimerClockSel,
}

impl SPConfHelper for OsTimerConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let mrcc0 = crate::pac::MRCC0;
        // NOTE: complies with the peripheral clock max functional clock limits
        // (MCXA2xx 21.3.2, MCXA5xx 28.3.2), which is 1MHz, and we can only
        // select 1mhz/16khz.
        Ok(match self.source {
            OstimerClockSel::Clk16kVddCore => {
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = OstimerClkselMux::Clkroot16k;
                #[cfg(feature = "_mcxa5xx")]
                let mux = OstimerClkselMux::I0Clkroot16k;

                let freq = clocks.ensure_clk_16k_vdd_core_active(&self.power)?;
                mrcc0.mrcc_ostimer0_clksel().write(|w| w.set_mux(mux));
                PreEnableParts {
                    freq,
                    wake_guard: WakeGuard::for_power(&self.power),
                }
            }
            OstimerClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = OstimerClkselMux::Clkroot1m;
                #[cfg(feature = "_mcxa5xx")]
                let mux = OstimerClkselMux::I2Clkroot1m;

                mrcc0.mrcc_ostimer0_clksel().write(|w| w.set_mux(mux));
                PreEnableParts {
                    freq,
                    wake_guard: WakeGuard::for_power(&self.power),
                }
            }
            OstimerClockSel::None => {
                mrcc0
                    .mrcc_ostimer0_clksel()
                    .write(|w| w.set_mux(OstimerClkselMux::_RESERVED_3));
                PreEnableParts::empty()
            }
        })
    }
}

//
// LPSPI
//

/// Selectable clocks for `Lpspi` peripherals
#[derive(Debug, Clone, Copy)]
pub enum LpspiClockSel {
    /// FRO12M/FRO_LF/SIRC clock source, passed through divider
    /// "fro_lf_div"
    FroLfDiv,
    /// FRO180M/FRO192M/FRO_HF/FIRC clock source, passed through divider
    /// "fro_hf_div"
    FroHfDiv,
    /// SOSC/XTAL/EXTAL clock source
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// clk_1m/FRO_LF divided by 12
    Clk1M,
    /// Output of PLL1, passed through clock divider,
    /// "pll1_clk_div", maybe "pll1_lf_div"?
    Pll1ClkDiv,
    /// Disabled
    None,
}

/// Which instance of the `Lpspi` is this?
///
/// Should not be directly selectable by end-users.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LpspiInstance {
    /// Instance 0
    Lpspi0,
    /// Instance 1
    Lpspi1,
    /// Instance 2
    #[cfg(feature = "_mcxa5xx")]
    Lpspi2,
    /// Instance 3
    #[cfg(feature = "_mcxa5xx")]
    Lpspi3,
    /// Instance 4
    #[cfg(feature = "_mcxa5xx")]
    Lpspi4,
    /// Instance 5
    #[cfg(feature = "_mcxa5xx")]
    Lpspi5,
}

/// Top level configuration for `Lpspi` instances.
pub struct LpspiConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Clock source
    pub source: LpspiClockSel,
    /// Clock divisor
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: LpspiInstance,
}

impl SPConfHelper for LpspiConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        // check that source is suitable
        let mrcc0 = crate::pac::MRCC0;

        let (clkdiv, clksel) = match self.instance {
            LpspiInstance::Lpspi0 => (mrcc0.mrcc_lpspi0_clkdiv(), mrcc0.mrcc_lpspi0_clksel()),
            LpspiInstance::Lpspi1 => (mrcc0.mrcc_lpspi1_clkdiv(), mrcc0.mrcc_lpspi1_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            LpspiInstance::Lpspi2 => (mrcc0.mrcc_lpspi2_clkdiv(), mrcc0.mrcc_lpspi2_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            LpspiInstance::Lpspi3 => (mrcc0.mrcc_lpspi3_clkdiv(), mrcc0.mrcc_lpspi3_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            LpspiInstance::Lpspi4 => (mrcc0.mrcc_lpspi4_clkdiv(), mrcc0.mrcc_lpspi4_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            LpspiInstance::Lpspi5 => (mrcc0.mrcc_lpspi5_clkdiv(), mrcc0.mrcc_lpspi5_clksel()),
        };

        let (freq, variant) = match self.source {
            LpspiClockSel::FroLfDiv => {
                let freq = clocks.ensure_fro_lf_div_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpspiClkselMux::ClkrootFunc0;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpspiClkselMux::I0ClkrootFunc0;

                (freq, mux)
            }
            LpspiClockSel::FroHfDiv => {
                let freq = clocks.ensure_fro_hf_div_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpspiClkselMux::ClkrootFunc2;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpspiClkselMux::I2ClkrootFunc2;

                (freq, mux)
            }
            #[cfg(not(feature = "sosc-as-gpio"))]
            LpspiClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpspiClkselMux::ClkrootFunc3;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpspiClkselMux::I3ClkrootFunc3;

                (freq, mux)
            }
            LpspiClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpspiClkselMux::ClkrootFunc5;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpspiClkselMux::I5ClkrootFunc5;

                (freq, mux)
            }
            LpspiClockSel::Pll1ClkDiv => {
                let freq = clocks.ensure_pll1_clk_div_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpspiClkselMux::ClkrootFunc6;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpspiClkselMux::I6ClkrootFunc6;

                (freq, mux)
            }
            LpspiClockSel::None => {
                // no ClkrootFunc7, just write manually for now
                clksel.write(|w| w.0 = 0b111);
                clkdiv.modify(|w| {
                    w.set_reset(true);
                    w.set_halt(true);
                });
                return Ok(PreEnableParts::empty());
            }
        };

        let div = self.div.into_divisor();

        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2, MCXA5xx 28.3.2
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };

        #[cfg(feature = "_mcxa2xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 50_000_000,
            VddLevel::OverDriveMode => 100_000_000,
        };

        #[cfg(feature = "_mcxa5xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 50_000_000,
            VddLevel::NormalMode => 150_000_000,
            VddLevel::OverDriveMode => 200_000_000,
        };

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "lpspi fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// FlexSPI
//

/// Selectable clocks for `FlexSPI` peripherals.
#[cfg(feature = "_mcxa5xx")]
#[derive(Debug, Clone, Copy)]
pub enum FlexspiClockSel {
    /// Gated FRO_HF / FIRC clock.
    FroHf,
    /// PLL1 clock, taken *before* `pll1_clk_div`.
    ///
    /// NOTE: unlike most peripherals, `MRCC_FLEXSPI0_CLKSEL[MUX] = 110b`
    /// selects the undivided `PLL1_CLK`, not `PLL1_CLK_DIV`.
    Pll1Clk,
}

/// Which instance of the `FlexSPI` peripheral is this?
#[cfg(feature = "_mcxa5xx")]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FlexspiInstance {
    /// Instance 0.
    Flexspi0,
}

/// Top level configuration for `FlexSPI` instances.
#[cfg(feature = "_mcxa5xx")]
pub struct FlexspiConfig {
    /// Power state required for this peripheral.
    pub power: PoweredClock,
    /// Clock source.
    pub source: FlexspiClockSel,
    /// Clock divisor.
    pub div: Div4,
    /// Which instance is this?
    pub(crate) instance: FlexspiInstance,
}

#[cfg(feature = "_mcxa5xx")]
impl SPConfHelper for FlexspiConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let mrcc0 = crate::pac::MRCC0;

        let (clkdiv, clksel) = match self.instance {
            FlexspiInstance::Flexspi0 => (mrcc0.mrcc_flexspi0_clkdiv(), mrcc0.mrcc_flexspi0_clksel()),
        };

        let (freq, variant) = match self.source {
            FlexspiClockSel::FroHf => (
                clocks.ensure_fro_hf_active(&self.power)?,
                FlexspiClkselMux::I1ClkrootFircGated,
            ),
            FlexspiClockSel::Pll1Clk => (
                clocks.ensure_pll1_clk_active(&self.power)?,
                FlexspiClkselMux::I6ClkrootSpll,
            ),
        };

        let div = self.div.into_divisor();
        // Peripheral clock max functional clock limits: MCXA5xx 28.3.2
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };

        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 96_000_000,
            VddLevel::NormalMode => 240_000_000,
            VddLevel::OverDriveMode => 320_000_000,
        };

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "flexspi fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// I3C
//

/// Selectable clocks for `I3c` peripherals
#[derive(Debug, Clone, Copy)]
pub enum I3cClockSel {
    /// FRO12M/FRO_LF/SIRC clock source, passed through divider
    /// "fro_lf_div"
    FroLfDiv,
    /// FRO180M/FRO_HF/FIRC clock source, passed through divider
    /// "fro_hf_div"
    FroHfDiv,
    /// SOSC/XTAL/EXTAL clock source
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// clk_1m/FRO_LF divided by 12
    Clk1M,
    /// Internal PLL output, with configurable divisor
    #[cfg(feature = "_mcxa5xx")]
    Pll1ClkDiv,
    /// Disabled
    None,
}

/// Which instance of the `I3c` is this?
///
/// Should not be directly selectable by end-users.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum I3cInstance {
    /// Instance 0
    I3c0,
    #[cfg(feature = "_mcxa5xx")]
    /// Instance 1
    I3c1,
    #[cfg(feature = "_mcxa5xx")]
    /// Instance 2
    I3c2,
    #[cfg(feature = "_mcxa5xx")]
    /// Instance 3
    I3c3,
}

/// Top level configuration for `I3c` instances.
pub struct I3cConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Clock source
    pub source: I3cClockSel,
    /// Clock divisor
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: I3cInstance,
}

impl SPConfHelper for I3cConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2, MCXA5xx 28.3.2
        #[cfg(feature = "_mcxa2xx")]
        // Always 25MHz maximum frequency.
        const I3C_FCLK_MAX: u32 = 25_000_000;

        #[cfg(feature = "_mcxa5xx")]
        // Always 100MHz maximum frequency.
        const I3C_FCLK_MAX: u32 = 100_000_000;

        // check that source is suitable
        let mrcc0 = crate::pac::MRCC0;

        let (clkdiv, clksel) = match self.instance {
            I3cInstance::I3c0 => (mrcc0.mrcc_i3c0_fclk_clkdiv(), mrcc0.mrcc_i3c0_fclk_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            I3cInstance::I3c1 => (mrcc0.mrcc_i3c1_fclk_clkdiv(), mrcc0.mrcc_i3c1_fclk_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            I3cInstance::I3c2 => (mrcc0.mrcc_i3c2_fclk_clkdiv(), mrcc0.mrcc_i3c2_fclk_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            I3cInstance::I3c3 => (mrcc0.mrcc_i3c3_fclk_clkdiv(), mrcc0.mrcc_i3c3_fclk_clksel()),
        };

        let (freq, variant) = match self.source {
            I3cClockSel::FroLfDiv => {
                let freq = clocks.ensure_fro_lf_div_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FclkClkselMux::ClkrootFunc0;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FclkClkselMux::I0ClkrootFunc0;

                (freq, mux)
            }
            I3cClockSel::FroHfDiv => {
                let freq = clocks.ensure_fro_hf_div_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FclkClkselMux::ClkrootFunc2;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FclkClkselMux::I2ClkrootFunc2;

                (freq, mux)
            }
            #[cfg(not(feature = "sosc-as-gpio"))]
            I3cClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FclkClkselMux::ClkrootFunc3;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FclkClkselMux::I3ClkrootFunc3;

                (freq, mux)
            }
            I3cClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FclkClkselMux::ClkrootFunc5;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FclkClkselMux::I5ClkrootFunc5;

                (freq, mux)
            }
            #[cfg(feature = "_mcxa5xx")]
            I3cClockSel::Pll1ClkDiv => {
                let freq = clocks.ensure_pll1_clk_div_active(&self.power)?;
                let mux = FclkClkselMux::I6ClkrootFunc6;

                (freq, mux)
            }
            I3cClockSel::None => {
                // no ClkrootFunc7, just write manually for now
                clksel.write(|w| w.0 = 0b111);
                clkdiv.modify(|w| {
                    w.set_reset(true);
                    w.set_halt(true);
                });
                return Ok(PreEnableParts::empty());
            }
        };

        let div = self.div.into_divisor();

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds the limit exactly when `freq > limit * div`.
        if (freq as u64) > (I3C_FCLK_MAX as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "i3c fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// LPI2c
//

/// Selectable clocks for `Lpi2c` peripherals
#[derive(Debug, Clone, Copy)]
pub enum Lpi2cClockSel {
    /// FRO12M/FRO_LF/SIRC clock source, passed through divider
    /// "fro_lf_div"
    FroLfDiv,
    /// FRO180M/FRO192M/FRO_HF/FIRC clock source, passed through divider
    /// "fro_hf_div"
    FroHfDiv,
    /// SOSC/XTAL/EXTAL clock source
    #[cfg(feature = "_mcxa2xx")]
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// clk_1m/FRO_LF divided by 12
    Clk1M,
    /// Output of PLL1, passed through clock divider,
    /// "pll1_clk_div", maybe "pll1_lf_div"?
    #[cfg(feature = "_mcxa2xx")]
    Pll1ClkDiv,
    /// Disabled
    None,
}

/// Which instance of the `Lpi2c` is this?
///
/// Should not be directly selectable by end-users.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Lpi2cInstance {
    /// Instance 0
    Lpi2c0,
    /// Instance 1
    Lpi2c1,
    /// Instance 2
    Lpi2c2,
    /// Instance 3
    Lpi2c3,
    #[cfg(feature = "_mcxa5xx")]
    /// Instance 4
    Lpi2c4,
}

/// Top level configuration for `Lpi2c` instances.
pub struct Lpi2cConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Clock source
    pub source: Lpi2cClockSel,
    /// Clock divisor
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: Lpi2cInstance,
}

impl SPConfHelper for Lpi2cConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        // check that source is suitable
        let mrcc0 = crate::pac::MRCC0;

        let (clkdiv, clksel) = match self.instance {
            Lpi2cInstance::Lpi2c0 => (mrcc0.mrcc_lpi2c0_clkdiv(), mrcc0.mrcc_lpi2c0_clksel()),
            Lpi2cInstance::Lpi2c1 => (mrcc0.mrcc_lpi2c1_clkdiv(), mrcc0.mrcc_lpi2c1_clksel()),
            Lpi2cInstance::Lpi2c2 => (mrcc0.mrcc_lpi2c2_clkdiv(), mrcc0.mrcc_lpi2c2_clksel()),
            Lpi2cInstance::Lpi2c3 => (mrcc0.mrcc_lpi2c3_clkdiv(), mrcc0.mrcc_lpi2c3_clksel()),
            #[cfg(feature = "_mcxa5xx")]
            Lpi2cInstance::Lpi2c4 => (mrcc0.mrcc_lpi2c4_clkdiv(), mrcc0.mrcc_lpi2c4_clksel()),
        };

        let (freq, variant) = match self.source {
            Lpi2cClockSel::FroLfDiv => {
                let freq = clocks.ensure_fro_lf_div_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = Lpi2cClkselMux::ClkrootFunc0;
                #[cfg(feature = "_mcxa5xx")]
                let mux = Lpi2cClkselMux::I0ClkrootFunc0;

                (freq, mux)
            }
            Lpi2cClockSel::FroHfDiv => {
                let freq = clocks.ensure_fro_hf_div_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = Lpi2cClkselMux::ClkrootFunc2;
                #[cfg(feature = "_mcxa5xx")]
                let mux = Lpi2cClkselMux::I2ClkrootFunc2;

                (freq, mux)
            }
            #[cfg(feature = "_mcxa2xx")]
            #[cfg(not(feature = "sosc-as-gpio"))]
            Lpi2cClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;
                (freq, Lpi2cClkselMux::ClkrootFunc3)
            }
            Lpi2cClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = Lpi2cClkselMux::ClkrootFunc5;
                #[cfg(feature = "_mcxa5xx")]
                let mux = Lpi2cClkselMux::I5ClkrootFunc5;

                (freq, mux)
            }
            #[cfg(feature = "_mcxa2xx")]
            Lpi2cClockSel::Pll1ClkDiv => {
                let freq = clocks.ensure_pll1_clk_div_active(&self.power)?;
                (freq, Lpi2cClkselMux::ClkrootFunc6)
            }
            Lpi2cClockSel::None => {
                // no ClkrootFunc7, just write manually for now
                clksel.write(|w| w.0 = 0b111);
                clkdiv.modify(|w| {
                    w.set_reset(true);
                    w.set_halt(true);
                });
                return Ok(PreEnableParts::empty());
            }
        };
        let div = self.div.into_divisor();
        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2, MCXA5xx 28.3.2
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };

        #[cfg(feature = "_mcxa2xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 25_000_000,
            VddLevel::OverDriveMode => 60_000_000,
        };

        #[cfg(feature = "_mcxa5xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 25_000_000,
            VddLevel::NormalMode | VddLevel::OverDriveMode => 64_000_000,
        };

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "lpi2c fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// LPUart
//

/// Selectable clocks for Lpuart peripherals
#[derive(Debug, Clone, Copy)]
pub enum LpuartClockSel {
    /// FRO12M/FRO_LF/SIRC clock source, passed through divider
    /// "fro_lf_div"
    FroLfDiv,
    /// FRO180M/FRO192M/FRO_HF/FIRC clock source, passed through divider
    /// "fro_hf_div"
    FroHfDiv,
    /// SOSC/XTAL/EXTAL clock source
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// FRO16K/clk_16k source
    #[cfg(feature = "_mcxa2xx")]
    Clk16K,
    /// clk_1m/FRO_LF divided by 12
    Clk1M,
    /// Output of PLL1, passed through clock divider,
    /// "pll1_clk_div", maybe "pll1_lf_div"?
    Pll1ClkDiv,
    /// Disabled
    None,
}

/// Which instance of the Lpuart is this?
///
/// Should not be directly selectable by end-users.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LpuartInstance {
    /// Instance 0
    Lpuart0,
    /// Instance 1
    Lpuart1,
    /// Instance 2
    Lpuart2,
    /// Instance 3
    Lpuart3,
    /// Instance 4
    Lpuart4,
    /// Instance 5
    Lpuart5,
}

/// Top level configuration for `Lpuart` instances.
pub struct LpuartConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Clock source
    pub source: LpuartClockSel,
    /// Clock divisor
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: LpuartInstance,
}

impl SPConfHelper for LpuartConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        // check that source is suitable
        let mrcc0 = crate::pac::MRCC0;

        let (clkdiv, clksel) = match self.instance {
            LpuartInstance::Lpuart0 => (mrcc0.mrcc_lpuart0_clkdiv(), mrcc0.mrcc_lpuart0_clksel()),
            LpuartInstance::Lpuart1 => (mrcc0.mrcc_lpuart1_clkdiv(), mrcc0.mrcc_lpuart1_clksel()),
            LpuartInstance::Lpuart2 => (mrcc0.mrcc_lpuart2_clkdiv(), mrcc0.mrcc_lpuart2_clksel()),
            LpuartInstance::Lpuart3 => (mrcc0.mrcc_lpuart3_clkdiv(), mrcc0.mrcc_lpuart3_clksel()),
            LpuartInstance::Lpuart4 => (mrcc0.mrcc_lpuart4_clkdiv(), mrcc0.mrcc_lpuart4_clksel()),
            LpuartInstance::Lpuart5 => (mrcc0.mrcc_lpuart5_clkdiv(), mrcc0.mrcc_lpuart5_clksel()),
        };

        let (freq, variant) = match self.source {
            LpuartClockSel::FroLfDiv => {
                let freq = clocks.ensure_fro_lf_div_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpuartClkselMux::ClkrootFunc0;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpuartClkselMux::I0ClkrootSircDiv;

                (freq, mux)
            }
            LpuartClockSel::FroHfDiv => {
                let freq = clocks.ensure_fro_hf_div_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpuartClkselMux::ClkrootFunc2;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpuartClkselMux::I2ClkrootFircDiv;

                (freq, mux)
            }
            #[cfg(not(feature = "sosc-as-gpio"))]
            LpuartClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpuartClkselMux::ClkrootFunc3;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpuartClkselMux::I3ClkrootSosc;

                (freq, mux)
            }
            #[cfg(feature = "_mcxa2xx")]
            LpuartClockSel::Clk16K => {
                let freq = clocks.ensure_clk_16k_vdd_core_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpuartClkselMux::ClkrootFunc4;
                // #[cfg(feature = "_mcxa5xx")]
                // let mux = LpuartClkselMux::I4_CLKROOT_LPOSC;

                (freq, mux)
            }
            LpuartClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpuartClkselMux::ClkrootFunc5;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpuartClkselMux::I5Clkroot1m;

                (freq, mux)
            }
            LpuartClockSel::Pll1ClkDiv => {
                let freq = clocks.ensure_pll1_clk_div_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = LpuartClkselMux::ClkrootFunc6;
                #[cfg(feature = "_mcxa5xx")]
                let mux = LpuartClkselMux::I6ClkrootSpllDiv;

                (freq, mux)
            }
            LpuartClockSel::None => {
                // no ClkrootFunc7, just write manually for now
                clksel.write(|w| w.set_mux(LpuartClkselMux::_RESERVED_7));
                clkdiv.modify(|w| {
                    w.set_reset(false);
                    w.set_halt(false);
                });
                return Ok(PreEnableParts::empty());
            }
        };

        // Check clock speed is reasonable
        let div = self.div.into_divisor();
        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2, MCXA5xx 28.3.2
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };
        #[cfg(feature = "_mcxa2xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 45_000_000,
            VddLevel::OverDriveMode => 180_000_000,
        };
        #[cfg(feature = "_mcxa5xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 50_000_000,
            VddLevel::NormalMode => 150_000_000,
            VddLevel::OverDriveMode => 200_000_000,
        };
        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "lpuart fclk",
                reason: "exceeds max rating",
            });
        }

        // set clksel
        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// CTimer
//

/// Selectable clocks for `CTimer` peripherals
#[derive(Debug, Clone, Copy)]
pub enum CTimerClockSel {
    /// FRO12M/FRO_LF/SIRC clock source, passed through divider
    /// "fro_lf_div"
    FroLfDiv,
    /// FRO180M/FRO192M/FRO_HF/FIRC clock source, passed through divider
    /// "fro_hf_div"
    FroHfDiv,
    /// SOSC/XTAL/EXTAL clock source
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// FRO16K/clk_16k source
    #[cfg(feature = "_mcxa2xx")]
    Clk16K,
    /// clk_1m/FRO_LF divided by 12
    Clk1M,
    /// Internal PLL output, with configurable divisor
    Pll1ClkDiv,
    /// Disabled
    None,
}

/// Which instance of the `CTimer` is this?
///
/// Should not be directly selectable by end-users.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CTimerInstance {
    /// Instance 0
    CTimer0,
    /// Instance 1
    CTimer1,
    /// Instance 2
    CTimer2,
    /// Instance 3
    CTimer3,
    /// Instance 4
    CTimer4,
}

/// Top level configuration for `CTimer` instances.
pub struct CTimerConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Clock source
    pub source: CTimerClockSel,
    /// Clock divisor
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: CTimerInstance,
}

impl SPConfHelper for CTimerConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        // check that source is suitable
        let mrcc0 = crate::pac::MRCC0;

        let (clkdiv, clksel) = match self.instance {
            CTimerInstance::CTimer0 => (mrcc0.mrcc_ctimer0_clkdiv(), mrcc0.mrcc_ctimer0_clksel()),
            CTimerInstance::CTimer1 => (mrcc0.mrcc_ctimer1_clkdiv(), mrcc0.mrcc_ctimer1_clksel()),
            CTimerInstance::CTimer2 => (mrcc0.mrcc_ctimer2_clkdiv(), mrcc0.mrcc_ctimer2_clksel()),
            CTimerInstance::CTimer3 => (mrcc0.mrcc_ctimer3_clkdiv(), mrcc0.mrcc_ctimer3_clksel()),
            CTimerInstance::CTimer4 => (mrcc0.mrcc_ctimer4_clkdiv(), mrcc0.mrcc_ctimer4_clksel()),
        };

        let (freq, variant) = match self.source {
            CTimerClockSel::FroLfDiv => {
                let freq = clocks.ensure_fro_lf_div_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = CtimerClkselMux::ClkrootFunc0;
                #[cfg(feature = "_mcxa5xx")]
                let mux = CtimerClkselMux::I0ClkrootSircDiv;

                (freq, mux)
            }
            CTimerClockSel::FroHfDiv => {
                let freq = clocks.ensure_fro_hf_div_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = CtimerClkselMux::ClkrootFunc1;
                #[cfg(feature = "_mcxa5xx")]
                let mux = CtimerClkselMux::I1ClkrootFircGated;

                (freq, mux)
            }
            #[cfg(not(feature = "sosc-as-gpio"))]
            CTimerClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = CtimerClkselMux::ClkrootFunc3;
                #[cfg(feature = "_mcxa5xx")]
                let mux = CtimerClkselMux::I3ClkrootSosc;

                (freq, mux)
            }
            #[cfg(feature = "_mcxa2xx")]
            CTimerClockSel::Clk16K => {
                let freq = clocks.ensure_clk_16k_vdd_core_active(&self.power)?;

                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = CtimerClkselMux::ClkrootFunc4;
                // TODO: MCXA5xx uses "LPOSC", which can either be clk_16k or clk_32k.
                // We do not support this yet.
                // #[cfg(feature = "_mcxa5xx")]
                // let mux = CtimerClkselMux::I4_CLKROOT_LPOSC;

                (freq, mux)
            }
            CTimerClockSel::Clk1M => {
                let freq = clocks.ensure_clk_1m_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = CtimerClkselMux::ClkrootFunc5;
                #[cfg(feature = "_mcxa5xx")]
                let mux = CtimerClkselMux::I5Clkroot1m;

                (freq, mux)
            }
            CTimerClockSel::Pll1ClkDiv => {
                let freq = clocks.ensure_pll1_clk_div_active(&self.power)?;
                // TODO: fix PAC names for consistency
                #[cfg(feature = "_mcxa2xx")]
                let mux = CtimerClkselMux::ClkrootFunc6;
                #[cfg(feature = "_mcxa5xx")]
                let mux = CtimerClkselMux::I6ClkrootSpllDiv;

                (freq, mux)
            }
            CTimerClockSel::None => {
                // no ClkrootFunc7, just write manually for now
                clksel.write(|w| w.set_mux(CtimerClkselMux::_RESERVED_7));
                clkdiv.modify(|w| {
                    w.set_reset(false);
                    w.set_halt(false)
                });
                return Ok(PreEnableParts::empty());
            }
        };

        let div = self.div.into_divisor();

        // Peripheral clock max functional clock limits: MCXA2xx 21.3.2, MCXA5xx 28.3.2
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };
        #[cfg(feature = "_mcxa2xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 90_000_000,
            VddLevel::OverDriveMode => 180_000_000,
        };
        #[cfg(feature = "_mcxa5xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 50_000_000,
            VddLevel::NormalMode => 150_000_000,
            VddLevel::OverDriveMode => 200_000_000,
        };

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "ctimer fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}

//
// FlexCAN
//

/// Selectable clocks for `FlexCAN` peripherals.
#[derive(Debug, Clone, Copy)]
pub enum CanClockSel {
    /// Gated FRO180M/FRO192M/FRO_HF/FIRC clock source ("fro_hf").
    FroHf,
    /// FRO_HF passed through its divider ("fro_hf_div").
    FroHfDiv,
    /// SOSC/XTAL/EXTAL external clock source.
    #[cfg(not(feature = "sosc-as-gpio"))]
    ClkIn,
    /// PLL1 clock output ("pll1_clk").
    Pll1Clk,

    // NOTE: mcxa5xx also exposes a USB_PLL_CLK source, but there is no
    // `ensure_usb_pll_clk_active()` helper yet, so it is omitted for now.
    /// Disabled.
    None,
}

/// Which instance of the `FlexCAN` peripheral is this?
///
/// Should not be directly selectable by end-users.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CanInstance {
    /// Instance 0
    Can0,
    /// Instance 1
    Can1,
}

/// Top level configuration for `FlexCAN` instances.
pub struct CanConfig {
    /// Power state required for this peripheral
    pub power: PoweredClock,
    /// Clock source
    pub source: CanClockSel,
    /// Clock divisor
    pub div: Div4,
    /// Which instance is this?
    // NOTE: should not be user settable
    pub(crate) instance: CanInstance,
}

impl SPConfHelper for CanConfig {
    fn pre_enable_config(&self, clocks: &Clocks) -> Result<PreEnableParts, ClockError> {
        let mrcc0 = crate::pac::MRCC0;

        let (clkdiv, clksel) = match self.instance {
            CanInstance::Can0 => (mrcc0.mrcc_flexcan0_clkdiv(), mrcc0.mrcc_flexcan0_clksel()),
            CanInstance::Can1 => (mrcc0.mrcc_flexcan1_clkdiv(), mrcc0.mrcc_flexcan1_clksel()),
        };

        let (freq, variant) = match self.source {
            CanClockSel::FroHf => {
                let freq = clocks.ensure_fro_hf_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FlexcanClkselMux::ClkrootFircGated;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FlexcanClkselMux::I1ClkrootFircGated;

                (freq, mux)
            }
            CanClockSel::FroHfDiv => {
                let freq = clocks.ensure_fro_hf_div_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FlexcanClkselMux::ClkrootFircDiv;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FlexcanClkselMux::I2ClkrootFircDiv;

                (freq, mux)
            }
            #[cfg(not(feature = "sosc-as-gpio"))]
            CanClockSel::ClkIn => {
                let freq = clocks.ensure_clk_in_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FlexcanClkselMux::ClkrootSosc;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FlexcanClkselMux::I3ClkrootSosc;

                (freq, mux)
            }
            CanClockSel::Pll1Clk => {
                let freq = clocks.ensure_pll1_clk_active(&self.power)?;
                #[cfg(feature = "_mcxa2xx")]
                let mux = FlexcanClkselMux::ClkrootSpll;
                #[cfg(feature = "_mcxa5xx")]
                let mux = FlexcanClkselMux::I6ClkrootSpll;

                (freq, mux)
            }
            CanClockSel::None => {
                clksel.write(|w| w.set_mux(FlexcanClkselMux::_RESERVED_7));
                clkdiv.modify(|w| {
                    w.set_reset(false);
                    w.set_halt(false);
                });
                return Ok(PreEnableParts::empty());
            }
        };

        // These values for MidDriveMode, NormalMode, and OverDriveMode come from the
        // peripheral clock max functional clock limits: MCXA2xx 21.3.2 (p. 845),
        // MCXA5xx 28.3.2 (p. 1273).
        let div = self.div.into_divisor();
        let power = match self.power {
            PoweredClock::NormalEnabledDeepSleepDisabled => clocks.active_power,
            PoweredClock::AlwaysEnabled => clocks.lp_power,
        };

        #[cfg(feature = "_mcxa2xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 45_000_000,
            VddLevel::OverDriveMode => 90_000_000,
        };

        #[cfg(feature = "_mcxa5xx")]
        let fmax: u32 = match power {
            VddLevel::MidDriveMode => 50_000_000,
            VddLevel::NormalMode | VddLevel::OverDriveMode => 100_000_000,
        };

        // Compare exactly without overflowing: the post-divider frequency
        // exceeds fmax exactly when `freq > fmax * div`.
        if (freq as u64) > (fmax as u64) * (div as u64) {
            return Err(ClockError::BadConfig {
                clock: "flexcan fclk",
                reason: "exceeds max rating",
            });
        }

        apply_div4!(self, clksel, clkdiv, variant, freq)
    }
}
