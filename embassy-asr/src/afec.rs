//! Analog front-end controller (AFEC) helpers.
//!
//! This minimal HAL only needs the shared analog control window: the time
//! driver clears the XO32K power-down bit and RCC enables the AFEC clock
//! before touching oscillator registers.

/// Safe crate-internal access to the vendor-defined AFEC analog window.
///
/// Analog settings are shared by otherwise independent peripherals, so
/// access is serialized and the AFEC clock is enabled on demand.
pub(crate) mod analog {
    use crate::pac;

    /// Run `f` with the AFEC clock enabled and the analog window accessible.
    ///
    /// The callback runs inside a critical section so multi-register updates
    /// are atomic with respect to interrupt handlers using the same window.
    pub(crate) fn with<R>(f: impl FnOnce(&pac::Afec) -> R) -> R {
        critical_section::with(|_| {
            enable_clock_unlocked();
            // SAFETY: the AFEC clock is enabled and the handle is not retained.
            let afec = unsafe { pac::Afec::steal() };
            f(&afec)
        })
    }

    /// Enable the AFEC clock without requiring ownership of its digital block.
    pub(crate) fn enable_clock() {
        critical_section::with(|_| enable_clock_unlocked());
    }

    #[inline]
    fn enable_clock_unlocked() {
        // SAFETY: this handle is used for one critical-section-protected,
        // idempotent clock-bit update and is not retained.
        let rcc = unsafe { pac::Rcc::steal() };
        rcc.cgr0().modify(|_, w| w.afec_clk_en().set_bit());
    }
}
