//! Resolving a DECRQCRA request into a rectangle, and answering it from the engine.

use tililix_engine::engine::{ChecksumFlags, Rect};

use crate::engine::EngineSubject;
use crate::intercept::{ChecksumSource, RawRect};
use crate::subject::Subject;
use crate::types::Size;

/// libghostty's `limit`: omitted (0) takes `default`, the origin margin is added, the result is
/// clamped to `1..=max`.
fn limit(v: u16, default: u16, margin: u16, max: u16) -> u16 {
    let n = if v == 0 { default } else { v };
    n.saturating_add(margin).clamp(1, max.max(1))
}

/// The 0-based rectangle a DECRQCRA request names, `None` when it is empty.
///
/// `margins` are the 0-based top and left scroll margins, applied only while origin mode is on.
pub fn resolve_rect(raw: RawRect, margins: Option<(u16, u16)>, size: Size) -> Option<Rect> {
    let (rows, cols) = (size.rows, size.cols);
    if rows == 0 || cols == 0 {
        return None;
    }
    let (top_margin, left_margin) = margins.unwrap_or((0, 0));
    let top = limit(raw.top, 1, top_margin, rows);
    let left = limit(raw.left, 1, left_margin, cols);
    let bottom = limit(raw.bottom, rows, top_margin, rows);
    let right = limit(raw.right, cols, left_margin, cols);
    if top > bottom || left > right {
        return None;
    }
    Some(Rect {
        top: top - 1,
        left: left - 1,
        bottom: bottom - 1,
        right: right - 1,
    })
}

/// The most DECRQCRA requests one run may ask; each costs the rectangle's cell count.
pub const MAX_REQUESTS: u32 = 100_000;

/// Answers DECRQCRA from [`tililix_engine::engine::Engine::rect_checksum`].
#[derive(Debug, Default)]
pub struct EngineChecksum {
    asked: u32,
}

impl EngineChecksum {
    /// A source that has answered nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests answered so far.
    pub fn asked(&self) -> u32 {
        self.asked
    }

    /// Whether the request cap was reached.
    pub fn flooded(&self) -> bool {
        self.asked > MAX_REQUESTS
    }
}

impl ChecksumSource<EngineSubject> for EngineChecksum {
    fn checksum(&mut self, subject: &mut EngineSubject, rect: RawRect, flags: u8) -> u16 {
        self.asked = self.asked.saturating_add(1);
        if self.flooded() {
            return 0;
        }
        let engine = subject.engine();
        resolve_rect(rect, engine.origin_margins(), subject.size()).map_or(0, |r| {
            engine.rect_checksum(r, ChecksumFlags::from_bits(flags))
        })
    }
}
