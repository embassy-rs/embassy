// required-features: stm32wba65ri,stop,aes,hash,rng
#![no_std]
#![no_main]

//! WBA65 low-power self-test.
//!
//! No external wiring is needed: it exercises Stop entry/exit, crypto/RNG
//! lifetime blockers, HSI+HSIKERON LPTIM wake, and the SPI3 clock-in-Stop RX
//! path. Actual SPI/I2C/LPUART RX needs a peer and is covered by the separate
//! loopback tests where wiring is available.

#[path = "../common.rs"]
mod common;
use common::*;
use defmt::assert;
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_stm32::rcc::{LsConfig, StopMode, get_stop_mode, mux};
use embassy_stm32::spi::{self, Spi};
use embassy_stm32::{bind_interrupts, peripherals};
use embassy_time::{Instant, Timer};

teleprobe_meta::timeout!(120);

bind_interrupts!(struct Irqs {
    SPI3 => spi::LowPowerInterruptHandler<peripherals::SPI3>;
});

fn stop2_ready() -> bool {
    critical_section::with(|cs| get_stop_mode(cs) == Some(StopMode::Stop2))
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
    config.rcc.mux.lptim1sel = mux::Lptim1sel::Hsi;
    config.rcc.mux.lptim2sel = mux::Lptim2sel::Hsi;
    config.rcc.mux.spi3sel = mux::Spi3sel::Hsi;

    let p = init_with_config(config);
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

    // SPI3 RX-only slave on HSI. read_low_power sets SPI3SMEN and waits for
    // the RX interrupt; the chip can enter Stop2 while waiting.
    let spi_config = spi::Config::default();
    let mut spi = Spi::new_rxonly_slave_low_power(p.SPI3, p.PA0, p.PB8, spi_config);
    let mut buf = [0u8; 1];
    let checker = async {
        Timer::after_millis(100).await;
        assert!(
            embassy_stm32::pac::RCC.apb7smenr().read().spi3smen(),
            "SPI3SMEN not set while read_low_power is waiting"
        );
        assert!(stop2_ready(), "SPI3 read_low_power should allow Stop2");
    };
    match select(spi.read_low_power::<peripherals::SPI3, u8>(Irqs, &mut buf), checker).await {
        Either::First(res) => {
            info!("SPI3 RX: {:?}", res);
            assert!(res.is_ok(), "SPI3 read_low_power failed");
        }
        Either::Second(()) => info!("SPI3 RX timed out (no master attached)"),
    }
    assert!(
        !embassy_stm32::pac::RCC.apb7smenr().read().spi3smen(),
        "SPI3SMEN not cleared after read_low_power"
    );
    assert!(stop2_ready(), "SPI3 read_low_power left Stop2 blocked");

    info!("WBA65 low-power self-test OK");
    cortex_m::asm::bkpt();
}
