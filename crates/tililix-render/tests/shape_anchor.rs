//! Anchoring on the bundled fonts: emoji clusters, wide and combining cells, zero drift.

mod font_common;
mod shape_common;

use shape_common::{cell, row, Rig};
use tililix_render::font::features::available_features;
use tililix_render::font::shape::{CellInput, CellKind, ShapedGlyph};
use tililix_render::types::{FeatureSetting, FontStyle, GlyphFlags};

/// 👨‍👩‍👧 and ❤️ (VS16), both in the bundled Noto Color Emoji subset.
const FAMILY: [char; 5] = [
    '\u{1F468}',
    '\u{200D}',
    '\u{1F469}',
    '\u{200D}',
    '\u{1F467}',
];
const HEART: [char; 2] = ['\u{2764}', '\u{FE0F}'];
const E_ACUTE: [char; 2] = ['e', '\u{301}'];

/// A two-column grapheme cell and its spacer.
fn wide(grapheme: &[char]) -> [CellInput<'_>; 2] {
    [
        CellInput {
            c: grapheme[0],
            extra: Some(grapheme),
            kind: CellKind::Wide,
            ..cell(' ')
        },
        CellInput {
            kind: CellKind::Spacer,
            ..cell('\0')
        },
    ]
}

#[test]
fn a_zwj_family_is_one_colour_glyph_on_two_cells() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let a = rig.alone('a', FontStyle::Regular);
    let mut cells = wide(&FAMILY).to_vec();
    cells.push(cell('a'));
    let out = rig.shape(&cells, true);
    assert_eq!(out.len(), 2, "{out:?}");
    assert_eq!((out[0].cell, out[0].dx, out[0].dy), (0, 0, 0));
    assert_eq!(out[0].key.flags, GlyphFlags::COLOR | GlyphFlags::WIDE);
    assert_eq!((out[1].cell, out[1].key, out[1].dx), (2, a.key, 0));
}

#[test]
fn a_vs16_heart_is_a_colour_glyph() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let out = rig.shape(&wide(&HEART), true);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0].cell, 0);
    assert_eq!(out[0].key.flags, GlyphFlags::COLOR | GlyphFlags::WIDE);
}

#[test]
fn a_wide_cjk_cell_keeps_the_columns_after_it() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let (a, b) = (
        rig.alone('a', FontStyle::Regular),
        rig.alone('b', FontStyle::Regular),
    );
    let cells = [
        CellInput {
            kind: CellKind::Wide,
            ..cell('漢')
        },
        CellInput {
            kind: CellKind::Spacer,
            ..cell('\0')
        },
        cell('a'),
        cell('b'),
    ];
    let out = rig.shape(&cells, true);
    assert_eq!(out.len(), 3, "{out:?}");
    assert_eq!(out[0].cell, 0);
    assert!(out[0].key.flags.contains(GlyphFlags::WIDE));
    assert_eq!((out[1].cell, out[1].key, out[1].dx), (2, a.key, 0));
    assert_eq!((out[2].cell, out[2].key, out[2].dx), (3, b.key, 0));
}

#[test]
fn a_combining_mark_stays_on_its_cell() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let x = rig.alone('x', FontStyle::Regular);
    let cells = [
        CellInput {
            extra: Some(&E_ACUTE[..]),
            ..cell('e')
        },
        cell('x'),
    ];
    let out = rig.shape(&cells, true);
    let (on_e, rest): (Vec<ShapedGlyph>, Vec<ShapedGlyph>) = out.iter().partition(|g| g.cell == 0);
    assert!(!on_e.is_empty(), "{out:?}");
    assert_eq!(rest.len(), 1, "{out:?}");
    assert_eq!((rest[0].cell, rest[0].key, rest[0].dx), (1, x.key, 0));
}

/// A 200-column ligature line at four scales: every glyph sits exactly on its cell
/// (x = cell × cell width + 0), one inked glyph per cell at most, the last on column 199.
#[test]
fn shape_zero_drift() {
    let line: String = "a->b != c ==> d <= e;".chars().cycle().take(200).collect();
    assert_eq!(line.chars().last(), Some('='));
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut rig = Rig::new("Fira Code", scale);
        let out = rig.shape(&row(&line), true);
        let drifted: Vec<&ShapedGlyph> = out.iter().filter(|g| g.dx != 0 || g.dy != 0).collect();
        assert!(drifted.is_empty(), "scale {scale}: {drifted:?}");
        assert!(
            out.windows(2).all(|w| w[0].cell < w[1].cell),
            "scale {scale}: column order"
        );
        assert_eq!(out.last().map(|g| g.cell), Some(199), "scale {scale}");
    }
}

/// Every switch the profile editor offers keeps each glyph on its cell: a feature that moved
/// glyphs would break the grid, whatever it substitutes.
#[test]
fn offered_switches_keep_glyphs_on_their_cells() {
    let sample = "0O1l 1/2 x^2 r a g i j y @ & $ % *~ -> != == <= >= www fi {}[] 2026";
    for family in ["Fira Code", "Cascadia Code", "Fira Mono"] {
        let mut rig = Rig::new(family, 1.0);
        let offered = available_features(&rig.ctx, family);
        assert!(!offered.is_empty(), "{family}");
        for feature in offered {
            let user = [FeatureSetting {
                tag: feature.tag,
                on: true,
            }];
            let present = rig.present.clone();
            let id = rig.features.intern(&user, true, &present);
            let mut out = Vec::new();
            rig.shaper.shape_row(
                &rig.ctx,
                &mut rig.fonts,
                &rig.faces,
                rig.features.get(id),
                &row(sample),
                &mut out,
            );
            let drifted: Vec<&ShapedGlyph> =
                out.iter().filter(|g| g.dx != 0 || g.dy != 0).collect();
            assert!(
                drifted.is_empty(),
                "{family} {}: {drifted:?}",
                String::from_utf8_lossy(&feature.tag)
            );
        }
    }
}
