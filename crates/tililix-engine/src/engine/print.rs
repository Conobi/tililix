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
    Cell, Content, ExtendResult, Fill, PutOutcome, Semantic, Tables, Wide, MAX_CLUSTER_BYTES,
    MAX_CLUSTER_SCALARS,
};
use crate::unicode::{
    breaks_after_scalar, legacy_attaches, props, ClusterLimits, ClusterScan, Printable, Props,
    ScanStep, Text, WidthEffect,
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

/// What the printer knows about the cell before the cursor when it prints a scalar.
#[derive(Clone, Copy)]
enum Pred {
    /// Nothing: a join attempt reads the cell.
    Unknown,
    /// A scalar up to U+00FF (ASCII or Latin-1) that was just stored alone in its cell.
    Low(u8),
    /// A scalar above U+00FF that was just stored alone in its cell, with its properties.
    Lone(Props),
}

impl Pred {
    /// The properties of the lone scalar, when one is known.
    fn props(self) -> Option<Props> {
        match self {
            Pred::Unknown => None,
            Pred::Low(b) => Some(props(u32::from(b))),
            Pred::Lone(p) => Some(p),
        }
    }
}

/// Prints a parser text piece: the scanned ASCII prefix as one run, then the rest.
pub(crate) fn print_event(cx: &mut Ctx<'_>, text: Text<'_>) {
    debug_assert!(cx.screen.key() == cx.term.active);
    if discarded(cx) {
        return;
    }
    if !fast_eligible(cx) {
        for c in text.as_str().chars() {
            print_one(cx, c);
        }
        return;
    }
    let pred = if text.printable().is_empty() {
        Pred::Unknown
    } else {
        run_ascii(cx, text.printable())
    };
    if cx.term.modes.get(Mode::GraphemeCluster) {
        print_rest::<true>(cx, text.tail(), pred);
    } else {
        print_rest::<false>(cx, text.tail(), pred);
    }
}

/// Prints decoded text given as a string: scans its prefix, then as [`print_event`].
pub(crate) fn print_text(cx: &mut Ctx<'_>, text: &str) {
    print_event(cx, Text::new(text));
}

/// The part of a piece after its trusted prefix: ASCII runs found as they come, other scalars one at a time.
fn print_rest<const CLUSTERS: bool>(cx: &mut Ctx<'_>, mut rest: &str, mut pred: Pred) {
    let wrap_on = cx.term.modes.get(Mode::Wraparound);
    while !rest.is_empty() {
        let run = Printable::prefix_of(rest.as_bytes());
        if !run.is_empty() {
            pred = run_ascii(cx, run);
            rest = rest.get(run.len()..).unwrap_or_default();
            continue;
        }
        let mut chars = rest.chars();
        let Some(c) = chars.next() else {
            break;
        };
        let cp = u32::from(c);
        let p = (cp > 0xFF).then(|| props(cp));
        if wrap_on {
            if let Some(first) = member::<CLUSTERS>(p, pred.props()) {
                let used = mixed_run::<CLUSTERS>(cx, rest, first, &mut pred);
                if used > 0 {
                    rest = rest.get(used..).unwrap_or_default();
                    continue;
                }
            }
        }
        pred = print_scalar::<CLUSTERS>(cx, c, p, pred);
        rest = chars.as_str();
    }
}

/// A printable-ASCII span this long inside a mixed run is left to the ASCII writer.
const ASCII_SPAN_STOP: usize = 8;

#[cfg(any(test, feature = "work-counters"))]
thread_local! {
    /// Calls of [`member`] on this thread: a test proves a hostile flood asks the qualifier a bounded number of
    /// times per scalar without a clock (read through `engine::work`).
    pub(crate) static MEMBER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a mixed run knows about one scalar: its width (1 or 2) and its properties above U+00FF.
struct Member {
    width: u8,
    props: Option<Props>,
}

/// Whether a scalar with properties `p` (`None` up to U+00FF) can join a mixed run after a scalar with
/// properties `prev`: width 1 or 2 from the same properties read the scalar path uses, and with clusters on a
/// scalar above U+00FF that starts a cluster of its own (the pre-check against a known predecessor); with
/// clusters off a non-zero width is all `legacy_attach` would need. The Kitty placeholder is checked by the
/// caller (it marks its row).
// Inlined: it runs once per scalar of every run, and a call would cost more than its body.
#[inline(always)]
fn member<const CLUSTERS: bool>(p: Option<Props>, prev: Option<Props>) -> Option<Member> {
    #[cfg(any(test, feature = "work-counters"))]
    MEMBER_CALLS.with(|c| c.set(c.get().saturating_add(1)));
    let Some(p) = p else {
        return Some(Member {
            width: 1,
            props: None,
        });
    };
    let width = p.cell_width();
    if !(1..=2).contains(&width) || (CLUSTERS && !prev.is_some_and(|q| breaks_after_scalar(q, p))) {
        return None;
    }
    Some(Member {
        width,
        props: Some(p),
    })
}

/// [`member`] for a scalar read from the text: the placeholder never joins a run.
// Inlined: the per-scalar path of the run; the placeholder test and the props read fold into the caller's loop.
#[inline(always)]
fn member_of<const CLUSTERS: bool>(c: char, prev: Option<Props>) -> Option<Member> {
    let cp = u32::from(c);
    if c == '\u{10EEEE}' {
        return None;
    }
    member::<CLUSTERS>((cp > 0xFF).then(|| props(cp)), prev)
}

/// The width callback of one mixed run: decides, scalar by scalar as the grid stores them, whether the next one
/// joins, keeping the predecessor the cluster pre-check needs and the first scalar above U+00FF.
struct Qualifier<const CLUSTERS: bool> {
    /// Properties of the previous scalar above U+00FF.
    prev: Option<Props>,
    /// The previous scalar when it was up to U+00FF: its properties are read only if a successor needs them.
    low: Option<u8>,
    /// The first scalar above U+00FF and its index in the run.
    first_high: Option<(char, u16)>,
    /// Scalars accepted so far.
    scalars: u16,
    /// Inside a short printable-ASCII span already accepted.
    in_span: bool,
}

impl<const CLUSTERS: bool> Qualifier<CLUSTERS> {
    /// A qualifier for a run after a scalar with properties `prev`.
    fn new(prev: Option<Props>) -> Self {
        Qualifier {
            prev,
            low: None,
            first_high: None,
            scalars: 0,
            in_span: false,
        }
    }

    /// The width of `c` (with `after` the text behind it), or `None` when the run ends before it.
    // Inlined: runs once per scalar of every run; a call would cost more than its body.
    #[inline(always)]
    fn ask(&mut self, c: char, after: &str) -> Option<u8> {
        if c.is_ascii() {
            if !(' '..'\u{7f}').contains(&c) {
                return None;
            }
            if !self.in_span {
                // A long printable-ASCII span is the ASCII writer's.
                if Printable::prefix_of(after.as_bytes())
                    .len()
                    .saturating_add(1)
                    >= ASCII_SPAN_STOP
                {
                    return None;
                }
                self.in_span = true;
            }
            self.low = u8::try_from(u32::from(c)).ok();
            // Bounded by the row's cells, so it cannot wrap; wrapping costs one add where saturating costs three.
            self.scalars = self.scalars.wrapping_add(1);
            return Some(1);
        }
        self.in_span = false;
        let prev = match self.low.take() {
            Some(b) if CLUSTERS => Some(props(u32::from(b))),
            _ => self.prev,
        };
        let m = member_of::<CLUSTERS>(c, prev)?;
        if m.props.is_some() && self.first_high.is_none() {
            self.first_high = Some((c, self.scalars));
        }
        match m.props {
            Some(_) => {
                self.prev = m.props;
                self.low = None;
            }
            None => self.low = u8::try_from(u32::from(c)).ok(),
        }
        // Bounded by the row's cells, so it cannot wrap; wrapping costs one add where saturating costs three.
        self.scalars = self.scalars.wrapping_add(1);
        Some(m.width)
    }
}

/// Writes the leading scalars of `rest` that qualify as one row segment of the cursor's row; returns the bytes
/// consumed (0: the first scalar is not for a run and [`print_scalar`] takes it, which includes a wide scalar at
/// the last column). Equal to the scalar loop for every state it accepts: ASCII charset with no shift and no IRM
/// (the caller's `fast_eligible`), autowrap on, a band of two columns or more, and with clusters on a known
/// predecessor for every scalar above U+00FF. When 0 is returned nothing has changed: the first scalar is known
/// to fit before anything moves, and the grid stores each scalar as the qualifier accepts it.
// Out of line: inlined, its frame weighs on every scalar that declines it.
#[inline(never)]
fn mixed_run<const CLUSTERS: bool>(
    cx: &mut Ctx<'_>,
    rest: &str,
    first: Member,
    pred: &mut Pred,
) -> usize {
    // A control scalar never joins, and the placeholder marks its row.
    if rest.starts_with(|c: char| c.is_ascii() || c == '\u{10EEEE}') {
        return 0;
    }
    let prev = pred.props();
    // Where the run starts once a pending wrap is settled (a wrap lands on the left margin).
    let region = cx.term.region;
    let here = place(cx);
    let (start, limit) = if cx.term.screen_state().cursor.pending_wrap {
        (
            region.left,
            limit_of(region.left, region.right, cx.term.size.cols),
        )
    } else {
        (here.col, here.limit)
    };
    if limit <= region.left || start > limit {
        return 0;
    }
    let room = usize::from(sat_sub(limit, start)).saturating_add(1);
    if usize::from(first.width) > room {
        return 0;
    }
    settle_pending(cx, true);
    let at = place(cx);
    debug_assert!(at.col == start && at.limit == limit);
    if has_head_above(cx, at.row, at.col) {
        release_run_heads::<CLUSTERS>(cx, at, rest, &first, prev);
    }
    let style = cx.term.screen_state_mut().pen.style.id(&mut *cx.tables);
    let attrs = cell_attrs(&cx.term.screen_state().pen);
    let mut q = Qualifier::<CLUSTERS>::new(prev);
    let run = cx.screen.grid_mut().put_mixed_run(
        at.row,
        at.col,
        at.limit,
        rest,
        style,
        attrs,
        |c, after| q.ask(c, after),
    );
    let used = run.bytes;
    let Some(head) = rest.get(..used).filter(|_| run.scalars > 0) else {
        return 0;
    };
    if let (false, Some((c, index))) = (CLUSTERS, q.first_high) {
        // Mode 2027 off: the legacy-width mark `flag_row` sets per scalar above U+00FF, once per segment.
        if index < run.scalars {
            flag_row(cx, at.row, c);
        }
    }
    let (col, pending) = advance(at.col, run.cells, at.limit);
    let cursor = &mut cx.term.screen_state_mut().cursor;
    cursor.col = col;
    cursor.pending_wrap = pending;
    let final_char = head.chars().next_back();
    cx.term.previous_char = final_char;
    *pred = match (CLUSTERS, final_char) {
        (true, Some(c)) if u32::from(c) > 0xFF => Pred::Lone(props(u32::from(c))),
        (true, Some(c)) => u8::try_from(u32::from(c)).map_or(Pred::Unknown, Pred::Low),
        _ => Pred::Unknown,
    };
    used
}

/// Whether the cells a write at `col` of `row` may land on at the left edge can have a stale spacer head above.
// One flag read on every run start: inlined so the common no-head case costs no call.
#[inline]
fn has_head_above(cx: &Ctx<'_>, row: u16, col: u16) -> bool {
    row != 0
        && col <= 1
        && cx
            .screen
            .grid()
            .row_flags(row.saturating_sub(1))
            .has_spacer_head()
}

/// [`release_stale_head`] for the first two cells of a run, with the kinds the scalar loop would pass: the
/// second scalar's width is only asked here, on the rare row whose line above held a spacer head.
// Rare path (a spacer head sits above): kept out of line so it does not bloat the run writers' hot code.
#[inline(never)]
fn release_run_heads<const CLUSTERS: bool>(
    cx: &mut Ctx<'_>,
    at: Place,
    rest: &str,
    first: &Member,
    prev: Option<Props>,
) {
    let wide = first.width > 1;
    release_stale_head_at_edge(
        cx,
        at.row,
        at.col,
        if wide { Wide::Wide } else { Wide::Narrow },
    );
    if at.col != 0 {
        return;
    }
    let second = if wide {
        Some(Wide::SpacerTail)
    } else {
        // The run's second cell exists when the next scalar qualifies after the first and fits beside it.
        let mut q = Qualifier::<CLUSTERS>::new(prev);
        let mut chars = rest.char_indices();
        let c1 = chars.next();
        let c2 = chars.next();
        match (c1, c2) {
            (Some((i1, c1)), Some((i2, c2))) => {
                let after1 = rest
                    .get(i1.saturating_add(c1.len_utf8())..)
                    .unwrap_or_default();
                let after2 = rest
                    .get(i2.saturating_add(c2.len_utf8())..)
                    .unwrap_or_default();
                q.ask(c1, after1).and_then(|_| q.ask(c2, after2)).map(|w| {
                    if w > 1 {
                        Wide::Wide
                    } else {
                        Wide::Narrow
                    }
                })
            }
            _ => None,
        }
    };
    if let Some(kind) = second {
        release_stale_head_at_edge(cx, at.row, 1, kind);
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

/// Before a write over the left-edge cells of `row`: only columns 0 and 1 of a row below the first can hold a
/// stale spacer head's pair, so the call costs two compares everywhere else.
#[inline]
fn release_stale_head(cx: &mut Ctx<'_>, row: u16, col: u16, new: Wide) {
    // The flag of the row above is a superset hint: a line that never held a head costs one word, not two cells.
    if row != 0
        && col <= 1
        && cx
            .screen
            .grid()
            .row_flags(row.saturating_sub(1))
            .has_spacer_head()
    {
        release_stale_head_at_edge(cx, row, col, new);
    }
}

/// The body of [`release_stale_head`]: when the write breaks a wide pair at the left edge, a spacer head ending
/// the row above is stale, so it becomes a narrow blank (the row above keeps its `wrap`), as in libghostty.
/// `new` is the kind of the cell being written: writing the same kind over a cell leaves its pair alone.
// Out of line: the edge case is rare, so keeping its body out of the caller keeps the per-cell path small.
#[inline(never)]
fn release_stale_head_at_edge(cx: &mut Ctx<'_>, row: u16, col: u16, new: Wide) {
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

/// Writes a printable-ASCII run from the cursor, wrapping as needed. One `put_printable` per row segment.
/// Returns the run's last scalar as the cell before the cursor when the whole run was stored.
fn run_ascii(cx: &mut Ctx<'_>, run: Printable<'_>) -> Pred {
    let style = cx.term.screen_state_mut().pen.style.id(&mut *cx.tables);
    let attrs = cell_attrs(&cx.term.screen_state().pen);
    let wrap_on = cx.term.modes.get(Mode::Wraparound);
    let mut rest = run;
    while !rest.is_empty() {
        settle_pending(cx, wrap_on);
        let at = place(cx);
        let room = usize::from(sat_add(sat_sub(at.limit, at.col), 1));
        let (chunk, _) = rest.split_at(room);
        release_stale_head(cx, at.row, at.col, Wide::Narrow);
        if chunk.len() > 1 {
            release_stale_head(cx, at.row, sat_add(at.col, 1), Wide::Narrow);
        }
        let wrote = cx
            .screen
            .grid_mut()
            .put_printable(at.row, at.col, chunk, style, attrs);
        if wrote == 0 {
            break;
        }
        let (col, pending) = advance(at.col, wrote, at.limit);
        let c = &mut cx.term.screen_state_mut().cursor;
        c.col = col;
        c.pending_wrap = pending;
        rest = rest.split_at(usize::from(wrote)).1;
    }
    let last = run.as_bytes().last().copied();
    cx.term.previous_char = last.map(char::from);
    match last {
        Some(b) if rest.is_empty() => Pred::Low(b),
        _ => Pred::Unknown,
    }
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

/// A scan positioned after everything the cell already holds: the memo of the last join when it is for this very
/// cluster in this epoch, else a replay of the cell's scalars.
fn replay(cx: &Ctx<'_>, cell: &Cell) -> Option<ClusterScan> {
    if let (Some(index), Some(memo)) = (cell.cluster_index(), &cx.term.scratch.cluster_scan) {
        // Same index and epoch name one text; the length check guards a text that was replaced without a sweep.
        if memo.index == index
            && memo.epoch == cx.tables.epoch()
            && cx.tables.cluster(index).len() == memo.scan.bytes()
        {
            return Some(memo.scan);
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
fn join_cluster(cx: &mut Ctx<'_>, c: char, p: Props, pred: Pred) -> bool {
    // After a scalar stored alone, one table read settles "starts a new cluster" with no cell read or replay.
    if pred
        .props()
        .is_some_and(|prev| breaks_after_scalar(prev, p))
    {
        return false;
    }
    let Some((row, col, cell)) = previous_cell(cx) else {
        return false;
    };
    let Some(mut scan) = replay(cx, &cell) else {
        return false;
    };
    match scan.push_props(u32::from(c), p) {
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
    let index = cx.screen.grid().cell(row, col).cluster_index();
    // A refused extension leaves the old text, which the advanced scan no longer describes.
    cx.term.scratch.cluster_scan = index
        .filter(|&i| cx.tables.cluster(i).len() == scan.bytes())
        .map(|index| ClusterMemo {
            index,
            epoch: cx.tables.epoch(),
            scan,
        });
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
    let cp = u32::from(c);
    let p = (cp > 0xFF).then(|| props(cp));
    if cx.term.modes.get(Mode::GraphemeCluster) {
        print_scalar::<true>(cx, c, p, Pred::Unknown);
    } else {
        print_scalar::<false>(cx, c, p, Pred::Unknown);
    }
}

/// [`print_one`] with the scalar's properties (`None` up to U+00FF) and what the cell before the cursor holds.
/// `CLUSTERS` is mode 2027, read once per piece. Returns what the cell before the cursor holds now (always
/// `Unknown` with clusters off, where nothing reads it).
fn print_scalar<const CLUSTERS: bool>(
    cx: &mut Ctx<'_>,
    c: char,
    p: Option<Props>,
    pred: Pred,
) -> Pred {
    let set = cx.term.screen_state_mut().charsets.resolve_for_print();
    let width = p.map_or(1, Props::cell_width);
    if let Some(p) = p {
        if CLUSTERS {
            if join_cluster(cx, c, p, pred) {
                return Pred::Unknown;
            }
        } else if width == 0 {
            legacy_attach(cx, c);
            return Pred::Unknown;
        }
    }
    if width == 0 {
        return Pred::Unknown;
    }
    cx.term.previous_char = Some(c);
    let glyph = map_scalar(set, c);
    if !write_cell(cx, c, glyph, width) || glyph != c {
        return Pred::Unknown;
    }
    match (p, u8::try_from(u32::from(c))) {
        _ if !CLUSTERS => Pred::Unknown,
        (Some(p), _) => Pred::Lone(p),
        (None, Ok(b)) => Pred::Low(b),
        (None, Err(_)) => Pred::Unknown,
    }
}

/// Writes a measured scalar at the cursor. Returns whether the scalar now stands alone in a cell.
// Inlined into `print_scalar`, as the scalar path always had it: out of line it costs the CJK rows about 3%.
#[inline(always)]
fn write_cell(cx: &mut Ctx<'_>, scalar: char, glyph: char, width: u8) -> bool {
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
        return false;
    }
    if width > 1 && at.col >= at.limit {
        if !wrap_on {
            return false;
        }
        blank_for_wide(cx, at);
        wrap_line(cx);
        at = place(cx);
        if at.col >= at.limit {
            return false;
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
        return false;
    }
    flag_row(cx, at.row, scalar);
    let (col, pending) = advance(at.col, u16::from(width), at.limit);
    let c = &mut cx.term.screen_state_mut().cursor;
    c.col = col;
    c.pending_wrap = pending;
    true
}

/// Cells a REP earns per byte of its own sequence.
const REP_RATE: u64 = 64;

/// What one REP may still cost, in cells moved: one per printed cell. Under insert mode ASCII also costs one
/// per copy, because [`emit_inserting`] shifts a row once per run; any other scalar there shifts the row for
/// every copy and costs a row's width.
pub(crate) struct RepBudget {
    remaining: u64,
}

#[allow(dead_code)] // read by tests and the harness rig only
impl RepBudget {
    /// A budget of exactly `remaining` cells.
    pub(crate) fn new(remaining: u64) -> RepBudget {
        RepBudget { remaining }
    }

    /// Cells still allowed.
    pub(crate) fn remaining(&self) -> u64 {
        self.remaining
    }
}

/// The REP allowance, in cells moved, carried from one REP to the next.
///
/// Each REP may spend what is left plus [`REP_RATE`] cells per byte of its own sequence (`CSI`, the digits of
/// the count, `b`), never more than the most one REP can print: one screen and one row to reach the steady
/// state, a period of at most `cols + 2` cells and one more to find it, and a remainder under the period. The cap counts
/// cell moves, whatever the mode. The bucket starts full once per engine and nothing else refills it, RIS included, so
/// the work of any stream is at most one such cap plus [`REP_RATE`] cell moves per byte of REP sequence.
/// The level depends only on the sequences seen and the terminal size, never on how the input was cut into
/// feeds, so any split of a stream gives the same terminal.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RepBucket {
    /// Cells left after the last REP; `None` is full.
    level: Option<u64>,
    /// Cell moves spent in all, for the tests.
    spent: u64,
}

impl RepBucket {
    /// A full bucket.
    pub(crate) const fn new() -> RepBucket {
        RepBucket {
            level: None,
            spent: 0,
        }
    }

    /// Cell moves REPs have spent so far.
    #[allow(dead_code)] // read by tests only
    pub(crate) const fn spent(&self) -> u64 {
        self.spent
    }

    /// REP of `count` on `cx`, paid from the bucket.
    pub(crate) fn repeat(&mut self, cx: &mut Ctx<'_>, count: u16) {
        let cols = u64::from(cx.term.size.cols);
        let screen = u64::from(cx.term.size.rows).saturating_mul(cols);
        let cap = screen
            .saturating_add(cols.saturating_mul(3))
            .saturating_add(4);
        let digits = u64::from(count.checked_ilog10().map_or(0, |d| d.saturating_add(1)));
        let credit = REP_RATE.saturating_mul(digits.saturating_add(3));
        let level = self
            .level
            .unwrap_or(cap)
            .min(cap)
            .saturating_add(credit)
            .min(cap);
        let mut budget = RepBudget::new(level);
        repeat(cx, &mut budget, count);
        self.spent = self
            .spent
            .saturating_add(level.saturating_sub(budget.remaining()));
        self.level = Some(budget.remaining());
    }
}

/// Whether `c` repeated under insert mode can go a row at a time: a scalar of one cell that no neighbour or
/// copy of itself can join, through a plain ASCII charset. That is printable ASCII and Latin-1, and, from the
/// engine's own break table, every other one-cell scalar that starts a new cluster after a copy of itself
/// (box drawing, symbols, narrow letters); with clusters off, any one-cell scalar. Extenders, joiners, regional
/// indicators, prepends, spacing marks, Hangul jamo, zero-width and wide scalars stay on the per-print path.
pub(crate) fn row_batchable(cx: &Ctx<'_>, c: char) -> bool {
    let st = cx.term.screen_state();
    let mut probe = st.charsets;
    if probe.resolve_for_print() != CharsetId::Ascii || probe != st.charsets {
        return false;
    }
    let cp = u32::from(c);
    if cp <= 0xFF {
        return (0x20..=0x7E).contains(&cp) || cp >= 0xA0;
    }
    let p = props(cp);
    p.cell_width() == 1 && (!cx.term.modes.get(Mode::GraphemeCluster) || breaks_after_scalar(p, p))
}

/// [`print_one`] that also says whether the scalar now stands alone in its cell, which is what lets the
/// next copy of it start a new cluster without reading the cell.
fn print_one_alone(cx: &mut Ctx<'_>, c: char) -> bool {
    if discarded(cx) {
        return false;
    }
    let cp = u32::from(c);
    let p = (cp > 0xFF).then(|| props(cp));
    if cx.term.modes.get(Mode::GraphemeCluster) {
        !matches!(print_scalar::<true>(cx, c, p, Pred::Unknown), Pred::Unknown)
    } else {
        print_scalar::<false>(cx, c, p, Pred::Unknown);
        true
    }
}

/// Prints `c` as a single print does right after another copy of itself: it never joins what is left of the
/// cursor.
fn print_after_copy(cx: &mut Ctx<'_>, c: char) {
    let cp = u32::from(c);
    let p = (cp > 0xFF).then(|| props(cp));
    let pred = match (p, u8::try_from(cp)) {
        (Some(p), _) => Pred::Lone(p),
        (None, Ok(b)) => Pred::Low(b),
        (None, Err(_)) => Pred::Unknown,
    };
    if cx.term.modes.get(Mode::GraphemeCluster) {
        print_scalar::<true>(cx, c, p, pred);
    } else {
        print_scalar::<false>(cx, c, p, pred);
    }
}

/// `n` copies of the batchable `c` under insert mode, a row at a time. Copies take the full path until one
/// stands alone in its cell (the first may join the cell before); a scalar that never does within three
/// copies drops the rest. Each later row run of `k` copies is what `k` single prints leave: the tail
/// of the row shifts right by `k` once (the cells past the margin drop; the last screen column never shifts,
/// as in a single print) and `k` cells are written; autowrap and pending wrap are settled before each run
/// exactly as a single print settles them. The first copy of a run is written knowing its predecessor is a
/// copy, as a single print is: a run that starts after a wrap has some other cell to its left, and a join
/// must not read it. That is O(columns) per row touched, not per copy.
fn emit_inserting(cx: &mut Ctx<'_>, c: char, n: u64) {
    if n == 0 {
        return;
    }
    let mut left = n;
    let mut alone = false;
    for _ in 0..3 {
        if left == 0 {
            return;
        }
        left = left.saturating_sub(1);
        if print_one_alone(cx, c) {
            alone = true;
            break;
        }
    }
    if !alone {
        return;
    }
    while left > 0 {
        let wrap_on = cx.term.modes.get(Mode::Wraparound);
        settle_pending(cx, wrap_on);
        let at = place(cx);
        let room = u64::from(at.limit.saturating_sub(at.col)).saturating_add(1);
        let k = left.min(room);
        // A single print shifts the row only inside the margins and only while its cell ends before the
        // last screen column; those prints are one run of columns, whose first column takes the shift.
        let region = cx.term.region;
        let first = at.col.max(region.left);
        let last = u64::from(at.col)
            .saturating_add(k)
            .saturating_sub(1)
            .min(u64::from(region.right))
            .min(u64::from(cx.term.size.cols.saturating_sub(2)));
        if u64::from(first) <= last {
            let shifts = last.saturating_sub(u64::from(first)).saturating_add(1);
            edit::insert_at(cx, at.row, first, u16::try_from(shifts).unwrap_or(u16::MAX));
        }
        cx.term.modes.set(Mode::Insert, false);
        print_after_copy(cx, c);
        emit(cx, c, k.saturating_sub(1));
        cx.term.modes.set(Mode::Insert, true);
        left = left.saturating_sub(k);
    }
}

/// Prints `c` `n` times, ASCII in runs.
fn emit(cx: &mut Ctx<'_>, c: char, n: u64) {
    if cx.term.modes.get(Mode::Insert) && row_batchable(cx, c) {
        return emit_inserting(cx, c, n);
    }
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
    // Under insert mode a scalar that cannot go a row at a time shifts the row for every print, so it costs
    // a row's width; everything else costs one cell.
    let irm = cx.term.modes.get(Mode::Insert);
    let unit = if irm && !row_batchable(cx, c) {
        u64::from(cx.term.size.cols).max(1)
    } else {
        1
    };
    let take = |budget: &mut RepBudget, n: u64| {
        let n = n.min(budget.remaining.checked_div(unit).unwrap_or(0));
        budget.remaining = budget.remaining.saturating_sub(n.saturating_mul(unit));
        n
    };
    let first = take(budget, want.min(steady));
    emit(cx, c, first);
    if want <= steady || first < steady {
        return;
    }
    // The screen is uniform from here, and inserting a cell into a row of the same cell changes nothing but
    // the cursor, so the rest runs as plain overwriting.
    if irm {
        cx.term.modes.set(Mode::Insert, false);
    }
    repeat_steady(cx, budget, c, want.saturating_sub(steady), &take);
    if irm {
        cx.term.modes.set(Mode::Insert, true);
    }
}

/// The part of REP past the steady state: prints until the cursor's state has gone round once, then the count
/// modulo that period. The state is two prints long, so a scalar that joins its own copy (a regional indicator
/// takes two prints for one cell) has the period it really has. What is not found within `2 * cols + 4` prints
/// is printed one by one, within the budget.
fn repeat_steady(
    cx: &mut Ctx<'_>,
    budget: &mut RepBudget,
    c: char,
    beyond: u64,
    take: &dyn Fn(&mut RepBudget, u64) -> u64,
) {
    let state = |cx: &Ctx<'_>| {
        let cur = &cx.term.screen_state().cursor;
        (cur.col, cur.pending_wrap)
    };
    let start = state(cx);
    let (mut previous, mut first) = (start, start);
    let mut printed = 0u64;
    let limit = u64::from(cx.term.size.cols)
        .saturating_mul(2)
        .saturating_add(4);
    while printed < beyond && printed < limit && take(budget, 1) == 1 {
        print_one(cx, c);
        printed = printed.saturating_add(1);
        let now = state(cx);
        if printed == 1 {
            first = now;
        } else if previous == start && now == first {
            let period = printed.saturating_sub(1);
            let left = beyond.saturating_sub(printed);
            let extra = take(budget, left.checked_rem(period).unwrap_or(0));
            emit(cx, c, extra);
            return;
        }
        previous = now;
    }
    let rest = take(budget, beyond.saturating_sub(printed));
    emit(cx, c, rest);
}
