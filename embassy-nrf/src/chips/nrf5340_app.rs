/// Peripheral Access Crate
#[allow(unused_imports)]
#[rustfmt::skip]
pub mod pac {
    pub use nrf_pac::*;

    #[cfg(feature = "_ns")]
    #[doc(no_inline)]
    pub use nrf_pac::{
        CLOCK_NS as CLOCK,
        COMP_NS as COMP,
        CTRLAP_NS as CTRLAP,
        DCNF_NS as DCNF,
        DPPIC_NS as DPPIC,
        EGU0_NS as EGU0,
        EGU1_NS as EGU1,
        EGU2_NS as EGU2,
        EGU3_NS as EGU3,
        EGU4_NS as EGU4,
        EGU5_NS as EGU5,
        FPU_NS as FPU,
        GPIOTE1_NS as GPIOTE1,
        I2S0_NS as I2S0,
        IPC_NS as IPC,
        KMU_NS as KMU,
        LPCOMP_NS as LPCOMP,
        MUTEX_NS as MUTEX,
        NFCT_NS as NFCT,
        NVMC_NS as NVMC,
        OSCILLATORS_NS as OSCILLATORS,
        P0_NS as P0,
        P1_NS as P1,
        PDM0_NS as PDM0,
        POWER_NS as POWER,
        PWM0_NS as PWM0,
        PWM1_NS as PWM1,
        PWM2_NS as PWM2,
        PWM3_NS as PWM3,
        QDEC0_NS as QDEC0,
        QDEC1_NS as QDEC1,
        QSPI_NS as QSPI,
        REGULATORS_NS as REGULATORS,
        RESET_NS as RESET,
        RTC0_NS as RTC0,
        RTC1_NS as RTC1,
        SAADC_NS as SAADC,
        SPIM0_NS as SPIM0,
        SPIM1_NS as SPIM1,
        SPIM2_NS as SPIM2,
        SPIM3_NS as SPIM3,
        SPIM4_NS as SPIM4,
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
        USBD_NS as USBD,
        USBREGULATOR_NS as USBREGULATOR,
        VMC_NS as VMC,
        WDT0_NS as WDT0,
        WDT1_NS as WDT1,
    };

    #[cfg(feature = "_s")]
    #[doc(no_inline)]
    pub use nrf_pac::{
        CACHEDATA_S as CACHEDATA,
        CACHEINFO_S as CACHEINFO,
        CACHE_S as CACHE,
        CC_AES_S as CC_AES,
        CC_CHACHA_S as CC_CHACHA,
        CC_CTL_S as CC_CTL,
        CC_DIN_S as CC_DIN,
        CC_DOUT_S as CC_DOUT,
        CC_GHASH_S as CC_GHASH,
        CC_HASH_S as CC_HASH,
        CC_HOST_RGF_S as CC_HOST_RGF,
        CC_MISC_S as CC_MISC,
        CC_PKA_S as CC_PKA,
        CC_RNG_S as CC_RNG,
        CLOCK_S as CLOCK,
        COMP_S as COMP,
        CRYPTOCELL_S as CRYPTOCELL,
        CTI_S as CTI,
        CTRLAP_S as CTRLAP,
        DCNF_S as DCNF,
        DPPIC_S as DPPIC,
        EGU0_S as EGU0,
        EGU1_S as EGU1,
        EGU2_S as EGU2,
        EGU3_S as EGU3,
        EGU4_S as EGU4,
        EGU5_S as EGU5,
        FICR_S as FICR,
        FPU_S as FPU,
        GPIOTE0_S as GPIOTE0,
        I2S0_S as I2S0,
        IPC_S as IPC,
        KMU_S as KMU,
        LPCOMP_S as LPCOMP,
        MUTEX_S as MUTEX,
        NFCT_S as NFCT,
        NVMC_S as NVMC,
        OSCILLATORS_S as OSCILLATORS,
        P0_S as P0,
        P1_S as P1,
        PDM0_S as PDM0,
        POWER_S as POWER,
        PWM0_S as PWM0,
        PWM1_S as PWM1,
        PWM2_S as PWM2,
        PWM3_S as PWM3,
        QDEC0_S as QDEC0,
        QDEC1_S as QDEC1,
        QSPI_S as QSPI,
        REGULATORS_S as REGULATORS,
        RESET_S as RESET,
        RTC0_S as RTC0,
        RTC1_S as RTC1,
        SAADC_S as SAADC,
        SPIM0_S as SPIM0,
        SPIM1_S as SPIM1,
        SPIM2_S as SPIM2,
        SPIM3_S as SPIM3,
        SPIM4_S as SPIM4,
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
        USBD_S as USBD,
        USBREGULATOR_S as USBREGULATOR,
        VMC_S as VMC,
        WDT0_S as WDT0,
        WDT1_S as WDT1,
    };
}

pub const FORCE_COPY_BUFFER_SIZE: usize = 1024;

pub const FLASH_SIZE: usize = 1024 * 1024;

embassy_hal_internal::peripherals! {
    // USB
    USBD,

    // RTC
    RTC0,
    #[cfg(not(feature = "time-driver-rtc1"))]
    RTC1,

    // WDT
    WDT0,
    WDT1,

    // NVMC
    NVMC,

    // NFC
    NFCT,

    // UARTE, TWI & SPI
    SERIAL0,
    SERIAL1,
    SERIAL2,
    SERIAL3,
    SPIM4,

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

    // QSPI
    QSPI,

    // PDM
    PDM0,

    // QDEC
    QDEC0,
    QDEC1,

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
    PPI_CH16,
    PPI_CH17,
    PPI_CH18,
    PPI_CH19,
    PPI_CH20,
    PPI_CH21,
    PPI_CH22,
    PPI_CH23,
    PPI_CH24,
    PPI_CH25,
    PPI_CH26,
    PPI_CH27,
    PPI_CH28,
    PPI_CH29,
    PPI_CH30,
    PPI_CH31,

    PPI_GROUP0,
    PPI_GROUP1,
    PPI_GROUP2,
    PPI_GROUP3,
    PPI_GROUP4,
    PPI_GROUP5,

    // IPC
    IPC,

    // GPIO port 0
    #[cfg(feature = "lfxo-pins-as-gpio")]
    P0_00,
    #[cfg(feature = "lfxo-pins-as-gpio")]
    P0_01,
    #[cfg(feature = "nfc-pins-as-gpio")]
    P0_02,
    #[cfg(feature = "nfc-pins-as-gpio")]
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

    // GPIO port 1
    P1_00,
    P1_01,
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

impl_ipc!(IPC, IPC, IPC);

impl_usb!(USBD, USBD, USBD);

impl_uarte!(SERIAL0, UARTE0, SERIAL0);
impl_uarte!(SERIAL1, UARTE1, SERIAL1);
impl_uarte!(SERIAL2, UARTE2, SERIAL2);
impl_uarte!(SERIAL3, UARTE3, SERIAL3);

impl_spim!(SERIAL0, SPIM0, SERIAL0);
impl_spim!(SERIAL1, SPIM1, SERIAL1);
impl_spim!(SERIAL2, SPIM2, SERIAL2);
impl_spim!(SERIAL3, SPIM3, SERIAL3);
impl_spim!(SPIM4, SPIM4, SPIM4);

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

impl_timer!(TIMER0, TIMER0, TIMER0);
impl_timer!(TIMER1, TIMER1, TIMER1);
impl_timer!(TIMER2, TIMER2, TIMER2);

impl_rtc!(RTC0, RTC0, RTC0);
#[cfg(not(feature = "time-driver-rtc1"))]
impl_rtc!(RTC1, RTC1, RTC1);

impl_qspi!(QSPI, QSPI, QSPI);

impl_pdm!(PDM0, PDM0, PDM0);

impl_qdec!(QDEC0, QDEC0, QDEC0);
impl_qdec!(QDEC1, QDEC1, QDEC1);

#[cfg(feature = "lfxo-pins-as-gpio")]
impl_pin!(P0_00, 0, 0);
#[cfg(feature = "lfxo-pins-as-gpio")]
impl_pin!(P0_01, 0, 1);
#[cfg(feature = "nfc-pins-as-gpio")]
impl_pin!(P0_02, 0, 2);
#[cfg(feature = "nfc-pins-as-gpio")]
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

impl_pin!(P1_00, 1, 0);
impl_pin!(P1_01, 1, 1);
impl_pin!(P1_02, 1, 2);
impl_pin!(P1_03, 1, 3);
impl_pin!(P1_04, 1, 4);
impl_pin!(P1_05, 1, 5);
impl_pin!(P1_06, 1, 6);
impl_pin!(P1_07, 1, 7);
impl_pin!(P1_08, 1, 8);
impl_pin!(P1_09, 1, 9);
impl_pin!(P1_10, 1, 10);
impl_pin!(P1_11, 1, 11);
impl_pin!(P1_12, 1, 12);
impl_pin!(P1_13, 1, 13);
impl_pin!(P1_14, 1, 14);
impl_pin!(P1_15, 1, 15);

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
impl_ppi_channel!(PPI_CH16, DPPIC, 16 => configurable);
impl_ppi_channel!(PPI_CH17, DPPIC, 17 => configurable);
impl_ppi_channel!(PPI_CH18, DPPIC, 18 => configurable);
impl_ppi_channel!(PPI_CH19, DPPIC, 19 => configurable);
impl_ppi_channel!(PPI_CH20, DPPIC, 20 => configurable);
impl_ppi_channel!(PPI_CH21, DPPIC, 21 => configurable);
impl_ppi_channel!(PPI_CH22, DPPIC, 22 => configurable);
impl_ppi_channel!(PPI_CH23, DPPIC, 23 => configurable);
impl_ppi_channel!(PPI_CH24, DPPIC, 24 => configurable);
impl_ppi_channel!(PPI_CH25, DPPIC, 25 => configurable);
impl_ppi_channel!(PPI_CH26, DPPIC, 26 => configurable);
impl_ppi_channel!(PPI_CH27, DPPIC, 27 => configurable);
impl_ppi_channel!(PPI_CH28, DPPIC, 28 => configurable);
impl_ppi_channel!(PPI_CH29, DPPIC, 29 => configurable);
impl_ppi_channel!(PPI_CH30, DPPIC, 30 => configurable);
impl_ppi_channel!(PPI_CH31, DPPIC, 31 => configurable);

impl_ppi_group!(PPI_GROUP0, DPPIC, 0);
impl_ppi_group!(PPI_GROUP1, DPPIC, 1);
impl_ppi_group!(PPI_GROUP2, DPPIC, 2);
impl_ppi_group!(PPI_GROUP3, DPPIC, 3);
impl_ppi_group!(PPI_GROUP4, DPPIC, 4);
impl_ppi_group!(PPI_GROUP5, DPPIC, 5);

impl_saadc_input!(P0_04, AnalogInput0);
impl_saadc_input!(P0_05, AnalogInput1);
impl_saadc_input!(P0_06, AnalogInput2);
impl_saadc_input!(P0_07, AnalogInput3);
impl_saadc_input!(P0_25, AnalogInput4);
impl_saadc_input!(P0_26, AnalogInput5);
impl_saadc_input!(P0_27, AnalogInput6);
impl_saadc_input!(P0_28, AnalogInput7);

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

impl_wdt!(WDT0, WDT0, WDT0, 0);
impl_wdt!(WDT1, WDT1, WDT1, 1);

embassy_hal_internal::interrupt_mod!(
    FPU,
    CACHE,
    SPU,
    CLOCK_POWER,
    SERIAL0,
    SERIAL1,
    SPIM4,
    SERIAL2,
    SERIAL3,
    GPIOTE0,
    SAADC,
    TIMER0,
    TIMER1,
    TIMER2,
    RTC0,
    RTC1,
    WDT0,
    WDT1,
    COMP_LPCOMP,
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
    PDM0,
    I2S0,
    IPC,
    QSPI,
    NFCT,
    GPIOTE1,
    QDEC0,
    QDEC1,
    USBD,
    USBREGULATOR,
    KMU,
    CRYPTOCELL,
);
