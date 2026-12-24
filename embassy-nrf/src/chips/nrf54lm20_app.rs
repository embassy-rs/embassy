/// Peripheral Access Crate
#[allow(unused_imports)]
#[rustfmt::skip]
pub mod pac {
    pub use nrf_pac::*;

    #[cfg(feature = "_ns")]
    #[doc(no_inline)]
    pub use nrf_pac::{
        FICR_NS as FICR,
        DPPIC00_NS as DPPIC00,
        PPIB00_NS as PPIB00,
        PPIB01_NS as PPIB01,
        AAR00_NS as AAR00,
        CCM00_NS as CCM00,
        ECB00_NS as ECB00,
        SPIM00_NS as SPIM00,
        SPIS00_NS as SPIS00,
        UARTE00_NS as UARTE00,
        VPR00_NS as VPR00,
        P2_NS as P2,
        P3_NS as P3,
        CTRLAP_NS as CTRLAP,
        TAD_NS as TAD,
        TIMER00_NS as TIMER00,
        EGU00_NS as EGU00,
        DPPIC10_NS as DPPIC10,
        PPIB10_NS as PPIB10,
        PPIB11_NS as PPIB11,
        TIMER10_NS as TIMER10,
        EGU10_NS as EGU10,
        RADIO_NS as RADIO,
        DPPIC20_NS as DPPIC20,
        PPIB20_NS as PPIB20,
        PPIB21_NS as PPIB21,
        PPIB22_NS as PPIB22,
        SPIM20_NS as SPIM20,
        SPIS20_NS as SPIS20,
        TWIM20_NS as TWIM20,
        TWIS20_NS as TWIS20,
        UARTE20_NS as UARTE20,
        SPIM21_NS as SPIM21,
        SPIS21_NS as SPIS21,
        TWIM21_NS as TWIM21,
        TWIS21_NS as TWIS21,
        UARTE21_NS as UARTE21,
        SPIM22_NS as SPIM22,
        SPIS22_NS as SPIS22,
        TWIM22_NS as TWIM22,
        TWIS22_NS as TWIS22,
        UARTE22_NS as UARTE22,
        EGU20_NS as EGU20,
        TIMER20_NS as TIMER20,
        TIMER21_NS as TIMER21,
        TIMER22_NS as TIMER22,
        TIMER23_NS as TIMER23,
        TIMER24_NS as TIMER24,
        MEMCONF_NS as MEMCONF,
        PDM20_NS as PDM20,
        PDM21_NS as PDM21,
        PWM20_NS as PWM20,
        PWM21_NS as PWM21,
        PWM22_NS as PWM22,
        SAADC_NS as SAADC,
        NFCT_NS as NFCT,
        TEMP_NS as TEMP,
        P1_NS as P1,
        GPIOTE20_NS as GPIOTE20,
        I2S20_NS as I2S20,
        QDEC20_NS as QDEC20,
        QDEC21_NS as QDEC21,
        GRTC_NS as GRTC,
        USBHSCORE_NS as USBHSCORE,
        USBHS_NS as USBHS,
        VREGUSB_NS as VREGUSB,
        DPPIC30_NS as DPPIC30,
        PPIB30_NS as PPIB30,
        SPIM30_NS as SPIM30,
        SPIS30_NS as SPIS30,
        TWIM30_NS as TWIM30,
        TWIS30_NS as TWIS30,
        UARTE30_NS as UARTE30,
        COMP_NS as COMP,
        LPCOMP_NS as LPCOMP,
        WDT31_NS as WDT31,
        P0_NS as P0,
        GPIOTE30_NS as GPIOTE30,
        CLOCK_NS as CLOCK,
        POWER_NS as POWER,
        RESET_NS as RESET,
        OSCILLATORS_NS as OSCILLATORS,
        REGULATORS_NS as REGULATORS,
        TPIU_NS as TPIU,
        ETM_NS as ETM,
    };

    #[cfg(feature = "_s")]
    #[doc(no_inline)]
    pub use nrf_pac::{
        FICR_NS as FICR,
        SICR_S as SICR,
        ICACHEDATA_S as ICACHEDATA,
        ICACHEINFO_S as ICACHEINFO,
        SWI00_S as SWI00,
        SWI01_S as SWI01,
        SWI02_S as SWI02,
        SWI03_S as SWI03,
        SPU00_S as SPU00,
        MPC00_S as MPC00,
        DPPIC00_S as DPPIC00,
        PPIB00_S as PPIB00,
        PPIB01_S as PPIB01,
        KMU_S as KMU,
        AAR00_S as AAR00,
        CCM00_S as CCM00,
        ECB00_S as ECB00,
        CRACEN_S as CRACEN,
        SPIM00_S as SPIM00,
        SPIS00_S as SPIS00,
        UARTE00_S as UARTE00,
        GLITCHDET_S as GLITCHDET,
        RRAMC_S as RRAMC,
        VPR00_S as VPR00,
        P2_S as P2,
        P3_S as P3,
        CTRLAP_S as CTRLAP,
        TAD_S as TAD,
        TIMER00_S as TIMER00,
        EGU00_S as EGU00,
        SPU10_S as SPU10,
        DPPIC10_S as DPPIC10,
        PPIB10_S as PPIB10,
        PPIB11_S as PPIB11,
        TIMER10_S as TIMER10,
        EGU10_S as EGU10,
        RADIO_S as RADIO,
        SPU20_S as SPU20,
        DPPIC20_S as DPPIC20,
        PPIB20_S as PPIB20,
        PPIB21_S as PPIB21,
        PPIB22_S as PPIB22,
        SPIM20_S as SPIM20,
        SPIS20_S as SPIS20,
        TWIM20_S as TWIM20,
        TWIS20_S as TWIS20,
        UARTE20_S as UARTE20,
        SPIM21_S as SPIM21,
        SPIS21_S as SPIS21,
        TWIM21_S as TWIM21,
        TWIS21_S as TWIS21,
        UARTE21_S as UARTE21,
        SPIM22_S as SPIM22,
        SPIS22_S as SPIS22,
        TWIM22_S as TWIM22,
        TWIS22_S as TWIS22,
        UARTE22_S as UARTE22,
        EGU20_S as EGU20,
        TIMER20_S as TIMER20,
        TIMER21_S as TIMER21,
        TIMER22_S as TIMER22,
        TIMER23_S as TIMER23,
        TIMER24_S as TIMER24,
        MEMCONF_S as MEMCONF,
        PDM20_S as PDM20,
        PDM21_S as PDM21,
        PWM20_S as PWM20,
        PWM21_S as PWM21,
        PWM22_S as PWM22,
        SAADC_S as SAADC,
        NFCT_S as NFCT,
        TEMP_S as TEMP,
        P1_S as P1,
        GPIOTE20_S as GPIOTE20,
        TAMPC_S as TAMPC,
        QDEC20_S as QDEC20,
        QDEC21_S as QDEC21,
        GRTC_S as GRTC,
        USBHSCORE_S as USBHSCORE,
        USBHS_S as USBHS,
        VREGUSB_S as VREGUSB,
        SPU30_S as SPU30,
        DPPIC30_S as DPPIC30,
        PPIB30_S as PPIB30,
        SPIM30_S as SPIM30,
        SPIS30_S as SPIS30,
        TWIM30_S as TWIM30,
        TWIS30_S as TWIS30,
        UARTE30_S as UARTE30,
        COMP_S as COMP,
        LPCOMP_S as LPCOMP,
        WDT30_S as WDT30,
        WDT31_S as WDT31,
        P0_S as P0,
        GPIOTE30_S as GPIOTE30,
        CLOCK_S as CLOCK,
        POWER_S as POWER,
        RESET_S as RESET,
        OSCILLATORS_S as OSCILLATORS,
        REGULATORS_S as REGULATORS,
        CRACENCORE_S as CRACENCORE,
        CPUC_S as CPUC,
        ICACHE_S as ICACHE,
    };
}

pub const FORCE_COPY_BUFFER_SIZE: usize = 1024;

// 2036 KB usable RRAM
#[allow(unused)]
pub const FLASH_SIZE: usize = 2036 * 1024;

#[allow(unused)]
pub const GRTC_CC_COUNT: usize = 12;
#[allow(unused)]
pub const GRTC_IRQ_COUNT: usize = 4;

embassy_hal_internal::peripherals! {
    // USB
    USBHS,

    // PPI
    PPI00_CH0,
    PPI00_CH1,
    PPI00_CH2,
    PPI00_CH3,
    PPI00_CH4,
    PPI00_CH5,
    PPI00_CH6,
    PPI00_CH7,

    PPI10_CH0,
    PPI10_CH1,
    PPI10_CH2,
    PPI10_CH3,
    PPI10_CH4,
    PPI10_CH5,
    PPI10_CH6,
    PPI10_CH7,
    PPI10_CH8,
    PPI10_CH9,
    PPI10_CH10,
    PPI10_CH11,
    PPI10_CH12,
    PPI10_CH13,
    PPI10_CH14,
    PPI10_CH15,
    PPI10_CH16,
    PPI10_CH17,
    PPI10_CH18,
    PPI10_CH19,
    PPI10_CH20,
    PPI10_CH21,
    PPI10_CH22,
    PPI10_CH23,

    PPI20_CH0,
    PPI20_CH1,
    PPI20_CH2,
    PPI20_CH3,
    PPI20_CH4,
    PPI20_CH5,
    PPI20_CH6,
    PPI20_CH7,
    PPI20_CH8,
    PPI20_CH9,
    PPI20_CH10,
    PPI20_CH11,
    PPI20_CH12,
    PPI20_CH13,
    PPI20_CH14,
    PPI20_CH15,

    PPI30_CH0,
    PPI30_CH1,
    PPI30_CH2,
    PPI30_CH3,

    PPI00_GROUP0,
    PPI00_GROUP1,

    PPI10_GROUP0,
    PPI10_GROUP1,
    PPI10_GROUP2,
    PPI10_GROUP3,
    PPI10_GROUP4,
    PPI10_GROUP5,

    PPI20_GROUP0,
    PPI20_GROUP1,
    PPI20_GROUP2,
    PPI20_GROUP3,
    PPI20_GROUP4,
    PPI20_GROUP5,

    PPI30_GROUP0,
    PPI30_GROUP1,

    // PPI BRIDGE channels
    PPIB00_CH0,
    PPIB00_CH1,
    PPIB00_CH2,
    PPIB00_CH3,
    PPIB00_CH4,
    PPIB00_CH5,
    PPIB00_CH6,
    PPIB00_CH7,

    PPIB01_CH0,
    PPIB01_CH1,
    PPIB01_CH2,
    PPIB01_CH3,
    PPIB01_CH4,
    PPIB01_CH5,
    PPIB01_CH6,
    PPIB01_CH7,

    PPIB10_CH0,
    PPIB10_CH1,
    PPIB10_CH2,
    PPIB10_CH3,
    PPIB10_CH4,
    PPIB10_CH5,
    PPIB10_CH6,
    PPIB10_CH7,

    PPIB11_CH0,
    PPIB11_CH1,
    PPIB11_CH2,
    PPIB11_CH3,
    PPIB11_CH4,
    PPIB11_CH5,
    PPIB11_CH6,
    PPIB11_CH7,
    PPIB11_CH8,
    PPIB11_CH9,
    PPIB11_CH10,
    PPIB11_CH11,
    PPIB11_CH12,
    PPIB11_CH13,
    PPIB11_CH14,
    PPIB11_CH15,

    PPIB20_CH0,
    PPIB20_CH1,
    PPIB20_CH2,
    PPIB20_CH3,
    PPIB20_CH4,
    PPIB20_CH5,
    PPIB20_CH6,
    PPIB20_CH7,

    PPIB21_CH0,
    PPIB21_CH1,
    PPIB21_CH2,
    PPIB21_CH3,
    PPIB21_CH4,
    PPIB21_CH5,
    PPIB21_CH6,
    PPIB21_CH7,
    PPIB21_CH8,
    PPIB21_CH9,
    PPIB21_CH10,
    PPIB21_CH11,
    PPIB21_CH12,
    PPIB21_CH13,
    PPIB21_CH14,
    PPIB21_CH15,

    PPIB22_CH0,
    PPIB22_CH1,
    PPIB22_CH2,
    PPIB22_CH3,

    PPIB30_CH0,
    PPIB30_CH1,
    PPIB30_CH2,
    PPIB30_CH3,

    // Timers
    TIMER00,
    TIMER10,
    TIMER20,
    TIMER21,
    TIMER22,
    TIMER23,
    TIMER24,

    // GPIO port 0
    P0_00,
    P0_01,
    P0_02,
    P0_03,
    P0_04,
    P0_05,
    P0_06,
    P0_07,
    P0_08,
    P0_09,

    // GPIO port 1
    P1_00,
    #[cfg(feature = "nfc-pins-as-gpio")]
    P1_01,
    #[cfg(feature = "nfc-pins-as-gpio")]
    P1_02,
    P1_03,
    P1_04,
    P1_05,
    P1_06,
    P1_07,
    P1_08,
    P1_09,
    P1_10,
    P1_11,
    P1_12,
    P1_13,
    P1_14,
    P1_15,
    P1_16,
    P1_17,
    P1_18,
    P1_19,
    P1_20,
    P1_21,
    P1_22,
    P1_23,
    P1_24,
    P1_25,
    P1_26,
    P1_27,
    P1_28,
    P1_29,
    P1_30,
    P1_31,


    // GPIO port 2
    P2_00,
    P2_01,
    P2_02,
    P2_03,
    P2_04,
    P2_05,
    P2_06,
    P2_07,
    P2_08,
    P2_09,
    P2_10,

    // GPIO port 3
    P3_00,
    P3_01,
    P3_02,
    P3_03,
    P3_04,
    P3_05,
    P3_06,
    P3_07,
    P3_08,
    P3_09,
    P3_10,
    P3_11,
    P3_12,

    // GRTC. The time driver's channel is not handed out: the one a
    // `time-driver-grtc-ccN` feature selects, else CC11.
    #[cfg(not(feature = "time-driver-grtc-cc0"))]
    GRTC_CH0,
    #[cfg(not(feature = "time-driver-grtc-cc1"))]
    GRTC_CH1,
    #[cfg(not(feature = "time-driver-grtc-cc2"))]
    GRTC_CH2,
    #[cfg(not(feature = "time-driver-grtc-cc3"))]
    GRTC_CH3,
    #[cfg(not(feature = "time-driver-grtc-cc4"))]
    GRTC_CH4,
    #[cfg(not(feature = "time-driver-grtc-cc5"))]
    GRTC_CH5,
    #[cfg(not(feature = "time-driver-grtc-cc6"))]
    GRTC_CH6,
    #[cfg(not(feature = "time-driver-grtc-cc7"))]
    GRTC_CH7,
    #[cfg(not(feature = "time-driver-grtc-cc8"))]
    GRTC_CH8,
    #[cfg(not(feature = "time-driver-grtc-cc9"))]
    GRTC_CH9,
    #[cfg(not(feature = "time-driver-grtc-cc10"))]
    GRTC_CH10,
    #[cfg(not(all(
        feature = "time-driver-grtc",
        not(any(
            feature = "time-driver-grtc-cc0",
            feature = "time-driver-grtc-cc1",
            feature = "time-driver-grtc-cc2",
            feature = "time-driver-grtc-cc3",
            feature = "time-driver-grtc-cc4",
            feature = "time-driver-grtc-cc5",
            feature = "time-driver-grtc-cc6",
            feature = "time-driver-grtc-cc7",
            feature = "time-driver-grtc-cc8",
            feature = "time-driver-grtc-cc9",
            feature = "time-driver-grtc-cc10",
        ))
    )))]
    GRTC_CH11,

    // PWM
    PWM20,
    PWM21,
    PWM22,

    // SERIAL
    SERIAL00,
    SERIAL20,
    SERIAL21,
    SERIAL22,
    SERIAL30,

    // SAADC
    SAADC,

    // RADIO
    RADIO,


    // EGU channels
    EGU00_CH0,
    EGU00_CH1,
    EGU00_CH2,
    EGU00_CH3,
    EGU00_CH4,
    EGU00_CH5,
    EGU10_CH0,
    EGU10_CH1,
    EGU10_CH2,
    EGU10_CH3,
    EGU10_CH4,
    EGU10_CH5,
    EGU10_CH6,
    EGU10_CH7,
    EGU10_CH8,
    EGU10_CH9,
    EGU10_CH10,
    EGU10_CH11,
    EGU10_CH12,
    EGU10_CH13,
    EGU10_CH14,
    EGU10_CH15,
    EGU20_CH0,
    EGU20_CH1,
    EGU20_CH2,
    EGU20_CH3,
    EGU20_CH4,
    EGU20_CH5,

    // GPIOTE instances
    GPIOTE20,
    GPIOTE30,

    // GPIOTE channels
    GPIOTE20_CH0,
    GPIOTE20_CH1,
    GPIOTE20_CH2,
    GPIOTE20_CH3,
    GPIOTE20_CH4,
    GPIOTE20_CH5,
    GPIOTE20_CH6,
    GPIOTE20_CH7,
    GPIOTE30_CH0,
    GPIOTE30_CH1,
    GPIOTE30_CH2,
    GPIOTE30_CH3,

    // CRACEN
    #[cfg(all(feature = "_s", not(feature = "embassy-crypto-rng")))]
    CRYPTO_RNG,
    #[cfg(all(feature = "_s", not(feature = "_embassy-crypto-symmetric")))]
    CRYPTO_SYMMETRIC,
    #[cfg(all(feature = "_s", not(feature = "_embassy-crypto-pka")))]
    CRYPTO_PKA,

    #[cfg(feature = "_s")]
    // RRAMC
    RRAMC,

    // NFC
    NFCT,

    // TEMP
    TEMP,

    // WDT
    #[cfg(feature = "_ns")]
    WDT,
    #[cfg(feature = "_s")]
    WDT0,
    #[cfg(feature = "_s")]
    WDT1,

    // VPR
    VPR
}

impl_pin!(P0_00, 0, 0, Domain3);
impl_pin!(P0_01, 0, 1, Domain3);
impl_pin!(P0_02, 0, 2, Domain3);
impl_pin!(P0_03, 0, 3, Domain3);
impl_pin!(P0_04, 0, 4, Domain3);
impl_pin!(P0_05, 0, 5, Domain3);
impl_pin!(P0_06, 0, 6, Domain3);
impl_pin!(P0_07, 0, 7, Domain3);
impl_pin!(P0_08, 0, 8, Domain3);
impl_pin!(P0_09, 0, 9, Domain3);

impl_pin!(P1_00, 1, 0, Domain2);
#[cfg(feature = "nfc-pins-as-gpio")]
impl_pin!(P1_01, 1, 1, Domain2);
#[cfg(feature = "nfc-pins-as-gpio")]
impl_pin!(P1_02, 1, 2, Domain2);
impl_pin!(P1_03, 1, 3, Domain2);
impl_pin!(P1_04, 1, 4, Domain2);
impl_pin!(P1_05, 1, 5, Domain2);
impl_pin!(P1_06, 1, 6, Domain2);
impl_pin!(P1_07, 1, 7, Domain2);
impl_pin!(P1_08, 1, 8, Domain2);
impl_pin!(P1_09, 1, 9, Domain2);
impl_pin!(P1_10, 1, 10, Domain2);
impl_pin!(P1_11, 1, 11, Domain2);
impl_pin!(P1_12, 1, 12, Domain2);
impl_pin!(P1_13, 1, 13, Domain2);
impl_pin!(P1_14, 1, 14, Domain2);
impl_pin!(P1_15, 1, 15, Domain2);
impl_pin!(P1_16, 1, 16, Domain2);
impl_pin!(P1_17, 1, 17, Domain2);
impl_pin!(P1_18, 1, 18, Domain2);
impl_pin!(P1_19, 1, 19, Domain2);
impl_pin!(P1_20, 1, 20, Domain2);
impl_pin!(P1_21, 1, 21, Domain2);
impl_pin!(P1_22, 1, 22, Domain2);
impl_pin!(P1_23, 1, 23, Domain2);
impl_pin!(P1_24, 1, 24, Domain2);
impl_pin!(P1_25, 1, 25, Domain2);
impl_pin!(P1_26, 1, 26, Domain2);
impl_pin!(P1_27, 1, 27, Domain2);
impl_pin!(P1_28, 1, 28, Domain2);
impl_pin!(P1_29, 1, 29, Domain2);
impl_pin!(P1_30, 1, 30, Domain2);
impl_pin!(P1_31, 1, 31, Domain2);

impl_pin!(P2_00, 2, 0);
impl_pin!(P2_01, 2, 1);
impl_pin!(P2_02, 2, 2);
impl_pin!(P2_03, 2, 3);
impl_pin!(P2_04, 2, 4);
impl_pin!(P2_05, 2, 5);
impl_pin!(P2_06, 2, 6);
impl_pin!(P2_07, 2, 7);
impl_pin!(P2_08, 2, 8);
impl_pin!(P2_09, 2, 9);
impl_pin!(P2_10, 2, 10);

impl_pin!(P3_00, 3, 0, Domain2);
impl_pin!(P3_01, 3, 1, Domain2);
impl_pin!(P3_02, 3, 2, Domain2);
impl_pin!(P3_03, 3, 3, Domain2);
impl_pin!(P3_04, 3, 4, Domain2);
impl_pin!(P3_05, 3, 5, Domain2);
impl_pin!(P3_06, 3, 6, Domain2);
impl_pin!(P3_07, 3, 7, Domain2);
impl_pin!(P3_08, 3, 8, Domain2);
impl_pin!(P3_09, 3, 9, Domain2);
impl_pin!(P3_10, 3, 10, Domain2);
impl_pin!(P3_11, 3, 11, Domain2);
impl_pin!(P3_12, 3, 12, Domain2);

impl_gpiote_pin!(P0_00, 0, 0, GPIOTE30);
impl_gpiote_pin!(P0_01, 0, 1, GPIOTE30);
impl_gpiote_pin!(P0_02, 0, 2, GPIOTE30);
impl_gpiote_pin!(P0_03, 0, 3, GPIOTE30);
impl_gpiote_pin!(P0_04, 0, 4, GPIOTE30);
impl_gpiote_pin!(P0_05, 0, 5, GPIOTE30);
impl_gpiote_pin!(P0_06, 0, 6, GPIOTE30);
impl_gpiote_pin!(P0_07, 0, 7, GPIOTE30);
impl_gpiote_pin!(P0_08, 0, 8, GPIOTE30);
impl_gpiote_pin!(P0_09, 0, 9, GPIOTE30);

impl_gpiote_pin!(P1_00, 1, 0, GPIOTE20);
#[cfg(feature = "nfc-pins-as-gpio")]
impl_gpiote_pin!(P1_01, 1, 1, GPIOTE20);
#[cfg(feature = "nfc-pins-as-gpio")]
impl_gpiote_pin!(P1_02, 1, 2, GPIOTE20);
impl_gpiote_pin!(P1_03, 1, 3, GPIOTE20);
impl_gpiote_pin!(P1_04, 1, 4, GPIOTE20);
impl_gpiote_pin!(P1_05, 1, 5, GPIOTE20);
impl_gpiote_pin!(P1_06, 1, 6, GPIOTE20);
impl_gpiote_pin!(P1_07, 1, 7, GPIOTE20);
impl_gpiote_pin!(P1_08, 1, 8, GPIOTE20);
impl_gpiote_pin!(P1_09, 1, 9, GPIOTE20);
impl_gpiote_pin!(P1_10, 1, 10, GPIOTE20);
impl_gpiote_pin!(P1_11, 1, 11, GPIOTE20);
impl_gpiote_pin!(P1_12, 1, 12, GPIOTE20);
impl_gpiote_pin!(P1_13, 1, 13, GPIOTE20);
impl_gpiote_pin!(P1_14, 1, 14, GPIOTE20);
impl_gpiote_pin!(P1_15, 1, 15, GPIOTE20);
impl_gpiote_pin!(P1_16, 1, 16, GPIOTE20);
impl_gpiote_pin!(P1_17, 1, 17, GPIOTE20);
impl_gpiote_pin!(P1_18, 1, 18, GPIOTE20);
impl_gpiote_pin!(P1_19, 1, 19, GPIOTE20);
impl_gpiote_pin!(P1_20, 1, 20, GPIOTE20);
impl_gpiote_pin!(P1_21, 1, 21, GPIOTE20);
impl_gpiote_pin!(P1_22, 1, 22, GPIOTE20);
impl_gpiote_pin!(P1_23, 1, 23, GPIOTE20);
impl_gpiote_pin!(P1_24, 1, 24, GPIOTE20);
impl_gpiote_pin!(P1_25, 1, 25, GPIOTE20);
impl_gpiote_pin!(P1_26, 1, 26, GPIOTE20);
impl_gpiote_pin!(P1_27, 1, 27, GPIOTE20);
impl_gpiote_pin!(P1_28, 1, 28, GPIOTE20);
impl_gpiote_pin!(P1_29, 1, 29, GPIOTE20);
impl_gpiote_pin!(P1_30, 1, 30, GPIOTE20);
impl_gpiote_pin!(P1_31, 1, 31, GPIOTE20);

impl_gpiote_pin!(P3_00, 3, 0, GPIOTE20);
impl_gpiote_pin!(P3_01, 3, 1, GPIOTE20);
impl_gpiote_pin!(P3_02, 3, 2, GPIOTE20);
impl_gpiote_pin!(P3_03, 3, 3, GPIOTE20);
impl_gpiote_pin!(P3_04, 3, 4, GPIOTE20);
impl_gpiote_pin!(P3_05, 3, 5, GPIOTE20);
impl_gpiote_pin!(P3_06, 3, 6, GPIOTE20);
impl_gpiote_pin!(P3_07, 3, 7, GPIOTE20);
impl_gpiote_pin!(P3_08, 3, 8, GPIOTE20);
impl_gpiote_pin!(P3_09, 3, 9, GPIOTE20);
impl_gpiote_pin!(P3_10, 3, 10, GPIOTE20);
impl_gpiote_pin!(P3_11, 3, 11, GPIOTE20);
impl_gpiote_pin!(P3_12, 3, 12, GPIOTE20);

#[cfg(feature = "_ns")]
impl_wdt!(WDT, WDT31, WDT31, 0);
#[cfg(feature = "_s")]
impl_wdt!(WDT0, WDT31, WDT31, 0);
#[cfg(feature = "_s")]
impl_wdt!(WDT1, WDT30, WDT30, 1);
// DPPI00 channels
impl_ppi_channel!(PPI00_CH0, DPPIC00, 0 => configurable);
impl_ppi_channel!(PPI00_CH1, DPPIC00, 1 => configurable);
impl_ppi_channel!(PPI00_CH2, DPPIC00, 2 => configurable);
impl_ppi_channel!(PPI00_CH3, DPPIC00, 3 => configurable);
impl_ppi_channel!(PPI00_CH4, DPPIC00, 4 => configurable);
impl_ppi_channel!(PPI00_CH5, DPPIC00, 5 => configurable);
impl_ppi_channel!(PPI00_CH6, DPPIC00, 6 => configurable);
impl_ppi_channel!(PPI00_CH7, DPPIC00, 7 => configurable);

// DPPI10 channels
impl_ppi_channel!(PPI10_CH0, DPPIC10, 0 => static);

// DPPI20 channels
impl_ppi_channel!(PPI20_CH0, DPPIC20, 0 => configurable);
impl_ppi_channel!(PPI20_CH1, DPPIC20, 1 => configurable);
impl_ppi_channel!(PPI20_CH2, DPPIC20, 2 => configurable);
impl_ppi_channel!(PPI20_CH3, DPPIC20, 3 => configurable);
impl_ppi_channel!(PPI20_CH4, DPPIC20, 4 => configurable);
impl_ppi_channel!(PPI20_CH5, DPPIC20, 5 => configurable);
impl_ppi_channel!(PPI20_CH6, DPPIC20, 6 => configurable);
impl_ppi_channel!(PPI20_CH7, DPPIC20, 7 => configurable);
impl_ppi_channel!(PPI20_CH8, DPPIC20, 8 => configurable);
impl_ppi_channel!(PPI20_CH9, DPPIC20, 9 => configurable);
impl_ppi_channel!(PPI20_CH10, DPPIC20, 10 => configurable);
impl_ppi_channel!(PPI20_CH11, DPPIC20, 11 => configurable);
impl_ppi_channel!(PPI20_CH12, DPPIC20, 12 => configurable);
impl_ppi_channel!(PPI20_CH13, DPPIC20, 13 => configurable);
impl_ppi_channel!(PPI20_CH14, DPPIC20, 14 => configurable);
impl_ppi_channel!(PPI20_CH15, DPPIC20, 15 => configurable);

// DPPI30 channels
impl_ppi_channel!(PPI30_CH0, DPPIC30, 0 => configurable);
impl_ppi_channel!(PPI30_CH1, DPPIC30, 1 => configurable);
impl_ppi_channel!(PPI30_CH2, DPPIC30, 2 => configurable);
impl_ppi_channel!(PPI30_CH3, DPPIC30, 3 => configurable);

// DPPI00 groups
impl_ppi_group!(PPI00_GROUP0, DPPIC00, 0);
impl_ppi_group!(PPI00_GROUP1, DPPIC00, 1);

// DPPI10 groups
impl_ppi_group!(PPI10_GROUP0, DPPIC10, 0);

// DPPI20 groups
impl_ppi_group!(PPI20_GROUP0, DPPIC20, 0);
impl_ppi_group!(PPI20_GROUP1, DPPIC20, 1);
impl_ppi_group!(PPI20_GROUP2, DPPIC20, 2);
impl_ppi_group!(PPI20_GROUP3, DPPIC20, 3);
impl_ppi_group!(PPI20_GROUP4, DPPIC20, 4);
impl_ppi_group!(PPI20_GROUP5, DPPIC20, 5);

// DPPI30 groups
impl_ppi_group!(PPI30_GROUP0, DPPIC30, 0);
impl_ppi_group!(PPI30_GROUP1, DPPIC30, 1);

impl_timer!(TIMER00, TIMER00, TIMER00, 6, crate::util::mcu_frequency());
impl_timer!(TIMER10, TIMER10, TIMER10, 8, 32_000_000);
impl_timer!(TIMER20, TIMER20, TIMER20, 6, 16_000_000);
impl_timer!(TIMER21, TIMER21, TIMER21, 6, 16_000_000);
impl_timer!(TIMER22, TIMER22, TIMER22, 6, 16_000_000);
impl_timer!(TIMER23, TIMER23, TIMER23, 6, 16_000_000);
impl_timer!(TIMER24, TIMER24, TIMER24, 6, 16_000_000);

impl_twim!(SERIAL20, TWIM20, SERIAL20);
impl_twim!(SERIAL21, TWIM21, SERIAL21);
impl_twim!(SERIAL22, TWIM22, SERIAL22);
impl_twim!(SERIAL30, TWIM30, SERIAL30);

impl_twis!(SERIAL20, TWIS20, SERIAL20);
impl_twis!(SERIAL21, TWIS21, SERIAL21);
impl_twis!(SERIAL22, TWIS22, SERIAL22);
impl_twis!(SERIAL30, TWIS30, SERIAL30);

impl_pwm!(PWM20, PWM20, PWM20);
impl_pwm!(PWM21, PWM21, PWM21);
impl_pwm!(PWM22, PWM22, PWM22);

impl_spim!(SERIAL00, SPIM00, SERIAL00, crate::util::mcu_frequency());
impl_spim!(SERIAL20, SPIM20, SERIAL20, 16_000_000);
impl_spim!(SERIAL21, SPIM21, SERIAL21, 16_000_000);
impl_spim!(SERIAL22, SPIM22, SERIAL22, 16_000_000);
impl_spim!(SERIAL30, SPIM30, SERIAL30, 16_000_000);

impl_spis!(SERIAL00, SPIS00, SERIAL00);
impl_spis!(SERIAL20, SPIS20, SERIAL20);
impl_spis!(SERIAL21, SPIS21, SERIAL21);
impl_spis!(SERIAL22, SPIS22, SERIAL22);
impl_spis!(SERIAL30, SPIS30, SERIAL30);

impl_uarte!(SERIAL00, UARTE00, SERIAL00, crate::util::mcu_frequency());
impl_uarte!(SERIAL20, UARTE20, SERIAL20);
impl_uarte!(SERIAL21, UARTE21, SERIAL21);
impl_uarte!(SERIAL22, UARTE22, SERIAL22);
impl_uarte!(SERIAL30, UARTE30, SERIAL30);

// NB: SAADC uses "pin" abstraction, not "AIN"
impl_saadc_input!(P1_00, 1, 0); // AIN0
impl_saadc_input!(P1_31, 1, 31); // AIN1
impl_saadc_input!(P1_30, 1, 30); // AIN2
impl_saadc_input!(P1_29, 1, 29); // AIN3
impl_saadc_input!(P1_06, 1, 6); // AIN4
impl_saadc_input!(P1_05, 1, 5); // AIN5
impl_saadc_input!(P1_04, 1, 4); // AIN6
impl_saadc_input!(P1_03, 1, 3); // AIN7

// Power domains of peripherals that use pins. See `domain`.
impl_domain!(Domain0: SERIAL00);
#[cfg(feature = "_s")]
impl_domain!(Domain0: VPR);
impl_domain!(Domain2: SERIAL20, SERIAL21, SERIAL22, PWM20, PWM21, PWM22);
impl_domain!(Domain3: SERIAL30);

// SERIAL00 (MCU domain) can only use its dedicated pins on P2.
impl_pin_trait!(P2_01, SERIAL00, spim::SckPin);
impl_pin_trait!(P2_06, SERIAL00, spim::SckPin);
impl_pin_trait!(P2_02, SERIAL00, spim::MosiPin);
impl_pin_trait!(P2_08, SERIAL00, spim::MosiPin);
impl_pin_trait!(P2_04, SERIAL00, spim::MisoPin);
impl_pin_trait!(P2_09, SERIAL00, spim::MisoPin);
impl_pin_trait!(P2_01, SERIAL00, spis::SckPin);
impl_pin_trait!(P2_06, SERIAL00, spis::SckPin);
impl_pin_trait!(P2_02, SERIAL00, spis::MisoPin);
impl_pin_trait!(P2_08, SERIAL00, spis::MisoPin);
impl_pin_trait!(P2_04, SERIAL00, spis::MosiPin);
impl_pin_trait!(P2_09, SERIAL00, spis::MosiPin);
impl_pin_trait!(P2_05, SERIAL00, spis::CsPin);
impl_pin_trait!(P2_10, SERIAL00, spis::CsPin);
impl_pin_trait!(P2_00, SERIAL00, uarte::RxPin);
impl_pin_trait!(P2_07, SERIAL00, uarte::RxPin);
impl_pin_trait!(P2_02, SERIAL00, uarte::TxPin);
impl_pin_trait!(P2_08, SERIAL00, uarte::TxPin);
impl_pin_trait!(P2_04, SERIAL00, uarte::CtsPin);
impl_pin_trait!(P2_09, SERIAL00, uarte::CtsPin);
impl_pin_trait!(P2_05, SERIAL00, uarte::RtsPin);
impl_pin_trait!(P2_10, SERIAL00, uarte::RtsPin);

// sQSPI (FLPR) dedicated pins.
cfg_select! {
    feature = "_s" => {
        impl_pin_trait!(P2_01, VPR, sqspi::SckPin);
        impl_pin_trait!(P2_05, VPR, sqspi::CsPin);
        impl_pin_trait!(P2_02, VPR, sqspi::Io0Pin);
        impl_pin_trait!(P2_04, VPR, sqspi::Io1Pin);
        impl_pin_trait!(P2_03, VPR, sqspi::Io2Pin);
        impl_pin_trait!(P2_00, VPR, sqspi::Io3Pin);
    }
    _ => {}
}

#[cfg(feature = "_s")]
impl_vpr!(VPR, VPR00, VPR00);

#[cfg(feature = "_s")]
impl_sqspi!(VPR);

impl_egu_channel!(EGU00_CH0, EGU00, 0, EGU00);
impl_egu_channel!(EGU00_CH1, EGU00, 1, EGU00);
impl_egu_channel!(EGU00_CH2, EGU00, 2, EGU00);
impl_egu_channel!(EGU00_CH3, EGU00, 3, EGU00);
impl_egu_channel!(EGU00_CH4, EGU00, 4, EGU00);
impl_egu_channel!(EGU00_CH5, EGU00, 5, EGU00);
impl_egu_channel!(EGU10_CH0, EGU10, 0, EGU10);
impl_egu_channel!(EGU10_CH1, EGU10, 1, EGU10);
impl_egu_channel!(EGU10_CH2, EGU10, 2, EGU10);
impl_egu_channel!(EGU10_CH3, EGU10, 3, EGU10);
impl_egu_channel!(EGU10_CH4, EGU10, 4, EGU10);
impl_egu_channel!(EGU10_CH5, EGU10, 5, EGU10);
impl_egu_channel!(EGU10_CH6, EGU10, 6, EGU10);
impl_egu_channel!(EGU10_CH7, EGU10, 7, EGU10);
impl_egu_channel!(EGU10_CH8, EGU10, 8, EGU10);
impl_egu_channel!(EGU10_CH9, EGU10, 9, EGU10);
impl_egu_channel!(EGU10_CH10, EGU10, 10, EGU10);
impl_egu_channel!(EGU10_CH11, EGU10, 11, EGU10);
impl_egu_channel!(EGU10_CH12, EGU10, 12, EGU10);
impl_egu_channel!(EGU10_CH13, EGU10, 13, EGU10);
impl_egu_channel!(EGU10_CH14, EGU10, 14, EGU10);
impl_egu_channel!(EGU10_CH15, EGU10, 15, EGU10);
impl_egu_channel!(EGU20_CH0, EGU20, 0, EGU20);
impl_egu_channel!(EGU20_CH1, EGU20, 1, EGU20);
impl_egu_channel!(EGU20_CH2, EGU20, 2, EGU20);
impl_egu_channel!(EGU20_CH3, EGU20, 3, EGU20);
impl_egu_channel!(EGU20_CH4, EGU20, 4, EGU20);
impl_egu_channel!(EGU20_CH5, EGU20, 5, EGU20);

embassy_hal_internal::interrupt_mod!(
    SWI00,
    SWI01,
    SWI02,
    SWI03,
    SPU00,
    MPC00,
    AAR00_CCM00,
    ECB00,
    CRACEN,
    SERIAL00,
    RRAMC,
    VPR00,
    CTRLAP,
    TIMER00,
    EGU00,
    USBHS,
    SPU10,
    TIMER10,
    EGU10,
    RADIO_0,
    RADIO_1,
    SPU20,
    SERIAL20,
    SERIAL21,
    SERIAL22,
    EGU20,
    TIMER20,
    TIMER21,
    TIMER22,
    TIMER23,
    TIMER24,
    PDM20,
    PDM21,
    PWM20,
    PWM21,
    PWM22,
    SAADC,
    NFCT,
    TEMP,
    GPIOTE20_0,
    GPIOTE20_1,
    TAMPC,
    QDEC20,
    QDEC21,
    GRTC_0,
    GRTC_1,
    GRTC_2,
    GRTC_3,
    SPU30,
    SERIAL30,
    COMP_LPCOMP,
    WDT30,
    WDT31,
    GPIOTE30_0,
    GPIOTE30_1,
    CLOCK_POWER,
    VREGUSB,
);

// PPI bridge (PPIB) channels
use crate::ppib::impl_ppib_channel;

impl_ppib_channel!(PPIB00_CH0, PPIB00, 0, PPIB10_CH0);
impl_ppib_channel!(PPIB00_CH1, PPIB00, 1, PPIB10_CH1);
impl_ppib_channel!(PPIB00_CH2, PPIB00, 2, PPIB10_CH2);
impl_ppib_channel!(PPIB00_CH3, PPIB00, 3, PPIB10_CH3);
impl_ppib_channel!(PPIB00_CH4, PPIB00, 4, PPIB10_CH4);
impl_ppib_channel!(PPIB00_CH5, PPIB00, 5, PPIB10_CH5);
impl_ppib_channel!(PPIB00_CH6, PPIB00, 6, PPIB10_CH6);
impl_ppib_channel!(PPIB00_CH7, PPIB00, 7, PPIB10_CH7);

impl_ppib_channel!(PPIB01_CH0, PPIB01, 0, PPIB20_CH0);
impl_ppib_channel!(PPIB01_CH1, PPIB01, 1, PPIB20_CH1);
impl_ppib_channel!(PPIB01_CH2, PPIB01, 2, PPIB20_CH2);
impl_ppib_channel!(PPIB01_CH3, PPIB01, 3, PPIB20_CH3);
impl_ppib_channel!(PPIB01_CH4, PPIB01, 4, PPIB20_CH4);
impl_ppib_channel!(PPIB01_CH5, PPIB01, 5, PPIB20_CH5);
impl_ppib_channel!(PPIB01_CH6, PPIB01, 6, PPIB20_CH6);
impl_ppib_channel!(PPIB01_CH7, PPIB01, 7, PPIB20_CH7);

impl_ppib_channel!(PPIB10_CH0, PPIB10, 0, PPIB00_CH0);
impl_ppib_channel!(PPIB10_CH1, PPIB10, 1, PPIB00_CH1);
impl_ppib_channel!(PPIB10_CH2, PPIB10, 2, PPIB00_CH2);
impl_ppib_channel!(PPIB10_CH3, PPIB10, 3, PPIB00_CH3);
impl_ppib_channel!(PPIB10_CH4, PPIB10, 4, PPIB00_CH4);
impl_ppib_channel!(PPIB10_CH5, PPIB10, 5, PPIB00_CH5);
impl_ppib_channel!(PPIB10_CH6, PPIB10, 6, PPIB00_CH6);
impl_ppib_channel!(PPIB10_CH7, PPIB10, 7, PPIB00_CH7);

impl_ppib_channel!(PPIB11_CH0, PPIB11, 0, PPIB21_CH0);
impl_ppib_channel!(PPIB11_CH1, PPIB11, 1, PPIB21_CH1);
impl_ppib_channel!(PPIB11_CH2, PPIB11, 2, PPIB21_CH2);
impl_ppib_channel!(PPIB11_CH3, PPIB11, 3, PPIB21_CH3);
impl_ppib_channel!(PPIB11_CH4, PPIB11, 4, PPIB21_CH4);
impl_ppib_channel!(PPIB11_CH5, PPIB11, 5, PPIB21_CH5);
impl_ppib_channel!(PPIB11_CH6, PPIB11, 6, PPIB21_CH6);
impl_ppib_channel!(PPIB11_CH7, PPIB11, 7, PPIB21_CH7);
impl_ppib_channel!(PPIB11_CH8, PPIB11, 8, PPIB21_CH8);
impl_ppib_channel!(PPIB11_CH9, PPIB11, 9, PPIB21_CH9);
impl_ppib_channel!(PPIB11_CH10, PPIB11, 10, PPIB21_CH10);
impl_ppib_channel!(PPIB11_CH11, PPIB11, 11, PPIB21_CH11);
impl_ppib_channel!(PPIB11_CH12, PPIB11, 12, PPIB21_CH12);
impl_ppib_channel!(PPIB11_CH13, PPIB11, 13, PPIB21_CH13);
impl_ppib_channel!(PPIB11_CH14, PPIB11, 14, PPIB21_CH14);
impl_ppib_channel!(PPIB11_CH15, PPIB11, 15, PPIB21_CH15);

impl_ppib_channel!(PPIB20_CH0, PPIB20, 0, PPIB01_CH0);
impl_ppib_channel!(PPIB20_CH1, PPIB20, 1, PPIB01_CH1);
impl_ppib_channel!(PPIB20_CH2, PPIB20, 2, PPIB01_CH2);
impl_ppib_channel!(PPIB20_CH3, PPIB20, 3, PPIB01_CH3);
impl_ppib_channel!(PPIB20_CH4, PPIB20, 4, PPIB01_CH4);
impl_ppib_channel!(PPIB20_CH5, PPIB20, 5, PPIB01_CH5);
impl_ppib_channel!(PPIB20_CH6, PPIB20, 6, PPIB01_CH6);
impl_ppib_channel!(PPIB20_CH7, PPIB20, 7, PPIB01_CH7);

impl_ppib_channel!(PPIB21_CH0, PPIB21, 0, PPIB11_CH0);
impl_ppib_channel!(PPIB21_CH1, PPIB21, 1, PPIB11_CH1);
impl_ppib_channel!(PPIB21_CH2, PPIB21, 2, PPIB11_CH2);
impl_ppib_channel!(PPIB21_CH3, PPIB21, 3, PPIB11_CH3);
impl_ppib_channel!(PPIB21_CH4, PPIB21, 4, PPIB11_CH4);
impl_ppib_channel!(PPIB21_CH5, PPIB21, 5, PPIB11_CH5);
impl_ppib_channel!(PPIB21_CH6, PPIB21, 6, PPIB11_CH6);
impl_ppib_channel!(PPIB21_CH7, PPIB21, 7, PPIB11_CH7);
impl_ppib_channel!(PPIB21_CH8, PPIB21, 8, PPIB11_CH8);
impl_ppib_channel!(PPIB21_CH9, PPIB21, 9, PPIB11_CH9);
impl_ppib_channel!(PPIB21_CH10, PPIB21, 10, PPIB11_CH10);
impl_ppib_channel!(PPIB21_CH11, PPIB21, 11, PPIB11_CH11);
impl_ppib_channel!(PPIB21_CH12, PPIB21, 12, PPIB11_CH12);
impl_ppib_channel!(PPIB21_CH13, PPIB21, 13, PPIB11_CH13);
impl_ppib_channel!(PPIB21_CH14, PPIB21, 14, PPIB11_CH14);
impl_ppib_channel!(PPIB21_CH15, PPIB21, 15, PPIB11_CH15);

impl_ppib_channel!(PPIB22_CH0, PPIB22, 0, PPIB30_CH0);
impl_ppib_channel!(PPIB22_CH1, PPIB22, 1, PPIB30_CH1);
impl_ppib_channel!(PPIB22_CH2, PPIB22, 2, PPIB30_CH2);
impl_ppib_channel!(PPIB22_CH3, PPIB22, 3, PPIB30_CH3);

impl_ppib_channel!(PPIB30_CH0, PPIB30, 0, PPIB22_CH0);
impl_ppib_channel!(PPIB30_CH1, PPIB30, 1, PPIB22_CH1);
impl_ppib_channel!(PPIB30_CH2, PPIB30, 2, PPIB22_CH2);
impl_ppib_channel!(PPIB30_CH3, PPIB30, 3, PPIB22_CH3);
