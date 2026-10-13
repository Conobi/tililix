//! Input method: one `IMMulticontext` per pane, the preedit it shows and the
//! text it commits. Keys reach it before keybindings and encoding
//! (`keys.rs`). Text committed inside a key event travels with that key, so
//! the Kitty keyboard protocol still sees the key.

use std::ops::Range;

use glib::translate::IntoGlib;
use tililix_core::preedit::{PreeditFlags, PreeditInput};

/// Whether the IM was composing when the key event being filtered began.
/// IBus commits before `preedit-end` and the simple context after, so the
/// live `composing` flag alone cannot tell a confirming key from typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InKey {
    Composing,
    NotComposing,
}

/// Step 4 of the key flow: the IM handled the key and owns it, so nothing is
/// looked up, encoded or repeated. A handled key still goes on when the IM
/// committed text for it outside any composition (plain typing through the
/// simple context): that text travels with the key.
pub(super) fn im_consumed(
    handled: bool,
    composing: bool,
    in_key: InKey,
    commit_empty: bool,
) -> bool {
    handled && (composing || in_key == InKey::Composing || commit_empty)
}

/// Whether a `commit` joins the key being filtered rather than being sent
/// on its own.
pub(super) fn commit_joins_key(in_key: Option<InKey>) -> bool {
    in_key == Some(InKey::NotComposing)
}

/// Whether a key's bytes are its own and may be repeated by the fallback
/// timer: no commit, or a commit that is just the key's character.
pub(super) fn key_owns_text(commit: &str, keyval: gdk4::Key) -> bool {
    commit.is_empty()
        || keyval
            .to_unicode()
            .is_some_and(|ch| commit.chars().eq([ch]))
}

/// The IM's preedit as the core model's input: Pango byte ranges become char
/// ranges (an open end is clamped to the text). Only the attributes the
/// model knows are kept: background, foreground, a bold-or-heavier weight as
/// `bold` (GTK 4.22's Wayland context marks the clause being converted
/// that way), single/low underline as single, double/error underline as
/// double. Pango has no reverse attribute, so `reverse` stays false. A
/// negative `cursor` means no caret; a caret past the end is clamped.
pub(super) fn preedit_input(text: &str, attrs: &pango::AttrList, cursor: i32) -> PreeditInput {
    let char_index = |byte: u32| {
        let byte = usize::try_from(byte).unwrap_or(usize::MAX).min(text.len());
        text.char_indices().take_while(|&(i, _)| i < byte).count()
    };
    let attrs = attrs
        .attributes()
        .iter()
        .filter_map(|attr| {
            let flags = preedit_flags(attr)?;
            let range = char_index(attr.start_index())..char_index(attr.end_index());
            (!range.is_empty()).then_some((range, flags))
        })
        .collect();
    let chars = text.chars().count();
    PreeditInput {
        text: text.to_owned(),
        attrs,
        caret: usize::try_from(cursor).ok().map(|caret| caret.min(chars)),
    }
}

/// The model's flags for one Pango attribute; `None` for the ones it ignores.
fn preedit_flags(attr: &pango::Attribute) -> Option<PreeditFlags> {
    let int = attr
        .downcast_ref::<pango::AttrInt>()
        .map(pango::AttrInt::value);
    let underline_is = |kinds: &[pango::Underline]| {
        int.is_some_and(|v| kinds.iter().any(|kind| kind.into_glib() == v))
    };
    let flags = PreeditFlags::default();
    match attr.type_() {
        pango::AttrType::Background => Some(PreeditFlags {
            background: true,
            ..flags
        }),
        pango::AttrType::Foreground => Some(PreeditFlags {
            foreground: true,
            ..flags
        }),
        pango::AttrType::Weight if int.is_some_and(|w| w >= pango::Weight::Bold.into_glib()) => {
            Some(PreeditFlags {
                bold: true,
                ..flags
            })
        }
        pango::AttrType::Underline
            if underline_is(&[
                pango::Underline::Single,
                pango::Underline::SingleLine,
                pango::Underline::Low,
            ]) =>
        {
            Some(PreeditFlags {
                underline_single: true,
                ..flags
            })
        }
        pango::AttrType::Underline
            if underline_is(&[
                pango::Underline::Double,
                pango::Underline::DoubleLine,
                pango::Underline::Error,
                pango::Underline::ErrorLine,
            ]) =>
        {
            Some(PreeditFlags {
                underline_double: true,
                ..flags
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `attr` over the byte range `bytes`.
    fn at(attr: impl Into<pango::Attribute>, bytes: Range<u32>) -> pango::Attribute {
        let mut attr = attr.into();
        attr.set_start_index(bytes.start);
        attr.set_end_index(bytes.end);
        attr
    }

    /// An attribute list holding `attrs` in order.
    fn list(attrs: Vec<pango::Attribute>) -> pango::AttrList {
        let list = pango::AttrList::new();
        for attr in attrs {
            list.insert(attr);
        }
        list
    }

    /// Each range with the names of its flags, sorted, for readable failures.
    fn described(input: &PreeditInput) -> Vec<(Range<usize>, Vec<&'static str>)> {
        let mut out: Vec<_> = input
            .attrs
            .iter()
            .map(|(range, f)| {
                let names: Vec<&str> = [
                    (f.background, "background"),
                    (f.foreground, "foreground"),
                    (f.reverse, "reverse"),
                    (f.bold, "bold"),
                    (f.underline_single, "single"),
                    (f.underline_double, "double"),
                ]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect();
                (range.clone(), names)
            })
            .collect();
        out.sort_by_key(|(range, names)| (range.start, range.end, names.clone()));
        out
    }

    /// What the simple context sends during Ctrl+Shift+U: one underline over
    /// the text, plus a font-fallback switch that is not ours.
    #[test]
    fn the_simple_context_preedit_is_one_underlined_run() {
        let attrs = list(vec![
            at(pango::AttrInt::new_underline(pango::Underline::Single), 0..3),
            at(pango::AttrInt::new_fallback(true), 0..3),
        ]);
        let input = preedit_input("ue9", &attrs, 3);
        assert_eq!(input.text, "ue9");
        assert_eq!(described(&input), [(0..3, vec!["single"])]);
        assert_eq!(input.caret, Some(3));
    }

    /// Byte offsets of multi-byte text become char offsets; a range open to
    /// the text's end is clamped.
    #[test]
    fn byte_ranges_become_char_ranges() {
        // 日本語: three chars of three bytes each.
        let attrs = list(vec![
            at(pango::AttrColor::new_background(0, 0, 0), 3..9),
            at(pango::AttrColor::new_foreground(0xffff, 0xffff, 0xffff), 3..9),
            at(
                pango::AttrInt::new_underline(pango::Underline::Single),
                0..u32::MAX,
            ),
        ]);
        let input = preedit_input("日本語", &attrs, 1);
        assert_eq!(
            described(&input),
            [
                (0..3, vec!["single"]),
                (1..3, vec!["background"]),
                (1..3, vec!["foreground"]),
            ]
        );
        assert_eq!(input.caret, Some(1));
    }

    /// Double and error underlines read as double, low as single, bold as
    /// bold (never reverse); normal weight and no underline are dropped.
    #[test]
    fn underline_kinds_and_bold_map_to_the_model_flags() {
        use pango::Underline as U;
        let attrs = list(vec![
            at(pango::AttrInt::new_underline(U::Double), 0..1),
            at(pango::AttrInt::new_underline(U::Error), 1..2),
            at(pango::AttrInt::new_underline(U::Low), 2..3),
            at(pango::AttrInt::new_underline(U::None), 3..4),
            at(pango::AttrInt::new_weight(pango::Weight::Bold), 0..2),
            at(pango::AttrInt::new_weight(pango::Weight::Normal), 2..4),
        ]);
        let input = preedit_input("abcd", &attrs, 4);
        assert_eq!(
            described(&input),
            [
                (0..1, vec!["double"]),
                (0..2, vec!["bold"]),
                (1..2, vec!["double"]),
                (2..3, vec!["single"]),
            ]
        );
    }

    /// A caret past the text is clamped; a negative one means none.
    #[test]
    fn the_caret_is_clamped_or_absent() {
        let attrs = pango::AttrList::new();
        assert_eq!(preedit_input("ab", &attrs, 9).caret, Some(2));
        assert_eq!(preedit_input("ab", &attrs, -1).caret, None);
    }

    #[test]
    fn an_unhandled_key_is_never_consumed() {
        for in_key in [InKey::Composing, InKey::NotComposing] {
            assert!(!im_consumed(false, true, in_key, true));
        }
    }

    /// Mid-composition, a key that ends a composition (IBus commits before
    /// `preedit-end`, Enter confirming a conversion), and a handled key with
    /// no text (IBus's emoji hotkey) are all the IM's.
    #[test]
    fn a_handled_key_is_consumed_unless_it_carries_plain_typing() {
        assert!(im_consumed(true, true, InKey::NotComposing, false));
        assert!(im_consumed(true, false, InKey::Composing, false));
        assert!(im_consumed(true, false, InKey::NotComposing, true));
        // The simple context committing "a" for the A key: the key goes on.
        assert!(!im_consumed(true, false, InKey::NotComposing, false));
    }

    #[test]
    fn only_a_commit_inside_a_plain_key_joins_it() {
        assert!(commit_joins_key(Some(InKey::NotComposing)));
        assert!(!commit_joins_key(Some(InKey::Composing)));
        assert!(!commit_joins_key(None));
    }

    /// The fallback repeat repeats the key's own character, never a commit.
    #[test]
    fn only_the_key_s_own_text_repeats() {
        assert!(key_owns_text("", gdk4::Key::Return));
        assert!(key_owns_text("a", gdk4::Key::a));
        assert!(key_owns_text("A", gdk4::Key::A));
        assert!(!key_owns_text("é", gdk4::Key::e));
        assert!(!key_owns_text("ab", gdk4::Key::a));
    }
}
