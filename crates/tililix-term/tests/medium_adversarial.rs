//! The Kitty medium cases end to end: the engine raises (or refuses) a request, the host serves it
//! through the real reader, the answer goes back to the engine, and the program's reply is what the
//! test reads. Controls first (a regular file works only with mediums on), then the hostile cases.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tililix_engine::effects::{Answer, RequestId};
use tililix_engine::graphics::decode;
use tililix_engine::graphics::request::FileMediums;
use tililix_term::kitty_host::{
    graphics_config, std_reader, HostParts, KittyHost, Pools, RequestPort, KITTY_POOL_BYTES,
};
use tililix_term::supervisor::Watchdog;
use tililix_term::term::{Replies, Term, TermConfig};

const WITHIN: Duration = Duration::from_secs(2);

/// Answers a `Term` behind a mutex and reports each finished exchange's reply bytes.
struct TermPort {
    term: Arc<Mutex<Term>>,
    done: Mutex<mpsc::Sender<Vec<u8>>>,
}

impl RequestPort for TermPort {
    fn answer(&self, id: RequestId, answer: Answer) -> bool {
        let mut term = self.term.lock().expect("term");
        let ok = term.answer(id, answer);
        let mut replies = Replies::default();
        term.take_replies(&mut replies);
        let bytes: Vec<u8> = replies.iter().flatten().copied().collect();
        let _ = self.done.lock().expect("done").send(bytes);
        ok
    }

    fn cancel(&self, id: RequestId) {
        self.term.lock().expect("term").cancel_request(id);
    }

    fn flush_replies(&self, _unlogged: bool) {}
}

/// Result of one transmission: the requests the engine raised and the reply the program got.
struct Outcome {
    raised: usize,
    reply: String,
}

/// Feeds `seq` to a pane with `mediums`, serves what it raises through the real reader, and
/// returns what the program would read back. Fails the test if no reply arrives in two seconds.
fn exchange(mediums: FileMediums, seq: &str) -> Outcome {
    let mut term = Term::new(TermConfig {
        graphics: Some(graphics_config().expect("limits")),
        file_mediums: mediums,
        cell_px: (10, 20),
        ..TermConfig::test(24, 80)
    })
    .expect("term");
    let raised: Arc<Mutex<Vec<_>>> = Arc::default();
    let sink = Arc::clone(&raised);
    term.set_request_sink(Box::new(move |id, request| {
        sink.lock().expect("sink").push((id, request));
    }));
    let report = term.feed(seq.as_bytes());
    let mut events = Vec::new();
    term.drain_events_into(&mut events);
    let mut replies = Replies::default();
    term.take_replies(&mut replies);
    let mut reply: Vec<u8> = replies.iter().flatten().copied().collect();
    let term = Arc::new(Mutex::new(term));
    let (tx, rx) = mpsc::channel();
    let port = Arc::new(TermPort {
        term: Arc::clone(&term),
        done: Mutex::new(tx),
    });
    let host = KittyHost::from_parts(HostParts {
        port,
        gate: Arc::new(|| FileMediums::On),
        reader: std_reader(),
        decoder: Arc::new(decode::run),
        pools: Pools::new(1),
        watchdog: Watchdog::manual(),
        pool: tililix_engine::graphics::budget::GraphicsPool::new(KITTY_POOL_BYTES),
    });
    let requests: Vec<_> = raised.lock().expect("sink").drain(..).collect();
    let count = requests.len();
    assert_eq!(
        report.suspended.is_some(),
        count > 0,
        "a request suspends the feed"
    );
    for (id, request) in requests {
        host.dispatch(id, request);
        reply.extend(
            rx.recv_timeout(WITHIN)
                .expect("an answer within two seconds"),
        );
    }
    Outcome {
        raised: count,
        reply: String::from_utf8_lossy(&reply).into_owned(),
    }
}

/// A scratch directory under the build's temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("medium-adversarial-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("dir");
        Self(p)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn b64(s: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in s.chunks(3) {
        let n = c.iter().fold(0u32, |a, &b| a << 8 | u32::from(b)) << (8 * (3 - c.len()));
        for k in 0..=c.len() {
            out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
        }
        for _ in c.len() + 1..4 {
            out.push('=');
        }
    }
    out
}

/// A transmit-only request for a 1x1 RGBA image named by `path` through medium `t`.
fn transmit(medium: char, path: &std::path::Path) -> String {
    format!(
        "\x1b_Ga=t,t={medium},f=32,s=1,v=1,i=1;{}\x1b\\",
        b64(path.as_os_str().as_encoded_bytes())
    )
}

#[test]
fn a_regular_file_is_read_only_with_mediums_on() {
    let d = Dir::new("regular");
    let file = d.path("pixel.rgba");
    std::fs::write(&file, [1u8, 2, 3, 255]).expect("file");
    let on = exchange(FileMediums::On, &transmit('f', &file));
    assert_eq!(on.raised, 1);
    assert!(on.reply.contains("OK"), "{:?}", on.reply);
    // Control: with the setting off the same request is refused and never raised.
    let off = exchange(FileMediums::Off, &transmit('f', &file));
    assert_eq!(off.raised, 0, "file_mediums_off_means_no_request");
    assert!(off.reply.contains("EINVAL"), "{:?}", off.reply);
    assert!(!off.reply.contains("OK"));
}

#[test]
fn a_fifo_is_refused_within_two_seconds() {
    let d = Dir::new("fifo");
    let fifo = d.path("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(status.success());
    // Nothing ever writes to the pipe: a blocking open or read would hang the exchange.
    let (tx, rx) = mpsc::channel();
    let path = fifo.clone();
    std::thread::spawn(move || {
        let _ = tx.send(exchange(FileMediums::On, &transmit('f', &path)));
    });
    let out = rx
        .recv_timeout(WITHIN)
        .expect("answered within two seconds");
    assert!(out.reply.contains("EBADF"), "{:?}", out.reply);
    assert!(!out.reply.contains("OK"));
}

#[test]
fn shared_memory_is_unsupported_and_raises_no_request() {
    let out = exchange(
        FileMediums::On,
        "\x1b_Ga=t,t=s,f=32,s=1,v=1,i=1;L2Rldi9zaG0veA==\x1b\\",
    );
    assert_eq!(out.raised, 0);
    assert!(out.reply.contains("EINVAL"), "{:?}", out.reply);
}

#[test]
fn a_symlink_to_a_secret_is_refused() {
    let d = Dir::new("link");
    let target = d.path("secret");
    std::fs::write(&target, [9u8; 4]).expect("file");
    let link = d.path("link");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    let out = exchange(FileMediums::On, &transmit('f', &link));
    assert!(
        !out.reply.contains("OK"),
        "a final symlink must not be followed: {:?}",
        out.reply
    );
}

#[test]
fn a_directory_and_a_proc_path_are_refused() {
    let d = Dir::new("dir");
    let dir = exchange(FileMediums::On, &transmit('f', &d.0));
    assert!(!dir.reply.contains("OK"), "{:?}", dir.reply);
    let proc = exchange(
        FileMediums::On,
        &transmit('f', std::path::Path::new("/proc/self/environ")),
    );
    assert!(!proc.reply.contains("OK"), "{:?}", proc.reply);
}

#[test]
fn proc_sys_and_dev_paths_get_the_same_reply_as_a_missing_file() {
    let d = Dir::new("uniform");
    let missing = exchange(FileMediums::On, &transmit('f', &d.path("absent")));
    assert!(!missing.reply.contains("OK"), "{:?}", missing.reply);
    for path in [
        "/proc/self/environ",
        "/proc/self/mem",
        "/sys/kernel/notes",
        "/dev/zero",
        "/dev/null",
        "/dev/stdin",
    ] {
        let got = exchange(FileMediums::On, &transmit('f', std::path::Path::new(path)));
        assert_eq!(
            got.reply, missing.reply,
            "{path} must not be told apart from a missing file"
        );
    }
}

#[test]
fn every_refusal_of_a_requested_read_is_one_reply() {
    let d = Dir::new("refusals");
    let file = d.path("big");
    std::fs::write(&file, vec![0u8; 64]).expect("file");
    let link = d.path("link");
    std::os::unix::fs::symlink(&file, &link).expect("symlink");
    let relative = exchange(
        FileMediums::On,
        "\x1b_Ga=t,t=f,f=32,s=1,v=1,i=1;cmVsL3BhdGg=\x1b\\",
    );
    let replies = [
        exchange(FileMediums::On, &transmit('f', &d.path("absent"))).reply,
        exchange(FileMediums::On, &transmit('f', &link)).reply,
        exchange(FileMediums::On, &transmit('f', &d.0)).reply,
        relative.reply,
    ];
    assert!(
        replies.iter().all(|r| *r == replies[0]),
        "a program must not tell a missing file from a refused one: {replies:?}"
    );
}
