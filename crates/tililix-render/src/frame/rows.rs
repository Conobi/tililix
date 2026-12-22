//! Per-row instance state: background runs, shaping input, anchored glyph quads and
//! decorations. Device px relative to the grid origin.

use std::mem::size_of;

use crate::compat::{Cell, CellFlags, Underline};

use super::colors::CellColors;
use crate::font::raster::PAD;
use crate::font::shape::{CellInput, CellKind, ShapedGlyph};
use crate::font::sprite::underline_glyph;
use crate::gl::instances::{glyph_flags, BgInstance, GlyphInstance};
use crate::types::{AtlasFormat, CellMetrics, FontId, FontStyle, GlyphEntry, GlyphFlags, GlyphKey};

/// `glyph_cells` entry of a decoration quad (not redrawn by the block cursor).
pub(super) const DECORATION: u16 = u16::MAX;

/// One viewport row's instances, kept between frames and rebuilt only when the row, the
/// cursor in it, or a frame-wide input changes.
#[derive(Debug, Default)]
pub(super) struct RowState {
    pub bg: Vec<BgInstance>,
    pub glyphs: Vec<GlyphInstance>,
    /// Column each `glyphs` entry is anchored to, or `DECORATION`.
    pub glyph_cells: Vec<u16>,
    /// Per cell: the first cell of the glyph cluster covering it (see `anchor_clusters`).
    pub anchors: Vec<u16>,
}

impl RowState {
    /// Empties the row, keeping capacity for the rebuild.
    pub(super) fn clear(&mut self) {
        self.bg.clear();
        self.glyphs.clear();
        self.glyph_cells.clear();
        self.anchors.clear();
    }

    /// Heap bytes held (capacity, not length).
    pub(super) fn bytes(&self) -> u64 {
        (self.bg.capacity() * size_of::<BgInstance>()
            + self.glyphs.capacity() * size_of::<GlyphInstance>()
            + self.glyph_cells.capacity() * size_of::<u16>()
            + self.anchors.capacity() * size_of::<u16>()) as u64
    }

    /// Appends `glyph`, anchored to column `cell` (or `DECORATION`).
    pub(super) fn push(&mut self, glyph: GlyphInstance, cell: u16) {
        self.glyphs.push(glyph);
        self.glyph_cells.push(cell);
    }
}

/// An untextured quad; positions and sizes saturate rather than wrap on absurd grids.
pub(super) fn solid(x: i32, y: i32, w: u32, h: u32, color: [u8; 4]) -> GlyphInstance {
    GlyphInstance {
        x: sat_i16(x),
        y: sat_i16(y),
        w: sat_u16(u64::from(w)),
        h: sat_u16(u64::from(h)),
        atlas_x: 0,
        atlas_y: 0,
        color,
        bg: [0; 4],
        flags: glyph_flags::SOLID,
        _pad: [0; 3],
        cell: [0; 2],
    }
}

/// `glyph` moved by the letter shift of cell (`col`, `row`).
pub(super) fn anchored(glyph: GlyphInstance, col: usize, row: usize) -> GlyphInstance {
    GlyphInstance {
        cell: [sat_u16(col as u64), sat_u16(row as u64)],
        ..glyph
    }
}

/// The cell whose shift moves a cursor on `col`: its own, or the first half of the wide
/// character whose second half it is.
pub(super) fn lead_col(cells: &[Cell], col: usize) -> usize {
    match cells.get(col) {
        Some(cell) if col > 0 && cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) => col - 1,
        _ => col,
    }
}

/// Whether `cell` draws no glyph and no line: concealed (SGR 8) or a Kitty image placeholder.
pub(super) fn hides_glyph(cell: &Cell) -> bool {
    cell.attrs.invisible || cell.is_image_placeholder()
}

/// Fills `state.anchors` and moves every quad of the row onto its cell's anchor, so a glyph
/// cluster moves as one piece. A wide character's second half belongs to its first cell.
/// Pango reports ligatures as one-cell clusters, so they are found from ink:
/// - a text cell that drew no ink of its own is a ligature part (Fira Code inks `==>` from its
///   last cell, Cascadia Code `->` from its first): it joins an inked glyph whose ink covers
///   its centre, through a run of such cells next to that glyph's cell;
/// - two upright inked neighbours whose ink (the atlas quad less its border) both crosses
///   their shared edge are halves of one ligature (Fira Code's `=>`, `__`). Italic cells are
///   left out: slanted letters reach both ways without being ligatures.
///
/// An overhang into an inked or blank neighbour (`f` reaching over `i`) joins nothing. Run
/// after every quad of the row is pushed; `ink` is scratch (per cell, its ink's x extent).
pub(super) fn anchor_clusters(
    cells: &[Cell],
    m: &CellMetrics,
    ink: &mut Vec<Option<(i64, i64)>>,
    state: &mut RowState,
) {
    let n = cells.len();
    let atlas = |g: &GlyphInstance| g.flags & glyph_flags::SOLID == 0;
    // Atlas quads carry a transparent border; ink starts inside it.
    let pad = PAD as i64;
    let extent = |g: &GlyphInstance| {
        let (left, right) = (i64::from(g.x), i64::from(g.x) + i64::from(g.w));
        (left + pad, (right - pad).max(left + pad))
    };
    ink.clear();
    ink.resize(n, None);
    for (g, &cell) in state.glyphs.iter().zip(&state.glyph_cells) {
        if let (true, Some(slot)) = (atlas(g), ink.get_mut(usize::from(cell))) {
            let (left, right) = extent(g);
            *slot = Some(slot.map_or((left, right), |(l, r)| (l.min(left), r.max(right))));
        }
    }
    let spacer = |c: usize| cells[c].flags.contains(CellFlags::WIDE_CHAR_SPACER);
    let part = |c: usize| {
        cells[c].has_text() && !cells[c].is_image_placeholder() && !spacer(c) && ink[c].is_none()
    };
    let centre = |c: usize| i64::from(cell_x(c, m)) + i64::from(m.width / 2);
    let anchors = &mut state.anchors;
    anchors.clear();
    anchors.extend((0..n).map(|c| sat_u16(c as u64)));
    for (g, &cell) in state.glyphs.iter().zip(&state.glyph_cells) {
        let c = usize::from(cell);
        if !atlas(g) || c >= n {
            continue;
        }
        let (left, right) = extent(g);
        let mut first = c;
        while first > 0 && part(first - 1) && centre(first - 1) >= left {
            first -= 1;
        }
        let mut last = c;
        while last + 1 < n && part(last + 1) && centre(last + 1) < right {
            last += 1;
        }
        let anchor = anchors[first];
        for a in &mut anchors[first..=last] {
            *a = (*a).min(anchor);
        }
    }
    for c in 1..n {
        let edge = i64::from(cell_x(c, m));
        let upright = !cells[c - 1].attrs.italic && !cells[c].attrs.italic;
        let halves = match (ink[c - 1], ink[c]) {
            (Some((_, right)), Some((left, _))) => upright && right > edge && left < edge,
            _ => false,
        };
        if spacer(c) || (halves && !spacer(c - 1)) {
            anchors[c] = anchors[c].min(anchors[c - 1]);
        }
        anchors[c] = anchors[usize::from(anchors[c])];
    }
    for g in &mut state.glyphs {
        if let Some(&anchor) = anchors.get(usize::from(g.cell[0])) {
            g.cell[0] = anchor;
        }
    }
}

/// Left edge of column `col`.
pub(super) fn cell_x(col: usize, m: &CellMetrics) -> i32 {
    px(col, m.width)
}

/// Top edge of row `row`.
pub(super) fn cell_y(row: usize, m: &CellMetrics) -> i32 {
    px(row, m.height)
}

/// Run-length merges equal explicit backgrounds; default-bg cells emit nothing.
pub(super) fn backgrounds(row: usize, colors: &[CellColors], out: &mut Vec<BgInstance>) {
    let row = sat_u16(row as u64);
    let mut col = 0;
    while col < colors.len() {
        let Some(color) = colors[col].bg else {
            col += 1;
            continue;
        };
        let start = col;
        while col < colors.len() && colors[col].bg == Some(color) {
            col += 1;
        }
        out.push(BgInstance {
            col: sat_u16(start as u64),
            row,
            span: sat_u16((col - start) as u64),
            _pad: 0,
            color,
        });
    }
}

/// Replaces `out` with one shaping input per cell; a concealed cell shapes as a blank. The
/// cursor cell is marked whatever its visibility, so blinking never changes the runs.
pub(super) fn cell_inputs<'a>(
    cells: &'a [Cell],
    colors: &[CellColors],
    cursor_col: Option<usize>,
    out: &mut Vec<CellInput<'a>>,
) {
    out.clear();
    out.extend(
        cells
            .iter()
            .zip(colors)
            .enumerate()
            .map(|(col, (cell, colors))| CellInput {
                c: if hides_glyph(cell) { ' ' } else { cell.c },
                extra: cell
                    .extra
                    .as_deref()
                    .map(Vec::as_slice)
                    .filter(|_| !hides_glyph(cell) && cell.flags.contains(CellFlags::HAS_EXTRA)),
                kind: if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                    CellKind::Spacer
                } else if cell.flags.contains(CellFlags::WIDE_CHAR) {
                    CellKind::Wide
                } else {
                    CellKind::Narrow
                },
                style: FontStyle::from_attrs(cell.attrs.bold, cell.attrs.italic),
                fg: colors.fg,
                is_cursor: cursor_col == Some(col),
            }),
    );
}

/// Appends one atlas quad per inked glyph: x = cell left + dx + bitmap left, y = baseline +
/// dy + bitmap top, coloured by the anchoring cell and carrying what lies under that cell.
/// Glyphs with no entry, no ink or a cell outside the row are dropped.
pub(super) fn place_glyphs(
    row: usize,
    shaped: &[ShapedGlyph],
    colors: &[CellColors],
    m: &CellMetrics,
    lookup: &mut dyn FnMut(GlyphKey) -> Option<GlyphEntry>,
    out: &mut RowState,
) {
    let baseline = cell_y(row, m).saturating_add(i32::try_from(m.baseline).unwrap_or(i32::MAX));
    for g in shaped {
        let Some(cell) = colors.get(usize::from(g.cell)) else {
            continue;
        };
        let Some(e) = lookup(g.key) else { continue };
        if e.rect.w == 0 || e.rect.h == 0 {
            continue;
        }
        let x = cell_x(usize::from(g.cell), m)
            .saturating_add(i32::from(g.dx))
            .saturating_add(i32::from(e.left));
        let y = baseline
            .saturating_add(i32::from(g.dy))
            .saturating_add(i32::from(e.top));
        let flags = if e.format == AtlasFormat::Rgba8 {
            glyph_flags::COLOR_ATLAS
        } else {
            0
        };
        out.push(
            GlyphInstance {
                x: sat_i16(x),
                y: sat_i16(y),
                w: e.rect.w,
                h: e.rect.h,
                atlas_x: e.rect.x,
                atlas_y: e.rect.y,
                color: cell.fg,
                bg: cell.under,
                flags,
                _pad: [0; 3],
                cell: [g.cell, sat_u16(row as u64)],
            },
            g.cell,
        );
    }
}

/// A per-cell solid line drawn from the cell metrics: a single underline in the cell's
/// underline colour, a strikethrough in its fg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decoration {
    Underline,
    Strikethrough,
}

/// Columns a cell covers: 2 for a wide character, else 1.
pub(super) fn span(cell: &Cell) -> u32 {
    if cell.flags.contains(CellFlags::WIDE_CHAR) {
        2
    } else {
        1
    }
}

/// Appends one quad per decorated cell (blank cells included, spacers and concealed cells
/// skipped); `Underline` covers single underlines only (see `patterned_underlines`). Never
/// breaks a shaping run: decorations are separate quads.
pub(super) fn decorations(
    row: usize,
    cells: &[Cell],
    colors: &[CellColors],
    m: &CellMetrics,
    which: Decoration,
    out: &mut RowState,
) {
    let (position, thickness) = match which {
        Decoration::Underline => (m.underline_position, m.underline_thickness),
        Decoration::Strikethrough => (m.strikethrough_position, m.strikethrough_thickness),
    };
    let y = cell_y(row, m).saturating_add(i32::try_from(position).unwrap_or(i32::MAX));
    for (col, (cell, c)) in cells.iter().zip(colors).enumerate() {
        let (on, color) = match which {
            Decoration::Underline => (cell.attrs.underline == Underline::Single, c.underline),
            Decoration::Strikethrough => (cell.attrs.strikethrough, c.fg),
        };
        if on && !hides_glyph(cell) && !cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            let width = span(cell).saturating_mul(m.width);
            out.push(
                anchored(solid(cell_x(col, m), y, width, thickness, color), col, row),
                DECORATION,
            );
        }
    }
}

/// Appends the double, curly, dotted and dashed underlines: one cell-wide sprite quad per
/// column a cell covers (the pattern repeats per column, so runs and wide cells join), in
/// the cell's underline colour, skipping the cells `decorations` skips.
pub(super) fn patterned_underlines(
    row: usize,
    cells: &[Cell],
    colors: &[CellColors],
    m: &CellMetrics,
    lookup: &mut dyn FnMut(GlyphKey) -> Option<GlyphEntry>,
    out: &mut RowState,
) {
    let baseline = cell_y(row, m).saturating_add(i32::try_from(m.baseline).unwrap_or(i32::MAX));
    for (col, (cell, c)) in cells.iter().zip(colors).enumerate() {
        if hides_glyph(cell) || cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            continue;
        }
        let Some(glyph) = underline_glyph(cell.attrs.underline) else {
            continue;
        };
        let key = GlyphKey {
            font: FontId::SPRITE,
            glyph,
            flags: GlyphFlags::empty(),
            constraint: 0,
        };
        let Some(e) = lookup(key).filter(|e| e.rect.w > 0 && e.rect.h > 0) else {
            continue;
        };
        let y = baseline.saturating_add(i32::from(e.top));
        for part in col..col + span(cell) as usize {
            let x = cell_x(part, m).saturating_add(i32::from(e.left));
            let quad = GlyphInstance {
                x: sat_i16(x),
                y: sat_i16(y),
                w: e.rect.w,
                h: e.rect.h,
                atlas_x: e.rect.x,
                atlas_y: e.rect.y,
                color: c.underline,
                bg: c.under,
                flags: 0,
                _pad: [0; 3],
                cell: [0; 2],
            };
            out.push(anchored(quad, part, row), DECORATION);
        }
    }
}

/// Unfocused panes past the redaction threshold: one block per text cell in its fg (concealed
/// cells excepted), no glyph.
pub(super) fn redacted_blocks(
    row: usize,
    cells: &[Cell],
    colors: &[CellColors],
    m: &CellMetrics,
    out: &mut RowState,
) {
    for (col, (cell, c)) in cells.iter().zip(colors).enumerate() {
        if cell.has_text()
            && !hides_glyph(cell)
            && !cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
        {
            let width = span(cell).saturating_mul(m.width);
            let block = solid(cell_x(col, m), cell_y(row, m), width, m.height, c.fg);
            out.push(anchored(block, col, row), sat_u16(col as u64));
        }
    }
}

fn px(n: usize, unit: u32) -> i32 {
    i32::try_from((n as u64).saturating_mul(u64::from(unit))).unwrap_or(i32::MAX)
}

/// Clamps to the i16 range instead of wrapping.
pub(super) fn sat_i16(v: i32) -> i16 {
    v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// Clamps to the u16 range instead of wrapping.
pub(super) fn sat_u16(v: u64) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::frame) const M: CellMetrics = CellMetrics {
        width: 10,
        height: 20,
        baseline: 16,
        underline_position: 18,
        underline_thickness: 1,
        strikethrough_position: 10,
        strikethrough_thickness: 2,
    };
    pub(in crate::frame) const W: [u8; 4] = [255; 4];
    pub(in crate::frame) const R: [u8; 4] = [255, 0, 0, 255];
    pub(in crate::frame) const B: [u8; 4] = [0, 0, 255, 255];

    pub(in crate::frame) fn cc(fg: [u8; 4], bg: Option<[u8; 4]>) -> CellColors {
        CellColors {
            fg,
            underline: fg,
            bg,
            plain_bg: [0, 0, 0],
            under: bg.unwrap_or([9, 9, 9, 255]),
        }
    }

    #[test]
    fn equal_backgrounds_merge_into_runs() {
        let colors = [
            cc(W, None),
            cc(W, Some(R)),
            cc(W, Some(R)),
            cc(W, Some(B)),
            cc(W, None),
            cc(W, Some(R)),
        ];
        let mut out = Vec::new();
        backgrounds(3, &colors, &mut out);
        assert_eq!(
            out,
            vec![
                BgInstance {
                    col: 1,
                    row: 3,
                    span: 2,
                    _pad: 0,
                    color: R
                },
                BgInstance {
                    col: 3,
                    row: 3,
                    span: 1,
                    _pad: 0,
                    color: B
                },
                BgInstance {
                    col: 5,
                    row: 3,
                    span: 1,
                    _pad: 0,
                    color: R
                },
            ]
        );
    }

    #[test]
    fn solid_quads_saturate_instead_of_wrapping() {
        let g = solid(40_000, -40_000, 70_000, 5, W);
        assert_eq!((g.x, g.y, g.w, g.h), (i16::MAX, i16::MIN, u16::MAX, 5));
        assert_eq!(g.flags, glyph_flags::SOLID);
    }

    #[test]
    fn row_state_bytes_count_capacity() {
        let mut s = RowState::default();
        assert_eq!(s.bytes(), 0);
        s.bg.reserve_exact(4);
        assert!(s.bytes() >= 4 * std::mem::size_of::<BgInstance>() as u64);
        s.clear();
        assert!(
            s.bytes() > 0,
            "clear keeps the capacity for the next rebuild"
        );
    }

    use crate::compat::CellAttributes;
    use std::sync::Arc;

    pub(in crate::frame) fn vt_cell(c: char, flags: CellFlags) -> Cell {
        Cell {
            c,
            flags,
            attrs: CellAttributes::default(),
            extra: None,
        }
    }

    #[test]
    fn cell_inputs_carry_kind_style_colour_and_cursor() {
        let mut wide = vt_cell('漢', CellFlags::WIDE_CHAR);
        wide.attrs.bold = true;
        let mut italic = vt_cell('x', CellFlags::empty());
        italic.attrs.italic = true;
        let cells = [
            Cell {
                extra: Some(Arc::new(vec!['e', '\u{301}'])),
                ..vt_cell('e', CellFlags::HAS_EXTRA)
            },
            wide,
            vt_cell('\0', CellFlags::WIDE_CHAR_SPACER),
            italic,
        ];
        let colors = [cc(R, None), cc(W, None), cc(W, None), cc(B, None)];
        let mut out = Vec::new();
        cell_inputs(&cells, &colors, Some(3), &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].extra, Some(&['e', '\u{301}'][..]));
        assert_eq!((out[0].kind, out[0].fg), (CellKind::Narrow, R));
        assert_eq!(
            (out[1].kind, out[1].style),
            (CellKind::Wide, FontStyle::Bold)
        );
        assert_eq!(out[2].kind, CellKind::Spacer);
        assert_eq!(out[3].style, FontStyle::Italic);
        assert_eq!(
            out.iter().map(|i| i.is_cursor).collect::<Vec<_>>(),
            [false, false, false, true]
        );
    }

    #[test]
    fn extra_without_its_flag_is_ignored() {
        let cells = [Cell {
            extra: Some(Arc::new(vec!['a', 'b'])),
            ..vt_cell('a', CellFlags::empty())
        }];
        let mut out = Vec::new();
        cell_inputs(&cells, &[cc(W, None)], None, &mut out);
        assert_eq!(out[0].extra, None);
    }

    use crate::types::{AtlasRect, FontId, GlyphFlags};

    fn key(glyph: u32) -> GlyphKey {
        GlyphKey {
            font: FontId(0),
            glyph,
            flags: GlyphFlags::empty(),
            constraint: 0,
        }
    }

    fn entry(format: AtlasFormat) -> GlyphEntry {
        GlyphEntry {
            rect: AtlasRect {
                x: 5,
                y: 6,
                w: 7,
                h: 9,
            },
            left: 1,
            top: -12,
            format,
        }
    }

    #[test]
    fn glyphs_are_anchored_to_their_cell() {
        let shaped = [ShapedGlyph {
            cell: 2,
            key: key(42),
            dx: 3,
            dy: -1,
        }];
        let colors = [cc(W, None), cc(W, None), cc(R, Some(B))];
        let mut s = RowState::default();
        place_glyphs(
            1,
            &shaped,
            &colors,
            &M,
            &mut |_| Some(entry(AtlasFormat::R8)),
            &mut s,
        );
        let expected = GlyphInstance {
            x: 24,
            y: 23,
            w: 7,
            h: 9,
            atlas_x: 5,
            atlas_y: 6,
            color: R,
            bg: B,
            flags: 0,
            _pad: [0; 3],
            cell: [2, 1],
        };
        assert_eq!(s.glyphs, vec![expected]);
        assert_eq!(s.glyph_cells, vec![2]);
    }

    #[test]
    fn colour_glyphs_sample_the_rgba_atlas() {
        let shaped = [ShapedGlyph {
            cell: 0,
            key: key(7),
            dx: 0,
            dy: 0,
        }];
        let mut s = RowState::default();
        place_glyphs(
            0,
            &shaped,
            &[cc(W, None)],
            &M,
            &mut |_| Some(entry(AtlasFormat::Rgba8)),
            &mut s,
        );
        assert_eq!(s.glyphs[0].flags, glyph_flags::COLOR_ATLAS);
    }

    #[test]
    fn glyphs_without_ink_entry_or_cell_emit_nothing() {
        let shaped = [
            ShapedGlyph {
                cell: 0,
                key: key(1),
                dx: 0,
                dy: 0,
            },
            ShapedGlyph {
                cell: 0,
                key: key(2),
                dx: 0,
                dy: 0,
            },
            ShapedGlyph {
                cell: 9,
                key: key(3),
                dx: 0,
                dy: 0,
            },
        ];
        let mut lookup = |k: GlyphKey| match k.glyph {
            1 => None,
            2 => Some(GlyphEntry {
                rect: AtlasRect::default(),
                ..entry(AtlasFormat::R8)
            }),
            _ => Some(entry(AtlasFormat::R8)),
        };
        let mut s = RowState::default();
        place_glyphs(0, &shaped, &[cc(W, None)], &M, &mut lookup, &mut s);
        assert!(s.glyphs.is_empty());
    }

    #[test]
    fn decorations_use_the_metrics_and_span_wide_cells() {
        let mut a = vt_cell('a', CellFlags::empty());
        a.attrs.underline = Underline::Single;
        let mut wide = vt_cell('漢', CellFlags::WIDE_CHAR);
        wide.attrs.underline = Underline::Single;
        wide.attrs.strikethrough = true;
        let mut spacer = vt_cell('\0', CellFlags::WIDE_CHAR_SPACER);
        spacer.attrs.underline = Underline::Single;
        let mut blank = vt_cell(' ', CellFlags::empty());
        blank.attrs.underline = Underline::Single;
        let cells = [a, wide, spacer, blank];
        let colors = [cc(R, None), cc(W, None), cc(W, None), cc(W, None)];
        let mut s = RowState::default();
        decorations(1, &cells, &colors, &M, Decoration::Underline, &mut s);
        assert_eq!(
            s.glyphs,
            vec![
                anchored(solid(0, 38, 10, 1, R), 0, 1),
                anchored(solid(10, 38, 20, 1, W), 1, 1),
                anchored(solid(30, 38, 10, 1, W), 3, 1)
            ]
        );
        assert_eq!(s.glyph_cells, vec![DECORATION; 3]);
        s.clear();
        decorations(1, &cells, &colors, &M, Decoration::Strikethrough, &mut s);
        assert_eq!(s.glyphs, vec![anchored(solid(10, 30, 20, 2, W), 1, 1)]);
    }

    #[test]
    fn a_coloured_single_underline_takes_the_underline_colour() {
        let mut a = vt_cell('a', CellFlags::empty());
        a.attrs.underline = Underline::Single;
        a.attrs.strikethrough = true;
        let colors = [CellColors {
            underline: B,
            ..cc(R, None)
        }];
        let mut s = RowState::default();
        decorations(0, &[a.clone()], &colors, &M, Decoration::Underline, &mut s);
        decorations(0, &[a], &colors, &M, Decoration::Strikethrough, &mut s);
        assert_eq!(
            s.glyphs.iter().map(|g| g.color).collect::<Vec<_>>(),
            vec![B, R],
            "underline in its colour, strikethrough in the fg"
        );
    }

    /// Patterned underlines are sprite quads, one per covered column, in the underline colour;
    /// single and absent underlines are not looked up.
    #[test]
    fn patterned_underlines_tile_one_sprite_per_column() {
        let mut dotted = vt_cell('a', CellFlags::empty());
        dotted.attrs.underline = Underline::Dotted;
        let mut wide = vt_cell('漢', CellFlags::WIDE_CHAR);
        wide.attrs.underline = Underline::Curly;
        let mut spacer = vt_cell('\0', CellFlags::WIDE_CHAR_SPACER);
        spacer.attrs.underline = Underline::Curly;
        let mut single = vt_cell('b', CellFlags::empty());
        single.attrs.underline = Underline::Single;
        let cells = [
            dotted,
            wide,
            spacer,
            single,
            vt_cell('c', CellFlags::empty()),
        ];
        let under = |fg| CellColors {
            underline: B,
            ..cc(fg, None)
        };
        let colors = [under(W), under(R), under(R), under(W), under(W)];
        let mut keys = Vec::new();
        let mut lookup = |k: GlyphKey| {
            keys.push(k);
            Some(GlyphEntry {
                left: 0,
                top: -16,
                ..entry(AtlasFormat::R8)
            })
        };
        let mut s = RowState::default();
        patterned_underlines(1, &cells, &colors, &M, &mut lookup, &mut s);
        let expected = |glyph| GlyphKey {
            font: FontId::SPRITE,
            glyph: underline_glyph(glyph).expect("patterned"),
            flags: GlyphFlags::empty(),
            constraint: 0,
        };
        assert_eq!(
            keys,
            vec![expected(Underline::Dotted), expected(Underline::Curly)]
        );
        let placed: Vec<_> = s
            .glyphs
            .iter()
            .map(|g| (g.x, g.y, g.color, g.cell))
            .collect();
        assert_eq!(
            placed,
            vec![(0, 20, B, [0, 1]), (10, 20, B, [1, 1]), (20, 20, B, [2, 1])]
        );
        assert_eq!(s.glyph_cells, vec![DECORATION; 3]);
    }

    #[test]
    fn redacted_rows_draw_blocks_for_text_cells_only() {
        let cells = [
            vt_cell('a', CellFlags::empty()),
            vt_cell(' ', CellFlags::empty()),
            vt_cell('漢', CellFlags::WIDE_CHAR),
            vt_cell('\0', CellFlags::WIDE_CHAR_SPACER),
        ];
        let colors = [cc(R, None), cc(W, None), cc(B, None), cc(B, None)];
        let mut s = RowState::default();
        redacted_blocks(0, &cells, &colors, &M, &mut s);
        assert_eq!(
            s.glyphs,
            vec![
                anchored(solid(0, 0, 10, 20, R), 0, 0),
                anchored(solid(20, 0, 20, 20, B), 2, 0)
            ]
        );
        assert_eq!(s.glyph_cells, vec![0, 2]);
    }

    #[test]
    fn concealed_cells_shape_as_blanks() {
        let mut hidden = Cell {
            extra: Some(Arc::new(vec!['e', '\u{301}'])),
            ..vt_cell('e', CellFlags::HAS_EXTRA)
        };
        hidden.attrs.invisible = true;
        let cells = [hidden];
        let mut out = Vec::new();
        cell_inputs(&cells, &[cc(W, None)], None, &mut out);
        assert_eq!((out[0].c, out[0].extra), (' ', None));
    }

    #[test]
    fn concealed_cells_get_no_decoration_and_no_redaction_block() {
        let mut hidden = vt_cell('a', CellFlags::empty());
        hidden.attrs.invisible = true;
        hidden.attrs.underline = Underline::Single;
        hidden.attrs.strikethrough = true;
        let mut curly = hidden.clone();
        curly.attrs.underline = Underline::Curly;
        let (cells, colors) = ([hidden, curly], [cc(W, Some(R)), cc(W, Some(R))]);
        let mut s = RowState::default();
        let mut lookup = |_| Some(entry(AtlasFormat::R8));
        patterned_underlines(0, &cells, &colors, &M, &mut lookup, &mut s);
        decorations(0, &cells, &colors, &M, Decoration::Underline, &mut s);
        decorations(0, &cells, &colors, &M, Decoration::Strikethrough, &mut s);
        redacted_blocks(0, &cells, &colors, &M, &mut s);
        assert!(s.glyphs.is_empty());
    }

    /// A Kitty placeholder cell shapes as a blank and draws no line, whatever colours (image
    /// id, placement id) and underline style its escape sequence set.
    #[test]
    fn image_placeholder_cells_shape_as_blanks_and_draw_nothing() {
        let mut cell = Cell {
            extra: Some(Arc::new(vec!['\u{10EEEE}', '\u{305}', '\u{305}'])),
            ..vt_cell('\u{10EEEE}', CellFlags::HAS_EXTRA)
        };
        cell.attrs.underline = Underline::Single;
        cell.attrs.strikethrough = true;
        let mut curly = cell.clone();
        curly.attrs.underline = Underline::Curly;
        let (cells, colors) = ([cell, curly], [cc(W, Some(R)), cc(W, Some(R))]);
        let mut out = Vec::new();
        cell_inputs(&cells, &colors, None, &mut out);
        assert_eq!((out[0].c, out[0].extra), (' ', None));
        let mut s = RowState::default();
        let mut lookup = |_| Some(entry(AtlasFormat::R8));
        patterned_underlines(0, &cells, &colors, &M, &mut lookup, &mut s);
        decorations(0, &cells, &colors, &M, Decoration::Underline, &mut s);
        decorations(0, &cells, &colors, &M, Decoration::Strikethrough, &mut s);
        redacted_blocks(0, &cells, &colors, &M, &mut s);
        assert!(s.glyphs.is_empty());
    }

    /// An inked atlas quad `w` px wide at `x` (ink plus the 1 px border), as `place_glyphs`
    /// emits it.
    fn ink(x: i16, w: u16) -> GlyphInstance {
        GlyphInstance {
            x,
            w,
            h: 5,
            ..GlyphInstance::default()
        }
    }

    /// Row 1 holding `quads` (each with its `glyph_cells` entry) after `anchor_clusters`:
    /// the per-cell anchors and each quad's anchor cell.
    fn clusters(
        cells: &[Cell],
        quads: &[(GlyphInstance, usize, u16)],
    ) -> (Vec<u16>, Vec<[u16; 2]>) {
        let mut s = RowState::default();
        for &(g, col, entry) in quads {
            s.push(anchored(g, col, 1), entry);
        }
        anchor_clusters(cells, &M, &mut Vec::new(), &mut s);
        (s.anchors.clone(), s.glyphs.iter().map(|g| g.cell).collect())
    }

    fn text(s: &str) -> Vec<Cell> {
        s.chars().map(|c| vt_cell(c, CellFlags::empty())).collect()
    }

    #[test]
    fn a_ligature_inked_from_its_last_cell_anchors_to_its_first() {
        let (anchors, quads) = clusters(&text("=>"), &[(ink(1, 18), 1, 1)]);
        assert_eq!((anchors, quads), (vec![0, 0], vec![[0, 1]]));
    }

    #[test]
    fn a_ligature_inked_from_its_first_cell_covers_the_next() {
        let (anchors, quads) = clusters(&text("=>"), &[(ink(1, 18), 0, 0)]);
        assert_eq!((anchors, quads), (vec![0, 0], vec![[0, 1]]));
    }

    #[test]
    fn an_overhang_joins_no_inked_or_blank_neighbour() {
        // `f` reaches into an inked `i`; `j` reaches back into a blank cell.
        let quads = [(ink(0, 16), 0, 0), (ink(12, 6), 1, 1), (ink(22, 10), 3, 3)];
        let (anchors, cells) = clusters(&text("fi j"), &quads);
        assert_eq!(anchors, vec![0, 1, 2, 3]);
        assert_eq!(cells, vec![[0, 1], [1, 1], [3, 1]]);
    }

    #[test]
    fn a_ligature_drawn_as_two_halves_reaching_across_anchors_to_its_first_cell() {
        // Fira Code's `=>`: each half inks its own cell and reaches into the other's.
        let quads = [(ink(1, 12), 0, 0), (ink(8, 13), 1, 1)];
        let (anchors, cells) = clusters(&text("=>"), &quads);
        assert_eq!((anchors, cells), (vec![0, 0], vec![[0, 1], [0, 1]]));
    }

    #[test]
    fn a_three_cell_ligature_in_halves_chains_to_its_first_cell() {
        let quads = [(ink(1, 12), 0, 0), (ink(8, 14), 1, 1), (ink(18, 9), 2, 2)];
        let (anchors, _) = clusters(&text("==>"), &quads);
        assert_eq!(anchors, vec![0, 0, 0]);
    }

    #[test]
    fn ink_short_of_a_cell_centre_leaves_it_alone() {
        let (anchors, _) = clusters(&text("=>"), &[(ink(7, 13), 1, 1)]);
        assert_eq!(anchors, vec![0, 1]);
    }

    #[test]
    fn a_wide_second_half_and_its_decorations_follow_the_first_half() {
        let cells = [
            vt_cell('漢', CellFlags::WIDE_CHAR),
            vt_cell('\0', CellFlags::WIDE_CHAR_SPACER),
            vt_cell('a', CellFlags::empty()),
        ];
        let quads = [
            (ink(0, 20), 0, 0),
            (solid(10, 18, 10, 1, W), 1, DECORATION),
            (ink(21, 8), 2, 2),
        ];
        let (anchors, cells) = clusters(&cells, &quads);
        assert_eq!(anchors, vec![0, 0, 2]);
        assert_eq!(cells, vec![[0, 1], [0, 1], [2, 1]]);
    }

    #[test]
    fn decorations_of_a_ligature_move_with_it() {
        let quads = [
            (solid(0, 18, 10, 1, W), 0, DECORATION),
            (ink(1, 18), 1, 1),
            (solid(10, 18, 10, 1, W), 1, DECORATION),
        ];
        let (_, cells) = clusters(&text("=>"), &quads);
        assert_eq!(cells, vec![[0, 1]; 3]);
    }

    #[test]
    fn the_lead_of_a_second_half_is_its_first_half() {
        let cells = [
            vt_cell('漢', CellFlags::WIDE_CHAR),
            vt_cell('\0', CellFlags::WIDE_CHAR_SPACER),
            vt_cell('a', CellFlags::empty()),
        ];
        assert_eq!([0, 1, 2, 7].map(|c| lead_col(&cells, c)), [0, 0, 2, 7]);
    }

    /// Bundled `family` at `points` (96 dpi, scale 1, ligatures on) shaping `row`, italic or
    /// not, as `build_row` does; the row after `anchor_clusters` and the metrics.
    fn shaped_row(family: &str, points: f64, row: &str, italic: bool) -> (RowState, CellMetrics) {
        use crate::font::fonts::font_common;
        use crate::font::system::FontSystem;
        use crate::types::{FontRenderOptions, FontSpec, HintStyle};
        font_common::init();
        let mut fonts = FontSystem::new();
        let options = FontRenderOptions {
            hint_style: HintStyle::Slight,
        };
        let spec = FontSpec::new(family, points, 96.0, 1.0, options);
        let grid = fonts.acquire(&spec).expect("bundled font");
        let features = fonts.intern_features(&grid, &[], true);
        let m = fonts.metrics(&grid);
        fonts.begin_frame();
        let mut cells = text(row);
        cells.iter_mut().for_each(|c| c.attrs.italic = italic);
        let colors = vec![cc(W, None); cells.len()];
        let mut inputs = Vec::new();
        cell_inputs(&cells, &colors, None, &mut inputs);
        let mut shaped = Vec::new();
        fonts.shape_row(&grid, features, &inputs, &mut shaped);
        let mut s = RowState::default();
        place_glyphs(
            0,
            &shaped,
            &colors,
            &m,
            &mut |key| fonts.glyph(&grid, key),
            &mut s,
        );
        anchor_clusters(&cells, &m, &mut Vec::new(), &mut s);
        (s, m)
    }

    /// Whether cell 1 of `row` joined cell 0's cluster.
    fn joined(family: &str, row: &str, italic: bool) -> bool {
        shaped_row(family, 14.0, row, italic).0.anchors.get(1) == Some(&0)
    }

    #[test]
    fn real_ligatures_in_halves_join_and_plain_letters_do_not() {
        assert!(
            joined("Fira Code", "=>", false),
            "Fira Code's => is one ligature"
        );
        assert!(joined("Fira Code", "__", false), "Fira Code ligates __ too");
        for pair in ["mm", "ww", "WW", "MM", "__"] {
            assert!(!joined("Fira Mono", pair, false), "{pair} in Fira Mono");
        }
        for pair in ["mm", "ww", "WW", "MM"] {
            assert!(!joined("Fira Code", pair, false), "{pair} in Fira Code");
        }
    }

    #[test]
    fn slanted_letters_reaching_both_ways_stay_apart() {
        for pair in ["@@", "QQ", "//", "%%"] {
            assert!(!joined("Fira Mono", pair, true), "italic {pair}");
        }
        for pair in ["gg", "qq", "yy", "@@"] {
            assert!(!joined("Cascadia Code", pair, true), "italic {pair}");
        }
    }
}
