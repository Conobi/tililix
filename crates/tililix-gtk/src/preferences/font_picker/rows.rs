//! The picker's rows: "System monospace font", the stored family when no entry has it, then
//! one row per catalogue entry, and the widget each row is drawn with.

use gtk4::prelude::*;
use tililix_i18n::{gettext, gettext_f, gettext_noop, pgettext};
use tililix_render::font::catalog::{
    generic_weights, is_system_monospace, CatalogEntry, WeightItem, SYSTEM_MONOSPACE,
};
use tililix_render::text::display_safe;

/// The first row's title, also how the Font row names `monospace` (a msgid: translate at use).
// Translators: [row-title] Font dialog › Font list, and Preferences › Profile › Font row. The first row: the font the system uses for monospace text. Max 40 chars.
pub(in crate::preferences) const SYSTEM_TITLE: &str = gettext_noop("System monospace font");

/// What a row stands for, stable across catalogue refreshes: the selection follows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RowKey {
    System,
    /// The stored family as the profile spells it.
    NotInstalled(String),
    /// The entry's stored family (unique to it).
    Entry(String),
}

/// One list row.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PickerRow {
    System,
    NotInstalled(String),
    Entry(CatalogEntry),
}

/// A tag shown after an entry's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Badge {
    Nerd,
    OldNerd,
    Variable,
}

impl Badge {
    /// The badge's text, in the session language.
    pub(super) fn label(self) -> String {
        match self {
            // Translators: [label] Font dialog › Font list › Badge after a font's name. Keep “Nerd” as written: short for Nerd Fonts, a project that adds icons to fonts. Max 12 chars.
            Self::Nerd => gettext("Nerd"),
            // Translators: [label] Font dialog › Font list › Badge after a font's name. The font has icons from an old version of Nerd Fonts; keep “Nerd” as written. Max 12 chars.
            Self::OldNerd => gettext("Old Nerd"),
            // Translators: [label] Font dialog › Font list › Badge after a font's name. A variable font: one file that holds every weight. Max 12 chars.
            Self::Variable => pgettext("font-badge", "Variable"),
        }
    }

    /// What the badge means, for its tooltip, in the session language.
    pub(super) fn tooltip(self) -> String {
        match self {
            // Translators: [tooltip] Font dialog › Font list › Nerd badge. Keep “Nerd Font” as written: icons from the Nerd Fonts project. Max 60 chars.
            Self::Nerd => gettext("Draws Nerd Font icons itself"),
            Self::OldNerd => gettext(
                // Translators: [tooltip] Font dialog › Font list › Old Nerd badge. Some of the font's icons replace Chinese, Japanese or Korean characters; keep “Nerd Fonts 2” as written. Max 80 chars.
                "Patched with Nerd Fonts 2: some of its icons sit on CJK characters",
            ),
            // Translators: [tooltip] Font dialog › Font list › Variable badge. One file that holds every weight. Max 40 chars.
            Self::Variable => gettext("Variable font"),
        }
    }
}

impl PickerRow {
    /// The row's identity, as `RowKey`.
    pub(super) fn key(&self) -> RowKey {
        match self {
            Self::System => RowKey::System,
            Self::NotInstalled(family) => RowKey::NotInstalled(family.clone()),
            Self::Entry(entry) => RowKey::Entry(entry.family.clone()),
        }
    }

    /// The family Select stores: `monospace`, the stored string as written, or the entry's
    /// unique stored member.
    pub(super) fn family(&self) -> String {
        match self {
            Self::System => SYSTEM_MONOSPACE.to_owned(),
            Self::NotInstalled(family) => family.clone(),
            Self::Entry(entry) => entry.family.clone(),
        }
    }

    /// The family Select stores with normal weight `weight`: the one that reaches that
    /// weight's face (a folded legacy split's own name), else [`Self::family`].
    pub(super) fn select_family(&self, weight: u16) -> String {
        self.weights()
            .into_iter()
            .find(|item| item.weight == weight)
            .and_then(|item| item.family)
            .unwrap_or_else(|| self.family())
    }

    /// The row's text. Entry names were made display-safe by the catalogue; a not-installed
    /// family is font text from the config and goes through `display_safe` here.
    pub(super) fn title(&self) -> String {
        match self {
            Self::System => gettext(SYSTEM_TITLE),
            Self::NotInstalled(family) => gettext_f(
                // Translators: [row-title] Font dialog › Font list. The profile's font, which is not installed. {family}: the font's name, e.g. `Fira Code`. Max 60 chars.
                "{family} (not installed)",
                &[("family", &display_safe(family))],
            ),
            Self::Entry(entry) => entry.name.clone(),
        }
    }

    /// The family the title is drawn in: the entry's own font when its regular face covers
    /// the name (not icon or emoji fonts), the system monospace for the first row, else the
    /// UI font (None).
    pub(super) fn own_font(&self) -> Option<&str> {
        match self {
            Self::System => Some(SYSTEM_MONOSPACE),
            Self::NotInstalled(_) => None,
            Self::Entry(entry) => entry.draws_own_name.then_some(entry.family.as_str()),
        }
    }

    /// Badges in display order: Nerd (or Old Nerd for a Nerd Fonts 2 patch, instead), then
    /// Variable.
    pub(super) fn badges(&self) -> Vec<Badge> {
        let Self::Entry(entry) = self else {
            return Vec::new();
        };
        [
            (entry.nerd && !entry.nerd_v2, Badge::Nerd),
            (entry.nerd_v2, Badge::OldNerd),
            (entry.variable, Badge::Variable),
        ]
        .into_iter()
        .filter_map(|(on, badge)| on.then_some(badge))
        .collect()
    }

    /// Weights the drop-downs offer, ascending: the entry's faces, or 100–1000 by hundreds
    /// for rows without an entry.
    pub(super) fn weights(&self) -> Vec<WeightItem> {
        match self {
            Self::Entry(entry) => entry.weights.clone(),
            Self::System | Self::NotInstalled(_) => generic_weights(),
        }
    }

    /// (normal, bold) picked when the selection moves to this row from another one.
    pub(super) fn default_weights(&self) -> (u16, u16) {
        match self {
            Self::Entry(entry) => entry.default_weights(),
            Self::System | Self::NotInstalled(_) => (
                tililix_core::DEFAULT_FONT_WEIGHT,
                tililix_core::DEFAULT_BOLD_WEIGHT,
            ),
        }
    }
}

/// The rows in list order and the key of the stored `family`'s row: the system row for
/// `monospace`, its entry (`current`, from the catalogue's reverse lookup), else a
/// not-installed row, placed second.
pub(super) fn build_rows(
    entries: &[CatalogEntry],
    current: Option<usize>,
    family: &str,
) -> (Vec<PickerRow>, RowKey) {
    let mut rows = vec![PickerRow::System];
    let key = if is_system_monospace(family) {
        RowKey::System
    } else if let Some(entry) = current.and_then(|i| entries.get(i)) {
        RowKey::Entry(entry.family.clone())
    } else {
        rows.push(PickerRow::NotInstalled(family.to_owned()));
        RowKey::NotInstalled(family.to_owned())
    };
    rows.extend(entries.iter().cloned().map(PickerRow::Entry));
    (rows, key)
}

/// Runs `f` on the row a list item holds; None for any other object.
pub(super) fn with_row<T>(object: &glib::Object, f: impl FnOnce(&PickerRow) -> T) -> Option<T> {
    let boxed = object.downcast_ref::<glib::BoxedAnyObject>()?;
    let row = boxed.try_borrow::<PickerRow>().ok()?;
    Some(f(&row))
}

/// The row a list item holds, cloned.
pub(super) fn row_of(object: &glib::Object) -> Option<PickerRow> {
    with_row(object, PickerRow::clone)
}

/// The list's factory: each recycled row widget shows the row its item holds.
pub(super) fn factory() -> gtk4::SignalListItemFactory {
    let factory = gtk4::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk4::ListItem>() {
            item.set_child(Some(&row_widget()));
        }
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let (Some(object), Some(child)) = (item.item(), item.child()) else {
            return;
        };
        if let Some(row) = row_of(&object) {
            bind_row(&child, &row);
        }
    });
    factory
}

/// An empty row: the title label, then a box of badges.
fn row_widget() -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let title = gtk4::Label::builder()
        .use_markup(false)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    let badges = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    row.append(&title);
    row.append(&badges);
    row
}

/// Shows `row` in a widget made by `row_widget`, replacing what a recycled widget showed.
fn bind_row(widget: &gtk4::Widget, row: &PickerRow) {
    let Some(title) = widget.first_child().and_downcast::<gtk4::Label>() else {
        return;
    };
    let Some(badges) = widget.last_child().and_downcast::<gtk4::Box>() else {
        return;
    };
    title.set_text(&row.title());
    title.set_attributes(row.own_font().map(family_attrs).as_ref());
    while let Some(child) = badges.first_child() {
        badges.remove(&child);
    }
    for badge in row.badges() {
        let label = gtk4::Label::new(Some(&badge.label()));
        label.add_css_class("caption");
        label.add_css_class("dim-label");
        label.set_tooltip_text(Some(&badge.tooltip()));
        badges.append(&label);
    }
}

/// `family` over the whole text, at the regular weight.
fn family_attrs(family: &str) -> gtk4::pango::AttrList {
    let attrs = gtk4::pango::AttrList::new();
    let mut font = gtk4::pango::AttrString::new_family(family);
    font.set_start_index(0);
    font.set_end_index(gtk4::pango::ATTR_INDEX_TO_TEXT_END);
    attrs.insert(font);
    attrs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::font_picker::testing::test_entry;
    use tililix_render::font::catalog::WeightLabel;

    #[test]
    fn the_system_row_comes_first_then_entries_in_catalogue_order() {
        let entries = vec![test_entry("Cascadia Code"), test_entry("Fira Code")];
        let (rows, key) = build_rows(&entries, Some(1), "Fira Code");
        let titles: Vec<String> = rows.iter().map(PickerRow::title).collect();
        assert_eq!(
            titles,
            ["System monospace font", "Cascadia Code", "Fira Code"]
        );
        assert_eq!(key, RowKey::Entry("Fira Code".into()));
    }

    #[test]
    fn monospace_selects_the_system_row() {
        let entries = vec![test_entry("Fira Code")];
        for family in ["monospace", "Monospace"] {
            let (rows, key) = build_rows(&entries, None, family);
            assert_eq!(key, RowKey::System, "{family}");
            assert_eq!(rows.len(), 2, "no not-installed row for {family}");
        }
    }

    #[test]
    fn an_unknown_family_gets_its_own_row_second() {
        let entries = vec![test_entry("Fira Code")];
        let stored = "Gone\u{202E} Sans";
        let (rows, key) = build_rows(&entries, None, stored);
        assert_eq!(key, RowKey::NotInstalled(stored.into()));
        assert_eq!(rows[1].key(), key);
        assert_eq!(
            rows[1].title(),
            "Gone Sans (not installed)",
            "through display_safe"
        );
        assert_eq!(rows[1].family(), stored, "stored as written");
        assert_eq!(rows[1].own_font(), None);
    }

    #[test]
    fn entry_rows_know_their_family_font_badges_and_weights() {
        let mut entry = test_entry("Caskaydia");
        entry.family = "Caskaydia Nerd Font Mono".into();
        entry.nerd = true;
        entry.nerd_v2 = true;
        entry.variable = true;
        let row = PickerRow::Entry(entry.clone());
        assert_eq!(row.family(), "Caskaydia Nerd Font Mono");
        assert_eq!(row.title(), "Caskaydia");
        assert_eq!(row.own_font(), Some("Caskaydia Nerd Font Mono"));
        assert_eq!(
            row.badges(),
            [Badge::OldNerd, Badge::Variable],
            "an old patch is not also badged Nerd"
        );
        let mut current = entry.clone();
        current.nerd_v2 = false;
        assert_eq!(
            PickerRow::Entry(current).badges(),
            [Badge::Nerd, Badge::Variable]
        );
        assert_eq!(row.weights(), entry.weights);
        assert_eq!(row.default_weights(), entry.default_weights());
        entry.draws_own_name = false;
        assert_eq!(
            PickerRow::Entry(entry).own_font(),
            None,
            "a font that cannot draw its own name shows it in the UI font"
        );
    }

    #[test]
    fn a_folded_weight_is_stored_with_the_family_that_reaches_it() {
        let mut entry = test_entry("Legacy");
        entry.weights.insert(
            0,
            WeightItem {
                weight: 380,
                label: WeightLabel::Text("Book".into()),
                family: Some("Legacy Book".into()),
            },
        );
        let row = PickerRow::Entry(entry);
        assert_eq!(row.select_family(380), "Legacy Book");
        assert_eq!(row.select_family(400), "Legacy");
        assert_eq!(
            row.select_family(550),
            "Legacy",
            "no face: the entry's family"
        );
    }

    #[test]
    fn rows_without_an_entry_offer_every_hundred() {
        for row in [PickerRow::System, PickerRow::NotInstalled("Gone".into())] {
            let weights: Vec<u16> = row.weights().iter().map(|w| w.weight).collect();
            assert_eq!(weights, [100, 200, 300, 400, 500, 600, 700, 800, 900, 1000]);
            assert_eq!(row.default_weights(), (400, 700));
            assert!(row.badges().is_empty());
        }
        assert_eq!(PickerRow::System.family(), "monospace");
        assert_eq!(PickerRow::System.own_font(), Some("monospace"));
    }

    /// The texts of `badges`' labels, in order.
    fn badge_texts(widget: &gtk4::Widget) -> Vec<String> {
        let badges = widget.last_child().expect("the badge box");
        let mut texts = Vec::new();
        let mut child = badges.first_child();
        while let Some(label) = child {
            child = label.next_sibling();
            if let Some(label) = label.downcast_ref::<gtk4::Label>() {
                texts.push(label.text().to_string());
            }
        }
        texts
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_row_widget"]
    fn font_picker_row_widget_shows_title_font_and_badges() {
        crate::test_display::init_test_display();
        let widget: gtk4::Widget = row_widget().upcast();
        let mut entry = test_entry("Caskaydia");
        entry.nerd = true;
        entry.nerd_v2 = true;
        bind_row(&widget, &PickerRow::Entry(entry));
        let title = widget
            .first_child()
            .and_downcast::<gtk4::Label>()
            .expect("the title");
        assert_eq!(title.text(), "Caskaydia");
        assert!(!title.uses_markup(), "font names are plain text");
        assert!(title.attributes().is_some(), "drawn in its own font");
        assert_eq!(badge_texts(&widget), ["Old Nerd"]);

        bind_row(&widget, &PickerRow::NotInstalled("Gone Sans".into()));
        assert_eq!(title.text(), "Gone Sans (not installed)");
        assert!(title.attributes().is_none(), "the UI font");
        assert!(
            badge_texts(&widget).is_empty(),
            "a recycled row drops old badges"
        );
    }
}
