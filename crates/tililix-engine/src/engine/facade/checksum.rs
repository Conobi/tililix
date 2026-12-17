//! The DECRQCRA checksum, read straight from the active grid for the conformance harness and esctest2.
//!
//! The product never answers DECRQCRA: a program could read the whole screen back one cell at a time.
//! The harness resolves the request itself and calls [`Engine::rect_checksum`].

use super::Engine;
use crate::storage::{Cell, Tables, Underline, Wide};

/// A rectangle in 0-based screen cells, inclusive on every side.
///
/// The caller resolves defaults, DECOM offsets and clipping; the engine only clamps `bottom` and
/// `right` to the grid, and an inverted rectangle sums to 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    /// First row.
    pub top: u16,
    /// First column.
    pub left: u16,
    /// Last row.
    pub bottom: u16,
    /// Last column.
    pub right: u16,
}

/// The XTCHECKSUM bit set (xterm patch 411); zero is the DEC checksum.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChecksumFlags(u8);

impl ChecksumFlags {
    /// Do not negate the result.
    pub const POSITIVE: u8 = 1;
    /// Do not add the VT100 video attributes to each cell.
    pub const NO_ATTRIBUTES: u8 = 2;
    /// Do not omit blanks; marks of a cluster are added (DEC mode only).
    pub const NO_TRIM: u8 = 4;
    /// Count never-written cells as spaces instead of skipping them.
    pub const UNDRAWN: u8 = 8;
    /// Use the full scalar, not the DEC 8-bit value; wide spacers are skipped.
    pub const FULL: u8 = 16;

    /// The flags of the low five bits of `bits`.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0x1F)
    }

    /// The raw bits.
    pub const fn bits(self) -> u8 {
        self.0
    }

    const fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}

/// What a cell contributes before attributes.
enum Value {
    Skip,
    Undrawn,
    Char(u16),
}

fn value(cell: &Cell, tables: &Tables, flags: ChecksumFlags) -> Value {
    if cell.wide() == Wide::SpacerTail {
        // xterm stores a placeholder outside 8 bits there, which the DEC checksum counts as ESC.
        return if flags.has(ChecksumFlags::FULL) {
            Value::Skip
        } else {
            Value::Char(0x1B)
        };
    }
    let Some(ch) = base_scalar(cell, tables) else {
        return Value::Undrawn;
    };
    let cp = u32::from(ch);
    if flags.has(ChecksumFlags::FULL) {
        return Value::Char(truncate(cp));
    }
    Value::Char(match cp {
        0x7F | 0xFF => 0,
        0x20..=0x7E | 0x80..=0x9F | 0xA1..=0xFE => truncate(cp & 0x7F),
        _ => 0x1B,
    })
}

/// The scalar a cell draws, or the first scalar of its cluster; `None` for a cell with no text.
fn base_scalar(cell: &Cell, tables: &Tables) -> Option<char> {
    match cell.cluster_index() {
        Some(index) => tables.cluster(index).chars().next(),
        None => cell.scalar(),
    }
}

/// The low 16 bits of a scalar.
fn truncate(cp: u32) -> u16 {
    (cp & 0xFFFF) as u16
}

impl Engine {
    /// The top and left scroll margins (0-based) while origin mode is on, `None` otherwise: what a
    /// DECRQCRA request is offset by.
    pub fn origin_margins(&self) -> Option<(u16, u16)> {
        let term = &self.m.term;
        term.modes
            .get(crate::engine::Mode::Origin)
            .then_some((term.region.top, term.region.left))
    }

    /// The DECRQCRA checksum of `rect` on the active screen under `flags`, as xterm's `xtermCheckRect`
    /// computes it (the same rules libghostty ports).
    ///
    /// A pure read: nothing is queued, nothing allocates, and the cost is the rectangle's cell count,
    /// at most the grid's. An empty or inverted rectangle gives 0.
    pub fn rect_checksum(&self, rect: Rect, flags: ChecksumFlags) -> u16 {
        let screens = self.screens();
        let grid = screens.get(self.active_screen()).grid();
        let tables = screens.tables();
        let (rows, cols) = (grid.rows(), grid.cols());
        if rows == 0 || cols == 0 {
            return 0;
        }
        let bottom = rect.bottom.min(rows.saturating_sub(1));
        let right = rect.right.min(cols.saturating_sub(1));
        if rect.top > bottom || rect.left > right {
            return 0;
        }
        let no_trim = flags.has(ChecksumFlags::NO_TRIM);
        let full = flags.has(ChecksumFlags::FULL);
        let mut sum: u16 = 0;
        // The DEC checksum omits plain spaces except the first cell counted in the rectangle.
        let mut first = true;
        for row in rect.top..=bottom {
            for col in rect.left..=right {
                let cell = grid.cell(row, col);
                let mut ch: u16 = match value(&cell, tables, flags) {
                    Value::Skip => continue,
                    Value::Undrawn if no_trim || flags.has(ChecksumFlags::UNDRAWN) => 0x20,
                    Value::Undrawn => continue,
                    Value::Char(v) => v,
                };
                let style = tables.style(cell.style());
                let attrs = style.attrs;
                if !flags.has(ChecksumFlags::NO_ATTRIBUTES) {
                    let mut add: u16 = 0;
                    if cell.protected() {
                        add = add.wrapping_add(0x04);
                    }
                    if attrs.invisible() {
                        add = add.wrapping_add(0x08);
                    }
                    if attrs.underline() != Underline::None {
                        add = add.wrapping_add(0x10);
                    }
                    if attrs.inverse() {
                        add = add.wrapping_add(0x20);
                    }
                    if attrs.blink() {
                        add = add.wrapping_add(0x40);
                    }
                    if attrs.bold() {
                        add = add.wrapping_add(0x80);
                    }
                    ch = ch.wrapping_add(add);
                }
                if no_trim {
                    sum = sum.wrapping_add(ch);
                    // xterm adds combining marks only in the DEC mode, and only to the untrimmed sum.
                    if !full {
                        if let Some(index) = cell.cluster_index() {
                            for mark in tables.cluster(index).chars().skip(1) {
                                sum = sum.wrapping_add(truncate(u32::from(mark)));
                            }
                        }
                    }
                } else if first
                    || ch != 0x20
                    || attrs.faint()
                    || attrs.italic()
                    || attrs.strike()
                    || attrs.underline() == Underline::Double
                {
                    sum = sum.wrapping_add(ch);
                }
                first = no_trim;
            }
            if !no_trim {
                first = false;
            }
        }
        if flags.has(ChecksumFlags::POSITIVE) {
            sum
        } else {
            0u16.wrapping_sub(sum)
        }
    }
}
