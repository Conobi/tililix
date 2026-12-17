//! Word and line bounds around a position, in cell offsets.

use std::ops::RangeInclusive;

use super::{Bounds, Granularity};
use crate::storage::line_api::Got;
use crate::storage::wrap::CLUSTER_LIMITS;
use crate::storage::{BlockCache, Pos, ScreenKey, ScreenSet};
use crate::unicode::clusters;

/// Cells read on each side of the pressed cell for a word: at most 8,193 cells in all.
pub const LINE_RADIUS_CELLS: u32 = 4096;

/// Characters besides alphanumerics that belong to a word: Tilix's default word characters, so
/// a URL or a path is one word and `=` or `@` split one.
const WORD_PUNCTUATION: &str = "-,./?%&#:_";

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || WORD_PUNCTUATION.contains(c)
}

/// The maximal run of word characters around `i`, or `i..=i` when `line[i]` is not one (or `i`
/// is past the end).
fn word_bounds(line: &[char], i: usize) -> RangeInclusive<usize> {
    if !line.get(i).is_some_and(|&c| is_word_char(c)) {
        return i..=i;
    }
    let before = line.get(..i).unwrap_or(&[]);
    let after = line.get(i..).unwrap_or(&[]);
    let start = before
        .iter()
        .rposition(|&c| !is_word_char(c))
        .map_or(0, |p| p.saturating_add(1));
    let stop = after
        .iter()
        .position(|&c| !is_word_char(c))
        .map_or(line.len(), |p| i.saturating_add(p));
    start..=stop.saturating_sub(1)
}

/// The char of one cluster for word rules: its first scalar; control scalars and a Kitty
/// placeholder count as a blank.
fn cell_char(cluster: &str) -> char {
    match cluster.chars().next() {
        Some(c) if c >= ' ' && c != '\u{10EEEE}' => c,
        _ => ' ',
    }
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The line holding `at`, first cell to the last cell of its last row at `width`.
fn line_unit(at: Pos, cells: u32, width: u32) -> Bounds {
    let rows = cells.div_ceil(width).max(1);
    let last = rows.saturating_mul(width).saturating_sub(1).max(at.off);
    Bounds {
        first: Pos {
            line: at.line,
            off: 0,
        },
        last: Pos {
            line: at.line,
            off: last,
        },
    }
}

/// The word around `at`: a window of cells (one char each, a wide cluster twice) read from the
/// line's clusters, so a window index is a cell offset.
fn word_unit(got: &Got<'_>, at: Pos, press: bool, line: Bounds) -> Bounds {
    let cell = Bounds {
        first: at,
        last: at,
    };
    let lo = at.off.saturating_sub(LINE_RADIUS_CELLS);
    let hi = at.off.saturating_add(LINE_RADIUS_CELLS);
    let cap = usize::try_from(hi.saturating_sub(lo).saturating_add(1)).unwrap_or(0);
    let mut chars: Vec<char> = Vec::new();
    if chars.try_reserve(cap).is_err() {
        return cell;
    }
    let mut off = 0_u32;
    for (cluster, w) in clusters(got.text(), got.mode(), CLUSTER_LIMITS) {
        if off > hi {
            break;
        }
        let w = u32::from(w.clamp(1, 2));
        let c = cell_char(cluster);
        for k in 0..w {
            let o = off.saturating_add(k);
            if o >= lo && o <= hi {
                chars.push(c);
            }
        }
        off = off.saturating_add(w);
    }
    let idx = usize::try_from(at.off.saturating_sub(lo)).unwrap_or(usize::MAX);
    let c = chars.get(idx).copied().unwrap_or(' ');
    if press && c == ' ' {
        return line;
    }
    let r = word_bounds(&chars, idx);
    Bounds {
        first: Pos {
            line: at.line,
            off: lo.saturating_add(to_u32(*r.start())),
        },
        last: Pos {
            line: at.line,
            off: lo.saturating_add(to_u32(*r.end())),
        },
    }
}

/// A unit reads the line under the pointer and nothing else; the line asked for is always
/// copied, so a zero budget copies that line alone, not the tail around it.
const UNIT_WINDOW_BYTES: usize = 0;

/// The cells a press (`press`) or a drag step at `at` covers at `g`. Any read failure degrades
/// to the cell: a press is never lost to a corrupt block or a failed reserve.
pub(super) fn bounds_at(
    set: &ScreenSet,
    key: ScreenKey,
    at: Pos,
    g: Granularity,
    press: bool,
    cache: &mut BlockCache,
) -> Bounds {
    let cell = Bounds {
        first: at,
        last: at,
    };
    if g == Granularity::Char {
        return cell;
    }
    let screen = set.get(key);
    let Ok(lines) = screen.lines_from(set.tables(), at.line, UNIT_WINDOW_BYTES) else {
        return cell;
    };
    let Ok(got) = lines.space().line_free(at.line.get(), cache) else {
        return cell;
    };
    let width = u32::from(screen.size().cols).max(1);
    let line = line_unit(at, got.as_ref().map_or(0, |l| l.cells()), width);
    match (g, got) {
        (Granularity::Line, _) => line,
        (_, Some(got)) => word_unit(&got, at, press, line),
        (_, None) if press => line,
        (_, None) => cell,
    }
}
