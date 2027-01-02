#[cfg(all(
    not(feature = "time-driver-timer1"),
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime"),
    feature = "time-driver",
    feature = "_rp235x"
))]
#[test]
fn timer0_is_unavailable_when_owned_by_embassy_time() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/timer0_owned_by_embassy.rs");
}

#[cfg(all(
    feature = "time-driver-timer1",
    not(feature = "time-driver-aon"),
    not(feature = "time-driver-mtime"),
    feature = "time-driver",
    feature = "_rp235x"
))]
#[test]
fn timer1_is_unavailable_when_owned_by_embassy_time() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/timer1_owned_by_embassy.rs");
}
