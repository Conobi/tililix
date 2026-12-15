//! A minimal action driver for tests: the state actions, the scrolls index steps request, and a
//! `Print` stand-in that only moves the cursor (it exercises pending wrap without cell writes).

use crate::engine::coord::{advance, limit_of};
use crate::engine::cursor::{self, IndexKind, IndexStep};
use crate::engine::modes::{apply_op, NoHost};
use crate::engine::state::Term;
use crate::engine::{region, reset, tabs};
use crate::parser::{Action, CursorOp, TabMove};
use crate::storage::{Fill, Region, ScreenKey, ScreenSet};

/// What the driver understands beyond `Action`.
pub(crate) enum Step<'a> {
    Act(Action<'a>),
    /// Prints `n` cells' worth of width without touching the grid.
    Print(u16),
}

/// Scrolls the active screen up one row; the width freeze runs inside `scroll_up`.
fn scroll_up_once(screens: &mut ScreenSet, _active: ScreenKey, region: Region) {
    let (screen, tables) = screens.split_active();
    let _ = screen.scroll_up(&*tables, region, 1, Fill::BLANK);
}

fn index(term: &mut Term, screens: &mut ScreenSet, kind: IndexKind) {
    let region = term.region;
    let active = term.active;
    match cursor::take_step(term, kind) {
        IndexStep::ScrollUp => scroll_up_once(screens, active, region),
        IndexStep::ScrollDown => {
            let _ = screens.get_mut(active).scroll_down(region, 1, Fill::BLANK);
        }
        IndexStep::Moved | IndexStep::Stay | IndexStep::InsertColumn | IndexStep::DeleteColumn => {}
    }
}

/// Applies one step.
pub(crate) fn apply(term: &mut Term, screens: &mut ScreenSet, step: Step<'_>) {
    let action = match step {
        Step::Print(n) => {
            let (row, col, pending) = {
                let c = term.screen_state().cursor;
                (c.row, c.col, c.pending_wrap)
            };
            if pending {
                cursor::carriage_return(term);
                index(term, screens, IndexKind::Index);
            }
            let (row, col) = if pending {
                let c = term.screen_state().cursor;
                (c.row, c.col)
            } else {
                (row, col)
            };
            let limit = limit_of(col, term.region.right, term.size.cols);
            let (new_col, wrap) = advance(col, n.max(1), limit);
            cursor::set(term, row, new_col);
            term.screen_state_mut().cursor.pending_wrap = wrap;
            return;
        }
        Step::Act(a) => a,
    };
    match action {
        Action::Backspace => cursor::apply_move(term, screens.get(term.active), CursorOp::Back(1)),
        Action::CarriageReturn => cursor::carriage_return(term),
        Action::LineFeed => index(term, screens, IndexKind::Index),
        Action::Tab(TabMove::Forward(n)) => tabs::ht(term, n),
        Action::Tab(TabMove::Back(n)) => tabs::cbt(term, n),
        Action::Cursor(CursorOp::Index) => index(term, screens, IndexKind::Index),
        Action::Cursor(CursorOp::NextLineEsc) => {
            index(term, screens, IndexKind::NextLine);
            cursor::carriage_return(term);
        }
        Action::Cursor(CursorOp::ReverseIndex) => index(term, screens, IndexKind::Reverse),
        Action::Cursor(CursorOp::BackIndex) => index(term, screens, IndexKind::BackIndex),
        Action::Cursor(CursorOp::ForwardIndex) => index(term, screens, IndexKind::ForwardIndex),
        Action::Cursor(op) => cursor::apply_move(term, screens.get(term.active), op),
        Action::TabStop(op) => tabs::apply_tab_stop_op(term, op),
        // A bare `CSI s` without mode 69 means save cursor; `apply_margins` reports it by returning false.
        Action::Margins(op) if !region::apply_margins(term, op) => cursor::save(term),
        Action::Margins(_) => {}
        Action::Mode(op) => apply_op(term, op, &mut NoHost),
        Action::Charset(op) => term.screen_state_mut().charsets.apply(op),
        Action::ShiftOut => term.screen_state_mut().charsets.shift_out(),
        Action::ShiftIn => term.screen_state_mut().charsets.shift_in(),
        Action::SaveCursor => cursor::save(term),
        Action::RestoreCursor => cursor::restore(term),
        Action::CursorStyle(op) => cursor::apply_cursor_style(term, op),
        Action::Reset(crate::parser::ResetKind::Soft) => reset::decstr(term),
        Action::ScreenAlignment => reset::decaln(term, screens),
        _ => {}
    }
}
