//! Exact face weights, from profile values to the faces Pango loads.
//! Font-loading tests use only `tests/fonts-weights/` (own fonts.conf, set before the first
//! Pango call of this binary). Every test starts with `init()`; see there for why.

mod font_common;

use std::collections::BTreeMap;
use std::path::Path;

use glib::translate::IntoGlib;
use pango::prelude::*;
use sha2::{Digest, Sha256};
use tililix_render::font::fonts::FaceSet;
use tililix_render::font::system::FontSystem;
use tililix_render::font::weight::{style_word_weight, FaceWeights};
use tililix_render::types::{FontRenderOptions, FontSpec, FontStyle, MAX_WEIGHT, MIN_WEIGHT};

/// Fixture fonts, their licences, `fonts.conf` and `SHA256SUMS`.
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fonts-weights");

/// Families Pango adds by itself as aliases over whatever fonts exist.
const GENERIC: [&str; 8] = [
    "sans",
    "serif",
    "monospace",
    "system-ui",
    "cursive",
    "fantasy",
    "emoji",
    "math",
];

/// Points fontconfig at the fixtures' `fonts.conf`; every test calls it first (see
/// `font_common::use_fonts_conf` for why).
fn init() {
    font_common::use_fonts_conf(&Path::new(FIXTURES).join("fonts.conf"));
}

/// `family` at 12 pt, 96 dpi, scale 1, default weights.
fn spec_of(family: &str) -> FontSpec {
    FontSpec::new(family, 12.0, 96.0, 1.0, FontRenderOptions::default())
}

#[test]
fn with_weights_gives_regular_and_italic_the_normal_weight_and_both_bold_faces_the_bold_one() {
    init();
    let spec = spec_of("Cascadia Code").with_weights(350, 600);
    let faces: Vec<(u16, bool)> = spec.styles.iter().map(|s| (s.weight, s.italic)).collect();
    assert_eq!(
        faces,
        [(350, false), (600, false), (350, true), (600, true)]
    );
}

#[test]
fn with_weights_clamps_to_100_through_1000_and_keeps_a_lighter_bold() {
    init();
    let extreme = spec_of("x").with_weights(0, u16::MAX);
    assert_eq!(
        extreme.styles[FontStyle::Regular as usize].weight,
        MIN_WEIGHT
    );
    assert_eq!(
        extreme.styles[FontStyle::BoldItalic as usize].weight,
        MAX_WEIGHT
    );
    assert_eq!((MIN_WEIGHT, MAX_WEIGHT), (100, 1000));
    let lighter = spec_of("x").with_weights(500, 300);
    assert_eq!(
        lighter.styles[FontStyle::Bold as usize].weight,
        300,
        "bold lighter than normal is kept"
    );
}

#[test]
fn a_trailing_style_word_gives_its_weight() {
    init();
    for (family, want) in [
        ("Fira Code Medium", Some(500)),
        ("Cascadia Code SemiLight", Some(350)),
        ("Cascadia Code Semi-Light", Some(350)),
        ("Fira Code Book", Some(380)),
        ("Iosevka Heavy", Some(900)),
        ("Fira Code Bold Italic", None),
        ("Fira Code Italic", None),
        ("Fira Code Medium Oblique", None),
        ("Fira Code", None),
        ("monospace", None),
        ("Fira Code Regular", None),
        ("Fira Code Retina", None),
        ("", None),
    ] {
        assert_eq!(style_word_weight(family), want, "{family:?}");
    }
}

/// The default weights are core's profile defaults: the renderer resolves what the config
/// leaves unset.
#[test]
fn default_and_bounding_weights_match_the_profile_s() {
    use tililix_render::types::{DEFAULT_BOLD_WEIGHT, DEFAULT_NORMAL_WEIGHT};
    assert_eq!(
        (
            MIN_WEIGHT,
            MAX_WEIGHT,
            DEFAULT_NORMAL_WEIGHT,
            DEFAULT_BOLD_WEIGHT
        ),
        (
            tililix_core::MIN_FONT_WEIGHT,
            tililix_core::MAX_FONT_WEIGHT,
            tililix_core::DEFAULT_FONT_WEIGHT,
            tililix_core::DEFAULT_BOLD_WEIGHT
        )
    );
}

#[test]
fn an_explicit_weight_wins_over_the_style_word() {
    init();
    let resolve = FaceWeights::resolve;
    assert_eq!(
        resolve("Fira Code Medium", None, None),
        FaceWeights {
            normal: 500,
            bold: 700
        }
    );
    assert_eq!(
        resolve("Fira Code Medium", Some(300), None),
        FaceWeights {
            normal: 300,
            bold: 700
        }
    );
    assert_eq!(
        resolve("Fira Code Medium", Some(400), Some(600)),
        FaceWeights {
            normal: 400,
            bold: 600
        },
        "an explicit 400 is kept"
    );
    assert_eq!(
        resolve("monospace", None, None),
        FaceWeights {
            normal: 400,
            bold: 700
        }
    );
}

#[test]
fn resolved_weights_are_clamped_and_a_lighter_bold_is_kept() {
    init();
    assert_eq!(
        FaceWeights::resolve("x", Some(0), Some(u16::MAX)),
        FaceWeights {
            normal: 100,
            bold: 1000
        }
    );
    assert_eq!(
        FaceWeights::resolve("x", Some(600), Some(350)),
        FaceWeights {
            normal: 600,
            bold: 350
        }
    );
}

/// Adversary: whatever the family string, resolving never panics and stays in range.
#[test]
fn style_word_parsing_survives_hostile_family_strings() {
    init();
    let long = "Medium ".repeat(10_000);
    for family in [
        "\0",
        "Fira\0Code Bold",
        "Bold\u{1b}[31m",
        ",,,,",
        "@wght=2000",
        "Foo 999999999999",
        "Ultraheavy Ultraheavy",
        long.as_str(),
    ] {
        let weights = FaceWeights::resolve(family, None, None);
        assert!(
            (MIN_WEIGHT..=MAX_WEIGHT).contains(&weights.normal),
            "{family:?}: {weights:?}"
        );
    }
    assert_eq!(
        style_word_weight("Fira\0Code Bold"),
        None,
        "a NUL never reaches Pango"
    );
}

#[test]
fn the_fixture_fonts_match_their_pinned_sha256() {
    init();
    let sums = std::fs::read_to_string(Path::new(FIXTURES).join("SHA256SUMS"))
        .expect("SHA256SUMS next to the fixtures");
    let mut listed = BTreeMap::new();
    for line in sums.lines().filter(|line| !line.is_empty()) {
        let (hash, path) = line.split_once("  ").expect("`<sha256>  <path>` lines");
        let name = path
            .strip_prefix("tests/fonts-weights/")
            .expect("paths relative to the crate");
        listed.insert(name.to_owned(), hash.to_owned());
    }
    let mut on_disk: Vec<String> = std::fs::read_dir(FIXTURES)
        .expect("the fixture directory")
        .map(|entry| entry.expect("a directory entry").file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".ttf"))
        .collect();
    on_disk.sort();
    assert_eq!(
        on_disk,
        listed.keys().cloned().collect::<Vec<_>>(),
        "every font listed, no other"
    );
    let manifest = std::fs::read_to_string(Path::new(FIXTURES).join("MANIFEST.toml"))
        .expect("MANIFEST.toml next to the fixtures");
    let mut pinned = BTreeMap::new();
    let mut file = None;
    for line in manifest.lines() {
        let quoted = |key: &str| {
            line.strip_prefix(key)?
                .strip_prefix(" = \"")?
                .strip_suffix('"')
                .map(str::to_owned)
        };
        if let Some(name) = quoted("file") {
            file = Some(name);
        } else if let Some(hash) = quoted("sha256") {
            pinned.insert(file.take().expect("`file` before `sha256`"), hash);
        }
    }
    assert_eq!(
        pinned, listed,
        "MANIFEST.toml and SHA256SUMS pin the same bytes"
    );
    for (name, want) in &listed {
        let bytes = std::fs::read(Path::new(FIXTURES).join(name)).expect("a fixture font");
        let got: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(&got, want, "{name}");
    }
}

#[test]
fn only_the_fixture_families_resolve() {
    init();
    let map = pangocairo::FontMap::new();
    let mut families: Vec<String> = map
        .list_families()
        .iter()
        .map(|family| family.name().to_string())
        .filter(|name| !GENERIC.contains(&name.to_lowercase().as_str()))
        .collect();
    families.sort();
    assert_eq!(families, ["Cascadia Code", "Fira Code", "JetBrains Mono"]);
}

/// The font Pango loads for `style` of `spec`, on a fresh map of the fixture fonts.
fn load(spec: &FontSpec, style: FontStyle) -> pango::Font {
    init();
    let ctx = pangocairo::FontMap::new().create_context();
    ctx.load_font(FaceSet::new(spec).description(style))
        .expect("a fixture face")
}

/// Weight, variations and face name Pango reports for a loaded font.
fn loaded(font: &pango::Font) -> (i32, Option<String>, Option<String>) {
    let desc = font.describe();
    (
        desc.weight().into_glib(),
        desc.variations().map(|v| v.to_string()),
        font.face().map(|face| face.face_name().to_string()),
    )
}

#[test]
fn weight_350_loads_the_static_semilight_face() {
    init();
    let spec = spec_of("Cascadia Code").with_weights(350, 700);
    assert_eq!(
        loaded(&load(&spec, FontStyle::Regular)),
        (350, None, Some("SemiLight".to_owned()))
    );
}

#[test]
fn weight_450_loads_the_static_retina_face_not_medium() {
    init();
    let spec = spec_of("Fira Code").with_weights(450, 700);
    assert_eq!(
        loaded(&load(&spec, FontStyle::Regular)),
        (450, None, Some("Retina".to_owned()))
    );
}

#[test]
fn a_variable_font_gets_the_exact_wght_value() {
    init();
    let spec = spec_of("JetBrains Mono").with_weights(350, 650);
    for (style, wght) in [
        (FontStyle::Regular, 350),
        (FontStyle::Italic, 350),
        (FontStyle::Bold, 650),
        (FontStyle::BoldItalic, 650),
    ] {
        let (weight, variations, _) = loaded(&load(&spec, style));
        assert_eq!(weight, wght, "{style:?}");
        assert_eq!(
            variations.as_deref(),
            Some(format!("wght={wght}").as_str()),
            "{style:?}"
        );
    }
}

#[test]
fn a_bold_lighter_than_normal_loads_the_lighter_face() {
    init();
    let spec = spec_of("Cascadia Code").with_weights(400, 350);
    assert_eq!(
        loaded(&load(&spec, FontStyle::Regular)).2.as_deref(),
        Some("Regular")
    );
    assert_eq!(
        loaded(&load(&spec, FontStyle::Bold)).2.as_deref(),
        Some("SemiLight")
    );
}

#[test]
fn the_weights_key_their_own_entry() {
    init();
    let mut fonts = FontSystem::new();
    let base = spec_of("JetBrains Mono");
    let first = fonts.acquire(&base).expect("a fixture font");
    let again = fonts.acquire(&base.clone()).expect("a fixture font");
    assert_eq!(first.id(), again.id(), "an equal spec shares its entry");
    let light = fonts
        .acquire(&base.clone().with_weights(350, 700))
        .expect("a fixture font");
    assert_ne!(light.id(), first.id(), "other weights, other faces");
}
