// required-features: stm32wba65ri,stop,aes,hash,rng
#![no_std]
#![no_main]

//! WBA65 low-power self-test.
//!
//! No external wiring is needed: it exercises Stop entry/exit, crypto/RNG
//! lifetime blockers and HSI+HSIKERON LPTIM wake. Actual SPI/I2C/LPUART RX
//! needs a peer and is covered by the separate loopback tests where wiring is
//! available.

#[path = "../common.rs"]
mod common;
use common::*;
use defmt::assert;
use embassy_executor::Spawner;
use embassy_stm32::rcc::{LsConfig, PowerMode, allowed_power_mode, mux};
use embassy_time::{Instant, Timer};

teleprobe_meta::timeout!(120);

fn stop2_ready() -> bool {
    critical_section::with(|cs| allowed_power_mode(cs) == PowerMode::Stop2)
}

macro_rules! suite {
    ($name:ident) => {{
        match embassy_crypto_test::$name() {
            Ok(stats) => info!("{}: {:?}", stringify!($name), stats),
            Err(e) => {
                defmt::error!("{}: {:?}", stringify!($name), e);
                defmt::panic!("crypto suite failed");
            }
        }
        assert!(stop2_ready(), "{} left a Stop blocker behind", stringify!($name));
    }};
}

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let mut config = config();
    config.rcc.ls = LsConfig::default_lse();
    config.rcc.hsi_keron = true;
    config.rcc.mux.lptim1sel = mux::Lptimsel::Hsi;
    config.rcc.mux.lptim2sel = mux::Lptim2sel::Hsi;

    let _p = init_with_config(config);
    info!("init done, stop2_ready={}", stop2_ready());
    assert!(stop2_ready(), "idle chip cannot enter Stop2");

    // The crypto tests use the ResumablePeripheral drivers: while a suite runs
    // the operation context holds a WakeGuard, and once it returns the drivers
    // are suspended and Stop2 must be available again.
    suite!(aes128_gcm);
    suite!(sha256);

    // The embassy-crypto RNG driver takes no lifetime Stop blocker. A Stop
    // invalidates the RNG, and the next draw must reinitialize it.
    let mut before = [0u8; 16];
    embassy_crypto::rng_fill_bytes(&mut before);
    assert!(stop2_ready(), "RNG draw left a Stop blocker behind");

    let start = Instant::now();
    Timer::after_millis(200).await;
    let elapsed = start.elapsed().as_millis();
    info!("slept {} ms with HSI+HSIKERON LPTIM", elapsed);
    assert!(
        (180..=600).contains(&elapsed),
        "HSI LPTIM wake time wrong: {} ms",
        elapsed
    );
    assert!(stop2_ready(), "LPTIM wake left Stop2 blocked");

    let mut after = [0u8; 16];
    embassy_crypto::rng_fill_bytes(&mut after);
    assert!(before != after, "RNG did not reinitialize after Stop");
    assert!(stop2_ready(), "RNG reinit left Stop blocked");

    info!("WBA65 low-power self-test OK");
    cortex_m::asm::bkpt();
}
