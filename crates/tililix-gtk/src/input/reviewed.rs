//! The differences between the libghostty key path and the engine's that were reviewed, and the
//! judge the differential tests and the hand-over shadow share.

use gtk4::gdk;
use tililix_engine::input::MAX_KEY_TEXT;
use tililix_vt::Terminal;

use super::text_flow::{self, CommitRoute};
use super::{keymap, KeyOutcome};

/// One reviewed difference; each must fire at least once in the differential run.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Reviewed {
    /// A control scalar in typed text is dropped; libghostty copies it.
    TypedControlsDropped,
    /// A newline, carriage return or Tab in a commit takes the paste path.
    NewlineOrTabIsPaste,
    /// With Alt and mode 1036, only a single-scalar text gets the ESC prefix.
    AltPrefixNeedsSingleScalar,
    /// Over 128 bytes: an arrow or F-key keeps its own bytes; Enter, Escape, Tab and Backspace
    /// confirm the composition and send only the commit, as for a short one; under a Kitty flag
    /// the commit is typed whole where libghostty sent the key's `CSI u` and lost the text.
    LongTextHandledByTheHost,
    /// A commit confirmed with Enter, keypad Enter, Escape or Tab is typed as it is: the input
    /// method consumed the key, and libghostty sent the key's own bytes (`\r`, `\t`, a `CSI u`
    /// frame) in the commit's place, so the composed text vanished. A frame reporting the
    /// associated text already carries it and is kept.
    ConfirmingKeyKeepsCommit,
}

/// Every reviewed key difference, for the stale-entry check of the differential tests.
#[cfg(test)]
pub(super) const ALL: [Reviewed; 5] = [
    Reviewed::TypedControlsDropped,
    Reviewed::NewlineOrTabIsPaste,
    Reviewed::AltPrefixNeedsSingleScalar,
    Reviewed::LongTextHandledByTheHost,
    Reviewed::ConfirmingKeyKeepsCommit,
];

/// What the PTY ends up with, or the paste policy is handed.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delivered {
    /// Bytes written as typed input.
    Typed(Vec<u8>),
    /// A text handed to the paste policy.
    Paste(String),
}

/// What the old path delivers: its bytes, or the commit typed raw when it returned `None`
/// (the widget's `commit_text` fallback).
pub(super) fn delivered_old(old: Option<Vec<u8>>, commit: &str) -> Delivered {
    Delivered::Typed(old.unwrap_or_else(|| commit.as_bytes().to_vec()))
}

/// What the new path delivers: its bytes, the paste hand-off, or the commit routed the way the
/// widget's `commit_text` does when the key encodes to nothing.
pub(super) fn delivered_new(new: &KeyOutcome, commit: &str) -> Delivered {
    match new {
        KeyOutcome::Bytes(bytes) => Delivered::Typed(bytes.clone()),
        KeyOutcome::Paste(text) => Delivered::Paste(text.clone()),
        KeyOutcome::Nothing => match text_flow::commit_route(commit) {
            CommitRoute::Type(bytes) => Delivered::Typed(bytes),
            CommitRoute::Paste => Delivered::Paste(commit.to_owned()),
            CommitRoute::Nothing => Delivered::Typed(Vec::new()),
        },
    }
}

/// The facts of one key event a difference may be explained by; computed from the inputs only.
pub(super) struct KeyInputs {
    text: String,
    alt_held: bool,
    ctrl_held: bool,
    alt_esc_prefix: bool,
    kitty: bool,
    function_key: bool,
    ends_composition: bool,
    reports_text: bool,
}

impl KeyInputs {
    /// Reads the event and the terminal's modes the way the key path does.
    pub(super) fn new(
        keyval: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
        commit: &str,
        composing: bool,
        release: bool,
        terminal: &Terminal,
    ) -> Self {
        let modes = terminal.input_modes();
        let key = keymap::key_from_gdk(keyval, keycode);
        // A composing event encodes no text, but the widget still types what the input method
        // committed with it.
        let text = if release {
            String::new()
        } else if !commit.is_empty() {
            commit.to_owned()
        } else if composing {
            String::new()
        } else {
            keymap::keyval_text(keyval).unwrap_or_default()
        };
        Self {
            text,
            alt_held: state.contains(gdk::ModifierType::ALT_MASK),
            ctrl_held: state.contains(gdk::ModifierType::CONTROL_MASK),
            alt_esc_prefix: modes.alt_esc_prefix,
            kitty: modes.kitty_flags != 0,
            function_key: text_flow::is_function_key(key, keymap::unshifted_char(keyval)),
            ends_composition: text_flow::ends_a_composition(key),
            // Report-all and report-associated: the frame carries the text.
            reports_text: modes.kitty_flags & 0b11000 == 0b11000,
        }
    }

    /// The reviewed difference that may explain a mismatch, from the inputs and what each path
    /// delivered: an explanation must also describe the new delivery, so a wrong new path
    /// cannot hide behind it.
    fn explain(&self, old: &Delivered, new: &Delivered) -> Option<Reviewed> {
        let text = &self.text;
        if text.chars().any(|c| matches!(c, '\n' | '\r' | '\t')) {
            return matches!(new, Delivered::Paste(_)).then_some(Reviewed::NewlineOrTabIsPaste);
        }
        if text.chars().any(char::is_control) {
            return self
                .keeps_no_control_of_the_text(new)
                .then_some(Reviewed::TypedControlsDropped);
        }
        if text.len() > MAX_KEY_TEXT {
            // A function key keeps its own bytes. Under a Kitty flag libghostty drops a long
            // text for the key's `CSI u`; the engine types the commit whole, as raw text.
            let typed_whole = matches!(new, Delivered::Typed(bytes) if bytes == text.as_bytes());
            // Enter, Escape, Tab and Backspace confirm the composition: the commit alone.
            if (self.function_key && !self.ends_composition) || typed_whole {
                return Some(Reviewed::LongTextHandledByTheHost);
            }
        }
        if self.ends_composition
            && !self.reports_text
            && matches!(new, Delivered::Typed(bytes) if bytes == text.as_bytes())
        {
            return Some(Reviewed::ConfirmingKeyKeepsCommit);
        }
        if self.alt_held && self.alt_esc_prefix && !self.kitty && text.chars().count() > 1 {
            let prefixed = matches!(
                (old, new),
                (Delivered::Typed(old), Delivered::Typed(new))
                    if old.split_first() == Some((&0x1b, new.as_slice()))
            );
            return prefixed.then_some(Reviewed::AltPrefixNeedsSingleScalar);
        }
        None
    }

    /// True when `new` carries none of the text's control scalars (one leading ESC, a prefix or
    /// a sequence introducer, is not text). With Ctrl held the encoder writes control bytes
    /// itself, so only a Typed delivery is required.
    fn keeps_no_control_of_the_text(&self, new: &Delivered) -> bool {
        let Delivered::Typed(bytes) = new else {
            return false;
        };
        if self.ctrl_held {
            return true;
        }
        let body = bytes.strip_prefix(&[0x1b]).unwrap_or(bytes);
        let mut utf8 = [0u8; 4];
        !self.text.chars().filter(|c| c.is_control()).any(|c| {
            let needle = c.encode_utf8(&mut utf8).as_bytes();
            body.windows(needle.len()).any(|w| w == needle)
        })
    }
}

/// How two deliveries relate.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Identical.
    Same,
    /// Different, and a reviewed difference explains it.
    Reviewed(Reviewed),
    /// Different and unexplained: a bug in the new path.
    Mismatch,
}

/// Judges one event.
pub(super) fn judge(inputs: &KeyInputs, old: &Delivered, new: &Delivered) -> Verdict {
    if old == new {
        return Verdict::Same;
    }
    inputs
        .explain(old, new)
        .map_or(Verdict::Mismatch, Verdict::Reviewed)
}
