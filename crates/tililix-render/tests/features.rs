//! Feature switches: tag validation, the Pango feature string, interning and the per-font list.

mod font_common;

use tililix_render::font::features::{
    available_features, feature_string, font_feature_tags, resolve_family, valid_tag,
    FeatureRegistry, LIGATURE_TAGS, MAX_USER_FEATURES,
};
use tililix_render::types::{FeatureInfo, FeatureSetId, FeatureSetting};

fn on(tag: &[u8; 4]) -> FeatureSetting {
    FeatureSetting {
        tag: *tag,
        on: true,
    }
}

fn off(tag: &[u8; 4]) -> FeatureSetting {
    FeatureSetting {
        tag: *tag,
        on: false,
    }
}

/// Valid present switches keep their order; the ligature override comes last.
#[test]
fn switches_then_the_ligature_override_last() {
    let present = [*b"ss01", *b"zero", *b"calt"];
    let user = [on(b"ss01"), off(b"zero")];
    assert_eq!(
        feature_string(&user, false, &present),
        "ss01 1, zero 0, calt 0, liga 0, dlig 0"
    );
    assert_eq!(feature_string(&user, true, &present), "ss01 1, zero 0");
    assert_eq!(feature_string(&[], true, &present), "");
}

/// A stored switch for a tag the font lacks is not passed to Pango.
#[test]
fn absent_tags_are_not_passed() {
    assert_eq!(
        feature_string(&[on(b"ss01"), on(b"cv99")], true, &[*b"ss01"]),
        "ss01 1"
    );
}

/// A ligature tag stored as a switch is passed when ligatures are on; off still wins.
#[test]
fn stored_ligature_tags_lose_to_ligatures_off() {
    let present = [*b"calt"];
    assert_eq!(feature_string(&[on(b"calt")], true, &present), "calt 1");
    assert_eq!(
        feature_string(&[on(b"calt")], false, &present),
        "calt 1, calt 0, liga 0, dlig 0"
    );
}

/// Nothing but [A-Za-z0-9]{4} reaches Pango's parser, even when the font claims the tag.
#[test]
fn invalid_tags_never_reach_pango() {
    let bad: [[u8; 4]; 8] = [
        *b"ab,c",
        *b"a=bc",
        *b"\"abc",
        *b"ab c",
        [0xC3, 0xA9, b'a', b'b'],
        *b"abc\0",
        *b"ab;c",
        *b"a-bc",
    ];
    for tag in bad {
        assert!(!valid_tag(tag), "{tag:?}");
        assert_eq!(feature_string(&[on(&tag)], true, &[tag]), "", "{tag:?}");
    }
}

/// 100 switches: the first 29 are kept in order, then the three overrides; every entry is `tag 0|1`.
#[test]
fn a_hundred_switches_are_capped() {
    let tags: Vec<[u8; 4]> = (0..100)
        .map(|i| {
            let s = format!("t{i:03}");
            let b = s.as_bytes();
            [b[0], b[1], b[2], b[3]]
        })
        .collect();
    let user: Vec<FeatureSetting> = tags.iter().map(on).collect();
    let string = feature_string(&user, false, &tags);
    let entries: Vec<&str> = string.split(", ").collect();
    assert_eq!(entries.len(), MAX_USER_FEATURES + LIGATURE_TAGS.len());
    assert_eq!(entries[0], "t000 1");
    assert_eq!(entries[MAX_USER_FEATURES - 1], "t028 1");
    assert_eq!(
        &entries[MAX_USER_FEATURES..],
        ["calt 0", "liga 0", "dlig 0"]
    );
    for entry in entries {
        let (tag, value) = entry.split_at(4);
        assert!(tag.bytes().all(|b| b.is_ascii_alphanumeric()), "{entry}");
        assert!(value == " 1" || value == " 0", "{entry}");
    }
}

#[test]
fn the_default_set_is_pre_interned() {
    let registry = FeatureRegistry::new();
    let set = registry.get(FeatureSetId::DEFAULT);
    assert_eq!(set.id(), FeatureSetId::DEFAULT);
    assert_eq!(set.pango_features(), "");
}

#[test]
fn equal_lists_share_an_id() {
    let mut registry = FeatureRegistry::new();
    let present = [*b"ss01", *b"calt"];
    let a = registry.intern(&[on(b"ss01")], true, &present);
    assert_eq!(registry.intern(&[on(b"ss01")], true, &present), a);
    assert_ne!(a, FeatureSetId::DEFAULT);
    assert_eq!(registry.get(a).id(), a);
    let unligated = registry.intern(&[on(b"ss01")], false, &present);
    assert_ne!(unligated, a);
    assert_eq!(
        registry.get(unligated).pango_features(),
        "ss01 1, calt 0, liga 0, dlig 0"
    );
}

#[test]
fn no_effective_switch_is_the_default_set() {
    let mut registry = FeatureRegistry::new();
    assert_eq!(
        registry.intern(&[], true, &[*b"ss01"]),
        FeatureSetId::DEFAULT
    );
    assert_eq!(
        registry.intern(&[on(b"cv99")], true, &[*b"ss01"]),
        FeatureSetId::DEFAULT
    );
}

#[test]
fn an_id_this_registry_never_issued_reads_as_the_default_set() {
    let registry = FeatureRegistry::new();
    assert_eq!(registry.get(FeatureSetId(999)).id(), FeatureSetId::DEFAULT);
}

/// The regular face of a bundled family at 16 px, and the context that loaded it: keep the
/// context alive while the font is used, it owns the fontmap the font refers to.
fn regular(family: &str) -> (pango::Context, pango::Font) {
    font_common::init();
    let ctx = font_common::context(1.0);
    let mut desc = pango::FontDescription::new();
    desc.set_family(family);
    desc.set_absolute_size(16.0 * f64::from(pango::SCALE));
    let font = ctx.load_font(&desc).expect("a bundled font");
    (ctx, font)
}

#[test]
fn fira_code_tags_include_its_switches_and_ligatures() {
    let (_ctx, font) = regular("Fira Code");
    let tags = font_feature_tags(&font);
    for tag in [*b"ss01", *b"zero", *b"cv01", *b"calt"] {
        assert!(
            tags.contains(&tag),
            "missing {:?} in {tags:?}",
            String::from_utf8_lossy(&tag)
        );
    }
    assert!(tags.windows(2).all(|w| w[0] < w[1]), "sorted, no duplicate");
    assert!(tags.iter().all(|&tag| valid_tag(tag)));
}

/// A font outliving its context (and so its fontmap) reads as a font without features
/// instead of crashing inside Pango.
#[test]
fn a_font_whose_fontmap_is_gone_has_no_tags() {
    use pango::prelude::FontExt;
    use std::time::{Duration, Instant};
    let (ctx, font) = regular("Fira Code");
    drop(ctx);
    // Pango's fontconfig work runs on worker threads that hold the fontmap until they finish
    // and report back, so a busy machine keeps it alive a little after the context goes.
    let deadline = Instant::now() + Duration::from_secs(10);
    while font.font_map().is_some() {
        assert!(
            Instant::now() < deadline,
            "the fontmap outlived its context by 10 s"
        );
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(font_feature_tags(&font).is_empty());
}

fn tags_of(list: &[FeatureInfo]) -> Vec<[u8; 4]> {
    list.iter().map(|f| f.tag).collect()
}

/// Every allowlisted tag: a stylistic set, a character variant or the slashed zero.
fn allowlisted(tag: [u8; 4]) -> bool {
    let n = |prefix: &[u8], max: u8| {
        tag.starts_with(prefix)
            && tag[2].is_ascii_digit()
            && tag[3].is_ascii_digit()
            && (1..=max).contains(&((tag[2] - b'0') * 10 + (tag[3] - b'0')))
    };
    n(b"ss", 20) || n(b"cv", 99) || tag == *b"zero" || tag == *b"onum"
}

fn text(tag: &[u8; 4]) -> String {
    String::from_utf8_lossy(tag).into_owned()
}

/// Typographic features that rewrite every digit or letter are never offered, nor are
/// shaping internals or ligature tags; the font's stylistic sets, variants and zero are.
#[test]
fn fira_code_offers_only_terminal_switches() {
    let (ctx, font) = regular("Fira Code");
    let tags_in_font = font_feature_tags(&font);
    let list = available_features(&ctx, "Fira Code");
    let tags = tags_of(&list);
    for tag in [*b"ss01", *b"cv01", *b"zero"] {
        assert!(tags.contains(&tag), "missing {} in {tags:?}", text(&tag));
    }
    for tag in [
        *b"frac", *b"sups", *b"subs", *b"numr", *b"dnom", *b"sinf", *b"ordn", *b"case", *b"tnum",
        *b"pnum", *b"hwid", *b"salt", *b"aalt", *b"ccmp", *b"kern", *b"calt", *b"liga", *b"dlig",
    ] {
        assert!(!tags.contains(&tag), "{} offered", text(&tag));
    }
    assert!(
        tags_in_font.contains(b"frac") && tags_in_font.contains(b"tnum"),
        "Fira Code has the typographic features the allowlist hides"
    );
    assert!(tags.iter().all(|&t| allowlisted(t)), "{tags:?}");
    assert!(tags.windows(2).all(|w| w[0] < w[1]), "sorted by tag");
    let name = |tag: [u8; 4]| list.iter().find(|f| f.tag == tag).map(|f| f.name.clone());
    assert_eq!(name(*b"zero").as_deref(), Some("Slashed zero"));
    assert_eq!(name(*b"ss01").as_deref(), Some("Stylistic set 1"));
    assert_eq!(name(*b"cv01").as_deref(), Some("Character variant 1"));
}

#[test]
fn cascadia_code_offers_its_stylistic_sets() {
    let (ctx, font) = regular("Cascadia Code");
    let list = available_features(&ctx, "Cascadia Code");
    let tags = tags_of(&list);
    assert!(tags.contains(b"zero"), "{tags:?}");
    assert!(tags.iter().all(|&t| allowlisted(t)), "{tags:?}");
    let in_font: Vec<[u8; 4]> = font_feature_tags(&font)
        .into_iter()
        .filter(|&t| allowlisted(t))
        .collect();
    assert!(
        tags.iter().all(|t| in_font.contains(t)),
        "only the font's own switches"
    );
}

/// The characters a switch changes, as the row shows them.
fn preview(list: &[FeatureInfo], tag: &[u8; 4]) -> String {
    list.iter()
        .find(|f| f.tag == *tag)
        .map(|f| f.preview.clone())
        .unwrap_or_else(|| panic!("{} not offered", text(tag)))
}

#[test]
fn previews_show_the_characters_a_switch_changes() {
    let (ctx, _font) = regular("Fira Code");
    let fira = available_features(&ctx, "Fira Code");
    assert!(preview(&fira, b"cv01").contains('a'), "{fira:?}");
    assert!(preview(&fira, b"ss01").contains('r'), "{fira:?}");
    assert!(preview(&fira, b"zero").contains('0'), "{fira:?}");
    let cascadia = available_features(&ctx, "Cascadia Code");
    assert!(preview(&cascadia, b"zero").contains('0'), "{cascadia:?}");
    for f in fira.iter().chain(&cascadia) {
        let shown: Vec<&str> = f.preview.split(' ').collect();
        assert!(
            !f.preview.is_empty() && shown.len() <= 4 && shown.iter().all(|s| !s.is_empty()),
            "{} preview {:?}",
            text(&f.tag),
            f.preview
        );
        assert!(
            f.preview.chars().all(|c| c == ' ' || !c.is_control()),
            "{:?}",
            f.preview
        );
    }
}

/// The no-ligature control font offers only switches that change something it draws.
#[test]
fn fira_mono_offers_only_allowlisted_switches() {
    let (ctx, _font) = regular("Fira Mono");
    let list = available_features(&ctx, "Fira Mono");
    assert!(
        list.iter()
            .all(|f| allowlisted(f.tag) && !f.preview.is_empty()),
        "{list:?}"
    );
}

/// A family that is not installed resolves to a fallback font; its switches are not offered.
#[test]
fn an_unknown_family_offers_no_switches() {
    let (ctx, _font) = regular("Fira Code");
    assert!(available_features(&ctx, "No Such Family Tililix").is_empty());
    assert!(
        !available_features(&ctx, "fira code").is_empty(),
        "family names match case-insensitively"
    );
}

/// A family string carrying a style word, as a font chooser may store it, resolves to the
/// installed family, whose switches are then offered; a real family is kept as is.
#[test]
fn a_family_with_a_style_word_resolves_to_the_installed_family() {
    let (ctx, _font) = regular("Fira Code");
    assert_eq!(
        resolve_family(&ctx, "Fira Code").as_deref(),
        Some("Fira Code")
    );
    assert_eq!(
        resolve_family(&ctx, "fira code").as_deref(),
        Some("fira code")
    );
    assert_eq!(
        resolve_family(&ctx, "Fira Code Book").as_deref(),
        Some("Fira Code")
    );
    assert_eq!(
        resolve_family(&ctx, "Cascadia Code Bold Italic").as_deref(),
        Some("Cascadia Code")
    );
    assert_eq!(resolve_family(&ctx, "No Such Family Tililix Book"), None);
    assert_eq!(resolve_family(&ctx, ""), None);
    assert_eq!(
        tags_of(&available_features(&ctx, "Cascadia Code Book")),
        tags_of(&available_features(&ctx, "Cascadia Code")),
        "the same switches as the bare family"
    );
}

/// The characters a switch changes, as the UI groups it.
fn changes(list: &[FeatureInfo], tag: &[u8; 4]) -> Vec<String> {
    list.iter()
        .find(|f| f.tag == *tag)
        .map(|f| f.changes.clone())
        .unwrap_or_else(|| panic!("{} not offered", text(tag)))
}

/// Variants of one character report just that character, so the UI can offer them as
/// alternatives; a stylistic set touching several characters reports them all.
#[test]
fn each_switch_reports_every_character_it_changes() {
    let (ctx, _font) = regular("Fira Code");
    let fira = available_features(&ctx, "Fira Code");
    for tag in [b"cv03", b"cv04", b"cv05", b"cv06"] {
        assert_eq!(changes(&fira, tag), ["i"], "{}", text(tag));
    }
    for tag in [b"cv07", b"cv08", b"cv09", b"cv10"] {
        assert_eq!(changes(&fira, tag), ["l"], "{}", text(tag));
    }
    assert_eq!(changes(&fira, b"zero"), ["0"]);
    assert_eq!(changes(&fira, b"ss08"), ["==", "!=", "===", "!=="]);
    for f in &fira {
        assert!(
            f.preview
                .split(' ')
                .all(|p| f.changes.iter().any(|c| c == p)),
            "{}: preview {:?} outside {:?}",
            text(&f.tag),
            f.preview,
            f.changes
        );
    }
}

/// Fira Code's old-style figures restyle the digits: offered, for the "Digits" rows.
#[test]
fn old_style_figures_are_offered_when_they_change_digits() {
    let (ctx, _font) = regular("Fira Code");
    let fira = available_features(&ctx, "Fira Code");
    let onum = fira
        .iter()
        .find(|f| f.tag == *b"onum")
        .expect("onum offered");
    assert_eq!(onum.name, "Old-style figures");
    assert_eq!(
        onum.changes,
        ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]
    );
}

/// Cascadia Code's ss19 and zero both give the same slashed zero: one switch is offered,
/// the registered `zero`, standing for both.
#[test]
fn switches_with_the_same_result_collapse_into_one() {
    let (ctx, _font) = regular("Cascadia Code");
    let list = available_features(&ctx, "Cascadia Code");
    let tags = tags_of(&list);
    assert!(
        tags.contains(b"zero") && !tags.contains(b"ss19"),
        "{tags:?}"
    );
    let zero = list.iter().find(|f| f.tag == *b"zero").expect("zero");
    assert_eq!(zero.aliases, [*b"ss19"]);
    assert!(list
        .iter()
        .filter(|f| f.tag != *b"zero")
        .all(|f| f.aliases.is_empty()));
}
