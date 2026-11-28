//! Helpers for implementing isochronous usb transfers

use core::num::NonZeroU32;

/// The slot [`IsoSchedule::offer`] picked, including the frame-counter value to arm.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct IsoOffer {
    /// Target frame-counter value of the slot, in `0..span`.
    pub frame: u32,
    /// Service intervals left empty by the writer before this slot, if any.
    pub skipped: Option<NonZeroU32>,
}

impl IsoOffer {
    /// A slot at `frame` on the frame counter, with `skipped` empty intervals before it.
    pub const fn new(frame: u32, skipped: Option<NonZeroU32>) -> Self {
        Self { frame, skipped }
    }
}

/// Next isochronous IN slot, aligned to the bus frame clock and host polling phase.
///
/// Service intervals occur every `interval` ticks of a frame counter of modulus `span`
/// (2048 at full speed, 16384 at high speed). `interval` should divide `span` (true for all
/// USB power-of-two intervals).
///
/// For `interval == 1`, every tick is a service interval and the phase is trivially `0`.
/// For `interval > 1`, the USB host chooses an arbitrary phase in `0..interval` when scheduling
/// the endpoint. Until [`lock_phase`](Self::lock_phase) is called with the frame of a completed
/// IN transfer, the schedule paces at `interval` ticks with provisional phase `0`. Once locked,
/// all subsequent slots align to `frame % interval == phase` until [`reset`](Self::reset).
///
/// A gap of more than one revolution of the frame counter is counted as a single wrap.
#[derive(Clone, Debug)]
pub struct IsoSchedule {
    /// Frame counter at the last offer, in `0..span`.
    last_now: u32,
    /// Last offered slot, in ticks after `last_now`.
    last_frame: i32,
    /// Last accepted slot, in ticks after `last_now`.
    last_written: i32,
    /// Host polling phase, valid once `LOCKED`.
    phase: u16,
    flags: u8,
}

const OBSERVED: u8 = 1 << 0;
const OFFERED: u8 = 1 << 1;
const WRITTEN: u8 = 1 << 2;
const LOCKED: u8 = 1 << 3;

impl IsoSchedule {
    /// A schedule that has not offered a slot yet.
    pub const fn new() -> Self {
        Self {
            last_now: 0,
            last_frame: 0,
            last_written: 0,
            phase: 0,
            flags: 0,
        }
    }

    /// Clear all tracking state, including any locked host phase.
    ///
    /// Call when the endpoint is disabled or the bus resets.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Lock the host polling phase from a completed IN transfer at `frame`.
    ///
    /// Subsequent calls while already locked have no effect until [`reset`](Self::reset).
    pub fn lock_phase(&mut self, frame: u32, interval: u32) {
        if self.flags & LOCKED == 0 {
            self.phase = (frame % interval.max(1)) as u16;
            self.flags |= LOCKED;
        }
    }

    /// Offer the next slot when the frame counter reads `now`.
    ///
    /// `interval` is the service interval in frame-counter ticks, at least 1 and less than
    /// `span`. `span` is the counter modulus. `now` is taken modulo `span`.
    pub fn offer(&mut self, now: u32, interval: u32, span: u32) -> IsoOffer {
        let span = span.max(1);
        let now = now % span;
        self.observe(now, span);

        let interval = i64::from(interval.max(1));
        let phase = if self.flags & LOCKED != 0 {
            i64::from(self.phase) % interval
        } else {
            0
        };
        // First offset past `now` and the last write that lands on `phase`.
        let written = (self.flags & WRITTEN != 0).then_some(i64::from(self.last_written));
        let min = match written {
            Some(written) => (written + interval).max(1),
            None => 1,
        };
        let rem = (i64::from(now) + min) % interval;
        let offset = min + (phase - rem).rem_euclid(interval);

        // Cumulative since the last write; nothing counts as skipped before the first one.
        let skipped = written.and_then(|written| {
            let gaps = ((offset - written) / interval - 1).clamp(0, i64::from(u32::MAX));
            NonZeroU32::new(gaps as u32)
        });

        self.last_frame = offset as i32;
        self.flags |= OFFERED;

        IsoOffer::new(((i64::from(now) + offset) % i64::from(span)) as u32, skipped)
    }

    /// Record a write attempt for the most recently offered slot.
    /// Later offers count skipped intervals after this slot, even if the write failed.
    pub fn accept(&mut self) {
        if self.flags & OFFERED != 0 {
            self.last_written = self.last_frame;
            self.flags |= WRITTEN;
        }
    }

    // Re-bases the offsets on `now`; a smaller sample is the next revolution.
    fn observe(&mut self, now: u32, span: u32) {
        if self.flags & OBSERVED != 0 {
            let ticks = forward(self.last_now, now, span) as i32;
            self.last_frame = self.last_frame.saturating_sub(ticks);
            self.last_written = self.last_written.saturating_sub(ticks);
        }
        self.last_now = now;
        self.flags |= OBSERVED;
    }

    #[cfg(test)]
    fn phase(&self) -> Option<u32> {
        (self.flags & LOCKED != 0).then_some(u32::from(self.phase))
    }
}

impl Default for IsoSchedule {
    fn default() -> Self {
        Self::new()
    }
}

/// Ticks of the frame counter from `from` forward to `to`, in `0..span`.
pub const fn forward(from: u32, to: u32, span: u32) -> u32 {
    let span = if span == 0 { 1 } else { span };
    (to % span + span - from % span) % span
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_one_offers_the_next_tick_then_the_one_after_it() {
        let mut schedule = IsoSchedule::new();
        let first = schedule.offer(10, 1, 2048);
        assert_eq!(first.frame, 11);
        assert_eq!(first.skipped, None);

        schedule.accept();
        let next = schedule.offer(11, 1, 2048);
        assert_eq!(next.frame, 12);
        assert_eq!(next.skipped, None);
    }

    #[test]
    fn a_late_writer_skips_the_gap_instead_of_the_slots_it_missed_one_by_one() {
        let mut schedule = IsoSchedule::new();
        let first = schedule.offer(10, 1, 2048);
        assert_eq!(first.frame, 11);
        schedule.accept();

        // Thirty ticks pass with nothing queued. The offered slot is the next one that has
        // not started, and the thirty in between were left empty.
        let resumed = schedule.offer(41, 1, 2048);
        assert_eq!(resumed.frame, 42);
        assert_eq!(resumed.skipped, NonZeroU32::new(30));
    }

    #[test]
    fn holding_a_slot_that_is_still_ahead_does_not_count_as_skipped() {
        let mut schedule = IsoSchedule::new();
        let first = schedule.offer(5, 8, 16384);
        assert_eq!(first.frame, 8);
        assert_eq!(first.skipped, None);

        let again = schedule.offer(7, 8, 16384);
        assert_eq!(again.frame, 8);
        assert_eq!(again.skipped, None);
    }

    #[test]
    fn an_accepted_slot_followed_by_next_interval_is_not_a_skip() {
        let mut schedule = IsoSchedule::new();
        let first = schedule.offer(0, 8, 16384);
        assert_eq!(first.frame, 8);
        schedule.accept();

        let next = schedule.offer(8, 8, 16384);
        assert_eq!(next.frame, 16);
        assert_eq!(next.skipped, None);
    }

    #[test]
    fn nothing_counts_as_skipped_before_the_first_write() {
        let mut schedule = IsoSchedule::new();
        let first = schedule.offer(0, 8, 16384);
        assert_eq!(first.frame, 8);

        let next = schedule.offer(40, 8, 16384);
        assert_eq!(next.frame, 48);
        assert_eq!(next.skipped, None);
    }

    #[test]
    fn an_offered_slot_that_was_not_queued_counts_as_skipped_once_it_starts() {
        let mut schedule = IsoSchedule::new();
        schedule.offer(0, 8, 16384);
        schedule.accept();
        let first = schedule.offer(8, 8, 16384);
        assert_eq!(first.frame, 16);

        let next = schedule.offer(16, 8, 16384);
        assert_eq!(next.frame, 24);
        assert_eq!(next.skipped, NonZeroU32::new(1));
    }

    #[test]
    fn repeated_offers_report_the_count_since_the_write_not_a_sum() {
        let mut schedule = IsoSchedule::new();
        schedule.offer(10, 1, 2048);
        schedule.accept();

        assert_eq!(schedule.offer(14, 1, 2048).skipped, NonZeroU32::new(3));
        assert_eq!(schedule.offer(20, 1, 2048).skipped, NonZeroU32::new(9));
    }

    #[test]
    fn the_frame_counter_wrapping_keeps_scheduling_forward() {
        let mut schedule = IsoSchedule::new();
        let first = schedule.offer(15, 1, 16);
        assert_eq!(first.frame, 0);
        assert_eq!(first.skipped, None);
        schedule.accept();

        let next = schedule.offer(0, 1, 16);
        assert_eq!(next.frame, 1);
        assert_eq!(next.skipped, None);
    }

    #[test]
    fn phase_lock_aligns_interval_greater_than_one_without_spurious_skips() {
        for p in 0..8 {
            let mut schedule = IsoSchedule::new();
            let first = schedule.offer(0, 8, 2048);
            assert_eq!(first.frame, 8);
            assert_eq!(first.skipped, None);
            schedule.accept();

            // Host actually polls on frame `8 + p`.
            let polled = 8 + p;
            schedule.lock_phase(polled, 8);
            assert_eq!(schedule.phase(), Some(p));

            // Next ready runs right after the poll at `now = polled`.
            let second = schedule.offer(polled, 8, 2048);
            assert_eq!(second.frame, 16 + p);
            assert_eq!(second.skipped, None);
            schedule.accept();

            // Keeping up at locked phase reports zero skips.
            let third = schedule.offer(16 + p, 8, 2048);
            assert_eq!(third.frame, 24 + p);
            assert_eq!(third.skipped, None);
            schedule.accept();

            // Falling behind by 3 intervals reports 3 skipped.
            let late = schedule.offer(24 + p + 24, 8, 2048);
            assert_eq!(late.frame, 24 + p + 32);
            assert_eq!(late.skipped, NonZeroU32::new(3));
        }
    }

    #[test]
    fn phase_lock_survives_counter_wrap_and_clears_on_reset() {
        let mut schedule = IsoSchedule::new();
        schedule.lock_phase(2043, 8); // phase = 3
        let first = schedule.offer(2043, 8, 2048);
        assert_eq!(first.frame, 3);
        assert_eq!(first.skipped, None);
        schedule.accept();

        let second = schedule.offer(3, 8, 2048);
        assert_eq!(second.frame, 11);
        assert_eq!(second.skipped, None);

        schedule.reset();
        assert_eq!(schedule.phase(), None);
        let fresh = schedule.offer(10, 8, 2048);
        assert_eq!(fresh.frame, 16);
        assert_eq!(fresh.skipped, None);
    }

    #[test]
    fn a_dropped_slot_reports_its_skips_again() {
        let mut schedule = IsoSchedule::new();
        schedule.offer(10, 1, 2048);
        schedule.accept();

        // Three intervals missed; the slot is dropped without a write.
        let dropped = schedule.offer(14, 1, 2048);
        assert_eq!(dropped.frame, 15);
        assert_eq!(dropped.skipped, NonZeroU32::new(3));

        let again = schedule.offer(14, 1, 2048);
        assert_eq!(again.frame, 15);
        assert_eq!(again.skipped, NonZeroU32::new(3));
    }

    #[test]
    fn a_written_interval_is_not_offered_again() {
        let mut schedule = IsoSchedule::new();
        let first = schedule.offer(0, 8, 2048);
        assert_eq!(first.frame, 8);
        schedule.accept();

        // The host collected frame 8 early; the counter still reads 7.
        let next = schedule.offer(7, 8, 2048);
        assert_eq!(next.frame, 16);
        assert_eq!(next.skipped, None);
    }

    #[test]
    fn schedule_is_small() {
        assert_eq!(core::mem::size_of::<IsoSchedule>(), 16);
    }

    #[test]
    fn forward_distance_wraps_with_the_counter() {
        assert_eq!(forward(15, 0, 16), 1);
        assert_eq!(forward(8, 16, 16384), 8);
        assert_eq!(forward(4, 4, 16), 0);
    }
}
