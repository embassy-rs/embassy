//! The counter of `embassy-tick-counter`.

use embassy_tick_counter::time::Hertz;

fn cpu_frequency() -> Hertz {
    let pcr = crate::pac::PCR;

    // The turbo clock register, which the PAC doesn't have. Bit 2 selects 96 MHz.
    // SAFETY: a register of the PCR, and reading it has no side effects
    let turbo = unsafe { pcr.as_ptr().cast::<u32>().add(0x1c / 4).read_volatile() } & (1 << 2) != 0;
    let core = Hertz::mhz(if turbo { 96 } else { 48 });

    core / u32::from(pcr.proc_clk_ctrl().read().div().to_bits())
}

embassy_tick_counter::dwt_tick_counter_impl!(cpu_frequency);
