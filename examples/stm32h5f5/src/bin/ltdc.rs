//! LTDC + DMA2D example on the STM32H5F5J-DK.
//!
//! Drives the board's 480x272 RGB panel from an RGB565 framebuffer in internal SRAM and uses
//! the DMA2D to draw rotating color bars into it.

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::dma2d::{self, Buffer2D, Dma2d};
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::ltdc::{self, Ltdc, LtdcConfiguration, LtdcLayer, LtdcLayerConfig, PolarityActive, PolarityEdge};
use embassy_stm32::time::Hertz;
use embassy_stm32::{Config, bind_interrupts, peripherals};
use embassy_time::Timer;
use panic_probe as _;
use static_cell::ConstStaticCell;

bind_interrupts!(struct Irqs {
    LCD => ltdc::InterruptHandler<peripherals::LTDC>;
    DMA2D => dma2d::InterruptHandler<peripherals::DMA2D>;
});

const WIDTH: u16 = 480;
const HEIGHT: u16 = 272;

static FB: ConstStaticCell<[u16; WIDTH as usize * HEIGHT as usize]> =
    ConstStaticCell::new([0; WIDTH as usize * HEIGHT as usize]);

// Timings and polarities from the STM32H5F5J-DK BSP (st1633i.h and MX_LTDC_Init).
const PANEL: LtdcConfiguration = LtdcConfiguration {
    active_width: WIDTH,
    active_height: HEIGHT,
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

// RGB565: white, yellow, cyan, green, magenta, red, blue, black
const BARS: [u32; 8] = [0xffff, 0xffe0, 0x07ff, 0x07e0, 0xf81f, 0xf800, 0x001f, 0x0000];

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
        config.rcc.hse = Some(Hse {
            freq: Hertz(48_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div12,
            mul: PllMul::Mul125,
            fracn: None,
            divp: Some(PllDiv::Div2), // 250 MHz
            divq: None,
            divr: None,
        });
        config.rcc.pll2 = Some(Pll {
            source: PllSource::Hse,
            prediv: PllPreDiv::Div40,
            mul: PllMul::Mul129,
            fracn: None,
            divp: None,
            divq: None,
            divr: Some(PllDiv::Div16), // 9.675 MHz pixel clock
        });
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.voltage_scale = VoltageScale::Scale0;
        config.rcc.mux.ltdcsel = mux::Ltdcsel::Pll2R;
    }
    let p = embassy_stm32::init(config);

    // LCD_DISP (PF3) takes the panel out of standby, LCD_BL_CTRL (PF8) turns on the backlight.
    let _disp = Output::new(p.PF3, Level::High, Speed::Low);
    let _backlight = Output::new(p.PF8, Level::High, Speed::Low);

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
            pixel_format: ltdc::PixelFormat::Rgb565,
            layer: LtdcLayer::Layer1,
            window_x0: 0,
            window_x1: WIDTH,
            window_y0: 0,
            window_y1: HEIGHT,
        },
        None,
    );

    let fb = FB.take();
    let buf = Buffer2D::new(
        fb.as_mut_ptr() as *mut u8,
        dma2d::PixelFormat::Rgb565,
        WIDTH,
        WIDTH,
        HEIGHT,
    );
    let mut dma2d = Dma2d::new(p.DMA2D, Irqs);

    unwrap!(ltdc.set_buffer(LtdcLayer::Layer1, fb.as_ptr() as *const ()).await);
    info!("LTDC running");

    let bar_width = WIDTH / BARS.len() as u16;
    let mut offset = 0;
    loop {
        // Draw in the vertical blanking, which starts after the last active line: the LTDC
        // scans out this buffer, so drawing during the active area tears that frame.
        ltdc.wait_line(PANEL.v_sync + PANEL.v_back_porch + HEIGHT).await;
        for i in 0..BARS.len() {
            let color = BARS[(i + offset) % BARS.len()];
            let region = buf.region(i as u16 * bar_width, 0, bar_width, HEIGHT);
            unwrap!(dma2d.fill(&region, color).await);
        }
        offset = (offset + 1) % BARS.len();
        Timer::after_millis(500).await;
    }
}
