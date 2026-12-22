//! Clipboard read tests on a real pane; each runs alone through scripts/gtk-test.sh.

use std::sync::{Arc, Mutex};

use super::visibility_tests::{focused_pane, seeded_app, terminal};
use super::*;
use tililix_engine::clipboard::ClipboardLocation;
use tililix_engine::effects::{Answer, RequestId};
use tililix_engine::parser::Terminator;
use tililix_term::events::PendingClipboardRead;
use tililix_term::kitty_host::RequestPort;

const READ: PendingClipboardRead = PendingClipboardRead {
    id: RequestId(1),
    location: ClipboardLocation::Standard,
    terminator: Terminator::Bel,
};

/// A port that records what the pane answers and cancels.
#[derive(Default)]
struct RecordingPort {
    answers: Mutex<Vec<(RequestId, Option<usize>)>>,
    cancels: Mutex<Vec<RequestId>>,
}

impl RequestPort for RecordingPort {
    fn answer(&self, id: RequestId, answer: Answer) -> bool {
        let Answer::Clipboard(contents) = answer else {
            panic!("a clipboard read answered with another kind");
        };
        self.answers
            .lock()
            .unwrap()
            .push((id, contents.map(|c| c.len())));
        true
    }

    fn cancel(&self, id: RequestId) {
        self.cancels.lock().unwrap().push(id);
    }

    fn flush_replies(&self, _unlogged: bool) {}
}

/// A pane whose Kitty port is the recording one.
fn pane_with_recording_port() -> (
    crate::application::Application,
    TerminalWidget,
    Arc<RecordingPort>,
) {
    let (app, _wid, tid) = seeded_app();
    let pane = terminal(&app, tid, focused_pane(&app, tid));
    let port = Arc::new(RecordingPort::default());
    pane.imp().set_kitty_port_for_test(port.clone());
    (app, pane, port)
}

/// The pane's answer is one clipboard answer through the port, which writes every
/// `Answer::Clipboard` unlogged; an empty text is the empty answer.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh an_answered_read_is_flushed_unlogged"]
fn an_answered_read_is_flushed_unlogged() {
    let (_app, pane, port) = pane_with_recording_port();
    pane.imp().answer_read_for_test(&READ, "hello");
    pane.imp().answer_read_for_test(&READ, "");
    assert_eq!(
        *port.answers.lock().unwrap(),
        [(READ.id, Some(5)), (READ.id, None)]
    );
    assert!(port.cancels.lock().unwrap().is_empty());
}

/// An engine cancel closes the open read dialog without answering: the engine already resolved
/// the read.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh an_engine_cancel_closes_the_read_dialog"]
fn an_engine_cancel_closes_the_read_dialog() {
    let (_app, pane, port) = pane_with_recording_port();
    let imp = pane.imp();
    imp.ask_read_for_test(READ);
    assert_eq!(imp.read_state_for_test(), (true, true), "the dialog opens");
    imp.cancel_read_for_test(READ.id);
    assert_eq!(
        imp.read_state_for_test(),
        (false, false),
        "closed, pane free"
    );
    // Let the dialog's close handlers run: none may answer.
    let end = Instant::now() + Duration::from_millis(200);
    while Instant::now() < end {
        glib::MainContext::default().iteration(false);
    }
    assert!(
        port.answers.lock().unwrap().is_empty(),
        "no answer after an engine cancel"
    );
}
