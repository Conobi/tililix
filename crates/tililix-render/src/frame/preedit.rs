//! The IME preedit overlay: a composition drawn on the cursor row as UI, over the text,
//! selection and URL underline and in place of the cursor. Its quads are built before the
//! atlas sync, since its glyphs may be new to the atlas.

use super::colors::{straight, CellColors, FramePalette};
use super::overlay::over;
use super::rows::{cell_x, cell_y, place_glyphs, solid, RowState};
use crate::font::registry::GridHandle;
use crate::font::shape::{CellInput, CellKind};
use crate::font::system::FontSystem;
use crate::gl::instances::GlyphInstance;
use crate::types::{CellMetrics, FeatureSetId, FontStyle, PreeditOverlay, SrgbAlpha};

/// The overlay's colours, straight sRGB + alpha. The backgrounds are opaque: the
/// composition hides the cells it covers, also on a translucent pane.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreeditColors {
    /// Text and underline: the default foreground role.
    fg: [u8; 4],
    /// Under a plain cell: the default background role.
    plain_bg: [u8; 4],
    /// Under an active cell: the selection over the plain background.
    active_bg: [u8; 4],
    /// The caret bar: the cursor colour.
    caret: [u8; 4],
}

impl PreeditColors {
    /// From the frame's colour roles and the selection colour of the params.
    pub(super) fn new(palette: &FramePalette, selection: SrgbAlpha) -> Self {
        let [r, g, b] = palette.clear().rgb;
        let plain_bg = [r, g, b, 255];
        Self {
            fg: palette.default_fg(),
            plain_bg,
            active_bg: over(straight(selection), plain_bg),
            caret: palette.cursor(),
        }
    }
}

/// Appends the overlay's quads to `out` in draw order: a background per cell, the glyphs
/// (synthetic cells shaped as one row, so fallback and ligatures match the grid's), a
/// single underline under each plain cell at the underline metrics, then the caret bar,
/// as thick as a bar cursor and kept inside the row. Cells reaching past `cols` are left
/// out; nothing when `overlay.row` is past `rows`. None of the quads follow letter shifts.
#[allow(clippy::too_many_arguments)]
pub(super) fn build(
    fonts: &mut FontSystem,
    grid: &GridHandle,
    features: FeatureSetId,
    overlay: &PreeditOverlay,
    (rows, cols): (usize, usize),
    m: &CellMetrics,
    scale: f64,
    colors: PreeditColors,
    out: &mut Vec<GlyphInstance>,
) {
    let row = usize::from(overlay.row);
    if row >= rows {
        return;
    }
    let cells: Vec<_> = overlay
        .cells
        .iter()
        .filter(|c| c.width > 0 && usize::from(c.col) + usize::from(c.width) <= cols)
        .collect();
    let y = cell_y(row, m);
    let span = |width: u8| m.width.saturating_mul(u32::from(width));
    let bg = |active: bool| {
        if active {
            colors.active_bg
        } else {
            colors.plain_bg
        }
    };
    for c in &cells {
        let x = cell_x(usize::from(c.col), m);
        out.push(solid(x, y, span(c.width), m.height, bg(c.active)));
    }

    // Synthetic cells from column 0: the leading blanks shape to no ink, so each glyph
    // lands on its own column.
    let end = cells
        .iter()
        .map(|c| usize::from(c.col) + usize::from(c.width))
        .max()
        .unwrap_or(0);
    let blank = CellInput {
        c: ' ',
        extra: None,
        kind: CellKind::Narrow,
        style: FontStyle::Regular,
        fg: colors.fg,
        is_cursor: false,
    };
    let plain = CellColors {
        fg: colors.fg,
        underline: colors.fg,
        bg: None,
        plain_bg: rgb(colors.plain_bg),
        under: colors.plain_bg,
    };
    let texts: Vec<Vec<char>> = cells.iter().map(|c| c.text.chars().collect()).collect();
    let mut inputs = vec![blank; end];
    let mut cell_colors = vec![plain; end];
    for (c, chars) in cells.iter().zip(&texts) {
        let Some(&first) = chars.first() else {
            continue;
        };
        let col = usize::from(c.col);
        let wide = c.width == 2;
        inputs[col] = CellInput {
            c: first,
            extra: (chars.len() > 1).then_some(chars.as_slice()),
            kind: if wide {
                CellKind::Wide
            } else {
                CellKind::Narrow
            },
            ..blank
        };
        if wide {
            inputs[col + 1] = CellInput {
                kind: CellKind::Spacer,
                ..blank
            };
        }
        let under = bg(c.active);
        for cell in &mut cell_colors[col..col + usize::from(c.width)] {
            cell.under = under;
            cell.plain_bg = rgb(under);
        }
    }
    let mut shaped = Vec::new();
    fonts.shape_row(grid, features, &inputs, &mut shaped);
    let mut placed = RowState::default();
    place_glyphs(
        row,
        &shaped,
        &cell_colors,
        m,
        &mut |key| fonts.glyph(grid, key),
        &mut placed,
    );
    out.extend_from_slice(&placed.glyphs);

    let underline_y = y.saturating_add(i32::try_from(m.underline_position).unwrap_or(i32::MAX));
    for c in cells.iter().filter(|c| !c.active) {
        let x = cell_x(usize::from(c.col), m);
        out.push(solid(
            x,
            underline_y,
            span(c.width),
            m.underline_thickness,
            colors.fg,
        ));
    }
    if let Some(caret) = overlay.caret_col {
        let thick = ((2.0 * scale).round() as u32).max(1).min(m.width);
        let right = cell_x(cols, m).saturating_sub(i32::try_from(thick).unwrap_or(i32::MAX));
        let x = cell_x(usize::from(caret), m).min(right);
        out.push(solid(x, y, thick, m.height, colors.caret));
    }
}

/// The colour bytes of a straight RGBA colour.
fn rgb([r, g, b, _]: [u8; 4]) -> [u8; 3] {
    [r, g, b]
}
