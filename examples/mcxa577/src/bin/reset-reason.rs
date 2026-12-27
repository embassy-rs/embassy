#![no_std]
#![no_main]

use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_mcxa as hal;
use hal::config::Config;
use hal::reset_reason::reset_reason;
use panic_probe as _;

#[embassy_executor::main(executor = "embassy_mcxa::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let config = Config::default();
    let _p = hal::init(config);

    for reason in reset_reason().into_iter() {
        defmt::info!("Reset Reason: '{}'", reason);
    }
}
