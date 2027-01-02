#[cfg(not(hrtim_v1))]
use stm32_metapac::hrtim::vals::{AdcEvenTrg, AdcOddTrg};

// Note: The values here are the same as ADC5/7/9TRG[4:0]
/// ADC event source for ADC trigger 5, 7 and 9
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[cfg(not(hrtim_v1))]
pub enum AdcOddEvent {
    /// Mastertiming unit compare match 1
    MasterCmp1 = 0,
    /// Mastertiming unit compare match 2
    MasterCmp2 = 1,
    /// Mastertiming unit compare match 3
    MasterCmp3 = 2,
    /// Mastertiming unit compare match 4
    MasterCmp4 = 3,
    /// Mastertiming unit period event
    MasterPeriod = 4,
    /// External event 1
    Eev1 = 5,
    /// External event 2
    Eev2 = 6,
    /// External event 3
    Eev3 = 7,
    /// External event 4
    Eev4 = 8,
    /// External event 5
    Eev5 = 9,
    /// Tim unit A compare match 3
    TimACmp3 = 10,
    /// Tim unit A compare match 4
    TimACmp4 = 11,
    /// Tim unit A period event
    TimAPeriod = 12,
    /// Tim unit A reset or roll-over event
    TimAReset = 13,
    /// Tim unit B compare match 3
    TimBCmp3 = 14,
    /// Tim unit B compare match 4
    TimBCmp4 = 15,
    /// Tim unit B period event
    TimBPeriod = 16,
    /// Tim unit B reset or roll-over event
    TimBReset = 17,
    /// Tim unit C compare match 3
    TimCCmp3 = 18,
    /// Tim unit C compare match 4
    TimCCmp4 = 19,
    /// Tim unit C period event
    TimCPeriod = 20,
    /// Tim unit D compare match 3
    TimDCmp3 = 21,
    /// Tim unit D compare match 4
    TimDCmp4 = 22,
    /// Tim unit D period event
    TimDPeriod = 23,
    /// Tim unit E compare match 3
    TimECmp3 = 24,
    /// Tim unit E compare match 4
    TimECmp4 = 25,
    /// Tim unit E period event
    TimEPeriod = 26,
    /// Tim unit F compare match 2
    TimFCmp2 = 27,
    /// Tim unit F compare match 3
    TimFCmp3 = 28,
    /// Tim unit F compare match 4
    TimFCmp4 = 29,
    /// Tim unit F period event
    TimFPeriod = 30,
    /// Tim unit F reset or roll-over event
    TimFReset = 31,
}

// Note: The values here are the same as ADC6/8/10TRG[4:0]
/// ADC event source for ADC trigger 6, 8 and 10
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[cfg(not(hrtim_v1))]
pub enum AdcEvenEvent {
    /// Mastertiming unit compare match 1
    MasterCmp1 = 0,
    /// Mastertiming unit compare match 2
    MasterCmp2 = 1,
    /// Mastertiming unit compare match 3
    MasterCmp3 = 2,
    /// Mastertiming unit compare match 4
    MasterCmp4 = 3,
    /// Mastertiming unit period event
    MasterPeriod = 4,
    /// External event 6
    Eev6 = 5,
    /// External event 7
    Eev7 = 6,
    /// External event 8
    Eev8 = 7,
    /// External event 9
    Eev9 = 8,
    /// External event 10
    Eev10 = 9,
    /// Tim unit A compare match 2
    TimACmp2 = 10,
    /// Tim unit A compare match 4
    TimACmp4 = 11,
    /// Tim unit A period event
    TimAPeriod = 12,
    /// Tim unit B compare match 2
    TimBCmp2 = 13,
    /// Tim unit B compare match 4
    TimBCmp4 = 14,
    /// Tim unit B period event
    TimBPeriod = 15,
    /// Tim unit C compare match 2
    TimCCmp2 = 16,
    /// Tim unit C compare match 4
    TimCCmp4 = 17,
    /// Tim unit C period event
    TimCPeriod = 18,
    /// Tim unit C reset or roll-over event
    TimCReset = 19,
    /// Tim unit D compare match 2
    TimDCmp2 = 20,
    /// Tim unit D compare match 4
    TimDCmp4 = 21,
    /// Tim unit D period event
    TimDPeriod = 22,
    /// Tim unit D reset or roll-over event
    TimDReset = 23,
    /// Tim unit E compare match 2
    TimECmp2 = 24,
    /// Tim unit E compare match 3
    TimECmp3 = 25,
    /// Tim unit E compare match 4
    TimECmp4 = 26,
    /// Tim unit E reset or roll-over event
    TimEReset = 27,
    /// Tim unit F compare match 2
    TimFCmp2 = 28,
    /// Tim unit F compare match 3
    TimFCmp3 = 29,
    /// Tim unit F compare match 4
    TimFCmp4 = 30,
    /// Tim unit F period event
    TimFPeriod = 31,
}

#[cfg(not(hrtim_v1))]
impl From<AdcOddEvent> for AdcOddTrg {
    fn from(value: AdcOddEvent) -> Self {
        match value {
            AdcOddEvent::MasterCmp1 => AdcOddTrg::Mstcmp1,
            AdcOddEvent::MasterCmp2 => AdcOddTrg::Mstcmp2,
            AdcOddEvent::MasterCmp3 => AdcOddTrg::Mstcmp3,
            AdcOddEvent::MasterCmp4 => AdcOddTrg::Mstcmp4,
            AdcOddEvent::MasterPeriod => AdcOddTrg::Mstper,
            AdcOddEvent::Eev1 => AdcOddTrg::Eev1,
            AdcOddEvent::Eev2 => AdcOddTrg::Eev2,
            AdcOddEvent::Eev3 => AdcOddTrg::Eev3,
            AdcOddEvent::Eev4 => AdcOddTrg::Eev4,
            AdcOddEvent::Eev5 => AdcOddTrg::Eev5,
            AdcOddEvent::TimACmp3 => AdcOddTrg::Tacmp3,
            AdcOddEvent::TimACmp4 => AdcOddTrg::Tacmp4,
            AdcOddEvent::TimAPeriod => AdcOddTrg::Taper,
            AdcOddEvent::TimAReset => AdcOddTrg::Tarst,
            AdcOddEvent::TimBCmp3 => AdcOddTrg::Tbcmp3,
            AdcOddEvent::TimBCmp4 => AdcOddTrg::Tbcmp4,
            AdcOddEvent::TimBPeriod => AdcOddTrg::Tbper,
            AdcOddEvent::TimBReset => AdcOddTrg::Tbrst,
            AdcOddEvent::TimCCmp3 => AdcOddTrg::Tccmp3,
            AdcOddEvent::TimCCmp4 => AdcOddTrg::Tccmp4,
            AdcOddEvent::TimCPeriod => AdcOddTrg::Tcper,
            AdcOddEvent::TimDCmp3 => AdcOddTrg::Tdcmp3,
            AdcOddEvent::TimDCmp4 => AdcOddTrg::Tdcmp4,
            AdcOddEvent::TimDPeriod => AdcOddTrg::Tdper,
            AdcOddEvent::TimECmp3 => AdcOddTrg::Tecmp3,
            AdcOddEvent::TimECmp4 => AdcOddTrg::Tecmp4,
            AdcOddEvent::TimEPeriod => AdcOddTrg::Teper,
            AdcOddEvent::TimFCmp2 => AdcOddTrg::Tfcmp2,
            AdcOddEvent::TimFCmp3 => AdcOddTrg::Tfcmp3,
            AdcOddEvent::TimFCmp4 => AdcOddTrg::Tfcmp4,
            AdcOddEvent::TimFPeriod => AdcOddTrg::Tfper,
            AdcOddEvent::TimFReset => AdcOddTrg::Tfrst,
        }
    }
}

#[cfg(not(hrtim_v1))]
impl From<AdcEvenEvent> for AdcEvenTrg {
    fn from(value: AdcEvenEvent) -> Self {
        match value {
            AdcEvenEvent::MasterCmp1 => AdcEvenTrg::Mstcmp1,
            AdcEvenEvent::MasterCmp2 => AdcEvenTrg::Mstcmp2,
            AdcEvenEvent::MasterCmp3 => AdcEvenTrg::Mstcmp3,
            AdcEvenEvent::MasterCmp4 => AdcEvenTrg::Mstcmp4,
            AdcEvenEvent::MasterPeriod => AdcEvenTrg::Mstper,
            AdcEvenEvent::Eev6 => AdcEvenTrg::Eev6,
            AdcEvenEvent::Eev7 => AdcEvenTrg::Eev7,
            AdcEvenEvent::Eev8 => AdcEvenTrg::Eev8,
            AdcEvenEvent::Eev9 => AdcEvenTrg::Eev9,
            AdcEvenEvent::Eev10 => AdcEvenTrg::Eev10,
            AdcEvenEvent::TimACmp2 => AdcEvenTrg::Tacmp2,
            AdcEvenEvent::TimACmp4 => AdcEvenTrg::Tacmp4,
            AdcEvenEvent::TimAPeriod => AdcEvenTrg::Taper,
            AdcEvenEvent::TimBCmp2 => AdcEvenTrg::Tbcmp2,
            AdcEvenEvent::TimBCmp4 => AdcEvenTrg::Tbcmp4,
            AdcEvenEvent::TimBPeriod => AdcEvenTrg::Tbper,
            AdcEvenEvent::TimCCmp2 => AdcEvenTrg::Tccmp2,
            AdcEvenEvent::TimCCmp4 => AdcEvenTrg::Tccmp4,
            AdcEvenEvent::TimCPeriod => AdcEvenTrg::Tcper,
            AdcEvenEvent::TimCReset => AdcEvenTrg::Tcrst,
            AdcEvenEvent::TimDCmp2 => AdcEvenTrg::Tdcmp2,
            AdcEvenEvent::TimDCmp4 => AdcEvenTrg::Tdcmp4,
            AdcEvenEvent::TimDPeriod => AdcEvenTrg::Tdper,
            AdcEvenEvent::TimDReset => AdcEvenTrg::Tdrst,
            AdcEvenEvent::TimECmp2 => AdcEvenTrg::Tecmp2,
            AdcEvenEvent::TimECmp3 => AdcEvenTrg::Tecmp3,
            AdcEvenEvent::TimECmp4 => AdcEvenTrg::Tecmp4,
            AdcEvenEvent::TimEReset => AdcEvenTrg::Terst,
            AdcEvenEvent::TimFCmp2 => AdcEvenTrg::Tfcmp2,
            AdcEvenEvent::TimFCmp3 => AdcEvenTrg::Tfcmp3,
            AdcEvenEvent::TimFCmp4 => AdcEvenTrg::Tfcmp4,
            AdcEvenEvent::TimFPeriod => AdcEvenTrg::Tfper,
        }
    }
}

bitflags::bitflags! {
    /// ADC event source for ADC trigger 1 and 3
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct AdcOddEvents: u32 {
        /// Mastertiming unit compare match 1
        const MASTER_CMP1 = 1 << 0;
        /// Mastertiming unit compare match 2
        const MASTER_CMP2 = 1 << 1;
        /// Mastertiming unit compare match 3
        const MASTER_CMP3 = 1 << 2;
        /// Mastertiming unit compare match 4
        const MASTER_CMP4 = 1 << 3;
        /// Mastertiming unit period event
        const MASTER_PERIOD = 1 << 4;
        /// External event 1
        const EEV1 = 1 << 5;
        /// External event 2
        const EEV2 = 1 << 6;
        /// External event 3
        const EEV3 = 1 << 7;
        /// External event 4
        const EEV4 = 1 << 8;
        /// External event 5
        const EEV5 = 1 << 9;
        /// Tim unit A compare match 2
        #[cfg(hrtim_v1)]
        const TIMA_CMP2 = 1 << 10;
        /// Tim unit F compare match 2
        #[cfg(not(hrtim_v1))]
        const TIMF_CMP2 = 1 << 10;
        /// Tim unit A compare match 3
        const TIMA_CMP3 = 1 << 11;
        /// Tim unit A compare match 4
        const TIMA_CMP4 = 1 << 12;
        /// Tim unit A period event
        const TIMA_PERIOD = 1 << 13;
        /// Tim unit A reset or roll-over event
        const TIMA_RESET = 1 << 14;
        /// Tim unit B compare match 2
        #[cfg(hrtim_v1)]
        const TIMB_CMP2 = 1 << 15;
        /// Tim unit F compare match 3
        #[cfg(not(hrtim_v1))]
        const TIMF_CMP3 = 1 << 15;
        /// Tim unit B compare match 3
        const TIMB_CMP3 = 1 << 16;
        /// Tim unit B compare match 4
        const TIMB_CMP4 = 1 << 17;
        /// Tim unit B period event
        const TIMB_PERIOD = 1 << 18;
        /// Tim unit B reset or roll-over event
        const TIMB_RESET = 1 << 19;
        /// Tim unit C compare match 2
        #[cfg(hrtim_v1)]
        const TIMC_CMP2 = 1 << 20;
        /// Tim unit F compare match 4
        #[cfg(not(hrtim_v1))]
        const TIMF_CMP4 = 1 << 20;
        /// Tim unit C compare match 3
        const TIMC_CMP3 = 1 << 21;
        /// Tim unit C compare match 4
        const TIMC_CMP4 = 1 << 22;
        /// Tim unit C period event
        const TIMC_PERIOD = 1 << 23;
        /// Tim unit D compare match 2
        #[cfg(hrtim_v1)]
        const TIMD_CMP2 = 1 << 24;
        /// Tim unit F period event
        #[cfg(not(hrtim_v1))]
        const TIMF_PERIOD = 1 << 24;
        /// Tim unit D compare match 3
        const TIMD_CMP3 = 1 << 25;
        /// Tim unit D compare match 4
        const TIMD_CMP4 = 1 << 26;
        /// Tim unit D period event
        const TIMD_PERIOD = 1 << 27;
        /// Tim unit E compare match 2
        #[cfg(hrtim_v1)]
        const TIME_CMP2 = 1 << 28;
        /// Tim unit F reset or roll-over event
        #[cfg(not(hrtim_v1))]
        const TIMF_RESET = 1 << 28;
        /// Tim unit E compare match 3
        const TIME_CMP3 = 1 << 29;
        /// Tim unit E compare match 4
        const TIME_CMP4 = 1 << 30;
        /// Tim unit E period event
        const TIME_PERIOD = 1 << 31;
    }

    /// ADC event source for ADC trigger 2 and 4
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct AdcEvenEvents: u32 {
        /// Mastertiming unit compare match 1
        const MASTER_CMP1 = 1 << 0;
        /// Mastertiming unit compare match 2
        const MASTER_CMP2 = 1 << 1;
        /// Mastertiming unit compare match 3
        const MASTER_CMP3 = 1 << 2;
        /// Mastertiming unit compare match 4
        const MASTER_CMP4 = 1 << 3;
        /// Mastertiming unit period event
        const MASTER_PERIOD = 1 << 4;
        /// External event 6
        const EEV6 = 1 << 5;
        /// External event 7
        const EEV7 = 1 << 6;
        /// External event 8
        const EEV8 = 1 << 7;
        /// External event 9
        const EEV9 = 1 << 8;
        /// External event 10
        const EEV10 = 1 << 9;
        /// Tim unit A compare match 2
        const TIMA_CMP2 = 1 << 10;
        /// Tim unit A compare match 3
        #[cfg(hrtim_v1)]
        const TIMA_CMP3 = 1 << 11;
        /// Tim unit F compare match 2
        #[cfg(not(hrtim_v1))]
        const TIMF_CMP2 = 1 << 11;
        /// Tim unit A compare match 4
        const TIMA_CMP4 = 1 << 12;
        /// Tim unit A period event
        const TIMA_PERIOD = 1 << 13;
        /// Tim unit B compare match 2
        const TIMB_CMP2 = 1 << 14;
        /// Tim unit B compare match 3
        #[cfg(hrtim_v1)]
        const TIMB_CMP3 = 1 << 15;
        /// Tim unit F compare match 3
        #[cfg(not(hrtim_v1))]
        const TIMF_CMP3 = 1 << 15;
        /// Tim unit B compare match 4
        const TIMB_CMP4 = 1 << 16;
        /// Tim unit B period event
        const TIMB_PERIOD = 1 << 17;
        /// Tim unit C compare match 2
        const TIMC_CMP2 = 1 << 18;
        /// Tim unit C compare match 3
        #[cfg(hrtim_v1)]
        const TIMC_CMP3 = 1 << 19;
        /// Tim unit F compare match 4
        #[cfg(not(hrtim_v1))]
        const TIMF_CMP4 = 1 << 19;
        /// Tim unit C compare match 4
        const TIMC_CMP4 = 1 << 20;
        /// Tim unit C period event
        const TIMC_PERIOD = 1 << 21;
        /// Tim unit C reset or roll-over event
        const TIMC_RESET = 1 << 22;
        /// Tim unit D compare match 2
        const TIMD_CMP2 = 1 << 23;
        /// Tim unit D compare match 3
        #[cfg(hrtim_v1)]
        const TIMD_CMP3 = 1 << 24;
        /// Tim unit F period event
        #[cfg(not(hrtim_v1))]
        const TIMF_PERIOD = 1 << 24;
        /// Tim unit D compare match 4
        const TIMD_CMP4 = 1 << 25;
        /// Tim unit D period event
        const TIMD_PERIOD = 1 << 26;
        /// Tim unit D reset or roll-over event
        const TIMD_RESET = 1 << 27;
        /// Tim unit E compare match 2
        const TIME_CMP2 = 1 << 28;
        /// Tim unit E compare match 3
        const TIME_CMP3 = 1 << 29;
        /// Tim unit E compare match 4
        const TIME_CMP4 = 1 << 30;
        /// Tim unit E reset or roll-over event
        const TIME_RESET = 1 << 31;
    }
}

#[cfg(not(hrtim_v1))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AdcPostscaler {
    Div1,
    Div2,
    Div3,
    Div4,
    Div5,
    Div6,
    Div7,
    Div8,
    Div9,
    Div10,
    Div11,
    Div12,
    Div13,
    Div14,
    Div15,
    Div16,
    Div17,
    Div18,
    Div19,
    Div20,
    Div21,
    Div22,
    Div23,
    Div24,
    Div25,
    Div26,
    Div27,
    Div28,
    Div29,
    Div30,
    Div31,
    Div32,
}

#[cfg(not(hrtim_v1))]
impl From<AdcPostscaler> for u8 {
    fn from(value: AdcPostscaler) -> Self {
        match value {
            AdcPostscaler::Div1 => 0,
            AdcPostscaler::Div2 => 1,
            AdcPostscaler::Div3 => 2,
            AdcPostscaler::Div4 => 3,
            AdcPostscaler::Div5 => 4,
            AdcPostscaler::Div6 => 5,
            AdcPostscaler::Div7 => 6,
            AdcPostscaler::Div8 => 7,
            AdcPostscaler::Div9 => 8,
            AdcPostscaler::Div10 => 9,
            AdcPostscaler::Div11 => 10,
            AdcPostscaler::Div12 => 11,
            AdcPostscaler::Div13 => 12,
            AdcPostscaler::Div14 => 13,
            AdcPostscaler::Div15 => 14,
            AdcPostscaler::Div16 => 15,
            AdcPostscaler::Div17 => 16,
            AdcPostscaler::Div18 => 17,
            AdcPostscaler::Div19 => 18,
            AdcPostscaler::Div20 => 19,
            AdcPostscaler::Div21 => 20,
            AdcPostscaler::Div22 => 21,
            AdcPostscaler::Div23 => 22,
            AdcPostscaler::Div24 => 23,
            AdcPostscaler::Div25 => 24,
            AdcPostscaler::Div26 => 25,
            AdcPostscaler::Div27 => 26,
            AdcPostscaler::Div28 => 27,
            AdcPostscaler::Div29 => 28,
            AdcPostscaler::Div30 => 29,
            AdcPostscaler::Div31 => 30,
            AdcPostscaler::Div32 => 31,
        }
    }
}
