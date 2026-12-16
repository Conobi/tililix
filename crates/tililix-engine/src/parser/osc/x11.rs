//! X11 colour names: ASCII case-insensitive lookup in the generated, sorted table.

use super::x11_names::NAMES;
use crate::parser::protocol::Rgb;
use std::cmp::Ordering;

/// The colour called `name` (any ASCII case, internal spaces significant), if X11 has one.
pub(super) fn lookup(name: &[u8]) -> Option<Rgb> {
    let index = NAMES
        .binary_search_by(|(key, _)| compare(key.as_bytes(), name))
        .ok()?;
    let (_, [r, g, b]) = NAMES.get(index)?;
    Some(Rgb::new(*r, *g, *b))
}

/// Orders the table key (already lowercase) against a probe folded to lowercase byte by byte.
fn compare(key: &[u8], probe: &[u8]) -> Ordering {
    key.iter()
        .copied()
        .cmp(probe.iter().map(|b| b.to_ascii_lowercase()))
}
