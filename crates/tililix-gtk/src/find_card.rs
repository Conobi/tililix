//! The pane's find card: a k/N counter, a busy spinner, a search entry,
//! next/previous and close buttons, in that order, sized to what they show, floating in a corner of the pane wrapper's overlay.
//!
//! The card is the terminal's sibling in the overlay, never its descendant:
//! a key or click on the card can never bubble into the terminal's
//! controllers, so a query can never reach the PTY. The card owns no search
//! state; it reports what the user did as [`CardEvent`]s and the pane's
//! `TerminalWidget` (which keeps the state across pane moves) answers.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::search::{Corner, CounterWords};
use tililix_i18n::{gettext, gettext_f, ngettext_f, pgettext};

/// Gap in logical px between the card's border and the usable terminal area
/// (the pane minus its header strip and a shown scrollbar), at every corner.
pub(crate) const CARD_GAP: i32 = 8;

/// Spacing in logical px between the card's children.
pub(crate) const CARD_SPACING: i32 = 6;

/// The entry's least width in characters, and in a pane too narrow for that.
const ENTRY_CHARS: i32 = 8;
const NARROW_ENTRY_CHARS: i32 = 2;

/// The card's stylesheet, loaded with the pane chrome (Ghostty's
/// `.search-overlay`).
/// Its colours come from the pane's own scheme ([`palette_css`]).
/// Its distance from the pane's edges is the widget margins of
/// [`FindCard::set_insets`], not CSS.
pub(crate) const FIND_CARD_CSS: &str = ".find-card { padding: 6px 8px; \
     border-radius: 8px; outline-style: solid; outline-width: 1px; }";

/// The card's colours for the pane whose scheme has `foreground` and
/// `background`, as rules on `.{class}`: the popover palette of
/// `build_popover_css` (raised surface, the scheme's UI text, the named
/// colour variables libadwaita reads), set as direct properties too, since an
/// inherited variable does not reach a widget the theme sets it on. The
/// outline is the UI text at 15 %, as libadwaita draws a popover's border.
pub(crate) fn palette_css(
    class: &str,
    foreground: tililix_core::HexColor,
    background: tililix_core::HexColor,
) -> String {
    let (surfaces, text) = crate::application::ui_text_for(foreground, background);
    let rgb = crate::scoped_css::rgb;
    let pop_bg = rgb(surfaces.raised);
    let fg = rgb(text.fg);
    let base_bg = rgb(surfaces.window);
    let view_bg = rgb(surfaces.view);
    let card_bg = format!("rgba(255,255,255,{})", surfaces.card_alpha());
    let (r, g, b) = text.fg;
    let border = format!("rgba({r},{g},{b},0.15)");
    let shade = if surfaces.dark {
        "rgba(0,0,0,0.36)"
    } else {
        "rgba(0,0,0,0.07)"
    };
    let dim = crate::application::percent(text.dim_opacity);
    let c = class;
    let high_contrast = crate::application::high_contrast_dim(&format!(".{c}"), text.dim_opacity);
    format!(
        ".{c} {{ \
             --window-bg-color: {base_bg}; \
             --window-fg-color: {fg}; \
             --view-bg-color: {view_bg}; \
             --view-fg-color: {fg}; \
             --popover-bg-color: {pop_bg}; \
             --popover-fg-color: {fg}; \
             --card-bg-color: {card_bg}; \
             --card-fg-color: {fg}; \
             --card-shade-color: {shade}; \
             --shade-color: {shade}; \
             --border-color: {border}; \
             --dim-opacity: {dim}; \
             background-color: {pop_bg}; \
             color: {fg}; \
             outline-color: {border}; \
         }} \
         {high_contrast} \
         .{c} label, .{c} button, .{c} entry, .{c} text {{ color: {fg}; }}",
    )
}

/// The card's widgets. Cheap to clone (GObject references).
#[derive(Clone)]
pub(crate) struct FindCard {
    pub(crate) root: gtk4::Box,
    pub(crate) entry: gtk4::SearchEntry,
    pub(crate) counter: gtk4::Label,
    /// Shown, between the counter and the entry, while a search is still building.
    pub(crate) spinner: crate::search_spinner::SearchSpinner,
    /// What `set_spinner` was last asked for: `Some(share)` when it shows.
    spinner_wanted: Rc<Cell<Option<Option<u32>>>>,
    /// What a narrow pane left: 0 everything, 1 no counter, 2 no spinner
    /// either, 3 also no gap at the sides.
    narrow_level: Rc<Cell<u8>>,
    /// Pixels the scrollbar takes at the end, kept for the side margins.
    end_inset: Rc<Cell<i32>>,
    // The buttons are wired in `new` and kept for the tests that click them.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) next: gtk4::Button,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) previous: gtk4::Button,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) close: gtk4::Button,
    /// Left-button drag on the card's background or counter.
    pub(crate) drag: gtk4::GestureDrag,
    /// Capture-phase keys: the allow-listed shortcuts, before the entry's
    /// own bindings. Wired in `new`; kept for the tests that press keys
    /// through it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) keys: gtk4::EventControllerKey,
    /// Bubble-phase keys: Return, Shift+Return and Escape the entry (and its
    /// input method) left alone. Kept for the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) nav_keys: gtk4::EventControllerKey,
    /// The entry's focus, also watched by the tab (`on_terminal_focus_in`).
    pub(crate) focus: gtk4::EventControllerFocus,
    /// Where the drag began, in the overlay's coordinates.
    drag_start: Rc<Cell<Option<(f64, f64)>>>,
    /// The pane's width at its last allocation (0 before the first): what
    /// caps the entry, so the card never overflows a narrow pane.
    pane_width: Rc<Cell<i32>>,
    /// The pointer's offset from `drag_start` while a drag is in flight.
    drag_offset: Rc<Cell<Option<(f64, f64)>>>,
}

impl FindCard {
    /// Builds a hidden card in the top-end corner; every user action is
    /// handed to `on_event`, on the main thread.
    pub(crate) fn new(on_event: impl Fn(CardEvent) + 'static) -> Self {
        let on_event: Rc<dyn Fn(CardEvent)> = Rc::new(on_event);
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(CARD_SPACING)
            .accessible_role(gtk4::AccessibleRole::Search)
            .visible(false)
            .build();
        root.add_css_class("find-card");
        root.add_css_class("background");
        let (h, v) = aligns(Corner::default());
        root.set_halign(h);
        root.set_valign(v);

        let entry = gtk4::SearchEntry::builder()
            // Translators: [placeholder] Terminal pane › Find bar › Search field. Shown in the empty field where the search text is typed. Max 15 chars.
            .placeholder_text(pgettext("find-bar", "Find…"))
            .search_delay(0)
            .hexpand(true)
            .build();
        // At least 8 characters in a narrow pane, 12 when there is room.
        entry.set_width_chars(ENTRY_CHARS);
        entry.set_max_width_chars(12);
        entry.update_property(&[gtk4::accessible::Property::Label(&gettext(
            // Translators: [a11y-name] Terminal pane › Find bar › Search field. Read by screen readers: the field searches the pane's text and scrollback. Max 40 chars.
            "Find in terminal",
        ))]);
        // GtkSearchEntry has no max-length or truncate-multiline of its own.
        if let Some(text) = entry.delegate().and_downcast::<gtk4::Text>() {
            text.set_max_length(256);
            text.set_truncate_multiline(true);
        }

        // Its natural width, right after the entry; tabular digits, set as an
        // attribute so `fit_entry` can lay out the widest count the same way.
        let counter = gtk4::Label::new(None);
        counter.add_css_class("dim-label");
        let digits = gtk4::pango::AttrList::new();
        digits.insert(gtk4::pango::AttrFontFeatures::new("tnum"));
        counter.set_attributes(Some(&digits));
        counter.set_xalign(1.0);

        // Counter and spinner take room only while they show.
        let spinner = crate::search_spinner::SearchSpinner::new();
        spinner.set_visible(false);
        counter.set_visible(false);

        let button = |icon: &str, name: &str, tip: &str| {
            let b = gtk4::Button::from_icon_name(icon);
            b.set_tooltip_text(Some(tip));
            b.set_focus_on_click(false);
            b.update_property(&[gtk4::accessible::Property::Label(name)]);
            b
        };
        let next = button(
            "go-up-symbolic",
            // Translators: [a11y-name] Terminal pane › Find bar › Up arrow button. Read by screen readers: selects the next match. Max 30 chars.
            &pgettext("find-bar", "Find Next"),
            &gettext_f(
                // Translators: [tooltip] Terminal pane › Find bar › Up arrow button. Selects the next match. {keys}: the key that does the same, in GTK's key names, e.g. `Return`. Max 40 chars.
                "Find Next ({keys})",
                &[(
                    "keys",
                    &crate::kbd::accel_label(gdk4::Key::Return, gdk4::ModifierType::empty()),
                )],
            ),
        );
        let previous = button(
            "go-down-symbolic",
            // Translators: [a11y-name] Terminal pane › Find bar › Down arrow button. Read by screen readers: selects the previous match. Max 30 chars.
            &pgettext("find-bar", "Find Previous"),
            &gettext_f(
                // Translators: [tooltip] Terminal pane › Find bar › Down arrow button. Selects the previous match. {keys}: the keys that do the same, in GTK's key names, e.g. `Shift+Return`. Max 40 chars.
                "Find Previous ({keys})",
                &[(
                    "keys",
                    &crate::kbd::accel_label(gdk4::Key::Return, gdk4::ModifierType::SHIFT_MASK),
                )],
            ),
        );
        let close = button(
            "window-close-symbolic",
            // Translators: [a11y-name] Terminal pane › Find bar › Close button. Read by screen readers: hides the find bar. Max 20 chars.
            &pgettext("find-bar", "Close"),
            &gettext_f(
                // Translators: [tooltip] Terminal pane › Find bar › Close button. Hides the find bar. {keys}: the key that does the same, in GTK's key names, e.g. `Escape`. Max 30 chars.
                "Close ({keys})",
                &[(
                    "keys",
                    &crate::kbd::accel_label(gdk4::Key::Escape, gdk4::ModifierType::empty()),
                )],
            ),
        );
        let arrows = gtk4::Box::new(gtk4::Orientation::Horizontal, 1);
        arrows.add_css_class("linked");
        arrows.append(&next);
        arrows.append(&previous);

        root.append(&counter);
        root.append(&*spinner);
        root.append(&entry);
        root.append(&arrows);
        root.append(&close);

        let emit = |event: CardEvent| {
            let on_event = on_event.clone();
            move || on_event(event.clone())
        };
        let on_next = emit(CardEvent::Next);
        next.connect_clicked(move |_| on_next());
        let on_previous = emit(CardEvent::Previous);
        previous.connect_clicked(move |_| on_previous());
        let on_close = emit(CardEvent::Close);
        close.connect_clicked(move |_| on_close());
        let on_stop = emit(CardEvent::Close);
        entry.connect_stop_search(move |_| on_stop());
        // Return, once the entry's input method has let it through.
        let on_activate = emit(CardEvent::Next);
        entry.connect_activate(move |_| on_activate());
        let on_next_match = emit(CardEvent::Next);
        entry.connect_next_match(move |_| on_next_match());
        let on_previous_match = emit(CardEvent::Previous);
        entry.connect_previous_match(move |_| on_previous_match());
        let changed = on_event.clone();
        entry.connect_search_changed(move |e| changed(CardEvent::QueryChanged(e.text().into())));

        let focus = gtk4::EventControllerFocus::new();
        let entered = on_event.clone();
        focus.connect_enter(move |_| entered(CardEvent::Focus(true)));
        let left = on_event.clone();
        focus.connect_leave(move |_| left(CardEvent::Focus(false)));
        entry.add_controller(focus.clone());

        // Shortcuts before the entry, so its own bindings (Ctrl+Shift+G is
        // GtkSearchEntry's previous-match) never shadow a bound action.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let pressed = on_event.clone();
        keys.connect_key_pressed(move |ctrl, keyval, keycode, state| {
            match bound_card_action(ctrl, keyval, keycode, state) {
                Some(event) => {
                    pressed(event);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        root.add_controller(keys.clone());
        // The card's own keys after the entry: an input method composing
        // (CJK) takes Return to commit and Escape to cancel. What the entry
        // does handle reaches the card through `activate` and `stop-search`.
        let nav_keys = gtk4::EventControllerKey::new();
        nav_keys.set_propagation_phase(gtk4::PropagationPhase::Bubble);
        let pressed = on_event.clone();
        nav_keys.connect_key_pressed(move |_, keyval, _, state| match card_key(keyval, state) {
            Some(event) => {
                pressed(event);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        });
        root.add_controller(nav_keys.clone());

        let drag = gtk4::GestureDrag::new();
        drag.set_button(gdk4::BUTTON_PRIMARY);
        root.add_controller(drag.clone());
        let drag_offset = Rc::new(Cell::new(None));
        let drag_start = Rc::new(Cell::new(None));
        let pane_width = Rc::new(Cell::new(0));
        let card = Self {
            root,
            entry,
            counter,
            spinner,
            spinner_wanted: Rc::new(Cell::new(None)),
            narrow_level: Rc::new(Cell::new(0)),
            end_inset: Rc::new(Cell::new(0)),
            next,
            previous,
            close,
            drag,
            keys,
            nav_keys,
            focus,
            drag_start,
            pane_width,
            drag_offset,
        };
        card.connect_drag(on_event);
        card.set_insets(0, 0);
        card.fit_entry();
        card
    }

    /// Shows `label` ("3/120") with its words for screen readers; `error`
    /// turns the entry red and marks it invalid. The counter is as wide as
    /// its text. A blank `label` for a query still being typed keeps the
    /// previous count, dimmed, until the new result arrives; `idle` (no
    /// query, or a closed card) clears it.
    pub(crate) fn set_counter(&self, label: &str, error: bool, description: &str, idle: bool) {
        if label.is_empty() && !idle && !self.counter.text().is_empty() {
            self.counter.set_opacity(0.5);
        } else {
            self.counter.set_opacity(1.0);
            self.counter.set_text(label);
        }
        self.fit_entry();
        self.counter
            .update_property(&[gtk4::accessible::Property::Description(description)]);
        if error == self.entry.has_css_class("error") {
            return;
        }
        let invalid = if error {
            self.entry.add_css_class("error");
            gtk4::AccessibleInvalidState::True
        } else {
            self.entry.remove_css_class("error");
            gtk4::AccessibleInvalidState::False
        };
        let state = [gtk4::accessible::State::Invalid(invalid)];
        self.entry.update_state(&state);
        // Screen readers see the entry's inner text widget, not the entry.
        if let Some(text) = self.entry.delegate() {
            text.update_state(&state);
        }
    }

    /// Shows the busy spinner, worded with the percent of the history searched
    /// (plain words for `None`), or hides it for `None`. It takes room only
    /// while it shows.
    pub(crate) fn set_spinner(&self, wanted: Option<Option<u32>>) {
        if let Some(share) = wanted {
            self.spinner.describe(share);
        }
        self.spinner_wanted.set(wanted);
        self.fit_entry();
    }

    /// Whether the spinner is shown.
    #[cfg(test)]
    pub(crate) fn spinner_shown(&self) -> bool {
        self.spinner.is_visible()
    }

    /// Shows or hides the spinner for what was asked and what room is left.
    fn place_spinner(&self) {
        let show = self.spinner_wanted.get().is_some() && self.narrow_level.get() < 2;
        self.spinner.set_visible(show);
        self.spinner
            .upcast_ref::<gtk4::Widget>()
            .update_state(&[gtk4::accessible::State::Hidden(!show)]);
    }

    /// Puts the card in `corner`. The overlay places its children only when
    /// it is allocated itself, so it is asked to: a new align alone would
    /// leave the card where it was until the pane next resized.
    pub(crate) fn set_corner(&self, corner: Corner) {
        let (h, v) = aligns(corner);
        self.root.set_halign(h);
        self.root.set_valign(v);
        if let Some(parent) = self.root.parent() {
            parent.queue_allocate();
        }
    }

    /// The card's margins: [`CARD_GAP`] from the usable area on every side,
    /// that is past `top` px of pane header or context rule and `end` px of
    /// scrollbar. Nothing covers the pane's bottom or start edge. The drag
    /// clamps and the corners place the card by its margin box, so it rests
    /// at the same spot either way.
    pub(crate) fn set_insets(&self, top: i32, end: i32) {
        self.end_inset.set(end);
        self.root.set_margin_top(top + CARD_GAP);
        self.root.set_margin_bottom(CARD_GAP);
        self.set_side_margins(false);
        self.fit_entry();
    }

    /// The start and end margins: the gap, or none (`tight`) in a pane so
    /// narrow that the card's gaps would push its buttons out.
    fn set_side_margins(&self, tight: bool) {
        let gap = if tight { 0 } else { CARD_GAP };
        self.root.set_margin_start(gap);
        self.root.set_margin_end(self.end_inset.get() + gap);
    }

    /// Sizes the card to its content: the entry's natural width, plus the
    /// counter and spinner when they show. In a pane too narrow for that,
    /// the card gives up, in turn, the count, the spinner, the gaps at its
    /// sides, and last room in the entry (never under 2 characters), so the
    /// card shrinks instead of being clipped. Runs on each counter update,
    /// margin change and pane width change.
    fn fit_entry(&self) {
        self.entry.set_width_request(-1);
        self.entry.set_width_chars(ENTRY_CHARS);
        let (mut floor, natural, _, _) = self.entry.measure(gtk4::Orientation::Horizontal, -1);
        let pane = self.pane_width.get();
        let mut wanted = natural;
        if pane > 0 && self.root.get_visible() {
            // The card's least width (margins included) with the entry at
            // `floor`, in the state just applied.
            let needed = |floor: i32| {
                self.entry.set_width_request(floor);
                self.root.measure(gtk4::Orientation::Horizontal, -1).0
            };
            let mut found = false;
            for lvl in 0..=3 {
                self.apply_level(lvl);
                if needed(floor) <= pane {
                    found = true;
                    break;
                }
            }
            if !found {
                // Too narrow even for the minimum: fewer characters.
                self.entry.set_width_request(-1);
                self.entry.set_width_chars(NARROW_ENTRY_CHARS);
                floor = self.entry.measure(gtk4::Orientation::Horizontal, -1).0;
            }
            wanted = wanted.min(pane - (needed(floor) - floor));
        } else {
            self.apply_level(0);
        }
        // Never below the entry's own minimum.
        self.entry.set_width_request(wanted.max(floor));
    }

    /// Lays the card out at `level`: everything in use (0), no counter (1),
    /// no spinner either (2), also no gap at the sides (3).
    fn apply_level(&self, level: u8) {
        self.narrow_level.set(level);
        self.counter
            .set_visible(level == 0 && !self.counter.text().is_empty());
        self.place_spinner();
        self.set_side_margins(level >= 3);
    }

    /// The entry's allocated width with its CSS padding, comparable with
    /// [`Self::entry_floor`] (`Widget::width` is the content width alone).
    #[cfg(test)]
    pub(crate) fn entry_room(&self) -> i32 {
        self.entry
            .compute_bounds(&self.root)
            .map_or(0, |b| b.width().round() as i32)
    }

    /// The entry's own minimum width, without the width request
    /// `fit_entry` sets.
    #[cfg(test)]
    pub(crate) fn entry_floor(&self) -> i32 {
        let request = self.entry.width_request();
        self.entry.set_width_request(-1);
        let floor = self.entry.measure(gtk4::Orientation::Horizontal, -1).0;
        self.entry.set_width_request(request);
        floor
    }

    /// Focuses the entry. `select` selects the query; it is only true for an
    /// explicit `terminal.find`, because a selection in a focused `GtkText`
    /// becomes the PRIMARY selection (`gtk_text_update_primary_selection`).
    pub(crate) fn focus_entry(&self, select: bool) {
        let Some(text) = self.entry.delegate().and_downcast::<gtk4::Text>() else {
            return;
        };
        text.grab_focus_without_selecting();
        if select {
            self.entry.select_region(0, -1);
        } else {
            self.entry.set_position(-1);
        }
    }

    /// Wires the drag: the card follows the pointer (through the overlay's
    /// `get-child-position`) and, on release, reports its centre so the pane
    /// snaps it to the nearest corner. The entry and the buttons claim their
    /// own presses, so only the background and the counter start a drag.
    ///
    /// The pointer is measured in the overlay's coordinates: the gesture's own
    /// offsets are in the card's, which moves under the pointer, so they would
    /// lag a step behind. The handlers hold the card weakly (it owns the
    /// gesture).
    fn connect_drag(&self, on_event: Rc<dyn Fn(CardEvent)>) {
        let (start, offset) = (self.drag_start.clone(), self.drag_offset.clone());
        let root = self.root.downgrade();
        self.drag.connect_drag_begin(move |_, x, y| {
            start.set(root.upgrade().and_then(|r| in_parent(&r, x, y)));
        });
        let (start, offset_now) = (self.drag_start.clone(), offset.clone());
        let root = self.root.downgrade();
        self.drag.connect_drag_update(move |gesture, _, _| {
            let Some(root) = root.upgrade() else {
                return;
            };
            let now = gesture
                .point(None)
                .and_then(|(x, y)| in_parent(&root, x, y));
            let (Some((x0, y0)), Some((x, y))) = (start.get(), now) else {
                return;
            };
            offset_now.set(Some((x - x0, y - y0)));
            if let Some(parent) = root.parent() {
                parent.queue_allocate();
            }
        });
        let start = self.drag_start.clone();
        let root = self.root.downgrade();
        self.drag.connect_drag_end(move |_, dx, dy| {
            start.set(None);
            // Without an update the card never moved: the gesture's own
            // offsets are then right.
            let (dx, dy) = offset.take().unwrap_or((dx, dy));
            let Some(root) = root.upgrade() else {
                return;
            };
            let Some(parent) = root.parent() else {
                return;
            };
            let (pw, ph) = (parent.width(), parent.height());
            let (w, h) = natural_size(&root);
            let (x0, y0) = corner_origin(&root, pw, ph, w, h);
            let centre = (
                f64::from(x0) + dx + f64::from(w) / 2.0,
                f64::from(y0) + dy + f64::from(h) / 2.0,
            );
            on_event(CardEvent::Dropped {
                centre,
                pane: (f64::from(pw), f64::from(ph)),
            });
            parent.queue_allocate();
        });
    }

    /// The overlay's `get-child-position` for the card: during a drag, the
    /// corner position moved by the pointer and kept inside the overlay;
    /// otherwise `None`, so GTK places it by its aligns.
    pub(crate) fn child_position(
        &self,
        overlay: &gtk4::Overlay,
        child: &gtk4::Widget,
    ) -> Option<gdk4::Rectangle> {
        if child != self.root.upcast_ref::<gtk4::Widget>() {
            return None;
        }
        // A new pane width refits the entry, after this allocation (a size
        // request changed during one would be lost).
        if self.pane_width.replace(overlay.width()) != overlay.width() {
            let card = self.clone();
            glib::idle_add_local_once(move || card.fit_entry());
        }
        let (dx, dy) = self.drag_offset.get()?;
        let (pw, ph) = (overlay.width(), overlay.height());
        let (w, h) = natural_size(&self.root);
        let (x0, y0) = corner_origin(&self.root, pw, ph, w, h);
        let x = (x0 + dx.round() as i32).clamp(0, (pw - w).max(0));
        let y = (y0 + dy.round() as i32).clamp(0, (ph - h).max(0));
        Some(gdk4::Rectangle::new(x, y, w.min(pw), h.min(ph)))
    }
}

/// Point (`x`, `y`) of `root` in its parent's coordinates.
fn in_parent(root: &gtk4::Box, x: f64, y: f64) -> Option<(f64, f64)> {
    let parent = root.parent()?;
    let p = root.compute_point(&parent, &gtk4::graphene::Point::new(x as f32, y as f32))?;
    Some((f64::from(p.x()), f64::from(p.y())))
}

/// The card's natural size, margins included.
fn natural_size(root: &gtk4::Box) -> (i32, i32) {
    let w = root.measure(gtk4::Orientation::Horizontal, -1).1;
    let h = root.measure(gtk4::Orientation::Vertical, w).1;
    (w, h)
}

/// Where the card's corner puts its top-left in a `pw` × `ph` overlay.
fn corner_origin(root: &gtk4::Box, pw: i32, ph: i32, w: i32, h: i32) -> (i32, i32) {
    let x = if root.halign() == gtk4::Align::Start {
        0
    } else {
        pw - w
    };
    let y = if root.valign() == gtk4::Align::Start {
        0
    } else {
        ph - h
    };
    (x, y)
}

/// The bound action of a key press on the card, if the allow-list runs it.
/// The same layout-aware resolver as the terminal's key controller.
fn bound_card_action(
    ctrl: &gtk4::EventControllerKey,
    keyval: gdk4::Key,
    keycode: u32,
    state: gdk4::ModifierType,
) -> Option<CardEvent> {
    let combo = crate::keybinds::key_combo_from_gdk(keyval, state);
    let event = ctrl.current_event();
    let layout_keys = || {
        let layout = event
            .clone()
            .and_then(|e| e.downcast::<gdk4::KeyEvent>().ok())
            .map_or(0, |e| e.layout());
        ctrl.widget()
            .map(|w| crate::keybinds::layout_keys(&w.display(), keycode, layout))
            .unwrap_or_default()
    };
    // The table lock is released before the event is handled: an action may
    // reload the keybinds.
    let action = {
        let guard = crate::keybinds::keybinds();
        crate::keybinds::lookup_layout_aware(combo, layout_keys, |c| {
            guard.lookup(c).map(|b| b.action.clone())
        })
    }?;
    card_action(&action)
}

/// What the user did on the card.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CardEvent {
    /// The entry's text changed (raw, not normalised).
    QueryChanged(String),
    /// Go to the next (older) match.
    Next,
    /// Go to the previous (newer) match.
    Previous,
    /// Close the card.
    Close,
    /// `terminal.find` while the card has the keys: select the query.
    Find,
    /// A bound `win.*`, `tab.*` or `pane.*` action to activate on the pane.
    Action(String),
    /// The entry gained (`true`) or lost the keyboard focus.
    Focus(bool),
    /// A drag ended with the card's centre at `centre` in a pane of `pane`
    /// logical px.
    Dropped {
        centre: (f64, f64),
        pane: (f64, f64),
    },
}

/// The card's allow-list for bound shortcuts. Every other `terminal.*`
/// action (copy, paste, emoji, zoom, close) is refused, so its key goes on to
/// the entry and acts on the query, never on the terminal.
pub(crate) fn card_action(action: &str) -> Option<CardEvent> {
    match action {
        "terminal.find" => Some(CardEvent::Find),
        "terminal.find-next" => Some(CardEvent::Next),
        "terminal.find-previous" => Some(CardEvent::Previous),
        a if ["win.", "tab.", "pane."].iter().any(|p| a.starts_with(p)) => {
            Some(CardEvent::Action(a.to_owned()))
        }
        _ => None,
    }
}

/// The card's own keys, read after the entry's: Return and keypad Enter go
/// to the next match, with Shift to the previous one; Escape closes.
pub(crate) fn card_key(keyval: gdk4::Key, state: gdk4::ModifierType) -> Option<CardEvent> {
    let shift = state.contains(gdk4::ModifierType::SHIFT_MASK);
    match keyval {
        gdk4::Key::Return | gdk4::Key::KP_Enter | gdk4::Key::ISO_Enter => Some(if shift {
            CardEvent::Previous
        } else {
            CardEvent::Next
        }),
        gdk4::Key::Escape => Some(CardEvent::Close),
        _ => None,
    }
}

/// `(halign, valign)` that put the card in `corner` ("end" follows the text
/// direction, as GTK's `Align::End` does).
pub(crate) fn aligns(corner: Corner) -> (gtk4::Align, gtk4::Align) {
    use gtk4::Align::{End, Start};
    match corner {
        Corner::TopStart => (Start, Start),
        Corner::TopEnd => (End, Start),
        Corner::BottomStart => (Start, End),
        Corner::BottomEnd => (End, End),
    }
}

/// The counter's accessible description: "3 of 120 matches", in the session
/// language.
pub(crate) fn counter_description(words: &CounterWords) -> String {
    match *words {
        CounterWords::Silent => String::new(),
        // Translators: [a11y-description] Terminal pane › Find bar › Match counter. Read by screen readers: the search text is nowhere in the pane. Max 40 chars.
        CounterWords::NoMatches => gettext("No matches"),
        CounterWords::Of { k, n, capped } => {
            let n: u32 = n.try_into().unwrap_or(u32::MAX);
            if capped {
                ngettext_f(
                    // Translators: [a11y-description] Terminal pane › Find bar › Match counter. Read by screen readers: the search stopped counting at a limit. {k}: the selected match's number, 0 when none is selected, e.g. `3`. {n}: the limit, e.g. `10000`. Max 60 chars.
                    "{k} of more than {n} match",
                    "{k} of more than {n} matches",
                    n,
                    &[("k", &k), ("n", &n)],
                )
            } else {
                ngettext_f(
                    // Translators: [a11y-description] Terminal pane › Find bar › Match counter. Read by screen readers. {k}: the selected match's number, 0 when none is selected, e.g. `3`. {n}: how many matches there are, e.g. `120`. Max 60 chars.
                    "{k} of {n} match",
                    "{k} of {n} matches",
                    n,
                    &[("k", &k), ("n", &n)],
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdk4::ModifierType as M;

    #[test]
    fn only_find_actions_and_window_tab_pane_actions_run_from_the_card() {
        assert_eq!(card_action("terminal.find"), Some(CardEvent::Find));
        assert_eq!(card_action("terminal.find-next"), Some(CardEvent::Next));
        assert_eq!(
            card_action("terminal.find-previous"),
            Some(CardEvent::Previous)
        );
        for allowed in [
            "win.new-tab",
            "tab.rename",
            "pane.split-right",
            "win.switch-tab-3",
        ] {
            assert_eq!(
                card_action(allowed),
                Some(CardEvent::Action(allowed.into())),
                "{allowed}"
            );
        }
        for refused in [
            "terminal.copy",
            "terminal.paste",
            "terminal.insert-emoji",
            "terminal.zoom-in",
            "terminal.close",
            "session.add-right",
            "app.quit",
            "custom.action",
            "",
            "winx.new-tab",
        ] {
            assert_eq!(card_action(refused), None, "{refused}");
        }
    }

    #[test]
    fn return_steps_older_shift_return_newer_and_escape_closes() {
        assert_eq!(
            card_key(gdk4::Key::Return, M::empty()),
            Some(CardEvent::Next)
        );
        assert_eq!(
            card_key(gdk4::Key::KP_Enter, M::empty()),
            Some(CardEvent::Next)
        );
        assert_eq!(
            card_key(gdk4::Key::Return, M::SHIFT_MASK),
            Some(CardEvent::Previous)
        );
        assert_eq!(
            card_key(gdk4::Key::KP_Enter, M::SHIFT_MASK),
            Some(CardEvent::Previous)
        );
        assert_eq!(
            card_key(gdk4::Key::Escape, M::empty()),
            Some(CardEvent::Close)
        );
        assert_eq!(card_key(gdk4::Key::a, M::empty()), None);
        assert_eq!(card_key(gdk4::Key::g, M::CONTROL_MASK), None);
    }

    #[test]
    fn corners_map_to_aligns() {
        use gtk4::Align::{End, Start};
        assert_eq!(aligns(Corner::TopStart), (Start, Start));
        assert_eq!(aligns(Corner::TopEnd), (End, Start));
        assert_eq!(aligns(Corner::BottomStart), (Start, End));
        assert_eq!(aligns(Corner::BottomEnd), (End, End));
        assert_eq!(
            aligns(Corner::default()),
            (End, Start),
            "top-end by default"
        );
    }

    #[test]
    fn the_counter_is_described_in_words() {
        let of = |k, n, capped| counter_description(&CounterWords::Of { k, n, capped });
        assert_eq!(counter_description(&CounterWords::Silent), "");
        assert_eq!(counter_description(&CounterWords::NoMatches), "No matches");
        assert_eq!(of(3, 120, false), "3 of 120 matches");
        assert_eq!(of(0, 120, false), "0 of 120 matches");
        assert_eq!(of(1, 10_214, true), "1 of more than 10214 matches");
    }

    /// Return and Escape reach the entry (and its input method) before the
    /// card acts on them: a composition commits or cancels instead of the
    /// card stepping or closing. The card hears them after the entry: Return
    /// as the entry's `activate`, Escape as its `stop-search`, anything the
    /// entry leaves in the bubble phase.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_entry_sees_return_and_escape_first"]
    fn the_entry_sees_return_and_escape_first() {
        use glib::translate::IntoGlib;
        crate::test_display::init_test_display();
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = events.clone();
        let card = FindCard::new(move |e| log.borrow_mut().push(e));
        let press = |ctrl: &gtk4::EventControllerKey, key: gdk4::Key, mods: M| {
            ctrl.emit_by_name::<bool>("key-pressed", &[&key.into_glib(), &0u32, &mods])
        };
        assert_eq!(
            card.keys.propagation_phase(),
            gtk4::PropagationPhase::Capture
        );
        for key in [gdk4::Key::Return, gdk4::Key::KP_Enter, gdk4::Key::Escape] {
            assert!(
                !press(&card.keys, key, M::empty()),
                "{key:?} is not taken before the entry"
            );
        }
        assert!(events.borrow().is_empty());
        assert_eq!(
            card.nav_keys.propagation_phase(),
            gtk4::PropagationPhase::Bubble
        );
        assert!(press(&card.nav_keys, gdk4::Key::Return, M::SHIFT_MASK));
        card.entry.emit_activate();
        card.entry.emit_by_name::<()>("stop-search", &[]);
        assert_eq!(
            events.borrow().as_slice(),
            [CardEvent::Previous, CardEvent::Next, CardEvent::Close]
        );
    }

    /// A card in a 900 px window, shown, with its first layout done.
    #[cfg(test)]
    fn shown_card() -> (FindCard, gtk4::Window) {
        let card = FindCard::new(|_| {});
        card.root.set_visible(true);
        let window = gtk4::Window::new();
        window.set_default_size(900, 200);
        window.set_child(Some(&card.root));
        window.present();
        crate::presenter::test_support::pump_frames(&window, 8);
        (card, window)
    }

    /// The card's natural width, px.
    #[cfg(test)]
    fn natural_width(card: &FindCard) -> i32 {
        card.root.measure(gtk4::Orientation::Horizontal, -1).1
    }

    /// An empty query gives a card of entry, arrows and close alone: the
    /// counter and spinner take no room. A count takes the width of its text.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_empty_query_gives_a_compact_card"]
    fn an_empty_query_gives_a_compact_card() {
        crate::test_display::init_test_display();
        use crate::presenter::test_support::pump_frames;
        let (card, window) = shown_card();
        let compact = natural_width(&card);
        assert!(!card.counter.is_visible() && !card.spinner.is_visible());
        assert_eq!(card.counter.width() + card.spinner.width(), 0);
        card.entry.set_text("a");
        card.set_counter("3/15", false, "", false);
        pump_frames(&window, 3);
        let short = natural_width(&card);
        card.set_counter("120/4500", false, "", false);
        pump_frames(&window, 3);
        let long = natural_width(&card);
        assert!(compact < short && short < long, "{compact} {short} {long}");
        // The counter follows its text down as well as up.
        card.set_counter("0/0", false, "", false);
        pump_frames(&window, 3);
        let zero = natural_width(&card);
        assert!(compact < zero && zero < short, "{compact} {zero} {short}");
        // Clearing the query gives the room back.
        card.entry.set_text("");
        card.set_counter("", false, "", true);
        pump_frames(&window, 3);
        assert_eq!(natural_width(&card), compact);
        window.destroy();
    }

    /// The spinner takes room, its width and a gap, only while it shows.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_spinner_takes_room_only_while_in_use"]
    fn the_spinner_takes_room_only_while_in_use() {
        crate::test_display::init_test_display();
        use crate::presenter::test_support::pump_frames;
        let (card, window) = shown_card();
        let compact = natural_width(&card);
        card.set_spinner(Some(Some(40)));
        pump_frames(&window, 3);
        assert!(card.spinner_shown());
        assert_eq!(
            natural_width(&card),
            compact + crate::search_spinner::SIZE + CARD_SPACING
        );
        card.set_spinner(None);
        pump_frames(&window, 3);
        assert!(!card.spinner_shown());
        assert_eq!(natural_width(&card), compact);
        window.destroy();
    }

    /// A search starts at every key: a blank result, then a count, then
    /// another. A blank keeps the previous count (dimmed), so nothing flashes
    /// between keys, and the card is always as wide as the count it shows,
    /// in both directions.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_width_follows_the_count_while_typing"]
    fn the_card_width_follows_the_count_while_typing() {
        crate::test_display::init_test_display();
        use crate::presenter::test_support::pump_frames;
        let (card, window) = shown_card();
        card.entry.set_text("a");
        let mut width_of = std::collections::HashMap::new();
        let mut last = String::new();
        for label in ["120/4500", "", "0/0", "", "3/15", "120/4500", "", "0/0"] {
            card.set_counter(label, false, "", false);
            pump_frames(&window, 2);
            if !label.is_empty() {
                last = label.to_string();
            }
            assert_eq!(card.counter.text(), last, "{label:?} keeps the last count");
            let width = natural_width(&card);
            let seen = *width_of.entry(last.clone()).or_insert(width);
            assert_eq!(width, seen, "one width per count text ({last})");
        }
        assert!(width_of["0/0"] < width_of["3/15"] && width_of["3/15"] < width_of["120/4500"]);
        window.destroy();
    }

    /// The card inside an overlay `width` px wide (as the pane's, which its
    /// children do not stretch), with a count and the spinner on: the card's
    /// bounds there, whether everything fits, and what the card kept.
    #[cfg(test)]
    fn laid_in(width: i32) -> (bool, bool, bool) {
        let card = FindCard::new(|_| {});
        card.root.set_visible(true);
        // The card's padding and border come from the app's stylesheet.
        let css = gtk4::CssProvider::new();
        css.load_from_string(FIND_CARD_CSS);
        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let overlay = gtk4::Overlay::new();
        overlay.set_size_request(width, 200);
        overlay.set_child(Some(&gtk4::Box::new(gtk4::Orientation::Vertical, 0)));
        overlay.add_overlay(&card.root);
        overlay.set_measure_overlay(&card.root, false);
        let again = card.clone();
        overlay.connect_get_child_position(move |o, child| again.child_position(o, child));
        let window = gtk4::Window::new();
        window.set_default_size(width, 200);
        window.set_child(Some(&overlay));
        window.present();
        card.entry.set_text("a");
        card.set_counter("1/15", false, "", false);
        card.set_spinner(Some(Some(30)));
        // The pane's width reaches the card in one frame and refits it in the
        // next idle; the relayout after that needs frames of its own.
        crate::presenter::test_support::pump_frames(&window, 24);
        let inside = |w: &gtk4::Widget, parent: &gtk4::Widget| {
            w.compute_bounds(parent).is_some_and(|b| {
                b.x() >= -0.5 && b.y() >= -0.5 && b.x() + b.width() <= parent.width() as f32 + 0.5
            })
        };
        let root: &gtk4::Widget = card.root.upcast_ref();
        let fits = inside(root, overlay.upcast_ref())
            && [&card.next, &card.previous, &card.close]
                .iter()
                .all(|b| inside(b.upcast_ref(), root))
            && card.entry_room() >= card.entry_floor();
        let counter = card.counter.is_mapped() && card.counter.width() > 0;
        let spinner = card.spinner_shown();
        window.destroy();
        (fits, counter, spinner)
    }

    /// Narrow panes: nothing is clipped, the entry stays usable, and the
    /// card gives up the count, then the spinner, instead. Below about
    /// 236 px the buttons and a two-character entry no longer fit at all.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_fits_small_panes"]
    fn the_card_fits_small_panes() {
        crate::test_display::init_test_display();
        let mut seen = Vec::new();
        for width in [200, 240, 320, 380, 400, 500] {
            let (fits, counter, spinner) = laid_in(width);
            if width >= 240 {
                assert!(fits, "clipped at {width} px");
            }
            assert!(!counter || spinner, "count without spinner at {width} px");
            seen.push((width, counter, spinner));
        }
        // Wider never shows less.
        for pair in seen.windows(2) {
            assert!(pair[1].1 >= pair[0].1 && pair[1].2 >= pair[0].2, "{pair:?}");
        }
        assert!(seen.last().is_some_and(|s| s.1 && s.2), "never everything");
    }

    /// The children run counter, spinner, entry, arrows, close, left to
    /// right, none overlapping, whatever the count.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_children_run_counter_spinner_entry_arrows_close"]
    fn the_children_run_counter_spinner_entry_arrows_close() {
        crate::test_display::init_test_display();
        let card = FindCard::new(|_| {});
        card.root.set_visible(true);
        let window = gtk4::Window::new();
        window.set_default_size(900, 200);
        window.set_child(Some(&card.root));
        window.present();
        use crate::presenter::test_support::pump_frames;
        card.entry.set_text("a");
        card.set_counter("1/10", false, "", false);
        card.set_spinner(Some(None));
        let arrows = card.next.parent().expect("arrows box");
        let slots = [
            card.counter.clone().upcast::<gtk4::Widget>(),
            (*card.spinner).clone().upcast(),
            card.entry.clone().upcast(),
            arrows,
            card.close.clone().upcast(),
        ];
        for label in ["1/10", "999/9999", "0/0"] {
            card.set_counter(label, false, "", false);
            pump_frames(&window, 4);
            let rects: Vec<_> = slots
                .iter()
                .map(|w| w.compute_bounds(&card.root).expect("bounds"))
                .collect();
            for (i, pair) in rects.windows(2).enumerate() {
                assert!(
                    pair[0].x() + pair[0].width() <= pair[1].x() + 0.5,
                    "{label:?}: children {i} and {} overlap: {pair:?}",
                    i + 1
                );
            }
            assert!(card.spinner_shown() && card.spinner.width() > 0);
        }
        window.destroy();
    }

    #[test]
    fn the_card_wears_the_popover_palette_of_its_scheme() {
        use tililix_core::HexColor;
        let dark = (
            HexColor {
                r: 220,
                g: 220,
                b: 220,
            },
            HexColor {
                r: 20,
                g: 22,
                b: 30,
            },
        );
        let light = (
            HexColor {
                r: 30,
                g: 30,
                b: 30,
            },
            HexColor {
                r: 250,
                g: 248,
                b: 240,
            },
        );
        for (fg, bg) in [dark, light] {
            let css = palette_css("c", fg, bg);
            let (surfaces, text) = crate::application::ui_text_for(fg, bg);
            let raised = crate::scoped_css::rgb(surfaces.raised);
            let ui_fg = crate::scoped_css::rgb(text.fg);
            assert!(
                css.contains(&format!("background-color: {raised};")),
                "{css}"
            );
            assert!(
                css.contains(&format!("--popover-bg-color: {raised};")),
                "{css}"
            );
            assert!(css.contains(&format!("color: {ui_fg};")), "{css}");
            assert!(
                !css.contains("#555555"),
                "the outline comes from the palette"
            );
        }
        assert_ne!(
            palette_css("c", dark.0, dark.1),
            palette_css("c", light.0, light.1)
        );
    }

    #[test]
    fn the_card_css_matches_ghostty_s_overlay() {
        for rule in [
            "padding: 6px 8px",
            "border-radius: 8px",
            "outline-width: 1px",
        ] {
            assert!(FIND_CARD_CSS.contains(rule), "{rule}");
        }
        assert!(crate::application::pane_chrome_css_for_test().contains(".find-card"));
    }

    /// The widget tree: entry limits on the delegate, the counter's width and
    /// alignment, tooltips (the only place the card keys appear), names for
    /// assistive technology, hidden and top-end by default.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh find_card_builds_its_widget_tree"]
    fn find_card_builds_its_widget_tree() {
        crate::test_display::init_test_display();
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = events.clone();
        let card = FindCard::new(move |e| log.borrow_mut().push(e));
        assert!(!card.root.is_visible(), "hidden until opened");
        assert_eq!(card.root.accessible_role(), gtk4::AccessibleRole::Search);
        assert_eq!(
            (card.root.halign(), card.root.valign()),
            aligns(Corner::TopEnd)
        );
        assert!(card.root.has_css_class("find-card"));
        let text = card
            .entry
            .delegate()
            .and_downcast::<gtk4::Text>()
            .expect("a GtkText delegate");
        assert_eq!(text.max_length(), 256);
        assert!(text.must_truncate_multiline());
        assert_eq!(card.entry.placeholder_text().as_deref(), Some("Find…"));
        assert_eq!(card.entry.search_delay(), 0);
        assert_eq!(
            card.next.tooltip_text().as_deref(),
            Some("Find Next (Return)")
        );
        assert_eq!(
            card.previous.tooltip_text().as_deref(),
            Some("Find Previous (Shift+Return)")
        );
        assert_eq!(card.close.tooltip_text().as_deref(), Some("Close (Escape)"));

        card.next.emit_clicked();
        card.previous.emit_clicked();
        card.close.emit_clicked();
        assert_eq!(
            events.borrow().as_slice(),
            [CardEvent::Next, CardEvent::Previous, CardEvent::Close]
        );

        card.set_counter("3/120", false, "3 of 120 matches", false);
        assert!(card.counter.get_visible() && card.counter.text() == "3/120");
        card.set_counter("0/0", true, "No matches", false);
        assert!(card.entry.has_css_class("error"));
        card.set_counter("", false, "", true);
        assert!(card.counter.text().is_empty() && !card.entry.has_css_class("error"));
    }
}
