//! OpenType feature switches: tag validation, the Pango feature string, interning, and the
//! per-font list the profile editor shows.

use std::collections::HashMap;
use std::ops::Range;

use pango::prelude::*;

use crate::ffi::{self, OtTable};
use crate::types::{FeatureInfo, FeatureSetId, FeatureSetting};

/// User switches applied at most: Pango's 32 features per item minus calt/liga/dlig.
pub const MAX_USER_FEATURES: usize = 29;
/// Owned by the ligature switch; never shown as feature switches.
pub const LIGATURE_TAGS: [[u8; 4]; 3] = [*b"calt", *b"liga", *b"dlig"];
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

/// The switches the UI offers for `family`, using the caller's context: the font's GSUB
/// stylistic sets, character variants, slashed zero and old-style figures ([`offered`]) that
/// visibly change at least one terminal character or common ligature, sorted by tag, each
/// named and previewed. Switches giving exactly the same glyphs collapse into one (see
/// [`FeatureInfo::aliases`]). Main thread; independent of FontSystem. `family` goes through
/// [`resolve_family`]; empty when it names no installed family: the fallback font's
/// switches would not apply.
pub fn available_features(ctx: &pango::Context, family: &str) -> Vec<FeatureInfo> {
    let Some(family) = resolve_family(ctx, family) else {
        return Vec::new();
    };
    let desc = family_description(&family);
    let Some(font) = ctx.load_font(&desc) else {
        return Vec::new();
    };
    let gsub = ffi::ot_feature_tags(&font, OtTable::Gsub);
    let mut tags: Vec<[u8; 4]> = gsub.iter().copied().filter(|&tag| offered(tag)).collect();
    tags.sort_unstable_by_key(|&tag| (collapse_rank(tag), tag));
    tags.dedup();
    if tags.is_empty() {
        return Vec::new();
    }
    let probe = PreviewProbe::new(ctx, &desc, &font);
    let mut kept: Vec<(FeatureInfo, Vec<Vec<u32>>)> = Vec::new();
    for tag in tags {
        let indexes: Vec<u32> = gsub
            .iter()
            .enumerate()
            .filter(|&(_, &t)| t == tag)
            .filter_map(|(index, _)| u32::try_from(index).ok())
            .collect();
        let Some(change) = probe.change(&font, tag, &indexes) else {
            continue;
        };
        if let Some((same, _)) = kept.iter_mut().find(|(_, on)| *on == change.on) {
            same.aliases.push(tag);
            continue;
        }
        let info = FeatureInfo {
            tag,
            name: feature_name(&font, &indexes, tag),
            preview: change.preview,
            changes: change.changes,
            aliases: Vec::new(),
        };
        kept.push((info, change.on));
    }
    let mut list: Vec<FeatureInfo> = kept.into_iter().map(|(info, _)| info).collect();
    list.sort_unstable_by_key(|f| f.tag);
    list
}

/// Which of several switches with the same result is kept: the registered `zero` and the
/// per-character variants say what they do, a stylistic set's number does not.
fn collapse_rank(tag: [u8; 4]) -> u8 {
    match &tag[..2] {
        b"ze" => 0,
        b"cv" => 1,
        b"ss" => 2,
        _ => 3,
    }
}

/// The installed family `family` names: itself when installed, else the family left once
/// [`pango::FontDescription::from_string`] parses trailing style words off it ("Fira Code
/// Book" → "Fira Code"), as font choosers may store a face name. The whole string is tried
/// first, so a family whose name ends in a style word keeps it. None when neither is
/// installed: Pango would substitute a fallback font.
pub fn resolve_family(ctx: &pango::Context, family: &str) -> Option<String> {
    let parsed = pango::FontDescription::from_string(family)
        .family()
        .map(|f| f.to_string());
    std::iter::once(family.to_owned())
        .chain(parsed.filter(|p| p != family))
        .find(|candidate| installed(ctx, candidate))
}

/// Whether `family` loads as itself rather than as a fallback font.
fn installed(ctx: &pango::Context, family: &str) -> bool {
    !family.is_empty()
        && ctx
            .load_font(&family_description(family))
            .and_then(|font| font.describe().family())
            .is_some_and(|loaded| loaded.eq_ignore_ascii_case(family))
}

/// `family` at the 16 px the probe shapes with, default style.
fn family_description(family: &str) -> pango::FontDescription {
    let mut desc = pango::FontDescription::new();
    desc.set_family(family);
    desc.set_absolute_size(16.0 * f64::from(pango::SCALE));
    desc
}

/// Whether the profile editor offers `tag`: ss01–ss20, cv01–cv99, `zero` or `onum`
/// (old-style figures, a restyle of the digits). The other features either rewrite digits
/// or letters into other forms (fractions, superscripts, figure widths, case forms), which
/// garbles terminal text, or are shaping internals; `salt` only repeats the numbered sets.
/// Ligature tags belong to the ligature switch. The config file still accepts any valid tag.
pub fn offered(tag: [u8; 4]) -> bool {
    fallback_name(tag).is_some()
}

/// Most entries a preview shows.
const MAX_PREVIEW: usize = 4;

/// Symbols beyond Latin-1 that terminals commonly show.
const PREVIEW_SYMBOLS: &str = "\u{2013}\u{2014}\u{2018}\u{2019}\u{201C}\u{201D}\u{2022}\u{2026}\u{20AC}\u{2190}\u{2191}\u{2192}\u{2193}\u{2260}\u{2264}\u{2265}";

/// Common programming ligatures, previewed when a switch restyles one without changing
/// any of its characters alone.
const PREVIEW_SEQUENCES: &[&str] = &[
    "->", "=>", "<-", "<=", ">=", "=<", "==", "!=", "/=", "===", "!==", "=/=", "<>", "<=>", "=~",
    "!~", "::", ":=", ":-", ".-", ".=", "&&", "||", "|=", "||=", ">>=", "<<=", "**", "//", "/*",
    "*/", "<<", ">>", "|>", "<|", "~>", "-->", "<!--", "##", "#{", "{.", ".}", "[]", "..", "...",
    "~~", "%%", "__", "0x", "www",
];

/// Terminal characters (printable ASCII, Latin-1, [`PREVIEW_SYMBOLS`]) and
/// [`PREVIEW_SEQUENCES`] the font covers, shaped once with default features to find what
/// each switch changes.
struct PreviewProbe {
    ctx: pango::Context,
    desc: pango::FontDescription,
    /// Space-separated candidates: neighbours cannot ligate across a space.
    text: String,
    /// Byte range of each candidate in `text`.
    spans: Vec<Range<usize>>,
    /// Glyph ids of each candidate with default features.
    base: Vec<Vec<u32>>,
}

impl PreviewProbe {
    fn new(ctx: &pango::Context, desc: &pango::FontDescription, font: &pango::Font) -> Self {
        let singles = ('!'..='~')
            .chain('\u{A1}'..='\u{FF}')
            .filter(|&c| c != '\u{AD}')
            .chain(PREVIEW_SYMBOLS.chars())
            .filter(|&c| font.has_char(c))
            .map(String::from);
        let sequences = PREVIEW_SEQUENCES
            .iter()
            .filter(|seq| seq.chars().all(|c| font.has_char(c)))
            .map(|seq| (*seq).to_owned());
        let mut text = String::new();
        let mut spans = Vec::new();
        for candidate in singles.chain(sequences) {
            if !text.is_empty() {
                text.push(' ');
            }
            spans.push(text.len()..text.len() + candidate.len());
            text.push_str(&candidate);
        }
        let mut probe = Self {
            ctx: ctx.clone(),
            desc: desc.clone(),
            text,
            spans,
            base: Vec::new(),
        };
        probe.base = probe.shape("");
        probe
    }

    /// Glyph ids per candidate with Pango feature string `features`.
    fn shape(&self, features: &str) -> Vec<Vec<u32>> {
        let layout = pango::Layout::new(&self.ctx);
        layout.set_font_description(Some(&self.desc));
        layout.set_text(&self.text);
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFontFeatures::new(features));
        layout.set_attributes(Some(&attrs));
        let mut glyphs = vec![Vec::new(); self.spans.len()];
        for line in layout.lines_readonly() {
            for run in line.runs() {
                let offset = usize::try_from(run.item().offset()).unwrap_or(0);
                let shaped = run.glyph_string();
                for (info, &cluster) in shaped.glyph_info().iter().zip(shaped.log_clusters()) {
                    let byte = offset + usize::try_from(cluster).unwrap_or(0);
                    let at = self.spans.partition_point(|span| span.end <= byte);
                    if self.spans.get(at).is_some_and(|span| span.contains(&byte)) {
                        glyphs[at].push(info.glyph());
                    }
                }
            }
        }
        glyphs
    }

    /// What GSUB feature `tag` (at FeatureList `indexes`) visibly changes, or None when
    /// nothing. The preview lists up to [`MAX_PREVIEW`] candidates: the characters the font
    /// declares first, then single characters, then ligatures none of whose characters
    /// changes alone. Candidates are tested only when the font declares them or the
    /// feature's lookups take one of their glyphs; shaping decides.
    fn change(&self, font: &pango::Font, tag: [u8; 4], indexes: &[u32]) -> Option<Change> {
        let declared: Vec<char> = indexes
            .iter()
            .flat_map(|&index| ffi::ot_feature_characters(font, OtTable::Gsub, index))
            .collect();
        let mut touched: Vec<u32> = indexes
            .iter()
            .flat_map(|&index| ffi::ot_feature_input_glyphs(font, OtTable::Gsub, index))
            .collect();
        touched.sort_unstable();
        let candidate = |i: usize| {
            let text = &self.text[self.spans[i].clone()];
            text.chars().any(|c| declared.contains(&c))
                || self.base[i]
                    .iter()
                    .any(|glyph| touched.binary_search(glyph).is_ok())
        };
        if !(0..self.spans.len()).any(candidate) {
            return None;
        }
        let on = self.shape(&format!("{} 1", String::from_utf8_lossy(&tag)));
        let changed: Vec<usize> = (0..self.spans.len())
            .filter(|&i| candidate(i) && on[i] != self.base[i])
            .collect();
        let text = |i: &usize| &self.text[self.spans[*i].clone()];
        let single = |i: &usize| text(i).chars().nth(1).is_none();
        let is_declared = |i: &usize| single(i) && text(i).chars().all(|c| declared.contains(&c));
        let alone: Vec<char> = changed
            .iter()
            .filter(|i| single(i))
            .filter_map(|i| text(i).chars().next())
            .collect();
        // A ligature counts only when none of its characters changes alone.
        let counted = |i: &&usize| single(i) || !text(i).chars().any(|c| alone.contains(&c));
        // Accented letters repeat their base letter's change: list them only alone.
        let ascii = changed.iter().any(|i| text(i).is_ascii());
        let listed: Vec<usize> = changed
            .iter()
            .filter(counted)
            .filter(|i| !ascii || text(i).is_ascii())
            .copied()
            .collect();
        let shown: Vec<&str> = listed
            .iter()
            .filter(|i| is_declared(i))
            .chain(listed.iter().filter(|i| !is_declared(i)))
            .take(MAX_PREVIEW)
            .map(text)
            .collect();
        (!shown.is_empty()).then(|| Change {
            preview: shown.join(" "),
            changes: listed.iter().map(|i| text(i).to_owned()).collect(),
            on,
        })
    }
}

/// What one switch changes, from [`PreviewProbe::change`].
struct Change {
    preview: String,
    /// Every changed candidate listed, in probe order.
    changes: Vec<String>,
    /// Glyph ids of every probe candidate with the switch on: equal for switches that
    /// draw the same.
    on: Vec<Vec<u32>>,
}

/// Longest feature name kept; font name strings are untrusted display text.
const MAX_NAME_CHARS: usize = 64;

/// The font's own label for the feature at FeatureList `indexes`, else its fallback name.
fn feature_name(font: &pango::Font, indexes: &[u32], tag: [u8; 4]) -> String {
    indexes
        .iter()
        .find_map(|&index| ffi::ot_feature_label(font, OtTable::Gsub, index))
        .and_then(|raw| sanitized_name(&raw))
        .or_else(|| fallback_name(tag))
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

/// "Stylistic set N" (01–20), "Character variant N" (01–99), "Slashed zero" or "Old-style
/// figures"; None for every tag the editor does not offer.
fn fallback_name(tag: [u8; 4]) -> Option<String> {
    if let Some(n) = numbered(tag, b"ss") {
        return (1..=20).contains(&n).then(|| format!("Stylistic set {n}"));
    }
    if let Some(n) = numbered(tag, b"cv") {
        return (1..=99)
            .contains(&n)
            .then(|| format!("Character variant {n}"));
    }
    match &tag {
        b"zero" => Some("Slashed zero".to_owned()),
        b"onum" => Some("Old-style figures".to_owned()),
        _ => None,
    }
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
    fn ligature_tags_leave_room_for_user_switches() {
        assert_eq!(LIGATURE_TAGS, [*b"calt", *b"liga", *b"dlig"]);
        assert_eq!(
            MAX_USER_FEATURES + LIGATURE_TAGS.len(),
            32,
            "Pango's per-item limit"
        );
    }

    #[test]
    fn only_numbered_sets_zero_and_old_style_figures_are_offered() {
        assert_eq!(fallback_name(*b"ss03").as_deref(), Some("Stylistic set 3"));
        assert_eq!(
            fallback_name(*b"cv11").as_deref(),
            Some("Character variant 11")
        );
        assert_eq!(fallback_name(*b"zero").as_deref(), Some("Slashed zero"));
        assert_eq!(
            fallback_name(*b"onum").as_deref(),
            Some("Old-style figures")
        );
        for tag in [
            *b"ss00", *b"ss21", *b"cv00", *b"ssab", *b"frac", *b"sups", *b"subs", *b"numr",
            *b"dnom", *b"sinf", *b"ordn", *b"tnum", *b"pnum", *b"lnum", *b"case", *b"salt",
            *b"calt", *b"kern", *b"zzzz",
        ] {
            assert!(!offered(tag), "{:?}", String::from_utf8_lossy(&tag));
        }
        assert!(offered(*b"ss20") && offered(*b"cv99") && offered(*b"cv01") && offered(*b"onum"));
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
