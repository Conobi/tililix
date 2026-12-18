//! Drives a child program on a pty through a [`Subject`], and runs the pinned esctest2 that way.

use std::ffi::OsString;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use tililix_pty::eventfd::EventFd;
use tililix_pty::reader::{poll_master, PtyReader, ReadOutcome};
use tililix_pty::writer::{PtyWriter, WriteSignal};
use tililix_pty::{spawn_local, Launch};

use crate::intercept::{ChecksumSource, Interceptor};
use crate::subject::Subject;
use crate::types::Size;

struct NoSignal;

impl WriteSignal for NoSignal {
    fn queue_nonempty(&self) {}
}

fn err<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Runs `argv` on a pty of `size`, feeds its output to `subject` (through `hook` when given, which
/// answers checksum requests), writes the subject's replies back, and returns the exit status.
/// The child gets only `TERM=xterm` and `PATH=/usr/bin:/bin`. Kills it at `deadline`.
///
/// # Errors
///
/// A message when the spawn or the pty I/O fails, or the deadline passes (it contains `deadline`).
pub fn pump<S: Subject, C: ChecksumSource<S>>(
    subject: &mut S,
    hook: Option<(&mut Interceptor, &mut C)>,
    argv: &[OsString],
    size: Size,
    deadline: Duration,
) -> Result<i32, String> {
    pump_capped(subject, hook, argv, size, deadline, OUTPUT_CAP)
}

/// Child output one run may feed to a subject: 64 MiB.
pub const OUTPUT_CAP: usize = 64 * 1024 * 1024;

/// [`pump`] with an explicit `cap` on the bytes read from the child; past it the child is killed
/// and the run fails with a message containing `output cap`.
///
/// # Errors
///
/// As [`pump`], plus the cap.
pub fn pump_capped<S: Subject, C: ChecksumSource<S>>(
    subject: &mut S,
    mut hook: Option<(&mut Interceptor, &mut C)>,
    argv: &[OsString],
    size: Size,
    deadline: Duration,
    cap: usize,
) -> Result<i32, String> {
    let cwd = std::env::temp_dir();
    let launch = Launch::command(argv, &cwd).map_err(err("launch"))?;
    let env = [
        (OsString::from("TERM"), OsString::from("xterm")),
        (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
    ];
    let child =
        Arc::new(spawn_local(&launch, &env, size.cols, size.rows, 0, 0).map_err(err("spawn"))?);
    let master = child.master();
    let (reader, writer, wake) = (
        PtyReader::new(Arc::clone(&master)),
        PtyWriter::new(Arc::clone(&master), Arc::new(NoSignal)),
        EventFd::new().map_err(err("eventfd"))?,
    );

    // The watchdog waits on a channel, not on a clock loop: dropping `done` cancels it.
    let (done, cancelled) = mpsc::channel::<()>();
    let (killer, timed_out) = (
        Arc::clone(&child),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    let flag = Arc::clone(&timed_out);
    let watchdog = std::thread::spawn(move || {
        if cancelled.recv_timeout(deadline) == Err(mpsc::RecvTimeoutError::Timeout) {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = killer.kill(libc_sigkill());
        }
    });

    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0usize;
    let outcome = (|| -> Result<(), String> {
        loop {
            let ready =
                poll_master(master.as_fd(), writer.has_pending(), &wake).map_err(err("poll"))?;
            if ready.writable {
                writer.drain().map_err(err("drain"))?;
            }
            if !ready.readable {
                continue;
            }
            loop {
                match reader.read(&mut buf).map_err(err("read"))? {
                    ReadOutcome::Data(n) => {
                        total = total.saturating_add(n);
                        if total > cap {
                            let _ = child.kill(libc_sigkill());
                            return Err(format!("the child passed its {cap}-byte output cap"));
                        }
                        // Only `h`, `l` and `t` end a sequence that can ask for a size; a query after it must see it.
                        for piece in buf[..n].split_inclusive(|b| matches!(b, b'h' | b'l' | b't')) {
                            let replies = match hook.as_mut() {
                                Some((ic, src)) => ic.process(subject, piece, &mut **src),
                                None => {
                                    subject.feed(piece);
                                    subject.replies()
                                }
                            };
                            for r in replies {
                                writer.write_input(&r).map_err(err("write"))?;
                            }
                            // A program-requested size is applied to the subject and the pty alike.
                            if let Some(to) = subject.take_resize_request() {
                                if subject.resize(to).is_ok() {
                                    child
                                        .resize(to.cols, to.rows, 0, 0)
                                        .map_err(err("resize"))?;
                                }
                            }
                        }
                    }
                    ReadOutcome::WouldBlock => break,
                    ReadOutcome::Eof => return Ok(()),
                }
            }
        }
    })();
    drop(done);
    let _ = watchdog.join();
    if let Some((ic, _)) = hook.as_mut() {
        let _ = ic.finish(subject);
    }
    if timed_out.load(std::sync::atomic::Ordering::SeqCst) {
        let _ = child.wait();
        return Err(format!(
            "the child ran past its {deadline:?} deadline and was killed"
        ));
    }
    outcome?;
    child.wait().map_err(err("wait"))
}

/// SIGKILL's number, so this crate needs no `libc` dependency of its own.
const fn libc_sigkill() -> i32 {
    9
}

/// The environment of one esctest2 run.
pub struct EsctestConfig {
    /// Absolute path of `python3`.
    pub python: PathBuf,
    /// The extracted `esctest2-<commit>/esctest` directory.
    pub dir: PathBuf,
    /// A new empty directory for HOME and the log.
    pub scratch: PathBuf,
    pub deadline: Duration,
}

/// `python3` as an absolute path from `PATH`.
pub fn find_python() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join("python3"))
        .find(|p| p.is_absolute() && p.is_file())
}

/// The `esctest` directory inside a verified extraction of the pinned archive.
pub fn esctest_dir(tree: &Path, commit: &str) -> PathBuf {
    tree.join(format!("esctest2-{commit}")).join("esctest")
}

/// Runs esctest2 once at 80x25 against `subject` and returns its log text. The oracle answers
/// DECRQCRA itself (configure `xt_checksum_extension: Some(23)`); other subjects pass a `hook`.
///
/// # Errors
///
/// The pump's errors, or a missing log.
pub fn run_esctest<S: Subject, C: ChecksumSource<S>>(
    subject: &mut S,
    hook: Option<(&mut Interceptor, &mut C)>,
    cfg: &EsctestConfig,
) -> Result<String, String> {
    let log = cfg.scratch.join("esctest.log");
    let home = cfg.scratch.join("home");
    std::fs::create_dir_all(&home).map_err(err("scratch"))?;
    let python_dir = cfg.python.parent().ok_or("python3 has no directory")?;
    // The child's PATH is fixed by `pump`; python and its standard library are found by absolute path.
    let argv: Vec<OsString> = vec![
        "/usr/bin/env".into(),
        "-C".into(),
        cfg.dir.clone().into(),
        format!("PATH={}:/usr/bin:/bin", python_dir.display()).into(),
        format!("HOME={}", home.display()).into(),
        "LANG=C.UTF-8".into(),
        "PYTHONDONTWRITEBYTECODE=1".into(),
        "PYTHONNOUSERSITE=1".into(),
        cfg.python.clone().into(),
        "esctest.py".into(),
        "--expected-terminal=xterm".into(),
        "--xterm-checksum=411".into(),
        "--xterm-reverse-wrap=411".into(),
        "--timeout=0.2".into(),
        format!("--logfile={}", log.display()).into(),
    ];
    pump(subject, hook, &argv, Size::new(25, 80), cfg.deadline)?;
    std::fs::read_to_string(&log)
        .map_err(|e| format!("esctest2 wrote no log at {}: {e}", log.display()))
}
