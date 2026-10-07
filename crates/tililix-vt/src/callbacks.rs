//! What the libghostty-vt callbacks write into: the per-terminal state the
//! trampolines in `ffi` reach through their userdata, and the conversions
//! from raw callback arguments to [`TerminalEvent`]s.

use std::cell::Cell;

use crate::ffi;
use crate::terminal::{ProgressState, TerminalEvent};

/// Per-terminal userdata carried through C callbacks.
///
/// Shared between [`Terminal`](crate::Terminal) and the trampolines in [`ffi`], so it is only
/// ever reached through `&CallbackState` (see [`ffi::CallbackUserdata`]);
/// `Cell` gives the mutability. `Cell` rather than `RefCell` so no handler
/// can panic on a borrow and unwind into C.
pub(crate) struct CallbackState {
    /// Pending events from callbacks.
    pub(crate) events: Cell<Vec<TerminalEvent>>,
    /// Accumulator for write-PTY data.
    pub(crate) write_pty_buf: Cell<Vec<Vec<u8>>>,
    /// Terminal dimensions for the SIZE callback.
    pub(crate) cols: Cell<u16>,
    pub(crate) rows: Cell<u16>,
    pub(crate) cell_width: Cell<u32>,
    pub(crate) cell_height: Cell<u32>,
}

impl CallbackState {
    fn push_event(&self, event: TerminalEvent) {
        let mut events = self.events.take();
        events.push(event);
        self.events.set(events);
    }

    /// Queues a reply the terminal wants written back to the PTY.
    pub(crate) fn on_write_pty(&self, data: &[u8]) {
        let mut buf = self.write_pty_buf.take();
        buf.push(data.to_vec());
        self.write_pty_buf.set(buf);
    }

    /// `(rows, cols, cell_width, cell_height)` for XTWINOPS size reports.
    pub(crate) fn size(&self) -> (u16, u16, u32, u32) {
        (
            self.rows.get(),
            self.cols.get(),
            self.cell_width.get(),
            self.cell_height.get(),
        )
    }

    pub(crate) fn on_bell(&self) {
        self.push_event(TerminalEvent::Bell);
    }

    /// Queues a title change; `title` is converted lossily from UTF-8.
    pub(crate) fn on_title_changed(&self, title: &[u8]) {
        self.push_event(TerminalEvent::TitleChanged(
            String::from_utf8_lossy(title).into_owned(),
        ));
    }

    /// Queues a raw working-directory report.
    pub(crate) fn on_pwd_reported(&self, raw: Vec<u8>) {
        self.push_event(TerminalEvent::PwdReported(raw));
    }

    /// Queues an OSC 9/777 notification, minus ConEmu residue.
    pub(crate) fn on_desktop_notification(&self, title: &[u8], body: &[u8]) {
        if let Some(event) = desktop_notification_event(title, body) {
            self.push_event(event);
        }
    }

    /// Queues an OSC 9;4 report; unknown states are dropped.
    pub(crate) fn on_progress_report(&self, state: i32, progress: i8) {
        if let Some(progress) = progress_state(state, progress) {
            self.push_event(TerminalEvent::Progress(progress));
        }
    }
}

/// The event for a notification request, or `None` for ConEmu residue.
///
/// libghostty-vt turns an OSC 9 payload it cannot parse as ConEmu (`9;1`,
/// `9;4;7`, `9;42;x`) into a notification body. foot's rule drops those:
/// empty title and a body of ASCII digits followed by `;` or the end. The
/// accepted cost is that an all-digit OSC 9 notification is lost.
fn desktop_notification_event(title: &[u8], body: &[u8]) -> Option<TerminalEvent> {
    if title.is_empty() && is_conemu_residue(body) {
        return None;
    }
    Some(TerminalEvent::DesktopNotification {
        title: String::from_utf8_lossy(title).into_owned(),
        body: String::from_utf8_lossy(body).into_owned(),
    })
}

/// Whether `body` matches `^[0-9]+(;|$)`.
fn is_conemu_residue(body: &[u8]) -> bool {
    let digits = body.iter().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && matches!(body.get(digits), None | Some(b';'))
}

/// Maps a C progress report (`progress` is -1 when omitted) to
/// [`ProgressState`], clamping to 0..=100 even though upstream already does.
fn progress_state(state: i32, progress: i8) -> Option<ProgressState> {
    let percent = u8::try_from(progress).ok().map(|p| p.min(100));
    Some(match state {
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_REMOVE => ProgressState::Remove,
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_SET => ProgressState::Set(percent.unwrap_or(0)),
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_ERROR => ProgressState::Error(percent),
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_INDETERMINATE => ProgressState::Indeterminate,
        ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_PAUSE => ProgressState::Paused(percent),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conemu_residue_rule() {
        for body in ["1", "7", "12", "4;5", "42;payload", "0;"] {
            assert!(is_conemu_residue(body.as_bytes()), "{body:?}");
        }
        for body in ["", "x1", "3 tests failed", "1a", ";1", "2026-10-04"] {
            assert!(!is_conemu_residue(body.as_bytes()), "{body:?}");
        }
    }

    #[test]
    fn residue_rule_needs_an_empty_title() {
        assert_eq!(desktop_notification_event(b"", b"1"), None);
        assert_eq!(
            desktop_notification_event(b"Build", b"1"),
            Some(TerminalEvent::DesktopNotification {
                title: "Build".into(),
                body: "1".into(),
            })
        );
    }

    #[test]
    fn progress_mapping_clamps_and_drops_unknown_states() {
        use ProgressState::*;
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_SET, 120),
            Some(Set(100))
        );
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_SET, -1),
            Some(Set(0))
        );
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_ERROR, -5),
            Some(Error(None))
        );
        assert_eq!(
            progress_state(ffi::GHOSTTY_TERMINAL_PROGRESS_STATE_PAUSE, 100),
            Some(Paused(Some(100)))
        );
        assert_eq!(progress_state(5, 50), None);
    }
}
