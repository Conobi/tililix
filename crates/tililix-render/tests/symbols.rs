//! The icon fallback through `FontSystem` with a system copy of "Symbols Nerd Font Mono"
//! installed: this binary's fontconfig file is `tests/fonts/fonts.conf` plus the crate's
//! `fonts/` (see `init`).
//! Runs with the default features (the bundled copy must shadow the system one) and with
//! `--no-default-features` (the system copy, re-added under Tililix's rules). Fonts are
//! compared by `FontId`: one `FontSystem` interns one id per font, whichever grid shaped it.

mod font_common;

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use pango::prelude::*;
use tililix_render::clock::thread_cpu_time;
use tililix_render::font::fonts::FaceSet;
use tililix_render::font::registry::GridHandle;
use tililix_render::font::shape::{CellInput, CellKind};
use tililix_render::font::symbols::{self, SYMBOLS_FAMILY};
use tililix_render::font::system::FontSystem;
use tililix_render::types::{
    FeatureSetId, FontId, FontRenderOptions, FontSpec, FontStyle, GlyphKey, HintStyle,
};

const STYLES: [FontStyle; 4] = [
    FontStyle::Regular,
    FontStyle::Bold,
    FontStyle::Italic,
    FontStyle::BoldItalic,
];

/// Points fontconfig at the test fonts plus the vendored icon font as a "system" copy. The
/// file is written at run time because fontconfig resolves a relative `<include>` against its
/// own configuration directory, never the including file, so only an absolute path reuses
/// `tests/fonts/fonts.conf`.
fn init() {
    static CONF: OnceLock<PathBuf> = OnceLock::new();
    let conf = CONF.get_or_init(|| {
        let root = env!("CARGO_MANIFEST_DIR");
        let xml = format!(
            "<?xml version=\"1.0\"?>\n<fontconfig>\n  \
             <include ignore_missing=\"no\">{root}/tests/fonts/fonts.conf</include>\n  \
             <dir>{root}/fonts</dir>\n  \
             <cachedir prefix=\"xdg\">tililix-test-fonts-symbols</cachedir>\n</fontconfig>\n"
        );
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fonts-system-symbols.conf");
        std::fs::write(&path, xml).expect("the test configuration is written");
        path
    });
    font_common::use_fonts_conf(conf);
}

/// `family` at 12 pt, 96 dpi, scale 1: the grids of one test share a size, so one font has one
/// FontId whichever grid shaped it.
fn spec(family: &str) -> FontSpec {
    FontSpec::new(
        family,
        12.0,
        96.0,
        1.0,
        FontRenderOptions {
            hint_style: HintStyle::Slight,
        },
    )
}

/// The key of the one inked glyph `c` shapes to alone in `style`.
fn shaped(fonts: &mut FontSystem, grid: &GridHandle, c: char, style: FontStyle) -> GlyphKey {
    let cell = CellInput {
        c,
        extra: None,
        kind: CellKind::Narrow,
        style,
        fg: [255; 4],
        is_cursor: false,
    };
    let mut out = Vec::new();
    fonts.shape_row(grid, FeatureSetId::DEFAULT, &[cell], &mut out);
    assert_eq!(out.len(), 1, "U+{:04X} {style:?}: {out:?}", u32::from(c));
    out[0].key
}

/// A grid on the icon family itself, and the FontId its U+F013 comes from.
fn icon_font(fonts: &mut FontSystem) -> (GridHandle, FontId) {
    let grid = fonts
        .acquire(&spec(SYMBOLS_FAMILY))
        .expect("fontconfig matches a font");
    assert_eq!(
        fonts.family(&grid).as_deref(),
        Some(SYMBOLS_FAMILY),
        "the icon font is installed"
    );
    let font = shaped(fonts, &grid, '\u{F013}', FontStyle::Regular).font;
    (grid, font)
}

/// Width and height of `key`'s bitmap in `grid`'s atlas.
fn ink(fonts: &mut FontSystem, grid: &GridHandle, key: GlyphKey) -> (u16, u16) {
    let entry = fonts.glyph(grid, key).expect("an inked glyph");
    (entry.rect.w, entry.rect.h)
}

#[test]
fn shaping_descriptions_differ_from_the_user_s_only_by_family() {
    init();
    let spec = FontSpec::new(
        "Fira Code Medium",
        12.0,
        96.0,
        1.0,
        FontRenderOptions::default(),
    );
    let mut faces = FaceSet::new(&spec);
    for style in STYLES {
        assert_eq!(
            faces.shaping_description(style),
            faces.description(style),
            "{style:?}"
        );
    }
    let list = symbols::shaping_family("Fira Code", &spec.family);
    faces.set_shaping_family(&list);
    for style in STYLES {
        let (shaping, own) = (faces.shaping_description(style), faces.description(style));
        assert_eq!(
            shaping.family().as_deref(),
            Some(list.as_str()),
            "{style:?}"
        );
        assert_eq!(
            own.family().as_deref(),
            Some("Fira Code Medium"),
            "{style:?}: untouched"
        );
        assert_eq!(
            (
                shaping.weight(),
                shaping.style(),
                shaping.size(),
                shaping.is_size_absolute()
            ),
            (
                own.weight(),
                own.style(),
                own.size(),
                own.is_size_absolute()
            ),
            "{style:?}"
        );
    }
}

#[test]
fn bold_and_italic_icons_are_not_synthesised() {
    init();
    let mut fonts = FontSystem::new();
    let (_icons, icon) = icon_font(&mut fonts);
    let fira = fonts.acquire(&spec("Fira Code")).expect("bundled font");
    fonts.begin_frame();
    let m = shaped(&mut fonts, &fira, 'M', FontStyle::Regular);
    let m_italic = shaped(&mut fonts, &fira, 'M', FontStyle::Italic);
    assert!(
        ink(&mut fonts, &fira, m_italic).0 > ink(&mut fonts, &fira, m).0,
        "control: the configuration slants a missing italic face"
    );
    let regular = shaped(&mut fonts, &fira, '\u{F013}', FontStyle::Regular);
    assert_eq!(regular.font, icon);
    let plain = ink(&mut fonts, &fira, regular);
    for style in [FontStyle::Bold, FontStyle::Italic, FontStyle::BoldItalic] {
        let key = shaped(&mut fonts, &fira, '\u{F013}', style);
        assert_eq!(key.glyph, regular.glyph, "{style:?}: the same icon");
        assert_eq!(
            ink(&mut fonts, &fira, key),
            plain,
            "{style:?}: same ink as the regular icon"
        );
    }
}

#[test]
fn the_icon_font_survives_a_fontconfig_change_and_shadows_the_system_copy() {
    init();
    let mut fonts = FontSystem::new();
    fonts.fontconfig_changed();
    let (_icons, icon) = icon_font(&mut fonts);
    let fira = fonts.acquire(&spec("Fira Code")).expect("bundled font");
    assert_eq!(
        shaped(&mut fonts, &fira, '\u{F013}', FontStyle::Regular).font,
        icon
    );
    let mono = fonts.acquire(&spec("Fira Mono")).expect("bundled font");
    assert_ne!(
        shaped(&mut fonts, &mono, '\u{276F}', FontStyle::Regular).font,
        icon,
        "the system copy's uncut charset would draw ❯"
    );
}

/// ❯ from Cascadia Code (Fira Mono lacks it), ☰ from Fira Code, ♥ from Fira Mono itself. An
/// uncut copy of the icon font, bundled or system, would draw the first two.
fn assert_text_symbols_from_text_fonts(fonts: &mut FontSystem, when: &str) {
    let mono = fonts.acquire(&spec("Fira Mono")).expect("bundled font");
    let cascadia = fonts.acquire(&spec("Cascadia Code")).expect("bundled font");
    let code = fonts.acquire(&spec("Fira Code")).expect("bundled font");
    let regular = FontStyle::Regular;
    assert_eq!(
        shaped(fonts, &mono, '\u{276F}', regular).font,
        shaped(fonts, &cascadia, '\u{276F}', regular).font,
        "{when}: ❯"
    );
    assert_eq!(
        shaped(fonts, &mono, '\u{2630}', regular).font,
        shaped(fonts, &code, '\u{2630}', regular).font,
        "{when}: ☰"
    );
    assert_eq!(
        shaped(fonts, &mono, '\u{2665}', regular).font,
        shaped(fonts, &mono, 'M', regular).font,
        "{when}: ♥"
    );
}

#[test]
fn text_symbols_never_come_from_the_icon_font() {
    init();
    let mut fonts = FontSystem::new();
    assert_text_symbols_from_text_fonts(&mut fonts, "first build");
    fonts.fontconfig_changed();
    assert_text_symbols_from_text_fonts(&mut fonts, "rebuilt on a warm fontconfig cache");
    // The rules never reach the shared cache: outside Tililix's maps, the system copy keeps
    // its full charset.
    let mut desc = pango::FontDescription::new();
    desc.set_family(SYMBOLS_FAMILY);
    desc.set_absolute_size(16.0 * f64::from(pango::SCALE));
    let font = pangocairo::FontMap::default()
        .create_context()
        .load_font(&desc)
        .expect("a font");
    assert_eq!(
        font.describe().family().as_deref(),
        Some(SYMBOLS_FAMILY),
        "the system copy"
    );
    assert_eq!(
        font.coverage(&pango::Language::default()).get(0x276F),
        pango::CoverageLevel::Exact
    );
}

/// `ICON_RANGES` is the vendored icon font's own coverage without its text symbols, read
/// from a map outside Tililix's configuration (the charset there is uncut).
#[test]
fn icon_ranges_are_the_vendored_font_s_coverage_without_text_symbols() {
    init();
    const TEXT_SYMBOLS: [(u32, u32); 4] = [
        (0x2630, 0x2630),
        (0x2665, 0x2665),
        (0x26A1, 0x26A1),
        (0x276C, 0x2771),
    ];
    let mut desc = pango::FontDescription::new();
    desc.set_family(SYMBOLS_FAMILY);
    desc.set_absolute_size(16.0 * f64::from(pango::SCALE));
    // The map must outlive the font: a font reaches its coverage through it.
    let map = pangocairo::FontMap::new();
    let font = map
        .create_context()
        .load_font(&desc)
        .expect("the system copy");
    assert_eq!(font.describe().family().as_deref(), Some(SYMBOLS_FAMILY));
    let coverage = font.coverage(&pango::Language::default());
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for cp in 0x80..=0x10_FFFF_u32 {
        let text = TEXT_SYMBOLS.iter().any(|&(lo, hi)| (lo..=hi).contains(&cp));
        let covered =
            i32::try_from(cp).is_ok_and(|index| coverage.get(index) == pango::CoverageLevel::Exact);
        if !covered || text {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.1 + 1 == cp => last.1 = cp,
            _ => ranges.push((cp, cp)),
        }
    }
    let table: Vec<(u32, u32)> = symbols::ICON_RANGES
        .iter()
        .map(|&(lo, hi)| (u32::from(lo), u32::from(hi)))
        .collect();
    assert_eq!(table, ranges, "{ranges:x?}");
}

/// Wall and thread-CPU cost of `FontSystem::new` (one private configuration) on this machine's
/// own fontconfig setup. Prints, asserts nothing. Run alone, so no other test has pointed
/// fontconfig at the fixtures:
/// `cargo test -p tililix-render --test symbols -- --ignored --exact attach_cost --nocapture`
#[test]
#[ignore = "timing on the system configuration; run alone"]
fn attach_cost() {
    assert!(
        std::env::var_os("FONTCONFIG_FILE").is_none(),
        "run alone: FONTCONFIG_FILE is set"
    );
    let time = || {
        let wall = Instant::now();
        let cpu = thread_cpu_time();
        let fonts = FontSystem::new();
        let cost = (wall.elapsed(), thread_cpu_time().saturating_sub(cpu));
        drop(fonts);
        cost
    };
    let first = time();
    let mut rest: Vec<_> = (0..5).map(|_| time()).collect();
    rest.sort_unstable();
    let (wall, cpu) = rest[2];
    println!(
        "FontSystem::new: first {:?} wall / {:?} cpu (memfd included); median of 5: {wall:?} wall / {cpu:?} cpu",
        first.0, first.1
    );
}
