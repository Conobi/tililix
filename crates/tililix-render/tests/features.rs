//! Feature switches: tag validation, the Pango feature string, interning and the per-font list.

mod font_common;

use tililix_render::font::features::{
    available_features, feature_string, font_feature_tags, valid_tag, FeatureRegistry, DENY_LIST,
    LIGATURE_TAGS, MAX_USER_FEATURES,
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
    let (ctx, font) = regular("Fira Code");
    drop(ctx);
    assert!(font_feature_tags(&font).is_empty());
}

fn tags_of(list: &[FeatureInfo]) -> Vec<[u8; 4]> {
    list.iter().map(|f| f.tag).collect()
}

#[test]
fn fira_code_lists_switches_without_internal_or_ligature_tags() {
    let (ctx, font) = regular("Fira Code");
    assert!(
        font_feature_tags(&font)
            .iter()
            .any(|tag| DENY_LIST.contains(tag)),
        "Fira Code has shaping-internal tags for the deny list to hide"
    );
    let list = available_features(&ctx, "Fira Code");
    let tags = tags_of(&list);
    for tag in [*b"ss01", *b"zero", *b"cv01"] {
        assert!(
            tags.contains(&tag),
            "missing {:?}",
            String::from_utf8_lossy(&tag)
        );
    }
    assert!(
        tags.iter()
            .all(|t| !DENY_LIST.contains(t) && !LIGATURE_TAGS.contains(t)),
        "{tags:?}"
    );
    assert!(tags.windows(2).all(|w| w[0] < w[1]), "sorted by tag");
    let name = |tag: [u8; 4]| list.iter().find(|f| f.tag == tag).map(|f| f.name.clone());
    assert_eq!(name(*b"zero").as_deref(), Some("Slashed zero"));
    let ss01 = name(*b"ss01").expect("ss01 listed");
    assert!(!ss01.is_empty() && ss01 != "ss01", "{ss01:?}");
    assert!(list.iter().all(|f| f.default_on == (f.tag == *b"clig")));
}

/// The no-ligature control font still offers switches, none of them shaping-internal.
#[test]
fn fira_mono_offers_switches() {
    let (ctx, font) = regular("Fira Mono");
    assert!(
        !font_feature_tags(&font).is_empty(),
        "Fira Mono has GSUB/GPOS features"
    );
    let list = available_features(&ctx, "Fira Mono");
    assert!(!list.is_empty(), "Fira Mono offers at least one switch");
    assert!(list
        .iter()
        .all(|f| !DENY_LIST.contains(&f.tag) && !LIGATURE_TAGS.contains(&f.tag)));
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
