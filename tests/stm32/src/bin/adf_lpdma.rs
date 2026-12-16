// required-features: adf
#![no_std]
#![no_main]
#[path = "../common.rs"]
mod common;

use common::*;
use defmt::assert;
use embassy_executor::Spawner;
use embassy_stm32::dma::RingBufferTableSlot;
use embassy_stm32::rcc::mux;
#[cfg(feature = "stop")]
use embassy_stm32::rcc::{PowerMode, WakeGuard};
use embassy_stm32::{adf, bind_interrupts, dma, peripherals};
use embassy_time::{Duration, with_timeout};

/// ADF capture ring buffer. LPDMA1 can only access SRAM4, so both this buffer
/// and the LPDMA transfer descriptor (placed there by embassy-stm32) have to
/// live in the `.sram4` section that the generated `memory.x` maps to SRAM4.
#[unsafe(link_section = ".sram4")]
static mut DMA_BUF: [u32; 512] = [0; 512];
#[unsafe(link_section = ".sram4")]
static mut SLOT: RingBufferTableSlot = RingBufferTableSlot::new();

bind_interrupts!(struct Irqs {
    ADF1 => adf::InterruptHandler<peripherals::ADF1>;
    LPDMA1_CHANNEL0 => dma::InterruptHandler<peripherals::LPDMA1_CH0>;
});

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let mut config = config();
    config.rcc.mux.adf1sel = mux::Adfsel::Msik;
    let p = init_with_config(config);
    info!("Hello World!");

    // Keep the chip out of Stop mode while capturing: embassy does not set
    // the SRDAMR autonomous-enable bits of ADF1/LPDMA1, so a sleeping CPU
    // would stall the transfer instead of letting it run through Stop.
    #[cfg(feature = "stop")]
    let _guard = WakeGuard::new(PowerMode::Sleep);

    let mut adf_config = adf::Config::default();
    adf_config.clock.procdiv = 0;
    adf_config.clock.cckdiv = embassy_stm32::pac::adf::vals::Cckdiv::Div2;
    adf_config.sitf.mode = embassy_stm32::pac::adf::vals::Sitfmod::MasterSpi;

    let dma_buf = unsafe { &mut *core::ptr::addr_of_mut!(DMA_BUF) };
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(SLOT) };
    let mut mic = adf::Adf::new(p.ADF1, adf_config, p.PE9, p.PE10, p.LPDMA1_CH0, Irqs, dma_buf, slot);
    mic.start();

    // The filter produces samples from whatever the (unconnected) data pin
    // picks up, so no microphone is needed. Before the descriptor tables were
    // placed in SRAM4 this hard faulted with ULEF set in LPDMA_C0SR; a stalled
    // transfer (or a missing LPDMA interrupt, which would defer every read to
    // the timeout below) trips the timeout instead. Both are test failures.
    let mut buf = [0u32; 32];
    for _ in 0..4 {
        let res = with_timeout(Duration::from_millis(500), mic.read_raw(&mut buf)).await;
        assert!(matches!(res, Ok(Ok(()))), "LPDMA ringbuffer read failed: {:?}", res);
    }
    info!("adf over lpdma ok");
    info!("Test OK");
    cortex_m::asm::bkpt();
}
