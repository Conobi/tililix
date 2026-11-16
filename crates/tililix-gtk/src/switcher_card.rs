//! The tab switcher card: a text-only list of the window's tabs in recently
//! used order, shown over the content while a recent-use cycle runs.
//!
//! The card never takes the keyboard focus: the cycle is driven by the
//! window's key observer, and the card mirrors the core's history and
//! candidate. It does take the pointer: a click on a row reports that row,
//! the wheel scrolls a long list, and hover only lights a row without moving
//! the candidate. Rows are a snapshot taken at each refresh.

use gtk4::prelude::*;
use tililix_i18n::pgettext;

/// Widest the card grows, in logical px; longer titles are ellipsized.
const MAX_WIDTH: i32 = 480;

/// Narrowest the card gets, in logical px, so short titles do not make a
/// sliver.
const MIN_WIDTH: i32 = 280;

/// Tallest the card grows, in logical px, before its list scrolls.
const MAX_HEIGHT: i32 = 320;

/// The card's CSS class. Its opaque colours are the window's popover palette
/// (`build_popover_css`), so the card reads like a menu over the terminal.
pub(crate) const SWITCHER_CARD_CLASS: &str = "switcher-card";

/// The card's shape, loaded with the pane chrome: a popover's radius, a
/// border in the text colour at 15 % and a drop shadow lifting it off the
/// terminal. Its colours come from the window's palette, not from here.
pub(crate) const SWITCHER_CARD_CSS: &str = ".switcher-card { padding: 6px; \
     border-radius: 12px; \
     box-shadow: 0 0 0 1px alpha(currentColor, 0.15), \
     0 4px 18px rgba(0,0,0,0.35); } \
     .switcher-card list { background: none; }";

/// One tab of the card: its page title and the page's indicator icon (the
/// bell or activity marker the tab shows), if any.
pub(crate) struct Row {
    pub(crate) title: String,
    pub(crate) icon: Option<gtk4::gio::Icon>,
}

/// The card's widgets. Cheap to clone (GObject references).
#[derive(Clone)]
pub(crate) struct SwitcherCard {
    /// The widget to add to an overlay; hidden until shown.
    root: gtk4::ScrolledWindow,
    list: gtk4::ListBox,
}

impl SwitcherCard {
    /// Builds a hidden, empty card centred in its parent.
    pub(crate) fn new() -> Self {
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::Single)
            .focusable(false)
            .focus_on_click(false)
            .accessible_role(gtk4::AccessibleRole::List)
            .build();
        list.add_css_class("navigation-sidebar");
        // Translators: [a11y-name] Tab switcher card. Names the list of tabs shown while Ctrl+Tab is held. Max 30 chars.
        let label = pgettext("tab-switcher", "Recently Used Tabs");
        list.update_property(&[gtk4::accessible::Property::Label(&label)]);
        let root = gtk4::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .min_content_width(MIN_WIDTH)
            .max_content_width(MAX_WIDTH)
            .max_content_height(MAX_HEIGHT)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .focusable(false)
            .focus_on_click(false)
            .visible(false)
            .build();
        root.add_css_class(SWITCHER_CARD_CLASS);
        // The rounded corners must clip the list's selected row.
        root.set_overflow(gtk4::Overflow::Hidden);
        Self { root, list }
    }

    /// The widget to add to the window's content overlay, above the tabs.
    pub(crate) fn widget(&self) -> &gtk4::ScrolledWindow {
        &self.root
    }

    /// Whether the card is visible, which stays false until a cycle's first
    /// step has waited out its delay or a second step is made.
    pub(crate) fn is_shown(&self) -> bool {
        self.root.is_visible()
    }

    /// Calls `f` with the row index when a row is clicked. The card does not
    /// move its highlight itself: the owner answers by refreshing the rows.
    pub(crate) fn connect_row_activated(&self, f: impl Fn(usize) + 'static) {
        self.list.connect_row_activated(move |_, row| {
            if let Ok(index) = usize::try_from(row.index()) {
                f(index);
            }
        });
    }

    /// Shows or hides the card without touching its rows or the window's
    /// delay timer, which the window owns.
    pub(crate) fn set_shown(&self, shown: bool) {
        self.root.set_visible(shown);
    }

    /// Replaces the rows and highlights the one at `candidate`, scrolling it
    /// into view once the card has its size.
    pub(crate) fn set_rows(&self, rows: &[Row], candidate: usize) {
        self.list.remove_all();
        for row in rows {
            self.list.append(&row_widget(row));
        }
        let Some(selected) = i32::try_from(candidate)
            .ok()
            .and_then(|i| self.list.row_at_index(i))
        else {
            return;
        };
        self.list.select_row(Some(&selected));
        let (list, scroller) = (self.list.clone(), self.root.clone());
        gtk4::glib::idle_add_local_once(move || {
            let Some(bounds) = selected.compute_bounds(&list) else {
                return;
            };
            let adjustment = scroller.vadjustment();
            let (top, bottom) = (
                f64::from(bounds.y()),
                f64::from(bounds.y() + bounds.height()),
            );
            if top < adjustment.value() {
                adjustment.set_value(top);
            } else if bottom > adjustment.value() + adjustment.page_size() {
                adjustment.set_value(bottom - adjustment.page_size());
            }
        });
    }

    /// The rows' titles, top to bottom.
    #[cfg(test)]
    pub(crate) fn titles(&self) -> Vec<String> {
        (0..)
            .map_while(|i| self.list.row_at_index(i))
            .filter_map(|row| row.child())
            .filter_map(|b| b.last_child())
            .filter_map(|l| l.downcast::<gtk4::Label>().ok())
            .map(|l| l.text().to_string())
            .collect()
    }

    /// Emits `row-activated` for row `index`, as a click on it would.
    #[cfg(test)]
    pub(crate) fn activate_row_for_test(&self, index: i32) {
        self.list
            .emit_by_name::<()>("row-activated", &[&self.list.row_at_index(index)]);
    }

    /// The index of the highlighted row.
    #[cfg(test)]
    pub(crate) fn candidate(&self) -> Option<i32> {
        self.list.selected_row().map(|r| r.index())
    }

    /// Whether row `index` shows an indicator icon.
    #[cfg(test)]
    pub(crate) fn row_has_icon(&self, index: i32) -> bool {
        self.list
            .row_at_index(index)
            .and_then(|r| r.child())
            .and_then(|b| b.first_child())
            .and_then(|i| i.downcast::<gtk4::Image>().ok())
            .is_some_and(|i| i.is_visible())
    }
}

/// One row: the indicator icon slot (kept, hidden when empty, so titles line
/// up) then the ellipsized title.
fn row_widget(row: &Row) -> gtk4::ListBoxRow {
    let line = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let icon = gtk4::Image::new();
    icon.set_icon_size(gtk4::IconSize::Normal);
    match &row.icon {
        Some(gicon) => icon.set_from_gicon(gicon),
        None => icon.set_visible(false),
    }
    let title = gtk4::Label::builder()
        .label(&row.title)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .xalign(0.0)
        .hexpand(true)
        .build();
    line.append(&icon);
    line.append(&title);
    gtk4::ListBoxRow::builder()
        .child(&line)
        .activatable(true)
        .focusable(false)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_switcher_stylesheet_parses"]
    fn the_switcher_stylesheet_parses() {
        crate::test_display::init_test_display();
        let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let provider = gtk4::CssProvider::new();
        let seen = std::rc::Rc::clone(&errors);
        provider.connect_parsing_error(move |_, section, error| {
            seen.borrow_mut()
                .push(format!("{}: {error}", section.to_str()));
        });
        provider.load_from_string(SWITCHER_CARD_CSS);
        assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
    }

    fn rows(titles: &[&str]) -> Vec<Row> {
        titles
            .iter()
            .map(|t| Row {
                title: (*t).to_owned(),
                icon: None,
            })
            .collect()
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_lists_rows_and_marks_the_candidate"]
    fn the_card_lists_rows_and_marks_the_candidate() {
        crate::test_display::init_test_display();
        let card = SwitcherCard::new();
        assert!(!card.is_shown(), "hidden until asked");
        card.set_rows(&rows(&["one", "two", "three"]), 1);
        assert_eq!(card.titles(), ["one", "two", "three"]);
        assert_eq!(card.candidate(), Some(1));
        card.set_rows(&rows(&["a", "b"]), 0);
        assert_eq!(card.titles(), ["a", "b"], "rows are replaced, not appended");
        assert_eq!(card.candidate(), Some(0));
        card.set_shown(true);
        assert!(card.is_shown());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_card_takes_the_pointer_but_never_the_focus"]
    fn the_card_takes_the_pointer_but_never_the_focus() {
        crate::test_display::init_test_display();
        let card = SwitcherCard::new();
        card.set_rows(&rows(&["one", "two"]), 0);
        let root = card.widget();
        assert!(!root.is_focusable() && !root.property::<bool>("focus-on-click"));
        assert!(root.can_target() && card.list.can_target());
        assert!(!card.list.is_focusable() && !card.list.property::<bool>("focus-on-click"));
        let row = card.list.row_at_index(0).expect("a row");
        assert!(row.can_target() && row.is_activatable());
        assert!(!row.is_focusable());
        let clicked = std::rc::Rc::new(std::cell::Cell::new(None));
        let seen = clicked.clone();
        card.connect_row_activated(move |i| seen.set(Some(i)));
        card.list
            .emit_by_name::<()>("row-activated", &[&card.list.row_at_index(1)]);
        assert_eq!(clicked.get(), Some(1));
        assert_eq!(card.list.accessible_role(), gtk4::AccessibleRole::List);
        let label = card
            .list
            .row_at_index(0)
            .and_then(|r| r.child())
            .and_then(|b| b.last_child())
            .and_then(|l| l.downcast::<gtk4::Label>().ok())
            .expect("a title label");
        assert_eq!(label.ellipsize(), gtk4::pango::EllipsizeMode::End);
        assert_eq!(root.max_content_width(), MAX_WIDTH);
    }
}
