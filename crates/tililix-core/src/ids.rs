//! Injectable id allocation and the session/window id newtypes.
//!
//! Ids are newtypes so a `SessionId` can never be used where a `WindowId` is
//! meant. Allocation is injectable: production points [`IdSource`] at
//! `Uuid::new_v4`; tests use a monotonic counter for reproducible, shrinkable
//! property runs. Pane ids stay `= Uuid` for churn-avoidance but are still
//! minted through the same source.

use crate::types::PaneId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A session identifier. Serializes transparently as its inner uuid so it can
/// key a JSON object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub Uuid);

/// A window identifier. Serializes transparently as its inner uuid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowId(pub Uuid);

/// The injectable allocator for every fresh pane, session, and window id.
///
/// `Random` yields `Uuid::new_v4` (production). `Counter` yields a strictly
/// monotonic sequence of `Uuid::from_u128` values (tests), starting at 1 so the
/// first id never collides with the `Uuid::nil()` placeholder `PanedModel` uses
/// transiently during mutation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IdSource {
    /// Cryptographically-random v4 uuids.
    Random,
    /// A monotonic counter; the payload is the next value to hand out.
    Counter(u64),
}

impl IdSource {
    /// Returns a production allocator backed by `Uuid::new_v4`.
    pub fn random() -> Self {
        IdSource::Random
    }

    /// Returns a deterministic allocator whose first id is `Uuid::from_u128(1)`.
    pub fn counter() -> Self {
        IdSource::Counter(1)
    }

    /// Yields the next raw uuid, advancing the counter when counter-backed.
    fn next(&mut self) -> Uuid {
        match self {
            IdSource::Random => Uuid::new_v4(),
            IdSource::Counter(n) => {
                let id = Uuid::from_u128(*n as u128);
                *n += 1;
                id
            }
        }
    }

    /// Allocates a fresh pane id.
    pub fn new_pane(&mut self) -> PaneId {
        self.next()
    }

    /// Allocates a fresh session id.
    pub fn new_session(&mut self) -> SessionId {
        SessionId(self.next())
    }

    /// Allocates a fresh window id.
    pub fn new_window(&mut self) -> WindowId {
        WindowId(self.next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_source_yields_distinct_monotonic_ids() {
        let mut ids = IdSource::counter();
        let p1 = ids.new_pane();
        let p2 = ids.new_pane();
        let s1 = ids.new_session();
        let w1 = ids.new_window();
        let set: std::collections::HashSet<uuid::Uuid> = [p1, p2, s1.0, w1.0].into_iter().collect();
        assert_eq!(set.len(), 4, "the counter must not repeat across id kinds");
        assert_ne!(
            p1,
            uuid::Uuid::nil(),
            "the first id must not collide with the nil placeholder"
        );
    }

    #[test]
    fn random_source_yields_distinct_ids() {
        let mut ids = IdSource::random();
        assert_ne!(ids.new_pane(), ids.new_pane());
    }

    #[test]
    fn ids_serde_roundtrip_is_transparent() {
        let sid = SessionId(uuid::Uuid::from_u128(7));
        let json = serde_json::to_string(&sid).expect("serialize");
        assert_eq!(
            json, "\"00000000-0000-0000-0000-000000000007\"",
            "a transparent newtype serializes as the bare uuid string"
        );
        let back: SessionId = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, sid);
    }
}
