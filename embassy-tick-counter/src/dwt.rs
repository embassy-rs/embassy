//! The parts of a [`Driver`](crate::Driver) that don't depend on the chip, for
//! [`dwt_tick_counter_impl!`](crate::dwt_tick_counter_impl).

use cortex_m::peripheral::{DCB, DWT};

const DEMCR_TRCENA: u32 = 1 << 24;
const CTRL_CYCCNTENA: u32 = 1 << 0;

/// See [`Driver::enable`](crate::Driver::enable).
pub fn enable() {
    // Not with `cortex_m::Peripherals::steal()`: `take()` would fail after it.
    // Safety: only this bit changes. An interrupt which writes the register in between is undone,
    // which at worst leaves the counter on or off.
    unsafe { (*DCB::PTR).demcr.modify(|w| w | DEMCR_TRCENA) };
    // Some Cortex-M7 lock the DWT. The others ignore this.
    DWT::unlock();
    // Safety: as above
    unsafe { (*DWT::PTR).ctrl.modify(|w| w | CTRL_CYCCNTENA) };
}

/// See [`Driver::disable`](crate::Driver::disable).
///
/// The trace unit (`DEMCR.TRCENA`) stays on: a debugger or the ITM may use it.
pub fn disable() {
    // Safety: as in `enable`
    unsafe { (*DWT::PTR).ctrl.modify(|w| w & !CTRL_CYCCNTENA) };
}

/// See [`Driver::now`](crate::Driver::now).
#[inline(always)]
pub fn now() -> u32 {
    DWT::cycle_count()
}
