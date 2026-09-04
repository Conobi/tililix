//! Injectable id allocation and the session/window id newtypes.
//!
//! Ids are newtypes so a `SessionId` can never be used where a `WindowId` is
//! meant. Allocation is injectable: production points [`IdSource`] at
//! `Uuid::new_v4`; tests use a monotonic counter for reproducible, shrinkable
//! property runs. Pane ids are a transparent newtype too, minted through the
//! same source.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use uuid::Uuid;

/// A session identifier. Serializes transparently as its inner uuid so it can
/// key a JSON object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub Uuid);

/// A window identifier. Serializes transparently as its inner uuid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowId(pub Uuid);

/// A pane identifier. Serializes transparently as its inner uuid — identical
/// JSON to the former `type PaneId = Uuid`, so existing files and the DnD MIME
/// payload (`PaneId::to_string()` / `FromStr`) are unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneId(pub Uuid);

impl PaneId {
    /// The placeholder id `PanedModel` uses transiently inside a mutation;
    /// never a live leaf.
    pub const fn nil() -> Self {
        PaneId(Uuid::nil())
    }

    /// Whether this is the transient placeholder id.
    pub fn is_nil(self) -> bool {
        self.0.is_nil()
    }
}

impl fmt::Display for PaneId {
    /// Formats as the hyphenated uuid, exactly as `Uuid::Display`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl FromStr for PaneId {
    type Err = uuid::Error;

    /// Parses with `Uuid::parse_str`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s).map(PaneId)
    }
}

/// The injectable allocator for every fresh pane, session, and window id.
///
/// `Random` yields `Uuid::new_v4` (production). `Counter` yields a strictly
/// monotonic sequence of `Uuid::from_u128` values (tests), starting at 1 so the
/// first id never collides with the `PaneId::nil()` placeholder `PanedModel` uses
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
        PaneId(self.next())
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
        let set: std::collections::HashSet<uuid::Uuid> =
            [p1.0, p2.0, s1.0, w1.0].into_iter().collect();
        assert_eq!(set.len(), 4, "the counter must not repeat across id kinds");
        assert!(
            !p1.is_nil(),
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

    #[test]
    fn pane_id_transparent_roundtrip_and_display_agree_with_uuid() {
        let raw = uuid::Uuid::from_u128(42);
        let id = PaneId(raw);
        assert_eq!(
            id.to_string(),
            raw.to_string(),
            "Display is the hyphenated uuid"
        );
        let json = serde_json::to_string(&id).expect("serialize");
        assert_eq!(
            json,
            serde_json::to_string(&raw).expect("serialize uuid"),
            "transparent: identical JSON to the bare uuid"
        );
        let back: PaneId = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, id);
        let parsed: PaneId = raw.to_string().parse().expect("FromStr");
        assert_eq!(parsed, id, "FromStr agrees with Uuid::parse_str");
        assert!("not-a-uuid".parse::<PaneId>().is_err());
    }

    #[test]
    fn pane_id_nil_is_never_minted_by_the_counter() {
        assert!(PaneId::nil().is_nil());
        assert_eq!(PaneId::nil().0, uuid::Uuid::nil());
        let mut ids = IdSource::counter();
        assert!(!ids.new_pane().is_nil());
    }
}
