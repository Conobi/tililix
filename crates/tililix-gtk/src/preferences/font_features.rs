//! The profile editor's "Font Features" rows: one row per character or
//! sequence the font can restyle. Variants of the same character are
//! alternatives in one drop-down; a feature restyling several characters is a
//! switch. Every choice is previewed in the profile's own font.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk4::pango;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::profile::{LIGATURE_TAGS, MAX_FONT_FEATURES};
use tililix_core::FeatureTag;
use tililix_i18n::{gettext, gettext_f};
use tililix_render::types::FeatureInfo;

use super::ProfileEdit;

/// A profile's stored feature values. Only non-default values are written:
/// `true` for an alternative turned on.
type Stored = BTreeMap<FeatureTag, bool>;

/// Lists a family's optional features with the UI's own Pango context (the
/// widget's), on the main thread. Injected so that tests need no real font.
pub(super) type FeatureLister = Rc<dyn Fn(&gtk4::Widget, &str) -> Vec<FeatureInfo>>;

/// The rows shown in the expander, each with every tag it may store.
type ShownRows = RefCell<Vec<(gtk4::Widget, Vec<FeatureTag>)>>;

/// The expander's [`ShownRows`], shared with each row's handler.
pub(super) type ShownFeatures = Rc<ShownRows>;

/// One offered feature, ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Feature {
    pub(super) tag: FeatureTag,
    /// Tags giving the same glyphs: stored, they count as this feature.
    pub(super) aliases: Vec<FeatureTag>,
    /// The font's own name for the feature, or its registered one: font
    /// data, so it is shown as plain text, never as markup.
    pub(super) name: String,
    /// What the preview shows, without and with the feature.
    pub(super) sample: String,
    /// Every character or sequence it changes.
    pub(super) changes: Vec<String>,
}

impl Feature {
    /// The tag and its aliases.
    fn tags(&self) -> impl Iterator<Item = FeatureTag> + '_ {
        std::iter::once(self.tag).chain(self.aliases.iter().copied())
    }
}

/// Where a row sorts in the expander; digits first, next to each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Section {
    Digits,
    Letters,
    Symbols,
    Sequences,
    /// Features changing several characters.
    Sets,
}

impl Section {
    /// The section of a single changed character or sequence.
    fn of(subject: &str) -> Self {
        let mut chars = subject.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_digit() => Self::Digits,
            (Some(c), None) if c.is_alphabetic() => Self::Letters,
            (Some(_), None) => Self::Symbols,
            _ => Self::Sequences,
        }
    }

    /// What the row restyles, in words.
    fn label(self) -> String {
        match self {
            // Translators: [row-subtitle] Preferences › Profile › Font Features. What the feature changes: a digit. Singular, used as a category. Max 20 chars.
            Self::Digits => gettext("Digit"),
            // Translators: [row-subtitle] Preferences › Profile › Font Features. What the feature changes: a letter. Singular, used as a category. Max 20 chars.
            Self::Letters => gettext("Letter"),
            // Translators: [row-subtitle] Preferences › Profile › Font Features. What the feature changes: a symbol or punctuation mark. Singular, used as a category. Max 20 chars.
            Self::Symbols => gettext("Symbol"),
            // Translators: [row-subtitle] Preferences › Profile › Font Features. What the feature changes: a sequence of characters such as “->”. Singular, used as a category. Max 20 chars.
            Self::Sequences => gettext("Sequence"),
            // Translators: [row-subtitle] Preferences › Profile › Font Features. What the feature changes: groups of characters. Max 30 chars.
            Self::Sets => gettext("Several characters"),
        }
    }
}

/// One row of the expander.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Control {
    /// A feature that is the only alternative for its `subject`, or (no
    /// subject) one that changes several characters.
    Switch {
        section: Section,
        subject: Option<String>,
        feature: Feature,
    },
    /// Mutually exclusive alternatives for `subject`, after "Default".
    Choice {
        section: Section,
        subject: String,
        options: Vec<Feature>,
    },
}

impl Control {
    fn section(&self) -> Section {
        match self {
            Self::Switch { section, .. } | Self::Choice { section, .. } => *section,
        }
    }

    /// Every tag the row may store or clear.
    fn tags(&self) -> Vec<FeatureTag> {
        match self {
            Self::Switch { feature, .. } => feature.tags().collect(),
            Self::Choice { options, .. } => options.iter().flat_map(Feature::tags).collect(),
        }
    }

    /// The row title: the character it restyles, or the feature's name.
    pub(super) fn title(&self) -> &str {
        match self {
            Self::Switch {
                subject: Some(subject),
                ..
            }
            | Self::Choice { subject, .. } => subject,
            Self::Switch { feature, .. } => &feature.name,
        }
    }

    /// The row subtitle: what kind of character, and the switch's name or
    /// everything it changes.
    pub(super) fn subtitle(&self) -> String {
        match self {
            Self::Switch {
                section,
                subject: Some(_),
                feature,
            } => gettext_f(
                // Translators: [row-subtitle] Preferences › Profile › Font Features. A switch row: the kind of character, then the feature. {kind}: what the feature changes, e.g. `Letter`. {feature}: the feature's name from the font, e.g. `Character variant 1`.
                "{kind} \u{b7} {feature}",
                &[
                    ("kind", &section.label()),
                    ("feature", &crate::bidi::user_text(&feature.name)),
                ],
            ),
            Self::Switch { feature, .. } => gettext_f(
                // Translators: [row-subtitle] Preferences › Profile › Font Features. A switch row for a feature that changes several characters. {glyphs}: the characters it changes, separated by spaces, e.g. `0 1 2 3`.
                "Changes: {glyphs}",
                &[("glyphs", &feature.changes.join(" "))],
            ),
            Self::Choice { section, .. } => section.label(),
        }
    }
}

/// The rows for a font's `available` features, digits first. Features
/// changing the same single character or sequence become one choice row;
/// `keep` drops a feature before grouping (the UI drops those its own font
/// draws the same with and without). Ligature tags belong to the Ligatures
/// switch and malformed tags are skipped.
pub(super) fn controls(available: &[FeatureInfo], keep: impl Fn(&Feature) -> bool) -> Vec<Control> {
    let parse = |tag: &[u8; 4]| {
        std::str::from_utf8(tag)
            .ok()
            .and_then(FeatureTag::parse)
            .filter(|tag| !LIGATURE_TAGS.contains(tag))
    };
    let features = available.iter().filter_map(|info| {
        Some(Feature {
            tag: parse(&info.tag)?,
            aliases: info.aliases.iter().filter_map(parse).collect(),
            name: info.name.clone(),
            sample: sample(info),
            changes: info.changes.clone(),
        })
    });
    let mut by_subject: Vec<(String, Vec<Feature>)> = Vec::new();
    let mut several: Vec<Feature> = Vec::new();
    for feature in features.filter(|f| keep(f)) {
        match feature.changes.as_slice() {
            [subject] => match by_subject.iter_mut().find(|(s, _)| s == subject) {
                Some((_, group)) => group.push(feature),
                None => by_subject.push((subject.clone(), vec![feature])),
            },
            _ => several.push(feature),
        }
    }
    let mut rows: Vec<Control> = by_subject
        .into_iter()
        .map(|(subject, mut options)| {
            let section = Section::of(&subject);
            if options.len() == 1 {
                Control::Switch {
                    section,
                    subject: Some(subject),
                    feature: options.remove(0),
                }
            } else {
                Control::Choice {
                    section,
                    subject,
                    options,
                }
            }
        })
        .chain(several.into_iter().map(|feature| Control::Switch {
            section: if all_digits(&feature.changes) {
                Section::Digits
            } else {
                Section::Sets
            },
            subject: None,
            feature,
        }))
        .collect();
    rows.sort_by_key(Control::section);
    rows
}

/// Whether every change is a single digit.
fn all_digits(changes: &[String]) -> bool {
    !changes.is_empty()
        && changes
            .iter()
            .all(|c| c.len() == 1 && c.as_bytes()[0].is_ascii_digit())
}

/// The preview text of `info`: its one changed character or sequence, the
/// digits it restyles side by side, else the font listing's preview.
fn sample(info: &FeatureInfo) -> String {
    match info.changes.as_slice() {
        [one] => one.clone(),
        many if all_digits(many) => many.concat(),
        _ => info.preview.clone(),
    }
}

/// Whether `feature` (or one of its aliases) is stored on.
pub(super) fn is_on(stored: &Stored, feature: &Feature) -> bool {
    feature.tags().any(|tag| stored.get(&tag) == Some(&true))
}

/// The choice a row of `options` shows: the first option stored on (1-based),
/// or 0, "Default". Other options stored on stay in the profile until the
/// row is changed.
pub(super) fn selected(options: &[Feature], stored: &Stored) -> u32 {
    options
        .iter()
        .position(|f| is_on(stored, f))
        .and_then(|i| u32::try_from(i + 1).ok())
        .unwrap_or(0)
}

/// Stores choice `choice` of `options` (0 is "Default"): its tag on, every
/// other tag of the row, aliases included, removed.
pub(super) fn select(stored: &mut Stored, options: &[Feature], choice: u32) {
    for tag in options.iter().flat_map(Feature::tags) {
        stored.remove(&tag);
    }
    let chosen = usize::try_from(choice)
        .ok()
        .and_then(|c| c.checked_sub(1))
        .and_then(|i| options.get(i));
    if let Some(feature) = chosen {
        stored.insert(feature.tag, true);
    }
}

/// Records switch `feature` as `on`. Off is the font's default, so it and
/// its aliases are removed and the profile keeps only real choices.
pub(super) fn set_switch(stored: &mut Stored, feature: &Feature, on: bool) {
    if on {
        stored.insert(feature.tag, true);
    } else {
        for tag in feature.tags() {
            stored.remove(&tag);
        }
    }
}

/// Whether a row storing `tags` may change: one holding a stored tag can
/// always go back to the font's default, a new one only while the profile
/// stores fewer than the switches that apply, so the editor never saves more
/// than the loader keeps.
pub(super) fn row_sensitive(stored: &Stored, tags: &[FeatureTag]) -> bool {
    tags.iter().any(|tag| stored.contains_key(tag)) || stored.len() < MAX_FONT_FEATURES
}

/// Greys out the `shown` rows that `stored` has no room for.
fn apply_cap(shown: &[(gtk4::Widget, Vec<FeatureTag>)], stored: &Stored) {
    for (row, tags) in shown {
        row.set_sensitive(row_sensitive(stored, tags));
    }
}

/// Replaces the expander's rows with those for `available` features of
/// `family`, leaving out every feature the UI font shapes the same with and
/// without: its preview would show no difference. With none left, the
/// expander is collapsed and insensitive and says why.
pub(super) fn fill(
    expander: &adw::ExpanderRow,
    shown: &ShownFeatures,
    family: &str,
    available: &[FeatureInfo],
    stored: &Stored,
    edit: &ProfileEdit,
) {
    for (old, _) in shown.take() {
        expander.remove(&old);
    }
    let family = tililix_render::font::features::resolve_family(&expander.pango_context(), family)
        .unwrap_or_else(|| family.to_owned());
    let rows = controls(available, |f| {
        shaped(expander, &family, &f.sample, Some((f.tag, false)))
            != shaped(expander, &family, &f.sample, Some((f.tag, true)))
    });
    expander.set_sensitive(!rows.is_empty());
    if rows.is_empty() {
        expander.set_expanded(false);
        // Translators: [row-subtitle] Preferences › Profile › Font Features. The chosen font offers no feature to switch.
        expander.set_subtitle(&gettext("This font has no optional features."));
    } else {
        // Translators: [row-subtitle] Preferences › Profile › Font Features. Explains the list below.
        expander.set_subtitle(&gettext("Alternative glyph styles this font offers."));
    }
    for control in rows {
        let tags = control.tags();
        let row: gtk4::Widget = match &control {
            Control::Switch { feature, .. } => {
                switch_row(&control, feature, &family, stored, edit, shown).upcast()
            }
            Control::Choice { options, .. } => {
                choice_row(&control, options, &family, stored, edit, shown).upcast()
            }
        };
        row.set_tooltip_text(Some(
            &tags
                .iter()
                .map(FeatureTag::as_str)
                .collect::<Vec<_>>()
                .join(", "),
        ));
        expander.add_row(&row);
        shown.borrow_mut().push((row, tags));
    }
    apply_cap(&shown.borrow(), stored);
}

/// Runs `change` on the profile's stored features, then re-applies the cap
/// to the sibling rows.
fn edit_features(
    edit: &ProfileEdit,
    shown: &std::rc::Weak<ShownRows>,
    change: &dyn Fn(&mut Stored),
) {
    let after = RefCell::new(Stored::new());
    edit(&|p| {
        change(&mut p.font_features);
        after.replace(p.font_features.clone());
    });
    if let Some(shown) = shown.upgrade() {
        apply_cap(&shown.borrow(), &after.borrow());
    }
}

/// A switch with the preview "sample → sample" before it.
fn switch_row(
    control: &Control,
    feature: &Feature,
    family: &str,
    stored: &Stored,
    edit: &ProfileEdit,
    shown: &ShownFeatures,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .use_markup(false)
        .title(control.title())
        .subtitle(control.subtitle())
        .active(is_on(stored, feature))
        .build();
    add_suffix_first(&row, &switch_preview(family, feature.tag, &feature.sample));
    let (edit, feature, shown) = (Rc::clone(edit), feature.clone(), Rc::downgrade(shown));
    row.connect_active_notify(move |row| {
        let on = row.is_active();
        edit_features(&edit, &shown, &|stored| set_switch(stored, &feature, on));
    });
    row
}

/// A drop-down of "Default" and each of `options`, every entry previewed
/// with its own feature.
fn choice_row(
    control: &Control,
    options: &[Feature],
    family: &str,
    stored: &Stored,
    edit: &ProfileEdit,
    shown: &ShownFeatures,
) -> adw::ComboRow {
    // Translators: [option] Preferences › Profile › Font Features › Style combo. Keeps the font's own glyphs. Max 20 chars.
    let default = gettext("Default");
    let names: Vec<&str> = std::iter::once(default.as_str())
        .chain(options.iter().map(|f| f.name.as_str()))
        .collect();
    let model = gtk4::StringList::new(&names);
    let entries: Vec<(glib::Object, Option<FeatureTag>)> = std::iter::once(None)
        .chain(options.iter().map(|f| Some(f.tag)))
        .zip(0..)
        .filter_map(|(tag, n)| model.item(n).map(|item| (item, tag)))
        .collect();
    let row = adw::ComboRow::builder()
        .use_markup(false)
        .title(control.title())
        .subtitle(control.subtitle())
        .model(&model)
        .build();
    let sample = control.title().to_owned();
    row.set_factory(Some(&choice_factory(
        family.to_owned(),
        sample,
        Rc::new(entries),
    )));
    row.set_selected(selected(options, stored));
    let (edit, options, shown) = (Rc::clone(edit), options.to_vec(), Rc::downgrade(shown));
    row.connect_selected_notify(move |row| {
        let choice = row.selected();
        edit_features(&edit, &shown, &|stored| select(stored, &options, choice));
    });
    row
}

/// Draws each entry of a choice row: `sample` in `family` with the entry's
/// feature (none for "Default"), then the entry's name. Entries are found by
/// model item, not position: the row's display of the current choice is
/// bound without one.
fn choice_factory(
    family: String,
    sample: String,
    entries: Rc<Vec<(glib::Object, Option<FeatureTag>)>>,
) -> gtk4::SignalListItemFactory {
    let factory = gtk4::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let entry = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        let preview = gtk4::Label::builder().use_markup(false).build();
        preview.add_css_class("feature-preview");
        let name = gtk4::Label::builder()
            .use_markup(false)
            .halign(gtk4::Align::Start)
            .build();
        name.add_css_class("dim-label");
        entry.append(&preview);
        entry.append(&name);
        item.set_child(Some(&entry));
    });
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let Some(object) = item.item() else {
            return;
        };
        let tag = entries
            .iter()
            .find(|(entry, _)| *entry == object)
            .and_then(|(_, tag)| *tag);
        let name = object
            .downcast_ref::<gtk4::StringObject>()
            .map(|s| s.string().to_string())
            .unwrap_or_default();
        let Some(entry) = item.child() else {
            return;
        };
        if let Some(preview) = entry.first_child().and_downcast::<gtk4::Label>() {
            preview.set_text(&sample);
            preview.set_attributes(Some(&preview_attrs(
                &family,
                tag.map(|t| (t, true, 0..pango::ATTR_INDEX_TO_TEXT_END))
                    .into_iter()
                    .collect::<Vec<_>>()
                    .as_slice(),
            )));
        }
        if let Some(label) = entry.last_child().and_downcast::<gtk4::Label>() {
            label.set_text(&name);
        }
    });
    factory
}

/// Separates the two halves of a switch preview.
pub(super) const PREVIEW_ARROW: &str = " \u{2192} ";

/// Preview size relative to the row text: glyph details such as a dotted or
/// slashed zero must be readable without dwarfing the row.
const PREVIEW_SCALE: f64 = 1.2;

/// `family` at [`PREVIEW_SCALE`] over the whole text, plus each
/// `(tag, on, byte range)` feature.
fn preview_attrs(
    family: &str,
    features: &[(FeatureTag, bool, std::ops::Range<u32>)],
) -> pango::AttrList {
    let attrs = pango::AttrList::new();
    let mut font = pango::AttrString::new_family(family);
    font.set_start_index(0);
    font.set_end_index(pango::ATTR_INDEX_TO_TEXT_END);
    attrs.insert(font);
    let mut scale = pango::AttrFloat::new_scale(PREVIEW_SCALE);
    scale.set_start_index(0);
    scale.set_end_index(pango::ATTR_INDEX_TO_TEXT_END);
    attrs.insert(scale);
    for (tag, on, range) in features {
        let mut attr = pango::AttrFontFeatures::new(&format!("{} {}", tag.as_str(), u8::from(*on)));
        attr.set_start_index(range.start);
        attr.set_end_index(range.end);
        attrs.insert(attr);
    }
    attrs
}

/// `sample` in `family`, without then with feature `tag`, as GTK's font
/// chooser shows it. Plain text with Pango attributes, never markup.
fn switch_preview(family: &str, tag: FeatureTag, sample: &str) -> gtk4::Label {
    let before = u32::try_from(sample.len()).unwrap_or(0);
    let after = u32::try_from(sample.len() + PREVIEW_ARROW.len()).unwrap_or(u32::MAX);
    let label = gtk4::Label::builder()
        .label(format!("{sample}{PREVIEW_ARROW}{sample}"))
        .use_markup(false)
        .attributes(&preview_attrs(
            family,
            &[
                (tag, false, 0..before),
                (tag, true, after..pango::ATTR_INDEX_TO_TEXT_END),
            ],
        ))
        .valign(gtk4::Align::Center)
        .build();
    label.add_css_class("feature-preview");
    label
}

/// Glyph ids of `sample` in `family` as `ui`'s font shapes it, with the
/// optional `(tag, on)` feature.
fn shaped(
    ui: &impl IsA<gtk4::Widget>,
    family: &str,
    sample: &str,
    feature: Option<(FeatureTag, bool)>,
) -> Vec<u32> {
    let layout = ui.create_pango_layout(Some(sample));
    let features: Vec<_> = feature
        .map(|(tag, on)| (tag, on, 0..pango::ATTR_INDEX_TO_TEXT_END))
        .into_iter()
        .collect();
    layout.set_attributes(Some(&preview_attrs(family, &features)));
    layout
        .lines_readonly()
        .iter()
        .flat_map(|line| line.runs())
        .flat_map(|run| {
            run.glyph_string()
                .glyph_info()
                .iter()
                .map(|g| g.glyph())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Adds `widget` as a suffix of `row` placed before the row's own suffixes,
/// so a preview sits left of a SwitchRow's switch.
fn add_suffix_first(row: &adw::SwitchRow, widget: &impl IsA<gtk4::Widget>) {
    row.add_suffix(widget);
    if let Some(parent) = widget.parent() {
        if let Some(first) = parent
            .first_child()
            .filter(|first| first != widget.upcast_ref())
        {
            widget.insert_before(&parent, Some(&first));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(s: &str) -> FeatureTag {
        FeatureTag::parse(s).expect("a valid tag")
    }

    fn info(t: &[u8; 4], name: &str, changes: &[&str]) -> FeatureInfo {
        FeatureInfo {
            tag: *t,
            name: name.into(),
            preview: changes
                .iter()
                .take(4)
                .copied()
                .collect::<Vec<_>>()
                .join(" "),
            changes: changes.iter().map(|c| (*c).to_owned()).collect(),
            aliases: Vec::new(),
        }
    }

    /// Shaped like Fira Code's listing, with a ligature tag and a malformed
    /// one the editor must hide.
    fn fira_like() -> Vec<FeatureInfo> {
        let mut zero = info(b"zero", "Slashed zero", &["0"]);
        zero.aliases.push(*b"ss19");
        vec![
            info(b"calt", "Contextual Alternates", &["->"]),
            info(b"cv01", "Character variant 1", &["a"]),
            info(b"cv03", "Character variant 3", &["i"]),
            info(b"cv04", "Character variant 4", &["i"]),
            info(b"cv05", "Character variant 5", &["i"]),
            info(b"cv06", "Character variant 6", &["i"]),
            info(b"cv11", "Character variant 11", &["0"]),
            info(b"cv19", "Character variant 19", &["<="]),
            info(b"cv20", "Character variant 20", &["<="]),
            info(b"cv30", "Character variant 30", &["|"]),
            info(
                b"onum",
                "Old-style figures",
                &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"],
            ),
            info(b"ss08", "Stylistic set 8", &["==", "!=", "===", "!=="]),
            info(b"s s1", "Broken", &["x"]),
            zero,
        ]
    }

    /// (title, subtitle, tags) of each row.
    fn summary(rows: &[Control]) -> Vec<(String, String, Vec<String>)> {
        rows.iter()
            .map(|r| {
                (
                    r.title().to_owned(),
                    r.subtitle(),
                    r.tags().iter().map(|t| t.as_str().to_owned()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn features_group_into_one_row_per_character() {
        let rows = controls(&fira_like(), |_| true);
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            summary(&rows),
            [
                ("0".into(), "Digit".into(), s(&["cv11", "zero", "ss19"])),
                (
                    "Old-style figures".into(),
                    "Changes: 0 1 2 3 4 5 6 7 8 9".into(),
                    s(&["onum"])
                ),
                (
                    "a".into(),
                    "Letter \u{b7} Character variant 1".into(),
                    s(&["cv01"])
                ),
                (
                    "i".into(),
                    "Letter".into(),
                    s(&["cv03", "cv04", "cv05", "cv06"])
                ),
                (
                    "|".into(),
                    "Symbol \u{b7} Character variant 30".into(),
                    s(&["cv30"])
                ),
                ("<=".into(), "Sequence".into(), s(&["cv19", "cv20"])),
                (
                    "Stylistic set 8".into(),
                    "Changes: == != === !==".into(),
                    s(&["ss08"])
                ),
            ],
            "digits first; calt is the Ligatures switch's; the malformed tag is dropped"
        );
        let Control::Choice { options, .. } = &rows[3] else {
            panic!("i is a choice: {:?}", rows[3]);
        };
        assert_eq!(options.len(), 4, "Default and four variants of i");
        assert!(options.iter().all(|f| f.sample == "i"));
        let Control::Switch { feature, .. } = &rows[1] else {
            panic!("onum is a switch");
        };
        assert_eq!(feature.sample, "0123456789", "the digits side by side");
        let Control::Switch { feature, .. } = &rows[6] else {
            panic!("ss08 is a switch");
        };
        assert_eq!(feature.sample, "== != === !==");
    }

    /// A variant the UI font draws the same is dropped before grouping, so a
    /// lone remaining alternative becomes a switch.
    #[test]
    fn dropped_features_leave_no_empty_choice() {
        let rows = controls(&fira_like(), |f| {
            f.tag != tag("cv20") && f.tag != tag("zero")
        });
        let titles: Vec<(&str, bool)> = rows
            .iter()
            .map(|r| (r.title(), matches!(r, Control::Choice { .. })))
            .collect();
        assert!(titles.contains(&("<=", false)), "{titles:?}");
        assert!(titles.contains(&("0", false)), "{titles:?}");
        assert!(controls(&fira_like(), |_| false).is_empty());
    }

    fn options() -> Vec<Feature> {
        let rows = controls(&fira_like(), |_| true);
        rows.into_iter()
            .find_map(|r| match r {
                Control::Choice {
                    subject, options, ..
                } if subject == "0" => Some(options),
                _ => None,
            })
            .expect("the 0 row")
    }

    #[test]
    fn a_choice_stores_only_its_own_tag() {
        let zero = options();
        let mut stored: Stored = [(tag("cv11"), true), (tag("ss01"), true)].into();
        assert_eq!(selected(&zero, &stored), 1, "cv11");
        select(&mut stored, &zero, 2);
        assert_eq!(stored, [(tag("ss01"), true), (tag("zero"), true)].into());
        select(&mut stored, &zero, 0);
        assert_eq!(
            stored,
            [(tag("ss01"), true)].into(),
            "Default stores nothing"
        );
        assert_eq!(selected(&zero, &stored), 0);
    }

    /// A config with several alternatives of one row on shows the first and
    /// keeps the others until that row changes.
    #[test]
    fn several_stored_alternatives_show_the_first() {
        let zero = options();
        let mut stored: Stored = [(tag("zero"), true), (tag("cv11"), true)].into();
        assert_eq!(selected(&zero, &stored), 1, "cv11 comes first");
        assert_eq!(stored.len(), 2, "reading changes nothing");
        select(&mut stored, &zero, 2);
        assert_eq!(stored, [(tag("zero"), true)].into());
    }

    #[test]
    fn an_alias_counts_as_its_feature() {
        let zero = options();
        let mut stored: Stored = [(tag("ss19"), true)].into();
        assert_eq!(selected(&zero, &stored), 2, "ss19 draws as zero");
        select(&mut stored, &zero, 0);
        assert!(stored.is_empty(), "the alias goes with its row");

        let feature = &zero[1];
        let mut stored: Stored = [(tag("ss19"), true)].into();
        assert!(is_on(&stored, feature));
        set_switch(&mut stored, feature, false);
        assert!(stored.is_empty());
        set_switch(&mut stored, feature, true);
        assert_eq!(stored, [(tag("zero"), true)].into());
        assert!(
            !is_on(&[(tag("zero"), false)].into(), feature),
            "a stored off is not on"
        );
    }

    #[test]
    fn at_the_cap_only_rows_holding_a_stored_tag_stay_sensitive() {
        let mut stored: Stored = (2..=MAX_FONT_FEATURES)
            .map(|n| (tag(&format!("cv{:02}", n + 40)), true))
            .collect();
        let zero = [tag("zero"), tag("cv11")];
        assert!(row_sensitive(&stored, &zero), "one more fits");
        stored.insert(tag("ss01"), true);
        assert!(!row_sensitive(&stored, &zero), "no row past the cap");
        assert!(row_sensitive(&stored, &[tag("ss01")]), "can go back");
    }
}
