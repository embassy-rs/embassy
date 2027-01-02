#![no_std]
#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

/// One more than the number of enabled features. Each feature enables the smaller ones.
macro_rules! cores {
    ($($feature:literal)*) => { 1 $(+ cfg!(feature = $feature) as usize)* };
}

/// Number of cores that run this program, and share its `static`s.
///
/// Use it for the size of per-core arrays, with [`program_core_id()`] as the index.
pub const PROGRAM_CORES: usize = cores!(
    "program-cores-2"
    "program-cores-3"
    "program-cores-4"
    "program-cores-5"
    "program-cores-6"
    "program-cores-7"
    "program-cores-8"
);

/// Number of all cores of the chip, also those that run another program.
///
/// Use it for data which these programs share, with [`chip_core_id()`] as the index.
pub const CHIP_CORES: usize = cores!(
    "chip-cores-2"
    "chip-cores-3"
    "chip-cores-4"
    "chip-cores-5"
    "chip-cores-6"
    "chip-cores-7"
    "chip-cores-8"
);

/// The current core among those that run this program, less than [`PROGRAM_CORES`].
///
/// It is always 0 if the other cores of the chip run other programs.
#[inline]
pub fn program_core_id() -> usize {
    cfg_select! {
        feature = "program-cores-2" => Cores::program_core_id(),
        _ => 0,
    }
}

/// The current core among all cores of the chip, less than [`CHIP_CORES`].
///
/// It is not always less than [`PROGRAM_CORES`].
#[inline]
pub fn chip_core_id() -> usize {
    cfg_select! {
        feature = "chip-cores-2" => Cores::chip_core_id(),
        _ => 0,
    }
}

unitrait::unitrait! {
    /// The cores of a platform. Only needed for chips with more than one.
    #[symbol_prefix = "_embassy_cores"]
    pub trait Driver {
        /// The core that runs this code, see [`program_core_id()`]. Must be less than
        /// [`PROGRAM_CORES`].
        fn program_core_id() -> usize;

        /// The core that runs this code, see [`chip_core_id()`]. Must be less than [`CHIP_CORES`].
        fn chip_core_id() -> usize;
    }

    struct Cores;

    /// Register a type as the global [`Driver`].
    ///
    /// This must be done exactly once in the crate tree, usually by the HAL.
    macro cores_impl(path = $crate);
}
