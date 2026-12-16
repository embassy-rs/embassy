pub use nrf_pac as pac;

pub const FORCE_COPY_BUFFER_SIZE: usize = 512;

pub const FLASH_SIZE: usize = 1024 * 1024;

pub const RESET_PIN: u32 = 18;
pub const APPROTECT_MIN_BUILD_CODE: u8 = b'F';

embassy_hal_internal::peripherals! {
    // USB
    USBD,

    // RTC
    RTC0,
    #[cfg(not(feature = "time-driver-rtc1"))]
    RTC1,
    RTC2,

    // WDT
    WDT,

    // NVMC
    NVMC,

    // RNG
    #[cfg(any(not(feature = "embassy-crypto-rng"), feature = "_cryptocell"))]
    RNG,

    // QSPI
    QSPI,

    // QDEC
    QDEC,

    // UARTE
    UARTE0,
    UARTE1,

    // SPI/TWI
    TWISPI0,
    TWISPI1,
    SPI2,
    SPI3,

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
    TIMER3,
    TIMER4,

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
    #[cfg(feature = "nfc-pins-as-gpio")]
    P0_09,
    #[cfg(feature = "nfc-pins-as-gpio")]
    P0_10,
    P0_11,
    P0_12,
    P0_13,
    P0_14,
    P0_15,
    P0_16,
    P0_17,
    #[cfg(feature="reset-pin-as-gpio")]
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

    // TEMP
    TEMP,

    // PDM
    PDM,

    // I2S
    I2S,

    // Radio
    RADIO,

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

    // NFC
    NFCT,

    // CryptoCell
    #[cfg(not(feature = "embassy-crypto-rng"))]
    CRYPTO_RNG,
    #[cfg(not(feature = "_embassy-crypto-symmetric"))]
    CRYPTO_SYMMETRIC,
    #[cfg(not(feature = "_embassy-crypto-pka"))]
    CRYPTO_PKA,
}

impl_usb!(USBD, USBD, USBD);

impl_uarte!(UARTE0, UARTE0, UARTE0);
impl_uarte!(UARTE1, UARTE1, UARTE1);

impl_spim!(TWISPI0, SPIM0, TWISPI0);
impl_spim!(TWISPI1, SPIM1, TWISPI1);
impl_spim!(SPI2, SPIM2, SPI2);
impl_spim!(SPI3, SPIM3, SPIM3);

impl_spis!(TWISPI0, SPIS0, TWISPI0);
impl_spis!(TWISPI1, SPIS1, TWISPI1);
impl_spis!(SPI2, SPIS2, SPI2);

impl_twim!(TWISPI0, TWIM0, TWISPI0);
impl_twim!(TWISPI1, TWIM1, TWISPI1);

impl_twis!(TWISPI0, TWIS0, TWISPI0);
impl_twis!(TWISPI1, TWIS1, TWISPI1);

impl_pwm!(PWM0, PWM0, PWM0);
impl_pwm!(PWM1, PWM1, PWM1);
impl_pwm!(PWM2, PWM2, PWM2);
impl_pwm!(PWM3, PWM3, PWM3);

impl_timer!(TIMER0, TIMER0, TIMER0);
impl_timer!(TIMER1, TIMER1, TIMER1);
impl_timer!(TIMER2, TIMER2, TIMER2);
impl_timer!(TIMER3, TIMER3, TIMER3, extended);
impl_timer!(TIMER4, TIMER4, TIMER4, extended);

impl_rtc!(RTC0, RTC0, RTC0);
#[cfg(not(feature = "time-driver-rtc1"))]
impl_rtc!(RTC1, RTC1, RTC1);
impl_rtc!(RTC2, RTC2, RTC2);

impl_qspi!(QSPI, QSPI, QSPI);

impl_pdm!(PDM, PDM, PDM);

impl_qdec!(QDEC, QDEC, QDEC);

#[cfg(any(not(feature = "embassy-crypto-rng"), feature = "_cryptocell"))]
impl_rng!(RNG, RNG, RNG);

impl_pin!(P0_00, 0, 0);
impl_pin!(P0_01, 0, 1);
impl_pin!(P0_02, 0, 2);
impl_pin!(P0_03, 0, 3);
impl_pin!(P0_04, 0, 4);
impl_pin!(P0_05, 0, 5);
impl_pin!(P0_06, 0, 6);
impl_pin!(P0_07, 0, 7);
impl_pin!(P0_08, 0, 8);
#[cfg(feature = "nfc-pins-as-gpio")]
impl_pin!(P0_09, 0, 9);
#[cfg(feature = "nfc-pins-as-gpio")]
impl_pin!(P0_10, 0, 10);
impl_pin!(P0_11, 0, 11);
impl_pin!(P0_12, 0, 12);
impl_pin!(P0_13, 0, 13);
impl_pin!(P0_14, 0, 14);
impl_pin!(P0_15, 0, 15);
impl_pin!(P0_16, 0, 16);
impl_pin!(P0_17, 0, 17);
#[cfg(feature = "reset-pin-as-gpio")]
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

impl_ppi_channel!(PPI_CH0, PPI, 0 => configurable);
impl_ppi_channel!(PPI_CH1, PPI, 1 => configurable);
impl_ppi_channel!(PPI_CH2, PPI, 2 => configurable);
impl_ppi_channel!(PPI_CH3, PPI, 3 => configurable);
impl_ppi_channel!(PPI_CH4, PPI, 4 => configurable);
impl_ppi_channel!(PPI_CH5, PPI, 5 => configurable);
impl_ppi_channel!(PPI_CH6, PPI, 6 => configurable);
impl_ppi_channel!(PPI_CH7, PPI, 7 => configurable);
impl_ppi_channel!(PPI_CH8, PPI, 8 => configurable);
impl_ppi_channel!(PPI_CH9, PPI, 9 => configurable);
impl_ppi_channel!(PPI_CH10, PPI, 10 => configurable);
impl_ppi_channel!(PPI_CH11, PPI, 11 => configurable);
impl_ppi_channel!(PPI_CH12, PPI, 12 => configurable);
impl_ppi_channel!(PPI_CH13, PPI, 13 => configurable);
impl_ppi_channel!(PPI_CH14, PPI, 14 => configurable);
impl_ppi_channel!(PPI_CH15, PPI, 15 => configurable);
impl_ppi_channel!(PPI_CH16, PPI, 16 => configurable);
impl_ppi_channel!(PPI_CH17, PPI, 17 => configurable);
impl_ppi_channel!(PPI_CH18, PPI, 18 => configurable);
impl_ppi_channel!(PPI_CH19, PPI, 19 => configurable);
impl_ppi_channel!(PPI_CH20, PPI, 20 => static);
impl_ppi_channel!(PPI_CH21, PPI, 21 => static);
impl_ppi_channel!(PPI_CH22, PPI, 22 => static);
impl_ppi_channel!(PPI_CH23, PPI, 23 => static);
impl_ppi_channel!(PPI_CH24, PPI, 24 => static);
impl_ppi_channel!(PPI_CH25, PPI, 25 => static);
impl_ppi_channel!(PPI_CH26, PPI, 26 => static);
impl_ppi_channel!(PPI_CH27, PPI, 27 => static);
impl_ppi_channel!(PPI_CH28, PPI, 28 => static);
impl_ppi_channel!(PPI_CH29, PPI, 29 => static);
impl_ppi_channel!(PPI_CH30, PPI, 30 => static);
impl_ppi_channel!(PPI_CH31, PPI, 31 => static);

impl_ppi_group!(PPI_GROUP0, PPI, 0);
impl_ppi_group!(PPI_GROUP1, PPI, 1);
impl_ppi_group!(PPI_GROUP2, PPI, 2);
impl_ppi_group!(PPI_GROUP3, PPI, 3);
impl_ppi_group!(PPI_GROUP4, PPI, 4);
impl_ppi_group!(PPI_GROUP5, PPI, 5);

impl_saadc_input!(P0_02, AnalogInput0);
impl_saadc_input!(P0_03, AnalogInput1);
impl_saadc_input!(P0_04, AnalogInput2);
impl_saadc_input!(P0_05, AnalogInput3);
impl_saadc_input!(P0_28, AnalogInput4);
impl_saadc_input!(P0_29, AnalogInput5);
impl_saadc_input!(P0_30, AnalogInput6);
impl_saadc_input!(P0_31, AnalogInput7);

impl_i2s!(I2S, I2S, I2S);

impl_radio!(RADIO, RADIO, RADIO);

impl_egu_channel!(EGU0_CH0, EGU0, 0, EGU0_SWI0);
impl_egu_channel!(EGU0_CH1, EGU0, 1, EGU0_SWI0);
impl_egu_channel!(EGU0_CH2, EGU0, 2, EGU0_SWI0);
impl_egu_channel!(EGU0_CH3, EGU0, 3, EGU0_SWI0);
impl_egu_channel!(EGU0_CH4, EGU0, 4, EGU0_SWI0);
impl_egu_channel!(EGU0_CH5, EGU0, 5, EGU0_SWI0);
impl_egu_channel!(EGU0_CH6, EGU0, 6, EGU0_SWI0);
impl_egu_channel!(EGU0_CH7, EGU0, 7, EGU0_SWI0);
impl_egu_channel!(EGU0_CH8, EGU0, 8, EGU0_SWI0);
impl_egu_channel!(EGU0_CH9, EGU0, 9, EGU0_SWI0);
impl_egu_channel!(EGU0_CH10, EGU0, 10, EGU0_SWI0);
impl_egu_channel!(EGU0_CH11, EGU0, 11, EGU0_SWI0);
impl_egu_channel!(EGU0_CH12, EGU0, 12, EGU0_SWI0);
impl_egu_channel!(EGU0_CH13, EGU0, 13, EGU0_SWI0);
impl_egu_channel!(EGU0_CH14, EGU0, 14, EGU0_SWI0);
impl_egu_channel!(EGU0_CH15, EGU0, 15, EGU0_SWI0);
impl_egu_channel!(EGU1_CH0, EGU1, 0, EGU1_SWI1);
impl_egu_channel!(EGU1_CH1, EGU1, 1, EGU1_SWI1);
impl_egu_channel!(EGU1_CH2, EGU1, 2, EGU1_SWI1);
impl_egu_channel!(EGU1_CH3, EGU1, 3, EGU1_SWI1);
impl_egu_channel!(EGU1_CH4, EGU1, 4, EGU1_SWI1);
impl_egu_channel!(EGU1_CH5, EGU1, 5, EGU1_SWI1);
impl_egu_channel!(EGU1_CH6, EGU1, 6, EGU1_SWI1);
impl_egu_channel!(EGU1_CH7, EGU1, 7, EGU1_SWI1);
impl_egu_channel!(EGU1_CH8, EGU1, 8, EGU1_SWI1);
impl_egu_channel!(EGU1_CH9, EGU1, 9, EGU1_SWI1);
impl_egu_channel!(EGU1_CH10, EGU1, 10, EGU1_SWI1);
impl_egu_channel!(EGU1_CH11, EGU1, 11, EGU1_SWI1);
impl_egu_channel!(EGU1_CH12, EGU1, 12, EGU1_SWI1);
impl_egu_channel!(EGU1_CH13, EGU1, 13, EGU1_SWI1);
impl_egu_channel!(EGU1_CH14, EGU1, 14, EGU1_SWI1);
impl_egu_channel!(EGU1_CH15, EGU1, 15, EGU1_SWI1);
impl_egu_channel!(EGU2_CH0, EGU2, 0, EGU2_SWI2);
impl_egu_channel!(EGU2_CH1, EGU2, 1, EGU2_SWI2);
impl_egu_channel!(EGU2_CH2, EGU2, 2, EGU2_SWI2);
impl_egu_channel!(EGU2_CH3, EGU2, 3, EGU2_SWI2);
impl_egu_channel!(EGU2_CH4, EGU2, 4, EGU2_SWI2);
impl_egu_channel!(EGU2_CH5, EGU2, 5, EGU2_SWI2);
impl_egu_channel!(EGU2_CH6, EGU2, 6, EGU2_SWI2);
impl_egu_channel!(EGU2_CH7, EGU2, 7, EGU2_SWI2);
impl_egu_channel!(EGU2_CH8, EGU2, 8, EGU2_SWI2);
impl_egu_channel!(EGU2_CH9, EGU2, 9, EGU2_SWI2);
impl_egu_channel!(EGU2_CH10, EGU2, 10, EGU2_SWI2);
impl_egu_channel!(EGU2_CH11, EGU2, 11, EGU2_SWI2);
impl_egu_channel!(EGU2_CH12, EGU2, 12, EGU2_SWI2);
impl_egu_channel!(EGU2_CH13, EGU2, 13, EGU2_SWI2);
impl_egu_channel!(EGU2_CH14, EGU2, 14, EGU2_SWI2);
impl_egu_channel!(EGU2_CH15, EGU2, 15, EGU2_SWI2);
impl_egu_channel!(EGU3_CH0, EGU3, 0, EGU3_SWI3);
impl_egu_channel!(EGU3_CH1, EGU3, 1, EGU3_SWI3);
impl_egu_channel!(EGU3_CH2, EGU3, 2, EGU3_SWI3);
impl_egu_channel!(EGU3_CH3, EGU3, 3, EGU3_SWI3);
impl_egu_channel!(EGU3_CH4, EGU3, 4, EGU3_SWI3);
impl_egu_channel!(EGU3_CH5, EGU3, 5, EGU3_SWI3);
impl_egu_channel!(EGU3_CH6, EGU3, 6, EGU3_SWI3);
impl_egu_channel!(EGU3_CH7, EGU3, 7, EGU3_SWI3);
impl_egu_channel!(EGU3_CH8, EGU3, 8, EGU3_SWI3);
impl_egu_channel!(EGU3_CH9, EGU3, 9, EGU3_SWI3);
impl_egu_channel!(EGU3_CH10, EGU3, 10, EGU3_SWI3);
impl_egu_channel!(EGU3_CH11, EGU3, 11, EGU3_SWI3);
impl_egu_channel!(EGU3_CH12, EGU3, 12, EGU3_SWI3);
impl_egu_channel!(EGU3_CH13, EGU3, 13, EGU3_SWI3);
impl_egu_channel!(EGU3_CH14, EGU3, 14, EGU3_SWI3);
impl_egu_channel!(EGU3_CH15, EGU3, 15, EGU3_SWI3);
impl_egu_channel!(EGU4_CH0, EGU4, 0, EGU4_SWI4);
impl_egu_channel!(EGU4_CH1, EGU4, 1, EGU4_SWI4);
impl_egu_channel!(EGU4_CH2, EGU4, 2, EGU4_SWI4);
impl_egu_channel!(EGU4_CH3, EGU4, 3, EGU4_SWI4);
impl_egu_channel!(EGU4_CH4, EGU4, 4, EGU4_SWI4);
impl_egu_channel!(EGU4_CH5, EGU4, 5, EGU4_SWI4);
impl_egu_channel!(EGU4_CH6, EGU4, 6, EGU4_SWI4);
impl_egu_channel!(EGU4_CH7, EGU4, 7, EGU4_SWI4);
impl_egu_channel!(EGU4_CH8, EGU4, 8, EGU4_SWI4);
impl_egu_channel!(EGU4_CH9, EGU4, 9, EGU4_SWI4);
impl_egu_channel!(EGU4_CH10, EGU4, 10, EGU4_SWI4);
impl_egu_channel!(EGU4_CH11, EGU4, 11, EGU4_SWI4);
impl_egu_channel!(EGU4_CH12, EGU4, 12, EGU4_SWI4);
impl_egu_channel!(EGU4_CH13, EGU4, 13, EGU4_SWI4);
impl_egu_channel!(EGU4_CH14, EGU4, 14, EGU4_SWI4);
impl_egu_channel!(EGU4_CH15, EGU4, 15, EGU4_SWI4);
impl_egu_channel!(EGU5_CH0, EGU5, 0, EGU5_SWI5);
impl_egu_channel!(EGU5_CH1, EGU5, 1, EGU5_SWI5);
impl_egu_channel!(EGU5_CH2, EGU5, 2, EGU5_SWI5);
impl_egu_channel!(EGU5_CH3, EGU5, 3, EGU5_SWI5);
impl_egu_channel!(EGU5_CH4, EGU5, 4, EGU5_SWI5);
impl_egu_channel!(EGU5_CH5, EGU5, 5, EGU5_SWI5);
impl_egu_channel!(EGU5_CH6, EGU5, 6, EGU5_SWI5);
impl_egu_channel!(EGU5_CH7, EGU5, 7, EGU5_SWI5);
impl_egu_channel!(EGU5_CH8, EGU5, 8, EGU5_SWI5);
impl_egu_channel!(EGU5_CH9, EGU5, 9, EGU5_SWI5);
impl_egu_channel!(EGU5_CH10, EGU5, 10, EGU5_SWI5);
impl_egu_channel!(EGU5_CH11, EGU5, 11, EGU5_SWI5);
impl_egu_channel!(EGU5_CH12, EGU5, 12, EGU5_SWI5);
impl_egu_channel!(EGU5_CH13, EGU5, 13, EGU5_SWI5);
impl_egu_channel!(EGU5_CH14, EGU5, 14, EGU5_SWI5);
impl_egu_channel!(EGU5_CH15, EGU5, 15, EGU5_SWI5);

impl_wdt!(WDT, WDT, WDT, 0);

embassy_hal_internal::interrupt_mod!(
    CLOCK_POWER,
    RADIO,
    UARTE0,
    TWISPI0,
    TWISPI1,
    NFCT,
    GPIOTE,
    SAADC,
    TIMER0,
    TIMER1,
    TIMER2,
    RTC0,
    TEMP,
    RNG,
    ECB,
    AAR_CCM,
    WDT,
    RTC1,
    QDEC,
    COMP_LPCOMP,
    EGU0_SWI0,
    EGU1_SWI1,
    EGU2_SWI2,
    EGU3_SWI3,
    EGU4_SWI4,
    EGU5_SWI5,
    TIMER3,
    TIMER4,
    PWM0,
    PDM,
    MWU,
    PWM1,
    PWM2,
    SPI2,
    RTC2,
    I2S,
    FPU,
    USBD,
    UARTE1,
    QSPI,
    CRYPTOCELL,
    PWM3,
    SPIM3,
);
