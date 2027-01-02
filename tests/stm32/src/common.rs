#![macro_use]

pub use defmt::*;
use defmt_rtt as _;
#[cfg(not(feature = "stop"))]
pub use embassy_executor::Executor;
use embassy_stm32::Config;
#[cfg(feature = "stop")]
pub use embassy_stm32::executor::Executor;
#[allow(unused)]
use embassy_stm32::rcc::*;
#[allow(unused)]
use embassy_stm32::time::Hertz;
use panic_probe as _;

#[cfg(feature = "stm32f103c8")]
teleprobe_meta::target!(b"bluepill-stm32f103c8");
#[cfg(feature = "stm32g491re")]
teleprobe_meta::target!(b"nucleo-stm32g491re");
#[cfg(feature = "stm32g071rb")]
teleprobe_meta::target!(b"nucleo-stm32g071rb");
#[cfg(feature = "stm32f429zi")]
teleprobe_meta::target!(b"nucleo-stm32f429zi");
#[cfg(feature = "stm32f429i-disc1")]
teleprobe_meta::target!(b"stm32f429i-disc1");
#[cfg(feature = "stm32f446re")]
teleprobe_meta::target!(b"weact-stm32f446re");
#[cfg(feature = "stm32wb55rg")]
teleprobe_meta::target!(b"nucleo-stm32wb55rg");
#[cfg(feature = "stm32h755zi")]
teleprobe_meta::target!(b"nucleo-stm32h755zi");
#[cfg(feature = "stm32h753zi")]
teleprobe_meta::target!(b"nucleo-stm32h753zi");
#[cfg(feature = "stm32h7a3zi")]
teleprobe_meta::target!(b"nucleo-stm32h7a3zi");
#[cfg(feature = "stm32h723zg")]
teleprobe_meta::target!(b"nucleo-stm32h723zg");
#[cfg(feature = "stm32u585ai")]
teleprobe_meta::target!(b"iot-stm32u585ai");
#[cfg(feature = "stm32u5a5zj")]
teleprobe_meta::target!(b"nucleo-stm32u5a5zj");
#[cfg(feature = "stm32h563zi")]
teleprobe_meta::target!(b"nucleo-stm32h563zi");
#[cfg(feature = "stm32c031c6")]
teleprobe_meta::target!(b"nucleo-stm32c031c6");
#[cfg(feature = "stm32c071rb")]
teleprobe_meta::target!(b"nucleo-stm32c071rb");
#[cfg(feature = "stm32l073rz")]
teleprobe_meta::target!(b"nucleo-stm32l073rz");
#[cfg(feature = "stm32l152re")]
teleprobe_meta::target!(b"nucleo-stm32l152re");
#[cfg(feature = "stm32l4a6zg")]
teleprobe_meta::target!(b"nucleo-stm32l4a6zg");
#[cfg(feature = "stm32l4r5zi")]
teleprobe_meta::target!(b"nucleo-stm32l4r5zi");
#[cfg(feature = "stm32l552ze")]
teleprobe_meta::target!(b"nucleo-stm32l552ze");
#[cfg(feature = "stm32f767zi")]
teleprobe_meta::target!(b"nucleo-stm32f767zi");
#[cfg(feature = "stm32f207zg")]
teleprobe_meta::target!(b"nucleo-stm32f207zg");
#[cfg(feature = "stm32f303ze")]
teleprobe_meta::target!(b"nucleo-stm32f303ze");
#[cfg(feature = "stm32l496zg")]
teleprobe_meta::target!(b"nucleo-stm32l496zg");
#[cfg(feature = "stm32wl55jc")]
teleprobe_meta::target!(b"nucleo-stm32wl55jc");
#[cfg(feature = "stm32wba52cg")]
teleprobe_meta::target!(b"nucleo-stm32wba52cg");
#[cfg(feature = "stm32wba65ri")]
teleprobe_meta::target!(b"nucleo-stm32wba65ri");
#[cfg(feature = "stm32f091rc")]
teleprobe_meta::target!(b"nucleo-stm32f091rc");
#[cfg(feature = "stm32h503rb")]
teleprobe_meta::target!(b"nucleo-stm32h503rb");
#[cfg(feature = "stm32h5f5j-dk")]
teleprobe_meta::target!(b"stm32h5f5j-dk");
#[cfg(feature = "stm32n657x0")]
teleprobe_meta::target!(b"nucleo-stm32n657x0");
#[cfg(feature = "stm32h7s3l8")]
teleprobe_meta::target!(b"nucleo-stm32h7s3l8");
#[cfg(feature = "stm32u083rc")]
teleprobe_meta::target!(b"nucleo-stm32u083rc");

macro_rules! define_peris {
    ($($name:ident = $peri:ident,)* $(@irq $irq_name:ident = $irq_code:tt,)*) => {
        #[allow(unused_macros)]
        macro_rules! peri {
            $(
                ($p:expr, $name) => {
                    $p.$peri
                };
            )*
        }
        #[allow(unused_macros)]
        macro_rules! irqs {
            $(
                ($irq_name) => {{
                    embassy_stm32::bind_interrupts!(struct Irqs $irq_code);
                    Irqs
                }};
            )*
        }

        #[allow(unused)]
        #[allow(non_camel_case_types)]
        pub mod peris {
            $(
                pub type $name = embassy_stm32::peripherals::$peri;
            )*
        }
    };
}

#[cfg(feature = "stm32f091rc")]
define_peris!(
    UART = USART1, UART_TX = PA9, UART_RX = PA10, UART_TX_DMA = DMA1_CH4, UART_RX_DMA = DMA1_CH5,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CH1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CH2_3_DMA2_CH1_2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>,
        embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
        DMA1_CH4_7_DMA2_CH3_5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>,
        embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;
    },
    @irq ADC = {
        DMA1_CH1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_COMP => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32f100rd")]
define_peris!(
    UART = USART1, UART_TX = PA9, UART_RX = PA10, UART_TX_DMA = DMA1_CH4, UART_RX_DMA = DMA1_CH5,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
        DMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
        DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>;
        DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(any(feature = "stm32f103c8", feature = "stm32f107vc"))]
define_peris!(
    UART = USART1, UART_TX = PA9, UART_RX = PA10, UART_TX_DMA = DMA1_CH4, UART_RX_DMA = DMA1_CH5,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
        DMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
        DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>;
        DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32g491re")]
define_peris!(
    UART = USART1, UART_TX = PC4, UART_RX = PC5, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
        DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>;
        DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;
        RNG => embassy_stm32::rng::InterruptHandler<embassy_stm32::peripherals::RNG>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32g071rb")]
define_peris!(
    UART = USART1, UART_TX = PC4, UART_RX = PC5, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    ADC = ADC1, ADC_PIN = PA4, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2_3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>,
        embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
        DMA1_CH4_7_DMAMUX1_OVR => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_COMP => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32f429zi")]
define_peris!(
    UART = USART6, UART_TX = PG14, UART_RX = PG9, UART_TX_DMA = DMA2_CH6, UART_RX_DMA = DMA2_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA2_CH3, SPI_RX_DMA = DMA2_CH2,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    CAN = CAN1, CAN_RX = PD0, CAN_TX = PD1,
    ADC = ADC1, ADC_PIN = PA4, ADC_DMA = DMA2_CH0,
    @irq UART = {
        USART6 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART6>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART6>;
        DMA2_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
        DMA2_STREAM6 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH6>;
        DMA2_STREAM2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH2>;
        DMA2_STREAM3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH3>;
    },
    @irq ADC = {
        DMA2_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH0>;
    },
    @irq ADC_IRQ = {
        ADC => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32f429i-disc1")]
define_peris!(
    UART = USART6, UART_TX = PG14, UART_RX = PG9, UART_TX_DMA = DMA2_CH6, UART_RX_DMA = DMA2_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA2_CH3, SPI_RX_DMA = DMA2_CH2,
    USB = USB_OTG_HS, USB_DP = PB15, USB_DM = PB14,
    @irq UART = {
        USART6 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART6>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART6>;
        DMA2_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
        DMA2_STREAM6 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH6>;
        DMA2_STREAM2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH2>;
        DMA2_STREAM3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH3>;
    },
    @irq USB = {
        OTG_HS => embassy_stm32::usb::InterruptHandler<embassy_stm32::peripherals::USB_OTG_HS>;
    },
);
#[cfg(feature = "stm32f446re")]
define_peris!(
    UART = USART1, UART_TX = PA9, UART_RX = PA10, UART_TX_DMA = DMA2_CH7, UART_RX_DMA = DMA2_CH5,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA2_CH3, SPI_RX_DMA = DMA2_CH2,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    CAN = CAN1, CAN_RX = PA11, CAN_TX = PA12,
    ADC = ADC1, ADC_PIN = PA4, ADC_DMA = DMA2_CH0,
    TIM = TIM1, TIM_DMA = DMA2_CH5, TIM_PWM_PIN = PA8, TIM_PWM_PIN_IN = PC0,
    MEM2MEM_DMA = DMA2_CH0,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA2_STREAM5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH5>;
        DMA2_STREAM7 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH7>;
        DMA2_STREAM2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH2>;
        DMA2_STREAM3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH3>;
    },
    @irq ADC = {
        DMA2_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH0>;
    },
    @irq ADC_IRQ = {
        ADC => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
    @irq TIM = {
        DMA2_STREAM5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH5>;
    },
    @irq MEM2MEM_DMA = {
        DMA2_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH0>;
    },
);
#[cfg(feature = "stm32wb55rg")]
define_peris!(
    UART = LPUART1, UART_TX = PA2, UART_RX = PA3, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA1_CH1,
    MEM2MEM_BDMA = DMA2_CH1,
    @irq UART = {
        LPUART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::LPUART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::LPUART1>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
    @irq MEM2MEM_DMA = {
        DMA2_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
    },
);
#[cfg(any(feature = "stm32h755zi", feature = "stm32h753zi"))]
define_peris!(
    CRYP_IN_DMA = DMA1_CH0, CRYP_OUT_DMA = DMA1_CH1,
    UART = USART1, UART_TX = PB6, UART_RX = PB7, UART_TX_DMA = DMA1_CH0, UART_RX_DMA = DMA1_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PB5, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH0, SPI_RX_DMA = DMA1_CH1,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    // The internal channels are on ADC3.
    ADC = ADC3, ADC_PIN = PC0, ADC_DMA = DMA1_CH0,
    MEM2MEM_DMA = DMA2_CH1,
    MEM2MEM_BDMA = BDMA_CH0,
    MEM2MEM_MDMA = MDMA_CH0,
    @irq UART = {
        CRYP => embassy_stm32::cryp::InterruptHandler<embassy_stm32::peripherals::CRYP>;
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH0>;
        DMA1_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC = {
        DMA1_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC3 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC3>;
    },
    @irq MEM2MEM_DMA = {
        DMA2_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
        BDMA_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::BDMA_CH0>;
        MDMA => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::MDMA_CH0>;
    },
);
#[cfg(feature = "stm32h723zg")]
define_peris!(
    UART = USART1, UART_TX = PB6, UART_RX = PB7, UART_TX_DMA = DMA1_CH0, UART_RX_DMA = DMA1_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PB5, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH0, SPI_RX_DMA = DMA1_CH1,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    // The internal channels are on ADC3, a 12-bit ADC. ADC1 is the 16-bit one; PC0 is on both.
    ADC = ADC3, ADC_PIN = PC0, ADC_DMA = DMA1_CH0,
    ADC_B = ADC1, ADC_B_DMA = DMA1_CH1,
    MEM2MEM_DMA = DMA2_CH1,
    MEM2MEM_MDMA = MDMA_CH0,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        RNG => embassy_stm32::rng::InterruptHandler<embassy_stm32::peripherals::RNG>;
        DMA1_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH0>;
        DMA1_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC = {
        DMA1_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC3 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC3>;
    },
    @irq ADC_B = {
        DMA1_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_B_IRQ = {
        ADC => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
    @irq MEM2MEM_DMA = {
        DMA2_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
        MDMA => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::MDMA_CH0>;
    },
);
#[cfg(feature = "stm32h7a3zi")]
define_peris!(
    UART = USART1, UART_TX = PB6, UART_RX = PB7, UART_TX_DMA = DMA1_CH0, UART_RX_DMA = DMA1_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH0, SPI_RX_DMA = DMA1_CH1,
    // The internal channels are on ADC2.
    ADC = ADC2, ADC_PIN = PC0, ADC_DMA = DMA1_CH0,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH0>;
        DMA1_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC = {
        DMA1_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC2>;
    },
);
#[cfg(feature = "stm32u585ai")]
define_peris!(
    UART = USART3, UART_TX = PD8, UART_RX = PD9, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI1, SPI_SCK = PE13, SPI_MOSI = PE15, SPI_MISO = PE14, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = GPDMA1_CH0, ADC4_PIN = PC1,
    @irq UART = {
        RNG => embassy_stm32::rng::InterruptHandler<embassy_stm32::peripherals::RNG>;
        USART3 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART3>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART3>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
        ADC4 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC4>;
    },
);
#[cfg(feature = "stm32u5a5zj")]
define_peris!(
    UART = LPUART1, UART_TX = PG7, UART_RX = PG8, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    ADC = ADC1, ADC_PIN = PA3, ADC_DMA = GPDMA1_CH0, ADC4_PIN = PC0,
    @irq UART = {
        RNG => embassy_stm32::rng::InterruptHandler<embassy_stm32::peripherals::RNG>;
        LPUART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::LPUART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::LPUART1>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
        ADC4 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC4>;
    },
);
#[cfg(feature = "stm32h563zi")]
define_peris!(
    UART = LPUART1, UART_TX = PB6, UART_RX = PB7, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI4, SPI_SCK = PE12, SPI_MOSI = PE14, SPI_MISO = PE13, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    // PA0 is INP0, which needs OP0 in the ADC1 option register.
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = GPDMA1_CH0,
    @irq UART = {
        RNG => embassy_stm32::rng::InterruptHandler<embassy_stm32::peripherals::RNG>;
        LPUART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::LPUART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::LPUART1>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
        GPDMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH5>;
        GPDMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH4>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32h503rb")]
define_peris!(
    UART = USART1, UART_TX = PB14, UART_RX = PB15, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    // PA0 is INP0, which needs OP0 in the ADC1 option register.
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = GPDMA1_CH0,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32n657x0")]
define_peris!(
    // The channels with 64-byte FIFOs and 2D addressing.
    JPEG_IN_DMA = HPDMA1_CH12, JPEG_OUT_DMA = HPDMA1_CH13, JPEG_LUMA_DMA = HPDMA1_CH14,
    @irq JPEG = {
        JPEG => embassy_stm32::jpeg::InterruptHandler<embassy_stm32::peripherals::JPEG>;
        HPDMA1_CHANNEL12 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::HPDMA1_CH12>;
        HPDMA1_CHANNEL13 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::HPDMA1_CH13>;
    },
    @irq JPEG_LUMA = {
        HPDMA1_CHANNEL14 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::HPDMA1_CH14>;
    },
);
// The ARDUINO connector: UART on D0/D1, SPI on D11/D12/D13, ADC on A0.
#[cfg(feature = "stm32h5f5j-dk")]
define_peris!(
    UART = UART7, UART_TX = PE8, UART_RX = PE7, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI1, SPI_SCK = PG11, SPI_MOSI = PB5, SPI_MISO = PG9, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    // ADC3 (PE12 is Arduino A1) has its own internal channels and the 8-bit GPDMA request 142.
    ADC = ADC3, ADC_PIN = PE12, ADC_DMA = GPDMA1_CH0,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    USB = USB_OTG_HS,
    JPEG_IN_DMA = GPDMA1_CH0, JPEG_OUT_DMA = GPDMA1_CH1,
    @irq UART = {
        RNG => embassy_stm32::rng::InterruptHandler<embassy_stm32::peripherals::RNG>;
        UART7 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::UART7>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::UART7>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
        GPDMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH5>;
        GPDMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH4>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC3 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC3>;
    },
    @irq USB = {
        OTG_HS => embassy_stm32::usb::InterruptHandler<embassy_stm32::peripherals::USB_OTG_HS>;
    },
    @irq JPEG = {
        JPEG => embassy_stm32::jpeg::InterruptHandler<embassy_stm32::peripherals::JPEG>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
    },
);
#[cfg(feature = "stm32c031c6")]
define_peris!(
    UART = USART1, UART_TX = PB6, UART_RX = PB7, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2_3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32c071rb")]
define_peris!(
    UART = USART1, UART_TX = PB6, UART_RX = PB7, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2_3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32l496zg")]
define_peris!(
    UART = USART3, UART_TX = PD8, UART_RX = PD9, UART_TX_DMA = DMA1_CH2, UART_RX_DMA = DMA1_CH3,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART3 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART3>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART3>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
        DMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32l4a6zg")]
define_peris!(
    UART = USART3, UART_TX = PD8, UART_RX = PD9, UART_TX_DMA = DMA1_CH2, UART_RX_DMA = DMA1_CH3,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART3 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART3>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART3>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
        DMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32l4r5zi")]
define_peris!(
    UART = USART3, UART_TX = PD8, UART_RX = PD9, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART3 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART3>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART3>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32l073rz")]
define_peris!(
    UART = USART4, UART_TX = PA0, UART_RX = PA1, UART_TX_DMA = DMA1_CH3, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PA4, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART4_5 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART4>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART4>;
        DMA1_CHANNEL2_3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>,
        embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_COMP => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32l152re")]
define_peris!(
    UART = USART3, UART_TX = PB10, UART_RX = PB11, UART_TX_DMA = DMA1_CH2, UART_RX_DMA = DMA1_CH3,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    DAC = DAC1, DAC_PIN = PA4, DAC_ADC = ADC1,
    ADC = ADC1, ADC_PIN = PA4, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART3 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART3>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART3>;
        DMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32l552ze")]
define_peris!(
    UART = USART3, UART_TX = PD8, UART_RX = PD9, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART3 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART3>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART3>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32f767zi")]
define_peris!(
    UART = USART6, UART_TX = PG14, UART_RX = PG9, UART_TX_DMA = DMA2_CH6, UART_RX_DMA = DMA2_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA2_CH3, SPI_RX_DMA = DMA2_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA2_CH0,
    @irq UART = {
        USART6 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART6>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART6>;
        DMA2_STREAM3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH3>;
        DMA2_STREAM2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH2>;
        DMA2_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
        DMA2_STREAM6 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH6>;
    },
    @irq ADC = {
        DMA2_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH0>;
    },
    @irq ADC_IRQ = {
        ADC => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32f207zg")]
define_peris!(
    UART = USART6, UART_TX = PG14, UART_RX = PG9, UART_TX_DMA = DMA2_CH6, UART_RX_DMA = DMA2_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA2_CH3, SPI_RX_DMA = DMA2_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA2_CH0,
    @irq UART = {
        USART6 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART6>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART6>;
        DMA2_STREAM1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH1>;
        DMA2_STREAM2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH2>;
        DMA2_STREAM3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH3>;
        DMA2_STREAM6 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH6>;
    },
    @irq ADC = {
        DMA2_STREAM0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA2_CH0>;
    },
    @irq ADC_IRQ = {
        ADC => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32f303ze")]
define_peris!(
    UART = USART1, UART_TX = PC4, UART_RX = PC5, UART_TX_DMA = DMA1_CH4, UART_RX_DMA = DMA1_CH5,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>;
        DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
        DMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32wl55jc")]
define_peris!(
    UART = USART1, UART_TX = PB6, UART_RX = PB7, UART_TX_DMA = DMA1_CH4, UART_RX_DMA = DMA1_CH5,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH3, SPI_RX_DMA = DMA1_CH2,
    // The GPIO cannot put a clean level on an ADC pin, so the DAC drives it.
    ADC = ADC1, ADC_PIN = PA10, ADC_DMA = DMA1_CH1, ADC_DAC = DAC1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>;
        DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;
        DMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
        DMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH3>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32wba52cg")]
define_peris!(
    UART = LPUART1, UART_TX = PB5, UART_RX = PA10, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI1, SPI_SCK = PB4, SPI_MOSI = PA15, SPI_MISO = PB3, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    DAC_PIN = PA0,
    ADC = ADC4, ADC_PIN = PA0, ADC_DMA = GPDMA1_CH0,
    @irq UART = {
        LPUART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::LPUART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::LPUART1>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC4 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC4>;
    },
);
#[cfg(feature = "stm32wba65ri")]
define_peris!(
    UART = LPUART1, UART_TX = PB11, UART_RX = PA10, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI2, SPI_SCK = PB10, SPI_MOSI = PC3, SPI_MISO = PA9, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    DAC_PIN = PA0,
    ADC = ADC4, ADC_PIN = PA0, ADC_DMA = GPDMA1_CH0,
    @irq UART = {
        LPUART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::LPUART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::LPUART1>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC4 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC4>;
    },
);
#[cfg(feature = "stm32h7s3l8")]
define_peris!(
    CRYP_IN_DMA = GPDMA1_CH0, CRYP_OUT_DMA = GPDMA1_CH1,
    UART = USART1, UART_TX = PB14, UART_RX = PA10, UART_TX_DMA = GPDMA1_CH0, UART_RX_DMA = GPDMA1_CH1,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PB5, SPI_MISO = PA6, SPI_TX_DMA = GPDMA1_CH0, SPI_RX_DMA = GPDMA1_CH1,
    ADC = ADC1, ADC_PIN = PC0, ADC_DMA = GPDMA1_CH0,
    @irq UART = {
        CRYP => embassy_stm32::cryp::InterruptHandler<embassy_stm32::peripherals::CRYP>;
        RNG => embassy_stm32::rng::InterruptHandler<embassy_stm32::peripherals::RNG>;
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
        GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
    },
    @irq ADC = {
        GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    },
    @irq ADC_IRQ = {
        ADC1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);
#[cfg(feature = "stm32u083rc")]
define_peris!(
    UART = USART1, UART_TX = PA9, UART_RX = PA10, UART_TX_DMA = DMA1_CH1, UART_RX_DMA = DMA1_CH2,
    SPI = SPI1, SPI_SCK = PA5, SPI_MOSI = PA7, SPI_MISO = PA6, SPI_TX_DMA = DMA1_CH1, SPI_RX_DMA = DMA1_CH2,
    ADC = ADC1, ADC_PIN = PA0, ADC_DMA = DMA1_CH1,
    @irq UART = {
        USART1 => embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::USART1>,
            embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::USART1>;
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
        DMA1_CHANNEL2_3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;
    },
    @irq ADC = {
        DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>;
    },
    @irq ADC_IRQ = {
        ADC_COMP1_2 => embassy_stm32::adc::InterruptHandler<embassy_stm32::peripherals::ADC1>;
    },
);

pub fn config() -> Config {
    #[allow(unused_mut)]
    let mut config = Config::default();

    #[cfg(any(feature = "stm32c031c6", feature = "stm32c071rb"))]
    {
        config.rcc.hsi = Some(Hsi {
            div: HsiDiv::Div1,        // 48Mhz
            ker_div: HsiKerDiv::Div3, // 16Mhz
        });
        config.rcc.sys = Sysclk::Hsisys;
        // C071 is the only C0 board in the test rack with SYSDIV, so use it to prove the field
        // reaches hardware: HSISYS stays at 48 MHz and SYSDIV halves it to a 24 MHz SYSCLK. If the
        // write did not take effect the core would run at twice the frequency the driver assumes,
        // and the timer and usart tests would fail. C031 has no SYSDIV and stays at 48 MHz.
        #[cfg(feature = "stm32c071rb")]
        {
            config.rcc.sys_div = SysDiv::Div2; // 24Mhz
        }
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div1;
    }

    #[cfg(feature = "stm32g071rb")]
    {
        config.rcc.hsi = Some(Hsi {
            sys_div: HsiSysDiv::Div1,
        });
        config.rcc.pll = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul16,
            divp: None,
            divq: None,
            divr: Some(PllRDiv::Div4), // 16 / 1 * 16 / 4 = 64 Mhz
        });
        config.rcc.sys = Sysclk::Pll1R;
    }
    #[cfg(feature = "stm32wb55rg")]
    {
        config.rcc = embassy_stm32::rcc::Config::new_wpan();
        config.rcc.mux.adcsel = mux::Adcsel::Sys;
    }

    #[cfg(feature = "stm32f091rc")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Bypass,
        });
        config.rcc.pll = Some(Pll {
            src: PllSource::HSE,
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul6,
        });
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div1;
    }
    #[cfg(feature = "stm32f103c8")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll = Some(Pll {
            src: PllSource::HSE,
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul9,
        });
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div2;
        config.rcc.apb2_pre = APBPrescaler::Div1;
    }
    #[cfg(feature = "stm32f207zg")]
    {
        // By default, HSE on the board comes from a 8 MHz clock signal (not a crystal)
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Bypass,
        });
        // PLL uses HSE as the clock source
        config.rcc.pll_src = PllSource::Hse;
        config.rcc.pll = Some(Pll {
            // 8 MHz clock source / 8 = 1 MHz PLL input
            prediv: unwrap!(PllPreDiv::try_from(8)),
            // 1 MHz PLL input * 240 = 240 MHz PLL VCO
            mul: unwrap!(PllMul::try_from(240)),
            // 240 MHz PLL VCO / 2 = 120 MHz main PLL output
            divp: Some(PllPDiv::Div2),
            // 240 MHz PLL VCO / 5 = 48 MHz PLL48 output
            divq: Some(PllQDiv::Div5),
            divr: None,
        });
        // System clock comes from PLL (= the 120 MHz main PLL output)
        config.rcc.sys = Sysclk::Pll1P;
        // 120 MHz / 4 = 30 MHz APB1 frequency
        config.rcc.apb1_pre = APBPrescaler::Div4;
        // 120 MHz / 2 = 60 MHz APB2 frequency
        config.rcc.apb2_pre = APBPrescaler::Div2;
    }

    #[cfg(feature = "stm32f303ze")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Bypass,
        });
        config.rcc.pll = Some(Pll {
            src: PllSource::HSE,
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul9,
        });
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div2;
        config.rcc.apb2_pre = APBPrescaler::Div1;
    }

    #[cfg(feature = "stm32f429zi")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Bypass,
        });
        config.rcc.pll_src = PllSource::Hse;
        config.rcc.pll = Some(Pll {
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul180,
            divp: Some(PllPDiv::Div2), // 8mhz / 4 * 180 / 2 = 180Mhz.
            divq: Some(PllQDiv::Div2),
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div4;
        config.rcc.apb2_pre = APBPrescaler::Div2;
        config.rcc.sys = Sysclk::Pll1P;
    }

    #[cfg(feature = "stm32f429i-disc1")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll_src = PllSource::Hse;
        config.rcc.pll = Some(Pll {
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul168,
            divp: Some(PllPDiv::Div2), // 8mhz / 4 * 168 / 2 = 168 Mhz.
            divq: Some(PllQDiv::Div7), // 8mhz / 4 * 168 / 7 = 48 Mhz.
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div4;
        config.rcc.apb2_pre = APBPrescaler::Div2;
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.mux.clk48sel = mux::Clk48sel::Pll1Q;
    }

    #[cfg(feature = "stm32f446re")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll_src = PllSource::Hse;
        config.rcc.pll = Some(Pll {
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul168,
            divp: Some(PllPDiv::Div2), // 8mhz / 4 * 168 / 2 = 168 Mhz.
            divq: Some(PllQDiv::Div7), // 8mhz / 4 * 168 / 7 = 48 Mhz.
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div4;
        config.rcc.apb2_pre = APBPrescaler::Div2;
        config.rcc.sys = Sysclk::Pll1P;
    }

    #[cfg(feature = "stm32f767zi")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Bypass,
        });
        config.rcc.pll_src = PllSource::Hse;
        config.rcc.pll = Some(Pll {
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul216,
            divp: Some(PllPDiv::Div2), // 8mhz / 4 * 216 / 2 = 216Mhz.
            divq: Some(PllQDiv::Div2),
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div4;
        config.rcc.apb2_pre = APBPrescaler::Div2;
        config.rcc.sys = Sysclk::Pll1P;
    }

    #[cfg(feature = "stm32h563zi")]
    {
        config.rcc.hsi = None;
        config.rcc.hsi48 = Some(Default::default()); // needed for RNG
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::BypassDigital,
        });
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div2,
            mul: PllMul::Mul125,
            fracn: None,
            divp: Some(PllDiv::Div2),
            divq: Some(PllDiv::Div2),
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div1;
        config.rcc.apb2_pre = APBPrescaler::Div1;
        config.rcc.apb3_pre = APBPrescaler::Div1;
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.voltage_scale = VoltageScale::Scale0;
    }

    #[cfg(feature = "stm32h503rb")]
    {
        config.rcc.hsi = None;
        config.rcc.hsi48 = Some(Default::default()); // needed for RNG
        config.rcc.hse = Some(Hse {
            freq: Hertz(24_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div6,
            mul: PllMul::Mul125,
            fracn: None,
            divp: Some(PllDiv::Div2),
            divq: Some(PllDiv::Div2),
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div1;
        config.rcc.apb2_pre = APBPrescaler::Div1;
        config.rcc.apb3_pre = APBPrescaler::Div1;
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.voltage_scale = VoltageScale::Scale0;
    }

    #[cfg(feature = "stm32n657x0")]
    {
        // The Nucleo has an external SMPS. 800 MHz for the CPU, 400 MHz for the buses.
        config.rcc.supply_config = SupplyConfig::External;
        config.rcc.pll1 = Some(Pll::Oscillator {
            source: Pllsel::Hsi,
            divm: Plldivm::Div4,
            fractional: 0,
            divn: 50,
            divp1: Pllpdiv::Div1,
            divp2: Pllpdiv::Div1,
        });
        let ic = |divider| {
            Some(IcConfig {
                source: Icsel::Pll1,
                divider,
            })
        };
        config.rcc.ic1 = ic(Icint::Div1);
        config.rcc.ic2 = ic(Icint::Div2);
        config.rcc.ic6 = ic(Icint::Div2);
        config.rcc.ic11 = ic(Icint::Div2);
        config.rcc.cpu = CpuClk::Ic1;
        config.rcc.sys = SysClk::Ic2;
    }

    #[cfg(feature = "stm32h5f5j-dk")]
    {
        config.rcc.hsi = None;
        config.rcc.hsi48 = Some(Default::default()); // needed for RNG
        config.rcc.hse = Some(Hse {
            freq: Hertz(48_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div12,
            mul: PllMul::Mul125,
            fracn: None,
            divp: Some(PllDiv::Div2),
            divq: Some(PllDiv::Div2),
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::Div1;
        config.rcc.apb1_pre = APBPrescaler::Div1;
        config.rcc.apb2_pre = APBPrescaler::Div1;
        config.rcc.apb3_pre = APBPrescaler::Div1;
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.voltage_scale = VoltageScale::Scale0;
        config.rcc.mux.otghssel = mux::Otghssel::HseDiv2; // 24 MHz OTG_HS PHY reference
    }

    #[cfg(feature = "stm32g491re")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(24_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div6,
            mul: PllMul::Mul85,
            divp: None,
            divq: Some(PllQDiv::Div8), // 42.5 Mhz for fdcan.
            divr: Some(PllRDiv::Div2), // Main system clock at 170 MHz
        });
        config.rcc.mux.adc12sel = mux::Adcsel::Sys;
        config.rcc.mux.fdcansel = mux::Fdcansel::Pll1Q;
        config.rcc.sys = Sysclk::Pll1R;
    }

    #[cfg(any(feature = "stm32h755zi", feature = "stm32h753zi"))]
    {
        config.rcc.hsi = Some(HSIPrescaler::Div1);
        config.rcc.csi = true;
        config.rcc.hsi48 = Some(Default::default()); // needed for RNG
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul50,
            fracn: None,
            divp: Some(PllDiv::Div2),
            divq: Some(PllDiv::Div8), // SPI1 cksel defaults to pll1_q
            divr: None,
        });
        config.rcc.pll2 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul50,
            fracn: None,
            divp: Some(PllDiv::Div8), // 100mhz
            divq: None,
            divr: None,
        });
        config.rcc.sys = Sysclk::Pll1P; // 400 Mhz
        config.rcc.ahb_pre = AHBPrescaler::Div2; // 200 Mhz
        config.rcc.apb1_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.apb2_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.apb3_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.apb4_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.voltage_scale = VoltageScale::Scale1;
        config.rcc.mux.adcsel = mux::Adcsel::Pll2P;
        #[cfg(any(feature = "stm32h755zi"))]
        {
            config.rcc.supply_config = SupplyConfig::DirectSMPS;
        }
    }

    #[cfg(feature = "stm32h723zg")]
    {
        config.rcc.hsi = Some(HSIPrescaler::Div1);
        config.rcc.csi = true;
        config.rcc.hsi48 = Some(Default::default()); // needed for RNG
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul50,
            fracn: None,
            divp: Some(PllDiv::Div2),
            divq: Some(PllDiv::Div8), // SPI1 cksel defaults to pll1_q
            divr: None,
        });
        config.rcc.pll2 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul50,
            fracn: None,
            divp: Some(PllDiv::Div8), // 100mhz
            divq: None,
            divr: None,
        });
        config.rcc.sys = Sysclk::Pll1P; // 400 Mhz
        config.rcc.ahb_pre = AHBPrescaler::Div2; // 200 Mhz
        config.rcc.apb1_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.apb2_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.apb3_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.apb4_pre = APBPrescaler::Div2; // 100 Mhz
        config.rcc.voltage_scale = VoltageScale::Scale1;
        config.rcc.mux.adcsel = mux::Adcsel::Pll2P;
    }

    #[cfg(any(feature = "stm32h7a3zi"))]
    {
        config.rcc.hsi = Some(HSIPrescaler::Div1);
        config.rcc.csi = true;
        config.rcc.hsi48 = Some(Default::default()); // needed for RNG
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul35,
            fracn: None,
            divp: Some(PllDiv::Div2), // 280 Mhz
            divq: Some(PllDiv::Div8), // SPI1 cksel defaults to pll1_q
            divr: None,
        });
        config.rcc.pll2 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul35,
            fracn: None,
            divp: Some(PllDiv::Div8), // 70 Mhz
            divq: None,
            divr: None,
        });
        config.rcc.sys = Sysclk::Pll1P; // 280 Mhz
        config.rcc.ahb_pre = AHBPrescaler::Div1; // 280 Mhz
        config.rcc.apb1_pre = APBPrescaler::Div2; // 140 Mhz
        config.rcc.apb2_pre = APBPrescaler::Div2; // 140 Mhz
        config.rcc.apb3_pre = APBPrescaler::Div2; // 140 Mhz
        config.rcc.apb4_pre = APBPrescaler::Div2; // 140 Mhz
        config.rcc.voltage_scale = VoltageScale::Scale0;
        config.rcc.mux.adcsel = mux::Adcsel::Pll2P;
    }

    #[cfg(any(feature = "stm32l496zg", feature = "stm32l4a6zg", feature = "stm32l4r5zi"))]
    {
        config.rcc.sys = Sysclk::Pll1R;
        config.rcc.hsi = true;
        config.rcc.pll = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul18,
            divp: None,
            divq: Some(PllQDiv::Div6), // 48Mhz (16 / 1 * 18 / 6)
            divr: Some(PllRDiv::Div4), // sysclk 72Mhz clock (16 / 1 * 18 / 4)
        });
        config.rcc.mux.adcsel = mux::Adcsel::Sys;
    }

    #[cfg(feature = "stm32wl55jc")]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(32_000_000),
            mode: HseMode::Bypass,
            prescaler: HsePrescaler::Div1,
        });
        config.rcc.sys = Sysclk::Pll1R;
        config.rcc.pll = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div2,
            mul: PllMul::Mul6,
            divp: None,
            divq: Some(PllQDiv::Div2), // PLL1_Q clock (32 / 2 * 6 / 2), used for RNG
            divr: Some(PllRDiv::Div2), // sysclk 48Mhz clock (32 / 2 * 6 / 2)
        });
        config.rcc.mux.adcsel = mux::Adcsel::Sys;
    }

    #[cfg(any(feature = "stm32l552ze"))]
    {
        config.rcc.hsi = true;
        config.rcc.sys = Sysclk::Pll1R;
        config.rcc.pll = Some(Pll {
            // 110Mhz clock (16 / 4 * 55 / 2)
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div4,
            mul: PllMul::Mul55,
            divp: None,
            divq: None,
            divr: Some(PllRDiv::Div2),
        });
        config.rcc.mux.adcsel = mux::Adcsel::Sys;
    }

    #[cfg(any(feature = "stm32u585ai", feature = "stm32u5a5zj"))]
    {
        config.rcc.hsi = true;
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hsi, // 16 MHz
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul10,
            fracn: None,
            divp: None,
            divq: None,
            divr: Some(PllDiv::Div1), // 160 MHz
        });
        config.rcc.sys = Sysclk::Pll1R;
        config.rcc.voltage_range = VoltageScale::Range1;
        config.rcc.hsi48 = Some(Hsi48Config { sync_from_usb: true }); // needed for USB
    }

    #[cfg(feature = "stm32wba52cg")]
    {
        config.rcc.sys = Sysclk::Hsi;
        config.rcc.ahb5_pre = AHB5Prescaler::Div1;
        config.rcc.mux.rngsel = mux::Rngsel::Hsi;
    }

    #[cfg(feature = "stm32wba65ri")]
    {
        config.rcc.sys = Sysclk::Hsi;
        config.rcc.ahb5_pre = AHB5Prescaler::Div1;
        config.rcc.mux.rngsel = mux::Rngsel::Hsi;
        config.rcc.mux.sai1sel = mux::Sai1sel::Hsi;
    }

    #[cfg(feature = "stm32l073rz")]
    {
        config.rcc.hsi = true;
        config.rcc.pll = Some(Pll {
            source: PllSource::Hsi,
            mul: PllMul::Mul4,
            div: PllDiv::Div2, // 32Mhz clock (16 * 4 / 2)
        });
        config.rcc.sys = Sysclk::Pll1R;
    }

    #[cfg(any(feature = "stm32l152re"))]
    {
        config.rcc.hsi = true;
        config.rcc.pll = Some(Pll {
            source: PllSource::Hsi,
            mul: PllMul::Mul4,
            div: PllDiv::Div2, // 32Mhz clock (16 * 4 / 2)
        });
        config.rcc.sys = Sysclk::Pll1R;
    }
    #[cfg(any(feature = "stm32h7s3l8"))]
    {
        config.rcc.hse = Some(Hse {
            freq: Hertz(24_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div3,
            mul: PllMul::Mul150,
            fracn: None,
            divp: Some(PllDiv::Div2),  // 600Mhz
            divq: Some(PllDiv::Div25), // 48Mhz
            divr: None,
            divs: None,
            divt: None,
        });
        config.rcc.sys = Sysclk::Pll1P; // 600 Mhz
        config.rcc.ahb_pre = AHBPrescaler::Div2; // 300 Mhz
        config.rcc.apb1_pre = APBPrescaler::Div2; // 150 Mhz
        config.rcc.apb2_pre = APBPrescaler::Div2; // 150 Mhz
        config.rcc.apb4_pre = APBPrescaler::Div2; // 150 Mhz
        config.rcc.apb5_pre = APBPrescaler::Div2; // 150 Mhz
        config.rcc.voltage_scale = VoltageScale::High;
        config.rcc.mux.spi1sel = mux::Spi123sel::Pll1Q;
        config.rcc.mux.adcsel = mux::Adcsel::Per;
    }
    #[cfg(any(feature = "stm32u083rc"))]
    {
        config.rcc.hsi = true;
        config.rcc.pll = Some(Pll {
            source: PllSource::Hsi, // 16 MHz
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul7,
            divp: None,
            divq: None,
            divr: Some(PllRDiv::Div2), // 56 MHz
        });
        config.rcc.sys = Sysclk::Pll1R;
        config.rcc.hsi48 = Some(Hsi48Config { sync_from_usb: true }); // needed for USB
        config.rcc.mux.clk48sel = mux::Clk48sel::Hsi48; // USB uses ICLK
    }

    config
}

#[allow(unused)]
pub fn init() -> embassy_stm32::Peripherals {
    init_with_config(config())
}

#[allow(unused)]
pub fn init_with_config(config: Config) -> embassy_stm32::Peripherals {
    #[cfg(feature = "stm32n657x0")]
    {
        // The boot ROM leaves the interrupts disabled. With the caches on, the tests also cover
        // the drivers' D-cache maintenance.
        let mut cp = defmt::unwrap!(cortex_m::Peripherals::take());
        cp.SCB.enable_icache();
        cp.SCB.enable_dcache(&mut cp.CPUID);
        unsafe { cortex_m::interrupt::enable() };
    }

    #[cfg(any(feature = "stm32wl55jc", feature = "stm32h755zi"))]
    {
        // Not in shared memory, but we're not running the second core, so it's fine
        static SHARED_DATA: core::mem::MaybeUninit<embassy_stm32::SharedData> = core::mem::MaybeUninit::uninit();
        embassy_stm32::init_primary(config, &SHARED_DATA)
    }

    #[cfg(not(any(feature = "stm32wl55jc", feature = "stm32h755zi")))]
    embassy_stm32::init(config)
}
