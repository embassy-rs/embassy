/// Peripheral Access Crate
#[allow(unused_imports)]
#[rustfmt::skip]
pub mod pac {
    pub use nrf_pac::*;

    #[cfg(feature = "_ns")]
    #[doc(no_inline)]
    pub use nrf_pac::{
        CLOCK_NS as CLOCK,
        DPPIC_NS as DPPIC,
        EGU0_NS as EGU0,
        EGU1_NS as EGU1,
        EGU2_NS as EGU2,
        EGU3_NS as EGU3,
        EGU4_NS as EGU4,
        EGU5_NS as EGU5,
        FPU_NS as FPU,
        GPIOTE1_NS as GPIOTE1,
        I2S_NS as I2S,
        IPC_NS as IPC,
        KMU_NS as KMU,
        NVMC_NS as NVMC,
        P0_NS as P0,
        PDM_NS as PDM,
        POWER_NS as POWER,
        PWM0_NS as PWM0,
        PWM1_NS as PWM1,
        PWM2_NS as PWM2,
        PWM3_NS as PWM3,
        REGULATORS_NS as REGULATORS,
        RTC0_NS as RTC0,
        RTC1_NS as RTC1,
        SAADC_NS as SAADC,
        SPIM0_NS as SPIM0,
        SPIM1_NS as SPIM1,
        SPIM2_NS as SPIM2,
        SPIM3_NS as SPIM3,
        SPIS0_NS as SPIS0,
        SPIS1_NS as SPIS1,
        SPIS2_NS as SPIS2,
        SPIS3_NS as SPIS3,
        TIMER0_NS as TIMER0,
        TIMER1_NS as TIMER1,
        TIMER2_NS as TIMER2,
        TWIM0_NS as TWIM0,
        TWIM1_NS as TWIM1,
        TWIM2_NS as TWIM2,
        TWIM3_NS as TWIM3,
        TWIS0_NS as TWIS0,
        TWIS1_NS as TWIS1,
        TWIS2_NS as TWIS2,
        TWIS3_NS as TWIS3,
        UARTE0_NS as UARTE0,
        UARTE1_NS as UARTE1,
        UARTE2_NS as UARTE2,
        UARTE3_NS as UARTE3,
        VMC_NS as VMC,
        WDT_NS as WDT,
    };

    #[cfg(feature = "_s")]
    #[doc(no_inline)]
    pub use nrf_pac::{
        CC_AES_S as CC_AES,
        CC_CHACHA_S as CC_CHACHA,
        CC_CTL_S as CC_CTL,
        CC_DIN_S as CC_DIN,
        CC_DOUT_S as CC_DOUT,
        CC_HASH_S as CC_HASH,
        CC_HOST_RGF_S as CC_HOST_RGF,
        CC_MISC_S as CC_MISC,
        CC_PKA_S as CC_PKA,
        CC_RNG_S as CC_RNG,
        CLOCK_S as CLOCK,
        CRYPTOCELL_S as CRYPTOCELL,
        CTRL_AP_PERI_S as CTRL_AP_PERI,
        DPPIC_S as DPPIC,
        EGU0_S as EGU0,
        EGU1_S as EGU1,
        EGU2_S as EGU2,
        EGU3_S as EGU3,
        EGU4_S as EGU4,
        EGU5_S as EGU5,
        FICR_S as FICR,
        FPU_NS as FPU,
        GPIOTE0_S as GPIOTE0,
        I2S_S as I2S,
        IPC_S as IPC,
        KMU_S as KMU,
        NVMC_S as NVMC,
        P0_S as P0,
        PDM_S as PDM,
        POWER_S as POWER,
        PWM0_S as PWM0,
        PWM1_S as PWM1,
        PWM2_S as PWM2,
        PWM3_S as PWM3,
        REGULATORS_S as REGULATORS,
        RTC0_S as RTC0,
        RTC1_S as RTC1,
        SAADC_S as SAADC,
        SPIM0_S as SPIM0,
        SPIM1_S as SPIM1,
        SPIM2_S as SPIM2,
        SPIM3_S as SPIM3,
        SPIS0_S as SPIS0,
        SPIS1_S as SPIS1,
        SPIS2_S as SPIS2,
        SPIS3_S as SPIS3,
        SPU_S as SPU,
        TAD_S as TAD,
        TIMER0_S as TIMER0,
        TIMER1_S as TIMER1,
        TIMER2_S as TIMER2,
        TWIM0_S as TWIM0,
        TWIM1_S as TWIM1,
        TWIM2_S as TWIM2,
        TWIM3_S as TWIM3,
        TWIS0_S as TWIS0,
        TWIS1_S as TWIS1,
        TWIS2_S as TWIS2,
        TWIS3_S as TWIS3,
        UARTE0_S as UARTE0,
        UARTE1_S as UARTE1,
        UARTE2_S as UARTE2,
        UARTE3_S as UARTE3,
        UICR_S as UICR,
        VMC_S as VMC,
        WDT_S as WDT,
    };
}

pub const FORCE_COPY_BUFFER_SIZE: usize = 1024;

pub const FLASH_SIZE: usize = 1024 * 1024;

embassy_hal_internal::peripherals! {
    // RTC
    RTC0,
    #[cfg(not(feature = "time-driver-rtc1"))]
    RTC1,

    // WDT
    WDT,

    // NVMC
    NVMC,

    // UARTE, TWI & SPI
    SERIAL0,
    SERIAL1,
    SERIAL2,
    SERIAL3,

    // SAADC
    SAADC,

    // PWM
    PWM0,
    PWM1,
    PWM2,
    PWM3,

    // TIMER
    TIMER0,
    TIMER1,
    TIMER2,

    // GPIOTE
    GPIOTE_CH0,
    GPIOTE_CH1,
    GPIOTE_CH2,
    GPIOTE_CH3,
    GPIOTE_CH4,
    GPIOTE_CH5,
    GPIOTE_CH6,
    GPIOTE_CH7,

    // PPI
    PPI_CH0,
    PPI_CH1,
    PPI_CH2,
    PPI_CH3,
    PPI_CH4,
    PPI_CH5,
    PPI_CH6,
    PPI_CH7,
    PPI_CH8,
    PPI_CH9,
    PPI_CH10,
    PPI_CH11,
    PPI_CH12,
    PPI_CH13,
    PPI_CH14,
    PPI_CH15,

    PPI_GROUP0,
    PPI_GROUP1,
    PPI_GROUP2,
    PPI_GROUP3,
    PPI_GROUP4,
    PPI_GROUP5,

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
    P0_10,
    P0_11,
    P0_12,
    P0_13,
    P0_14,
    P0_15,
    P0_16,
    P0_17,
    P0_18,
    P0_19,
    P0_20,
    P0_21,
    P0_22,
    P0_23,
    P0_24,
    P0_25,
    P0_26,
    P0_27,
    P0_28,
    P0_29,
    P0_30,
    P0_31,

    // PDM
    PDM,

    // I2S
    I2S,

    // EGU
    EGU0_CH0,
    EGU0_CH1,
    EGU0_CH2,
    EGU0_CH3,
    EGU0_CH4,
    EGU0_CH5,
    EGU0_CH6,
    EGU0_CH7,
    EGU0_CH8,
    EGU0_CH9,
    EGU0_CH10,
    EGU0_CH11,
    EGU0_CH12,
    EGU0_CH13,
    EGU0_CH14,
    EGU0_CH15,
    EGU1_CH0,
    EGU1_CH1,
    EGU1_CH2,
    EGU1_CH3,
    EGU1_CH4,
    EGU1_CH5,
    EGU1_CH6,
    EGU1_CH7,
    EGU1_CH8,
    EGU1_CH9,
    EGU1_CH10,
    EGU1_CH11,
    EGU1_CH12,
    EGU1_CH13,
    EGU1_CH14,
    EGU1_CH15,
    EGU2_CH0,
    EGU2_CH1,
    EGU2_CH2,
    EGU2_CH3,
    EGU2_CH4,
    EGU2_CH5,
    EGU2_CH6,
    EGU2_CH7,
    EGU2_CH8,
    EGU2_CH9,
    EGU2_CH10,
    EGU2_CH11,
    EGU2_CH12,
    EGU2_CH13,
    EGU2_CH14,
    EGU2_CH15,
    EGU3_CH0,
    EGU3_CH1,
    EGU3_CH2,
    EGU3_CH3,
    EGU3_CH4,
    EGU3_CH5,
    EGU3_CH6,
    EGU3_CH7,
    EGU3_CH8,
    EGU3_CH9,
    EGU3_CH10,
    EGU3_CH11,
    EGU3_CH12,
    EGU3_CH13,
    EGU3_CH14,
    EGU3_CH15,
    EGU4_CH0,
    EGU4_CH1,
    EGU4_CH2,
    EGU4_CH3,
    EGU4_CH4,
    EGU4_CH5,
    EGU4_CH6,
    EGU4_CH7,
    EGU4_CH8,
    EGU4_CH9,
    EGU4_CH10,
    EGU4_CH11,
    EGU4_CH12,
    EGU4_CH13,
    EGU4_CH14,
    EGU4_CH15,
    EGU5_CH0,
    EGU5_CH1,
    EGU5_CH2,
    EGU5_CH3,
    EGU5_CH4,
    EGU5_CH5,
    EGU5_CH6,
    EGU5_CH7,
    EGU5_CH8,
    EGU5_CH9,
    EGU5_CH10,
    EGU5_CH11,
    EGU5_CH12,
    EGU5_CH13,
    EGU5_CH14,
    EGU5_CH15,

    // CryptoCell
    #[cfg(all(feature = "_s", not(feature = "embassy-crypto-rng")))]
    CRYPTO_RNG,
    #[cfg(all(feature = "_s", not(feature = "_embassy-crypto-symmetric")))]
    CRYPTO_SYMMETRIC,
    #[cfg(all(feature = "_s", not(feature = "_embassy-crypto-pka")))]
    CRYPTO_PKA,
}

impl_uarte!(SERIAL0, UARTE0, SERIAL0);
impl_uarte!(SERIAL1, UARTE1, SERIAL1);
impl_uarte!(SERIAL2, UARTE2, SERIAL2);
impl_uarte!(SERIAL3, UARTE3, SERIAL3);

impl_spim!(SERIAL0, SPIM0, SERIAL0);
impl_spim!(SERIAL1, SPIM1, SERIAL1);
impl_spim!(SERIAL2, SPIM2, SERIAL2);
impl_spim!(SERIAL3, SPIM3, SERIAL3);

impl_spis!(SERIAL0, SPIS0, SERIAL0);
impl_spis!(SERIAL1, SPIS1, SERIAL1);
impl_spis!(SERIAL2, SPIS2, SERIAL2);
impl_spis!(SERIAL3, SPIS3, SERIAL3);

impl_twim!(SERIAL0, TWIM0, SERIAL0);
impl_twim!(SERIAL1, TWIM1, SERIAL1);
impl_twim!(SERIAL2, TWIM2, SERIAL2);
impl_twim!(SERIAL3, TWIM3, SERIAL3);

impl_twis!(SERIAL0, TWIS0, SERIAL0);
impl_twis!(SERIAL1, TWIS1, SERIAL1);
impl_twis!(SERIAL2, TWIS2, SERIAL2);
impl_twis!(SERIAL3, TWIS3, SERIAL3);

impl_pwm!(PWM0, PWM0, PWM0);
impl_pwm!(PWM1, PWM1, PWM1);
impl_pwm!(PWM2, PWM2, PWM2);
impl_pwm!(PWM3, PWM3, PWM3);

impl_pdm!(PDM, PDM, PDM);

impl_i2s!(I2S, I2S, I2S);

impl_timer!(TIMER0, TIMER0, TIMER0);
impl_timer!(TIMER1, TIMER1, TIMER1);
impl_timer!(TIMER2, TIMER2, TIMER2);

impl_rtc!(RTC0, RTC0, RTC0);
#[cfg(not(feature = "time-driver-rtc1"))]
impl_rtc!(RTC1, RTC1, RTC1);

impl_pin!(P0_00, 0, 0);
impl_pin!(P0_01, 0, 1);
impl_pin!(P0_02, 0, 2);
impl_pin!(P0_03, 0, 3);
impl_pin!(P0_04, 0, 4);
impl_pin!(P0_05, 0, 5);
impl_pin!(P0_06, 0, 6);
impl_pin!(P0_07, 0, 7);
impl_pin!(P0_08, 0, 8);
impl_pin!(P0_09, 0, 9);
impl_pin!(P0_10, 0, 10);
impl_pin!(P0_11, 0, 11);
impl_pin!(P0_12, 0, 12);
impl_pin!(P0_13, 0, 13);
impl_pin!(P0_14, 0, 14);
impl_pin!(P0_15, 0, 15);
impl_pin!(P0_16, 0, 16);
impl_pin!(P0_17, 0, 17);
impl_pin!(P0_18, 0, 18);
impl_pin!(P0_19, 0, 19);
impl_pin!(P0_20, 0, 20);
impl_pin!(P0_21, 0, 21);
impl_pin!(P0_22, 0, 22);
impl_pin!(P0_23, 0, 23);
impl_pin!(P0_24, 0, 24);
impl_pin!(P0_25, 0, 25);
impl_pin!(P0_26, 0, 26);
impl_pin!(P0_27, 0, 27);
impl_pin!(P0_28, 0, 28);
impl_pin!(P0_29, 0, 29);
impl_pin!(P0_30, 0, 30);
impl_pin!(P0_31, 0, 31);

impl_ppi_channel!(PPI_CH0, DPPIC, 0 => configurable);
impl_ppi_channel!(PPI_CH1, DPPIC, 1 => configurable);
impl_ppi_channel!(PPI_CH2, DPPIC, 2 => configurable);
impl_ppi_channel!(PPI_CH3, DPPIC, 3 => configurable);
impl_ppi_channel!(PPI_CH4, DPPIC, 4 => configurable);
impl_ppi_channel!(PPI_CH5, DPPIC, 5 => configurable);
impl_ppi_channel!(PPI_CH6, DPPIC, 6 => configurable);
impl_ppi_channel!(PPI_CH7, DPPIC, 7 => configurable);
impl_ppi_channel!(PPI_CH8, DPPIC, 8 => configurable);
impl_ppi_channel!(PPI_CH9, DPPIC, 9 => configurable);
impl_ppi_channel!(PPI_CH10, DPPIC, 10 => configurable);
impl_ppi_channel!(PPI_CH11, DPPIC, 11 => configurable);
impl_ppi_channel!(PPI_CH12, DPPIC, 12 => configurable);
impl_ppi_channel!(PPI_CH13, DPPIC, 13 => configurable);
impl_ppi_channel!(PPI_CH14, DPPIC, 14 => configurable);
impl_ppi_channel!(PPI_CH15, DPPIC, 15 => configurable);

impl_ppi_group!(PPI_GROUP0, DPPIC, 0);
impl_ppi_group!(PPI_GROUP1, DPPIC, 1);
impl_ppi_group!(PPI_GROUP2, DPPIC, 2);
impl_ppi_group!(PPI_GROUP3, DPPIC, 3);
impl_ppi_group!(PPI_GROUP4, DPPIC, 4);
impl_ppi_group!(PPI_GROUP5, DPPIC, 5);

impl_saadc_input!(P0_13, AnalogInput0);
impl_saadc_input!(P0_14, AnalogInput1);
impl_saadc_input!(P0_15, AnalogInput2);
impl_saadc_input!(P0_16, AnalogInput3);
impl_saadc_input!(P0_17, AnalogInput4);
impl_saadc_input!(P0_18, AnalogInput5);
impl_saadc_input!(P0_19, AnalogInput6);
impl_saadc_input!(P0_20, AnalogInput7);

impl_egu_channel!(EGU0_CH0, EGU0, 0, EGU0);
impl_egu_channel!(EGU0_CH1, EGU0, 1, EGU0);
impl_egu_channel!(EGU0_CH2, EGU0, 2, EGU0);
impl_egu_channel!(EGU0_CH3, EGU0, 3, EGU0);
impl_egu_channel!(EGU0_CH4, EGU0, 4, EGU0);
impl_egu_channel!(EGU0_CH5, EGU0, 5, EGU0);
impl_egu_channel!(EGU0_CH6, EGU0, 6, EGU0);
impl_egu_channel!(EGU0_CH7, EGU0, 7, EGU0);
impl_egu_channel!(EGU0_CH8, EGU0, 8, EGU0);
impl_egu_channel!(EGU0_CH9, EGU0, 9, EGU0);
impl_egu_channel!(EGU0_CH10, EGU0, 10, EGU0);
impl_egu_channel!(EGU0_CH11, EGU0, 11, EGU0);
impl_egu_channel!(EGU0_CH12, EGU0, 12, EGU0);
impl_egu_channel!(EGU0_CH13, EGU0, 13, EGU0);
impl_egu_channel!(EGU0_CH14, EGU0, 14, EGU0);
impl_egu_channel!(EGU0_CH15, EGU0, 15, EGU0);
impl_egu_channel!(EGU1_CH0, EGU1, 0, EGU1);
impl_egu_channel!(EGU1_CH1, EGU1, 1, EGU1);
impl_egu_channel!(EGU1_CH2, EGU1, 2, EGU1);
impl_egu_channel!(EGU1_CH3, EGU1, 3, EGU1);
impl_egu_channel!(EGU1_CH4, EGU1, 4, EGU1);
impl_egu_channel!(EGU1_CH5, EGU1, 5, EGU1);
impl_egu_channel!(EGU1_CH6, EGU1, 6, EGU1);
impl_egu_channel!(EGU1_CH7, EGU1, 7, EGU1);
impl_egu_channel!(EGU1_CH8, EGU1, 8, EGU1);
impl_egu_channel!(EGU1_CH9, EGU1, 9, EGU1);
impl_egu_channel!(EGU1_CH10, EGU1, 10, EGU1);
impl_egu_channel!(EGU1_CH11, EGU1, 11, EGU1);
impl_egu_channel!(EGU1_CH12, EGU1, 12, EGU1);
impl_egu_channel!(EGU1_CH13, EGU1, 13, EGU1);
impl_egu_channel!(EGU1_CH14, EGU1, 14, EGU1);
impl_egu_channel!(EGU1_CH15, EGU1, 15, EGU1);
impl_egu_channel!(EGU2_CH0, EGU2, 0, EGU2);
impl_egu_channel!(EGU2_CH1, EGU2, 1, EGU2);
impl_egu_channel!(EGU2_CH2, EGU2, 2, EGU2);
impl_egu_channel!(EGU2_CH3, EGU2, 3, EGU2);
impl_egu_channel!(EGU2_CH4, EGU2, 4, EGU2);
impl_egu_channel!(EGU2_CH5, EGU2, 5, EGU2);
impl_egu_channel!(EGU2_CH6, EGU2, 6, EGU2);
impl_egu_channel!(EGU2_CH7, EGU2, 7, EGU2);
impl_egu_channel!(EGU2_CH8, EGU2, 8, EGU2);
impl_egu_channel!(EGU2_CH9, EGU2, 9, EGU2);
impl_egu_channel!(EGU2_CH10, EGU2, 10, EGU2);
impl_egu_channel!(EGU2_CH11, EGU2, 11, EGU2);
impl_egu_channel!(EGU2_CH12, EGU2, 12, EGU2);
impl_egu_channel!(EGU2_CH13, EGU2, 13, EGU2);
impl_egu_channel!(EGU2_CH14, EGU2, 14, EGU2);
impl_egu_channel!(EGU2_CH15, EGU2, 15, EGU2);
impl_egu_channel!(EGU3_CH0, EGU3, 0, EGU3);
impl_egu_channel!(EGU3_CH1, EGU3, 1, EGU3);
impl_egu_channel!(EGU3_CH2, EGU3, 2, EGU3);
impl_egu_channel!(EGU3_CH3, EGU3, 3, EGU3);
impl_egu_channel!(EGU3_CH4, EGU3, 4, EGU3);
impl_egu_channel!(EGU3_CH5, EGU3, 5, EGU3);
impl_egu_channel!(EGU3_CH6, EGU3, 6, EGU3);
impl_egu_channel!(EGU3_CH7, EGU3, 7, EGU3);
impl_egu_channel!(EGU3_CH8, EGU3, 8, EGU3);
impl_egu_channel!(EGU3_CH9, EGU3, 9, EGU3);
impl_egu_channel!(EGU3_CH10, EGU3, 10, EGU3);
impl_egu_channel!(EGU3_CH11, EGU3, 11, EGU3);
impl_egu_channel!(EGU3_CH12, EGU3, 12, EGU3);
impl_egu_channel!(EGU3_CH13, EGU3, 13, EGU3);
impl_egu_channel!(EGU3_CH14, EGU3, 14, EGU3);
impl_egu_channel!(EGU3_CH15, EGU3, 15, EGU3);
impl_egu_channel!(EGU4_CH0, EGU4, 0, EGU4);
impl_egu_channel!(EGU4_CH1, EGU4, 1, EGU4);
impl_egu_channel!(EGU4_CH2, EGU4, 2, EGU4);
impl_egu_channel!(EGU4_CH3, EGU4, 3, EGU4);
impl_egu_channel!(EGU4_CH4, EGU4, 4, EGU4);
impl_egu_channel!(EGU4_CH5, EGU4, 5, EGU4);
impl_egu_channel!(EGU4_CH6, EGU4, 6, EGU4);
impl_egu_channel!(EGU4_CH7, EGU4, 7, EGU4);
impl_egu_channel!(EGU4_CH8, EGU4, 8, EGU4);
impl_egu_channel!(EGU4_CH9, EGU4, 9, EGU4);
impl_egu_channel!(EGU4_CH10, EGU4, 10, EGU4);
impl_egu_channel!(EGU4_CH11, EGU4, 11, EGU4);
impl_egu_channel!(EGU4_CH12, EGU4, 12, EGU4);
impl_egu_channel!(EGU4_CH13, EGU4, 13, EGU4);
impl_egu_channel!(EGU4_CH14, EGU4, 14, EGU4);
impl_egu_channel!(EGU4_CH15, EGU4, 15, EGU4);
impl_egu_channel!(EGU5_CH0, EGU5, 0, EGU5);
impl_egu_channel!(EGU5_CH1, EGU5, 1, EGU5);
impl_egu_channel!(EGU5_CH2, EGU5, 2, EGU5);
impl_egu_channel!(EGU5_CH3, EGU5, 3, EGU5);
impl_egu_channel!(EGU5_CH4, EGU5, 4, EGU5);
impl_egu_channel!(EGU5_CH5, EGU5, 5, EGU5);
impl_egu_channel!(EGU5_CH6, EGU5, 6, EGU5);
impl_egu_channel!(EGU5_CH7, EGU5, 7, EGU5);
impl_egu_channel!(EGU5_CH8, EGU5, 8, EGU5);
impl_egu_channel!(EGU5_CH9, EGU5, 9, EGU5);
impl_egu_channel!(EGU5_CH10, EGU5, 10, EGU5);
impl_egu_channel!(EGU5_CH11, EGU5, 11, EGU5);
impl_egu_channel!(EGU5_CH12, EGU5, 12, EGU5);
impl_egu_channel!(EGU5_CH13, EGU5, 13, EGU5);
impl_egu_channel!(EGU5_CH14, EGU5, 14, EGU5);
impl_egu_channel!(EGU5_CH15, EGU5, 15, EGU5);

impl_wdt!(WDT, WDT, WDT, 0);

embassy_hal_internal::interrupt_mod!(
    SPU,
    CLOCK_POWER,
    SERIAL0,
    SERIAL1,
    SERIAL2,
    SERIAL3,
    GPIOTE0,
    SAADC,
    TIMER0,
    TIMER1,
    TIMER2,
    RTC0,
    RTC1,
    WDT,
    EGU0,
    EGU1,
    EGU2,
    EGU3,
    EGU4,
    EGU5,
    PWM0,
    PWM1,
    PWM2,
    PWM3,
    PDM,
    I2S,
    IPC,
    FPU,
    GPIOTE1,
    KMU,
    CRYPTOCELL,
);
