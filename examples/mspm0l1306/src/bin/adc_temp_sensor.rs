//! Example of reading the internal temperature sensor of the MSPM0L1306.
//!
//! Reads the factory calibration constant, samples the sensor and converts the result to degrees
//! Celsius and Fahrenheit, using plain floating point math on the CPU.

#![no_std]
#![no_main]

use core::num::NonZeroU16;

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_mspm0::adc::{self, Adc, Conversion, TempSenseInstance};
use embassy_mspm0::factoryregion::read_temp_calibration_constant;
use embassy_mspm0::{bind_interrupts, peripherals};
use embassy_time::Timer;
use panic_probe as _;

bind_interrupts!(struct Irqs {
    ADC0 => adc::InterruptHandler<peripherals::ADC0>;
});

// Temperature sensor parameters from the MSPM0L130x datasheet (SLASEX0D, "Temperature Sensor").
const TEMP_TS_TRIM_C: f32 = 30.0;
// 1 / TSc, where TSc = -1.75 mV/C (typical).
const TEMP_TS_COEF_MV_C: f32 = -571.43;
// Reference voltage of the factory calibration value TEMP_SENSE0. The datasheet says VDD = 3.3 V,
// but the code stored on the parts matches the 1.4 V internal reference, as the MSPM0 TRM states.
const CAL_VREF_VOLTAGE: f32 = 1.4;
// Reference voltage used for sampling here (VRSEL = VDDA). Assumes the board supplies 3.3 V.
const ADC_VREF_VOLTAGE: f32 = 3.3;
const ADC_BIT_RESOLUTION: f32 = 4096.0; // 2^12

#[embassy_executor::main]
async fn main(_spawner: Spawner) -> ! {
    info!("Hello world!");

    let d = embassy_mspm0::init(Default::default());

    // The factory calibration uses a 12.5 us sample time. The ADC sample clock is
    // SYSOSC / 4 = 8 MHz, so 100 cycles give 12.5 us.
    let mut config = adc::Config::default();
    config.sample_period_0 = NonZeroU16::new(100).unwrap();

    let mut adc = Adc::new_async(d.ADC0, Irqs, config);

    // 12-bit ADC code of the temp sensor at 30 C.
    let cal = read_temp_calibration_constant();

    // Vtrim = CAL_VREF * (TEMP_SENSE0 - 0.5) / 2^12
    let vtrim = CAL_VREF_VOLTAGE * (cal as f32 - 0.5) / ADC_BIT_RESOLUTION;
    info!("Factory calibration: {} (Vtrim = {} V)", cal, vtrim);

    loop {
        let adc_result = adc.irq_read(adc.temp_channel(), Conversion::default()).await;

        // Vsample = ADC_VREF * (adcResult - 0.5) / 2^12
        let vsample = ADC_VREF_VOLTAGE * (adc_result as f32 - 0.5) / ADC_BIT_RESOLUTION;

        // TSAMPLE = (1 / TSc) * (Vsample - Vtrim) + TEMP_TS_TRIM_C
        let temp_deg_c = TEMP_TS_COEF_MV_C * (vsample - vtrim) + TEMP_TS_TRIM_C;
        let temp_deg_f = temp_deg_c * 1.8 + 32.0;

        info!("Temperature: {} C, {} F (raw: {})", temp_deg_c, temp_deg_f, adc_result);

        Timer::after_millis(500).await;
    }
}
