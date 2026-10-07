//! Bench instrumentation, compiled only with the `bench` feature. A bench
//! build's primary instance buffers timestamped events (format:
//! [`tililix_core::bench`]) and writes them to
//! `$XDG_RUNTIME_DIR/tililix-bench-<pid>.log` when the application stops.
//! CLI clients never initialise the recorder, so a client run from a bench
//! build writes nothing.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use tililix_core::bench;

static RECORDER: OnceLock<Recorder> = OnceLock::new();

/// Big enough that a run's few thousand short lines never reach the disk
/// before the final flush.
const BUFFER: usize = 1 << 20;

/// Where the instance with process id `pid` writes its log: the user's
/// private runtime directory, else the temp directory (also where the bench
/// runner looks).
fn log_path(runtime_dir: Option<OsString>, pid: u32) -> PathBuf {
    runtime_dir
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("tililix-bench-{pid}.log"))
}

/// The open log, shared by the GTK thread and the PTY writer task.
struct Recorder {
    out: Mutex<BufWriter<File>>,
    failed: AtomicBool,
}

impl Recorder {
    /// Creates `path` (mode 0600) and writes the header. `create_new` refuses
    /// an existing file or symlink, so nothing planted in a shared temp
    /// directory can redirect or truncate another file.
    fn open(path: &Path) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        let mut out = BufWriter::with_capacity(BUFFER, file);
        bench::write_header(&mut out, std::process::id())?;
        Ok(Self {
            out: Mutex::new(out),
            failed: AtomicBool::new(false),
        })
    }

    /// Appends one event stamped `t_us`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the widget hooks that record events land next")
    )]
    fn write(&self, t_us: i64, event: &bench::Event) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = bench::write_event(&mut *out, t_us, event) {
            self.fail(&e);
        }
    }

    fn flush(&self) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = out.flush() {
            self.fail(&e);
        }
    }

    /// Logs the first write error only: one is enough to void the run.
    fn fail(&self, e: &io::Error) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            log::warn!("bench: write failed, the bench log is incomplete: {e}");
        }
    }
}

/// Opens this process's bench log. Call once, in the primary instance,
/// before the first pane exists.
pub(crate) fn init() {
    let path = log_path(std::env::var_os("XDG_RUNTIME_DIR"), std::process::id());
    match Recorder::open(&path) {
        Ok(recorder) => {
            let _ = RECORDER.set(recorder);
            log::info!("bench events go to {}", path.display());
        }
        Err(e) => log::warn!("bench: cannot create {}: {e}", path.display()),
    }
}

/// Writes buffered events to the file; called once the application has stopped.
pub(crate) fn flush() {
    if let Some(recorder) = RECORDER.get() {
        recorder.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use tililix_core::bench::Event;

    fn temp_log(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tililix-bench-test-{}-{name}.log",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn the_log_lives_in_the_runtime_dir_else_the_temp_dir() {
        assert_eq!(
            log_path(Some(OsString::from("/run/user/1000")), 42),
            PathBuf::from("/run/user/1000/tililix-bench-42.log")
        );
        let fallback = std::env::temp_dir().join("tililix-bench-42.log");
        assert_eq!(log_path(None, 42), fallback);
        assert_eq!(log_path(Some(OsString::new()), 42), fallback);
    }

    #[test]
    fn writes_the_header_then_events_on_flush() {
        let path = temp_log("events");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.write(42, &Event::Marker { pane: 1 });
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        assert_eq!(
            text,
            format!(
                "bench v=1 pid={} clock=monotonic-us\nmarker t=42 pane=1\n",
                std::process::id()
            )
        );
    }

    #[test]
    fn the_log_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_log("mode");
        let _recorder = Recorder::open(&path).expect("open the log");
        let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
        std::fs::remove_file(&path).expect("remove the log");
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn an_existing_file_or_symlink_is_never_reused() {
        let path = temp_log("planted");
        std::fs::write(&path, b"planted").expect("plant a file");
        let refused = Recorder::open(&path).err().map(|e| e.kind());
        let kept = std::fs::read(&path).expect("read the planted file");
        std::fs::remove_file(&path).expect("remove the planted file");
        assert_eq!(refused, Some(std::io::ErrorKind::AlreadyExists));
        assert_eq!(kept, b"planted");
    }

    #[test]
    fn nothing_is_recorded_until_init() {
        assert!(RECORDER.get().is_none());
    }
}
