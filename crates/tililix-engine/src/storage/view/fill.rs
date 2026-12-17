//! `ViewPlan::fill`: produces the rows of a plan into a sink.

use std::collections::BTreeMap;

use super::{LivePlan, RowSink, SealedStart, Segment, ViewPlan};
use crate::storage::block::{LineFlags, LinkOwned, StyledRun};
use crate::storage::cell::{Cell, CellFlags, Content, Semantic, Wide};
use crate::storage::freeze::id_of;
use crate::storage::grid::{RowFlags, RowPrompt};
use crate::storage::history::ReadError;
use crate::storage::ids::{LineId, RowKey, RowUid};
use crate::storage::line_api::{cell_place_of, mode_of, BlockCache, Got, LineSpace};
use crate::storage::style::{LinkId, Style, StyleId};
use crate::storage::wrap::Wrapped;
use crate::storage::FrozenLine;

/// Frame-local ids already handed out during one fill.
#[derive(Default)]
struct Memo {
    clusters: BTreeMap<String, u32>,
}

/// A stored line ready to be cut into rows.
struct LineData<'a> {
    text: &'a str,
    flags: LineFlags,
    cells: u32,
    runs: Vec<StyledRun>,
}

impl<'a> LineData<'a> {
    fn of_frozen(l: &'a FrozenLine) -> LineData<'a> {
        LineData {
            text: &l.text,
            flags: l.flags,
            cells: l.cells,
            runs: l.runs.clone(),
        }
    }

    fn of_got(g: &'a Got<'_>) -> LineData<'a> {
        LineData {
            text: g.text(),
            flags: g.flags(),
            cells: g.cells(),
            runs: g.runs(),
        }
    }

    fn rows(&self, width: u16) -> u32 {
        if self.cells <= u32::from(width.max(1)) {
            1
        } else {
            crate::storage::wrap::rows_of_text(self.text, mode_of(self.flags), width)
        }
    }
}

/// The row flags of row `r` of a line of `total` rows.
fn row_flags(flags: LineFlags, r: u32, total: u32) -> RowFlags {
    let mut f = RowFlags::EMPTY
        .with_wrap(r.saturating_add(1) < total)
        .with_wrap_continuation(r > 0)
        .with_kitty_placeholder(flags.has(LineFlags::KITTY_PLACEHOLDER))
        .with_legacy_width(flags.has(LineFlags::LEGACY_WIDTH))
        .with_no_reflow(flags.has(LineFlags::NO_REFLOW));
    if r == 0 {
        f = f.with_semantic_prompt(match flags.prompt() {
            1 => RowPrompt::Prompt,
            2 => RowPrompt::Continuation,
            _ => RowPrompt::None,
        });
    }
    f
}

/// Emits rows `skip..skip + take` of `line` at `width`; returns how many it emitted.
fn emit_rows(
    id: LineId,
    line: &LineData<'_>,
    width: u16,
    skip: u32,
    take: u32,
    sink: &mut dyn RowSink,
    memo: &mut Memo,
) -> Result<u32, ReadError> {
    let w = usize::from(width.max(1));
    let total = line.rows(width);
    let end = skip.saturating_add(take).min(total);
    if skip >= end {
        return Ok(0);
    }
    let mode = mode_of(line.flags);
    let mut row: Vec<Cell> = Vec::new();
    row.try_reserve_exact(w)
        .map_err(|_| ReadError::BudgetTooLarge)?;
    row.resize(w, Cell::EMPTY);
    let mut run_ids: Vec<Option<(StyleId, Semantic)>> = vec![None; line.runs.len()];
    let (mut cur, mut run, mut emitted) = (0_u32, 0_usize, 0_u32);
    let (mut row_start, mut started) = (0_u32, false);
    let mut flush = |cur: u32, start: u32, row: &mut Vec<Cell>, sink: &mut dyn RowSink| {
        if cur >= skip && cur < end {
            let key = RowKey { line: id, start };
            sink.push_frozen_at(key, row_flags(line.flags, cur, total), row);
            emitted = emitted.saturating_add(1);
        }
        row.iter_mut().for_each(|c| *c = Cell::EMPTY);
    };
    for seg in Wrapped::new(line.text, mode, width) {
        if seg.at.row > cur {
            if seg.at.head && cur >= skip {
                if let Some(last) = row.last_mut() {
                    *last = Cell::spacer_head(StyleId::DEFAULT);
                }
            }
            flush(cur, row_start, &mut row, sink);
            started = false;
            cur = seg.at.row;
            if cur >= end {
                return Ok(emitted);
            }
        }
        if cur < skip {
            continue;
        }
        if !started {
            row_start = seg.cell;
            started = true;
        }
        while line
            .runs
            .get(run.saturating_add(1))
            .is_some_and(|r| r.start <= seg.cell)
        {
            run = run.saturating_add(1);
        }
        let (style, semantic) = match line.runs.get(run).filter(|r| r.start <= seg.cell) {
            Some(r) => {
                let slot = run_ids.get_mut(run);
                match slot.as_ref().and_then(|s| **s) {
                    Some(v) => v,
                    None => {
                        let link = r.link.as_ref().map_or(LinkId::NONE, |l| sink.local_link(l));
                        let id = sink.local_style(&Style { link, ..r.style });
                        if let Some(s) = slot {
                            *s = Some((id, r.semantic));
                        }
                        (id, r.semantic)
                    }
                }
            }
            None => (StyleId::DEFAULT, Semantic::None),
        };
        let mut scalars = seg.text.chars();
        let first = scalars.next().unwrap_or(' ');
        let content = if scalars.next().is_none() {
            Content::scalar(first)
        } else {
            let idx = match memo.clusters.get(seg.text) {
                Some(&i) => i,
                None => {
                    let i = sink.local_cluster(seg.text);
                    memo.clusters.insert(seg.text.to_owned(), i);
                    i
                }
            };
            Content::cluster(idx).unwrap_or(Content::scalar(first))
        };
        let col = usize::from(seg.at.col);
        let wide = seg.cells > 1 && !seg.at.clipped;
        let flags = CellFlags::new(
            if wide { Wide::Wide } else { Wide::Narrow },
            semantic,
            false,
        );
        if let Some(c) = row.get_mut(col) {
            *c = Cell::new(content, style, flags);
        }
        if wide {
            if let Some(c) = row.get_mut(col.saturating_add(1)) {
                *c = Cell::spacer_tail(style);
            }
        }
    }
    flush(cur, if started { row_start } else { 0 }, &mut row, sink);
    Ok(emitted)
}

/// A sink that counts the rows pushed through it, so a failed segment can be padded.
struct Counted<'a> {
    inner: &'a mut dyn RowSink,
    rows: u32,
}

impl RowSink for Counted<'_> {
    fn push_live_copy(&mut self, uid: RowUid, changed_at: u64, flags: RowFlags, cells: &[Cell]) {
        self.rows = self.rows.saturating_add(1);
        self.inner.push_live_copy(uid, changed_at, flags, cells);
    }
    fn push_live_keep(&mut self, uid: RowUid) {
        self.rows = self.rows.saturating_add(1);
        self.inner.push_live_keep(uid);
    }
    fn push_frozen(&mut self, flags: RowFlags, cells: &[Cell]) {
        self.rows = self.rows.saturating_add(1);
        self.inner.push_frozen(flags, cells);
    }
    fn push_frozen_at(&mut self, key: RowKey, flags: RowFlags, cells: &[Cell]) {
        self.rows = self.rows.saturating_add(1);
        self.inner.push_frozen_at(key, flags, cells);
    }
    fn push_live_copy_at(
        &mut self,
        key: RowKey,
        uid: RowUid,
        changed_at: u64,
        flags: RowFlags,
        cells: &[Cell],
    ) {
        self.rows = self.rows.saturating_add(1);
        self.inner
            .push_live_copy_at(key, uid, changed_at, flags, cells);
    }
    fn push_live_keep_at(&mut self, key: RowKey, uid: RowUid) {
        self.rows = self.rows.saturating_add(1);
        self.inner.push_live_keep_at(key, uid);
    }
    fn push_blank(&mut self) {
        self.rows = self.rows.saturating_add(1);
        self.inner.push_blank();
    }
    fn push_corrupt(&mut self) {
        self.rows = self.rows.saturating_add(1);
        self.inner.push_corrupt();
    }
    fn local_style(&mut self, style: &Style) -> StyleId {
        self.inner.local_style(style)
    }
    fn local_cluster(&mut self, text: &str) -> u32 {
        self.inner.local_cluster(text)
    }
    fn local_link(&mut self, link: &LinkOwned) -> LinkId {
        self.inner.local_link(link)
    }
}

impl ViewPlan {
    /// Pushes the window's rows top to bottom into `sink`. A block that fails to decode shows
    /// as corrupt rows; at most the blocks the window covers are decoded through `cache`.
    ///
    /// The window is always complete: a stored segment that fails is padded with blank rows,
    /// the live segment is still emitted, and the first error is returned at the end.
    pub fn fill(self, cache: &mut BlockCache, sink: &mut impl RowSink) -> Result<(), ReadError> {
        let sink: &mut dyn RowSink = sink;
        let (width, mut left) = (self.width, u32::from(self.window));
        let mut memo = Memo::default();
        let mut first_error: Option<ReadError> = None;
        for seg in &self.segments {
            if left == 0 {
                break;
            }
            let mut counted = Counted {
                inner: &mut *sink,
                rows: 0,
            };
            let (want, done) = match seg {
                Segment::Blank(n) => {
                    let n = u32::from(*n).min(left);
                    (0..n).for_each(|_| counted.push_blank());
                    (n, Ok(()))
                }
                Segment::Live(rows) => {
                    let mut n = 0_u32;
                    for r in rows
                        .iter()
                        .take(usize::try_from(left).unwrap_or(usize::MAX))
                    {
                        match r {
                            LivePlan::Keep(uid, key) => counted.push_live_keep_at(*key, *uid),
                            LivePlan::Copy {
                                uid,
                                key,
                                changed_at,
                                flags,
                                cells,
                            } => counted.push_live_copy_at(*key, *uid, *changed_at, *flags, cells),
                        }
                        n = n.saturating_add(1);
                    }
                    (n, Ok(()))
                }
                Segment::Copied { lines, skip, rows } => {
                    let want = u32::from(*rows).min(left);
                    let done = fill_copied(lines, *skip, want, width, &mut counted, &mut memo);
                    (want, done)
                }
                Segment::Sealed { snap, start, rows } => {
                    let want = u32::from(*rows).min(left);
                    let done = snap
                        .run(|space| {
                            fill_sealed(space, start, want, width, cache, &mut counted, &mut memo)
                        })
                        .map(|_| ());
                    (want, done)
                }
            };
            let mut used = counted.rows;
            if let Err(e) = done {
                // a failed stored segment still fills its share of the window
                while used < want {
                    counted.push_blank();
                    used = used.saturating_add(1);
                }
                first_error = first_error.or(Some(e));
                used = want;
            }
            left = left.saturating_sub(used);
        }
        first_error.map_or(Ok(()), Err)
    }
}

fn fill_copied(
    lines: &[FrozenLine],
    skip: u32,
    want: u32,
    width: u16,
    sink: &mut dyn RowSink,
    memo: &mut Memo,
) -> Result<(), ReadError> {
    let (mut budget, mut skip) = (want, skip);
    for l in lines {
        if budget == 0 {
            break;
        }
        let data = LineData::of_frozen(l);
        let e = emit_rows(l.id, &data, width, skip, budget, sink, memo)?;
        budget = budget.saturating_sub(e);
        skip = 0;
    }
    Ok(())
}

/// One walked sealed entry: a line, or a run of lines in a corrupt block.
enum Entry<'a> {
    Line(LineId, Got<'a>, u32),
    Bad(u32),
}

fn fill_sealed(
    space: &LineSpace<'_>,
    start: &SealedStart,
    want: u32,
    width: u16,
    cache: &mut BlockCache,
    sink: &mut dyn RowSink,
    memo: &mut Memo,
) -> Result<u32, ReadError> {
    match start {
        SealedStart::Last => {
            let (mut ents, mut gathered, mut id) = (Vec::new(), 0_u64, space.sealed_end);
            while gathered < u64::from(want) && id > space.first {
                id = id.saturating_sub(1);
                match space.line_free(id, cache) {
                    Ok(Some(g)) => {
                        let r = g.rows(width);
                        gathered = gathered.saturating_add(u64::from(r));
                        ents.push(Entry::Line(id_of(id), g, r));
                    }
                    Ok(None) => break,
                    Err(ReadError::Corrupt { first_line, .. }) => {
                        let lo = first_line.get().max(space.first);
                        let n = u32::try_from(id.saturating_add(1).saturating_sub(lo))
                            .unwrap_or(u32::MAX);
                        gathered = gathered.saturating_add(u64::from(n));
                        ents.push(Entry::Bad(n));
                        id = lo;
                    }
                    Err(e) => return Err(e),
                }
            }
            let shown = gathered.min(u64::from(want));
            let pad = u64::from(want).saturating_sub(shown);
            let mut skip = u32::try_from(gathered.saturating_sub(shown)).unwrap_or(u32::MAX);
            let mut n = 0_u32;
            for _ in 0..pad {
                sink.push_blank();
                n = n.saturating_add(1);
            }
            for e in ents.iter().rev() {
                match e {
                    Entry::Line(lid, g, rows) => {
                        let data = LineData::of_got(g);
                        let e =
                            emit_rows(*lid, &data, width, skip.min(*rows), u32::MAX, sink, memo)?;
                        n = n.saturating_add(e);
                    }
                    Entry::Bad(c) => {
                        for _ in skip.min(*c)..*c {
                            sink.push_corrupt();
                            n = n.saturating_add(1);
                        }
                    }
                }
                skip = 0;
            }
            Ok(n)
        }
        SealedStart::From { line, off } => {
            let (mut id, mut n) = (line.get().max(space.first), 0_u32);
            let mut first = true;
            while n < want && id < space.sealed_end {
                match space.line_free(id, cache) {
                    Ok(Some(g)) => {
                        let skip = if first {
                            cell_place_of(&g, width, *off).0
                        } else {
                            0
                        };
                        let data = LineData::of_got(&g);
                        n = n.saturating_add(emit_rows(
                            id_of(id),
                            &data,
                            width,
                            skip,
                            want.saturating_sub(n),
                            sink,
                            memo,
                        )?);
                        id = id.saturating_add(1);
                    }
                    Ok(None) => break,
                    Err(ReadError::Corrupt { end_line, .. }) => {
                        let hi = end_line.get().min(space.sealed_end);
                        let c = u32::try_from(hi.saturating_sub(id)).unwrap_or(u32::MAX);
                        for _ in 0..c.min(want.saturating_sub(n)) {
                            sink.push_corrupt();
                            n = n.saturating_add(1);
                        }
                        id = hi.max(id.saturating_add(1));
                    }
                    Err(e) => return Err(e),
                }
                first = false;
            }
            Ok(n)
        }
    }
}
