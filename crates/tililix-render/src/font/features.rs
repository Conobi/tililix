//! OpenType feature switches: tag validation, the Pango feature string, interning, and the
//! per-font list the profile editor shows.

use std::collections::HashMap;

use pango::prelude::*;

use crate::ffi::{self, OtTable};
use crate::types::{FeatureInfo, FeatureSetId, FeatureSetting};

/// User switches applied at most: Pango's 32 features per item minus calt/liga/dlig.
pub const MAX_USER_FEATURES: usize = 29;
/// Owned by the ligature switch; never shown as feature switches.
pub const LIGATURE_TAGS: [[u8; 4]; 3] = [*b"calt", *b"liga", *b"dlig"];
/// Shaping-internal tags never offered as switches; `kern` too, because anchoring ignores
/// cross-cell advances.
pub const DENY_LIST: &[[u8; 4]] = &[
    *b"aalt", *b"abvf", *b"abvm", *b"abvs", *b"akhn", *b"blwf", *b"blwm", *b"blws", *b"ccmp",
    *b"cfar", *b"cjct", *b"curs", *b"dist", *b"fina", *b"half", *b"haln", *b"init", *b"isol",
    *b"kern", *b"locl", *b"ltra", *b"ltrm", *b"mark", *b"medi", *b"mkmk", *b"nukt", *b"pref",
    *b"pres", *b"pstf", *b"psts", *b"rclt", *b"rkrf", *b"rlig", *b"rphf", *b"rtla", *b"rtlm",
    *b"tjmo", *b"vatu", *b"vert", *b"vjmo", *b"vrt2",
];

/// Exactly 4 ASCII [A-Za-z0-9]: the only bytes a Pango feature string may carry as a tag.
pub fn valid_tag(tag: [u8; 4]) -> bool {
    tag.iter().all(u8::is_ascii_alphanumeric)
}

/// Pango feature string from valid tags and 0/1 only: user switches present in `present`
/// (at most 29, extras dropped), then `calt 0, liga 0, dlig 0` last when ligatures are off.
pub fn feature_string(user: &[FeatureSetting], ligatures: bool, present: &[[u8; 4]]) -> String {
    let mut entries: Vec<String> = user
        .iter()
        .filter(|f| valid_tag(f.tag) && present.contains(&f.tag))
        .take(MAX_USER_FEATURES)
        .map(|f| entry(f.tag, f.on))
        .collect();
    if !ligatures {
        entries.extend(LIGATURE_TAGS.iter().map(|&tag| entry(tag, false)));
    }
    entries.join(", ")
}

/// One `tag 0|1` entry; `tag` is already validated, so the text is plain ASCII.
fn entry(tag: [u8; 4], on: bool) -> String {
    format!("{} {}", String::from_utf8_lossy(&tag), u8::from(on))
}

/// An interned feature list with its Pango attribute string.
pub struct FeatureSet {
    id: FeatureSetId,
    pango: String,
}

impl FeatureSet {
    /// The id `FrameParams.feature_set` carries.
    pub fn id(&self) -> FeatureSetId {
        self.id
    }

    /// The string Pango receives; empty for the default set.
    pub fn pango_features(&self) -> &str {
        &self.pango
    }
}

/// Owner-thread interner; `FeatureSetId::DEFAULT` pre-interned.
pub struct FeatureRegistry {
    /// Indexed by `FeatureSetId.0`; slot 0 is `DEFAULT`.
    sets: Vec<FeatureSet>,
    ids: HashMap<String, FeatureSetId>,
}

impl FeatureRegistry {
    /// Holds only the `DEFAULT` set.
    pub fn new() -> Self {
        let pango = feature_string(&[], true, &[]);
        let ids = HashMap::from([(pango.clone(), FeatureSetId::DEFAULT)]);
        Self {
            sets: vec![FeatureSet {
                id: FeatureSetId::DEFAULT,
                pango,
            }],
            ids,
        }
    }

    /// Equal final feature lists get equal ids. Grows by one per distinct list (lists come
    /// from the profile, never from terminal output).
    pub fn intern(
        &mut self,
        user: &[FeatureSetting],
        ligatures: bool,
        present: &[[u8; 4]],
    ) -> FeatureSetId {
        let pango = feature_string(user, ligatures, present);
        if let Some(&id) = self.ids.get(&pango) {
            return id;
        }
        let id =
            FeatureSetId(u32::try_from(self.sets.len()).expect("fewer than 2^32 feature sets"));
        self.ids.insert(pango.clone(), id);
        self.sets.push(FeatureSet { id, pango });
        id
    }

    /// An id this registry never issued yields the `DEFAULT` set.
    pub fn get(&self, id: FeatureSetId) -> &FeatureSet {
        usize::try_from(id.0)
            .ok()
            .and_then(|index| self.sets.get(index))
            .unwrap_or(&self.sets[0])
    }
}

impl Default for FeatureRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// GSUB + GPOS tags of a font: valid tags only, sorted, deduplicated.
pub fn font_feature_tags(font: &pango::Font) -> Vec<[u8; 4]> {
    let mut tags: Vec<[u8; 4]> = [OtTable::Gsub, OtTable::Gpos]
        .into_iter()
        .flat_map(|table| ffi::ot_feature_tags(font, table))
        .filter(|&tag| valid_tag(tag))
        .collect();
    tags.sort_unstable();
    tags.dedup();
    tags
}

/// The switches the UI offers for `family`, using the caller's context: font tags minus
/// DENY_LIST and LIGATURE_TAGS, named, sorted by tag. Main thread; independent of
/// FontSystem. Names: the font's own label for ssNN/cvNN (control characters dropped, at
/// most 64 chars, plain text), else the registered name, else the tag. Empty when the family
/// is not installed: the fallback font's switches would not apply to the profile's font.
pub fn available_features(ctx: &pango::Context, family: &str) -> Vec<FeatureInfo> {
    let mut desc = pango::FontDescription::new();
    desc.set_family(family);
    desc.set_absolute_size(16.0 * f64::from(pango::SCALE));
    let Some(font) = ctx.load_font(&desc) else {
        return Vec::new();
    };
    let loaded = font.describe().family().unwrap_or_default();
    if !loaded.eq_ignore_ascii_case(family) {
        return Vec::new();
    }
    let gsub = ffi::ot_feature_tags(&font, OtTable::Gsub);
    font_feature_tags(&font)
        .into_iter()
        .filter(|tag| !DENY_LIST.contains(tag) && !LIGATURE_TAGS.contains(tag))
        .map(|tag| FeatureInfo {
            tag,
            name: feature_name(&font, &gsub, tag),
            default_on: HB_DEFAULT_ON.contains(&tag),
        })
        .collect()
}

/// Features HarfBuzz enables by default for horizontal text.
const HB_DEFAULT_ON: [[u8; 4]; 14] = [
    *b"abvm", *b"blwm", *b"ccmp", *b"locl", *b"mark", *b"mkmk", *b"rlig", *b"calt", *b"clig",
    *b"curs", *b"dist", *b"kern", *b"liga", *b"rclt",
];

/// Readable names of registered tags that are not numbered sets.
const REGISTERED: &[([u8; 4], &str)] = &[
    (*b"afrc", "Vertical fractions"),
    (*b"c2pc", "Petite capitals from capitals"),
    (*b"c2sc", "Small capitals from capitals"),
    (*b"case", "Case-sensitive forms"),
    (*b"clig", "Contextual ligatures"),
    (*b"cpsp", "Capital spacing"),
    (*b"dnom", "Denominators"),
    (*b"frac", "Fractions"),
    (*b"hist", "Historical forms"),
    (*b"hlig", "Historical ligatures"),
    (*b"lnum", "Lining figures"),
    (*b"mgrk", "Mathematical Greek"),
    (*b"numr", "Numerators"),
    (*b"onum", "Old-style figures"),
    (*b"ordn", "Ordinals"),
    (*b"ornm", "Ornaments"),
    (*b"pcap", "Petite capitals"),
    (*b"pnum", "Proportional figures"),
    (*b"salt", "Stylistic alternates"),
    (*b"sinf", "Scientific inferiors"),
    (*b"smcp", "Small capitals"),
    (*b"subs", "Subscript"),
    (*b"sups", "Superscript"),
    (*b"swsh", "Swash"),
    (*b"titl", "Titling"),
    (*b"tnum", "Tabular figures"),
    (*b"unic", "Unicase"),
    (*b"zero", "Slashed zero"),
];

/// Longest feature name kept; font name strings are untrusted display text.
const MAX_NAME_CHARS: usize = 64;

/// The font's label for ssNN/cvNN, else the registered name, else the tag itself.
fn feature_name(font: &pango::Font, gsub: &[[u8; 4]], tag: [u8; 4]) -> String {
    let numbered_set = numbered(tag, b"ss")
        .or_else(|| numbered(tag, b"cv"))
        .is_some();
    let from_font = numbered_set
        .then(|| {
            gsub.iter()
                .enumerate()
                .filter(|&(_, &t)| t == tag)
                .find_map(|(index, _)| {
                    ffi::ot_feature_label(font, OtTable::Gsub, u32::try_from(index).ok()?)
                })
        })
        .flatten()
        .and_then(|raw| sanitized_name(&raw));
    from_font
        .or_else(|| registered_name(tag))
        .unwrap_or_else(|| String::from_utf8_lossy(&tag).into_owned())
}

/// Font text made safe to show as plain text: control (Cc) and format (Cf) characters
/// dropped, so bidi overrides and invisible characters cannot reorder or hide UI text; at
/// most `MAX_NAME_CHARS` chars; None when nothing is left. Markup is not escaped.
fn sanitized_name(raw: &str) -> Option<String> {
    let name: String = raw
        .chars()
        .filter(|&c| !c.is_control() && !is_format(c))
        .take(MAX_NAME_CHARS)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Unicode general category Cf (format), as of Unicode 16; std has no category lookup.
const FORMAT_RANGES: &[(char, char)] = &[
    ('\u{AD}', '\u{AD}'),
    ('\u{600}', '\u{605}'),
    ('\u{61C}', '\u{61C}'),
    ('\u{6DD}', '\u{6DD}'),
    ('\u{70F}', '\u{70F}'),
    ('\u{890}', '\u{891}'),
    ('\u{8E2}', '\u{8E2}'),
    ('\u{180E}', '\u{180E}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{202A}', '\u{202E}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206F}'),
    ('\u{FEFF}', '\u{FEFF}'),
    ('\u{FFF9}', '\u{FFFB}'),
    ('\u{110BD}', '\u{110BD}'),
    ('\u{110CD}', '\u{110CD}'),
    ('\u{13430}', '\u{1343F}'),
    ('\u{1BCA0}', '\u{1BCA3}'),
    ('\u{1D173}', '\u{1D17A}'),
    ('\u{E0001}', '\u{E0001}'),
    ('\u{E0020}', '\u{E007F}'),
];

/// Whether `c` is a format character (Cf): invisible, may change how nearby text displays.
fn is_format(c: char) -> bool {
    FORMAT_RANGES.iter().any(|&(lo, hi)| (lo..=hi).contains(&c))
}

/// "Stylistic set N" (01–20), "Character variant N" (01–99) or a registered tag's name.
fn registered_name(tag: [u8; 4]) -> Option<String> {
    if let Some(n) = numbered(tag, b"ss") {
        return (1..=20).contains(&n).then(|| format!("Stylistic set {n}"));
    }
    if let Some(n) = numbered(tag, b"cv") {
        return (1..=99)
            .contains(&n)
            .then(|| format!("Character variant {n}"));
    }
    REGISTERED
        .iter()
        .find(|(t, _)| *t == tag)
        .map(|(_, name)| (*name).to_owned())
}

/// `NN` of a `<prefix>NN` tag whose last two bytes are ASCII digits.
fn numbered(tag: [u8; 4], prefix: &[u8; 2]) -> Option<u8> {
    let [a, b, c, d] = tag;
    ([a, b] == *prefix && c.is_ascii_digit() && d.is_ascii_digit())
        .then(|| (c - b'0') * 10 + (d - b'0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_list_is_sorted_unique_valid_and_disjoint_from_ligatures() {
        assert_eq!(DENY_LIST.len(), 41);
        assert!(
            DENY_LIST.windows(2).all(|w| w[0] < w[1]),
            "sorted, no duplicates"
        );
        assert!(DENY_LIST.iter().all(|tag| valid_tag(*tag)));
        assert!(LIGATURE_TAGS.iter().all(|t| !DENY_LIST.contains(t)));
    }

    /// Adversary: separators, quotes, spaces, control and non-ASCII bytes.
    #[test]
    fn valid_tags_are_four_ascii_letters_or_digits() {
        for tag in [*b"ss01", *b"zero", *b"CV01", *b"0000", *b"calt"] {
            assert!(valid_tag(tag), "{tag:?}");
        }
        for tag in [
            *b"ss,1",
            *b"ss=1",
            *b"ss\"1",
            *b"ss 1",
            *b"ss-1",
            *b"ss\n1",
            [0; 4],
            [0xc3, 0xa9, b'a', b'b'],
            [0xff; 4],
        ] {
            assert!(!valid_tag(tag), "{tag:?}");
        }
    }

    #[test]
    fn the_registry_starts_with_the_default_set() {
        let registry = FeatureRegistry::default();
        let set = registry.get(FeatureSetId::DEFAULT);
        assert_eq!(
            (set.id(), set.pango_features()),
            (FeatureSetId::DEFAULT, "")
        );
        assert_eq!(registry.get(FeatureSetId(77)).id(), FeatureSetId::DEFAULT);
    }

    #[test]
    fn deny_list_is_the_decided_list() {
        assert_eq!(DENY_LIST.len(), 41);
        assert!(
            DENY_LIST.windows(2).all(|w| w[0] < w[1]),
            "sorted, no duplicate"
        );
        for tag in [*b"aalt", *b"ccmp", *b"kern", *b"mark", *b"vrt2"] {
            assert!(
                DENY_LIST.contains(&tag),
                "{:?}",
                String::from_utf8_lossy(&tag)
            );
        }
        assert!(DENY_LIST.iter().all(|&tag| valid_tag(tag)));
    }

    #[test]
    fn ligature_tags_leave_room_for_user_switches() {
        assert_eq!(LIGATURE_TAGS, [*b"calt", *b"liga", *b"dlig"]);
        assert_eq!(
            MAX_USER_FEATURES + LIGATURE_TAGS.len(),
            32,
            "Pango's per-item limit"
        );
    }

    #[test]
    fn registered_names() {
        assert_eq!(
            registered_name(*b"ss03").as_deref(),
            Some("Stylistic set 3")
        );
        assert_eq!(
            registered_name(*b"cv11").as_deref(),
            Some("Character variant 11")
        );
        assert_eq!(
            registered_name(*b"onum").as_deref(),
            Some("Old-style figures")
        );
        assert_eq!(registered_name(*b"zero").as_deref(), Some("Slashed zero"));
        assert_eq!(registered_name(*b"ss21"), None, "stylistic sets stop at 20");
        assert_eq!(registered_name(*b"ssab"), None);
        assert_eq!(registered_name(*b"zzzz"), None);
    }

    #[test]
    fn only_clig_is_default_on_after_the_filters() {
        let shown: Vec<&[u8; 4]> = HB_DEFAULT_ON
            .iter()
            .filter(|tag| !DENY_LIST.contains(tag) && !LIGATURE_TAGS.contains(tag))
            .collect();
        assert_eq!(shown, [b"clig"]);
    }

    /// Adversary: bidi overrides and isolates, zero-width and invisible format characters
    /// could reorder or hide text around the name in the UI.
    #[test]
    fn format_characters_are_dropped_from_font_names() {
        let hostile = "\u{202E}evil\u{202C} \u{2066}x\u{2069}\u{200B}\u{200D}\u{200F}\u{2060}\u{2064}\u{FEFF}\u{AD}\u{E0041}\u{FFF9}ok";
        assert_eq!(sanitized_name(hostile).as_deref(), Some("evil xok"));
        assert_eq!(
            sanitized_name("\u{202A}\u{202B}\u{202D}\u{2067}\u{2068}\u{200E}"),
            None
        );
        assert_eq!(
            sanitized_name("caf\u{E9} \u{65E5}\u{1F600}").as_deref(),
            Some("caf\u{E9} \u{65E5}\u{1F600}"),
            "letters and emoji stay"
        );
    }

    #[test]
    fn font_names_are_sanitised() {
        assert_eq!(
            sanitized_name("Alt \u{7}a\nb\u{1b}[31m").as_deref(),
            Some("Alt ab[31m")
        );
        assert_eq!(
            sanitized_name(&"x".repeat(200)).map(|n| n.chars().count()),
            Some(MAX_NAME_CHARS)
        );
        assert_eq!(
            sanitized_name("\u{0}\u{9f}\n"),
            None,
            "only control characters"
        );
        assert_eq!(
            sanitized_name("<b>bold</b>").as_deref(),
            Some("<b>bold</b>"),
            "plain text, not escaped"
        );
    }
}
