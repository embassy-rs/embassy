#![no_std]
#![no_main]
#[cfg(feature = "rp2040")]
teleprobe_meta::target!(b"rpi-pico");
#[cfg(feature = "rp235xb")]
teleprobe_meta::target!(b"pimoroni-pico-plus-2");

use core::sync::atomic::{AtomicU32, Ordering};

use defmt::{assert_eq, info};
use defmt_rtt as _;
use embassy_cores::{CHIP_CORES, PROGRAM_CORES, chip_core_id, program_core_id};
use embassy_rp::multicore::{CoreId, Stack, current_core, spawn_core1};
use panic_probe as _;

static mut CORE1_STACK: Stack<1024> = Stack::new();
static VALUES: [AtomicU32; PROGRAM_CORES] = [const { AtomicU32::new(0) }; PROGRAM_CORES];

/// Check the ID of the current core, and write to the element of this core.
fn check(core: CoreId, value: u32) {
    assert_eq!(current_core(), core);
    assert_eq!(chip_core_id(), core as usize);
    assert_eq!(program_core_id(), core as usize);
    VALUES[program_core_id()].store(value, Ordering::Release);
}

#[cortex_m_rt::entry]
fn main() -> ! {
    let p = embassy_rp::init(Default::default());

    assert_eq!(PROGRAM_CORES, 2);
    assert_eq!(CHIP_CORES, 2);

    check(CoreId::Core0, 1);
    spawn_core1(
        p.CORE1,
        unsafe { &mut *core::ptr::addr_of_mut!(CORE1_STACK) },
        move || {
            check(CoreId::Core1, 2);
            loop {
                cortex_m::asm::wfe();
            }
        },
    );

    while VALUES[1].load(Ordering::Acquire) == 0 {}
    assert_eq!(VALUES[0].load(Ordering::Acquire), 1);
    assert_eq!(VALUES[1].load(Ordering::Acquire), 2);

    info!("Test OK");
    loop {
        cortex_m::asm::bkpt();
    }
}
