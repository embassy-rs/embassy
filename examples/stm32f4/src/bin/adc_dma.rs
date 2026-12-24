#![no_std]
#![no_main]
use cortex_m::singleton;
use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::adc::{Adc, AdcChannel, Config, RingBufferedAdc, SampleTime};
use embassy_stm32::dma::RingBufferTableSlot;
use embassy_stm32::{Peripherals, bind_interrupts, dma, peripherals};
use embassy_time::Instant;
use panic_probe as _;

bind_interrupts!(struct Irqs {
    DMA2_STREAM0 => dma::InterruptHandler<peripherals::DMA2_CH0>;
    DMA2_STREAM2 => dma::InterruptHandler<peripherals::DMA2_CH2>;
});

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());
    spawner.spawn(adc_task(p).unwrap());
}

#[embassy_executor::task]
async fn adc_task(mut p: Peripherals) {
    const ADC_BUF_SIZE: usize = 1024;
    let adc_data: &mut [u16; ADC_BUF_SIZE] = singleton!(ADCDAT : [u16; ADC_BUF_SIZE] = [0u16; ADC_BUF_SIZE]).unwrap();
    let adc_data2: &mut [u16; ADC_BUF_SIZE] = singleton!(ADCDAT2 : [u16; ADC_BUF_SIZE] = [0u16; ADC_BUF_SIZE]).unwrap();
    let slot: &mut RingBufferTableSlot = singleton!(SLOT : RingBufferTableSlot = RingBufferTableSlot::new()).unwrap();
    let slot2: &mut RingBufferTableSlot = singleton!(SLOT2 : RingBufferTableSlot = RingBufferTableSlot::new()).unwrap();

    let adc = Adc::new_blocking(p.ADC1, Config::default());
    let adc2 = Adc::new_blocking(p.ADC2, Config::default());

    let mut adc: RingBufferedAdc<_> = adc.into_ring_buffered(
        p.DMA2_CH0,
        adc_data,
        slot,
        Irqs,
        [
            (p.PA0.reborrow_adc(), SampleTime::Cycles112),
            (p.PA2.reborrow_adc(), SampleTime::Cycles112),
        ]
        .into_iter(),
        None,
    );
    let mut adc2: RingBufferedAdc<_> = adc2.into_ring_buffered(
        p.DMA2_CH2,
        adc_data2,
        slot2,
        Irqs,
        [
            (p.PA1.reborrow_adc(), SampleTime::Cycles112),
            (p.PA3.reborrow_adc(), SampleTime::Cycles112),
        ]
        .into_iter(),
        None,
    );

    // Note that overrun is a big consideration in this implementation. Whatever task is running the adc.read() calls absolutely must circle back around
    // to the adc.read() call before the DMA buffer is wrapped around > 1 time. At this point, the overrun is so significant that the context of
    // what channel is at what index is lost. The buffer must be cleared and reset. This *is* handled here, but allowing this to happen will cause
    // a reduction of performance as each time the buffer is reset, the adc & dma buffer must be restarted.

    // An interrupt executor with a higher priority than other tasks may be a good approach here, allowing this task to wake and read the buffer most
    // frequently.
    let mut tic = Instant::now();
    let mut buffer1 = [0u16; 512];
    let mut buffer2 = [0u16; 512];
    adc.start();
    adc2.start();
    loop {
        match adc.read(&mut buffer1).await {
            Ok(_data) => {
                let toc = Instant::now();
                info!(
                    "\n adc1: {} dt = {}, n = {}",
                    buffer1[0..16],
                    (toc - tic).as_micros(),
                    _data
                );
                tic = toc;
            }
            Err(e) => {
                warn!("Error: {:?}", e);
                buffer1 = [0u16; 512];
                adc.start();
            }
        }

        match adc2.read(&mut buffer2).await {
            Ok(_data) => {
                let toc = Instant::now();
                info!(
                    "\n adc2: {} dt = {}, n = {}",
                    buffer2[0..16],
                    (toc - tic).as_micros(),
                    _data
                );
                tic = toc;
            }
            Err(e) => {
                warn!("Error: {:?}", e);
                buffer2 = [0u16; 512];
                adc2.start();
            }
        }
    }
}
