//! AdvancedPwm

use embassy_hal_internal::Peri;

#[cfg(any(hrtim_v2, hrtim_g5))]
use super::TimF;
use super::low_level::HrTimer;
use super::{Instance, TimA, TimB, TimC, TimD, TimE};
use crate::hrtim::HrPin1;

/// Struct used to divide a high resolution timer into multiple channels
pub struct AdvancedPwm<'d, T: Instance> {
    _inner: HrTimer<'d, T>,
}

impl<'d, T: Instance> AdvancedPwm<'d, T> {
    /// Create a new HRTIM driver.
    ///
    /// This splits the HRTIM into its constituent parts, which you can then use individually.
    pub fn new(
        tim: Peri<'d, T>,
        _cha: Option<if_afio!(HrPin1<'d, T, TimA, A>)>,
        _chb: Option<if_afio!(HrPin1<'d, T, TimB, A>)>,
        _chc: Option<if_afio!(HrPin1<'d, T, TimC, A>)>,
        _chd: Option<if_afio!(HrPin1<'d, T, TimD, A>)>,
        _che: Option<if_afio!(HrPin1<'d, T, TimE, A>)>,
        #[cfg(any(hrtim_v2, hrtim_g5))] _chf: Option<if_afio!(HrPin1<'d, T, TimF, A>)>,
    ) -> Self {
        Self::new_inner(tim)
    }

    fn new_inner(tim: Peri<'d, T>) -> Self {
        #[allow(unused_mut)]
        let mut tim = HrTimer::new(tim);

        #[cfg(stm32f334)]
        if crate::pac::RCC.cfgr3().read().hrtim1sw() == crate::pac::rcc::vals::Timsw::Pll1P {
            tim.calibrate();
        }

        // H7 has no DLL to calibrate
        #[cfg(not(any(stm32f334, stm32h7)))]
        tim.calibrate();

        Self { _inner: tim }
    }
}
