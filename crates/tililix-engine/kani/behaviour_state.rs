//! Kani harnesses of the behaviour state: coordinate kernels, margin bands, tab scans, the mode
//! table, the title ring and the repeat cap. Run by the coordinator through `scripts/kani-check.sh`.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use super::coord::{advance, clamp, limit_of, room, sat_add, sat_sub};
use super::cursor::{cr_col, cub, cud, cuf, cuu, repeat_cap};
use super::modes::{Mode, ModeSet};
use super::region::band;
use super::state::RingState;
use super::tabs::{bit_at, scan_next, scan_prev};

/// Property: cursor-kernels-stay-in-the-grid.
///
/// CUU/CUD/CUF/CUB stay in the grid and never cross the margin they started inside; CR lands on the
/// left margin or column 0. Rule: libghostty `cursorUp`/`cursorDown`/`cursorRight`/`cursorLeft` and
/// `carriageReturn`. Bounds: any `u16` size, count and position (no bound, so no small-scope argument).
#[kani::proof]
fn behaviour_state_cursor_kernels_stay_in_the_grid() {
    let rows: u16 = kani::any_where(|r: &u16| *r >= 1);
    let top: u16 = kani::any_where(|t: &u16| *t < rows);
    let bottom: u16 = kani::any_where(|b: &u16| *b >= top && *b < rows);
    let row: u16 = kani::any_where(|r: &u16| *r < rows);
    let n: u16 = kani::any();
    let up = cuu(row, top, n);
    let down = cud(row, bottom, n, rows);
    kani::assert(
        up <= row && down >= row && down < rows,
        "vertical stays in the grid and monotone",
    );
    if row >= top {
        kani::assert(up >= top, "inside: CUU never crosses the top margin");
        kani::cover!(up == top && row > top, "stopped at the top margin");
    } else {
        kani::cover!(up < row, "moved above the region");
    }
    if row <= bottom {
        kani::assert(
            down <= bottom,
            "inside: CUD never crosses the bottom margin",
        );
        kani::cover!(
            down == bottom && row < bottom,
            "stopped at the bottom margin"
        );
    }
    let cols: u16 = kani::any_where(|c: &u16| *c >= 1);
    let left: u16 = kani::any_where(|l: &u16| *l < cols);
    let right: u16 = kani::any_where(|r: &u16| *r >= left && *r < cols);
    let col: u16 = kani::any_where(|c: &u16| *c < cols);
    let f = cuf(col, right, n, cols);
    let b = cub(col, left, n, cols);
    kani::assert(
        f >= col && f < cols && b <= col,
        "horizontal stays in the grid and monotone",
    );
    if col <= right {
        kani::assert(f <= right, "inside: CUF never crosses the right margin");
    }
    if col >= left {
        kani::assert(b >= left, "inside: CUB never crosses the left margin");
        kani::cover!(b == left && col > left, "stopped at the left margin");
    } else {
        kani::cover!(b < col, "moved left of the margins");
    }
    let origin: bool = kani::any();
    let cr = cr_col(col, left, origin);
    kani::assert(
        cr == left || cr == 0,
        "CR goes to the left margin or column 0",
    );
    if origin {
        kani::assert(cr == left, "origin mode always goes to the left margin");
    }
    kani::cover!(
        !origin && col < left && cr == 0,
        "CR left of the margins goes to column 0"
    );
    kani::cover!();
}

/// Property: region-band-is-valid-or-rejected.
///
/// `band` returns an ordered band inside the grid or rejects the request. Rule: libghostty
/// `setTopAndBottomMargin` / `setLeftAndRightMargin` (the band is valid only when `first < last`).
/// Bounds: any `u16` length and request.
#[kani::proof]
fn behaviour_state_region_band_is_valid_or_rejected() {
    let len: u16 = kani::any_where(|l: &u16| *l >= 1);
    let first: Option<u16> = kani::any();
    let last: Option<u16> = kani::any();
    match band(first, last, len) {
        Some((t, b)) => {
            kani::assert(
                t < b && b < len,
                "a returned band is ordered and inside the grid",
            );
            kani::cover!(t > 0, "a band that does not start at the edge");
            kani::cover!(
                first.is_none() && last.is_none() && b == len - 1,
                "no request: the full band"
            );
        }
        None => {
            kani::cover!(
                first.is_some() && last.is_some(),
                "an explicit request refused"
            );
        }
    }
    kani::cover!();
}

/// Property: coord-helpers-are-total.
///
/// The saturating helpers are total and keep their ranges; `limit_of` is never left of the cursor.
/// Rule: the engine's coordinate helpers (no libghostty counterpart). Bounds: any `u16`.
#[kani::proof]
fn behaviour_state_coord_helpers_are_total() {
    let (a, b, c): (u16, u16, u16) = (kani::any(), kani::any(), kani::any());
    kani::assert(
        sat_add(a, b) >= a && sat_sub(a, b) <= a,
        "saturating ops are monotone",
    );
    kani::assert(
        room(a, b) == b.saturating_sub(a),
        "room is the saturating difference",
    );
    let r = clamp(a, b, c);
    if b <= c {
        kani::assert(b <= r && r <= c, "clamp stays in a valid range");
        kani::cover!(a < b && r == b, "raised to the low bound");
        kani::cover!(a > c && r == c, "lowered to the high bound");
    } else {
        kani::assert(r == b, "an inverted range gives the low bound");
        kani::cover!(a != b, "an inverted range with an outside value");
    }
    if a < c && b < c {
        kani::assert(
            limit_of(a, b, c) >= a,
            "the cursor is never right of its own limit",
        );
        kani::assert(limit_of(a, b, c) < c, "the limit is a column of the grid");
        kani::cover!(a > b, "right of the margin: the grid edge");
    }
    kani::cover!();
}

/// Property: advance-sets-pending-wrap-iff-the-limit-is-reached.
///
/// `advance` sets pending wrap exactly when the last cell of the line is filled and never passes
/// the limit. Rule: libghostty `printCell` / `print` (pending wrap at `right_limit - 1`).
/// Bounds: any `u16` column, count and limit.
#[kani::proof]
fn behaviour_state_advance_sets_pending_wrap_iff_the_limit_is_reached() {
    let limit: u16 = kani::any();
    let col: u16 = kani::any_where(|c: &u16| *c <= limit);
    let n: u16 = kani::any_where(|n: &u16| *n >= 1);
    let (new_col, pending) = advance(col, n, limit);
    let end = u32::from(col) + u32::from(n) - 1;
    kani::assert(new_col <= limit, "never past the limit");
    kani::assert(
        pending == (end >= u32::from(limit)),
        "pending iff the last cell was filled",
    );
    if !pending {
        kani::assert(
            u32::from(new_col) == end + 1,
            "the cursor sits after the last written cell",
        );
    }
    kani::cover!(pending && n > 1, "a run that reaches the limit");
    kani::cover!(!pending && n > 1, "a run that stops short");
    kani::cover!(pending && col == limit, "a write on the last column");
    kani::cover!();
}

/// Property: tab-scans-find-the-nearest-stop.
///
/// The tab scans return the nearest stop inside their window and skip none. Rule: libghostty
/// `tabstops.zig` (`next`, `prev`) and the tab motions. Bounds: two words (`cols` 66..=128) and a
/// window of at most 7 columns that straddles the word boundary at column 64 (`unwind(9)`). Small
/// scope: each scan loops one column at a time and reads a bit through `bit_at`; the only
/// width-dependent logic is the word index and the clamp to `cols - 1`, and the window crosses
/// the one boundary that exercises both, so a longer window or more words repeat the same step.
#[kani::proof]
#[kani::unwind(9)]
fn behaviour_state_tab_scans_find_the_nearest_stop() {
    let words: [u64; 2] = kani::any();
    let cols: u16 = kani::any_where(|c: &u16| (66..=128).contains(c));
    let from: u16 = kani::any_where(|c: &u16| (60..=66).contains(c));
    let reach: u16 = kani::any_where(|d: &u16| *d <= 6);
    let limit = from + reach;
    let end = if limit < cols - 1 { limit } else { cols - 1 };
    match scan_next(&words, cols, from, limit) {
        Some(s) => {
            kani::assert(
                s > from && s <= end && bit_at(&words, cols, s),
                "next is a stop inside (from, limit]",
            );
            for c in (from + 1)..s {
                kani::assert(!bit_at(&words, cols, c), "no stop was skipped");
            }
            kani::cover!(s > from + 1, "skips empty columns");
            kani::cover!(
                from < 64 && s >= 64,
                "a stop found across the word boundary"
            );
        }
        None => {
            for c in (from + 1)..=end {
                kani::assert(
                    !bit_at(&words, cols, c),
                    "None means the window holds no stop",
                );
            }
            kani::cover!(from < end, "a non-empty window without a stop");
        }
    }
    let back_from: u16 = kani::any_where(|c: &u16| (64..=70).contains(c) && *c < cols);
    let back: u16 = kani::any_where(|d: &u16| *d <= 6);
    let floor = back_from - back;
    match scan_prev(&words, cols, back_from, floor) {
        Some(p) => {
            kani::assert(
                p < back_from && p >= floor && bit_at(&words, cols, p),
                "prev is a stop inside [floor, from)",
            );
            for c in (p + 1)..back_from {
                kani::assert(!bit_at(&words, cols, c), "no stop was skipped going back");
            }
            kani::cover!(p < 64, "a stop found across the word boundary going back");
        }
        None => {
            for c in floor..back_from {
                kani::assert(
                    !bit_at(&words, cols, c),
                    "None means the window holds no stop",
                );
            }
            kani::cover!(back > 0, "a non-empty backward window without a stop");
        }
    }
    kani::cover!();
}

/// Property: mode-set-round-trip.
///
/// `ModeSet` set and clear are exact for every mode, and each number and side maps back to its mode.
/// Rule: libghostty `modes.zig` (one bit per mode, `modeFromInt`). Bounds: all 43 modes, chosen by
/// index; the proof is over every set value (any 64-bit pattern), so no small-scope argument.
#[kani::proof]
fn behaviour_state_mode_set_round_trip() {
    let i: usize = kani::any_where(|i: &usize| *i < Mode::COUNT);
    let m = Mode::ALL[i];
    kani::assert(
        Mode::from_number(m.ansi(), m.number()) == Some(m),
        "number maps back to the mode",
    );
    let any = ModeSet::from_bits_for_proof(kani::any());
    kani::assert(
        any.with(m, true).get(m) && !any.with(m, false).get(m),
        "set and clear are exact",
    );
    let j: usize = kani::any_where(|j: &usize| *j < Mode::COUNT && *j != i);
    let o = Mode::ALL[j];
    kani::assert(
        any.with(m, true).get(o) == any.get(o),
        "other modes are unchanged",
    );
    kani::cover!(any.get(m), "a mode already set");
    kani::cover!(!any.get(m), "a mode not set");
    kani::cover!(m.ansi(), "an ANSI mode");
}

/// Property: ring-invariant-holds-initially.
///
/// Initially: the empty title ring satisfies `top < cap` and `len <= cap`. Pair 1 of 2 (the
/// invariant; pair 2 is the next harness). Rule: the title stack is a bounded ring (an invariant of
/// the engine, no libghostty counterpart). Bounds: `cap` 1..=10, the production depth and maximum.
#[kani::proof]
fn behaviour_state_ring_invariant_holds_initially() {
    let cap: u8 = kani::any_where(|c: &u8| *c >= 1 && *c <= 10);
    let r = RingState::default();
    kani::assert(
        r.top_for_proof() < cap && r.len() <= cap,
        "the empty ring satisfies the invariant",
    );
    kani::cover!(cap == 10, "the production depth");
    kani::cover!();
}

/// Property: ring-invariant-is-preserved-by-one-step.
///
/// One push or pop preserves the ring invariant and returns a slot below `cap`. Pair 2 of 2.
/// Bounds: `cap` 1..=10. Small scope: the arithmetic is `top + 1` and `top - 1` with a wrap at
/// `cap`, identical for every cap, and 10 is the production value.
#[kani::proof]
fn behaviour_state_ring_invariant_is_preserved_by_one_step() {
    let cap: u8 = kani::any_where(|c: &u8| *c >= 1 && *c <= 10);
    let top: u8 = kani::any_where(|t: &u8| *t < cap);
    let len: u8 = kani::any_where(|l: &u8| *l <= cap);
    let mut r = RingState::from_parts_for_proof(top, len);
    kani::cover!(
        len == cap,
        "a full ring (the assumed invariant is satisfiable)"
    );
    kani::cover!(len == 0, "an empty ring");
    if kani::any() {
        let slot = r.push(cap);
        kani::assert(slot < cap, "push returns a slot below cap");
        kani::assert(r.len() >= 1, "push leaves an entry");
        kani::cover!(len == cap, "push on a full ring overwrites the oldest");
    } else if let Some(slot) = r.pop(cap) {
        kani::assert(slot < cap, "pop returns a slot below cap");
        kani::assert(len >= 1, "pop only succeeds on a non-empty ring");
        kani::cover!(top == 0, "pop wraps below zero");
    } else {
        kani::assert(len == 0, "pop fails only on an empty ring");
    }
    kani::assert(
        r.top_for_proof() < cap && r.len() <= cap,
        "the invariant holds after one step",
    );
    kani::cover!();
}

/// Property: repeat-cap-never-overflows-or-exceeds.
///
/// The repeat cap never exceeds the count or, when the grid has at most 65,535 cells, the cell count.
/// Rule: REP (`CSI b`) is bounded before its loop runs. Bounds: any `u16` count and size.
#[kani::proof]
fn behaviour_state_repeat_cap_never_overflows_or_exceeds() {
    let (count, rows, cols): (u16, u16, u16) = (kani::any(), kani::any(), kani::any());
    let cap = repeat_cap(count, rows, cols);
    let cells = u32::from(rows) * u32::from(cols);
    kani::assert(cap <= count, "never above the count");
    if cells <= u32::from(u16::MAX) {
        kani::assert(u32::from(cap) <= cells, "never above the cell count");
        kani::cover!(
            u32::from(count) > cells && cells > 0,
            "a flood is cut to the cell count"
        );
    } else {
        kani::assert(cap == count, "a grid larger than a u16 count never cuts it");
        kani::cover!(count > 0, "a large grid leaves the count alone");
    }
    kani::cover!();
}
