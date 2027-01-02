//! Run this with different `chip-cores-*` and `program-cores-*` features.

use embassy_cores::{CHIP_CORES, PROGRAM_CORES, chip_core_id, program_core_id};

#[cfg(feature = "chip-cores-2")]
mod driver {
    use std::cell::Cell;

    use embassy_cores::{CHIP_CORES, Driver, PROGRAM_CORES};

    std::thread_local! {
        pub static CORE: Cell<usize> = const { Cell::new(FIRST) };
    }

    /// The last cores of the chip run this program.
    pub const FIRST: usize = CHIP_CORES - PROGRAM_CORES;

    struct TestDriver;

    impl Driver for TestDriver {
        fn program_core_id() -> usize {
            CORE.get() - FIRST
        }

        fn chip_core_id() -> usize {
            CORE.get()
        }
    }

    embassy_cores::cores_impl!(TestDriver);
}

/// The largest number whose feature is enabled.
macro_rules! largest {
    ($($n:literal $feature:literal),* $(,)?) => {
        [(1, true), $(($n, cfg!(feature = $feature))),*].iter().filter(|f| f.1).map(|f| f.0).max().unwrap()
    };
}

#[test]
fn numbers() {
    let program = largest!(
        2 "program-cores-2",
        3 "program-cores-3",
        4 "program-cores-4",
        5 "program-cores-5",
        6 "program-cores-6",
        7 "program-cores-7",
        8 "program-cores-8",
    );
    let chip = largest!(
        2 "chip-cores-2",
        3 "chip-cores-3",
        4 "chip-cores-4",
        5 "chip-cores-5",
        6 "chip-cores-6",
        7 "chip-cores-7",
        8 "chip-cores-8",
    );

    assert_eq!(PROGRAM_CORES, program);
    assert_eq!(CHIP_CORES, chip);
}

#[cfg(not(feature = "chip-cores-2"))]
#[test]
fn one_core() {
    assert_eq!(chip_core_id(), 0);
    assert_eq!(program_core_id(), 0);
}

#[cfg(feature = "chip-cores-2")]
#[test]
fn all_cores() {
    for id in 0..PROGRAM_CORES {
        driver::CORE.set(driver::FIRST + id);

        assert_eq!(chip_core_id(), driver::FIRST + id);
        assert_eq!(program_core_id(), id);
    }
}
