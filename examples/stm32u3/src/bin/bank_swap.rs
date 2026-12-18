//! Flash bank swap demo for the NUCLEO-U385RG-Q.
//!
//! Build this example twice, as image "A" and image "B", and put one image in each flash bank.
//! Press the USER button to swap the banks: the chip reloads its option bytes, resets, and runs
//! the image from the other bank. The LED blinks slowly in image A and fast in image B.
//!
//! Both images are linked at 0x0800_0000. Bank swap remaps whichever bank is active to that
//! address, so the same link address works for both banks.
//!
//! With the banks NOT swapped (check with STM32CubeProgrammer, `SWAP_BANK` = 0):
//!
//! ```sh
//! # Image A into bank 1, then run it.
//! cargo run --release --bin bank_swap
//!
//! # Image B into bank 2 (bank 2 starts at 0x0808_0000 on the 1 MB U385RG).
//! BANK_SWAP_IMAGE=B cargo build --release --bin bank_swap
//! rust-objcopy -O binary target/thumbv8m.main-none-eabihf/release/bank_swap bank_swap_b.bin
//! probe-rs download --chip STM32U385RGTxQ --binary-format bin --base-address 0x08080000 bank_swap_b.bin
//! ```
//!
//! `cargo run` rebuilds image A, because `BANK_SWAP_IMAGE` is not set. To see the defmt logs
//! after a swap, attach with `probe-rs attach --chip STM32U385RGTxQ <elf of the running image>`.

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::{bind_interrupts, flash, pac, peripherals};
use embassy_time::Timer;
use panic_probe as _;

bind_interrupts!(
    pub struct Irqs{
        EXTI13 => exti::InterruptHandler<peripherals::EXTI13>;
});

/// Which image this build is: set `BANK_SWAP_IMAGE=B` at build time for image B.
const IMAGE: &str = match option_env!("BANK_SWAP_IMAGE") {
    Some(image) => image,
    None => "A",
};

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());

    // `banks_swapped()` is what the HAL reports. On U3 it reads `OPTR.SWAP_BANK`, so it's also
    // logged raw, to check if the register ever disagrees with the image that is running.
    info!(
        "image {}: banks_swapped() = {}, OPTR.SWAP_BANK = {}",
        IMAGE,
        flash::banks_swapped(),
        pac::FLASH.optr().read().swap_bank()
    );

    let mut led = Output::new(p.PA5, Level::Low, Speed::Low);
    let mut button = ExtiInput::new_async(p.PC13, p.EXTI13, Pull::Down, Irqs);
    let blink_ms = if IMAGE == "B" { 100 } else { 500 };

    info!("Press the USER button to swap banks");
    loop {
        led.toggle();
        if let Either::Second(()) = select(Timer::after_millis(blink_ms), button.wait_for_rising_edge()).await {
            break;
        }
    }

    info!("swapping banks, the chip resets into the other bank");
    led.set_low();
    // Only returns if programming the option bytes failed.
    match flash::perform_bank_swap() {
        Err(e) => error!("bank swap failed: {}", e),
        Ok(never) => match never {},
    }
}
