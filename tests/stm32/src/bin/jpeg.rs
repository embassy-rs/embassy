// required-features: jpeg
#![no_std]
#![no_main]

#[path = "../common.rs"]
mod common;

use common::*;
use embassy_executor::Spawner;
use embassy_stm32::jpeg::{ChromaSubsampling, ColorSpace, EncodeConfig, Jpeg};

const WIDTH: usize = 64;
const HEIGHT: usize = 32;

#[repr(align(4))]
struct Aligned<const N: usize>([u8; N]);

/// A gradient with noise, more or less of it depending on `seed`. The more, the more data the codec
/// has left for the DMA at the end.
fn draw(picture: &mut [u8], seed: u32) {
    let mut noise = seed.wrapping_mul(0x9e37_79b9) | 1;
    for (i, pixel) in picture.iter_mut().enumerate() {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let gradient = (i as u8 / 2).wrapping_add(seed as u8);
        *pixel = gradient ^ ((noise >> 11) as u8 & (0xff >> (seed % 8)));
    }
}

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let p: embassy_stm32::Peripherals = init();

    let in_dma = peri!(p, JPEG_IN_DMA);
    let out_dma = peri!(p, JPEG_OUT_DMA);
    let mut jpeg = Jpeg::new(p.JPEG, in_dma, out_dma, irqs!(JPEG));

    let config = EncodeConfig {
        width: WIDTH as u16,
        height: HEIGHT as u16,
        color_space: ColorSpace::Grayscale,
        subsampling: ChromaSubsampling::S444,
        quality: 75,
    };

    let mut picture = Aligned([0; WIDTH * HEIGHT]);
    let mut by_cpu = Aligned([0; 2048]);
    let mut by_dma = Aligned([0; 2048]);

    // Encoding with DMA gives what encoding with the CPU does, up to the last byte: the end is what
    // the DMA leaves in the output FIFO. Many pictures, as losing some of it depends on the timing.
    for seed in 0..500 {
        draw(&mut picture.0, seed);
        by_cpu.0.fill(0x55);
        by_dma.0.fill(0xaa);

        let cpu_len = defmt::unwrap!(jpeg.encode_blocking(&picture.0, &config, &mut by_cpu.0));
        let dma_len = defmt::unwrap!(jpeg.encode(&picture.0, &config, &mut by_dma.0).await);

        defmt::assert!(by_cpu.0[..2] == [0xff, 0xd8]);
        defmt::assert!(by_cpu.0[cpu_len - 2..cpu_len] == [0xff, 0xd9]);
        defmt::assert_eq!(dma_len, cpu_len, "picture {}", seed);
        defmt::assert!(by_dma.0[..dma_len] == by_cpu.0[..cpu_len], "picture {}", seed);
    }

    info!("Test OK");
    cortex_m::asm::bkpt();
}
