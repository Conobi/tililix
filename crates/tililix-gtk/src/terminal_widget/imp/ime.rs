//! Input method: one `IMMulticontext` per pane, the preedit it shows and the
//! text it commits. Keys reach it before keybindings and encoding
//! (`keys.rs`). Text committed inside a key event travels with that key, so
//! the Kitty keyboard protocol still sees the key.

use std::cell::{Cell, RefCell};

use glib::subclass::prelude::*;
use glib::translate::IntoGlib;
use gtk4::prelude::*;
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

/// Whether the input method's commit is just the key's own text: none, or
/// the key's character. Other text (a flushed dead key) is typed apart.
pub(super) fn key_owns_text(commit: &str, keyval: gdk4::Key) -> bool {
    commit.is_empty()
        || keyval
            .to_unicode()
            .is_some_and(|ch| commit.chars().eq([ch]))
}

/// The pane's input method and what it has shown and committed so far.
pub(in crate::terminal_widget) struct ImState {
    /// Follows `GTK_IM_MODULE` / the desktop's IM. Purpose Terminal, no
    /// hints, no surrounding text.
    context: gtk4::IMMulticontext,
    /// From `preedit-start`/`-changed` until `preedit-end`, an outside
    /// commit, a reset or a focus loss.
    pub(super) composing: Cell<bool>,
    /// Set only while `filter_keypress` runs.
    in_key: Cell<Option<InKey>>,
    /// Text committed inside the current key event, sent with that key.
    commit: RefCell<String>,
    /// What the pane shows over the cursor; `None` when the IM shows nothing.
    preedit: RefCell<Option<PreeditInput>>,
    /// The cursor cell's last `(x, y, width, height)` in widget logical px,
    /// kept while the cursor is outside the viewport.
    last_cursor_rect: Cell<Option<(i32, i32, i32, i32)>>,
}

impl Default for ImState {
    fn default() -> Self {
        let context = gtk4::IMMulticontext::new();
        context.set_input_purpose(gtk4::InputPurpose::Terminal);
        Self {
            context,
            composing: Cell::new(false),
            in_key: Cell::new(None),
            commit: RefCell::default(),
            preedit: RefCell::new(None),
            last_cursor_rect: Cell::new(None),
        }
    }
}

impl super::TerminalWidget {
    /// Connects the IM's signals; called once, from `setup_event_controllers`.
    pub(super) fn install_im_context(&self) {
        let ctx = &self.ime.context;
        let weak = self.obj().downgrade();
        ctx.connect_preedit_start(move |_| {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_preedit_start();
            }
        });
        let weak = self.obj().downgrade();
        ctx.connect_preedit_changed(move |ctx| {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_preedit_changed(ctx);
            }
        });
        let weak = self.obj().downgrade();
        ctx.connect_preedit_end(move |_| {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_preedit_end();
            }
        });
        let weak = self.obj().downgrade();
        ctx.connect_commit(move |_, text| {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_commit(text);
            }
        });
    }

    /// A composition starts: the key's commit buffer is void, and the view
    /// snaps to the bottom like typing does.
    fn on_preedit_start(&self) {
        self.ime.composing.set(true);
        self.ime.commit.borrow_mut().clear();
        self.on_typing();
    }

    /// Any preedit change means composing, even right after a commit
    /// (fcitx5-hangul commits a syllable, then starts the next one).
    fn on_preedit_changed(&self, ctx: &gtk4::IMMulticontext) {
        self.ime.composing.set(true);
        let (text, attrs, cursor) = ctx.preedit_string();
        let input = (!text.is_empty()).then(|| preedit_input(&text, &attrs, cursor));
        *self.ime.preedit.borrow_mut() = input;
        self.queue_draw();
    }

    /// The composition is over, committed or abandoned.
    fn on_preedit_end(&self) {
        self.ime.composing.set(false);
        self.clear_preedit();
    }

    /// Text committed inside a plain key joins that key; any other commit
    /// (a conversion confirmed, an on-screen keyboard) ends the composition
    /// and is sent as typed text.
    fn on_commit(&self, text: &str) {
        if commit_joins_key(self.ime.in_key.get()) {
            self.ime.commit.borrow_mut().push_str(text);
            return;
        }
        self.ime.composing.set(false);
        self.clear_preedit();
        self.commit_text(text);
    }

    /// Drops the shown preedit; asks for a frame when there was one.
    fn clear_preedit(&self) {
        if self.ime.preedit.borrow_mut().take().is_some() {
            self.queue_draw();
        }
    }

    /// The preedit to draw over the cursor; `None` when the IM shows nothing.
    pub(crate) fn preedit(&self) -> Option<PreeditInput> {
        self.ime.preedit.borrow().clone()
    }

    /// Sends `text` as typed input: snap to the bottom, clear the selection, keep the cursor
    /// lit, then follow the engine's classification: clean text is written as typed bytes (not
    /// bracketed, no dialog), text holding a newline, carriage return or Tab goes through the
    /// paste policy, control scalars are dropped.
    pub(crate) fn commit_text(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.on_typing();
        self.keep_cursor_visible_while_typing();
        match crate::input::commit_route(text) {
            crate::input::CommitRoute::Type(bytes) => self.send_typed_bytes(bytes),
            crate::input::CommitRoute::Paste => {
                self.paste_typed_text(text);
            }
            crate::input::CommitRoute::Nothing => {}
        }
    }

    /// The cursor cell in widget logical px. While the cursor is outside the
    /// viewport, the last known rect; `None` before the first one.
    pub(crate) fn cursor_rect_logical(&self) -> Option<gtk4::gdk::Rectangle> {
        let cursor = self.snapshot().cursor();
        if let Some((cursor, geometry)) = cursor.zip(self.hit_geometry()) {
            let rect = geometry.cell_rect_logical(cursor.row, cursor.col);
            self.ime.last_cursor_rect.set(Some(rect));
        }
        self.ime
            .last_cursor_rect
            .get()
            .map(|(x, y, w, h)| gtk4::gdk::Rectangle::new(x, y, w, h))
    }

    /// Steps 1–4 and 8 of the key flow. Returns the text the IM committed for
    /// this key (empty when none), or `None` when the IM owns the key. The
    /// commit buffer is empty again on return. Without an event (none
    /// observed), the key bypasses the IM.
    pub(super) fn filter_key_through_im(&self, event: Option<&gdk4::Event>) -> Option<String> {
        let Some(event) = event else {
            return Some(String::new());
        };
        if let Some(rect) = self.cursor_rect_logical() {
            self.ime.context.set_cursor_location(&rect);
        }
        let in_key = if self.ime.composing.get() {
            InKey::Composing
        } else {
            InKey::NotComposing
        };
        self.ime.in_key.set(Some(in_key));
        let handled = self.ime.context.filter_keypress(event);
        self.ime.in_key.set(None);
        let commit = self.ime.commit.take();
        let consumed = im_consumed(handled, self.ime.composing.get(), in_key, commit.is_empty());
        (!consumed).then_some(commit)
    }

    /// The pane is realized: the IM can place its windows relative to it.
    pub(super) fn ime_attach(&self) {
        self.ime.context.set_client_widget(Some(&*self.obj()));
    }

    /// The pane is unrealized: the IM forgets it until the next realize.
    pub(super) fn ime_detach(&self) {
        self.ime.context.set_client_widget(None::<&gtk4::Widget>);
    }

    /// Focus entered the pane, or its window became active again (GTK sends
    /// the focus controller an enter for both).
    pub(super) fn ime_focus_in(&self) {
        self.ime.context.focus_in();
    }

    /// Focus left the pane, or its window turned inactive: the IM hears it
    /// and any composition ends. `reset` too, because the simple context has
    /// no focus-out of its own and would carry a dead key into the next focus.
    pub(super) fn ime_focus_out(&self) {
        self.ime.context.focus_out();
        self.ime.context.reset();
        self.ime.composing.set(false);
        self.clear_preedit();
    }

    /// A shortcut ran: a composition in progress is abandoned, as in Ghostty.
    /// Outside one, IM state (such as quote pairing) is kept.
    pub(super) fn reset_im_after_shortcut(&self) {
        if self.ime.composing.get() {
            self.ime.context.reset();
            self.ime.composing.set(false);
            self.clear_preedit();
        }
    }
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
    use std::ops::Range;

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
            at(
                pango::AttrInt::new_underline(pango::Underline::Single),
                0..3,
            ),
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
            at(
                pango::AttrColor::new_foreground(0xffff, 0xffff, 0xffff),
                3..9,
            ),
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

    #[test]
    fn only_the_key_s_own_character_is_its_text() {
        assert!(key_owns_text("", gdk4::Key::Return));
        assert!(key_owns_text("a", gdk4::Key::a));
        assert!(key_owns_text("A", gdk4::Key::A));
        assert!(!key_owns_text("é", gdk4::Key::e));
        assert!(!key_owns_text("ab", gdk4::Key::a));
    }
}
