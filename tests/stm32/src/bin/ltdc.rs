#![no_std]
#![no_main]
// required-features: ltdc

//! DMA2D and LTDC: a DMA2D fill of an RGB888 region, the LTDC frame rate, and `set_buffer`
//! after `wait_line`. With `stop`, an enabled LTDC keeps the chip out of Stop, where the pixel
//! clock stops.

#[path = "../common.rs"]
mod common;

use common::*;
use defmt::{assert, assert_eq};
use embassy_executor::Spawner;
use embassy_stm32::dma2d::{self, Buffer2D, Dma2d};
use embassy_stm32::ltdc::{self, Ltdc, LtdcConfiguration, LtdcLayer, LtdcLayerConfig, PolarityActive, PolarityEdge};
use embassy_stm32::{bind_interrupts, peripherals};
use embassy_time::{Duration, Instant, Timer, with_timeout};

teleprobe_meta::timeout!(60);

bind_interrupts!(struct Irqs {
    LCD => ltdc::InterruptHandler<peripherals::LTDC>;
    DMA2D => dma2d::InterruptHandler<peripherals::DMA2D>;
});

/// A small RGB888 image, shown in the top-left corner of the panel.
const W: u16 = 16;
const H: u16 = 8;
static mut PIXELS: [u8; W as usize * H as usize * 3] = [0; W as usize * H as usize * 3];

/// The STM32H5F5J-DK panel: 480x272, 9.675 MHz pixel clock.
const PANEL: LtdcConfiguration = LtdcConfiguration {
    active_width: 480,
    active_height: 272,
    h_back_porch: 43,
    h_front_porch: 0,
    v_back_porch: 7,
    v_front_porch: 8,
    h_sync: 4,
    v_sync: 4,
    h_sync_polarity: PolarityActive::ActiveLow,
    v_sync_polarity: PolarityActive::ActiveLow,
    data_enable_polarity: PolarityActive::ActiveLow,
    pixel_clock_polarity: PolarityEdge::FallingEdge,
};
const PIXEL_CLOCK_HZ: u64 = 9_675_000;

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let mut config = config();
    {
        use embassy_stm32::rcc::*;
        config.rcc.pll2 = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div40,
            mul: PllMul::Mul129,
            fracn: None,
            divp: None,
            divq: None,
            divr: Some(PllDiv::Div16),
        });
        config.rcc.mux.ltdcsel = mux::Ltdcsel::Pll2R;
    }
    let p = init_with_config(config);

    // DMA2D: fill a region of an RGB888 buffer. Pixels are 3 bytes, blue first.
    let pixels = unsafe { &mut *core::ptr::addr_of_mut!(PIXELS) };
    let buf = Buffer2D::new(pixels.as_mut_ptr(), dma2d::PixelFormat::Rgb888, W, W, H);
    let mut dma2d = Dma2d::new(p.DMA2D, Irqs);
    unwrap!(dma2d.fill(&buf.region(0, 0, W, H), 0x00_20_40_60).await);
    unwrap!(dma2d.fill(&buf.region(5, 3, 4, 2), 0x00_ff_80_01).await);
    for y in 0..H {
        for x in 0..W {
            let i = (y as usize * W as usize + x as usize) * 3;
            let expected = if (5..9).contains(&x) && (3..5).contains(&y) {
                [0x01, 0x80, 0xff]
            } else {
                [0x60, 0x40, 0x20]
            };
            assert_eq!(pixels[i..i + 3], expected, "pixel ({}, {})", x, y);
        }
    }
    info!("DMA2D RGB888 fill OK");

    let mut ltdc = Ltdc::<_, ltdc::Rgb888>::new_with_pins(
        p.LTDC, p.PJ9, p.PJ10, p.PJ11, p.PF6, // CLK, HSYNC, VSYNC, DE
        p.PK11, p.PI11, p.PK13, p.PK12, p.PD3, p.PE11, p.PF13, p.PD4, // B0..B7
        p.PK15, p.PE3, p.PJ4, p.PE4, p.PB10, p.PF14, p.PJ15, p.PB7, // G0..G7
        p.PI5, p.PJ8, p.PD0, p.PB2, p.PD9, p.PD8, p.PD11, p.PH9, // R0..R7
        Irqs,
    );
    ltdc.init(&PANEL);
    ltdc.init_layer(
        &LtdcLayerConfig {
            pixel_format: ltdc::PixelFormat::Rgb888,
            layer: LtdcLayer::Layer1,
            window_x0: 0,
            window_x1: W,
            window_y0: 0,
            window_y1: H,
        },
        None,
    );
    unwrap!(ltdc.set_buffer(LtdcLayer::Layer1, pixels.as_ptr() as *const ()).await);

    #[cfg(feature = "stop")]
    assert!(allowed_power_mode() == embassy_stm32::rcc::PowerMode::Sleep);

    // The frame rate: one line interrupt per frame.
    const FRAMES: u64 = 32;
    let total = (PANEL.active_width + PANEL.h_back_porch + PANEL.h_front_porch + PANEL.h_sync) as u64
        * (PANEL.active_height + PANEL.v_back_porch + PANEL.v_front_porch + PANEL.v_sync) as u64;
    let expected_us = FRAMES * total * 1_000_000 / PIXEL_CLOCK_HZ;
    unwrap!(with_timeout(Duration::from_millis(100), ltdc.wait_line(0)).await);
    let start = Instant::now();
    for _ in 0..FRAMES {
        unwrap!(with_timeout(Duration::from_millis(100), ltdc.wait_line(0)).await);
    }
    let elapsed_us = start.elapsed().as_micros();
    info!("{} frames in {} us, expected {} us", FRAMES, elapsed_us, expected_us);
    assert!(elapsed_us.abs_diff(expected_us) < expected_us / 100);

    // The line interrupt is one-shot: a frame later, `set_buffer` still waits for the reload.
    ltdc.wait_line(100).await;
    Timer::after_millis(50).await;
    unwrap!(ltdc.set_buffer(LtdcLayer::Layer1, pixels.as_ptr() as *const ()).await);

    ltdc.disable();
    #[cfg(feature = "stop")]
    assert!(allowed_power_mode() != embassy_stm32::rcc::PowerMode::Sleep);

    info!("Test OK");
    cortex_m::asm::bkpt();
}

#[cfg(feature = "stop")]
fn allowed_power_mode() -> embassy_stm32::rcc::PowerMode {
    critical_section::with(embassy_stm32::rcc::allowed_power_mode)
}
