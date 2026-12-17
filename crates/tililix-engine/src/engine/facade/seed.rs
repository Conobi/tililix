//! The one place the engine asks the OS for entropy: the table hash seed of a product engine.

use std::hash::BuildHasher;
use std::num::NonZeroU64;

/// Replaces a zero hash with a fixed odd number, so the result is never zero.
const FALLBACK: NonZeroU64 = match NonZeroU64::new(0x9E37_79B9_7F4A_7C15) {
    Some(n) => n,
    None => NonZeroU64::MIN,
};

/// A seed that differs on every call and from run to run.
///
/// `RandomState::new()` carries per-process OS keys; hashing a fixed value folds them into 64 bits.
// The single reviewed use of `RandomState`: a seed source, never a table hasher.
#[allow(clippy::disallowed_types)]
pub(super) fn fresh() -> NonZeroU64 {
    let hash = std::collections::hash_map::RandomState::new().hash_one(0x0074_696c_696c_6978_u64);
    NonZeroU64::new(hash).unwrap_or(FALLBACK)
}
