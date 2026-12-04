//! Reset and Clock Control (RCC)

#![macro_use]
#![allow(missing_docs)] // TODO

use core::mem::MaybeUninit;

mod bd;
pub use bd::*;

#[cfg(any(stm32f0, stm32f1, stm32f3))]
pub const LSI_FREQ: crate::time::Hertz = crate::time::Hertz(40_000);
#[cfg(not(any(stm32f0, stm32f1, stm32f3)))]
pub const LSI_FREQ: crate::time::Hertz = crate::time::Hertz(32_000);

mod reset;
pub use reset::*;

#[cfg(all(not(stm32g5), any(mco, mco1, mco2)))]
mod mco;
use critical_section::CriticalSection;
#[cfg(all(not(stm32g5), any(mco, mco1, mco2)))]
pub use mco::*;

#[cfg(dsihost)]
pub(crate) mod dsi;

#[cfg(all(crs, not(stm32c5), not(stm32g5)))]
mod hsi48;
#[cfg(all(crs, not(stm32c5), not(stm32g5)))]
pub use hsi48::*;

#[cfg_attr(any(stm32f0, stm32f1, stm32f3), path = "f013.rs")]
#[cfg_attr(any(stm32f2, stm32f4, stm32f7), path = "f247.rs")]
#[cfg_attr(stm32c0, path = "c0.rs")]
#[cfg_attr(stm32c5, path = "c5.rs")]
#[cfg_attr(stm32g0, path = "g0.rs")]
#[cfg_attr(stm32g4, path = "g4.rs")]
#[cfg_attr(stm32g5, path = "g5.rs")]
#[cfg_attr(any(stm32h5, stm32h7, stm32h7rs), path = "h.rs")]
#[cfg_attr(any(stm32l0, stm32l1, stm32l4, stm32l5, stm32wb, stm32wl, stm32u0), path = "l.rs")]
#[cfg_attr(stm32u3, path = "u3.rs")]
#[cfg_attr(stm32u5, path = "u5.rs")]
#[cfg_attr(stm32wba, path = "wba.rs")]
#[cfg_attr(stm32n6, path = "n6.rs")]
mod _version;

pub use _version::*;
use stm32_metapac::RCC;

use crate::_generated::RefcountIndex;
pub use crate::_generated::{Clocks, mux};
use crate::time::Hertz;

#[cfg(feature = "low-power")]
/// Must be written within a critical section
///
/// May be read without a critical section
pub(crate) static mut REFCOUNT_STOP1: u32 = 0;

#[cfg(feature = "low-power")]
/// Must be written within a critical section
///
/// May be read without a critical section
pub(crate) static mut REFCOUNT_STOP2: u32 = 0;

/// The clocks to bring back after Stop, captured by `init_rcc`.
#[cfg(all(feature = "low-power", not(feature = "_dual-core")))]
static mut STOP_RESTORE: Option<StopRestore> = None;

#[cfg(all(feature = "low-power", feature = "_dual-core"))]
static STOP_RESTORE_PTR: core::sync::atomic::AtomicPtr<MaybeUninit<Option<StopRestore>>> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

#[cfg(backup_sram)]
pub(crate) static mut BKSRAM_RETAINED: bool = false;

#[cfg(not(feature = "_dual-core"))]
/// Frozen clock frequencies
///
/// The existence of this value indicates that the clock configuration can no longer be changed
static mut CLOCK_FREQS: MaybeUninit<Clocks> = MaybeUninit::uninit();

#[cfg(feature = "_dual-core")]
static CLOCK_FREQS_PTR: core::sync::atomic::AtomicPtr<MaybeUninit<Clocks>> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

#[cfg(feature = "_dual-core")]
pub(crate) fn set_freqs_ptr(freqs: *mut MaybeUninit<Clocks>) {
    CLOCK_FREQS_PTR.store(freqs, core::sync::atomic::Ordering::SeqCst);
}

#[cfg(all(feature = "low-power", feature = "_dual-core"))]
pub(crate) fn set_stop_restore_ptr(ptr: *mut MaybeUninit<Option<StopRestore>>) {
    STOP_RESTORE_PTR.store(ptr, core::sync::atomic::Ordering::SeqCst);
}

#[cfg(all(not(feature = "_dual-core")))]
/// Sets the clock frequencies
///
/// Safety: Sets a mutable global.
pub(crate) unsafe fn set_freqs(freqs: Clocks) {
    debug!("rcc: {:?}", freqs);
    CLOCK_FREQS = MaybeUninit::new(freqs);
}

#[cfg(feature = "_dual-core")]
/// Sets the clock frequencies
///
/// Safety: Sets a mutable global.
pub(crate) unsafe fn set_freqs(freqs: Clocks) {
    debug!("rcc: {:?}", freqs);
    CLOCK_FREQS_PTR
        .load(core::sync::atomic::Ordering::SeqCst)
        .write(MaybeUninit::new(freqs));
}

#[cfg(not(feature = "_dual-core"))]
/// Safety: Reads a mutable global.
pub(crate) unsafe fn get_freqs() -> &'static Clocks {
    (*&raw const CLOCK_FREQS).assume_init_ref()
}

#[cfg(feature = "_dual-core")]
/// Safety: Reads a mutable global.
pub(crate) unsafe fn get_freqs() -> &'static Clocks {
    unwrap!(CLOCK_FREQS_PTR.load(core::sync::atomic::Ordering::SeqCst).as_ref()).assume_init_ref()
}

#[cfg(all(feature = "low-power", not(feature = "_dual-core")))]
/// Safety: Reads a mutable global.
unsafe fn get_stop_restore() -> Option<StopRestore> {
    STOP_RESTORE
}

#[cfg(all(feature = "low-power", feature = "_dual-core"))]
/// Safety: Reads a mutable global.
unsafe fn get_stop_restore() -> Option<StopRestore> {
    unwrap!(STOP_RESTORE_PTR.load(core::sync::atomic::Ordering::SeqCst).as_ref()).assume_init()
}

#[cfg(all(feature = "low-power", not(feature = "_dual-core")))]
/// Safety: Sets a mutable global.
unsafe fn set_stop_restore(restore: Option<StopRestore>) {
    STOP_RESTORE = restore;
}

#[cfg(all(feature = "low-power", feature = "_dual-core"))]
/// Safety: Sets a mutable global.
unsafe fn set_stop_restore(restore: Option<StopRestore>) {
    STOP_RESTORE_PTR
        .load(core::sync::atomic::Ordering::SeqCst)
        .write(MaybeUninit::new(restore));
}

/// Prepare the clocks for Stop. Call right before entering Stop.
///
/// Stop turns off the PLLs and the high-speed oscillators except the wake-up one, and the chip
/// resumes on the wake-up clock. This makes the flash latency valid for the wake-up clock at the
/// voltage scale the chip wakes up in.
#[cfg(feature = "low-power")]
pub(crate) fn stop_enter(_cs: CriticalSection) {
    if let Some(restore) = unsafe { get_stop_restore() } {
        restore.enter();
    }
}

/// Bring the clocks back to what `init` configured, after a Stop or a `WFI` that didn't stop.
///
/// Only turns on and switches what Stop turned off, so it is cheap when nothing changed. The
/// configuration registers (PLL setup, bus prescalers, kernel clock muxes) survive Stop. After
/// this the hardware matches what `clocks()` reports again.
#[cfg(feature = "low-power")]
pub(crate) fn stop_exit(_cs: CriticalSection) {
    if let Some(restore) = unsafe { get_stop_restore() } {
        restore.exit();
    }
}

/// Get the current clock configuration of the chip.
pub fn clocks<'a>(_rcc: &'a crate::Peri<'a, crate::peripherals::RCC>) -> &'a Clocks {
    // Safety: the existence of a `Peri<RCC>` means that `rcc::init()`
    // has already been called, so `CLOCK_FREQS` must be initialized.
    // The clocks could be modified again by `reinit()`, but reinit
    // (for this reason) requires an exclusive reference to `Peri<RCC>`.
    unsafe { get_freqs() }
}

#[cfg(feature = "low-power")]
/// Get the current stop mode
pub fn get_stop_mode(_cs: CriticalSection) -> Option<StopMode> {
    // If rcc is not initialized, then we're not ready to stop
    unsafe { get_stop_restore()? };

    // We cannot enter standby because we will lose program state.
    if unsafe { REFCOUNT_STOP2 == 0 && REFCOUNT_STOP1 == 0 } {
        Some(StopMode::Stop2)
    } else if unsafe { REFCOUNT_STOP1 == 0 } {
        Some(StopMode::Stop1)
    } else {
        //trace!("low power: not ready to stop (refcount_stop1: {})", unsafe {
        //    REFCOUNT_STOP1
        //});
        None
    }
}

#[cfg(feature = "low-power")]
pub(crate) fn increment_stop_refcount(_cs: CriticalSection, stop_mode: StopMode) {
    match stop_mode {
        StopMode::Standby => {}
        StopMode::Stop2 => unsafe {
            REFCOUNT_STOP2 += 1;
        },
        StopMode::Stop1 => unsafe {
            REFCOUNT_STOP1 += 1;
        },
    }
}

#[cfg(feature = "low-power")]
pub(crate) fn decrement_stop_refcount(_cs: CriticalSection, stop_mode: StopMode) {
    match stop_mode {
        StopMode::Standby => {}
        StopMode::Stop2 => unsafe {
            REFCOUNT_STOP2 -= 1;
        },
        StopMode::Stop1 => unsafe {
            REFCOUNT_STOP1 -= 1;
        },
    }
}

pub(crate) trait SealedRccPeripheral {
    fn frequency() -> Hertz;
    #[allow(dead_code)]
    fn bus_frequency() -> Hertz;
    #[cfg(feature = "low-power")]
    #[allow(dead_code)]
    fn kernel_clock_survives_stop() -> bool {
        false
    }
    const RCC_INFO: RccInfo;
}

#[allow(private_bounds)]
pub trait RccPeripheral: SealedRccPeripheral + 'static {}

/// Runtime information necessary to reset, enable and disable a peripheral.
pub(crate) struct RccInfo {
    /// Offset in 32-bit words of the xxxRSTR register into the RCC register block, or 0xff if the
    /// peripheral has no reset bit (we don't use an `Option` to save one byte of storage).
    reset_offset_or_0xff: u8,
    /// Position of the xxxRST bit within the xxxRSTR register (0..=31).
    reset_bit: u8,
    /// Offset in 32-bit words of the xxxENR register into the RCC register block.
    enable_offset: u8,
    /// Position of the xxxEN bit within the xxxENR register (0..=31).
    enable_bit: u8,
    /// If this peripheral shares the same xxxRSTR bit and xxxEN bit with other peripherals, we
    /// maintain a refcount in `crate::_generated::REFCOUNTS` at this index.
    refcount_idx: Option<RefcountIndex>,
    /// Offset in 32-bit words of the xxxSMENR/LPENR/STPENR register into RCC, or 0xff if absent.
    #[cfg(feature = "low-power")]
    stop_enable_offset_or_0xff: u8,
    /// Position of the Stop-mode clock enable bit within that register (0..=31).
    #[cfg(feature = "low-power")]
    stop_enable_bit: u8,
    /// Stop mode of the peripheral, used to maintain `REFCOUNT_STOP1` and `REFCOUNT_STOP2`.
    #[cfg(feature = "low-power")]
    stop_mode: StopMode,
}

/// Specifies a limit for the stop mode of the peripheral or the stop mode to be entered.
/// E.g. if `StopMode::Stop1` is selected, the peripheral prevents the chip from entering Stop1 mode.
#[cfg(feature = "low-power")]
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StopMode {
    #[default]
    /// Peripheral prevents chip from entering Stop1 or executor will enter Stop1
    Stop1,
    /// Peripheral prevents chip from entering Stop2 or executor will enter Stop2
    Stop2,
    /// Peripheral does not prevent chip from entering Stop
    Standby,
}

#[cfg(feature = "low-power")]
impl StopMode {
    /// Return whether this stop mode is at least another stop mode.
    pub const fn at_least(&self, other: StopMode) -> bool {
        match other {
            Self::Stop1 => true,
            Self::Stop2 => match *self {
                Self::Stop2 | Self::Standby => true,
                _ => false,
            },
            Self::Standby => match *self {
                Self::Standby => true,
                _ => false,
            },
        }
    }
}

impl RccInfo {
    /// Safety:
    /// - `reset_offset_and_bit`, if set, must correspond to valid xxxRST bit
    /// - `enable_offset_and_bit` must correspond to valid xxxEN bit
    /// - `stop_enable_offset_and_bit`, if set, must correspond to a valid xxxSMEN bit
    /// - `stop_mode` must be valid
    pub(crate) const unsafe fn new(
        reset_offset_and_bit: Option<(u8, u8)>,
        enable_offset_and_bit: (u8, u8),
        refcount_idx: Option<RefcountIndex>,
        #[cfg(feature = "low-power")] stop_enable_offset_and_bit: Option<(u8, u8)>,
        #[cfg(feature = "low-power")] stop_mode: StopMode,
    ) -> Self {
        let (reset_offset_or_0xff, reset_bit) = match reset_offset_and_bit {
            Some((offset, bit)) => (offset, bit),
            None => (0xff, 0xff),
        };
        let (enable_offset, enable_bit) = enable_offset_and_bit;
        #[cfg(feature = "low-power")]
        let (stop_enable_offset_or_0xff, stop_enable_bit) = match stop_enable_offset_and_bit {
            Some((offset, bit)) => (offset, bit),
            None => (0xff, 0xff),
        };
        Self {
            reset_offset_or_0xff,
            reset_bit,
            enable_offset,
            enable_bit,
            refcount_idx,
            #[cfg(feature = "low-power")]
            stop_enable_offset_or_0xff,
            #[cfg(feature = "low-power")]
            stop_enable_bit,
            #[cfg(feature = "low-power")]
            stop_mode,
        }
    }

    // TODO: should this be `unsafe`?
    pub(crate) fn enable_and_reset_with_cs(&self, cs: CriticalSection) {
        self.enable_and_reset_with_cs_inner(cs, false);
    }

    pub(crate) fn enable_and_reset_with_cs_no_refcount(&self, cs: CriticalSection) {
        self.enable_and_reset_with_cs_inner(cs, true);
    }

    fn enable_and_reset_with_cs_inner(&self, cs: CriticalSection, no_refcount: bool) {
        if let Some(refcount_idx) = self.refcount_idx {
            let refcount_idx = refcount_idx as usize;
            let refcount = unsafe { &mut (*&raw mut crate::_generated::REFCOUNTS)[refcount_idx] };
            *refcount += 1;
            if *refcount > 1 {
                return;
            }
        }

        // set the xxxRST bit
        if let Some(reset_ptr) = self.reset_ptr() {
            // if the other CPU has enabled the peripheral we don't want to reset it as that would reset the configuration
            // that the other CPU has set up. we hold a hardware lock to prevent the other CPU from enabling the peripheral
            // while we are resetting it.
            unsafe {
                #[cfg(stm32wl5x)]
                let _lock = crate::hsem::get_hsem(3).blocking_lock(0);

                if (self.enable_ptr().read_volatile() & (1u32 << self.enable_bit)) == 0 {
                    let val = reset_ptr.read_volatile();
                    reset_ptr.write_volatile(val | 1u32 << self.reset_bit);

                    trace!("rcc: reset 0x{:x}:{}", self.enable_offset, self.enable_bit);
                } else {
                    trace!("rcc: skip reset 0x{:x}:{}", self.enable_offset, self.enable_bit);
                }
            }
        }

        self.enable_with_cs_inner(cs, no_refcount);
    }

    pub(crate) fn enable_with_cs(&self, cs: CriticalSection) {
        self.enable_with_cs_inner(cs, false);
    }

    #[allow(dead_code)]
    pub(crate) fn enable_with_cs_no_refcount(&self, cs: CriticalSection) {
        self.enable_with_cs_inner(cs, true);
    }

    // TODO: should this be `unsafe`?
    fn enable_with_cs_inner(&self, cs: CriticalSection, no_refcount: bool) {
        // set the xxxEN bit
        let already_enabled = unsafe {
            let val = self.enable_ptr().read_volatile();
            self.enable_ptr().write_volatile(val | 1u32 << self.enable_bit);

            trace!("rcc: enabled 0x{:x}:{}", self.enable_offset, self.enable_bit);

            (val & 1u32 << self.enable_bit) > 0
        };

        // we must wait two peripheral clock cycles before the clock is active
        // this seems to work, but might be incorrect
        // see http://efton.sk/STM32/gotcha/g183.html

        // dummy read (like in the ST HALs)
        let _ = unsafe { self.enable_ptr().read_volatile() };

        // DSB for good measure
        cortex_m::asm::dsb();

        // clear the xxxRST bit
        if let Some(reset_ptr) = self.reset_ptr() {
            unsafe {
                let val = reset_ptr.read_volatile();
                reset_ptr.write_volatile(val & !(1u32 << self.reset_bit));
            }
        }

        if !already_enabled && !no_refcount {
            self.increment_minimum_stop_refcount_with_cs(cs);
        }
    }

    // TODO: should this be `unsafe`?
    pub(crate) fn disable_with_cs(&self, cs: CriticalSection) {
        self.disable_with_cs_inner(cs, false);
    }

    /// Clear the enable bit without releasing the Stop blocker.
    #[allow(dead_code)]
    pub(crate) fn disable_with_cs_no_refcount(&self, cs: CriticalSection) {
        self.disable_with_cs_inner(cs, true);
    }

    fn disable_with_cs_inner(&self, cs: CriticalSection, no_refcount: bool) {
        if let Some(refcount_idx) = self.refcount_idx {
            let refcount_idx = refcount_idx as usize;
            let refcount = unsafe { &mut (*&raw mut crate::_generated::REFCOUNTS)[refcount_idx] };
            *refcount -= 1;
            if *refcount > 0 {
                return;
            }
        }

        // clear the xxxEN bit
        let already_disabled = unsafe {
            let val = self.enable_ptr().read_volatile();
            self.enable_ptr().write_volatile(val & !(1u32 << self.enable_bit));
            trace!("rcc: disabled 0x{:x}:{}", self.enable_offset, self.enable_bit);

            (val & 1u32 << self.enable_bit) == 0
        };

        if !already_disabled && !no_refcount {
            self.decrement_minimum_stop_refcount_with_cs(cs);
        }
    }

    #[allow(dead_code)]
    fn increment_minimum_stop_refcount_with_cs(&self, _cs: CriticalSection) {
        #[cfg(feature = "low-power")]
        match self.stop_mode {
            StopMode::Stop1 | StopMode::Stop2 => increment_stop_refcount(_cs, StopMode::Stop2),
            _ => {}
        }
    }

    #[allow(dead_code)]
    fn decrement_minimum_stop_refcount_with_cs(&self, _cs: CriticalSection) {
        #[cfg(feature = "low-power")]
        match self.stop_mode {
            StopMode::Stop1 | StopMode::Stop2 => decrement_stop_refcount(_cs, StopMode::Stop2),
            _ => {}
        }
    }

    // TODO: should this be `unsafe`?
    pub(crate) fn enable_and_reset(&self) {
        critical_section::with(|cs| self.enable_and_reset_with_cs(cs))
    }

    // TODO: should this be `unsafe`?
    pub(crate) fn disable(&self) {
        critical_section::with(|cs| self.disable_with_cs(cs))
    }

    #[allow(dead_code)]
    pub(crate) fn disable_no_refcount(&self) {
        critical_section::with(|cs| self.disable_with_cs_no_refcount(cs))
    }

    /// Whether this peripheral has a Stop-mode clock enable bit.
    #[cfg(feature = "low-power")]
    #[allow(dead_code)]
    pub(crate) const fn has_stop_clock(&self) -> bool {
        self.stop_enable_offset_or_0xff != 0xff
    }

    /// Enable the peripheral's Stop-mode clock (`*SMENR`/`*LPENR`/`*STPENR`).
    ///
    /// Keeps the bus/kernel clock available in Stop so the peripheral can
    /// operate and wake the CPU. No-op when the peripheral has no such bit.
    /// This is a raw bit set/clear, not a refcount; callers must pair it
    /// with [`Self::disable_stop_clock`] when they are done.
    #[cfg(feature = "low-power")]
    #[allow(dead_code)]
    pub(crate) fn enable_stop_clock(&self) {
        if !self.has_stop_clock() {
            return;
        }
        critical_section::with(|_| unsafe {
            let ptr = self.stop_enable_ptr();
            let val = ptr.read_volatile();
            ptr.write_volatile(val | (1u32 << self.stop_enable_bit));
            trace!(
                "rcc: stop clock enabled 0x{:x}:{}",
                self.stop_enable_offset_or_0xff, self.stop_enable_bit
            );
        });
    }

    /// Disable the peripheral's Stop-mode clock.
    #[cfg(feature = "low-power")]
    #[allow(dead_code)]
    pub(crate) fn disable_stop_clock(&self) {
        if !self.has_stop_clock() {
            return;
        }
        critical_section::with(|_| unsafe {
            let ptr = self.stop_enable_ptr();
            let val = ptr.read_volatile();
            ptr.write_volatile(val & !(1u32 << self.stop_enable_bit));
            trace!(
                "rcc: stop clock disabled 0x{:x}:{}",
                self.stop_enable_offset_or_0xff, self.stop_enable_bit
            );
        });
    }

    #[allow(dead_code)]
    pub(crate) fn wake_guard(&self) -> WakeGuard {
        WakeGuard::new(
            #[cfg(feature = "low-power")]
            self.stop_mode,
        )
    }

    const fn reset_ptr(&self) -> Option<*mut u32> {
        if self.reset_offset_or_0xff != 0xff {
            Some(unsafe { (RCC.as_ptr() as *mut u32).add(self.reset_offset_or_0xff as _) })
        } else {
            None
        }
    }

    const fn enable_ptr(&self) -> *mut u32 {
        #[cfg(all(stm32wl5x, feature = "_core-cm0p"))]
        unsafe {
            (RCC.as_ptr() as *mut u32).add(self.enable_offset as _).add(0x100 / 4)
        }

        #[cfg(not(all(stm32wl5x, feature = "_core-cm0p")))]
        unsafe {
            (RCC.as_ptr() as *mut u32).add(self.enable_offset as _)
        }
    }

    #[cfg(feature = "low-power")]
    const fn stop_enable_ptr(&self) -> *mut u32 {
        #[cfg(all(stm32wl5x, feature = "_core-cm0p"))]
        unsafe {
            (RCC.as_ptr() as *mut u32)
                .add(self.stop_enable_offset_or_0xff as _)
                .add(0x100 / 4)
        }

        #[cfg(not(all(stm32wl5x, feature = "_core-cm0p")))]
        unsafe {
            (RCC.as_ptr() as *mut u32).add(self.stop_enable_offset_or_0xff as _)
        }
    }
}

#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct WakeGuard {
    #[cfg(feature = "low-power")]
    stop_mode: StopMode,
}

impl Clone for WakeGuard {
    fn clone(&self) -> Self {
        Self::new(
            #[cfg(feature = "low-power")]
            self.stop_mode,
        )
    }
}

impl WakeGuard {
    pub fn new(#[cfg(feature = "low-power")] stop_mode: StopMode) -> Self {
        #[cfg(feature = "low-power")]
        critical_section::with(|cs| increment_stop_refcount(cs, stop_mode));

        Self {
            #[cfg(feature = "low-power")]
            stop_mode,
        }
    }

    /// Keeps the chip out of every Stop mode.
    pub(crate) fn no_stop() -> Self {
        Self::new(
            #[cfg(feature = "low-power")]
            StopMode::Stop1,
        )
    }
}

impl Drop for WakeGuard {
    fn drop(&mut self) {
        #[cfg(feature = "low-power")]
        critical_section::with(|cs| decrement_stop_refcount(cs, self.stop_mode));
    }
}

impl From<WakeGuard> for MaybeWakeGuard {
    fn from(wake_guard: WakeGuard) -> Self {
        #[cfg(not(feature = "low-power"))]
        let _ = wake_guard;

        MaybeWakeGuard {
            #[cfg(feature = "low-power")]
            stop_mode: wake_guard.stop_mode,
            #[cfg(feature = "low-power")]
            enabled: false,
        }
    }
}

pub struct MaybeWakeGuard {
    #[cfg(feature = "low-power")]
    stop_mode: StopMode,
    #[cfg(feature = "low-power")]
    enabled: bool,
}

impl MaybeWakeGuard {
    #[doc(hidden)]
    pub const fn const_no_stop() -> Self {
        Self {
            #[cfg(feature = "low-power")]
            stop_mode: StopMode::Stop1,
            #[cfg(feature = "low-power")]
            enabled: false,
        }
    }

    pub fn enable(&mut self) {
        #[cfg(feature = "low-power")]
        if !core::mem::replace(&mut self.enabled, true) {
            critical_section::with(|cs| increment_stop_refcount(cs, self.stop_mode));
        }
    }

    pub fn disable(&mut self) {
        #[cfg(feature = "low-power")]
        if core::mem::replace(&mut self.enabled, false) {
            critical_section::with(|cs| decrement_stop_refcount(cs, self.stop_mode));
        }
    }
}

impl Drop for MaybeWakeGuard {
    fn drop(&mut self) {
        self.disable();
    }
}

#[allow(unused)]
mod util {
    use crate::time::Hertz;

    pub fn calc_pclk<D>(hclk: Hertz, ppre: D) -> (Hertz, Hertz)
    where
        Hertz: core::ops::Div<D, Output = Hertz>,
    {
        let pclk = hclk / ppre;
        let pclk_tim = if hclk == pclk { pclk } else { pclk * 2u32 };
        (pclk, pclk_tim)
    }

    pub fn all_equal<T: Eq>(mut iter: impl Iterator<Item = T>) -> bool {
        let Some(x) = iter.next() else { return true };
        if !iter.all(|y| y == x) {
            return false;
        }
        true
    }

    pub fn get_equal<T: Eq>(mut iter: impl Iterator<Item = T>) -> Result<Option<T>, ()> {
        let Some(x) = iter.next() else { return Ok(None) };
        if !iter.all(|y| y == x) {
            return Err(());
        }
        Ok(Some(x))
    }

    #[allow(dead_code)]
    /// Computes VCO frequency for PLLs with a 13-bit fractional multiplier (`fracn < 8192`).
    pub fn calc_pll_vco(ref_clk: Hertz, mul: u16, fracn: Option<u16>) -> Hertz {
        match fracn {
            Some(fracn) => {
                assert!(fracn < 8192);
                let vco_hz = ((u64::from(ref_clk.0) * ((u64::from(mul) << 13) + u64::from(fracn))) >> 13) as u32;
                Hertz::hz(vco_hz)
            }
            None => ref_clk * u32::from(mul),
        }
    }
}

/// Get the kernel clock frequency of the peripheral `T`.
///
/// # Panics
///
/// Panics if the clock is not active.
pub fn frequency<T: RccPeripheral>() -> Hertz {
    T::frequency()
}

/// Enables and resets peripheral `T` without incrementing refcount.
///
/// # Safety
///
/// Peripheral must not be in use.
// TODO: should this be `unsafe`?
#[allow(dead_code)]
pub(crate) fn enable_and_reset_with_cs_no_refcount<T: RccPeripheral>(cs: CriticalSection) {
    let _ = T::RCC_INFO.enable_and_reset_with_cs_no_refcount(cs);
}

/// Enables and resets peripheral `T`.
///
/// # Safety
///
/// Peripheral must not be in use.
// TODO: should this be `unsafe`?
pub fn enable_and_reset_with_cs<T: RccPeripheral>(cs: CriticalSection) {
    let _ = T::RCC_INFO.enable_and_reset_with_cs(cs);
}

/// Enables and clears the reset for peripheral `T` without incrementing refcount.
///
/// # Safety
///
/// The peripheral can be in use since this does not reset it
#[allow(dead_code)]
pub(crate) fn enable_with_cs_no_refcount<T: RccPeripheral>(cs: CriticalSection) {
    T::RCC_INFO.enable_with_cs_no_refcount(cs);
}

/// Enables and clears the reset for peripheral `T`.
///
/// # Safety
///
/// The peripheral can be in use since this does not reset it
pub fn enable_with_cs<T: RccPeripheral>(cs: CriticalSection) {
    T::RCC_INFO.enable_with_cs(cs);
}

/// Disables peripheral `T`.
///
/// # Safety
///
/// Peripheral must not be in use.
// TODO: should this be `unsafe`?
pub fn disable_with_cs<T: RccPeripheral>(cs: CriticalSection) {
    let _ = T::RCC_INFO.disable_with_cs(cs);
}

/// Enables and resets peripheral `T`.
///
/// # Safety
///
/// Peripheral must not be in use.
// TODO: should this be `unsafe`?
pub fn enable_and_reset<T: RccPeripheral>() {
    T::RCC_INFO.enable_and_reset();
}

/// Disables peripheral `T`.
///
/// # Safety
///
/// Peripheral must not be in use.
// TODO: should this be `unsafe`?
pub fn disable<T: RccPeripheral>() {
    T::RCC_INFO.disable();
}

/// Disables peripheral `T` without releasing its Stop blocker.
#[allow(dead_code)]
pub(crate) fn disable_no_refcount<T: RccPeripheral>() {
    T::RCC_INFO.disable_no_refcount();
}

/// Re-initialize the `embassy-stm32` clock configuration with the provided configuration.
///
/// This is useful when you need to alter the CPU clock after configuring peripherals.
/// For instance, configure an external clock via spi or i2c.
///
/// Please not this only re-configures the rcc and the time driver (not GPIO, EXTI, etc).
///
/// This should only be called after `init`.
#[cfg(not(feature = "_dual-core"))]
pub fn reinit(config: Config, _rcc: &'_ mut crate::Peri<'_, crate::peripherals::RCC>) {
    critical_section::with(|cs| {
        init_rcc(cs, config);

        // must be after rcc init
        #[cfg(feature = "_time-driver")]
        crate::time_driver::init(cs);
    })
}

pub(crate) fn init_rcc(_cs: CriticalSection, config: Config) {
    unsafe {
        init(config);

        #[cfg(feature = "low-power")]
        set_stop_restore(Some(StopRestore::capture()));
    }
}

/// Calculate intermediate prescaler number used to calculate peripheral prescalers
///
/// This function is intended to calculate a number indicating a minimum division
/// necessary to result in a frequency lower than the provided `freq_max`.
///
/// The returned value indicates the `val + 1` divider is necessary to result in
/// the output frequency that is below the maximum provided.
///
/// For example:
/// 0 = divider of 1 => no division necessary as the input frequency is below max
/// 1 = divider of 2 => division by 2 necessary
/// ...
///
/// The provided max frequency is inclusive. So if `freq_in == freq_max` the result
/// will be 0, indicating that no division is necessary. To accomplish that we subtract
/// 1 from the input frequency so that the integer rounding plays in our favor.
///
/// For example:
/// Let the input frequency be 110 and the max frequency be 55.
/// If we naiively do `110/55 = 2` the renult will indicate that we need a divider by 3
/// which in reality will be rounded up to 4 as usually a 3 division is not available.
/// In either case the resulting frequency will be either 36 or 27 which is lower than
/// what we would want. The result should be 1.
/// If we do the following instead `109/55 = 1` indicating that we need a divide by 2
/// which will result in the correct 55.
#[allow(unused)]
pub(crate) fn raw_prescaler(freq_in: u32, freq_max: u32) -> u32 {
    freq_in.saturating_sub(1) / freq_max
}
