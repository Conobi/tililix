//! Run shaping on the bundled fonts: ligatures, run breaks, sprites, colour flags.

mod font_common;
mod shape_common;

use shape_common::{pairs, row, Rig};
use tililix_render::font::shape::ShapedGlyph;
use tililix_render::types::{FontId, FontStyle, GlyphFlags, GlyphKey};

/// The cmap glyph of each scalar of `text`, shaped alone.
fn cmap(rig: &mut Rig, text: &str) -> Vec<u32> {
    text.chars()
        .map(|c| rig.alone(c, FontStyle::Regular).key.glyph)
        .collect()
}

/// `text` ligates: some glyph was substituted, at most one glyph per cell, none shifted.
fn assert_ligated(rig: &mut Rig, text: &str) -> Vec<ShapedGlyph> {
    let cmap = cmap(rig, text);
    let out = rig.shape(&row(text), true);
    let ids: Vec<u32> = out.iter().map(|g| g.key.glyph).collect();
    assert_ne!(ids, cmap, "{text:?} came back as its cmap glyphs");
    assert!(
        out.len() <= cmap.len(),
        "{text:?} has more glyphs than cells: {out:?}"
    );
    assert!(
        out.iter().all(|g| (g.dx, g.dy) == (0, 0)),
        "{text:?} drifted: {out:?}"
    );
    out
}

/// `text` ligates into one inked glyph on cell `at`, none of the run's cmap glyphs.
fn assert_one_glyph(rig: &mut Rig, text: &str, at: u16) {
    let cmap = cmap(rig, text);
    let out = assert_ligated(rig, text);
    assert_eq!(
        out.len(),
        1,
        "{text:?} should be one inked ligature glyph: {out:?}"
    );
    assert_eq!(out[0].cell, at, "{text:?} anchor cell: {out:?}");
    assert!(
        !cmap.contains(&out[0].key.glyph),
        "{text:?} kept a cmap glyph"
    );
}

/// `text` ligates as per-cell contextual alternates: one substituted glyph on every cell.
fn assert_per_cell(rig: &mut Rig, text: &str) {
    let cmap = cmap(rig, text);
    let out = assert_ligated(rig, text);
    let cells: Vec<u16> = out.iter().map(|g| g.cell).collect();
    let expected: Vec<u16> = (0..cmap.len())
        .map(|i| u16::try_from(i).expect("short text"))
        .collect();
    assert_eq!(cells, expected, "{text:?} one glyph per cell: {out:?}");
    assert!(
        out.iter().zip(&cmap).all(|(g, &id)| g.key.glyph != id),
        "{text:?} every cell substituted: {out:?} vs {cmap:?}"
    );
}

/// Fira Code: `!=` and `<=` are one glyph on the last cell (it bleeds left); arrows are one
/// alternate glyph per cell.
#[test]
fn fira_code_ligatures_sit_on_their_last_cell() {
    let mut rig = Rig::new("Fira Code", 1.0);
    assert_one_glyph(&mut rig, "!=", 1);
    assert_one_glyph(&mut rig, "<=", 1);
    assert_per_cell(&mut rig, "->");
    assert_per_cell(&mut rig, "==>");
}

/// Cascadia Code: `!=` and `<=` are one glyph on the first cell (it bleeds right); arrows are
/// one alternate glyph per cell.
#[test]
fn cascadia_code_ligatures_sit_on_their_first_cell() {
    let mut rig = Rig::new("Cascadia Code", 1.0);
    assert_one_glyph(&mut rig, "!=", 0);
    assert_one_glyph(&mut rig, "<=", 0);
    assert_per_cell(&mut rig, "->");
    assert_per_cell(&mut rig, "==>");
}

#[test]
fn ligatures_off_gives_the_cmap_glyphs() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let (minus, greater) = (
        rig.alone('-', FontStyle::Regular),
        rig.alone('>', FontStyle::Regular),
    );
    assert_eq!(
        pairs(&rig.shape(&row("->"), false)),
        [(0, minus.key.glyph), (1, greater.key.glyph)]
    );
}

/// The no-ligature control font: its GSUB lists `calt`/`dlig`, yet it substitutes nothing.
#[test]
fn fira_mono_forms_no_ligatures() {
    let mut rig = Rig::new("Fira Mono", 1.0);
    for text in ["->", "!=", "==>", "==", "<="] {
        let cmap = cmap(&mut rig, text);
        assert_eq!(
            pairs(&rig.shape(&row(text), true))
                .into_iter()
                .map(|(_, id)| id)
                .collect::<Vec<_>>(),
            cmap,
            "{text:?}"
        );
    }
}

#[test]
fn the_cursor_cell_unligates_its_run() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let (minus, greater) = (
        rig.alone('-', FontStyle::Regular),
        rig.alone('>', FontStyle::Regular),
    );
    let mut cells = row("->");
    cells[1].is_cursor = true;
    assert_eq!(
        pairs(&rig.shape(&cells, true)),
        [(0, minus.key.glyph), (1, greater.key.glyph)]
    );
}

#[test]
fn text_after_the_cursor_ligates_again() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let (minus, greater) = (
        rig.alone('-', FontStyle::Regular),
        rig.alone('>', FontStyle::Regular),
    );
    let mut cells = row("-> ->");
    cells[0].is_cursor = true;
    let out = rig.shape(&cells, true);
    assert_eq!(
        pairs(&out[..2]),
        [(0, minus.key.glyph), (1, greater.key.glyph)]
    );
    let after: Vec<(u16, u32)> = pairs(&out[2..]);
    assert_eq!(
        after.iter().map(|&(cell, _)| cell).collect::<Vec<_>>(),
        [3, 4],
        "{out:?}"
    );
    assert_ne!(
        after,
        [(3, minus.key.glyph), (4, greater.key.glyph)],
        "the second arrow ligates"
    );
    assert!(out.iter().all(|g| (g.dx, g.dy) == (0, 0)), "{out:?}");
}

#[test]
fn fi_fl_st_never_ligate() {
    let mut rig = Rig::new("Fira Code", 1.0);
    for pair in ["fi", "fl", "st"] {
        let expected: Vec<(u16, u32)> = pair
            .chars()
            .enumerate()
            .map(|(i, c)| (i as u16, rig.alone(c, FontStyle::Regular).key.glyph))
            .collect();
        assert_eq!(pairs(&rig.shape(&row(pair), true)), expected, "{pair}");
    }
}

#[test]
fn an_fg_change_splits_a_ligature() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let (minus, greater) = (
        rig.alone('-', FontStyle::Regular),
        rig.alone('>', FontStyle::Regular),
    );
    let mut cells = row("->");
    cells[1].fg = [255, 64, 64, 255];
    assert_eq!(
        pairs(&rig.shape(&cells, true)),
        [(0, minus.key.glyph), (1, greater.key.glyph)]
    );
}

#[test]
fn a_bold_change_splits_a_ligature_and_uses_the_bold_face() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let minus = rig.alone('-', FontStyle::Regular);
    let bold_greater = rig.alone('>', FontStyle::Bold);
    assert_ne!(
        minus.key.font, bold_greater.key.font,
        "bold is its own font"
    );
    let mut cells = row("->");
    cells[1].style = FontStyle::Bold;
    let keys: Vec<GlyphKey> = rig.shape(&cells, true).iter().map(|g| g.key).collect();
    assert_eq!(keys, [minus.key, bold_greater.key]);
}

#[test]
fn sprite_cells_bypass_the_font() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let (a, b) = (
        rig.alone('a', FontStyle::Regular),
        rig.alone('b', FontStyle::Regular),
    );
    let out = rig.shape(&row("a\u{2500}b"), true);
    assert_eq!(out.len(), 3, "{out:?}");
    assert_eq!((out[0].cell, out[0].key), (0, a.key));
    assert_eq!(
        out[1],
        ShapedGlyph {
            cell: 1,
            key: GlyphKey {
                font: FontId::SPRITE,
                glyph: 0x2500,
                flags: GlyphFlags::empty(),
                constraint: 0,
            },
            dx: 0,
            dy: 0
        }
    );
    assert_eq!((out[2].cell, out[2].key), (2, b.key));
}

#[test]
fn text_glyphs_carry_no_colour_flag() {
    let mut rig = Rig::new("Fira Code", 1.0);
    assert!(rig
        .shape(&row("a->b"), true)
        .iter()
        .all(|g| g.key.flags.is_empty()));
}

/// Coding ligatures never span a blank, so breaking runs at blanks changes no glyph.
#[test]
fn breaking_at_blanks_keeps_the_glyphs() {
    const TEXTS: [&str; 5] = [
        "fn main() -> Result<(), Error> { let x = a != b && c >= d; }",
        "    if left <= right || x == y { return xs.iter().map(|v| v * 2) }",
        "drwxr-xr-x  2 user user  4096 Oct  8 12:00 src",
        "error[E0599]: no method named `foo` found for struct `Bar` in the current scope",
        "a  ==>  b  <=>  c   www  ---  ...  /* */  <!-- -->",
    ];
    for family in ["Fira Code", "Cascadia Code"] {
        let mut rig = Rig::new(family, 1.0);
        for text in TEXTS {
            rig.shaper.set_break_at_blanks(false);
            let joined = rig.shape(&row(text), true);
            rig.shaper.set_break_at_blanks(true);
            let split = rig.shape(&row(text), true);
            assert_eq!(joined, split, "{family}: {text}");
        }
    }
}
