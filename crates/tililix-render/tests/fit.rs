//! Nerd icon fit through the font system: which glyphs are fitted, the one- or two-cell box,
//! the fitted ink, zoom, scale groups, and the Powerline extras and sprites. Icons come from
//! the bundled Symbols Nerd Font Mono; Fira Mono has none of the codepoints used here.

mod font_common;

use tililix_render::font::registry::GridHandle;
use tililix_render::font::shape::{CellInput, CellKind, ShapedGlyph};
use tililix_render::font::system::FontSystem;
use tililix_render::types::{
    AtlasFormat, FeatureSetId, FontId, FontRenderOptions, FontSpec, FontStyle, GlyphFlags,
    GlyphKey, HintStyle,
};

const GEAR: char = '\u{F013}';

/// A font system with one Fira Mono entry at `points`, 96 dpi, scale 1, slight hinting.
fn system(points: f64) -> (FontSystem, GridHandle) {
    system_hinted(points, HintStyle::Slight)
}

/// `system` with `hint_style`.
fn system_hinted(points: f64, hint_style: HintStyle) -> (FontSystem, GridHandle) {
    font_common::init();
    let mut fonts = FontSystem::new();
    let spec = FontSpec::new(
        "Fira Mono",
        points,
        96.0,
        1.0,
        FontRenderOptions { hint_style },
    );
    let grid = fonts.acquire(&spec).expect("bundled font");
    fonts.begin_frame();
    (fonts, grid)
}

fn cell(c: char) -> CellInput<'static> {
    CellInput {
        c,
        extra: None,
        kind: CellKind::Narrow,
        style: FontStyle::Regular,
        fg: [220, 220, 220, 255],
        is_cursor: false,
    }
}

/// One narrow cell per scalar of `text`.
fn row(text: &str) -> Vec<CellInput<'static>> {
    text.chars().map(cell).collect()
}

fn shape(fonts: &mut FontSystem, grid: &GridHandle, cells: &[CellInput<'_>]) -> Vec<ShapedGlyph> {
    let mut out = Vec::new();
    fonts.shape_row(grid, FeatureSetId::DEFAULT, cells, &mut out);
    out
}

/// The glyph anchored to column `col`.
fn at(glyphs: &[ShapedGlyph], col: u16) -> ShapedGlyph {
    *glyphs
        .iter()
        .find(|g| g.cell == col)
        .unwrap_or_else(|| panic!("no glyph on column {col}: {glyphs:?}"))
}

fn is_wide(g: ShapedGlyph) -> bool {
    g.key.flags.contains(GlyphFlags::WIDE)
}

#[test]
fn an_icon_widens_only_where_ghostty_does() {
    let (mut fonts, grid) = system(11.0);
    let mut wide = |text: &str, col: u16| is_wide(at(&shape(&mut fonts, &grid, &row(text)), col));
    assert!(wide("\u{F013} x", 0), "space after");
    assert!(wide("\u{F013}\0x", 0), "never-written cell after");
    assert!(wide("\u{F013}\u{2002}x", 0), "EN SPACE after");
    assert!(!wide("\u{F013}x", 0), "text after");
    assert!(!wide("\u{F013}", 0), "last column");
    assert!(!wide("\u{F013}\u{F013} ", 0), "adjacent icons, first");
    assert!(!wide("\u{F013}\u{F013} ", 1), "adjacent icons, second");
    assert!(wide("\u{E0B0}\u{F013} ", 1), "after a Powerline sprite");
}

#[test]
fn the_box_is_chosen_per_row_not_cached_with_the_run() {
    let (mut fonts, grid) = system(11.0);
    let first = at(&shape(&mut fonts, &grid, &row("\u{F013} ")), 0);
    let again = at(&shape(&mut fonts, &grid, &row("\u{F013}")), 0);
    assert!(is_wide(first));
    assert!(!is_wide(again), "same run, now in the last column");
    assert_eq!(
        fonts.take_stats().shape_hits,
        1,
        "the second row hit the run cache"
    );
}

#[test]
fn colour_glyphs_and_sprites_are_not_fitted() {
    let (mut fonts, grid) = system(11.0);
    let emoji = [
        CellInput {
            kind: CellKind::Wide,
            ..cell('\u{1F600}')
        },
        CellInput {
            kind: CellKind::Spacer,
            ..cell(' ')
        },
        cell(' '),
    ];
    let g = at(&shape(&mut fonts, &grid, &emoji), 0);
    assert!(g.key.flags.contains(GlyphFlags::COLOR));
    assert!(!g.key.flags.contains(GlyphFlags::FIT));
    let sprite = at(&shape(&mut fonts, &grid, &row("\u{E0B0} ")), 0);
    assert_eq!(sprite.key.font, FontId::SPRITE);
    assert!(!sprite.key.flags.contains(GlyphFlags::FIT));
    let text_vs = ['\u{E0B0}', '\u{FE0E}'];
    let cells = [
        CellInput {
            extra: Some(&text_vs),
            ..cell('\u{E0B0}')
        },
        cell(' '),
    ];
    assert!(
        shape(&mut fonts, &grid, &cells)
            .iter()
            .all(|g| !g.key.flags.contains(GlyphFlags::FIT)),
        "a sprite codepoint shaped by a font keeps its natural size"
    );
}

#[test]
fn a_variation_selector_leaves_its_icon_fitted() {
    let (mut fonts, grid) = system(11.0);
    let text_vs = [GEAR, '\u{FE0E}'];
    let cells = [
        CellInput {
            extra: Some(&text_vs),
            ..cell(GEAR)
        },
        cell(' '),
    ];
    let g = at(&shape(&mut fonts, &grid, &cells), 0);
    assert!(
        g.key.flags.contains(GlyphFlags::FIT | GlyphFlags::WIDE),
        "{:?}",
        g.key.flags
    );
}

/// Ink of `g` in px from its cell's top-left corner: (x0, y0, x1, y1), end-exclusive.
fn ink_box(fonts: &mut FontSystem, grid: &GridHandle, g: ShapedGlyph) -> (i32, i32, i32, i32) {
    let baseline = i32::try_from(fonts.metrics(grid).baseline).expect("small cell");
    let e = fonts.glyph(grid, g.key).expect("the glyph has ink");
    assert_eq!(e.format, AtlasFormat::R8);
    let atlas = fonts.atlas(grid, AtlasFormat::R8);
    let side = atlas.side as usize;
    let (rx, ry) = (usize::from(e.rect.x), usize::from(e.rect.y));
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in 0..usize::from(e.rect.h) {
        for x in 0..usize::from(e.rect.w) {
            if atlas.pixels[(ry + y) * side + rx + x] == 0 {
                continue;
            }
            let cx = i32::from(g.dx) + i32::from(e.left) + x as i32;
            let cy = baseline + i32::from(g.dy) + i32::from(e.top) + y as i32;
            (x0, y0, x1, y1) = (x0.min(cx), y0.min(cy), x1.max(cx), y1.max(cy));
        }
    }
    assert!(x0 <= x1, "no inked pixel");
    (x0, y0, x1 + 1, y1 + 1)
}

/// (cell width, cell height) in px.
fn cell_size(fonts: &FontSystem, grid: &GridHandle) -> (i32, i32) {
    let m = fonts.metrics(grid);
    (
        i32::try_from(m.width).expect("small cell"),
        i32::try_from(m.height).expect("small cell"),
    )
}

/// The same glyph unfitted: its natural ink.
fn natural(g: ShapedGlyph) -> ShapedGlyph {
    ShapedGlyph {
        key: GlyphKey {
            flags: GlyphFlags::empty(),
            constraint: 0,
            ..g.key
        },
        ..g
    }
}

// Ghostty does not clip a fitted glyph and Cairo hints at the fitted size, so edges are
// checked to the pixel.

#[test]
fn a_one_cell_icon_fills_its_cell_width() {
    for text in ["\u{F013}x", "\u{F013}"] {
        let (mut fonts, grid) = system(11.0);
        let (cw, ch) = cell_size(&fonts, &grid);
        let g = at(&shape(&mut fonts, &grid, &row(text)), 0);
        assert!(!g.key.flags.contains(GlyphFlags::WIDE));
        let (x0, y0, x1, y1) = ink_box(&mut fonts, &grid, g);
        let case = format!("{text:?}: ink {x0},{y0}..{x1},{y1} in {cw}x{ch}");
        assert!(
            x0 >= -1 && x1 <= cw + 1 && y0 >= -1 && y1 <= ch + 1,
            "{case}: outside"
        );
        assert!(
            x1 - x0 >= cw - 1,
            "{case}: the square gear is not width-limited"
        );
    }
}

#[test]
fn a_two_cell_icon_is_not_larger_than_its_one_cell_size_allows() {
    let (mut fonts, grid) = system(11.0);
    let (cw, ch) = cell_size(&fonts, &grid);
    let one = at(&shape(&mut fonts, &grid, &row("\u{F013}x")), 0);
    let two = at(&shape(&mut fonts, &grid, &row("\u{F013} x")), 0);
    assert!(two.key.flags.contains(GlyphFlags::WIDE));
    let (o0, _, o1, _) = ink_box(&mut fonts, &grid, one);
    let (n0, _, n1, _) = ink_box(&mut fonts, &grid, natural(two));
    let (x0, y0, x1, y1) = ink_box(&mut fonts, &grid, two);
    let (w1, wn, w2) = (o1 - o0, n1 - n0, x1 - x0);
    assert!(w2 > w1, "more room: {w2} px vs {w1} px in one cell");
    assert!(
        w2 <= wn.max(w1) + 1,
        "never grown past its natural size: {w2} px vs {wn} px"
    );
    assert!(
        x0 <= 1,
        "wider than a cell: left-aligned like Ghostty's center1, at {x0}"
    );
    assert!(
        x1 <= 2 * cw + 1 && y0 >= -1 && y1 <= ch + 1,
        "inside two cells"
    );
}

#[test]
fn the_fit_follows_the_zoomed_size() {
    let width = |points: f64| {
        let (mut fonts, grid) = system(points);
        let (cw, ch) = cell_size(&fonts, &grid);
        let g = at(&shape(&mut fonts, &grid, &row("\u{F013}x")), 0);
        let (x0, y0, x1, y1) = ink_box(&mut fonts, &grid, g);
        assert!(
            x0 >= -1 && x1 <= cw + 1 && y0 >= -1 && y1 <= ch + 1,
            "{points} pt: ink {x0},{y0}..{x1},{y1} outside {cw}x{ch}"
        );
        (x1 - x0, cw)
    };
    let (small, small_cell) = width(11.0);
    let (large, large_cell) = width(22.0);
    assert!(large_cell > small_cell);
    assert!(
        large >= 2 * small - 2,
        "{small} px at 11 pt, {large} px at 22 pt"
    );
}

#[test]
fn icons_of_one_scale_group_keep_their_relative_size() {
    // Codicons arrow group: U+EA9A is 0.852 of the group's height, U+EAA0 0.508; a plain
    // per-glyph fit would make both fill the cell.
    let (mut fonts, grid) = system(22.0);
    let height = |fonts: &mut FontSystem, c: char| {
        let g = at(&shape(fonts, &grid, &[cell(c), cell('x')]), 0);
        let (_, y0, _, y1) = ink_box(fonts, &grid, g);
        f64::from(y1 - y0)
    };
    let (big, small) = (
        height(&mut fonts, '\u{EA9A}'),
        height(&mut fonts, '\u{EAA0}'),
    );
    let ratio = small / big;
    assert!(
        (ratio - 0.508 / 0.852).abs() < 0.1,
        "heights {small} / {big} = {ratio}, expected about 0.596"
    );
}

#[test]
fn one_and_two_cell_boxes_are_separate_atlas_entries() {
    let (mut fonts, grid) = system(11.0);
    let wide = at(&shape(&mut fonts, &grid, &row("\u{F013} x")), 0).key;
    let narrow = GlyphKey {
        flags: wide.flags.difference(GlyphFlags::WIDE),
        ..wide
    };
    let two = fonts.glyph(&grid, wide).expect("ink");
    let one = fonts.glyph(&grid, narrow).expect("ink");
    assert!(two.rect.w > one.rect.w, "{two:?} vs {one:?}");
    assert_eq!(fonts.take_stats().glyphs_rasterized, 2);
}

#[test]
fn powerline_extras_touch_their_edge_at_full_cell_height() {
    let (mut fonts, grid) = system(11.0);
    let (cw, ch) = cell_size(&fonts, &grid);
    for (c, span, left) in [
        ('\u{E0C0}', 2, true),
        ('\u{E0C2}', 2, false),
        ('\u{E0D2}', 1, true),
        ('\u{E0D4}', 1, false),
    ] {
        let name = format!("U+{:04X}", u32::from(c));
        let g = at(
            &shape(&mut fonts, &grid, &[cell(c), cell(' '), cell('x')]),
            0,
        );
        assert!(g.key.flags.contains(GlyphFlags::FIT), "{name}");
        assert_eq!(g.key.flags.contains(GlyphFlags::WIDE), span == 2, "{name}");
        let (x0, y0, x1, y1) = ink_box(&mut fonts, &grid, g);
        let box_w = span * cw;
        if left {
            assert!((0..=1).contains(&x0), "{name}: left edge at {x0}");
        } else {
            assert!(
                (box_w - 1..=box_w).contains(&x1),
                "{name}: right edge at {x1} of {box_w}"
            );
        }
        assert!(x0 >= 0 && x1 <= box_w, "{name}: {x0}..{x1} outside {box_w}");
        assert!(
            y0 <= 1 && y1 >= ch - 1 && y1 <= ch,
            "{name}: {y0}..{y1} vs cell height {ch}"
        );
    }
}

#[test]
fn rounded_and_slanted_separators_are_sprites() {
    let (mut fonts, grid) = system(11.0);
    for c in '\u{E0B4}'..='\u{E0BF}' {
        let g = at(&shape(&mut fonts, &grid, &[cell(c), cell(' ')]), 0);
        assert_eq!(g.key.font, FontId::SPRITE, "U+{:04X}", u32::from(c));
        assert!(!g.key.flags.contains(GlyphFlags::FIT));
    }
}

#[test]
fn constrained_icons_are_drawn_unhinted_whatever_the_hint_style() {
    // As in Ghostty, hinting a glyph that is then moved or stretched only shifts its edges.
    let boxes = |hint_style: HintStyle| {
        let (mut fonts, grid) = system_hinted(11.0, hint_style);
        ['\u{E0C0}', '\u{E0C2}', '\u{E0D2}', '\u{E0D4}', GEAR].map(|c| {
            let g = at(
                &shape(&mut fonts, &grid, &[cell(c), cell(' '), cell('x')]),
                0,
            );
            assert!(g.key.flags.contains(GlyphFlags::FIT));
            let e = fonts.glyph(&grid, g.key).expect("ink");
            (ink_box(&mut fonts, &grid, g), e.rect.w, e.rect.h)
        })
    };
    let unhinted = boxes(HintStyle::None);
    assert_eq!(boxes(HintStyle::Full), unhinted, "full hinting");
    assert_eq!(boxes(HintStyle::Slight), unhinted, "slight hinting");
}
