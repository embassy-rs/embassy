#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::Config;
use embassy_stm32::gpio::OutputType;
use embassy_stm32::hrtim::timing_unit::CountingMode;
use embassy_stm32::hrtim::{
    CompareRegister, CrossbarTriggerSource, HrPin1, HrPin2, Hrtim, Output, Prescaler, TimingUnit, timing_unit,
};
use embassy_stm32::timer::low_level::OutputPolarity;
use panic_probe as _;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
        // The HRTIM DLL does not lock at the default 32 MHz HCLK.
        // HSI 64 MHz / 32 * 280 / 2 = 280 MHz
        config.rcc.hsi = Some(HSIPrescaler::Div1);
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div32,
            mul: PllMul::Mul280,
            divp: Some(PllDiv::Div2),
            divq: None,
            divr: None,
        });
        config.rcc.sys = Sysclk::Pll1P;
        config.rcc.ahb_pre = AHBPrescaler::Div1;
    }

    let p = embassy_stm32::init(config);
    let Hrtim { mut common, tima, .. } = Hrtim::new(p.HRTIM1);

    let config = {
        let mut config = timing_unit::Config::default();

        config.prescaler = Prescaler::Div16;
        config.counting_mode = CountingMode::Up;
        config.update_source = timing_unit::UpdateSource::RepetitionCounter;
        config.idle_polarity_out1 = OutputPolarity::ActiveHigh;
        config.idle_polarity_out2 = OutputPolarity::ActiveHigh;
        config.deadtime = None;
        config
    };
    let pin1 = HrPin1::new(p.PB5, OutputType::PushPull);
    let pin2 = HrPin2::new(p.PB6, OutputType::PushPull);
    let mut tim = TimingUnit::new(tima, Some(pin1), Some(pin2), config);

    // f_sw = 32 * f_HRTIM / (pscl * period)
    //      = 32 * 280 MHz / (16 * 10_000)
    //      = 56 kHz
    let period = 10_000;
    tim.set_period(period);
    tim.set_compare(CompareRegister::Cmp1, 4_000);
    tim.set_compare(CompareRegister::Cmp3, 8_000);

    // PB5: left aligned 40% duty
    //
    // Set high on Period, set low on Cmp1 match
    tim.enable_set_src(Output::One, CrossbarTriggerSource::Period);
    tim.enable_rst_src(Output::One, CrossbarTriggerSource::Cmp1);

    // PB6: right aligned 20% duty
    //
    // Set high on Cmp3 match, set low on Period
    tim.enable_set_src(Output::Two, CrossbarTriggerSource::Cmp3);
    tim.enable_rst_src(Output::Two, CrossbarTriggerSource::Period);

    tim.enable_outputs();
    tim.force_update_event(&mut common);
    tim.start(&mut common);

    info!("56 kHz PWM on PB5 (40%) and PB6 (20%)");

    loop {}
}
