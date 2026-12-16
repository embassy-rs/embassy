//! ADC with DMA ring buffer triggered by timer
//!
//! This example demonstrates periodic ADC sampling using a timer trigger and DMA ring buffer.
//! The timer generates regular ADC conversions at a controlled rate, and DMA automatically
//! stores the samples in a circular buffer for efficient data acquisition.
//!
//! Hardware setup:
//! - PA0: ADC input (connect to analog signal)
//! - Internal VrefInt and Temperature sensors also monitored

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::adc::{Adc, AdcChannel as _, Clock, Config, Exten, Prescaler, RegularAdcTrigger, SampleTime};
use embassy_stm32::dma::RingBufferTableSlot;
use embassy_stm32::peripherals::DMA1_CH1;
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::complementary_pwm::{ComplementaryPwm, Mms2};
use embassy_stm32::timer::low_level::CountingMode;
use embassy_stm32::triggers::TIM1_TRGO2;
use embassy_stm32::{bind_interrupts, dma};
use panic_probe as _;

bind_interrupts!(struct Irqs {
    DMA1_CHANNEL1 => dma::InterruptHandler<DMA1_CH1>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let config = Default::default();
    let mut p = embassy_stm32::init(config);

    info!("ADC Ring Buffer with Timer Trigger example for STM32G0");

    // Configure TIM1 to generate TRGO2 events at 10 Hz
    // This will trigger ADC conversions periodically
    let tim1 = p.TIM1;
    let mut pwm = ComplementaryPwm::new(
        tim1,
        None,          // CH1
        None,          // CH1N
        None,          // CH2
        None,          // CH2N
        None,          // CH3
        None,          // CH3N
        None,          // CH4
        None,          // CH4N
        Hertz::hz(10), // 10 Hz trigger rate
        CountingMode::EdgeAlignedUp,
    );

    // Configure TRGO2 to trigger on update event
    pwm.set_mms2(Mms2::Update);

    // Configure ADC with DMA ring buffer
    let mut adc_config = Config::default();
    adc_config.clock = Clock::Async(Prescaler::Div1);
    let mut adc = Adc::new_blocking(p.ADC1, adc_config);

    // Setup channels to measure
    let mut vrefint = adc.enable_vrefint();
    let mut temperature = adc.enable_temperature();

    let sequence = [
        (vrefint.reborrow_adc(), SampleTime::Cycles79_5),
        (temperature.reborrow_adc(), SampleTime::Cycles79_5),
        (p.PA0.reborrow_adc(), SampleTime::Cycles79_5),
    ]
    .into_iter();

    // DMA buffer - using double size allows reading one half while DMA fills the other
    // Buffer holds continuous samples
    let mut dma_buf = [0u16; 12]; // 4 complete samples (3 channels each)
    let mut slot = RingBufferTableSlot::new();

    // Create ring-buffered ADC with timer trigger
    let mut ring_buffered_adc = adc.into_ring_buffered(
        p.DMA1_CH1,
        &mut dma_buf,
        &mut slot,
        Irqs,
        sequence,
        Some(RegularAdcTrigger::from(TIM1_TRGO2, Exten::RisingEdge)), // Timer 1 TRGO2 as trigger source and Trigger on rising edge (can also use FallingEdge or BothEdges)
    );

    // Start ADC conversions and DMA transfer
    ring_buffered_adc.start();

    info!("ADC configured with TIM1 trigger at 10 Hz");
    info!("Reading 3 channels: VrefInt, Temperature, PA0");

    // Buffer to read samples - must be half the size of dma_buf
    let mut data = [0u16; 6]; // 2 complete samples

    loop {
        match ring_buffered_adc.read(&mut data).await {
            Ok(remaining) => {
                // Data contains interleaved samples: [vref0, temp0, pa0_0, vref1, temp1, pa0_1]
                info!("Sample 1: VrefInt={}, Temp={}, PA0={}", data[0], data[1], data[2]);
                info!("Sample 2: VrefInt={}, Temp={}, PA0={}", data[3], data[4], data[5]);
                info!("Remaining samples in buffer: {}", remaining);

                // Convert VrefInt to millivolts (example calculation)
                let vdda_mv = (3300 * 1210) / data[0] as u32; // Assuming VREFINT_CAL = 1210
                info!("Estimated VDDA: {} mV", vdda_mv);
            }
            Err(e) => {
                error!("DMA error: {:?}", e);
                ring_buffered_adc.clear();
            }
        }
    }
}
