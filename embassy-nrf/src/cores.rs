//! Core which this HAL runs on, for `embassy-cores`.

struct Cores;

impl embassy_cores::Driver for Cores {
    #[inline(always)]
    fn program_core_id() -> usize {
        0
    }

    #[inline(always)]
    fn chip_core_id() -> usize {
        // The application core is the first one. On the nRF54L the second one is the FLPR.
        cfg_select! {
            feature = "_nrf5340-net" => 1,
            _ => 0,
        }
    }
}

embassy_cores::cores_impl!(Cores);
