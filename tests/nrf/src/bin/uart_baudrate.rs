// required-features: easydma
//! Checks the actual UARTE baud rate: on a 16 MHz UARTE, and on nRF54L also on UARTE00, which is
//! clocked at the CPU frequency, at both 64 and 128 MHz. Only the TX pin is used, nothing has to be
//! connected to it.
//!
//! Time is measured in CPU cycles: the CPU and the UARTE run from the same oscillator, so its
//! inaccuracy (about 1% for the internal one) cancels out, and only the divider is checked.
#![no_std]
#![no_main]

#[path = "../common.rs"]
mod common;

use cortex_m::peripheral::DWT;
use defmt::{assert, assert_eq, info};
use embassy_executor::Spawner;
use embassy_nrf::Peri;
use embassy_nrf::uarte::{self, ConfigError, DMA_SIZE, Instance, TxPin, UarteTx};

/// Bytes sent in the short burst.
const SHORT: usize = 8;
static BUF: [u8; SHORT + 8192] = [0x55; SHORT + 8192];

fn config(baudrate: u32) -> uarte::Config {
    let mut config = uarte::Config::default();
    config.baudrate = baudrate;
    config
}

/// Measures the baud rate by sending a short and a long burst: the long one takes 10 bit times
/// (start, 8 data and stop bit) longer per extra byte, and the fixed overhead cancels out.
///
/// A transmission starts on a tick of the baud rate generator, which adds up to one bit time per
/// burst, so the long burst must be many bits longer for that not to matter.
fn measure<'a, T: Instance>(uarte: Peri<'a, T>, txd: Peri<'a, impl TxPin<T>>, baudrate: u32) -> u32 {
    let mut tx = UarteTx::new_blocking(uarte, txd, config(baudrate)).unwrap();

    // About 100 ms of extra bytes, and at least 640 bits.
    let extra = (baudrate as usize / 100).clamp(64, DMA_SIZE.min(BUF.len()) - SHORT);

    let mut send = |n: usize| {
        let start = DWT::cycle_count();
        tx.blocking_write(&BUF[..n]).unwrap();
        DWT::cycle_count().wrapping_sub(start)
    };
    let short = send(SHORT);
    let long = send(SHORT + extra);

    (extra as u64 * 10 * cpu_frequency() as u64 / (long - short) as u64) as u32
}

fn cpu_frequency() -> u32 {
    #[cfg(feature = "nrf54l15")]
    {
        use embassy_nrf::pac::oscillators::vals::Currentfreq;
        match embassy_nrf::pac::OSCILLATORS.pll().currentfreq().read().currentfreq() {
            Currentfreq::Ck128m => 128_000_000,
            _ => 64_000_000,
        }
    }
    #[cfg(not(feature = "nrf54l15"))]
    64_000_000
}

/// The baud rate must be within 2% of the requested one.
fn check(measured: u32, baudrate: u32) {
    let error_permille = (measured as i64 - baudrate as i64) * 1000 / baudrate as i64;
    info!("baudrate {}: measured {} ({}‰)", baudrate, measured, error_permille);
    assert!(error_permille.abs() <= 20);
}

#[cfg(feature = "nrf54l15")]
fn set_cpu_frequency(mhz: u32) {
    use embassy_nrf::pac;
    use pac::oscillators::vals::{Currentfreq, Freq};

    let (freq, current) = match mhz {
        64 => (Freq::Ck64m, Currentfreq::Ck64m),
        128 => (Freq::Ck128m, Currentfreq::Ck128m),
        _ => unreachable!(),
    };
    pac::OSCILLATORS.pll().freq().write(|w| w.set_freq(freq));
    while pac::OSCILLATORS.pll().currentfreq().read().currentfreq() != current {}
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut p = embassy_nrf::init(Default::default());
    let mut cp = cortex_m::Peripherals::take().unwrap();
    cp.DCB.enable_trace();
    cp.DWT.enable_cycle_counter();

    info!("16 MHz UARTE");
    for baudrate in [1200, 9600, 115_200, 1_000_000] {
        let measured = measure(peri!(p, UART0).reborrow(), peri!(p, PIN_A).reborrow(), baudrate);
        check(measured, baudrate);
    }
    let mut new = |baudrate| {
        UarteTx::new_blocking(peri!(p, UART0).reborrow(), peri!(p, PIN_A).reborrow(), config(baudrate)).err()
    };
    assert_eq!(new(1_000_001), Some(ConfigError::BaudrateTooHigh));
    assert_eq!(new(15), Some(ConfigError::BaudrateTooLow));

    #[cfg(feature = "nrf54l15")]
    for mhz in [64, 128] {
        set_cpu_frequency(mhz);
        info!("UARTE00 at {} MHz", mhz);
        for baudrate in [1200, 9600, 115_200, 1_000_000, 2_000_000, 3_000_000, 4_000_000] {
            let measured = measure(p.SERIAL00.reborrow(), p.P2_08.reborrow(), baudrate);
            check(measured, baudrate);
        }
        let mut new =
            |baudrate| UarteTx::new_blocking(p.SERIAL00.reborrow(), p.P2_08.reborrow(), config(baudrate)).err();
        assert_eq!(new(4_000_001), Some(ConfigError::BaudrateTooHigh));
    }

    info!("Test OK");
    cortex_m::asm::bkpt();
}
