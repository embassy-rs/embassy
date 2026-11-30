#![no_std]
#![no_main]

// Example to show lpdma on STM32U5, sets the intensity of an led based microphone peak.
// Tested with a NUCLEO-U575ZI-Q with an Adfruit PDM mic connected (clk: PE9, data: PE10).
use defmt::*;
use defmt_rtt as _; // global logger
use embassy_executor::Spawner;
use embassy_stm32::time::khz;
use embassy_stm32::{Config, adf, bind_interrupts, dma, gpio, peripherals, sram4, timer};
use panic_probe as _;

bind_interrupts!(struct Irqs {
    ADF1 => adf::InterruptHandler<peripherals::ADF1>;
    LPDMA1_CHANNEL0 => dma::InterruptHandler<peripherals::LPDMA1_CH0>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    info!("Hello World!");

    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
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
        config.rcc.mux.iclksel = mux::Iclksel::Hsi48; // USB uses ICLK
        config.rcc.msik = Some(MSIRange::Range3_072mhz);
        config.rcc.mux.adf1sel = mux::Adfsel::Msik;
    }

    let p = embassy_stm32::init(config);

    let lpram = sram4::SRAM4::new(p.SRAM4);
    // this needs to be within sram4 otherwise lpdma will cause a hard fault
    let dma_buf = unsafe { core::slice::from_raw_parts_mut(lpram.as_mut_ptr() as *mut u32, lpram.size() / 4) };

    let mut adf_config = adf::Config::default();
    let adf_freq = embassy_stm32::rcc::frequency::<peripherals::ADF1>().0;
    defmt::info!("ADF Freq: {} Hz", adf_freq);
    adf_config.clock.procdiv = 0;
    adf_config.clock.cckdiv = embassy_stm32::pac::adf::vals::Cckdiv::Div2;
    adf_config.sitf.mode = embassy_stm32::pac::adf::vals::Sitfmod::MasterSpi;
    let mut mic = adf::Adf::new(p.ADF1, adf_config, p.PE9, p.PE10, p.LPDMA1_CH0, Irqs, dma_buf);

    let led_pin = timer::simple_pwm::PwmPin::new(p.PB7, gpio::OutputType::PushPull);
    let mut timer =
        timer::simple_pwm::SimplePwm::new(p.TIM4, None, Some(led_pin), None, None, khz(1), Default::default());
    let mut led = timer.ch2();
    led.enable();

    mic.start();
    loop {
        let mut buf = [0u32; 1024];
        mic.read_raw(&mut buf).await.expect("failed to read microphone");
        let avg = buf.iter().map(|c| ((*c as i32) / 256).abs() as u64).sum::<u64>() / buf.len() as u64;
        let duty = (avg as u32).min(led.max_duty_cycle());
        info!("avg: {}, duty: {}", avg, duty);
        led.set_duty_cycle(duty);
    }
}
