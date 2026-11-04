//! The font picker's list: one entry per typeface, built per face from a Pango font map and
//! the full fontconfig name lists, with the reverse lookup from a stored `font_family` and a
//! background check for monospace fonts fontconfig's spacing misses. GTK-free.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};

use pango::prelude::*;

use tililix_i18n::{pgettext_noop, Msg};

use crate::ffi::{self, FcFace};
use crate::text::display_safe;

/// The profile's default family. The picker shows it as its own row, never as an entry.
pub const SYSTEM_MONOSPACE: &str = "monospace";

/// Whether `family` names the system monospace alias (ASCII case-insensitive).
pub fn is_system_monospace(family: &str) -> bool {
    family.eq_ignore_ascii_case(SYSTEM_MONOSPACE)
}

/// Each weight Tililix names: its CSS weight, its name and its other spellings. The name is
/// shown translated (see [`WeightLabel`]); its English msgid and the other spellings are the
/// style words that split a family by weight, matched against fontconfig family names.
const WEIGHT_NAMES: &[(u16, Msg, &[&str])] = &[
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. The thinnest font weight (100), shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (100, pgettext_noop("font-weight", "Thin"), &[]),
    (
        200,
        // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 200, between Thin and Light, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
        pgettext_noop("font-weight", "ExtraLight"),
        &["UltraLight"],
    ),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 300, lighter than Regular, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (300, pgettext_noop("font-weight", "Light"), &[]),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 350, between Light and Regular, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (350, pgettext_noop("font-weight", "SemiLight"), &[]),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 380, slightly lighter than Regular, for running text, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (380, pgettext_noop("font-weight", "Book"), &[]),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. The normal font weight (400), shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (400, pgettext_noop("font-weight", "Regular"), &["Normal"]),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 450, between Regular and Medium, named after Fira Code's face for high-density screens, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Keep it as written unless your language has a usual term for it. Max 20 chars.
    (450, pgettext_noop("font-weight", "Retina"), &[]),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 500, between Regular and SemiBold, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (500, pgettext_noop("font-weight", "Medium"), &[]),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 600, between Medium and Bold, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (600, pgettext_noop("font-weight", "SemiBold"), &["DemiBold"]),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. The usual bold font weight (700), shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (700, pgettext_noop("font-weight", "Bold"), &[]),
    (
        800,
        // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. Font weight 800, between Bold and Black, shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
        pgettext_noop("font-weight", "ExtraBold"),
        &["UltraBold"],
    ),
    // Translators: [option] Font dialog and First-run setup › Weight lists, and Preferences › Profile › Font row. The heaviest font weight (900), shown when the font gives that weight no name of its own; the same list shows each font's own style names untranslated. Use your language's usual typographic term, as GTK and LibreOffice do. Max 20 chars.
    (900, pgettext_noop("font-weight", "Black"), &["Heavy"]),
];

/// The weights a newly chosen entry aims for.
const NORMAL: u16 = 400;
const BOLD: u16 = 700;
/// Powerline, Seti-UI and Font Awesome: no font outside Nerd Fonts covers all three.
const NERD_PROBES: [char; 3] = ['\u{E0B0}', '\u{E5FA}', '\u{F013}'];
/// The first Material Design icon of Nerd Fonts v3; a v2 patch lacks it.
const MDI_V3: char = '\u{F0001}';
/// Fontconfig `spacing` values Pango calls monospace: dual, mono, charcell.
const MONO_SPACINGS: [i32; 3] = [90, 100, 110];
/// Fontconfig's normal width, the one Pango asks for.
const NORMAL_WIDTH: i32 = 100;
/// Largest distance on fontconfig's weight scale between a split name's weight word and its
/// faces' weight.
const FOLD_TOLERANCE: f64 = 10.0;

/// A weight an entry offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightItem {
    pub weight: u16,
    pub label: WeightLabel,
    /// The family fontconfig reaches this face through, when it is not the entry's stored
    /// family: a folded legacy weight split ("Tlx Legacy Book") is reached only by its own
    /// name. A bold weight then comes from that split's family too, and fontconfig may
    /// synthesise it.
    pub family: Option<String>,
}

/// What a weight item shows. The font's own text stays untranslated, as in GTK's font
/// chooser; only the names Tililix gives weights go through the catalogue, and only when
/// shown: the stored weight is the number either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeightLabel {
    /// Shown as is: a face's style name or a folded split's weight word as the font spells
    /// it (display-safe), or a bare number.
    Text(String),
    /// Tililix's name for a weight the font does not name.
    Named(Msg),
}

impl WeightLabel {
    /// The text a widget shows, as plain text: a [`WeightLabel::Text`] without control or
    /// format characters other than joiners ([`display_safe`], font text is untrusted), a
    /// [`WeightLabel::Named`] in the session language and left whole (a translation keeps
    /// the joiners and marks its script needs).
    pub fn text(&self) -> String {
        match self {
            Self::Text(text) => display_safe(text),
            Self::Named(name) => name.tr(),
        }
    }

    /// The English text, for logs and tests.
    pub fn english(&self) -> &str {
        match self {
            Self::Text(text) => text,
            Self::Named(name) => name.english(),
        }
    }
}

/// 100–1000 by hundreds, for the rows without faces ("System monospace font", "not
/// installed"): labelled by Tililix's name for the weight, else the number.
pub fn generic_weights() -> Vec<WeightItem> {
    (1..=10u16)
        .map(|step| step * 100)
        .map(|weight| WeightItem {
            weight,
            label: word_label(weight),
            family: None,
        })
        .collect()
}

/// The name [`WEIGHT_NAMES`] gives `weight`, else the number.
fn word_label(weight: u16) -> WeightLabel {
    WEIGHT_NAMES
        .iter()
        .find(|&&(w, _, _)| w == weight)
        .map_or_else(
            || WeightLabel::Text(weight.to_string()),
            |&(_, name, _)| WeightLabel::Named(name),
        )
}

/// One typeface of the list. Every property describes the faces of the stored member
/// (`family`), whatever the other members are.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogEntry {
    /// The base name, display-safe ("CaskaydiaCove" for every CaskaydiaCove variant).
    pub name: String,
    /// What Select stores: the Nerd Font Mono member, else the plain Nerd member, else the
    /// typeface's own family; replaced by a name only this entry carries when another
    /// entry's faces carry it too.
    pub family: String,
    /// Member family names (not the folded weight-split ones), for search and lookup.
    pub members: Vec<String>,
    /// Lightest first: the stored member's upright faces with a fixed weight (else the generic
    /// weights), then the faces of the legacy weight splits folded into it at weights the
    /// member lacks, each with the family that reaches it.
    pub weights: Vec<WeightItem>,
    /// Quick check (fontconfig spacing and printable ASCII) until full-check results apply;
    /// never true for a Propo-only entry.
    pub monospace: bool,
    /// The regular face covers U+E0B0, U+E5FA and U+F013.
    pub nerd: bool,
    /// Nerd icons without U+F0001: a v2 patch.
    pub nerd_v2: bool,
    pub variable: bool,
    /// The regular face covers every character of `name`.
    pub draws_own_name: bool,
}

impl CatalogEntry {
    /// Case-insensitive substring of the name or a member family; an empty query matches.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        std::iter::once(&self.name)
            .chain(&self.members)
            .any(|text| text.to_lowercase().contains(&query))
    }

    /// The label of the entry's weight item at exactly `weight`.
    pub fn weight_label(&self, weight: u16) -> Option<&WeightLabel> {
        self.weights
            .iter()
            .find(|item| item.weight == weight)
            .map(|item| &item.label)
    }

    /// (normal, bold) for a newly chosen entry: the weight nearest 400, then among heavier
    /// ones the weight nearest 700, the lighter on a tie; 400 and 700 when there is none (a
    /// 700 is then synthesised).
    pub fn default_weights(&self) -> (u16, u16) {
        let weights = || self.weights.iter().map(|item| item.weight);
        let normal = nearest(weights(), NORMAL).unwrap_or(NORMAL);
        let bold = nearest(weights().filter(|&w| w > normal), BOLD).unwrap_or(BOLD);
        (normal, bold)
    }
}

/// The weight nearest `target`, the lighter on a tie.
fn nearest(weights: impl Iterator<Item = u16>, target: u16) -> Option<u16> {
    weights.min_by_key(|&w| (w.abs_diff(target), w))
}

/// Full monospace check results by stored family.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonospaceResults(pub HashMap<String, bool>);

/// The entries in list order and the lower-cased names reverse lookup compares.
#[derive(Clone)]
pub struct FontCatalog {
    entries: Vec<CatalogEntry>,
    keys: Vec<LookupKeys>,
}

/// Lower-cased names of one entry, one list per lookup step.
#[derive(Clone)]
struct LookupKeys {
    /// Step 1: member family names.
    members: Vec<String>,
    /// Step 2: every fontconfig family name of the members' faces.
    aliases: Vec<String>,
    /// Step 3: weight-split family names folded into the entry.
    folded: Vec<String>,
    /// Whether the full monospace check applies: not Propo-only, covers printable ASCII.
    candidate: bool,
}

impl FontCatalog {
    /// `map`'s families and its fontconfig config (the map's own, else the current one).
    /// Call on `map`'s thread. Faces come from fontconfig's pattern list, so Pango's
    /// synthesised faces, and families that only have those, never appear; patterns of
    /// formats Pango does not list (Type 1, bitmap) are dropped as Pango drops them.
    pub fn build(map: &pango::FontMap) -> Self {
        let families: HashSet<String> = map
            .list_families()
            .iter()
            .map(|family| family.name().to_string())
            .collect();
        let probes: Vec<char> = (' '..='~').chain(NERD_PROBES).chain([MDI_V3]).collect();
        let faces = ffi::fc_list_faces(map, &probes)
            .into_iter()
            .filter(|face| matches!(face.format.as_str(), "TrueType" | "CFF"))
            .filter(|face| {
                face.names
                    .first()
                    .is_some_and(|name| families.contains(name))
            })
            .collect();
        Self::from_faces(faces, &mut |family, weight| {
            ffi::fc_loaded_file(map, family, weight)
        })
    }

    /// Entries from plain face data: name the faces, fold weight splits, merge Nerd variants,
    /// dedupe each stored member's faces.
    fn from_faces(faces: Vec<FcFace>, loaded: &mut Loaded<'_>) -> Self {
        let faces: Vec<FcFace> = faces.into_iter().filter(|f| !f.names.is_empty()).collect();
        let members = members(&faces);
        let folds = weight_folds(&faces, &members);
        let groups = group(&members, &folds);
        let mut owners: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, group) in groups.iter().enumerate() {
            for &m in group.members.iter().chain(&group.folded) {
                for &f in &members[m].faces {
                    for name in &faces[f].names {
                        let list = owners.entry(name.to_lowercase()).or_default();
                        if !list.contains(&index) {
                            list.push(index);
                        }
                    }
                }
            }
        }
        let mut built: Vec<(CatalogEntry, LookupKeys)> = groups
            .iter()
            .enumerate()
            .filter_map(|(index, group)| {
                entry(
                    &faces,
                    &members,
                    &folds,
                    group,
                    |name| {
                        owners
                            .get(&name.to_lowercase())
                            .is_some_and(|list| list.iter().all(|&g| g == index))
                    },
                    loaded,
                )
            })
            .collect();
        built.sort_by_cached_key(|(entry, _)| {
            (glib::CollationKey::from(&entry.name), entry.family.clone())
        });
        let (entries, keys) = built.into_iter().unzip();
        Self { entries, keys }
    }

    /// Sorted by the locale's collation of `name`, then by `family`.
    pub fn entries(&self) -> &[CatalogEntry] {
        &self.entries
    }

    /// The entry a stored `font_family` belongs to, case-insensitively, the first in list
    /// order at the first step that matches: a member family name; any fontconfig family name
    /// of a member's faces; a folded weight-split name; then those three again with the family
    /// Pango's description parser leaves once it strips trailing style words. None: not
    /// installed.
    pub fn lookup(&self, family: &str) -> Option<usize> {
        self.lookup_names(family).or_else(|| {
            let parsed = pango::FontDescription::from_string(family)
                .family()?
                .to_string();
            (parsed != family)
                .then(|| self.lookup_names(&parsed))
                .flatten()
        })
    }

    /// Steps 1–3 of [`Self::lookup`].
    fn lookup_names(&self, family: &str) -> Option<usize> {
        let key = family.to_lowercase();
        let step = |names: fn(&LookupKeys) -> &[String]| {
            self.keys.iter().position(|keys| names(keys).contains(&key))
        };
        step(|keys| &keys.members)
            .or_else(|| step(|keys| &keys.aliases))
            .or_else(|| step(|keys| &keys.folded))
    }

    /// Stored families the full check applies to, in list order.
    pub fn monospace_candidates(&self) -> Vec<String> {
        self.entries
            .iter()
            .zip(&self.keys)
            .filter(|(_, keys)| keys.candidate)
            .map(|(entry, _)| entry.family.clone())
            .collect()
    }

    /// Full-check results replace the quick check of candidate entries; other entries and
    /// families without a result keep theirs.
    pub fn apply_monospace(&mut self, results: &MonospaceResults) {
        for (entry, keys) in self.entries.iter_mut().zip(&self.keys) {
            if let Some(&monospace) = results.0.get(&entry.family).filter(|_| keys.candidate) {
                entry.monospace = monospace;
            }
        }
    }
}

/// The faces of one member family name (step 2).
struct Member {
    name: String,
    faces: Vec<usize>,
}

/// Step 2: each face belongs to its first Nerd-suffixed family name, else to its first
/// name (Pango's family), so a v2 Nerd patch whose first name is plain gets its own member.
/// Members come in face order; names compare case-insensitively.
fn members(faces: &[FcFace]) -> Vec<Member> {
    let mut members: Vec<Member> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (f, face) in faces.iter().enumerate() {
        let name = face
            .names
            .iter()
            .find(|name| nerd_split(name).is_some())
            .unwrap_or(&face.names[0]);
        let m = *index.entry(name.to_lowercase()).or_insert_with(|| {
            members.push(Member {
                name: name.clone(),
                faces: Vec::new(),
            });
            members.len() - 1
        });
        members[m].faces.push(f);
    }
    members
}

/// Nerd Fonts variant named by a family's suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variant {
    Mono,
    Plain,
    Propo,
}

/// Suffixes with their leading space; none is a suffix of another.
const NERD_SUFFIXES: [(&str, Variant); 6] = [
    (" Nerd Font Mono", Variant::Mono),
    (" Nerd Font Propo", Variant::Propo),
    (" Nerd Font", Variant::Plain),
    (" NFM", Variant::Mono),
    (" NFP", Variant::Propo),
    (" NF", Variant::Plain),
];

/// The base name and variant of a Nerd-suffixed family name; None for any other name.
fn nerd_split(name: &str) -> Option<(&str, Variant)> {
    NERD_SUFFIXES.iter().find_map(|&(suffix, variant)| {
        name.strip_suffix(suffix)
            .filter(|base| !base.is_empty())
            .map(|base| (base, variant))
    })
}

/// Which member Select stores: Mono, plain Nerd, the typeface's own family, then Propo.
fn store_rank(name: &str) -> u8 {
    match nerd_split(name).map(|(_, variant)| variant) {
        Some(Variant::Mono) => 0,
        Some(Variant::Plain) => 1,
        None => 2,
        Some(Variant::Propo) => 3,
    }
}

/// The CSS weight of a weight word in any spelling of [`WEIGHT_NAMES`], case-insensitive.
/// Parses English only: the words come from fontconfig family names.
fn weight_word(word: &str) -> Option<u16> {
    WEIGHT_NAMES
        .iter()
        .find(|(_, name, others)| {
            std::iter::once(&name.english())
                .chain(*others)
                .any(|spelling| spelling.eq_ignore_ascii_case(word))
        })
        .map(|&(weight, _, _)| weight)
}

/// Step 3: the member each legacy weight-split member folds into. `<base> <word>` folds when
/// another member's faces carry `<base>` as a family name, `<word>` is a weight word and every
/// face of the split member is within [`FOLD_TOLERANCE`] of the word's weight on fontconfig's
/// scale. The target is the member named `<base>` when there is one, else the first carrier
/// that is not itself a `<base>` split; when only splits carry `<base>`, the split nearest 400
/// holds the others.
fn weight_folds(faces: &[FcFace], members: &[Member]) -> Vec<Option<usize>> {
    let mut carriers: HashMap<String, Vec<usize>> = HashMap::new();
    for (m, member) in members.iter().enumerate() {
        for &f in &member.faces {
            for name in &faces[f].names {
                let list = carriers.entry(name.to_lowercase()).or_default();
                if !list.contains(&m) {
                    list.push(m);
                }
            }
        }
    }
    members
        .iter()
        .enumerate()
        .map(|(m, member)| {
            let (base, word) = member.name.rsplit_once(' ')?;
            let word_weight = ffi::fc_weight_from_css(weight_word(word)?);
            let base = base.to_lowercase();
            let others: Vec<usize> = carriers
                .get(&base)?
                .iter()
                .copied()
                .filter(|&other| other != m)
                .collect();
            let split_of_base = |other: usize| {
                members[other]
                    .name
                    .rsplit_once(' ')
                    .is_some_and(|(b, w)| b.eq_ignore_ascii_case(&base) && weight_word(w).is_some())
            };
            let bases: Vec<usize> = others
                .iter()
                .copied()
                .filter(|&o| !split_of_base(o))
                .collect();
            let target = if bases.is_empty() {
                // Only splits carry `<base>`: all fold into the one nearest 400, so no two
                // fold into each other.
                let held = |o: usize| {
                    let word = members[o].name.rsplit_once(' ').map_or("", |(_, w)| w);
                    let weight = weight_word(word).unwrap_or(NORMAL);
                    (weight.abs_diff(NORMAL), weight, o)
                };
                let holder = others.iter().copied().chain([m]).min_by_key(|&o| held(o))?;
                (holder != m).then_some(holder)?
            } else {
                bases
                    .iter()
                    .copied()
                    .find(|&other| members[other].name.to_lowercase() == base)
                    .unwrap_or(bases[0])
            };
            member
                .faces
                .iter()
                .all(|&f| {
                    faces[f]
                        .weight
                        .is_some_and(|w| (w - word_weight).abs() <= FOLD_TOLERANCE)
                })
                .then_some(target)
        })
        .collect()
}

/// The member a chain of folds ends at; a cycle leaves `member` unfolded.
fn fold_root(folds: &[Option<usize>], member: usize) -> usize {
    let mut at = member;
    for _ in 0..=folds.len() {
        match folds[at] {
            Some(next) => at = next,
            None => return at,
        }
    }
    member
}

/// Which (file, index) fontconfig loads for a family at an upright fontconfig weight.
type Loaded<'a> = dyn FnMut(&str, f64) -> Option<(String, i32)> + 'a;

/// The members of one entry.
#[derive(Default)]
struct Group {
    members: Vec<usize>,
    folded: Vec<usize>,
}

/// Step 4: members join the entry of their base name once folds and Nerd suffixes are
/// resolved; entries never share a member.
fn group(members: &[Member], folds: &[Option<usize>]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for m in 0..members.len() {
        let root = fold_root(folds, m);
        let name = members[root].name.as_str();
        let key = nerd_split(name)
            .map_or(name, |(base, _)| base)
            .to_lowercase();
        let g = *index.entry(key).or_insert_with(|| {
            groups.push(Group::default());
            groups.len() - 1
        });
        if root == m {
            groups[g].members.push(m);
        } else {
            groups[g].folded.push(m);
        }
    }
    groups
}

/// The entry of `group`, or None when its name is empty once display-safe. `unique` says
/// whether no other entry's faces carry a family name.
fn entry(
    faces: &[FcFace],
    members: &[Member],
    folds: &[Option<usize>],
    group: &Group,
    unique: impl Fn(&str) -> bool,
    loaded: &mut Loaded<'_>,
) -> Option<(CatalogEntry, LookupKeys)> {
    let lower = |m: &usize| members[*m].name.to_lowercase();
    let mut own: Vec<usize> = group.members.clone();
    own.sort_by_key(lower);
    let stored = *own
        .iter()
        .min_by_key(|&&m| (store_rank(&members[m].name), members[m].name.to_lowercase()))?;
    let member = &members[stored];
    let base = nerd_split(&member.name).map_or(member.name.as_str(), |(base, _)| base);
    let name = display_safe(base);
    if name.is_empty() {
        return None;
    }
    let family = unique_family(faces, member, &unique);
    let kept = kept_faces(faces, &member.faces, &family, loaded);
    let upright = member.faces.iter().copied().find(|&f| !faces[f].italic);
    let regular = &faces[nearest_face(faces, &kept)
        .or(upright)
        .unwrap_or(member.faces[0])];
    let covers = |c: char| regular.covered.binary_search(&c).is_ok();
    let ascii = (' '..='~').all(covers);
    let candidate = ascii && store_rank(&member.name) != 3;
    let nerd = NERD_PROBES.iter().all(|&c| covers(c));
    let mut weights = if kept.is_empty() {
        generic_weights()
    } else {
        kept.iter()
            .filter_map(|&f| {
                let weight = faces[f].css_weight?;
                let label = display_safe(&faces[f].style);
                Some(WeightItem {
                    weight,
                    label: if label.is_empty() {
                        word_label(weight)
                    } else {
                        WeightLabel::Text(label)
                    },
                    family: None,
                })
            })
            .collect()
    };
    for &split in &group.folded {
        if fold_root(folds, split) != stored {
            continue;
        }
        let member = &members[split];
        let word = display_safe(member.name.rsplit_once(' ').map_or("", |(_, word)| word));
        for f in kept_faces(faces, &member.faces, &member.name, loaded) {
            let Some(weight) = faces[f].css_weight else {
                continue;
            };
            if weights.iter().any(|item| item.weight == weight) {
                continue;
            }
            weights.push(WeightItem {
                weight,
                label: if word.is_empty() {
                    word_label(weight)
                } else {
                    WeightLabel::Text(word.clone())
                },
                family: Some(member.name.clone()),
            });
        }
    }
    weights.sort_by_key(|item| item.weight);
    let entry = CatalogEntry {
        draws_own_name: name.chars().all(covers),
        name,
        monospace: candidate
            && regular
                .spacing
                .is_some_and(|spacing| MONO_SPACINGS.contains(&spacing)),
        nerd,
        nerd_v2: nerd && !covers(MDI_V3),
        variable: member
            .faces
            .iter()
            .any(|&f| faces[f].variable || faces[f].named_instance),
        weights,
        members: own.iter().map(|&m| members[m].name.clone()).collect(),
        family,
    };
    let names_of = |list: &[usize]| -> Vec<String> {
        let mut names: Vec<String> = list
            .iter()
            .flat_map(|&m| &members[m].faces)
            .flat_map(|&f| &faces[f].names)
            .map(|name| name.to_lowercase())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    };
    let keys = LookupKeys {
        members: own.iter().map(lower).collect(),
        aliases: names_of(&own),
        folded: group.folded.iter().map(lower).collect(),
        candidate,
    };
    Some((entry, keys))
}

/// The member's name unless another entry carries it too; then the first family name of
/// the member's faces only this entry carries, else the member's name anyway.
fn unique_family(faces: &[FcFace], member: &Member, unique: &impl Fn(&str) -> bool) -> String {
    if unique(&member.name) {
        return member.name.clone();
    }
    member
        .faces
        .iter()
        .flat_map(|&f| &faces[f].names)
        .find(|name| unique(name))
        .unwrap_or(&member.name)
        .clone()
}

/// Step 5: the member's upright faces with a fixed weight, one per CSS weight, lightest
/// first. Of equal faces the one fontconfig loads is kept: Pango asks for normal width, so a
/// normal-width face wins outright; faces of one file with equal style names need no answer;
/// otherwise `loaded` decides for `family` at that weight (installs of one face in different
/// files differ in what they cover), else the first in fontconfig's order.
fn kept_faces(
    faces: &[FcFace],
    member_faces: &[usize],
    family: &str,
    loaded: &mut Loaded<'_>,
) -> Vec<usize> {
    let mut by_weight: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
    for &f in member_faces {
        if let (false, Some(weight)) = (faces[f].italic, faces[f].css_weight) {
            by_weight.entry(weight).or_default().push(f);
        }
    }
    by_weight
        .into_values()
        .map(|same| {
            let normal: Vec<usize> = same
                .iter()
                .copied()
                .filter(|&f| faces[f].width == Some(NORMAL_WIDTH))
                .collect();
            let same = if normal.is_empty() { same } else { normal };
            let first = &faces[same[0]];
            if same
                .iter()
                .all(|&f| faces[f].file == first.file && faces[f].style == first.style)
            {
                return same[0];
            }
            faces[same[0]]
                .weight
                .and_then(|weight| loaded(family, weight))
                .and_then(|(file, index)| {
                    same.iter()
                        .copied()
                        .find(|&f| faces[f].file == file && faces[f].index == index)
                })
                .unwrap_or(same[0])
        })
        .collect()
}

/// The kept face nearest 400, the lighter on a tie.
fn nearest_face(faces: &[FcFace], kept: &[usize]) -> Option<usize> {
    kept.iter()
        .copied()
        .filter_map(|f| faces[f].css_weight.map(|weight| (f, weight)))
        .min_by_key(|&(_, weight)| (weight.abs_diff(NORMAL), weight))
        .map(|(f, _)| f)
}

/// Full monospace check on a new thread with its own pangocairo map; `done` runs on that
/// thread with the results. A family passes when U+0020–007E all map to real glyphs of one
/// advance (fontconfig's 1/33 tolerance). Each family should be installed, as catalogue
/// families are: an uninstalled one is measured on its fallback font.
pub fn spawn_monospace_check(
    families: Vec<String>,
    done: impl FnOnce(MonospaceResults) + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    spawn_check(families, ascii_single_advance, done)
}

/// [`spawn_monospace_check`] with the measurement passed in. A family whose measurement
/// panics gets no result (its quick check stands); `done` runs in every case.
fn spawn_check(
    families: Vec<String>,
    measure: fn(&pango::Context, &str) -> bool,
    done: impl FnOnce(MonospaceResults) + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tlx-mono-check".into())
        .spawn(move || {
            // A panic must not skip `done`: the caller may hand it values that may only be
            // dropped on its own thread.
            let results = catch_unwind(AssertUnwindSafe(|| {
                let ctx = pangocairo::FontMap::new().create_context();
                families
                    .into_iter()
                    .filter_map(|family| {
                        let monospace = catch_unwind(AssertUnwindSafe(|| measure(&ctx, &family)));
                        monospace.ok().map(|monospace| (family, monospace))
                    })
                    .collect()
            }))
            .unwrap_or_default();
            done(MonospaceResults(results));
        })
}

/// Whether `family`'s regular face draws printable ASCII with real glyphs of one advance.
fn ascii_single_advance(ctx: &pango::Context, family: &str) -> bool {
    let mut desc = pango::FontDescription::new();
    desc.set_family(family);
    desc.set_absolute_size(16.0 * f64::from(pango::SCALE));
    ctx.load_font(&desc)
        .and_then(|font| ffi::ascii_advances(&font))
        .is_some_and(|advances| single_advance(&advances))
}

/// Every advance positive and within fontconfig's spacing tolerance (1/33) of the widest.
fn single_advance(advances: &[i32]) -> bool {
    let Some(widest) = advances.iter().copied().max().map(i64::from) else {
        return false;
    };
    advances
        .iter()
        .map(|&advance| i64::from(advance))
        .all(|advance| advance > 0 && (widest - advance) * 33 <= widest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An upright TrueType face of `names` at CSS `weight`: monospace, covering printable
    /// ASCII and its own names.
    fn face(names: &[&str], weight: u16) -> FcFace {
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let mut covered: Vec<char> = (' '..='~')
            .chain(names.iter().flat_map(|name| name.chars()))
            .collect();
        covered.sort_unstable();
        covered.dedup();
        FcFace {
            file: format!("/fonts/{}-{weight}.ttf", names[0]),
            names,
            style: "Regular".into(),
            weight: Some(ffi::fc_weight_from_css(weight)),
            css_weight: Some(weight),
            italic: false,
            width: Some(100),
            spacing: Some(100),
            variable: false,
            named_instance: false,
            format: "TrueType".into(),
            index: 0,
            covered,
        }
    }

    /// `face` that also covers `extra`.
    fn covering(mut face: FcFace, extra: &[char]) -> FcFace {
        face.covered.extend_from_slice(extra);
        face.covered.sort_unstable();
        face.covered.dedup();
        face
    }

    /// `face` with Nerd Fonts v3 icons.
    fn nerd(face: FcFace) -> FcFace {
        covering(face, &['\u{E0B0}', '\u{E5FA}', '\u{F013}', '\u{F0001}'])
    }

    fn catalog(faces: Vec<FcFace>) -> FontCatalog {
        FontCatalog::from_faces(faces, &mut |_, _| None)
    }

    fn named<'a>(catalog: &'a FontCatalog, name: &str) -> &'a CatalogEntry {
        catalog
            .entries()
            .iter()
            .find(|entry| entry.name == name)
            .unwrap_or_else(|| panic!("no entry {name:?} in {:?}", names(catalog)))
    }

    fn names(catalog: &FontCatalog) -> Vec<&str> {
        catalog
            .entries()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect()
    }

    fn weights(entry: &CatalogEntry) -> Vec<(u16, &str)> {
        entry
            .weights
            .iter()
            .map(|item| (item.weight, item.label.english()))
            .collect()
    }

    #[test]
    fn nerd_suffixes_need_their_leading_space() {
        assert_eq!(
            nerd_split("Hack Nerd Font Mono"),
            Some(("Hack", Variant::Mono))
        );
        assert_eq!(nerd_split("Hack NFP"), Some(("Hack", Variant::Propo)));
        assert_eq!(nerd_split("Hack NF"), Some(("Hack", Variant::Plain)));
        assert_eq!(nerd_split("HackNF"), None);
        assert_eq!(nerd_split(" NF"), None, "an empty base is no Nerd name");
        assert_eq!(nerd_split("Hack NF SemiLight"), None);
        assert_eq!(weight_word("semilight"), Some(350));
        assert_eq!(weight_word("Condensed"), None);
        let ranks: [u8; 4] = ["X NFM", "X Nerd Font", "X", "X NFP"].map(store_rank);
        assert_eq!(ranks, [0, 1, 2, 3]);
        assert!(nerd(face(&["X"], 400)).covered.contains(&'\u{F0001}'));
    }

    #[test]
    fn fontconfig_s_weight_scale_puts_book_at_75() {
        assert_eq!(ffi::fc_weight_from_css(380), 75.0);
        assert_eq!(ffi::fc_weight_from_css(400), 80.0);
    }

    #[test]
    fn default_weights_pick_the_nearest_and_the_lighter_on_a_tie() {
        let entry = |list: &[u16]| CatalogEntry {
            name: "E".into(),
            family: "E".into(),
            members: vec!["E".into()],
            weights: list
                .iter()
                .map(|&weight| WeightItem {
                    weight,
                    label: WeightLabel::Text(weight.to_string()),
                    family: None,
                })
                .collect(),
            monospace: true,
            nerd: false,
            nerd_v2: false,
            variable: false,
            draws_own_name: true,
        };
        assert_eq!(entry(&[300, 500]).default_weights(), (300, 500));
        assert_eq!(entry(&[350, 380, 600]).default_weights(), (380, 600));
        assert_eq!(entry(&[400, 600, 800]).default_weights(), (400, 600));
        assert_eq!(
            entry(&[400]).default_weights(),
            (400, 700),
            "no heavier face"
        );
        assert_eq!(entry(&[]).default_weights(), (400, 700));
        assert_eq!(
            entry(&[350, 600]).weight_label(600),
            Some(&WeightLabel::Text("600".into()))
        );
        assert_eq!(entry(&[350]).weight_label(400), None);
    }

    #[test]
    fn generic_weights_are_hundreds_labelled_by_their_first_word() {
        let labels: Vec<(u16, String)> = generic_weights()
            .into_iter()
            .map(|item| (item.weight, item.label.english().to_owned()))
            .collect();
        assert_eq!(
            labels,
            [
                (100, "Thin"),
                (200, "ExtraLight"),
                (300, "Light"),
                (400, "Regular"),
                (500, "Medium"),
                (600, "SemiBold"),
                (700, "Bold"),
                (800, "ExtraBold"),
                (900, "Black"),
                (1000, "1000"),
            ]
            .map(|(weight, label)| (weight, label.to_owned()))
        );
    }

    #[test]
    fn only_tililix_s_weight_names_are_translated_and_only_when_shown() {
        let bold = generic_weights()
            .into_iter()
            .find(|item| item.weight == 700)
            .expect("a generic 700");
        let name = Msg {
            ctxt: "font-weight",
            id: "Bold",
        };
        assert_eq!(
            bold.label,
            WeightLabel::Named(name),
            "looked up under font-weight when shown"
        );
        assert_eq!(bold.label.text(), name.tr(), "shown through the catalogue");
        assert_eq!(bold.weight, 700, "the stored weight is the number");
        assert_eq!(bold.label.english(), "Bold");
        assert_eq!(weight_word("bold"), Some(700), "parsing reads English");
        assert_eq!(weight_word("Heavy"), Some(900), "and every other spelling");

        let mut unnamed = face(&["U"], 380);
        unnamed.style.clear();
        let mut condensed = face(&["C"], 400);
        condensed.style = "SemiCondensed".into();
        let catalog = catalog(vec![
            unnamed,
            condensed,
            face(&["S"], 400),
            face(&["S Book"], 380),
        ]);
        let labels = |name: &str| -> Vec<WeightLabel> {
            named(&catalog, name)
                .weights
                .iter()
                .map(|item| item.label.clone())
                .collect()
        };
        assert_eq!(
            labels("U"),
            [WeightLabel::Named(Msg {
                ctxt: "font-weight",
                id: "Book",
            })],
            "a face without a style name gets Tililix's name"
        );
        assert_eq!(
            labels("C"),
            [WeightLabel::Text("SemiCondensed".into())],
            "a font's own style name stays as written"
        );
        assert_eq!(
            labels("S"),
            [
                WeightLabel::Text("Book".into()),
                WeightLabel::Text("Regular".into())
            ],
            "a folded split's word is the font's own"
        );
    }

    #[test]
    fn the_system_monospace_alias_is_recognised_in_any_ascii_case() {
        assert!(is_system_monospace("Monospace") && is_system_monospace(SYSTEM_MONOSPACE));
        assert!(!is_system_monospace("monospace "));
    }

    #[test]
    fn nerd_variants_join_their_base_and_store_the_mono_member() {
        let catalog = catalog(vec![
            nerd(face(&["Hack Nerd Font", "Hack NF"], 400)),
            nerd(face(&["Hack Nerd Font Propo", "Hack NFP"], 400)),
            nerd(face(&["Hack Nerd Font Mono", "Hack NFM"], 400)),
            face(&["Hack"], 400),
        ]);
        assert_eq!(names(&catalog), ["Hack"]);
        let hack = named(&catalog, "Hack");
        assert_eq!(hack.family, "Hack Nerd Font Mono");
        assert_eq!(
            hack.members,
            [
                "Hack",
                "Hack Nerd Font",
                "Hack Nerd Font Mono",
                "Hack Nerd Font Propo"
            ]
        );
        assert!(hack.nerd && !hack.nerd_v2 && hack.monospace);
    }

    #[test]
    fn without_mono_the_plain_nerd_member_is_stored() {
        let catalog = catalog(vec![
            face(&["Hack"], 400),
            nerd(face(&["Hack Nerd Font"], 400)),
            nerd(face(&["Hack Nerd Font Propo"], 400)),
        ]);
        assert_eq!(named(&catalog, "Hack").family, "Hack Nerd Font");
    }

    /// The v2 Iosevka patch: its first fontconfig name is plain "Iosevka" (WWS name), so
    /// Pango puts it in the real Iosevka's family; step 2 names it by its Nerd name.
    #[test]
    fn a_face_is_named_by_its_nerd_name_even_when_its_first_name_is_plain() {
        let mut patch = covering(
            face(&["Iosevka", "Iosevka Nerd Font"], 400),
            &['\u{E0B0}', '\u{E5FA}', '\u{F013}'],
        );
        patch.spacing = None;
        let catalog = catalog(vec![face(&["Iosevka"], 400), patch]);
        assert_eq!(names(&catalog), ["Iosevka"]);
        let iosevka = named(&catalog, "Iosevka");
        assert_eq!(iosevka.family, "Iosevka Nerd Font");
        assert_eq!(iosevka.members, ["Iosevka", "Iosevka Nerd Font"]);
        assert!(iosevka.nerd && iosevka.nerd_v2, "no U+F0001: a v2 patch");
        assert!(
            !iosevka.monospace,
            "properties come from the stored member's own pattern, not the plain Iosevka's"
        );
    }

    #[test]
    fn equal_faces_keep_the_one_fontconfig_loads() {
        let mut book = face(&["Dup"], 400);
        book.style = "Book".into();
        book.file = "/other/Dup-Book.ttf".into();
        let faces = vec![face(&["Dup"], 400), book];
        let loads_book = FontCatalog::from_faces(faces.clone(), &mut |family, weight| {
            assert_eq!((family, weight), ("Dup", 80.0));
            Some(("/other/Dup-Book.ttf".into(), 0))
        });
        assert_eq!(weights(named(&loads_book, "Dup")), [(400, "Book")]);
        assert_eq!(
            weights(named(&catalog(faces), "Dup")),
            [(400, "Regular")],
            "nothing loaded: the first in fontconfig's order"
        );
    }

    #[test]
    fn a_normal_width_face_wins_without_asking_fontconfig() {
        let mut condensed = face(&["Noto"], 300);
        (condensed.style, condensed.width) = ("Condensed Light".into(), Some(75));
        let mut light = face(&["Noto"], 300);
        light.style = "Light".into();
        let catalog = FontCatalog::from_faces(vec![condensed, light], &mut |_, _| {
            panic!("no match needed")
        });
        assert_eq!(weights(named(&catalog, "Noto")), [(300, "Light")]);
    }

    #[test]
    fn equal_faces_of_different_entries_are_all_kept() {
        let catalog = catalog(vec![face(&["A"], 400), face(&["B"], 400)]);
        assert_eq!(weights(named(&catalog, "A")), [(400, "Regular")]);
        assert_eq!(weights(named(&catalog, "B")), [(400, "Regular")]);
    }

    #[test]
    fn weights_are_upright_fixed_faces_and_masters_mark_the_entry_variable() {
        let mut master = face(&["V"], 400);
        (master.weight, master.css_weight, master.variable) = (None, None, true);
        let mut light = face(&["V"], 300);
        (light.style, light.named_instance) = ("Light".into(), true);
        let mut italic = face(&["V"], 400);
        italic.italic = true;
        let catalog = catalog(vec![master.clone(), light, face(&["V"], 400), italic]);
        let v = named(&catalog, "V");
        assert!(v.variable);
        assert_eq!(weights(v), [(300, "Light"), (400, "Regular")]);
        assert_eq!(
            self::catalog(vec![master]).entries()[0].weights,
            generic_weights()
        );
    }

    #[test]
    fn entries_sort_by_name_then_family() {
        let catalog = catalog(vec![
            face(&["b"], 400),
            face(&["A\u{200B}"], 400),
            face(&["A"], 400),
        ]);
        let order: Vec<(&str, &str)> = catalog
            .entries()
            .iter()
            .map(|entry| (entry.name.as_str(), entry.family.as_str()))
            .collect();
        assert_eq!(order, [("A", "A"), ("A", "A\u{200B}"), ("b", "b")]);
    }

    /// Adversary: bidi overrides and escape sequences in font names reach the UI only
    /// display-safe; a name with nothing displayable is no entry.
    #[test]
    fn names_and_labels_are_display_safe() {
        let mut hostile = face(&["Evil\u{202E}Font"], 400);
        hostile.style = "Bo\u{1b}[31mld".into();
        let catalog = catalog(vec![hostile, face(&["\u{202E}\u{200B}"], 400)]);
        assert_eq!(names(&catalog), ["EvilFont"]);
        let evil = named(&catalog, "EvilFont");
        assert_eq!(
            evil.family, "Evil\u{202E}Font",
            "the stored family stays exact"
        );
        assert_eq!(weights(evil), [(400, "Bo[31mld")]);
    }

    #[test]
    fn search_matches_the_name_and_members_case_insensitively() {
        let catalog = catalog(vec![
            face(&["Hack"], 400),
            nerd(face(&["Hack Nerd Font Mono"], 400)),
        ]);
        let hack = named(&catalog, "Hack");
        assert!(hack.matches("hACk") && hack.matches("font mono") && hack.matches(""));
        assert!(!hack.matches("propo"));
    }

    #[test]
    fn a_propo_only_entry_stores_propo_and_is_never_monospace() {
        let mut catalog = catalog(vec![nerd(face(&["Solo Nerd Font Propo", "Solo NFP"], 400))]);
        let solo = named(&catalog, "Solo");
        assert_eq!(solo.family, "Solo Nerd Font Propo");
        assert!(!solo.monospace && solo.nerd);
        assert!(catalog.monospace_candidates().is_empty());
        let results = MonospaceResults(HashMap::from([("Solo Nerd Font Propo".to_owned(), true)]));
        catalog.apply_monospace(&results);
        assert!(
            !named(&catalog, "Solo").monospace,
            "results never apply to Propo-only"
        );
    }

    #[test]
    fn quick_monospace_needs_spacing_and_printable_ascii() {
        let mut proportional = face(&["Prop"], 400);
        proportional.spacing = None;
        let mut emoji = face(&["Emoji"], 400);
        emoji.covered = vec!['\u{1F600}'];
        let catalog = catalog(vec![face(&["Mono"], 400), proportional, emoji]);
        assert!(named(&catalog, "Mono").monospace);
        assert!(!named(&catalog, "Prop").monospace);
        let emoji = named(&catalog, "Emoji");
        assert!(!emoji.monospace && !emoji.draws_own_name);
        assert_eq!(catalog.monospace_candidates(), ["Mono", "Prop"]);
    }

    #[test]
    fn full_check_results_override_the_quick_check_of_candidates() {
        let mut proportional = face(&["Prop"], 400);
        proportional.spacing = None;
        let mut catalog = catalog(vec![face(&["Mono"], 400), proportional]);
        catalog.apply_monospace(&MonospaceResults(HashMap::from([
            ("Mono".to_owned(), false),
            ("Prop".to_owned(), true),
        ])));
        assert!(!named(&catalog, "Mono").monospace);
        assert!(named(&catalog, "Prop").monospace);
    }

    #[test]
    fn lookup_tries_members_then_names_then_the_parsed_family() {
        let catalog = catalog(vec![
            face(&["Qux", "Foo", "Quux"], 400),
            face(&["Foo"], 400),
        ]);
        assert_eq!(names(&catalog), ["Foo", "Qux"]);
        assert_eq!(catalog.lookup("FOO"), Some(0), "step 1 beats Qux's name");
        assert_eq!(catalog.lookup("quux"), Some(1), "step 2");
        assert_eq!(catalog.lookup("Qux Bold"), Some(1), "step 4: parsed to Qux");
        assert_eq!(catalog.lookup("Nope"), None);
        assert_eq!(catalog.lookup(SYSTEM_MONOSPACE), None);
        assert_eq!(catalog.lookup(""), None);
    }

    #[test]
    fn a_name_two_entries_carry_resolves_to_the_first_in_list_order() {
        let catalog = catalog(vec![
            face(&["Beta", "Shared"], 400),
            face(&["Alpha", "Shared"], 400),
        ]);
        assert_eq!(names(&catalog), ["Alpha", "Beta"]);
        assert_eq!(catalog.lookup("Shared"), Some(0));
    }

    #[test]
    fn a_nerd_legacy_split_folds_before_the_nerd_merge() {
        let catalog = catalog(vec![
            nerd(face(&["X Nerd Font Mono", "X NFM"], 400)),
            nerd(face(&["X NFM SemiLight"], 350)),
        ]);
        assert_eq!(names(&catalog), ["X"]);
        let x = named(&catalog, "X");
        assert_eq!(
            x.members,
            ["X Nerd Font Mono"],
            "a folded name is no member"
        );
        assert_eq!(
            weights(x),
            [(350, "SemiLight"), (400, "Regular")],
            "the folded split's face is a weight, named by its word"
        );
        let families: Vec<Option<&str>> = x
            .weights
            .iter()
            .map(|item| item.family.as_deref())
            .collect();
        assert_eq!(
            families,
            [Some("X NFM SemiLight"), None],
            "reached through the split's own name"
        );
        assert_eq!(catalog.lookup("X NFM SemiLight"), Some(0));
    }

    #[test]
    fn a_weight_split_folds_only_when_every_face_has_the_word_weight() {
        let mut italic = face(&["Y Medium"], 400);
        italic.italic = true;
        let catalog = catalog(vec![
            face(&["X"], 400),
            face(&["X Medium"], 500),
            face(&["Y"], 400),
            face(&["Y Medium"], 500),
            italic,
            face(&["Z"], 400),
            face(&["Z Medium"], 400),
        ]);
        assert_eq!(names(&catalog), ["X", "Y", "Y Medium", "Z", "Z Medium"]);
    }

    #[test]
    fn the_fold_tolerance_is_ten_on_fontconfig_s_weight_scale() {
        let at = |weight: f64| {
            let mut split = face(&["X Book"], 400);
            split.weight = Some(weight);
            names(&catalog(vec![face(&["X"], 400), split])).len()
        };
        assert_eq!(at(65.0), 1, "10 below Book folds");
        assert_eq!(at(85.0), 1, "10 above Book folds");
        assert_eq!(at(64.9), 2);
        assert_eq!(at(85.1), 2);
    }

    /// Guard (already green): only weight words fold, and only onto an installed base.
    #[test]
    fn width_splits_and_splits_without_their_base_stay_separate() {
        let catalog = catalog(vec![
            face(&["X"], 400),
            face(&["X Condensed"], 400),
            face(&["W Bold"], 700),
        ]);
        assert_eq!(names(&catalog), ["W Bold", "X", "X Condensed"]);
    }

    #[test]
    fn a_folded_name_comes_after_member_and_family_names() {
        let catalog = catalog(vec![
            face(&["Baz"], 400),
            face(&["Baz Bold"], 700),
            face(&["Qux", "Baz Bold"], 400),
        ]);
        assert_eq!(names(&catalog), ["Baz", "Qux"]);
        assert_eq!(
            catalog.lookup("baz bold"),
            Some(1),
            "step 2 beats Baz's fold"
        );
        assert_eq!(
            catalog.lookup("Baz Light"),
            Some(0),
            "step 4: parsed to Baz"
        );
    }

    /// Adversary: a family name built to share the stored name of another entry.
    #[test]
    fn a_stored_name_another_entry_carries_is_replaced_by_one_only_this_entry_carries() {
        let catalog = catalog(vec![
            face(&["Twin", "Twin Code"], 400),
            face(&["Other", "Twin"], 400),
            face(&["Lone", "Shared"], 400),
            face(&["Third", "Lone"], 400),
        ]);
        assert_eq!(named(&catalog, "Twin").family, "Twin Code");
        assert_eq!(named(&catalog, "Other").family, "Other");
        assert_eq!(
            named(&catalog, "Lone").family,
            "Shared",
            "the first unique name of the member's faces"
        );
        let no_alternative =
            self::catalog(vec![face(&["Solo"], 400), face(&["Copy", "Solo"], 400)]);
        assert_eq!(named(&no_alternative, "Solo").family, "Solo");
    }

    #[test]
    fn single_advance_allows_fontconfig_s_tolerance_and_no_zero_width() {
        assert!(single_advance(&[1000, 990, 1000]));
        assert!(!single_advance(&[1000, 960]));
        assert!(!single_advance(&[1000, 0]));
        assert!(!single_advance(&[]));
    }

    /// Two installs of one face with the same style name: fontconfig loads the newer one,
    /// whatever the list order, and the flags follow it.
    #[test]
    fn equal_style_duplicates_in_different_files_ask_fontconfig() {
        let mut new = nerd(face(&["Twin"], 400));
        new.file = "/other/Twin-Regular.ttf".into();
        let mut asked = 0;
        let catalog = FontCatalog::from_faces(vec![face(&["Twin"], 400), new], &mut |_, _| {
            asked += 1;
            Some(("/other/Twin-Regular.ttf".into(), 0))
        });
        assert_eq!(asked, 1);
        assert!(
            named(&catalog, "Twin").nerd,
            "the flags of the copy fontconfig loads"
        );
    }

    /// Adversary: weight splits that carry `<base>` only as a second name, with no member of
    /// that name, must not fold into each other in a cycle.
    #[test]
    fn splits_of_a_base_no_member_is_named_fold_into_one_entry() {
        let catalog = catalog(vec![
            face(&["X Bold", "X"], 700),
            face(&["X Thin", "X"], 100),
            face(&["X Medium", "X"], 500),
        ]);
        assert_eq!(
            names(&catalog),
            ["X Medium"],
            "the split nearest 400 holds the others"
        );
        assert_eq!(catalog.lookup("X Bold"), Some(0));
        assert_eq!(catalog.lookup("X Thin"), Some(0));
    }

    #[test]
    fn without_fixed_weights_the_flags_come_from_an_upright_face() {
        let mut italic = nerd(face(&["V"], 400));
        italic.italic = true;
        let mut master = face(&["V"], 400);
        (master.weight, master.css_weight, master.variable) = (None, None, true);
        let catalog = catalog(vec![italic, master]);
        let v = named(&catalog, "V");
        assert_eq!(v.weights, generic_weights());
        assert!(!v.nerd, "the upright master's coverage, not the italic's");
    }

    /// A family whose measurement panics gets no result, the others keep theirs, and `done`
    /// still runs (the app's delivery guard must never be dropped on the worker).
    #[test]
    fn a_panicking_measurement_still_answers() {
        let (tx, rx) = std::sync::mpsc::channel();
        let families = ["a", "boom", "b"].map(str::to_owned).to_vec();
        spawn_check(
            families,
            |_, family| {
                assert_ne!(family, "boom", "measurement panics on purpose");
                true
            },
            move |results| tx.send(results).expect("the test waits"),
        )
        .expect("the check thread starts");
        let results = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("done runs despite the panic");
        assert_eq!(
            results,
            MonospaceResults(HashMap::from([
                ("a".to_owned(), true),
                ("b".to_owned(), true)
            ]))
        );
    }
}
