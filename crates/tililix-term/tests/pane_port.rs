//! A request answered from outside the parse thread: the reply reaches the PTY and the input parked
//! behind the request is applied, though the program is silent and sends nothing more.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tililix_engine::effects::{Answer, Request, RequestId};
use tililix_engine::graphics::request::{FileAnswer, FileMediums};
use tililix_pty::eventfd::EventFd;
use tililix_pty::writer::{PtyWriter, WriteSignal};
use tililix_pty::{Launch, PtyProcess};
use tililix_term::kitty_host::RequestPort;
use tililix_term::pane_port::PanePort;
use tililix_term::parse::{ParseConfig, ParseIo, ParseThread};
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};
use tililix_term::wake::WakeSink;

const WAIT: Duration = Duration::from_secs(20);

struct CountWake(AtomicUsize);

impl WakeSink for CountWake {
    fn wake(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

struct Pane {
    shared: Arc<TerminalShared>,
    port: PanePort,
    requests: Receiver<(RequestId, Request)>,
    replies: Receiver<Vec<u8>>,
    process: Option<PtyProcess>,
    parse: Option<ParseThread>,
}

/// A Kitty file transmission of `/tmp/x` with id 31, raising a read request.
const REQUEST: &str = r"\033_Ga=t,t=f,f=32,s=1,v=1,i=31;L3RtcC94\033\\";

impl Pane {
    /// Runs `script` in `sh`, on a pane whose terminal serves requests through a channel.
    fn start(script: &str) -> Self {
        let argv: Vec<std::ffi::OsString> = vec!["sh".into(), "-c".into(), script.into()];
        let launch = Launch::command(&argv, std::path::Path::new("/")).expect("program resolves");
        let env: Vec<_> = std::env::vars_os().collect();
        let process = tililix_pty::spawn_pty(&launch, &env, 80, 24, 0, 0).expect("spawn");
        let wakeup = Arc::new(EventFd::new().expect("eventfd"));
        let signal: Arc<dyn WriteSignal> = wakeup.clone();
        let writer = Arc::new(PtyWriter::new(process.master(), signal));
        let replies = writer.tap();
        let mut term = Term::new(TermConfig {
            graphics: Some(tililix_term::kitty_host::graphics_config().expect("graphics")),
            file_mediums: FileMediums::On,
            cell_px: (10, 20),
            ..TermConfig::test(24, 80)
        })
        .expect("term");
        let (tx, requests) = mpsc::channel();
        let tx = Mutex::new(tx);
        term.set_request_sink(Box::new(move |id, request| {
            let _ = tx.lock().expect("sink").send((id, request));
        }));
        let resume = wakeup.clone();
        term.set_resume_signal(Arc::new(move || resume.signal()));
        let shared = TerminalShared::new(term);
        let ui: Arc<dyn WakeSink> = Arc::new(CountWake(AtomicUsize::new(0)));
        let port = PanePort::new(&shared, writer.clone(), wakeup.clone(), ui.clone());
        let parse = ParseThread::spawn(
            shared.clone(),
            ParseIo {
                master: process.master(),
                writer,
                wakeup,
            },
            ParseConfig {
                pane: 900,
                hostname: "testhost".into(),
                wake: ui,
                tap: None,
                on_started: None,
            },
        )
        .expect("parse thread");
        Self {
            shared,
            port,
            requests,
            replies,
            process: Some(process),
            parse: Some(parse),
        }
    }

    fn next_request(&self) -> RequestId {
        self.requests.recv_timeout(WAIT).expect("a request").0
    }

    fn title(&self) -> String {
        self.shared.lock().expect("lock").title().to_owned()
    }

    /// Waits (bounded) until the terminal's title is `want`.
    fn wait_title(&self, want: &str) {
        let end = Instant::now() + WAIT;
        while self.title() != want {
            assert!(
                Instant::now() < end,
                "title is {:?}, not {want:?}",
                self.title()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        if let Some(parse) = self.parse.take() {
            parse.shutdown();
        }
        self.process.take();
    }
}

#[test]
fn an_answer_wakes_the_parked_parse_thread() {
    // The program asks, then waits in silence: nothing more will ever be written.
    let pane = Pane::start(&format!(
        "printf '{REQUEST}\\033]2;AFTER\\007'; exec sleep 60"
    ));
    let id = pane.next_request();
    assert_ne!(pane.title(), "AFTER", "the input waits behind the request");
    assert!(pane.port.answer(id, Answer::File(FileAnswer::Failed)));
    let reply = pane
        .replies
        .recv_timeout(WAIT)
        .expect("the reply reaches the PTY");
    assert!(
        reply.starts_with(b"\x1b_Gi=31"),
        "{:?}",
        String::from_utf8_lossy(&reply)
    );
    pane.wait_title("AFTER");
}

#[test]
fn a_late_answer_wakes_nothing() {
    let pane = Pane::start(&format!(
        "printf '{REQUEST}\\033]2;AFTER\\007'; exec sleep 60"
    ));
    let id = pane.next_request();
    assert!(pane.port.answer(id, Answer::File(FileAnswer::Failed)));
    pane.wait_title("AFTER");
    let _ = pane.replies.recv_timeout(WAIT).expect("first reply");
    assert!(!pane.port.answer(id, Answer::File(FileAnswer::Failed)));
    pane.port.cancel(id);
    assert!(pane
        .replies
        .recv_timeout(Duration::from_millis(300))
        .is_err());
}

#[test]
fn a_cancel_resumes_the_parse_thread() {
    let pane = Pane::start(&format!(
        "printf '{REQUEST}\\033]2;AFTER\\007'; exec sleep 60"
    ));
    let id = pane.next_request();
    pane.port.cancel(id);
    pane.wait_title("AFTER");
}

#[test]
fn a_resize_while_suspended_cancels_and_resumes_the_parse_thread() {
    let pane = Pane::start(&format!(
        "printf '{REQUEST}\\033]2;AFTER\\007'; exec sleep 60"
    ));
    let _ = pane.next_request();
    pane.shared
        .lock()
        .expect("lock")
        .resize(30, 90)
        .expect("resize");
    pane.wait_title("AFTER");
}

#[test]
fn three_chained_requests_resume_once_each() {
    let pane = Pane::start(&format!(
        "printf '{REQUEST}{REQUEST}{REQUEST}\\033]2;AFTER\\007'; exec sleep 60"
    ));
    for _ in 0..3 {
        assert_ne!(pane.title(), "AFTER");
        let id = pane.next_request();
        assert!(pane.port.answer(id, Answer::File(FileAnswer::Failed)));
    }
    pane.wait_title("AFTER");
}

#[test]
fn the_pty_is_not_read_while_a_request_is_pending() {
    // 4 MiB follow the request; the parse thread must leave them in the kernel.
    let pane = Pane::start(&format!(
        "printf '{REQUEST}'; head -c 4194304 /dev/zero | tr '\\0' x; exec sleep 60"
    ));
    let id = pane.next_request();
    // The child floods the PTY; with reading paused the kernel buffer fills and holds the rest.
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        pane.shared.bytes_fed() < 1 << 20,
        "{} bytes were read while the request was pending",
        pane.shared.bytes_fed()
    );
    assert!(pane.shared.lock().expect("lock").is_parked());
    assert!(pane.port.answer(id, Answer::File(FileAnswer::Failed)));
}
