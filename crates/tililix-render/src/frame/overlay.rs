//! Quads drawn over the text: selection, hovered-URL underline, cursor.

use tililix_engine::readers::view::SelectionSpan;

use super::rows::{anchored, cell_x, cell_y, solid, RowState, DECORATION};
use crate::gl::instances::{glyph_flags, GlyphInstance};
use crate::shader::uniforms::CursorQuad;
use crate::types::{CellMetrics, CursorStyle};

/// Columns `(first, last)` of viewport row `row` covered by `span` (end inclusive, ends
/// normalised and clamped to the grid); None when the row is not selected.
pub(super) fn selected_cols(
    span: SelectionSpan,
    rows: usize,
    cols: usize,
    row: usize,
) -> Option<(usize, usize)> {
    if rows == 0 || cols == 0 {
        return None;
    }
    let ((r1, c1), (r2, c2)) = span;
    let (sr, sc, er, ec) = if (r1, c1) <= (r2, c2) {
        (r1, c1, r2, c2)
    } else {
        (r2, c2, r1, c1)
    };
    let (sr, er) = (sr.min(rows - 1), er.min(rows - 1));
    let (sc, ec) = (sc.min(cols - 1), ec.min(cols - 1));
    if row < sr || row > er {
        return None;
    }
    let (first, last) = if sr == er {
        (sc, ec)
    } else if row == sr {
        (sc, cols - 1)
    } else if row == er {
        (0, ec)
    } else {
        (0, cols - 1)
    };
    (first <= last).then_some((first, last))
}

/// `glyph` flagged `STATIC`: letter shifts never move it.
fn pinned(glyph: GlyphInstance) -> GlyphInstance {
    GlyphInstance {
        flags: glyph.flags | glyph_flags::STATIC,
        ..glyph
    }
}

/// One quad per selected row, end column inclusive, clamped to the grid; `span` in viewport
/// rows. Pinned: letter shifts never move it.
pub(super) fn selection(
    span: SelectionSpan,
    rows: usize,
    cols: usize,
    m: &CellMetrics,
    color: [u8; 4],
    out: &mut Vec<GlyphInstance>,
) {
    for row in 0..rows {
        if let Some((first, last)) = selected_cols(span, rows, cols, row) {
            let width = u32::try_from(last - first + 1)
                .unwrap_or(u32::MAX)
                .saturating_mul(m.width);
            out.push(pinned(solid(
                cell_x(first, m),
                cell_y(row, m),
                width,
                m.height,
                color,
            )));
        }
    }
}

/// Blends the selection into the `bg` of the atlas glyphs (not SOLID, not colour) anchored
/// in selected cells of `row`; `glyphs` and `cells` are that row's parallel slices.
pub(super) fn select_under(
    glyphs: &mut [GlyphInstance],
    cells: &[u16],
    row: usize,
    span: SelectionSpan,
    rows: usize,
    cols: usize,
    color: [u8; 4],
) {
    let Some((first, last)) = selected_cols(span, rows, cols, row) else {
        return;
    };
    for (g, &cell) in glyphs.iter_mut().zip(cells) {
        if g.flags == 0 && cell != DECORATION && (first..=last).contains(&usize::from(cell)) {
            g.bg = over(color, g.bg);
        }
    }
}

/// `top` over `under`; straight sRGB + alpha in and out, blended in linear light as the
/// scene target blends.
pub(super) fn over(top: [u8; 4], under: [u8; 4]) -> [u8; 4] {
    let (ta, ua) = (f32::from(top[3]) / 255.0, f32::from(under[3]) / 255.0);
    let alpha = ta + ua * (1.0 - ta);
    if alpha <= 0.0 {
        return [0; 4];
    }
    let channel = |i: usize| {
        to_srgb((to_linear(top[i]) * ta + to_linear(under[i]) * ua * (1.0 - ta)) / alpha)
    };
    [
        channel(0),
        channel(1),
        channel(2),
        (alpha * 255.0).round() as u8,
    ]
}

fn to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round() as u8
}

/// Underline of `(row, first col, end col exclusive)` at the underline metrics, clipped to the
/// grid: one quad per cell, moved with that cell's glyph cluster (`anchors` is the row's
/// per-cell anchors; a cell past them anchors to itself). Nothing when the range is empty or
/// off-grid.
pub(super) fn url_underline(
    (row, start, end): (usize, usize, usize),
    rows: usize,
    cols: usize,
    m: &CellMetrics,
    color: [u8; 4],
    anchors: &[u16],
    out: &mut Vec<GlyphInstance>,
) {
    let end = end.min(cols);
    if row >= rows || start >= end {
        return;
    }
    let y = cell_y(row, m).saturating_add(i32::try_from(m.underline_position).unwrap_or(i32::MAX));
    for col in start..end {
        let anchor = anchors.get(col).map_or(col, |&a| usize::from(a));
        let quad = solid(cell_x(col, m), y, m.width, m.underline_thickness, color);
        out.push(anchored(quad, anchor, row));
    }
}

/// Cursor quads at `(row, col, span in cells)`, moved with the shift of cell `lead` (the
/// cursor's cell, or the first half of the wide character it is on): block fills, bar and
/// underline are round(2 × scale) device px (at least 1), hollow is a 1 px outline.
pub(super) fn cursor(
    style: CursorStyle,
    (row, col, span): (usize, usize, u32),
    lead: usize,
    m: &CellMetrics,
    scale: f64,
    color: [u8; 4],
    out: &mut Vec<GlyphInstance>,
) {
    let (x, y) = (cell_x(col, m), cell_y(row, m));
    let (w, h) = (m.width.saturating_mul(span), m.height);
    let thick = ((2.0 * scale).round() as u32).max(1);
    let at = |dy: u32| y.saturating_add(i32::try_from(dy).unwrap_or(i32::MAX));
    let mut push = |quad: GlyphInstance| out.push(anchored(quad, lead, row));
    match style {
        CursorStyle::Block => push(solid(x, y, w, h, color)),
        CursorStyle::Bar => push(solid(x, y, thick.min(w), h, color)),
        CursorStyle::Underline => {
            let t = thick.min(h);
            push(solid(x, at(h - t), w, t, color));
        }
        CursorStyle::Hollow => {
            push(solid(x, y, w, 1, color));
            push(solid(x, at(h.saturating_sub(1)), w, 1, color));
            if h > 2 {
                let right =
                    x.saturating_add(i32::try_from(w.saturating_sub(1)).unwrap_or(i32::MAX));
                push(solid(x, at(1), 1, h - 2, color));
                push(solid(right, at(1), 1, h - 2, color));
            }
        }
    }
}

/// The rectangle `cursor` covers at `(row, col, span)`, device px from the grid's top-left,
/// y down: what the shader uniforms report as the drawn cursor.
pub(super) fn cursor_quad(
    style: CursorStyle,
    (row, col, span): (usize, usize, u32),
    m: &CellMetrics,
    scale: f64,
) -> CursorQuad {
    let (w, h) = (m.width.saturating_mul(span), m.height);
    let thick = ((2.0 * scale).round() as u32).max(1);
    let (dy, width, height) = match style {
        CursorStyle::Block | CursorStyle::Hollow => (0, w, h),
        CursorStyle::Bar => (0, thick.min(w), h),
        CursorStyle::Underline => {
            let t = thick.min(h);
            (h - t, w, t)
        }
    };
    CursorQuad {
        left: cell_x(col, m),
        top: cell_y(row, m).saturating_add(i32::try_from(dy).unwrap_or(i32::MAX)),
        width,
        height,
    }
}

/// The glyphs anchored to `col`, recoloured and drawn over `under` (the block cursor's
/// colour): drawn after the block so the character stays readable. The cursor cell is its
/// own shaping run, so no ligature is cut.
pub(super) fn recolored_glyphs(
    row: &RowState,
    col: usize,
    color: [u8; 4],
    under: [u8; 4],
    out: &mut Vec<GlyphInstance>,
) {
    let Ok(col) = u16::try_from(col) else { return };
    out.extend(
        row.glyphs
            .iter()
            .zip(&row.glyph_cells)
            .filter(|(g, &cell)| cell == col && g.flags & glyph_flags::SOLID == 0)
            .map(|(g, _)| GlyphInstance {
                color,
                bg: under,
                ..*g
            }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::rows::{
        anchored,
        tests::{M, W},
    };

    const S: [u8; 4] = [102, 153, 255, 77];

    fn sel(span: SelectionSpan, rows: usize, cols: usize) -> Vec<GlyphInstance> {
        let mut out = Vec::new();
        selection(span, rows, cols, &M, S, &mut out);
        out
    }

    #[test]
    fn single_row_selection_is_inclusive() {
        assert_eq!(
            sel(((1, 2), (1, 4)), 5, 10),
            vec![pinned(solid(20, 20, 30, 20, S))]
        );
    }

    #[test]
    fn multi_row_selection_runs_to_line_ends() {
        let expected = vec![
            pinned(solid(80, 0, 20, 20, S)),
            pinned(solid(0, 20, 100, 20, S)),
            pinned(solid(0, 40, 20, 20, S)),
        ];
        assert_eq!(sel(((0, 8), (2, 1)), 5, 10), expected);
        assert_eq!(
            sel(((2, 1), (0, 8)), 5, 10),
            expected,
            "ends are normalised"
        );
    }

    #[test]
    fn selection_is_clamped_to_the_grid() {
        assert_eq!(
            sel(((3, 0), (9, 99)), 5, 10),
            vec![
                pinned(solid(0, 60, 100, 20, S)),
                pinned(solid(0, 80, 100, 20, S))
            ]
        );
        assert!(sel(((0, 0), (0, 3)), 0, 0).is_empty());
        let _ = W;
    }

    const C: [u8; 4] = [1, 2, 3, 255];

    #[test]
    fn url_underline_is_one_quad_per_cell_or_skipped() {
        let own: Vec<u16> = (0..10).collect();
        let mut out = Vec::new();
        url_underline((1, 2, 5), 5, 10, &M, W, &own, &mut out);
        url_underline((1, 8, 20), 5, 10, &M, W, &own, &mut out);
        url_underline((9, 0, 3), 5, 10, &M, W, &own, &mut out);
        url_underline((1, 5, 5), 5, 10, &M, W, &own, &mut out);
        let u = |col: usize| anchored(solid(10 * col as i32, 38, 10, 1, W), col, 1);
        assert_eq!(out, vec![u(2), u(3), u(4), u(8), u(9)]);
    }

    #[test]
    fn url_underline_cells_move_with_their_cluster() {
        let mut out = Vec::new();
        url_underline((0, 0, 4), 1, 10, &M, W, &[0, 0, 2], &mut out);
        assert_eq!(
            out.iter().map(|g| g.cell).collect::<Vec<_>>(),
            vec![[0, 0], [0, 0], [2, 0], [3, 0]]
        );
    }

    fn cur(style: CursorStyle, span: u32, scale: f64) -> Vec<GlyphInstance> {
        let mut out = Vec::new();
        cursor(style, (1, 2, span), 2, &M, scale, C, &mut out);
        out
    }

    #[test]
    fn block_cursor_fills_its_cells() {
        assert_eq!(
            cur(CursorStyle::Block, 1, 1.0),
            vec![anchored(solid(20, 20, 10, 20, C), 2, 1)]
        );
        assert_eq!(
            cur(CursorStyle::Block, 2, 1.0),
            vec![anchored(solid(20, 20, 20, 20, C), 2, 1)]
        );
    }

    #[test]
    fn bar_and_underline_are_two_px_scaled() {
        assert_eq!(
            cur(CursorStyle::Bar, 1, 1.0),
            vec![anchored(solid(20, 20, 2, 20, C), 2, 1)]
        );
        assert_eq!(
            cur(CursorStyle::Bar, 1, 1.5),
            vec![anchored(solid(20, 20, 3, 20, C), 2, 1)]
        );
        assert_eq!(
            cur(CursorStyle::Underline, 1, 1.0),
            vec![anchored(solid(20, 38, 10, 2, C), 2, 1)]
        );
        assert_eq!(
            cur(CursorStyle::Underline, 1, 1.25),
            vec![anchored(solid(20, 37, 10, 3, C), 2, 1)]
        );
    }

    #[test]
    fn hollow_cursor_is_a_one_px_outline() {
        assert_eq!(
            cur(CursorStyle::Hollow, 1, 2.0),
            vec![
                anchored(solid(20, 20, 10, 1, C), 2, 1),
                anchored(solid(20, 39, 10, 1, C), 2, 1),
                anchored(solid(20, 21, 1, 18, C), 2, 1),
                anchored(solid(29, 21, 1, 18, C), 2, 1)
            ]
        );
    }

    #[test]
    fn block_cursor_recolours_only_its_cells_glyphs() {
        let glyph = |x: i16| GlyphInstance {
            x,
            y: 0,
            w: 5,
            h: 5,
            atlas_x: 1,
            atlas_y: 1,
            color: W,
            bg: W,
            flags: 0,
            _pad: [0; 3],
            cell: [0; 2],
        };
        let mut s = RowState::default();
        s.push(glyph(10), 1);
        s.push(solid(10, 18, 10, 1, W), DECORATION);
        s.push(glyph(20), 2);
        s.push(glyph(12), 1);
        let mut out = Vec::new();
        recolored_glyphs(&s, 1, C, S, &mut out);
        assert_eq!(
            out,
            vec![
                GlyphInstance {
                    color: C,
                    bg: S,
                    ..glyph(10)
                },
                GlyphInstance {
                    color: C,
                    bg: S,
                    ..glyph(12)
                }
            ]
        );
    }

    #[test]
    fn over_blends_in_linear_light() {
        assert_eq!(
            over([10, 20, 30, 255], [200, 0, 0, 255]),
            [10, 20, 30, 255],
            "opaque top wins"
        );
        assert_eq!(
            over([255, 255, 255, 0], [7, 8, 9, 200]),
            [7, 8, 9, 200],
            "transparent top keeps under"
        );
        assert_eq!(
            over([255, 255, 255, 128], [0, 0, 0, 255]),
            [188, 188, 188, 255],
            "linear midpoint, sRGB-encoded"
        );
    }

    #[test]
    fn selected_atlas_glyphs_get_a_blended_background() {
        let glyph = |cell_bg: [u8; 4]| GlyphInstance {
            w: 5,
            h: 5,
            color: W,
            bg: cell_bg,
            ..GlyphInstance::default()
        };
        let under = [0, 0, 0, 255];
        let mut glyphs = [glyph(under), solid(20, 18, 10, 1, W), glyph(under)];
        let cells = [1, DECORATION, 3];
        select_under(
            &mut glyphs,
            &cells,
            0,
            ((0, 2), (0, 3)),
            5,
            10,
            [255, 255, 255, 128],
        );
        assert_eq!(glyphs[0].bg, under, "column 1 is not selected");
        assert_eq!(glyphs[1].bg, [0; 4], "decorations ignore bg");
        assert_eq!(glyphs[2].bg, [188, 188, 188, 255]);
        select_under(
            &mut glyphs,
            &cells,
            1,
            ((0, 2), (0, 3)),
            5,
            10,
            [255, 0, 0, 255],
        );
        assert_eq!(glyphs[0].bg, under, "another row is untouched");
    }

    #[test]
    fn the_cursor_quad_bounds_the_drawn_cursor() {
        for style in [
            CursorStyle::Block,
            CursorStyle::Bar,
            CursorStyle::Underline,
            CursorStyle::Hollow,
        ] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let mut out = Vec::new();
                cursor(style, (2, 3, 1), 3, &M, scale, W, &mut out);
                let left = out.iter().map(|g| i32::from(g.x)).min().expect("quads");
                let top = out.iter().map(|g| i32::from(g.y)).min().expect("quads");
                let right = out
                    .iter()
                    .map(|g| i32::from(g.x) + i32::from(g.w))
                    .max()
                    .expect("quads");
                let bottom = out
                    .iter()
                    .map(|g| i32::from(g.y) + i32::from(g.h))
                    .max()
                    .expect("quads");
                let quad = cursor_quad(style, (2, 3, 1), &M, scale);
                assert_eq!(
                    (quad.left, quad.top, quad.width as i32, quad.height as i32),
                    (left, top, right - left, bottom - top),
                    "{style:?} at {scale}"
                );
            }
        }
    }

    #[test]
    fn cursor_quads_move_with_the_lead_cell() {
        let mut out = Vec::new();
        cursor(CursorStyle::Hollow, (1, 3, 1), 2, &M, 1.0, C, &mut out);
        assert_eq!(out.len(), 4);
        assert!(out.iter().all(|g| g.cell == [2, 1]), "{out:?}");
    }
}
