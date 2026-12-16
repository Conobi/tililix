//! The printer: the ASCII fast path, narrow and wide cells, wrapping.

use crate::engine::charset::map_scalar;
use crate::engine::coord::{advance, limit_of, sat_add, sat_sub};
use crate::engine::cursor::{self, IndexKind};
use crate::engine::edit::{self, keep_flags};
use crate::engine::modes::Mode;
use crate::engine::pen::{cell_attrs, fill_of};
use crate::engine::scroll::{self, Ctx};
use crate::engine::state::ClusterMemo;
use crate::parser::{CharsetId, StatusDisplay};
use crate::storage::{
    Cell, Content, ExtendResult, Fill, PutOutcome, Semantic, Size, Tables, Wide, MAX_CLUSTER_BYTES,
    MAX_CLUSTER_SCALARS,
};
use crate::unicode::{
    legacy_attaches, print_width, printable_ascii_prefix, ClusterLimits, ClusterScan, ScanStep,
    WidthEffect,
};

const LIMITS: ClusterLimits = ClusterLimits {
    max_scalars: MAX_CLUSTER_SCALARS,
    max_bytes: MAX_CLUSTER_BYTES,
};

/// Where the next cell goes: the cursor and the last column it may reach.
#[derive(Clone, Copy)]
struct Place {
    row: u16,
    col: u16,
    limit: u16,
}

#[inline]
fn place(cx: &Ctx<'_>) -> Place {
    let c = cx.term.screen_state().cursor;
    Place {
        row: c.row,
        col: c.col,
        limit: limit_of(c.col, cx.term.region.right, cx.term.size.cols),
    }
}

/// The status line's output is discarded.
#[inline]
fn discarded(cx: &Ctx<'_>) -> bool {
    cx.term.status_display == StatusDisplay::StatusLine
}

/// Whether a run of printable ASCII can skip the per-scalar path: ASCII charset with no pending single
/// shift (a shift changes the probe copy), no IRM.
fn fast_eligible(cx: &Ctx<'_>) -> bool {
    let st = cx.term.screen_state();
    let mut probe = st.charsets;
    probe.resolve_for_print() == CharsetId::Ascii
        && probe == st.charsets
        && !cx.term.modes.get(Mode::Insert)
}

/// Length of the leading run of printable ASCII.
#[inline]
fn ascii_run(text: &str) -> usize {
    printable_ascii_prefix(text.as_bytes())
}

/// Prints decoded text: printable ASCII in runs, everything else one scalar at a time.
pub(crate) fn print_text(cx: &mut Ctx<'_>, text: &str) {
    debug_assert!(cx.screen.key() == cx.term.active);
    if discarded(cx) {
        return;
    }
    let fast = fast_eligible(cx);
    let mut rest = text;
    while !rest.is_empty() {
        let run = if fast { ascii_run(rest) } else { 0 };
        if run > 0 {
            let (Some(head), Some(tail)) = (rest.get(..run), rest.get(run..)) else {
                break;
            };
            run_ascii(cx, head.as_bytes());
            rest = tail;
        } else {
            let mut chars = rest.chars();
            let Some(c) = chars.next() else {
                break;
            };
            print_one(cx, c);
            rest = chars.as_str();
        }
    }
}

/// Resolves a pending wrap before the next cell: wraps, or just forgets it when autowrap is off.
#[inline]
fn settle_pending(cx: &mut Ctx<'_>, wrap_on: bool) {
    if !cx.term.screen_state().cursor.pending_wrap {
        return;
    }
    if wrap_on {
        wrap_line(cx);
    } else {
        cx.term.screen_state_mut().cursor.pending_wrap = false;
    }
}

/// Before a write over the left-edge cells of `row`: when it breaks a wide pair there, a spacer head ending
/// the row above is stale, so it becomes a narrow blank (the row above keeps its `wrap`), as in libghostty.
/// `new` is the kind of the cell being written: writing the same kind over a cell leaves its pair alone.
fn release_stale_head(cx: &mut Ctx<'_>, row: u16, col: u16, new: Wide) {
    let cols = cx.term.size.cols;
    if row == 0 || col > 1 || cols < 2 {
        return;
    }
    let breaks = match cx.screen.grid().cell(row, col).wide() {
        Wide::Wide => new != Wide::Wide && sat_add(col, 1) < cols,
        Wide::SpacerTail => new != Wide::SpacerTail,
        _ => false,
    };
    let above = row.saturating_sub(1);
    let last = cols.saturating_sub(1);
    if breaks && cx.screen.grid().cell(above, last).wide() == Wide::SpacerHead {
        keep_flags(cx.screen.grid_mut(), above, false, |g| {
            g.erase_cells(above, last..cols, Fill::BLANK);
        });
    }
}

/// Writes printable ASCII from the cursor, wrapping as needed. One `put_ascii` per row segment.
fn run_ascii(cx: &mut Ctx<'_>, bytes: &[u8]) {
    let style = cx.term.screen_state_mut().pen.style.id(&mut *cx.tables);
    let attrs = cell_attrs(&cx.term.screen_state().pen);
    let wrap_on = cx.term.modes.get(Mode::Wraparound);
    let mut rest = bytes;
    while !rest.is_empty() {
        settle_pending(cx, wrap_on);
        let at = place(cx);
        let room = usize::from(sat_add(sat_sub(at.limit, at.col), 1));
        let Some(chunk) = rest.get(..room.min(rest.len())) else {
            break;
        };
        release_stale_head(cx, at.row, at.col, Wide::Narrow);
        if chunk.len() > 1 {
            release_stale_head(cx, at.row, sat_add(at.col, 1), Wide::Narrow);
        }
        let wrote = cx
            .screen
            .grid_mut()
            .put_ascii(at.row, at.col, chunk, style, attrs);
        if wrote == 0 {
            break;
        }
        let (col, pending) = advance(at.col, wrote, at.limit);
        let c = &mut cx.term.screen_state_mut().cursor;
        c.col = col;
        c.pending_wrap = pending;
        rest = rest.get(usize::from(wrote)..).unwrap_or_default();
    }
    cx.term.previous_char = bytes.last().map(|&b| char::from(b));
}

/// The wrap: mark the row at the screen edge, index with the prompt bookkeeping suspended, mark the new row,
/// and return to the left margin.
fn wrap_line(cx: &mut Ctx<'_>) {
    let at = place(cx);
    let at_edge = at.col == cx.term.size.cols.saturating_sub(1);
    if at_edge {
        let g = cx.screen.grid_mut();
        let flags = g.row_flags(at.row).with_wrap(true);
        g.set_row_flags(at.row, flags);
    }
    let (semantic, clear_eol) = {
        let pen = &mut cx.term.screen_state_mut().pen;
        let saved = (pen.semantic, pen.semantic_clear_eol);
        pen.semantic = Semantic::Output;
        pen.semantic_clear_eol = false;
        saved
    };
    scroll::index_step(cx, IndexKind::Index);
    {
        let pen = &mut cx.term.screen_state_mut().pen;
        pen.semantic = semantic;
        pen.semantic_clear_eol = clear_eol;
    }
    let row = cx.term.screen_state().cursor.row;
    if at_edge {
        // libghostty marks the cursor's row even when the index left the cursor on it (a scroll at the bottom
        // margin, or a cursor outside the column band).
        let g = cx.screen.grid_mut();
        let flags = g.row_flags(row).with_wrap_continuation(true);
        g.set_row_flags(row, flags);
    }
    // libghostty's index epilogue marks the new row for a prompt pen, and for an input pen unless the mark
    // is about to end at the line end (`semantic_clear_eol`).
    let marked = match semantic {
        Semantic::Prompt => true,
        Semantic::Input => !clear_eol,
        _ => false,
    };
    if marked {
        scroll::mark_continuation(cx.screen, row);
    }
    let left = cx.term.region.left;
    cursor::set(cx.term, row, left);
}

/// The cell a wide scalar cannot use: a spacer head at the screen edge (which also sets `wrap`), a blank at a margin.
fn blank_for_wide(cx: &mut Ctx<'_>, at: Place) {
    let fill = fill_of(&cx.term.screen_state().pen, cx.tables, false);
    let cols = cx.term.size.cols;
    if at.col == cols.saturating_sub(1) {
        cx.screen.grid_mut().erase_cells(at.row, at.col..cols, fill);
        let style = cx.term.screen_state_mut().pen.style.id(&mut *cx.tables);
        let attrs = cell_attrs(&cx.term.screen_state().pen);
        cx.screen
            .grid_mut()
            .set_spacer_head_with(at.row, style, attrs);
    } else {
        cx.screen
            .grid_mut()
            .erase_cells(at.row, at.col..sat_add(at.col, 1), fill);
    }
}

/// Row flags a scalar implies: the width mode it was measured in, and Kitty placeholders.
fn flag_row(cx: &mut Ctx<'_>, row: u16, c: char) {
    let legacy = u32::from(c) > 0xFF && !cx.term.modes.get(Mode::GraphemeCluster);
    let placeholder = c == '\u{10EEEE}';
    if !legacy && !placeholder {
        return;
    }
    let g = cx.screen.grid_mut();
    let mut flags = g.row_flags(row);
    if legacy {
        flags = flags.with_legacy_width(true);
    }
    if placeholder {
        flags = flags.with_kitty_placeholder(true);
    }
    g.set_row_flags(row, flags);
}

/// The cell a mark or joiner extends: before the cursor, or under it while a wrap is pending (autowrap on),
/// or under it at the last column with autowrap off; a spacer tail points at its head.
fn previous_cell(cx: &Ctx<'_>) -> Option<(u16, u16, Cell)> {
    let at = place(cx);
    let pending = cx.term.screen_state().cursor.pending_wrap;
    let grid = cx.screen.grid();
    let left = if cx.term.modes.get(Mode::Wraparound) {
        u16::from(!pending)
    } else if at.col == at.limit {
        u16::from(grid.cell(at.row, at.col).content() == Content::EMPTY)
    } else {
        1
    };
    // libghostty joins only when the cursor is past column 0 (`cursor.x > 0`), even with a pending wrap.
    if at.col == 0 || left > at.col {
        return None;
    }
    holder(cx, at.row, sat_sub(at.col, left))
}

/// The cell at `col` that can hold a mark: a spacer tail redirects to its head, a blank or spacer head holds nothing.
fn holder(cx: &Ctx<'_>, row: u16, col: u16) -> Option<(u16, u16, Cell)> {
    let grid = cx.screen.grid();
    let mut col = col;
    let mut cell = grid.cell(row, col);
    if cell.wide() == Wide::SpacerTail && col > 0 {
        col = sat_sub(col, 1);
        cell = grid.cell(row, col);
    }
    let usable = cell.content() != Content::EMPTY
        && !matches!(cell.wide(), Wide::SpacerHead | Wide::SpacerTail);
    usable.then_some((row, col, cell))
}

/// The text a cell holds: its first scalar and the marks after it.
fn first_and_marks<'t>(cell: &Cell, tables: &'t Tables) -> (Option<char>, &'t str) {
    match cell.cluster_index() {
        Some(index) => {
            let text = tables.cluster(index);
            let first = text.chars().next();
            let rest = text.get(first.map_or(0, char::len_utf8)..).unwrap_or("");
            (first, rest)
        }
        None => (cell.scalar(), ""),
    }
}

/// A scan positioned after everything the cell already holds: the memo of the last join when it is for this
/// very pooled string, else a replay of the cell's scalars.
fn replay(cx: &Ctx<'_>, cell: &Cell) -> Option<ClusterScan> {
    if let Some(index) = cell.cluster_index() {
        if let (Some(memo), Some(text)) =
            (&cx.term.scratch.cluster_scan, cx.tables.cluster_arc(index))
        {
            if crate::sync::Arc::ptr_eq(&memo.text, &text) {
                return Some(memo.scan);
            }
        }
    }
    replay_cells(cell, cx.tables)
}

fn replay_cells(cell: &Cell, tables: &Tables) -> Option<ClusterScan> {
    let (first, marks) = first_and_marks(cell, tables);
    let mut scan = ClusterScan::start(u32::from(first?), LIMITS);
    for m in marks.chars() {
        scan.absorb(u32::from(m));
    }
    Some(scan)
}

/// Appends `c` to the cell's cluster; a refused mark is dropped.
fn extend(cx: &mut Ctx<'_>, row: u16, col: u16, c: char) {
    let outcome = cx
        .screen
        .grid_mut()
        .extend_cell(&mut *cx.tables, row, col, c);
    debug_assert!(matches!(
        outcome,
        ExtendResult::Extended | ExtendResult::ClusterFull | ExtendResult::NoCell
    ));
}

/// Tries to make `c` part of the previous cell's cluster; true when `c` was consumed (joined or dropped).
fn join_cluster(cx: &mut Ctx<'_>, c: char) -> bool {
    let Some((row, col, cell)) = previous_cell(cx) else {
        return false;
    };
    let Some(mut scan) = replay(cx, &cell) else {
        return false;
    };
    match scan.push(u32::from(c)) {
        ScanStep::Break => false,
        ScanStep::Ignore | ScanStep::Full => true,
        ScanStep::Join(effect) => {
            apply_join(cx, row, col, c, effect);
            remember(cx, row, col, scan);
            true
        }
    }
}

/// Keeps `scan` for the cluster now at `(row, col)`, when the join left one there.
fn remember(cx: &mut Ctx<'_>, row: u16, col: u16, scan: ClusterScan) {
    let text = cx
        .screen
        .grid()
        .cell(row, col)
        .cluster_index()
        .and_then(|index| cx.tables.cluster_arc(index))
        // A refused extension leaves the old text, which the advanced scan no longer describes.
        .filter(|text| text.len() == scan.bytes());
    cx.term.scratch.cluster_scan = text.map(|text| ClusterMemo { text, scan });
}

fn apply_join(cx: &mut Ctx<'_>, row: u16, col: u16, c: char, effect: WidthEffect) {
    let wrap_on = cx.term.modes.get(Mode::Wraparound);
    // The last usable column is the cursor's, as libghostty reads it before stepping back to the base: a
    // cursor right of the margin lets the cell grow past it.
    let limit = place(cx).limit;
    let base = cx.screen.grid().cell(row, col).wide();
    match effect {
        WidthEffect::Ignore | WidthEffect::NoChange => extend(cx, row, col, c),
        // Only a base that was wide changes anything: the cursor moves back one cell and any wrap ends.
        WidthEffect::Narrow if base != Wide::Wide => extend(cx, row, col, c),
        WidthEffect::Narrow => {
            cx.screen.grid_mut().narrow_to_narrow(row, col);
            extend(cx, row, col, c);
            let next = sat_add(col, 1).min(limit);
            cursor::set(cx.term, row, next);
        }
        WidthEffect::Wide if base == Wide::Wide => extend(cx, row, col, c),
        WidthEffect::Wide => {
            if sat_add(col, 1) <= limit {
                if cx.screen.grid_mut().widen_to_wide(row, col).is_ok() {
                    extend(cx, row, col, c);
                    let (next, pending) = advance(col, 2, limit);
                    let st = &mut cx.term.screen_state_mut().cursor;
                    st.col = next;
                    st.pending_wrap = pending;
                } else {
                    extend(cx, row, col, c);
                }
            } else if wrap_on {
                rewrap_wide(cx, row, col, c);
            } else {
                extend(cx, row, col, c);
            }
        }
    }
}

/// A cluster that became wide on the last usable column: blank that cell, wrap, and write the whole
/// cluster, widened, at the start of the next line in the current pen style.
fn rewrap_wide(cx: &mut Ctx<'_>, row: u16, col: u16, c: char) {
    let mut buf = [0u8; MAX_CLUSTER_BYTES.saturating_add(4)];
    let mut len = 0usize;
    {
        let cell = cx.screen.grid().cell(row, col);
        let (first, marks) = first_and_marks(&cell, &*cx.tables);
        let mut push = |s: &str| {
            if let Some(dst) = buf.get_mut(len..len.saturating_add(s.len())) {
                dst.copy_from_slice(s.as_bytes());
                len = len.saturating_add(s.len());
            }
        };
        let mut one = [0u8; 4];
        if let Some(f) = first {
            push(f.encode_utf8(&mut one));
        }
        push(marks);
        push(c.encode_utf8(&mut one));
    }
    let limit = limit_of(col, cx.term.region.right, cx.term.size.cols);
    blank_for_wide(cx, Place { row, col, limit });
    wrap_line(cx);
    let at = place(cx);
    if at.col >= at.limit {
        return;
    }
    let Some(text) = buf.get(..len).and_then(|b| core::str::from_utf8(b).ok()) else {
        return;
    };
    let style = cx.term.screen_state_mut().pen.style.id(&mut *cx.tables);
    let attrs = cell_attrs(&cx.term.screen_state().pen);
    let outcome =
        cx.screen
            .grid_mut()
            .put_cluster(&mut *cx.tables, at.row, at.col, text, 2, style, attrs);
    if outcome == PutOutcome::NoRoom {
        return;
    }
    let (next, pending) = advance(at.col, 2, at.limit);
    let st = &mut cx.term.screen_state_mut().cursor;
    st.col = next;
    st.pending_wrap = pending;
}

/// Legacy width (mode 2027 off): a zero-width scalar attaches when `legacy_attaches` says so, else it is dropped.
///
/// The look-back is libghostty's legacy one: the cell before the cursor, or the cursor cell while a wrap is
/// pending with autowrap on; nothing at column 0.
fn legacy_attach(cx: &mut Ctx<'_>, c: char) {
    let at = place(cx);
    let pending = cx.term.screen_state().cursor.pending_wrap;
    let left = u16::from(!(cx.term.modes.get(Mode::Wraparound) && pending));
    if at.col == 0 && left == 1 {
        return;
    }
    let Some((row, col, cell)) = holder(cx, at.row, sat_sub(at.col, left)) else {
        return;
    };
    let (first, _) = first_and_marks(&cell, &*cx.tables);
    if first.is_some_and(|f| legacy_attaches(u32::from(f), u32::from(c))) {
        extend(cx, row, col, c);
    }
}

/// Prints one scalar: charset, width, cluster join or legacy attach, wrap, IRM, the wide-at-edge rule, the write, the advance.
pub(crate) fn print_one(cx: &mut Ctx<'_>, c: char) {
    debug_assert!(cx.screen.key() == cx.term.active);
    if discarded(cx) {
        return;
    }
    let set = cx.term.screen_state_mut().charsets.resolve_for_print();
    let width = print_width(u32::from(c));
    if u32::from(c) > 0xFF {
        if cx.term.modes.get(Mode::GraphemeCluster) {
            if join_cluster(cx, c) {
                return;
            }
        } else if width == 0 {
            legacy_attach(cx, c);
            return;
        }
    }
    if width == 0 {
        return;
    }
    cx.term.previous_char = Some(c);
    write_cell(cx, c, map_scalar(set, c), width);
}

/// Writes a measured scalar at the cursor.
fn write_cell(cx: &mut Ctx<'_>, scalar: char, glyph: char, width: u8) {
    let wrap_on = cx.term.modes.get(Mode::Wraparound);
    settle_pending(cx, wrap_on);
    // Like libghostty, no insert when the cell would end past the last screen column (it would also
    // clear the row's wrap flag for nothing).
    let insert_room =
        sat_add(cx.term.screen_state().cursor.col, u16::from(width)) < cx.term.size.cols;
    if cx.term.modes.get(Mode::Insert) && insert_room {
        edit::insert_chars(cx, u16::from(width));
    }
    let mut at = place(cx);
    let mut width = width;
    if width > 1 && at.limit <= cx.term.region.left {
        // A one-column band has no room for a wide cell and never wraps for one: libghostty writes a
        // pen blank and advances by one.
        let fill = fill_of(&cx.term.screen_state().pen, cx.tables, false);
        cx.screen
            .grid_mut()
            .erase_cells(at.row, at.col..sat_add(at.col, 1), fill);
        let (col, pending) = advance(at.col, 1, at.limit);
        let c = &mut cx.term.screen_state_mut().cursor;
        c.col = col;
        c.pending_wrap = pending;
        return;
    }
    if width > 1 && at.col >= at.limit {
        if !wrap_on {
            return;
        }
        blank_for_wide(cx, at);
        wrap_line(cx);
        at = place(cx);
        if at.col >= at.limit {
            return;
        }
    }
    width = width.min(2);
    let kind = if width > 1 { Wide::Wide } else { Wide::Narrow };
    release_stale_head(cx, at.row, at.col, kind);
    if width > 1 {
        release_stale_head(cx, at.row, sat_add(at.col, 1), Wide::SpacerTail);
    }
    let style = cx.term.screen_state_mut().pen.style.id(&mut *cx.tables);
    let attrs = cell_attrs(&cx.term.screen_state().pen);
    if cx
        .screen
        .grid_mut()
        .put(at.row, at.col, glyph, width, style, attrs)
        == PutOutcome::NoRoom
    {
        return;
    }
    flag_row(cx, at.row, scalar);
    let (col, pending) = advance(at.col, u16::from(width), at.limit);
    let c = &mut cx.term.screen_state_mut().cursor;
    c.col = col;
    c.pending_wrap = pending;
}

/// Most repeats the sequences of one feed may cost per input byte.
const REP_RATE: u64 = 64;

/// What REP may still print during one feed: one screen plus 64 cells per byte fed.
pub(crate) struct RepBudget {
    remaining: u64,
}

impl RepBudget {
    /// A budget of exactly `remaining` cells.
    pub(crate) fn new(remaining: u64) -> RepBudget {
        RepBudget { remaining }
    }

    /// The allowance of a feed of `bytes_fed` bytes on a grid of `size`.
    pub(crate) fn per_feed(size: Size, bytes_fed: usize) -> RepBudget {
        let screen = u64::from(size.rows).saturating_mul(u64::from(size.cols));
        let bytes = u64::try_from(bytes_fed).unwrap_or(u64::MAX);
        RepBudget {
            remaining: screen.saturating_add(bytes.saturating_mul(REP_RATE)),
        }
    }

    /// Cells still allowed.
    pub(crate) fn remaining(&self) -> u64 {
        self.remaining
    }
}

/// Prints `c` `n` times, ASCII in runs.
fn emit(cx: &mut Ctx<'_>, c: char, n: u64) {
    match u8::try_from(c).ok().filter(|b| (0x20..=0x7E).contains(b)) {
        Some(byte) => {
            let chunk = [byte; 256];
            let mut left = n;
            while left > 0 {
                let k = usize::try_from(left.min(256)).unwrap_or(256);
                if let Some(text) = chunk.get(..k).and_then(|b| core::str::from_utf8(b).ok()) {
                    print_text(cx, text);
                }
                left = left.saturating_sub(256);
            }
        }
        None => {
            for _ in 0..n {
                print_one(cx, c);
            }
        }
    }
}

/// REP: the previous scalar again. Up to one screen plus one row it prints every repeat. Past that the
/// screen is uniform and the printer's state repeats every `period` prints, so only the count modulo that
/// period is printed on top, which leaves the cursor where libghostty's full count leaves it. The work
/// stays bounded by the grid and by the feed's budget.
pub(crate) fn repeat(cx: &mut Ctx<'_>, budget: &mut RepBudget, count: u16) {
    if discarded(cx) {
        return;
    }
    let Some(c) = cx.term.previous_char else {
        return;
    };
    let want = u64::from(count.max(1));
    let cells = u64::from(cx.term.size.rows).saturating_mul(u64::from(cx.term.size.cols));
    let steady = cells.saturating_add(u64::from(cx.term.size.cols));
    let take = |budget: &mut RepBudget, n: u64| {
        let n = n.min(budget.remaining);
        budget.remaining = budget.remaining.saturating_sub(n);
        n
    };
    let first = take(budget, want.min(steady));
    emit(cx, c, first);
    if want <= steady || first < steady {
        return;
    }
    let state = |cx: &Ctx<'_>| {
        let cur = &cx.term.screen_state().cursor;
        (cur.col, cur.pending_wrap)
    };
    let start = state(cx);
    let mut period = 0u64;
    let limit = u64::from(cx.term.size.cols).saturating_add(2);
    while period < limit && take(budget, 1) == 1 {
        print_one(cx, c);
        period = period.saturating_add(1);
        if state(cx) == start {
            break;
        }
    }
    if period == 0 || state(cx) != start {
        return;
    }
    let extra = take(
        budget,
        want.saturating_sub(steady).checked_rem(period).unwrap_or(0),
    );
    emit(cx, c, extra);
}
