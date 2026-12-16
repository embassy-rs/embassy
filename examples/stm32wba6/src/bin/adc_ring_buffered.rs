//! ADC Ring Buffered Example - True Circular DMA for ADC4 Internal Channels
//!
//! This example demonstrates continuous ADC sampling using circular DMA with
//! GPDMA linked-list mode. The ADC continuously samples internal channels
//! (VREFINT, VCORE, Temperature) with maximum quality settings.
//!
//! Temperature is calculated using factory calibration values (TS_CAL1, TS_CAL2)
//! from the DESIG peripheral for accurate readings.
//!
//! Sample rate calculation (48 MHz ADC clock):
//! - CYCLES79_5 sample time + 12.5 conversion = 92 cycles per raw sample
//! - Samples256 averaging: 256 × 92 = 23,552 cycles per averaged result
//! - 3 channels: 23,552 × 3 = 70,656 cycles per complete set
//! - Rate: 48 MHz / 70,656 ≈ 679 sets/sec
//!
//! Using longest available sample time (1.66 µs) and maximum averaging for
//! excellent accuracy on internal channels (VREFINT, Temperature).

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_stm32::adc::{
    Adc, AdcChannel, Calibration, Config as AdcConfig, OversamplingRatio, Resolution, RingBufferedAdc, SampleTime,
};
use embassy_stm32::dma::RingBufferTableSlot;
use embassy_stm32::peripherals::GPDMA1_CH1;
use embassy_stm32::{Config, bind_interrupts, dma};
use panic_probe as _;

// DMA buffer size - must be large enough to prevent overruns
// Buffer holds: [vrefint, vcore, temp, vrefint, vcore, temp, ...]
// Size should be a multiple of number of channels (3) and large enough for processing
const DMA_BUF_LEN: usize = 3 * 256; // 256 samples per channel

bind_interrupts!(struct Irqs {
    GPDMA1_CHANNEL1 => dma::InterruptHandler<GPDMA1_CH1>;
});

#[embassy_executor::main]
async fn main(_spawner: embassy_executor::Spawner) {
    // Configure RCC with PLL1 - required for ADC4 clock
    let config = Config::default();
    let p = embassy_stm32::init(config);

    info!("STM32WBA6 ADC4 Ring Buffered Example - Circular DMA with Calibrated Temperature");

    // Read factory calibration values
    let calibration = Calibration::read();
    info!(
        "Calibration values: TS_CAL1={} (30C), TS_CAL2={} (130C), VREFINT_CAL={}",
        calibration.ts_cal1, calibration.ts_cal2, calibration.vrefint_cal
    );

    // Initialize ADC4 with appropriate settings
    // Maximum averaging (Samples256) with longest sample time for best accuracy
    let mut adc_config = AdcConfig::default();
    adc_config.resolution = Some(Resolution::Bits12);
    adc_config.averaging = Some(OversamplingRatio::X256);
    let mut adc = Adc::new_blocking(p.ADC4, adc_config);

    let max_count = adc.resolution().max_count();

    // Enable internal channels
    let mut vrefint = adc.enable_vrefint();
    let mut temperature = adc.enable_temperature();
    let mut vcore = adc.enable_vddcore();

    // Degrade to AnyAdcChannel for use with DMA
    // IMPORTANT: Order matters for ADC4 - must be ascending channel numbers
    // VrefInt: Channel 0, VCORE: Channel 12, Temperature: Channel 13
    info!("Internal channels enabled, setting up ring buffer...");

    // Create DMA buffer - must be static for ring-buffered operation
    static mut DMA_BUF: [u16; DMA_BUF_LEN] = [0u16; DMA_BUF_LEN];
    static mut SLOT: RingBufferTableSlot = RingBufferTableSlot::new();

    // Create the ring-buffered ADC with continuous mode
    // Channels must be in ascending order for ADC4
    // CYCLES79_5 (1.66 µs) - longest available sample time for internal channels
    let mut ring_adc: RingBufferedAdc<_> = adc.into_ring_buffered(
        p.GPDMA1_CH1,
        unsafe { &mut *core::ptr::addr_of_mut!(DMA_BUF) },
        unsafe { &mut *core::ptr::addr_of_mut!(SLOT) },
        Irqs,
        [
            (vrefint.reborrow_adc(), SampleTime::Cycles79_5), // Channel 0 - VREFINT
            (vcore.reborrow_adc(), SampleTime::Cycles79_5),   // Channel 12 - VCORE
            (temperature.reborrow_adc(), SampleTime::Cycles79_5), // Channel 13 - Temperature
        ]
        .into_iter(),
        None,
    );

    info!("Ring buffer configured, starting continuous sampling...");

    // Read buffer - must be half the size of DMA buffer
    let mut measurements = [0u16; DMA_BUF_LEN / 2];

    // Track iterations and accumulated values for periodic logging
    let mut iteration_count: u32 = 0;
    let mut accumulated_vrefint: u32 = 0;
    let mut accumulated_vcore: u32 = 0;
    let mut accumulated_temp: u32 = 0;
    let mut total_samples: u32 = 0;

    // Log every N iterations (~1 second at ~679 samples/sec)
    // Half buffer = 128 sample sets, 679/128 ≈ 5.3 reads/sec
    const LOG_INTERVAL: u32 = 5;

    loop {
        // Read from ring buffer - this will return when half buffer is filled
        // IMPORTANT: Read continuously without delay to prevent overruns
        match ring_adc.read(&mut measurements).await {
            Ok(_) => {
                // Process measurements - they come in channel order repeated:
                // [vrefint, vcore, temp, vrefint, vcore, temp, ...]
                let num_samples = measurements.len() / 3;

                // Accumulate samples for each channel
                for i in 0..num_samples {
                    accumulated_vrefint += measurements[i * 3] as u32;
                    accumulated_vcore += measurements[i * 3 + 1] as u32;
                    accumulated_temp += measurements[i * 3 + 2] as u32;
                }
                total_samples += num_samples as u32;

                iteration_count += 1;

                // Log periodically to avoid flooding output
                if iteration_count >= LOG_INTERVAL {
                    let vrefint_avg = accumulated_vrefint / total_samples;
                    let vcore_avg = accumulated_vcore / total_samples;
                    let temp_avg = accumulated_temp / total_samples;

                    // Calculate actual VDDA and convert readings to millivolts
                    let vdda_mv = calibration.calculate_vdda_mv(vrefint_avg);
                    let vcore_mv = (vdda_mv * vcore_avg) / max_count;

                    // Convert temperature using factory calibration with VDDA compensation
                    let temp_mc = calibration.convert_to_millicelsius(temp_avg, vrefint_avg);
                    let temp_c = temp_mc / 1000;
                    let temp_frac = (temp_mc % 1000).unsigned_abs();

                    info!(
                        "Averaged {} samples: VDDA={} mV | VCORE={} mV | Temp={}.{:03} C",
                        total_samples, vdda_mv, vcore_mv, temp_c, temp_frac
                    );

                    // Reset accumulators
                    iteration_count = 0;
                    accumulated_vrefint = 0;
                    accumulated_vcore = 0;
                    accumulated_temp = 0;
                    total_samples = 0;
                }
            }
            Err(_e) => {
                warn!("DMA overrun error - consider increasing buffer size or reducing sample rate");
                // Reset accumulators on error
                iteration_count = 0;
                accumulated_vrefint = 0;
                accumulated_vcore = 0;
                accumulated_temp = 0;
                total_samples = 0;
            }
        }
    }
}
