//! Ghostty's anchoring: a glyph sits at its cell's left edge plus the advance accumulated since
//! that cell's first glyph, rounded per glyph, so no advance error ever crosses a cell.

use super::ShapedGlyph;
use crate::types::{FontId, GlyphFlags, GlyphKey};

/// One shaped glyph before anchoring; lengths in Pango units (1/1024 device px).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RawGlyph {
    pub(super) font: FontId,
    pub(super) glyph: u32,
    /// Byte offset of the glyph's cluster in the run text.
    pub(super) byte: usize,
    pub(super) width: i32,
    pub(super) x_offset: i32,
    /// Down from the baseline.
    pub(super) y_offset: i32,
    pub(super) color: bool,
    /// False for spacer glyphs, spaces and `PANGO_GLYPH_EMPTY`: they advance but are not emitted.
    pub(super) inked: bool,
    /// The cluster's Nerd constraint index (`fit::fit_flags`) when the glyph is a fitted icon.
    pub(super) fit: Option<u16>,
}

/// Pango units to whole device px, rounding half up, clamped to `i16`.
pub(super) fn to_px(units: i32) -> i16 {
    let px = (i64::from(units) + 512).div_euclid(1024);
    px.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

/// Appends the inked glyphs of `raw` to `out` with run-relative cells, stably sorted by cell.
/// `byte_cell[b]` is the cell of text byte `b`; `wide[cell]` marks a two-column cell.
/// A fitted icon gets FIT and its constraint index in the key.
pub(super) fn anchor(
    raw: &[RawGlyph],
    byte_cell: &[u16],
    wide: &[bool],
    out: &mut Vec<ShapedGlyph>,
) {
    let first = out.len();
    let mut current: Option<u16> = None;
    let mut advance = 0i32;
    for g in raw {
        let Some(&cell) = byte_cell.get(g.byte) else {
            continue;
        };
        if current != Some(cell) {
            current = Some(cell);
            advance = 0;
        }
        if g.inked {
            let mut flags = if g.fit.is_some() {
                GlyphFlags::FIT
            } else {
                GlyphFlags::empty()
            };
            if g.color {
                flags |= GlyphFlags::COLOR;
            }
            if wide.get(usize::from(cell)).is_some_and(|&w| w) {
                flags |= GlyphFlags::WIDE;
            }
            out.push(ShapedGlyph {
                cell,
                key: GlyphKey {
                    font: g.font,
                    glyph: g.glyph,
                    flags,
                    constraint: g.fit.unwrap_or(0),
                },
                dx: to_px(advance.saturating_add(g.x_offset)),
                dy: to_px(g.y_offset),
            });
        }
        advance = advance.saturating_add(g.width);
    }
    out[first..].sort_by_key(|g| g.cell);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 9.6 device px, a fractional monospace advance.
    const ADVANCE: i32 = 9830;

    fn raw(byte: usize, width: i32, x_offset: i32) -> RawGlyph {
        RawGlyph {
            font: FontId(0),
            glyph: 100 + byte as u32,
            byte,
            width,
            x_offset,
            y_offset: 0,
            color: false,
            inked: true,
            fit: None,
        }
    }

    fn run(raw: &[RawGlyph], byte_cell: &[u16], wide: &[bool]) -> Vec<ShapedGlyph> {
        let mut out = Vec::new();
        anchor(raw, byte_cell, wide, &mut out);
        out
    }

    #[test]
    fn the_accumulator_resets_at_every_cell() {
        let out = run(
            &[raw(0, ADVANCE, 0), raw(1, ADVANCE, 0), raw(2, ADVANCE, 0)],
            &[0, 1, 2],
            &[false; 3],
        );
        assert_eq!(
            out.iter().map(|g| (g.cell, g.dx)).collect::<Vec<_>>(),
            [(0, 0), (1, 0), (2, 0)]
        );
    }

    #[test]
    fn a_mark_stays_relative_to_its_base() {
        // "e\u{301}x": e at byte 0, the mark (same cluster) at byte 0, x at byte 3.
        let out = run(
            &[raw(0, ADVANCE, 0), raw(0, 0, -6000), raw(3, ADVANCE, 0)],
            &[0, 0, 0, 1],
            &[false; 2],
        );
        assert_eq!(
            out.iter().map(|g| (g.cell, g.dx)).collect::<Vec<_>>(),
            [(0, 0), (0, 4), (1, 0)]
        );
    }

    #[test]
    fn uninked_glyphs_advance_but_are_not_emitted() {
        let spacer = RawGlyph {
            inked: false,
            ..raw(0, 5120, 0)
        };
        let out = run(&[spacer, raw(0, 0, 0)], &[0], &[false]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].dx, 5);
    }

    #[test]
    fn rounding_is_per_glyph_half_up_and_clamped() {
        assert_eq!(to_px(511), 0);
        assert_eq!(to_px(512), 1);
        assert_eq!(to_px(-512), 0);
        assert_eq!(to_px(-513), -1);
        assert_eq!(to_px(i32::MAX), i16::MAX);
        assert_eq!(to_px(i32::MIN), i16::MIN);
    }

    #[test]
    fn flags_and_column_order() {
        let emoji = RawGlyph {
            color: true,
            ..raw(1, ADVANCE * 2, 0)
        };
        // Right-to-left output order: cell 1's glyph first.
        let out = run(&[emoji, raw(0, ADVANCE, 0)], &[0, 1], &[false, true]);
        assert_eq!(out[0].cell, 0);
        assert_eq!(out[0].key.flags, GlyphFlags::empty());
        assert_eq!(out[1].cell, 1);
        assert_eq!(out[1].key.flags, GlyphFlags::COLOR | GlyphFlags::WIDE);
    }

    #[test]
    fn a_fitted_glyph_carries_fit_and_its_constraint() {
        let icon = RawGlyph {
            fit: Some(42),
            ..raw(1, ADVANCE, 0)
        };
        let out = run(&[raw(0, ADVANCE, 0), icon], &[0, 1], &[false, true]);
        assert_eq!(out[0].key.flags, GlyphFlags::empty());
        assert_eq!(out[0].key.constraint, 0);
        assert_eq!(out[1].key.flags, GlyphFlags::FIT | GlyphFlags::WIDE);
        assert_eq!(out[1].key.constraint, 42);
    }
}
