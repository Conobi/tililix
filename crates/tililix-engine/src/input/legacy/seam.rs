//! The Kitty keyboard path's entry point.

use super::bytes::{KeyBytes, OutputFull};
use super::event::{KeyEvent, KeyModes};

/// Encodes `event` when `modes.kitty` has any flag set.
///
/// Contract: the text limit is already enforced (text is at most 128 bytes) and `unshifted`
/// is already sanitised (never a control scalar); Release and composing events arrive
/// unfiltered, because the Kitty path answers some of them. Only `modes.kitty` is read: the
/// six boolean modes belong to the legacy path. The output is at most 544 bytes (32 + 4
/// per text byte), inside `KEY_OUT_MAX`.
pub(crate) fn encode_kitty(
    event: &KeyEvent<'_>,
    modes: &KeyModes,
    unshifted: Option<char>,
) -> Result<KeyBytes, OutputFull> {
    crate::input::kitty_keys::encode(event, modes.kitty, unshifted)
}
