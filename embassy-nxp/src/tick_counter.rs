//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

/// # Panics
///
/// If the CPU runs from CLKIN or a PLL: the HAL doesn't set them up, so it doesn't know their
/// frequency.
#[cfg(lpc55)]
fn cpu_frequency() -> Hertz {
    use crate::pac::SYSCON;
    use crate::pac::syscon::vals::{MainclkselaSel, MainclkselbSel};

    let main_clk = match SYSCON.mainclkselb().read().sel() {
        MainclkselbSel::Enum0x0 => match SYSCON.mainclksela().read().sel() {
            MainclkselaSel::Enum0x0 => 12_000_000,
            MainclkselaSel::Enum0x2 => 1_000_000,
            MainclkselaSel::Enum0x3 => 96_000_000,
            _ => panic!("the frequency of CLKIN isn't known"),
        },
        MainclkselbSel::Enum0x3 => 32_768,
        _ => panic!("the frequency of the PLL isn't known"),
    };

    Hertz(main_clk / (u32::from(SYSCON.ahbclkdiv().read().div()) + 1))
}

/// The clock tree from the 24 MHz crystal to the CPU, without bypassed PLLs.
#[cfg(rt1xxx)]
fn cpu_frequency() -> Hertz {
    use crate::pac::ccm::vals::{PeriphClk2Sel, PeriphClkSel, PrePeriphClkSel};
    use crate::pac::{CCM, CCM_ANALOG};

    const OSC: u32 = 24_000_000;

    let cbcdr = CCM.cbcdr().read();
    let cbcmr = CCM.cbcmr().read();

    let pll2 = || {
        OSC * if CCM_ANALOG.pll_sys().read().div_select() {
            22
        } else {
            20
        }
    };
    let pll3 = || {
        OSC * if CCM_ANALOG.pll_usb1().read().div_select() {
            22
        } else {
            20
        }
    };
    let pfd = |pll: u32, frac: u8| (u64::from(pll) * 18 / u64::from(frac)) as u32;

    let periph_clk = match cbcdr.periph_clk_sel() {
        #[cfg(feature = "mimxrt1011")]
        PeriphClkSel::PeriphClkSel0 => match cbcmr.pre_periph_clk_sel() {
            PrePeriphClkSel::PrePeriphClkSel0 => pll2(),
            PrePeriphClkSel::PrePeriphClkSel1 => pfd(pll3(), CCM_ANALOG.pfd_480().read().pfd3_frac()),
            PrePeriphClkSel::PrePeriphClkSel2 => pfd(pll2(), CCM_ANALOG.pfd_528().read().pfd3_frac()),
            PrePeriphClkSel::PrePeriphClkSel3 => 500_000_000,
        },
        #[cfg(feature = "mimxrt1062")]
        PeriphClkSel::PeriphClkSel0 => match cbcmr.pre_periph_clk_sel() {
            PrePeriphClkSel::PrePeriphClkSel0 => pll2(),
            PrePeriphClkSel::PrePeriphClkSel1 => pfd(pll2(), CCM_ANALOG.pfd_528().read().pfd2_frac()),
            PrePeriphClkSel::PrePeriphClkSel2 => pfd(pll2(), CCM_ANALOG.pfd_528().read().pfd0_frac()),
            PrePeriphClkSel::PrePeriphClkSel3 => {
                let pll1 = OSC / 2 * u32::from(CCM_ANALOG.pll_arm().read().div_select());
                pll1 / (u32::from(CCM.cacrr().read().arm_podf().to_bits()) + 1)
            }
        },
        PeriphClkSel::PeriphClkSel1 => {
            let clk2 = match cbcmr.periph_clk2_sel() {
                PeriphClk2Sel::PeriphClk2Sel0 => pll3(),
                _ => OSC,
            };
            #[cfg(feature = "mimxrt1011")]
            let div = 1;
            #[cfg(feature = "mimxrt1062")]
            let div = u32::from(cbcdr.periph_clk2_podf().to_bits()) + 1;
            clk2 / div
        }
    };

    Hertz(periph_clk / (u32::from(cbcdr.ahb_podf().to_bits()) + 1))
}

embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
