//! The profile's font picker: a dialog listing one entry per typeface from the font
//! catalogue, monospace fonts only unless the user switches that off, with the two weights
//! a profile stores and a preview drawn by the pane renderer.

mod dialog;
mod filter;
mod preview;
mod rows;
mod weights;

use std::rc::Rc;

use tililix_render::font::catalog::CatalogEntry;

use crate::subscribers::Subscription;

pub(super) use rows::SYSTEM_TITLE;
pub(super) use weights::weight_label;

/// One read of the catalogue for the picker.
pub(super) struct Listing {
    /// Entries in list order (collation of the displayed name).
    pub(super) entries: Vec<CatalogEntry>,
    /// The entry the stored family resolves to (the catalogue's reverse lookup).
    pub(super) current: Option<usize>,
}

/// Where the picker reads the catalogue from: the app's live catalogue in production, a
/// thread-local one the test controls in tests.
#[derive(Clone, Copy)]
pub(super) struct CatalogSource {
    /// Reads the catalogue for a stored family.
    pub(super) listing: fn(&str) -> Listing,
    /// Runs the callback after every catalogue change until the subscription is dropped.
    pub(super) subscribe: fn(Box<dyn Fn()>) -> Subscription,
}

impl CatalogSource {
    /// The app's catalogue (`font_catalog`), rebuilt on fontconfig changes and updated when
    /// the background monospace check finishes.
    pub(super) fn live() -> Self {
        Self {
            listing: |family| {
                let catalog = crate::font_catalog::catalog();
                Listing {
                    entries: catalog.entries().to_vec(),
                    current: catalog.lookup(family),
                }
            },
            subscribe: |changed| crate::font_catalog::subscribe(changed),
        }
    }
}

/// The Font row's chooser: the picker over Preferences, reading the app's live catalogue.
/// Select hands the entry's stored family and both weights to `done`.
pub(crate) fn chooser() -> super::FontChooser {
    Rc::new(
        |parent: &gtk4::Widget,
         profile: &tililix_core::Profile,
         scheme: &tililix_core::ColorScheme,
         done: Box<dyn FnOnce(super::FontChoice)>| {
            // The dialog owns the picker.
            let _ = dialog::Picker::open(parent, profile, scheme, CatalogSource::live(), done);
        },
    )
}

/// The picker's search entry, typeface list and preview in a page of its own (the first-run
/// setup), with its Weight row for the page to place, reading the app's live catalogue.
pub(crate) struct FontBrowser {
    widget: gtk4::Box,
    /// The picker behind the widget; its handlers hold it weakly, so it lives as long as this.
    picker: Rc<dialog::Picker>,
}

impl FontBrowser {
    /// The widget to place in the page.
    pub(crate) fn widget(&self) -> &gtk4::Box {
        &self.widget
    }

    /// The page's Size control changed: the preview draws at `points`.
    pub(crate) fn set_size(&self, points: f64) {
        self.picker.set_preview_size(points);
    }

    /// The Weight drop-down, not yet in any list: the page puts it with its other settings.
    pub(crate) fn weight_row(&self) -> &libadwaita::ComboRow {
        self.picker.weight_row()
    }
}

/// A [`FontBrowser`] opened on the draft `profile`'s font, its list scrolling inside
/// `list_height` logical px, then the picker's preview in `scheme`'s colours, at most
/// `preview_height` logical px. Every pick (row, weight, Return) goes to `changed` at once;
/// the draft's own font, selected on opening, is not sent.
pub(crate) fn browser(
    profile: &tililix_core::Profile,
    scheme: &tililix_core::ColorScheme,
    (list_height, preview_height): (i32, i32),
    changed: Box<dyn Fn(super::FontChoice)>,
) -> FontBrowser {
    let (picker, widget) = dialog::Picker::embed(
        profile,
        scheme,
        CatalogSource::live(),
        (list_height, preview_height),
        changed,
    );
    FontBrowser { widget, picker }
}

#[cfg(test)]
pub(super) mod testing {
    //! Fixtures shared by the picker's tests.

    use std::cell::RefCell;

    use libadwaita as adw;
    use libadwaita::prelude::*;
    use tililix_render::font::catalog::{CatalogEntry, WeightItem, WeightLabel};

    use super::{CatalogSource, Listing};
    use crate::subscribers::{self, Subscribers};

    /// The bundled default colour scheme.
    pub(super) fn scheme() -> tililix_core::ColorScheme {
        tililix_core::color_scheme::bundled_color_schemes()
            .get(tililix_core::color_scheme::DEFAULT_SCHEME)
            .cloned()
            .expect("the default scheme is bundled")
    }

    /// A monospace entry named and stored as `name`, with Regular and Bold faces, drawing its
    /// own name, without badges.
    pub(super) fn test_entry(name: &str) -> CatalogEntry {
        CatalogEntry {
            name: name.to_owned(),
            family: name.to_owned(),
            members: vec![name.to_owned()],
            weights: vec![
                WeightItem {
                    weight: 400,
                    label: WeightLabel::Text("Regular".to_owned()),
                    family: None,
                },
                WeightItem {
                    weight: 700,
                    label: WeightLabel::Text("Bold".to_owned()),
                    family: None,
                },
            ],
            monospace: true,
            nerd: false,
            nerd_v2: false,
            variable: false,
            draws_own_name: true,
        }
    }

    /// The strings of a combo row's model.
    pub(super) fn labels(row: &adw::ComboRow) -> Vec<String> {
        let Some(model) = row.model().and_downcast::<gtk4::StringList>() else {
            return Vec::new();
        };
        (0..model.n_items())
            .filter_map(|i| model.string(i))
            .map(|s| s.to_string())
            .collect()
    }

    /// The selected string of a combo row.
    pub(super) fn selected_label(row: &adw::ComboRow) -> Option<String> {
        labels(row)
            .get(usize::try_from(row.selected()).ok()?)
            .cloned()
    }

    /// The default profile on `family`.
    pub(super) fn profile(family: &str) -> tililix_core::Profile {
        tililix_core::Profile {
            font_family: family.to_owned(),
            ..tililix_core::Profile::default()
        }
    }

    /// A presented window large enough for the picker (a dialog is never larger than its
    /// parent).
    pub(super) fn window() -> adw::Window {
        let window = adw::Window::new();
        window.set_default_size(900, 860);
        window.present();
        window
    }

    /// Every widget below `root`, depth first.
    pub(super) fn descendants(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
        let mut found = Vec::new();
        let mut pending = vec![root.clone()];
        while let Some(widget) = pending.pop() {
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                pending.push(next.clone());
                found.push(next);
            }
        }
        found
    }

    thread_local! {
        /// The entries `FakeCatalog` lists on this thread.
        static FAKE_ENTRIES: RefCell<Vec<CatalogEntry>> = const { RefCell::new(Vec::new()) };
        /// Pickers subscribed to `FakeCatalog` on this thread.
        static FAKE_CHANGES: Subscribers = const { Subscribers::new() };
    }

    /// A catalogue the test controls, one per test thread: its entries are read at every
    /// listing, `notify` runs the pickers' subscriptions as a catalogue change does.
    pub(super) struct FakeCatalog;

    impl FakeCatalog {
        /// Makes `entries` this thread's catalogue.
        pub(super) fn new(entries: Vec<CatalogEntry>) -> Self {
            FAKE_ENTRIES.set(entries);
            Self
        }

        /// Lists the current entries; the stored family resolves by exact family name.
        pub(super) fn source(&self) -> CatalogSource {
            CatalogSource {
                listing: |family| {
                    let entries = FAKE_ENTRIES.with_borrow(Clone::clone);
                    let current = entries.iter().position(|e| e.family == family);
                    Listing { entries, current }
                },
                subscribe: |changed| subscribers::subscribe(&FAKE_CHANGES, changed),
            }
        }

        /// Changes the entries; the pickers see it on the next `notify`.
        pub(super) fn edit(&self, f: impl FnOnce(&mut Vec<CatalogEntry>)) {
            FAKE_ENTRIES.with_borrow_mut(f);
        }

        /// Subscriptions still held by a picker.
        pub(super) fn live_subscriptions(&self) -> usize {
            subscribers::count(&FAKE_CHANGES)
        }

        /// Runs every live subscription.
        pub(super) fn notify(&self) {
            subscribers::notify(&FAKE_CHANGES);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use gtk4::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;

    use super::testing::{descendants, profile};
    use super::*;
    use crate::presenter::test_support::pump_until;

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh fontpicker_opens_from_the_font_row"]
    fn fontpicker_opens_from_the_font_row_and_select_edits_the_draft() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let mut config = tililix_core::Config::default();
        config.profiles.insert("work".into(), profile("Fira Code"));
        let draft = super::super::DraftState::new(config);
        let name = Rc::new(RefCell::new("work".to_string()));
        let stored = draft.config.borrow().profiles["work"].clone();
        let lister: super::super::font_features::FeatureLister =
            Rc::new(|_: &gtk4::Widget, _: &str| Vec::new());
        let group = super::super::build_font_group(
            &stored,
            &name,
            &draft,
            &std::rc::Rc::default(),
            lister,
            chooser(),
        );
        let window = adw::Window::new();
        window.set_default_size(900, 860);
        window.set_content(Some(&group));
        window.present();
        assert!(pump_until(Duration::from_secs(2), || window.is_mapped()));

        let row = descendants(group.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
            .find(|r| r.title() == "Font")
            .expect("the Font row");
        row.emit_by_name::<()>("activated", &[]);
        assert!(pump_until(Duration::from_secs(2), || window
            .visible_dialog()
            .is_some()));
        let dialog = window.visible_dialog().expect("the picker opened");
        assert_eq!(dialog.title(), "Font");

        let select = descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Select"))
            .expect("the Select button");
        select.emit_clicked();
        assert!(pump_until(Duration::from_secs(2), || window
            .visible_dialog()
            .is_none()));
        let edited = draft.config.borrow().profiles["work"].clone();
        assert_eq!(
            (
                edited.font_family.as_str(),
                edited.font_weight,
                edited.font_bold_weight
            ),
            ("Fira Code", None, None),
            "Select writes the family; default weights stay unwritten"
        );
    }
}
