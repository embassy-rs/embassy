#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::adc::{Adc, AdcChannel, SampleTime};
use embassy_stm32::dma::RingBufferTableSlot;
use embassy_stm32::{Config, adc, bind_interrupts, dma, peripherals};
use panic_probe as _;

const DMA_BUF_LEN: usize = 512;

bind_interrupts!(struct Irqs {
    DMA1_CHANNEL1 => dma::InterruptHandler<peripherals::DMA1_CH1>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    info!("Hello World!");

    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
        config.rcc.mux.adcsel = mux::Adcsel::Sys;
    }
    let mut p = embassy_stm32::init(config);

    let adc = Adc::new_blocking(p.ADC1, adc::Config::default());
    let mut adc_dma_buf = [0u16; DMA_BUF_LEN];
    let mut slot = RingBufferTableSlot::new();
    let mut measurements = [0u16; DMA_BUF_LEN / 2];
    let mut ring_buffered_adc = adc.into_ring_buffered(
        p.DMA1_CH1,
        &mut adc_dma_buf,
        &mut slot,
        Irqs,
        [
            (p.PA0.reborrow_adc(), SampleTime::Cycles640_5),
            (p.PA1.reborrow_adc(), SampleTime::Cycles640_5),
        ]
        .into_iter(),
        None,
    );

    info!("starting measurement loop");
    loop {
        match ring_buffered_adc.read(&mut measurements).await {
            Ok(_) => {
                //note: originally there was a print here showing all the samples,
                //but even that takes too much time and would cause adc overruns
                info!("adc1 first 10 samples: {}", measurements[0..10]);
            }
            Err(e) => {
                warn!("Error: {:?}", e);
            }
        }
    }
}
