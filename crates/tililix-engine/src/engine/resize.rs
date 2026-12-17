//! The host's resize: validation, both screens, the four cursors, margins and tab stops, the prompt redraw and
//! the in-band size report. Mode 2026 is reset by the caller before this runs.

use super::modes::Mode;
use super::reports::{self, HostFacts, ReplyOut};
use super::state::Term;
use super::tabs::TabStops;
use crate::parser::Redraw;
use crate::storage::{
    CursorTrack, PromptRedraw, ResizeError, ResizeOpts, ResizeReport, ScreenKey, ScreenSet, Size,
};
use crate::storage::{Fill, LineId, Region, RowPrompt, Semantic};

/// What the host allows a resize to do beyond the reference rules.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ResizePolicy {
    /// Pull stored history back into view when the grid grows (see the pull rule in `resize`).
    pub(crate) pull_history: bool,
}

/// Refuses a grid over the cell cap (and turns a zero side into one) without touching anything.
pub(crate) fn validate(size: Size) -> Result<Size, ResizeError> {
    Size::checked(size.rows, size.cols).map_err(|_| ResizeError::TooLarge)
}

fn last(n: u16) -> u16 {
    n.saturating_sub(1)
}

/// Pending wrap that no longer sits on the last column is cleared and the cursor moves one column right.
fn settle_wrap(cols: u16, col: &mut u16, pending: &mut bool) {
    if *pending && col.saturating_add(1) != cols {
        *pending = false;
        *col = col.saturating_add(1).min(last(cols));
    }
}

enum Wipe {
    Nothing,
    CursorRow,
    FromLine(LineId),
}

/// The row where the prompt around `from` starts: unmarked rows are skipped going up, a `Prompt` row starts it,
/// and continuation rows run up to the prompt (or to the first row that is not one).
fn prompt_start(screens: &ScreenSet, from: u16) -> Option<u16> {
    let grid = screens.get(ScreenKey::Primary).grid();
    let mark = |r: u16| grid.row_flags(r).semantic_prompt();
    let mut row = from;
    loop {
        match mark(row) {
            RowPrompt::Prompt => return Some(row),
            RowPrompt::Continuation => {
                while row > 0 && mark(row) == RowPrompt::Continuation {
                    row = row.saturating_sub(1);
                }
                return Some(row);
            }
            RowPrompt::None if row == 0 => return None,
            RowPrompt::None => row = row.saturating_sub(1),
        }
    }
}

/// Decides, before the grid changes, what the shell will redraw: the primary screen's prompt, whichever screen
/// is showing, and only while the primary pen is in prompt or input content.
fn plan_redraw(term: &Term, screens: &ScreenSet) -> (Wipe, PromptRedraw) {
    let st = &term.primary;
    let in_prompt = matches!(st.pen.semantic, Semantic::Prompt | Semantic::Input);
    if !in_prompt {
        return (Wipe::Nothing, PromptRedraw::None);
    }
    match term.shell_redraws_prompt {
        Redraw::False => (Wipe::Nothing, PromptRedraw::None),
        Redraw::Last => (Wipe::CursorRow, PromptRedraw::None),
        Redraw::True => {
            let line = prompt_start(screens, st.cursor.row)
                .and_then(|row| screens.get(ScreenKey::Primary).pos_of_cell(row, 0))
                .map(|pos| pos.line);
            match line {
                Some(line) => (Wipe::FromLine(line), PromptRedraw::Truncate(line)),
                None => (Wipe::Nothing, PromptRedraw::None),
            }
        }
    }
}

/// Blanks live rows after the resize, keeping every row flag.
fn apply_wipe(term: &Term, screens: &mut ScreenSet, wipe: Wipe) {
    let screen = screens.get_mut(ScreenKey::Primary);
    let (cols, rows) = (term.size.cols, term.size.rows);
    let (first, end) = match wipe {
        Wipe::Nothing => return,
        Wipe::CursorRow => (
            term.primary.cursor.row,
            term.primary.cursor.row.saturating_add(1),
        ),
        Wipe::FromLine(line) => {
            let mut keys = Vec::new();
            screen.live_keys(&mut keys);
            let start = keys.iter().position(|k| k.line >= line);
            match start.and_then(|i| u16::try_from(i).ok()) {
                Some(first) => (first, rows),
                None => return,
            }
        }
    };
    let grid = screen.grid_mut();
    for row in first..end.min(rows) {
        let flags = grid.row_flags(row);
        grid.erase_cells(row, 0..cols, Fill::BLANK);
        grid.set_row_flags(row, flags);
    }
}

/// Resizes the whole terminal. The caller has already run `validate` and the 2026 reset.
pub(crate) fn resize(
    term: &mut Term,
    screens: &mut ScreenSet,
    size: Size,
    policy: ResizePolicy,
    facts: &HostFacts,
    out: &mut dyn ReplyOut,
) -> Result<ResizeReport, ResizeError> {
    let size = validate(size)?;
    let old = term.size;
    if size == old {
        return Ok(ResizeReport {
            size,
            rows_frozen: 0,
            lines_thawed: 0,
            dropped_rows: 0,
            pull_stopped_at: None,
            tail_changed: false,
        });
    }
    let primary = &term.primary;
    let on_last_row = primary.cursor.row.saturating_add(1) >= old.rows;
    let (wipe, redraw) = plan_redraw(term, screens);
    let opts = ResizeOpts {
        reflow: term.modes.get(Mode::Wraparound),
        pull_history: policy.pull_history && (size.rows <= old.rows || on_last_row),
        prompt: redraw,
    };
    let mut tracks = [track(
        primary.cursor.row,
        primary.cursor.col,
        primary.cursor.pending_wrap,
    ); 2];
    let mut used = 1;
    if let Some(s) = &primary.saved {
        if let Some(t) = tracks.get_mut(1) {
            *t = track(s.cursor.row, s.cursor.col, s.cursor.pending_wrap);
            used = 2;
        }
    }
    let live = tracks.get_mut(..used).unwrap_or_default();
    let report = screens.resize(size, opts, live)?;

    term.size = report.size;
    term.region = Region::full(report.size);
    if report.size.cols != old.cols {
        term.tabs = TabStops::new(report.size.cols);
    }
    let cols = report.size.cols;
    let rows = report.size.rows;
    let p = &mut term.primary;
    if let Some(t) = live.first() {
        (p.cursor.row, p.cursor.col, p.cursor.pending_wrap) = (t.row, t.col, t.pending_wrap);
    }
    if let (Some(s), Some(t)) = (p.saved.as_mut(), live.get(1)) {
        (s.cursor.row, s.cursor.col, s.cursor.pending_wrap) = (t.row, t.col, t.pending_wrap);
    }
    let a = &mut term.alternate;
    a.cursor.row = a.cursor.row.min(last(rows));
    a.cursor.col = a.cursor.col.min(last(cols));
    if let Some(s) = a.saved.as_mut() {
        s.cursor.row = s.cursor.row.min(last(rows));
        s.cursor.col = s.cursor.col.min(last(cols));
    }
    for st in [&mut term.primary, &mut term.alternate] {
        settle_wrap(cols, &mut st.cursor.col, &mut st.cursor.pending_wrap);
        if let Some(s) = st.saved.as_mut() {
            settle_wrap(cols, &mut s.cursor.col, &mut s.cursor.pending_wrap);
        }
    }
    apply_wipe(term, screens, wipe);
    if term.modes.get(Mode::SizeReports) {
        reports::size_report_2048(term, facts, out);
    }
    Ok(report)
}

fn track(row: u16, col: u16, pending_wrap: bool) -> CursorTrack {
    CursorTrack {
        row,
        col,
        pending_wrap,
    }
}
