use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use crate::Ticks;
use crate::time::Hertz;

/// Nanoseconds, while enabled.
struct StdDriver;

struct State {
    /// The count when it was last enabled or disabled.
    base: u32,
    enabled: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { base: 0, enabled: None });

impl State {
    fn lock() -> MutexGuard<'static, Self> {
        STATE.lock().unwrap()
    }

    fn count(&self) -> u32 {
        let since = self.enabled.map_or(0, |t| t.elapsed().as_nanos() as u32);
        self.base.wrapping_add(since)
    }
}

impl crate::Driver for StdDriver {
    fn enable() {
        State::lock().enabled.get_or_insert_with(Instant::now);
    }

    fn disable() {
        let mut state = State::lock();
        state.base = state.count();
        state.enabled = None;
    }

    fn now() -> Ticks {
        Ticks(State::lock().count())
    }

    fn max() -> Ticks {
        Ticks(u32::MAX)
    }

    fn frequency() -> Hertz {
        Hertz::mhz(1_000)
    }
}

tick_counter_impl!(StdDriver);

#[cfg(test)]
mod tests {
    use std::thread::sleep;
    use std::time::Duration;

    use super::*;
    use crate::TickCounter;

    #[test]
    fn counts_while_enabled() {
        const STEP: Duration = Duration::from_millis(20);

        // Stopped at first.
        let start = TickCounter::now();
        sleep(STEP);
        assert_eq!(TickCounter::now(), start);

        // As fast as it says. Enabled twice, it goes on.
        TickCounter::enable();
        let wall = Instant::now();
        sleep(STEP);
        TickCounter::enable();
        sleep(STEP);
        let ticks = Ticks::now().since(start);
        let expected = wall.elapsed().as_nanos() as f64 * TickCounter::frequency().0 as f64 / 1e9;
        assert!(
            (ticks as f64 / expected - 1.0).abs() < 0.1,
            "{ticks} instead of {expected}"
        );

        // Stopped, it keeps its value, and goes on from there.
        TickCounter::disable();
        let stopped = TickCounter::now();
        sleep(STEP);
        assert_eq!(TickCounter::now(), stopped);
        TickCounter::enable();
        assert!(Ticks::now().since(stopped) < 10_000_000);
    }

    #[test]
    fn wraps_around() {
        let state = State {
            base: u32::MAX,
            enabled: Some(Instant::now() - Duration::from_micros(1)),
        };
        assert!(state.count() < u32::MAX / 2);
    }
}
