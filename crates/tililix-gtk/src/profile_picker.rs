//! Profile creation picker popover.
//!
//! Context-colour dots at the top, then the profiles in the user's order
//! with color scheme swatches. Choosing a profile row hands the name and the
//! armed colour to one callback and closes the popover.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_core::Config;
use tililix_i18n::{gettext, pgettext};

/// Builds the creation picker: context-colour dots on top, then the profiles
/// in [`Config::ordered_profile_names`] order, each with its color scheme
/// swatch. Swatches show each profile's theme from `themes`.
///
/// `indicated_profile` is the profile creation would resolve to on its own —
/// the global default for a new tab, the parent pane's profile for a split.
///
/// Clicking a dot arms a colour (clicking the armed colour disarms it);
/// clicking a profile row calls `on_choice(name, armed_context)` and closes.
pub fn build_creation_picker(
    config: &Config,
    themes: &tililix_core::ThemeLibrary,
    indicated_profile: &str,
    anchor: &impl IsA<gtk4::Widget>,
    dots_profile: tililix_core::context::SchemeColorProfile,
    on_choice: impl Fn(String, Option<tililix_core::context::ContextTag>) + 'static,
) -> gtk4::Popover {
    use tililix_core::context::ContextTag;

    let popover = gtk4::Popover::new();
    popover.set_autohide(true);
    popover.set_parent(anchor.as_ref());
    popover.connect_closed(|p| {
        p.unparent();
    });

    let armed: Rc<RefCell<Option<ContextTag>>> = Rc::new(RefCell::new(None));

    let on_select = {
        let armed = armed.clone();
        move |name: String| {
            let tag = armed.borrow().clone();
            on_choice(name, tag);
        }
    };

    let page = build_picker_page(config, themes, &popover, indicated_profile, on_select);

    render_arming_row(&page.dot_slot, &dots_profile, &armed);

    popover.set_child(Some(&page.page));
    popover
}

/// Renders the arming row into `slot`: the context dots reflecting `armed`.
///
/// A pick writes `armed`; re-picking the armed colour disarms it. Nothing
/// here creates anything — the profile row is the only commit.
fn render_arming_row(
    slot: &gtk4::Box,
    profile: &tililix_core::context::SchemeColorProfile,
    armed: &Rc<RefCell<Option<tililix_core::context::ContextTag>>>,
) {
    use tililix_core::context::{ContextColorSpec, ContextTag};

    let active: crate::context_menu::ActiveSpec = {
        let armed = armed.clone();
        Rc::new(move || armed.borrow().as_ref().map(|t| t.color.clone()))
    };
    let on_change = {
        let armed = armed.clone();
        move |spec: Option<ContextColorSpec>| {
            *armed.borrow_mut() = spec.map(|color| ContextTag { color });
        }
    };
    slot.append(&crate::context_menu::build_dot_menu(
        profile, active, on_change,
    ));
}

/// The picker page widgets that callers keep hold of.
struct PickerPage {
    page: gtk4::Box,
    dot_slot: gtk4::Box,
}

/// Most profile rows the picker shows without a scrollbar; more scroll under its 300 px cap.
const PICKER_ROWS_UNSCROLLED: usize = 7;

/// Builds the picker page: arming dot slot at the top, separator, then the
/// profile list with scheme swatches.
fn build_picker_page(
    config: &Config,
    themes: &tililix_core::ThemeLibrary,
    popover: &gtk4::Popover,
    indicated: &str,
    on_select: impl Fn(String) + 'static,
) -> PickerPage {
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let dot_slot = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    dot_slot.set_halign(gtk4::Align::Center);
    dot_slot.set_valign(gtk4::Align::Center);
    dot_slot.set_margin_top(4);
    dot_slot.set_margin_bottom(4);
    dot_slot.set_margin_start(4);
    dot_slot.set_margin_end(4);
    vbox.append(&dot_slot);

    let separator = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    vbox.append(&separator);

    let list_box = gtk4::ListBox::new();
    list_box.set_selection_mode(gtk4::SelectionMode::None);
    list_box.add_css_class("boxed-list");

    let row_names = Rc::new(RefCell::new(Vec::<String>::new()));
    refresh_picker_list(&list_box, config, themes, &row_names, indicated);

    let popover_weak = popover.downgrade();
    let names_ref = Rc::clone(&row_names);
    list_box.connect_row_activated(move |_, row| {
        let idx = row.index();
        let names = names_ref.borrow();
        if let Some(profile_name) = names.get(idx as usize) {
            on_select(profile_name.clone());
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
        }
    });

    let scrolled = gtk4::ScrolledWindow::new();
    // A vertical scrollbar gives the window a minimum of its own (about two rows), so a short
    // list scrolls never and fits its rows exactly; only a long one scrolls under the cap.
    let long = row_names.borrow().len() > PICKER_ROWS_UNSCROLLED;
    let vertical = if long {
        gtk4::PolicyType::Automatic
    } else {
        gtk4::PolicyType::Never
    };
    scrolled.set_policy(gtk4::PolicyType::Never, vertical);
    scrolled.set_max_content_height(300);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_margin_top(8);
    scrolled.set_child(Some(&list_box));
    vbox.append(&scrolled);

    PickerPage {
        page: vbox,
        dot_slot,
    }
}

/// Refills the list rows from `config` (profiles, in the user's order) and
/// `themes` (their swatches), and stores the names in `row_names` by row index
/// for the activation handler.
fn refresh_picker_list(
    list_box: &gtk4::ListBox,
    config: &Config,
    themes: &tililix_core::ThemeLibrary,
    row_names: &Rc<RefCell<Vec<String>>>,
    indicated: &str,
) {
    while let Some(row) = list_box.row_at_index(0) {
        list_box.remove(&row);
    }

    let names = config.ordered_profile_names();
    for name in &names {
        let scheme_name = config
            .profiles
            .get(name)
            .map(|p| p.color_scheme.as_str())
            .unwrap_or(tililix_core::DEFAULT_SCHEME);
        let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(scheme_name, themes);
        let row = build_profile_row(name, name == indicated, scheme);
        list_box.append(&row);
    }

    *row_names.borrow_mut() = names;
}

/// Builds a single profile row: name on the left, optional check mark, and
/// a color scheme swatch on the right.
fn build_profile_row(
    name: &str,
    is_indicated: bool,
    scheme: &tililix_core::ColorScheme,
) -> gtk4::ListBoxRow {
    let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    hbox.set_margin_start(8);
    hbox.set_margin_end(8);
    hbox.set_margin_top(4);
    hbox.set_margin_bottom(4);

    let label = gtk4::Label::new(Some(name));
    label.set_halign(gtk4::Align::Start);
    label.set_hexpand(true);
    hbox.append(&label);

    if is_indicated {
        let check = gtk4::Image::from_icon_name("object-select-symbolic");
        check.set_halign(gtk4::Align::End);
        // Translators: [tooltip] New-pane profile picker › Check mark. The marked profile is used when the user picks none. Max 40 chars.
        check.set_tooltip_text(Some(&gettext("Used when you do not choose")));
        // Translators: [a11y-name] New-pane profile picker › Check mark. Read by screen readers instead of the icon. Max 30 chars.
        let a11y_name = pgettext("profile-picker", "Default profile");
        check.update_property(&[gtk4::accessible::Property::Label(&a11y_name)]);
        hbox.append(&check);
    }

    let swatch = crate::theme_swatch::swatch(scheme);
    hbox.append(&swatch);

    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&hbox));
    row.set_activatable(true);
    row.update_property(&[gtk4::accessible::Property::Label(name)]);
    row
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// The first `ListBox` under `root`.
    fn list_box(root: &gtk4::Widget) -> Option<gtk4::ListBox> {
        if let Ok(list) = root.clone().downcast::<gtk4::ListBox>() {
            return Some(list);
        }
        std::iter::successors(root.first_child(), |w| w.next_sibling())
            .find_map(|child| list_box(&child))
    }

    /// The profile names the rows show, top to bottom.
    fn row_names(list: &gtk4::ListBox) -> Vec<String> {
        std::iter::successors(list.row_at_index(0), |row| {
            list.row_at_index(row.index() + 1)
        })
        .filter_map(|row| row.child()?.first_child()?.downcast::<gtk4::Label>().ok())
        .map(|label| label.text().to_string())
        .collect()
    }

    /// Rows follow the user's order (unlisted last), and a row hands its own
    /// name to the callback.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_creation_picker_lists_profiles_in_the_user_order"]
    fn the_creation_picker_lists_profiles_in_the_user_order() {
        crate::test_display::init_test_display();
        let mut config = Config::default();
        for name in ["zulu", "alpha", "mike"] {
            config
                .add_profile(name.to_string(), tililix_core::Profile::default())
                .expect("a new name");
        }
        config.set_profile_order(["mike", "zulu"].map(String::from).to_vec());

        let window = gtk4::Window::new();
        let anchor = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        window.set_child(Some(&anchor));
        let scheme = tililix_core::color_scheme::default_scheme();
        let dots = tililix_core::context::SchemeColorProfile::from_scheme(scheme);
        let chosen: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let themes = tililix_core::ThemeLibrary::default();
        let picker = build_creation_picker(&config, &themes, "zulu", &anchor, dots, {
            let chosen = Rc::clone(&chosen);
            move |name, _| *chosen.borrow_mut() = Some(name)
        });

        let list = list_box(picker.upcast_ref()).expect("the profile list");
        assert_eq!(row_names(&list), ["mike", "zulu", "alpha"]);
        let first = list.row_at_index(0).expect("a first row");
        list.emit_by_name::<()>("row-activated", &[&first]);
        assert_eq!(chosen.borrow().as_deref(), Some("mike"));
    }

    use crate::presenter::test_support::pump_until;

    /// Safety net for condition waits; only reached when a test fails.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_creation_picker_list_fits_its_rows"]
    fn the_creation_picker_list_fits_its_rows() {
        crate::test_display::init_test_display();
        let window = gtk4::Window::new();
        window.set_default_size(400, 400);
        let anchor = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        window.set_child(Some(&anchor));
        window.present();
        let scheme = tililix_core::color_scheme::default_scheme();
        let themes = tililix_core::ThemeLibrary::default();
        for (count, extra) in [(1, &["one"][..]), (3, &["one", "two", "three"][..])] {
            let mut config = Config::default();
            for name in extra {
                config
                    .add_profile((*name).to_string(), tililix_core::Profile::default())
                    .expect("a new name");
            }
            let dots = tililix_core::context::SchemeColorProfile::from_scheme(scheme);
            let picker = build_creation_picker(&config, &themes, "one", &anchor, dots, |_, _| {});
            picker.popup();
            let list = list_box(picker.upcast_ref()).expect("the profile list");
            // Row heights and the box's size settle once the popover is allocated.
            assert!(
                pump_until(WAIT, || list.is_mapped()
                    && list.height() > 0
                    && (0..count)
                        .all(|i| list.row_at_index(i).is_some_and(|r| r.height() > 0))),
                "the list never got its size"
            );
            let rows: i32 = (0..count)
                .map(|i| list.row_at_index(i).expect("a row").height())
                .sum();
            let scroller = list.parent().and_then(|p| p.parent()).expect("its box");
            // The scrolled window adds its viewport's 1 px edges, nothing more.
            assert!(
                (0..=2).contains(&(scroller.height() - list.height())),
                "{count} profile(s): the box is {} high for a list of {}",
                scroller.height(),
                list.height()
            );
            if count == 1 {
                // One row and the list's and viewport's borders: no scrollbar minimum.
                assert!(
                    scroller.height() - rows <= 6,
                    "one profile: the box is {} high for a {rows} px row",
                    scroller.height()
                );
            }
            picker.popdown();
            assert!(
                pump_until(WAIT, || !picker.is_mapped()),
                "the popover never closed"
            );
        }
    }
}
