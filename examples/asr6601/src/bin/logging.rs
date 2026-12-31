//! Log a counter once per second over defmt/RTT.
//!
//! This example exercises the LPTIM0 time driver and keeps the debug port
//! available in the low-power modes entered by the executor. Connect probe-rs
//! with `cargo run --release` to see the defmt output.

#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use panic_probe as _;

#[defmt::panic_handler]
fn panic() -> ! {
    panic_probe::hard_fault()
}

/// Keep the debug port attached while the core is in sleep/stop/standby.
fn enable_debug_in_low_power() {
    // SYSCFG is clock-gated at reset. Enable its clock before touching the
    // debug-control registers.
    let rcc = unsafe { embassy_asr::pac::Rcc::steal() };
    rcc.cgr0().modify(|_, w| w.syscfg_clk_en().set_bit());

    let syscfg = unsafe { embassy_asr::pac::Syscfg::steal() };
    syscfg.cr2().modify(|_, w| w.syscfg_dbg_sleep().set_bit());
    syscfg
        .cr3()
        .modify(|_, w| w.syscfg_dbg_stop().set_bit().syscfg_dbg_standby().set_bit());
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    enable_debug_in_low_power();
    let _p = embassy_asr::init(Default::default());

    info!("embassy-asr ASR6601 defmt logging example");
    info!("LPTIM0 time driver at 32,768 Hz");

    let mut counter = 0u32;
    loop {
        info!("tick {}", counter);
        counter = counter.wrapping_add(1);
        Timer::after(Duration::from_secs(1)).await;
    }
}
