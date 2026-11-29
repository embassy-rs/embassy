// required-features: stm32wba65ri,stop,aes,hash,rng
#![no_std]
#![no_main]

//! WBA65 low-power self-test.
//!
//! No external wiring is needed: it exercises Stop entry/exit, crypto/RNG
//! lifetime blockers, HSI+HSIKERON LPTIM wake, and the SPI3 ring-buffered RX
//! Stop clock. Actual SPI/I2C/LPUART RX needs a peer and is covered by the
//! separate loopback tests where wiring is available.

#[path = "../common.rs"]
mod common;
use common::*;
use defmt::assert;
use embassy_executor::Spawner;
use embassy_stm32::rcc::{LsConfig, StopMode, get_stop_mode, mux};
use embassy_stm32::spi::{self, Spi};
use embassy_stm32::{bind_interrupts, dma, exti, peripherals};
use embassy_time::{Instant, Timer};

teleprobe_meta::timeout!(120);

bind_interrupts!(struct Irqs {
    GPDMA1_CHANNEL0 => dma::InterruptHandler<peripherals::GPDMA1_CH0>;
    EXTI5 => exti::InterruptHandler<peripherals::EXTI5>;
});

fn stop2_ready() -> bool {
    critical_section::with(|cs| get_stop_mode(cs) == Some(StopMode::Stop2))
}

fn stop1_ready() -> bool {
    critical_section::with(|cs| get_stop_mode(cs) == Some(StopMode::Stop1))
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

    // Ring-buffered SPI3 RX on HSI. The DMA channel allows Stop1 (not Stop2),
    // and start() must set SPI3SMEN so the SPI stays clocked in Stop1.
    let spi_config = spi::Config::default();
    static mut SPI_BUF: [u8; 64] = [0; 64];
    let buf = unsafe { &mut SPI_BUF[..] };
    let mut rx = Spi::new_rxonly_slave(
        p.SPI3,
        p.PA0,
        p.PB8,
        p.PA5,
        p.GPDMA1_CH0,
        Irqs,
        Some(p.EXTI5),
        spi_config,
    )
    .into_ring_buffered(buf);

    rx.start();
    assert!(
        embassy_stm32::pac::RCC.apb7smenr().read().spi3smen(),
        "SPI3SMEN not set by ring-buffered RX start"
    );
    assert!(
        stop1_ready(),
        "SPI3 RX should cap Stop at Stop1, got {:?}",
        critical_section::with(get_stop_mode)
    );

    let start = Instant::now();
    Timer::after_millis(100).await;
    let elapsed = start.elapsed().as_millis();
    info!("slept {} ms in Stop1 with SPI3 RX running", elapsed);
    assert!(
        (80..=500).contains(&elapsed),
        "SPI3 Stop1 wake time wrong: {} ms",
        elapsed
    );

    rx.stop();
    assert!(
        !embassy_stm32::pac::RCC.apb7smenr().read().spi3smen(),
        "SPI3SMEN not cleared by ring-buffered RX stop"
    );
    assert!(stop2_ready(), "SPI3 RX stop left Stop2 blocked");

    info!("WBA65 low-power self-test OK");
    cortex_m::asm::bkpt();
}
