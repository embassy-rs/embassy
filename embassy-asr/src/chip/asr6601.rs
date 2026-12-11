//! ASR6601 chip definitions.

pub use asr6601_pac as pac;

embassy_hal_internal::interrupt_mod!(
    SEC, RTC, WWDG, EFC, UART3, I2C2, UART0, UART1, UART2, LPUART, SSP0, SSP1, I2C0, I2C1, ADC, AFEC, SSP2, DMAC1, DAC,
    LORA, GPIO, GPTIM0, GPTIM1, GPTIM2, GPTIM3, BSTIM0, BSTIM1, LPTIM0, SAC, DMAC0, I2S, LCD, PWR, LPTIM1, IWDG,
);

embassy_hal_internal::peripherals_definition! {
    // GPIO port A
    PA0, PA1, PA2, PA3, PA4, PA5, PA6, PA7,
    PA8, PA9, PA10, PA11, PA12, PA13, PA14, PA15,

    // GPIO port B
    PB0, PB1, PB2, PB3, PB4, PB5, PB6, PB7,
    PB8, PB9, PB10, PB11, PB12, PB13, PB14, PB15,

    // GPIO port C
    PC0, PC1, PC2, PC3, PC4, PC5, PC6, PC7,
    PC8, PC9, PC10, PC11, PC12, PC13, PC14, PC15,

    // GPIO port D
    PD0, PD1, PD2, PD3, PD4, PD5, PD6, PD7,
    PD8, PD9, PD10, PD11, PD12, PD13, PD14, PD15,

    // GPIO hardware blocks
    GPIOA, GPIOB, GPIOC, GPIOD,

    // DMA hardware blocks and channels
    DMA0, DMA1,
    DMA0_CH0, DMA0_CH1, DMA0_CH2, DMA0_CH3,
    DMA1_CH0, DMA1_CH1, DMA1_CH2, DMA1_CH3,

    // Clock, system, and power control
    RCC,
    SYSCFG,
    AFEC,
    PWR,

    // Communications
    UART0,
    UART1,
    UART2,
    UART3,
    LPUART,
    SSP0,
    SSP1,
    SSP2,
    QSPI,
    I2C0,
    I2C1,
    I2C2,
    I2S,

    // Timers
    TIMER0,
    TIMER1,
    TIMER2,
    TIMER3,
    BSTIMER0,
    BSTIMER1,
    LPTIMER0,
    LPTIMER1,
    RTC,

    // Analog and display
    ADC,
    DAC,
    LCD,

    // Storage and data processing
    EFC,
    CRC,
    RNG,
    SAE,
    SEC,

    // Radio and supervision
    LORAC,
    IWDG,
    WDG,
}

embassy_hal_internal::peripherals_struct! {
    // GPIO port A
    PA0, PA1, PA2, PA3, PA4, PA5, PA6, PA7,
    PA8, PA9, PA10, PA11, PA12, PA13, PA14, PA15,

    // GPIO port B
    PB0, PB1, PB2, PB3, PB4, PB5, PB6, PB7,
    PB8, PB9, PB10, PB11, PB12, PB13, PB14, PB15,

    // GPIO port C
    PC0, PC1, PC2, PC3, PC4, PC5, PC6, PC7,
    PC8, PC9, PC10, PC11, PC12, PC13, PC14, PC15,

    // GPIO port D
    PD0, PD1, PD2, PD3, PD4, PD5, PD6, PD7,
    PD8, PD9, PD10, PD11, PD12, PD13, PD14, PD15,

    // GPIO hardware blocks
    GPIOA, GPIOB, GPIOC, GPIOD,

    // DMA hardware blocks and channels
    DMA0, DMA1,
    DMA0_CH0, DMA0_CH1, DMA0_CH2, DMA0_CH3,
    DMA1_CH0, DMA1_CH1, DMA1_CH2, DMA1_CH3,

    // Clock, system, and power control
    RCC,
    SYSCFG,
    AFEC,
    PWR,

    // Communications
    UART0,
    UART1,
    UART2,
    UART3,
    LPUART,
    SSP0,
    SSP1,
    SSP2,
    QSPI,
    I2C0,
    I2C1,
    I2C2,
    I2S,

    // Timers
    TIMER0,
    TIMER1,
    TIMER2,
    TIMER3,
    BSTIMER0,
    BSTIMER1,
    // The time driver owns LPTIM0 exclusively when it is enabled.
    #[cfg(not(feature = "time-driver-lptim0"))]
    LPTIMER0,
    LPTIMER1,
    RTC,

    // Analog and display
    ADC,
    DAC,
    LCD,

    // Storage and data processing
    EFC,
    CRC,
    RNG,
    SAE,
    SEC,

    // Radio and supervision
    LORAC,
    IWDG,
    WDG,
}
