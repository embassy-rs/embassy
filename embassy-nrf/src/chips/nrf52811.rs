pub use nrf_pac as pac;

pub const FORCE_COPY_BUFFER_SIZE: usize = 256;

pub const FLASH_SIZE: usize = 192 * 1024;

pub const RESET_PIN: u32 = 21;
pub const APPROTECT_MIN_BUILD_CODE: u8 = b'B';

embassy_hal_internal::peripherals! {
    // RTC
    RTC0,
    #[cfg(not(feature="time-driver-rtc1"))]
    RTC1,

    // WDT
    WDT,

    // NVMC
    NVMC,

    // RNG
    #[cfg(any(not(feature = "embassy-crypto-rng"), feature = "_cryptocell"))]
    RNG,

    // UARTE
    UARTE0,

    // SPI/TWI
    TWI0_SPI1,
    SPI0,

    // SAADC
    SAADC,

    // PWM
    PWM0,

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
    #[cfg(feature="reset-pin-as-gpio")]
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

    // TEMP
    TEMP,

    // QDEC
    QDEC,

    // PDM
    PDM,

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
}

impl_uarte!(UARTE0, UARTE0, UARTE0);

impl_spim!(SPI0, SPIM0, SPI0);
impl_spim!(TWI0_SPI1, SPIM1, TWI0_SPI1);

impl_spis!(SPI0, SPIS0, SPI0);
impl_spis!(TWI0_SPI1, SPIS1, TWI0_SPI1);

impl_twim!(TWI0_SPI1, TWIM0, TWI0_SPI1);

impl_twis!(TWI0_SPI1, TWIS0, TWI0_SPI1);

impl_pwm!(PWM0, PWM0, PWM0);

impl_pdm!(PDM, PDM, PDM);

impl_qdec!(QDEC, QDEC, QDEC);

#[cfg(any(not(feature = "embassy-crypto-rng"), feature = "_cryptocell"))]
impl_rng!(RNG, RNG, RNG);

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
#[cfg(feature = "reset-pin-as-gpio")]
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

impl_wdt!(WDT, WDT, WDT, 0);

embassy_hal_internal::interrupt_mod!(
    CLOCK_POWER,
    RADIO,
    UARTE0,
    TWI0_SPI1,
    SPI0,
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
    COMP,
    EGU0_SWI0,
    EGU1_SWI1,
    SWI2,
    SWI3,
    SWI4,
    SWI5,
    PWM0,
    PDM,
);
