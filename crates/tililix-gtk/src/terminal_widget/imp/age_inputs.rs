//! What the cell-age bookkeeping learns from this pane's input: when key bytes last went to
//! the PTY, the paste window, and the viewport moves. All three reach the renderer with each
//! shaded frame.

use std::cell::Cell;

use tililix_render::types::AgeInputs;
use tililix_vt::Terminal;

use crate::shaders::{PasteState, RelayoutMarks, ViewportMoves};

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
    /// Reflow steps that re-laid shown rows, until a frame reports them.
    relayout: Cell<RelayoutMarks>,
}

/// Runs `scroll` on `t` and returns how far it moved the viewport, in rows: new viewport
/// offset − old offset (negative = toward history; 0 when it could not move). Every Tililix
/// viewport scroll runs through here. Its caller hands the result to `note_viewport_move`
/// once the lock is released.
pub(super) fn measured_scroll(t: &mut Terminal, scroll: impl FnOnce(&mut Terminal)) -> i64 {
    let offset = |t: &Terminal| i64::try_from(t.scrollbar_state().1).unwrap_or(i64::MAX);
    let before = offset(t);
    scroll(t);
    offset(t).saturating_sub(before)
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

    /// A viewport scroll moved the view by `delta` rows (see `measured_scroll`); the next
    /// snapshot copy shows it.
    pub(super) fn note_viewport_move(&self, delta: i64) {
        let generation = self.snapshot().generation();
        let mut moves = self.age.viewport.get();
        moves.note(delta, generation);
        self.age.viewport.set(moves);
    }

    /// A background reflow step replaced rows the viewport shows; the next snapshot copy
    /// shows them re-laid, and that frame's changed cells are not writes.
    pub(super) fn note_relayout(&self) {
        let generation = self.snapshot().generation();
        let mut marks = self.age.relayout.get();
        marks.note(generation);
        self.age.relayout.set(marks);
    }

    /// The cell-age inputs of the shaded frame drawn at `now_us` from the snapshot of
    /// `generation`. They are the last typed key, whether the paste window is open (advanced
    /// to this frame), the viewport moves that snapshot shows and whether it shows a background
    /// reflow's re-laid rows. The writer's queue is read
    /// only while a paste may be in flight.
    pub(super) fn frame_age_inputs(&self, now_us: i64, generation: u64) -> AgeInputs {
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
        let mut marks = self.age.relayout.get();
        let relayout = marks.for_frame(generation);
        self.age.relayout.set(marks);
        AgeInputs {
            typed_key_us: self.age.typed_key_us.get(),
            paste_open,
            viewport_moves,
            scroll_delta,
            relayout,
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
