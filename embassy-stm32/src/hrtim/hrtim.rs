//! Hrtim

use core::marker::PhantomData;

use embassy_hal_internal::Peri;

#[cfg(any(hrtim_v2, hrtim_g5))]
use super::TimF;
use super::low_level::HrTimer;
use super::{Instance, TimA, TimB, TimC, TimD, TimE};
use crate::hrtim::{Common, Master, SubTimer};

/// Struct used to divide a high resolution timer into multiple timing units
pub struct Hrtim<'d, H: Instance> {
    /// Common token
    ///
    /// Needed when starting/stopping timers etc
    pub common: Common,
    /// Master timer
    pub master: SubTimer<'d, H, Master>,
    /// Timer A
    pub tima: SubTimer<'d, H, TimA>,
    /// Timer B
    pub timb: SubTimer<'d, H, TimB>,
    /// Timer C
    pub timc: SubTimer<'d, H, TimC>,
    /// Timer D
    pub timd: SubTimer<'d, H, TimD>,
    /// Timer E
    pub time: SubTimer<'d, H, TimE>,

    /// Timer F
    #[cfg(any(hrtim_v2, hrtim_g5))]
    pub timf: SubTimer<'d, H, TimF>,
}

impl<'d, H: Instance> Hrtim<'d, H> {
    /// Create a new HRTIM driver.
    ///
    /// This splits the HRTIM into its constituent parts, which you can then use individually.
    pub fn new(tim: Peri<'d, H>) -> Self {
        Self::new_inner(tim)
    }

    fn new_inner(tim: Peri<'d, H>) -> Self {
        // Unused on H7, which has no DLL to calibrate
        #[allow(unused_mut, unused_variables)]
        let mut tim = HrTimer::new(tim);

        #[cfg(stm32f334)]
        if crate::pac::RCC.cfgr3().read().hrtim1sw() == crate::pac::rcc::vals::Timsw::Pll1PMul2 {
            tim.calibrate();
        }

        // H7 has no DLL to calibrate
        #[cfg(not(any(stm32f334, stm32h7)))]
        tim.calibrate();

        Self {
            common: Common,
            master: SubTimer { _p: PhantomData },
            tima: SubTimer { _p: PhantomData },
            timb: SubTimer { _p: PhantomData },
            timc: SubTimer { _p: PhantomData },
            timd: SubTimer { _p: PhantomData },
            time: SubTimer { _p: PhantomData },
            #[cfg(any(hrtim_v2, hrtim_g5))]
            timf: SubTimer { _p: PhantomData },
        }
    }
}
