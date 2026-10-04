//! Per-pane limits on toast and desktop deliveries.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::Sanitized;

/// At most one toast or desktop delivery per pane in this interval.
pub const MIN_DELIVERY_INTERVAL: Duration = Duration::from_secs(1);
/// An identical (title, body) from the same pane within this window is dropped.
pub const DEDUPE_WINDOW: Duration = Duration::from_secs(5);
/// Distinct events remembered for dedupe. Older ones are forgotten early,
/// so a flood cannot grow the memory.
pub(crate) const DEDUPE_MEMORY: usize = 16;

/// The rate gate's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gate {
    /// Deliver now.
    Now,
    /// Parked as the pane's pending event until [`RateLimiter::deadline`].
    Deferred,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    event: Sanitized,
    flush_at: Instant,
}

/// One pane's toast and desktop limiter, with trailing-edge flush.
#[derive(Debug, Default)]
pub(crate) struct RateLimiter {
    last_delivery: Option<Instant>,
    pending: Option<Pending>,
    /// Accepted events still inside the dedupe window, oldest first.
    pub(crate) recent: VecDeque<(Sanitized, Instant)>,
}

impl RateLimiter {
    /// `false` for a duplicate of an event accepted less than
    /// [`DEDUPE_WINDOW`] ago. Otherwise records `event` and returns `true`.
    pub(crate) fn accept(&mut self, event: &Sanitized, now: Instant) -> bool {
        self.recent
            .retain(|(_, at)| now.saturating_duration_since(*at) < DEDUPE_WINDOW);
        if self.recent.iter().any(|(seen, _)| seen == event) {
            return false;
        }
        if self.recent.len() == DEDUPE_MEMORY {
            self.recent.pop_front();
        }
        self.recent.push_back((event.clone(), now));
        true
    }

    /// Admits a delivery now, or parks `event` as the pending one (replacing
    /// any older pending event) until the interval since the last delivery ends.
    pub(crate) fn gate(&mut self, event: &Sanitized, now: Instant) -> Gate {
        match self.last_delivery {
            Some(last) if now.saturating_duration_since(last) < MIN_DELIVERY_INTERVAL => {
                self.pending = Some(Pending {
                    event: event.clone(),
                    flush_at: last + MIN_DELIVERY_INTERVAL,
                });
                Gate::Deferred
            }
            _ => {
                self.last_delivery = Some(now);
                self.pending = None;
                Gate::Now
            }
        }
    }

    /// When the pending event becomes due, if there is one.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.flush_at)
    }

    /// Takes the pending event once it is due. The flush counts as a delivery.
    pub(crate) fn take_due(&mut self, now: Instant) -> Option<Sanitized> {
        if self.pending.as_ref()?.flush_at > now {
            return None;
        }
        self.last_delivery = Some(now);
        self.pending.take().map(|p| p.event)
    }

    /// Drops the pending event (the pane became focused, or delivery was
    /// switched off).
    pub(crate) fn cancel(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(title: &str) -> Sanitized {
        Sanitized {
            title: title.to_owned(),
            body: String::new(),
        }
    }

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn identical_events_within_five_seconds_are_dropped() {
        let t0 = Instant::now();
        let mut r = RateLimiter::default();
        assert!(r.accept(&n("a"), t0));
        assert!(!r.accept(&n("a"), t0 + ms(4_999)));
        assert!(
            r.accept(&n("a"), t0 + DEDUPE_WINDOW),
            "the window is measured from the first"
        );
        let other_body = Sanitized {
            title: "a".into(),
            body: "x".into(),
        };
        assert!(
            r.accept(&other_body, t0 + DEDUPE_WINDOW),
            "title and body both count"
        );
    }

    #[test]
    fn a_repeat_after_another_event_is_still_a_duplicate() {
        let t0 = Instant::now();
        let mut r = RateLimiter::default();
        assert!(r.accept(&n("a"), t0));
        assert!(r.accept(&n("b"), t0 + ms(100)));
        assert!(!r.accept(&n("a"), t0 + ms(200)));
    }

    #[test]
    fn deliveries_within_a_second_wait_for_the_trailing_edge() {
        let t0 = Instant::now();
        let mut r = RateLimiter::default();
        assert_eq!(r.gate(&n("a"), t0), Gate::Now);
        assert_eq!(r.deadline(), None);
        assert_eq!(r.gate(&n("b"), t0 + ms(300)), Gate::Deferred);
        assert_eq!(r.deadline(), Some(t0 + MIN_DELIVERY_INTERVAL));
        assert_eq!(r.take_due(t0 + ms(999)), None);
        assert_eq!(r.take_due(t0 + ms(1_000)), Some(n("b")));
        assert_eq!(r.deadline(), None);
        assert_eq!(
            r.gate(&n("c"), t0 + ms(1_500)),
            Gate::Deferred,
            "the flush counts as a delivery"
        );
        assert_eq!(r.deadline(), Some(t0 + ms(2_000)));
    }

    #[test]
    fn a_newer_suppressed_event_supersedes_the_pending_one() {
        let t0 = Instant::now();
        let mut r = RateLimiter::default();
        r.gate(&n("a"), t0);
        r.gate(&n("b"), t0 + ms(300));
        r.gate(&n("c"), t0 + ms(600));
        assert_eq!(r.take_due(t0 + ms(1_000)), Some(n("c")));
        assert_eq!(r.take_due(t0 + ms(5_000)), None);
    }

    #[test]
    fn cancel_drops_the_pending_event() {
        let t0 = Instant::now();
        let mut r = RateLimiter::default();
        r.gate(&n("a"), t0);
        r.gate(&n("b"), t0 + ms(300));
        r.cancel();
        assert_eq!(r.deadline(), None);
        assert_eq!(r.take_due(t0 + ms(1_000)), None);
    }

    #[test]
    fn the_dedupe_memory_is_bounded() {
        let t0 = Instant::now();
        let mut r = RateLimiter::default();
        for i in 0..1_000 {
            assert!(r.accept(&n(&i.to_string()), t0));
        }
        assert!(r.recent.len() <= DEDUPE_MEMORY);
    }
}
