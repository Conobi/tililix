//! The Kitty keyboard path's extension point.

use super::bytes::{KeyBytes, OutputFull};
use super::encode::legacy;
use super::event::{KeyEvent, KeyModes};

/// Encodes `event` when `modes.kitty` has any flag set.
///
/// Contract for the Kitty encoder: the text limit is already enforced (text is at most
/// 128 bytes) and `unshifted` is already sanitised (never a control scalar); Release and
/// composing events arrive here unfiltered, because the Kitty path answers some of them;
/// every byte of text must go through `KeyBytes::push_text`; the output must stay within
/// `KEY_OUT_MAX` (576) bytes. Until that encoder exists this forwards to the legacy flow, so
/// a pane that holds Kitty flags still types.
pub(crate) fn encode_kitty(
    event: &KeyEvent<'_>,
    modes: &KeyModes,
    unshifted: Option<char>,
) -> Result<KeyBytes, OutputFull> {
    legacy(event, modes, unshifted)
}
