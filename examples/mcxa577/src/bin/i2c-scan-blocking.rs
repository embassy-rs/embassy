#![no_std]
#![no_main]

use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_mcxa as hal;
use hal::clocks::config::Div8;
use hal::config::Config;
use hal::i2c::controller::{self, I2c, Speed};
use panic_probe as _;

#[embassy_executor::main(executor = "embassy_mcxa::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let mut config = Config::default();
    config.clock_cfg.sirc.fro_lf_div = Div8::from_divisor(1);

    let p = hal::init(config);

    defmt::info!("I2C example");

    let mut config = controller::Config::default();
    config.speed = Speed::Standard;

    let mut i2c = I2c::new_blocking(p.LPI2C3, p.P3_21, p.P3_20, config).unwrap();

    for addr in 0x01..=0x7f {
        let result = i2c.blocking_write(addr, &[]);
        if result.is_ok() {
            defmt::info!("Device found at addr {:02x}", addr);
        }
    }
}
