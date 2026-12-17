//! Typed-text routing: what a commit does, and how a text too long for one key event is sent.

use tililix_engine::input::{
    classify_typed_text, encode_key, Key, KeyEvent, KeyModes, KeyText, KittyFlags, TypedText,
    MAX_KEY_TEXT,
};

use super::KeyOutcome;

/// What the host does with a text the input method committed on its own.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CommitRoute {
    /// Type these bytes: the text with every control scalar dropped.
    Type(Vec<u8>),
    /// The text holds a newline, carriage return or Tab: send the original through the paste policy.
    Paste,
    /// Nothing to send (empty, or only control scalars).
    Nothing,
}

/// Routes a commit through the engine's classification, the one place typed text is judged.
pub(crate) fn commit_route(text: &str) -> CommitRoute {
    match classify_typed_text(text) {
        TypedText::Paste => CommitRoute::Paste,
        TypedText::Text(clean) if clean.is_empty() => CommitRoute::Nothing,
        TypedText::Text(clean) => CommitRoute::Type(clean.into_owned().into_bytes()),
    }
}

/// `text` in pieces of at most [`MAX_KEY_TEXT`] bytes, each ending on a scalar boundary.
pub(super) fn pieces(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = rest.len().min(MAX_KEY_TEXT);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some(piece)
    })
}

/// True for a key whose own bytes matter and that has no character: arrows, Enter, F-keys. Such
/// an event keeps its bytes when its text is too long; every other event is typed text.
pub(super) fn is_function_key(key: Key, unshifted: Option<char>) -> bool {
    key != Key::Unidentified && unshifted.is_none()
}

/// True for the keys an input method confirms a composition with. The commit arrives with them,
/// and the input method consumes the key: only the text is sent, as for a short commit. An
/// arrow or F-key never carries a commit.
pub(super) fn ends_a_composition(key: Key) -> bool {
    matches!(
        key,
        Key::Enter | Key::NumpadEnter | Key::Escape | Key::Tab | Key::Backspace
    )
}

/// True when `bytes`, the encoding of a key that confirms a composition, lost the commit: the
/// key's own bytes (`\r`, `\t`, a `CSI u` frame) stand where the text should be. A frame that
/// reports the associated text carries it, and so does any output holding the text itself.
pub(super) fn dropped_the_commit(event: &KeyEvent<'_>, modes: &KeyModes, bytes: &[u8]) -> bool {
    let text = event.text.as_str().as_bytes();
    let reports_text = modes
        .kitty
        .contains(KittyFlags::REPORT_ALL | KittyFlags::REPORT_ASSOCIATED);
    ends_a_composition(event.key)
        && !text.is_empty()
        && !bytes.is_empty()
        && !reports_text
        && !bytes.windows(text.len()).any(|w| w == text)
}

/// The outcome of an event whose text is over the encoder's limit. A key that does not end a
/// composition (arrow, F-key) re-encodes with no text, as the text is not typed for it. Every
/// other event, Enter, Escape, Tab and Backspace included, sends the text in pieces and nothing
/// else: raw when no Kitty flag is set, as text-only events through the encoder when one is, so
/// report-all framing is kept.
pub(super) fn long_text(event: &KeyEvent<'_>, modes: &KeyModes) -> KeyOutcome {
    if is_function_key(event.key, event.unshifted) && !ends_a_composition(event.key) {
        return key_alone(event, modes);
    }
    let text = event.text.as_str();
    let mut out = Vec::with_capacity(text.len());
    for piece in pieces(text) {
        if modes.kitty.is_empty() {
            out.extend_from_slice(piece.as_bytes());
            continue;
        }
        let Ok(piece_text) = KeyText::new(piece) else {
            continue;
        };
        let piece_event = KeyEvent {
            key: Key::Unidentified,
            unshifted: None,
            text: piece_text,
            ..*event
        };
        if let Ok(bytes) = encode_key(&piece_event, modes) {
            out.extend_from_slice(bytes.as_slice());
        }
    }
    if out.is_empty() {
        KeyOutcome::Nothing
    } else {
        KeyOutcome::Bytes(out)
    }
}

/// The event's own bytes with its text removed.
fn key_alone(event: &KeyEvent<'_>, modes: &KeyModes) -> KeyOutcome {
    let bare = KeyEvent {
        text: KeyText::EMPTY,
        ..*event
    };
    match encode_key(&bare, modes) {
        Ok(bytes) if !bytes.is_empty() => KeyOutcome::Bytes(bytes.as_slice().to_vec()),
        _ => KeyOutcome::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn commit_route_types_clean_text() {
        assert_eq!(
            commit_route("é"),
            CommitRoute::Type("é".as_bytes().to_vec())
        );
        assert_eq!(
            commit_route("あい"),
            CommitRoute::Type("あい".as_bytes().to_vec())
        );
    }

    /// Catches: `commit_route` typing the raw commit, controls included.
    #[test]
    fn commit_route_drops_controls() {
        assert_eq!(commit_route("a\x1bb"), CommitRoute::Type(b"ab".to_vec()));
        assert_eq!(commit_route("\x1b[2J"), CommitRoute::Type(b"[2J".to_vec()));
        assert_eq!(
            commit_route("a\u{9b}31m"),
            CommitRoute::Type(b"a31m".to_vec())
        );
        assert_eq!(commit_route("a\x7f"), CommitRoute::Type(b"a".to_vec()));
    }

    /// Catches: a newline, CR or Tab commit being typed instead of pasted.
    #[test]
    fn commit_with_newline_is_paste() {
        for text in ["a\nb", "a\r", "a\tb", "a\n\x1b[201~", "\t"] {
            assert_eq!(commit_route(text), CommitRoute::Paste, "{text:?}");
        }
    }

    #[test]
    fn a_commit_of_only_controls_does_nothing() {
        assert_eq!(commit_route("\x1b"), CommitRoute::Nothing);
        assert_eq!(commit_route("\u{85}\x00"), CommitRoute::Nothing);
        assert_eq!(commit_route(""), CommitRoute::Nothing);
    }

    #[test]
    fn pieces_of_a_short_text_is_the_text() {
        assert_eq!(pieces("héllo").collect::<Vec<_>>(), ["héllo"]);
        assert_eq!(pieces("").count(), 0);
    }

    #[test]
    fn a_piece_never_splits_a_scalar() {
        let text = "語".repeat(100);
        let cut: Vec<&str> = pieces(&text).collect();
        assert_eq!(cut.len(), 3, "300 bytes in pieces of at most 126");
        assert!(cut
            .iter()
            .all(|piece| piece.len() <= 128 && piece.len() % 3 == 0));
        assert_eq!(cut.concat(), text);
    }

    proptest! {
        #[test]
        fn pieces_cover_the_text_and_cut_at_scalar_boundaries(text in "\\PC{0,400}") {
            let cut: Vec<&str> = pieces(&text).collect();
            prop_assert_eq!(cut.concat(), text.clone());
            prop_assert!(cut.iter().all(|p| !p.is_empty() && p.len() <= 128));
        }
    }
}
