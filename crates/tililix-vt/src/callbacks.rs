//! What the libghostty-vt callbacks write into: the per-terminal state the
//! trampolines in `ffi` reach through their userdata, and the conversions
//! from raw callback arguments to [`TerminalEvent`]s.

use std::cell::Cell;

use crate::clipboard::{ClipboardLocation, ClipboardRead, WriteResult};
use crate::ffi;
use crate::terminal::{ProgressState, Terminal, TerminalEvent};

/// Replies drained from the terminal, boundaries kept so each one is queued or dropped whole.
#[derive(Debug, Default)]
pub struct Replies {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Replies {
    /// Appends one reply; an empty one is skipped (it would write nothing).
    pub(crate) fn push(&mut self, reply: &[u8]) {
        if reply.is_empty() {
            return;
        }
        self.bytes.extend_from_slice(reply);
        self.ends.push(self.bytes.len());
    }

    /// Each reply, in the order the terminal produced them.
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        self.ends.iter().scan(0usize, move |start, &end| {
            let reply = &self.bytes[*start..end];
            *start = end;
            Some(reply)
        })
    }

    /// Number of replies, not bytes.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Empties it, keeping both buffers' capacity.
    pub fn clear(&mut self) {
        self.bytes.clear();
        self.ends.clear();
    }
}

impl Terminal {
    /// Clears `out`, then swaps it with the internal buffer, so steady-state draining allocates nothing.
    pub fn drain_write_pty_into(&mut self, out: &mut Replies) {
        out.clear();
        let mut pending = self.callback_state.write_pty_buf.take();
        std::mem::swap(out, &mut pending);
        self.callback_state.write_pty_buf.set(pending);
    }

    /// Moves every queued event into `out`, oldest first; the internal buffer keeps its capacity.
    pub fn drain_events_into(&mut self, out: &mut impl Extend<TerminalEvent>) {
        let mut events = self.callback_state.events.take();
        out.extend(events.drain(..));
        self.callback_state.events.set(events);
    }
}

/// Per-terminal userdata carried through C callbacks.
///
/// Shared between [`Terminal`](crate::Terminal) and the trampolines in [`ffi`], so it is only
/// ever reached through `&CallbackState` (see [`ffi::CallbackUserdata`]);
/// `Cell` gives the mutability. `Cell` rather than `RefCell` so no handler
/// can panic on a borrow and unwind into C.
pub(crate) struct CallbackState {
    /// Pending events from callbacks.
    pub(crate) events: Cell<Vec<TerminalEvent>>,
    /// Replies to write back to the PTY, one entry per callback.
    pub(crate) write_pty_buf: Cell<Replies>,
    /// Terminal dimensions for the SIZE callback.
    pub(crate) cols: Cell<u16>,
    pub(crate) rows: Cell<u16>,
    pub(crate) cell_width: Cell<u32>,
    pub(crate) cell_height: Cell<u32>,
    /// The terminal's render state, locked by the hold-begin capture.
    pub(crate) render: crate::snapshot::RenderHandle,
    /// Shared with the main thread through `Terminal::hold_state`.
    pub(crate) hold: std::sync::Arc<crate::hold::HoldState>,
    /// Shared with the main thread through `Terminal::clipboard_shared`.
    pub(crate) clipboard: std::sync::Arc<crate::clipboard::ClipboardShared>,
    /// Set by the read callback: the next write is checked for libghostty's
    /// empty answer to that read. Cleared by that write and after every feed.
    pub(crate) expect_empty_read: Cell<Option<ClipboardLocation>>,
}

impl CallbackState {
    fn push_event(&self, event: TerminalEvent) {
        let mut events = self.events.take();
        events.push(event);
        self.events.set(events);
    }

    /// Queues a reply the terminal wants written back to the PTY, as one
    /// entry, except libghostty's empty answer to the read just noted (same
    /// letter): that one becomes a [`TerminalEvent::ClipboardRead`],
    /// answered later.
    pub(crate) fn on_write_pty(&self, data: &[u8]) {
        if let Some(location) = self.expect_empty_read.take() {
            if let Some(terminator) = crate::clipboard::empty_read_answer(data, location) {
                self.clipboard.note_read_queued();
                self.push_event(TerminalEvent::ClipboardRead(ClipboardRead {
                    location,
                    terminator,
                }));
                return;
            }
        }
        let mut buf = self.write_pty_buf.take();
        buf.push(data);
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

    /// Render-hold callback body, on the feeding thread with the terminal
    /// locked (lock order terminal → render). Begin: capture the frame the
    /// program wants left on screen, then mark the hold. End: unmark it.
    /// The caller never feeds while holding the render guard, or this deadlocks.
    pub(crate) fn on_render_hold(&self, terminal: ffi::GhosttyTerminal, held: bool) {
        if held {
            self.render.lock().capture_hold_frame(terminal);
            self.hold.begin();
        } else {
            self.hold.end();
        }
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

    /// Answers a write: DENIED while writes are denied, INVALID_DATA when the
    /// entries carry no UTF-8 text, else SUCCESS with the event queued.
    pub(crate) fn on_clipboard_write(
        &self,
        location: ClipboardLocation,
        entries: &[(&[u8], &[u8])],
    ) -> WriteResult {
        if self.clipboard.writes_denied() {
            return WriteResult::Denied;
        }
        match crate::clipboard::write_from_entries(location, entries) {
            Some(write) => {
                self.push_event(TerminalEvent::ClipboardWrite(write));
                WriteResult::Success
            }
            None => WriteResult::InvalidData,
        }
    }

    /// Notes a read so its empty answer is dropped, unless reads are denied
    /// or `MAX_PENDING_READS` are pending: libghostty's empty answer then
    /// goes out in order. Always replaces an earlier note, so a stale one
    /// can never take this read's answer.
    pub(crate) fn on_clipboard_read(&self, location: ClipboardLocation) {
        let refused = self.clipboard.reads_denied()
            || self.clipboard.pending_reads() >= crate::clipboard::MAX_PENDING_READS;
        self.expect_empty_read.set((!refused).then_some(location));
    }

    /// End of a `vt_write`: libghostty writes a read's empty answer inside
    /// the same call, so a flag still set here would swallow a later reply.
    pub(crate) fn end_feed(&self) {
        self.expect_empty_read.set(None);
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

#[cfg(test)]
mod drain_tests {
    use super::*;
    use crate::terminal::{Terminal, TerminalEvent};

    fn terminal() -> Terminal {
        Terminal::new(24, 80, 100).expect("terminal creation")
    }

    #[test]
    fn replies_keep_their_boundaries() {
        let mut replies = Replies::default();
        replies.push(b"\x1b[?62c");
        replies.push(b"");
        replies.push(b"\x1b[8;24;80t");
        assert_eq!(replies.len(), 2, "an empty reply is skipped");
        assert_eq!(
            replies.iter().collect::<Vec<_>>(),
            [&b"\x1b[?62c"[..], &b"\x1b[8;24;80t"[..]]
        );
        replies.clear();
        assert!(replies.is_empty());
        assert_eq!(replies.iter().count(), 0);
    }

    /// One callback, one reply: each can then be queued or dropped whole.
    /// If this fails because libghostty split one reply over two callbacks,
    /// whole-reply dropping would need merging.
    #[test]
    fn draining_keeps_each_reply_whole() {
        let mut term = terminal();
        let mut out = Replies::default();
        term.feed(b"\x1b[c\x1b[18t");
        term.drain_write_pty_into(&mut out);
        assert_eq!(out.len(), 2, "{out:?}");
        let replies: Vec<&[u8]> = out.iter().collect();
        assert!(replies[0].starts_with(b"\x1b[?"), "{replies:?}");
        assert!(replies[1].starts_with(b"\x1b[8;24;80"), "{replies:?}");
        term.drain_write_pty_into(&mut out);
        assert!(out.is_empty(), "a drain leaves nothing behind");
    }

    /// Steady state swaps two buffers back and forth and allocates nothing.
    #[test]
    fn draining_reuses_two_buffers() {
        let mut term = terminal();
        let mut out = Replies::default();
        let mut buffers = Vec::new();
        for _ in 0..4 {
            term.feed(b"\x1b[c");
            term.drain_write_pty_into(&mut out);
            buffers.push(out.bytes.as_ptr());
        }
        assert_eq!(buffers[0], buffers[2]);
        assert_eq!(buffers[1], buffers[3]);
    }

    #[test]
    fn draining_events_appends_in_order() {
        let mut term = terminal();
        let mut out = Vec::new();
        term.feed(b"\x07\x1b]2;t\x07");
        term.drain_events_into(&mut out);
        assert_eq!(
            out,
            [TerminalEvent::Bell, TerminalEvent::TitleChanged("t".into())]
        );
        term.drain_events_into(&mut out);
        assert_eq!(out.len(), 2, "nothing new, nothing added");
    }

    /// An empty answer that never comes (libghostty failed to write it)
    /// leaves no flag behind: a later denied read's own empty answer goes
    /// out instead of being taken for the first read's.
    #[test]
    fn a_read_without_its_empty_answer_leaves_no_flag() {
        let mut term = terminal();
        let clipboard = term.clipboard_shared();
        clipboard.set_reads_denied(false);
        term.callback_state
            .on_clipboard_read(crate::clipboard::ClipboardLocation::Standard);
        term.feed(b"x");
        assert_eq!(term.callback_state.expect_empty_read.get(), None);
        clipboard.set_reads_denied(true);
        let mut out = Replies::default();
        term.feed(b"\x1b]52;c;?\x07");
        term.drain_write_pty_into(&mut out);
        assert_eq!(out.iter().collect::<Vec<_>>(), [&b"\x1b]52;c;\x07"[..]]);
        let mut events = Vec::new();
        term.drain_events_into(&mut events);
        assert!(events.is_empty(), "{events:?}");
    }

    /// The empty answer is dropped only for the location the read named:
    /// a flag for `s` lets a `c` answer through.
    #[test]
    fn an_empty_answer_for_another_location_passes_through() {
        let mut term = terminal();
        term.clipboard_shared().set_reads_denied(false);
        term.callback_state
            .on_clipboard_read(crate::clipboard::ClipboardLocation::Selection);
        term.callback_state.on_write_pty(b"\x1b]52;c;\x07");
        let mut out = Replies::default();
        term.drain_write_pty_into(&mut out);
        assert_eq!(out.len(), 1, "{out:?}");
        let mut events = Vec::new();
        term.drain_events_into(&mut events);
        assert!(events.is_empty(), "{events:?}");
    }

    /// Another write right after a read (OSC 5522's EPERM, say) passes
    /// through and clears the flag.
    #[test]
    fn a_write_that_is_not_the_empty_answer_passes_through() {
        let term = terminal();
        term.clipboard_shared().set_reads_denied(false);
        let state = &term.callback_state;
        state.on_clipboard_read(crate::clipboard::ClipboardLocation::Primary);
        state.on_write_pty(b"\x1b[?62;22c");
        assert_eq!(state.expect_empty_read.get(), None);
        state.on_write_pty(b"\x1b]52;p;\x07");
        let replies = state.write_pty_buf.take();
        assert_eq!(replies.len(), 2, "nothing was dropped: {replies:?}");
    }
}
