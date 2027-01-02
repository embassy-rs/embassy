//! Core which this HAL runs on, for `embassy-cores`.

struct Cores;

impl embassy_cores::Driver for Cores {
    #[inline(always)]
    fn program_core_id() -> usize {
        0
    }

    #[inline(always)]
    fn chip_core_id() -> usize {
        // The HAL only supports the first core.
        0
    }
}

embassy_cores::cores_impl!(Cores);
