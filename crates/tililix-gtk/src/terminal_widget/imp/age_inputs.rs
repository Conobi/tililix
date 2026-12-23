//! What the cell-age bookkeeping learns from this pane's input: when key bytes last went to
//! the PTY, the paste window, and the viewport moves. All three reach the renderer with each
//! shaded frame.

use std::cell::Cell;

use tililix_core::bench::LockSite;
use tililix_engine::engine::ViewScroll;
use tililix_render::types::AgeInputs;

use crate::shaders::{PasteState, ViewportMoves};

/// The pane's cell-age input state between frames.
#[derive(Debug, Default)]
pub(in crate::terminal_widget) struct AgeInputState {
    /// Monotonic µs of the last key, key repeat or IME commit whose bytes went to the PTY.
    /// Shortcuts, modifier presses and pastes never set it.
    typed_key_us: Cell<Option<i64>>,
    /// The paste window between frames; every paste write opens it.
    paste: Cell<PasteState>,
    /// Tililix viewport scrolls that moved the view.
    viewport: Cell<ViewportMoves>,
    /// The view offset the scrollbar last showed or was moved to, in rows from the top.
    pub(super) scrollbar_offset: Cell<i64>,
}

impl super::TerminalWidget {
    /// Sends the bytes of a key press, its repeat or an IME commit as `send_pty_bytes` does.
    /// It also records the instant that makes the cells they change typed.
    pub(super) fn send_typed_bytes(&self, bytes: Vec<u8>) {
        self.age.typed_key_us.set(Some(glib::monotonic_time()));
        self.arm_title_refresh();
        self.send_pty_bytes(bytes);
    }

    /// Writes paste bytes and opens the paste window: cells born while it is open are pasted.
    /// Every Tililix paste path writes through here. A new one (middle click, a drop, D-Bus)
    /// must too.
    pub(super) fn send_paste_bytes(&self, bytes: Vec<u8>) {
        self.age
            .paste
            .set(PasteState::written(glib::monotonic_time()));
        self.send_pty_bytes(bytes);
    }

    /// Scrolls the view and tells the cell-age tracker how far it really moved: the signed rows
    /// the view moved after clamping (negative toward history, 0 when it could not move). A
    /// move measured with estimated counts is told as a jump instead, and the next frame's
    /// offset replaces the scrollbar's. Every Tililix viewport scroll runs through here.
    pub(in crate::terminal_widget) fn scroll_viewport(&self, by: ViewScroll) -> i64 {
        let by = self
            .with_terminal(LockSite::Other, |t| t.engine_mut().scroll_view_by(by))
            .map(|s| (s.rows_moved, s.rows_moved_exact));
        let (moved, exact) = by.unwrap_or((0, true));
        if exact {
            self.note_viewport_move(moved);
            self.age
                .scrollbar_offset
                .set(self.age.scrollbar_offset.get().saturating_add(moved));
        } else {
            self.note_viewport_jump();
        }
        moved
    }

    /// A viewport scroll moved the view by an unknown number of rows; the next snapshot copy
    /// shows it as a teleport.
    fn note_viewport_jump(&self) {
        let generation = self.snapshot().generation();
        let mut moves = self.age.viewport.get();
        moves.note_jump(generation);
        self.age.viewport.set(moves);
    }

    /// A viewport scroll moved the view by `delta` rows (see `scroll_viewport`); the next
    /// snapshot copy shows it.
    pub(super) fn note_viewport_move(&self, delta: i64) {
        let generation = self.snapshot().generation();
        let mut moves = self.age.viewport.get();
        moves.note(delta, generation);
        self.age.viewport.set(moves);
    }

    /// The cell-age inputs of the shaded frame drawn at `now_us` from the snapshot of
    /// `generation`. They are the last typed key, whether the paste window is open (advanced
    /// to this frame), the viewport moves that snapshot shows and whether it shows a background
    /// reflow's re-laid rows. The writer's queue is read
    /// only while a paste may be in flight.
    pub(in crate::terminal_widget) fn frame_age_inputs(
        &self,
        now_us: i64,
        generation: u64,
    ) -> AgeInputs {
        let paste = self.age.paste.get();
        let queued = if paste.active() {
            self.io
                .writer
                .borrow()
                .as_ref()
                .map_or(0, |writer| writer.stats().queued_input_bytes)
        } else {
            0
        };
        let (paste_open, paste) = crate::shaders::paste_window(paste, now_us, queued);
        self.age.paste.set(paste);
        let mut moves = self.age.viewport.get();
        let (viewport_moves, scroll_delta) = moves.for_frame(generation);
        self.age.viewport.set(moves);
        AgeInputs {
            typed_key_us: self.age.typed_key_us.get(),
            paste_open,
            viewport_moves,
            scroll_delta,
        }
    }
}

#[cfg(test)]
impl super::TerminalWidget {
    /// When key bytes last went to the PTY.
    pub(in crate::terminal_widget) fn typed_key_for_test(&self) -> Option<i64> {
        self.age.typed_key_us.get()
    }

    /// Viewport moves noted so far.
    pub(in crate::terminal_widget) fn viewport_moves_for_test(&self) -> u64 {
        self.age.viewport.get().count()
    }
}

#[cfg(test)]
impl super::TerminalWidget {
    /// The displayed frame's scrollbar numbers `(total, offset, len)`, after a blocking refresh.
    pub(in crate::terminal_widget) fn viewport_for_test(&self) -> (u64, u64, u64) {
        self.refresh_snapshot_blocking();
        let v = self.snapshot().frame().viewport();
        (v.total, v.offset, v.len)
    }

    /// Scrolls the view by `rows` and shows it: a blocking refresh follows, so a press
    /// resolves on the moved frame.
    pub(in crate::terminal_widget) fn scroll_for_test(&self, rows: i32) {
        self.scroll_viewport(ViewScroll::Lines(rows));
        self.refresh_snapshot_blocking();
    }

    /// Scrolls to the oldest row of the history in one move: a relative move walks at most 20,000
    /// lines per call, so a long history needs `Top`.
    pub(in crate::terminal_widget) fn scroll_to_top_for_test(&self) {
        self.scroll_viewport(ViewScroll::Top);
        self.refresh_snapshot_blocking();
    }

    /// Scrolls so row `row` (counted from the oldest kept line) is the view's first.
    pub(in crate::terminal_widget) fn scroll_to_row_for_test(&self, row: u64) {
        let (_, offset, _) = self.viewport_for_test();
        let delta = i64::try_from(row).unwrap_or(i64::MAX) - i64::try_from(offset).unwrap_or(0);
        self.scroll_for_test(i32::try_from(delta).unwrap_or(0));
    }
}
