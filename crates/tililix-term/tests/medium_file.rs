//! Host rules for Kitty file mediums: the textual policy, then (in later
//! sections) the descriptor-based read.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tililix_engine::graphics::request::{test_lease, FileAnswer, FileMedium, MediumRead};
use tililix_term::medium_file::{
    read_medium, FilePolicy, FileSource, Kind, Meta, OpenFile, Progress, StdFiles, TempRoots,
};

fn policy() -> FilePolicy {
    FilePolicy::new(TempRoots::fixed(&["/tmp", "/var/tmp", "/dev/shm"]))
}

#[test]
fn host_textual_policy_runs_before_open() {
    for bad in [
        "",
        "rel/x",
        "/a/../b",
        "/proc/self/mem",
        "/sys/kernel/x",
        "/dev/null",
        "/dev/fd/3",
        "/dev/stdin",
        "/proc",
        "/dev",
        "//proc/self/environ",
        "/tmp/../proc/1/environ",
        "/dev/shm/x",
        "/./proc/self/environ",
        "/proc/",
    ] {
        assert!(
            policy().check(FileMedium::File, bad.as_bytes()).is_err(),
            "{bad}"
        );
    }
    assert!(policy()
        .check(FileMedium::File, b"/srv/data/pic.png")
        .is_ok());
}

#[test]
fn dev_shm_is_for_temp_files_only() {
    let p = policy();
    assert!(p
        .check(FileMedium::File, b"/dev/shm/tty-graphics-protocol-1")
        .is_err());
    assert!(p
        .check(FileMedium::TempFile, b"/dev/shm/tty-graphics-protocol-1")
        .is_ok());
    // Only /dev/shm is open to temp files: the rest of /dev stays shut.
    assert!(p
        .check(FileMedium::TempFile, b"/dev/tty-graphics-protocol-1")
        .is_err());
}

#[test]
fn a_temp_file_needs_root_and_marker() {
    let p = policy();
    assert!(p
        .check(FileMedium::TempFile, b"/tmp/tty-graphics-protocol-abc.png")
        .is_ok());
    assert!(p.check(FileMedium::TempFile, b"/tmp/abc.png").is_err());
    assert!(p
        .check(FileMedium::TempFile, b"/srv/data/tty-graphics-protocol-abc")
        .is_err());
    // The marker must be in the file name, not in a directory above it.
    assert!(p
        .check(FileMedium::TempFile, b"/tmp/tty-graphics-protocol-d/abc")
        .is_err());
    // A root is a directory, not a prefix of a sibling.
    assert!(p
        .check(FileMedium::TempFile, b"/tmpx/tty-graphics-protocol-abc")
        .is_err());
    assert!(p.check(FileMedium::TempFile, b"/tmp").is_err());
}

#[test]
fn hostile_temp_roots_are_ignored() {
    for bad in [
        "",
        "tmp",
        "/",
        "/proc/x",
        "/sys",
        "/dev",
        "/etc/../proc",
        "//",
        "/a\0b",
    ] {
        assert!(
            TempRoots::from_env_value(Some(bad)).extra().is_empty(),
            "{bad}"
        );
    }
    assert!(TempRoots::from_env_value(None).extra().is_empty());
    assert_eq!(
        TempRoots::from_env_value(Some("/run/user/1000")).extra(),
        ["/run/user/1000"]
    );
}

#[test]
fn an_extra_root_is_honoured_for_temp_files() {
    let p = FilePolicy::new(TempRoots::from_env_value(Some("/run/user/1000")));
    assert!(p
        .check(
            FileMedium::TempFile,
            b"/run/user/1000/tty-graphics-protocol-x"
        )
        .is_ok());
}

#[test]
fn nul_and_overlong_paths_are_refused() {
    let p = policy();
    assert!(p.check(FileMedium::File, b"/a\0b").is_err());
    assert!(p.check(FileMedium::File, &[b'/'; 4097]).is_err());
    let mut ok = vec![b'/'];
    ok.extend(std::iter::repeat_n(b'a', 4095));
    assert!(p.check(FileMedium::File, &ok).is_ok());
}

// ---------------------------------------------------------------------------
// read_medium over a scripted filesystem
// ---------------------------------------------------------------------------

const EUID: u32 = 1000;
const MARK: &str = "tty-graphics-protocol";

/// What the scripted filesystem shows and what the read did to it.
struct Script {
    open: Result<(), io::ErrorKind>,
    meta: Meta,
    canonical: PathBuf,
    data: Vec<u8>,
    /// Serve zeros up to `meta.len` instead of `data` (huge sparse files).
    sparse: bool,
    link: Meta,
    log: Vec<String>,
    reads: usize,
    asked_bytes: u64,
    /// After this many reads the file loses its tail (meta and data).
    shrink_after: Option<(usize, u64)>,
    /// Called with the read count at each `read_at` (cancel hooks).
    on_read: Option<Box<dyn FnMut(usize) + Send>>,
}

fn regular(len: u64) -> Meta {
    Meta {
        kind: Kind::Regular,
        uid: EUID,
        len,
        dev: 1,
        ino: 7,
    }
}

#[derive(Clone)]
struct Fake(Arc<Mutex<Script>>);

impl Fake {
    fn with(data: &[u8], canonical: &str) -> Self {
        Self(Arc::new(Mutex::new(Script {
            open: Ok(()),
            meta: regular(data.len() as u64),
            canonical: canonical.into(),
            data: data.to_vec(),
            sparse: false,
            link: regular(data.len() as u64),
            log: Vec::new(),
            reads: 0,
            asked_bytes: 0,
            shrink_after: None,
            on_read: None,
        })))
    }

    fn script<R>(&self, f: impl FnOnce(&mut Script) -> R) -> R {
        f(&mut self.0.lock().unwrap())
    }

    fn log(&self) -> Vec<String> {
        self.script(|s| s.log.clone())
    }

    fn count(&self, what: &str) -> usize {
        self.log().iter().filter(|l| l.as_str() == what).count()
    }
}

struct FakeFile(Fake);

impl OpenFile for FakeFile {
    fn meta(&self) -> io::Result<Meta> {
        self.0.script(|s| {
            s.log.push("meta".into());
            Ok(s.meta)
        })
    }

    fn canonical(&self) -> io::Result<PathBuf> {
        self.0.script(|s| {
            s.log.push("canonical".into());
            Ok(s.canonical.clone())
        })
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut s = self.0 .0.lock().unwrap();
        s.reads += 1;
        s.log.push("read_at".into());
        s.asked_bytes += buf.len() as u64;
        let reads = s.reads;
        if let Some(hook) = s.on_read.as_mut() {
            hook(reads);
        }
        if let Some((after, keep)) = s.shrink_after {
            if reads > after {
                s.meta.len = keep;
                s.data.truncate(keep as usize);
            }
        }
        let offset_usize = offset as usize;
        if s.sparse {
            let left = s.meta.len.saturating_sub(offset) as usize;
            let n = left.min(buf.len());
            buf[..n].fill(0);
            return Ok(n);
        }
        let Some(tail) = s.data.get(offset_usize..) else {
            return Ok(0);
        };
        let n = tail.len().min(buf.len());
        buf[..n].copy_from_slice(&tail[..n]);
        Ok(n)
    }
}

impl FileSource for Fake {
    type File = FakeFile;

    fn open(&self, _path: &Path) -> io::Result<FakeFile> {
        self.script(|s| {
            s.log.push("open".into());
            s.open.map_err(io::Error::from)
        })?;
        Ok(FakeFile(self.clone()))
    }

    fn link_meta(&self, _path: &Path) -> io::Result<Meta> {
        self.script(|s| {
            s.log.push("link_meta".into());
            Ok(s.link)
        })
    }

    fn unlink(&self, _path: &Path) -> io::Result<()> {
        self.script(|s| {
            s.log.push("unlink".into());
            Ok(())
        })
    }
}

fn job(medium: FileMedium, path: &str, offset: u32, size: u32, max: u32) -> MediumRead {
    MediumRead {
        medium,
        path: path.as_bytes().into(),
        offset,
        size,
        max_bytes: max,
        lease: test_lease(u64::from(max.min(1024))),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

fn run(f: &Fake, j: MediumRead) -> FileAnswer {
    read_medium(j, &policy(), EUID, f, &Progress::new())
}

fn is_failed(a: &FileAnswer) -> bool {
    matches!(a, FileAnswer::Failed)
}

fn bytes(a: FileAnswer) -> Vec<u8> {
    match a {
        FileAnswer::Bytes { buf, .. } => buf,
        FileAnswer::Failed => panic!("expected bytes, got Failed"),
    }
}

#[test]
fn a_regular_file_is_read_with_offset_and_size() {
    let f = Fake::with(b"0123456789", "/srv/data/a.png");
    let a = run(&f, job(FileMedium::File, "/srv/data/a.png", 2, 5, 100));
    assert_eq!(bytes(a), b"23456");
    let all = run(&f, job(FileMedium::File, "/srv/data/a.png", 3, 0, 100));
    assert_eq!(bytes(all), b"3456789");
}

#[test]
fn a_final_symlink_is_refused() {
    let f = Fake::with(b"x", "/srv/data/a.png");
    f.script(|s| s.open = Err(io::ErrorKind::Other));
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/link", 0, 0, 100)
    )));
    assert_eq!(f.count("read_at"), 0);
}

#[test]
fn a_fifo_by_any_medium_is_refused_without_blocking() {
    for medium in [FileMedium::File, FileMedium::TempFile] {
        let f = Fake::with(b"x", &format!("/tmp/{MARK}-1"));
        f.script(|s| s.meta.kind = Kind::Fifo);
        let path = format!("/tmp/{MARK}-1");
        assert!(is_failed(&run(&f, job(medium, &path, 0, 0, 100))));
        assert_eq!(f.count("read_at"), 0);
        assert_eq!(f.count("unlink"), 0);
    }
}

#[test]
fn every_non_regular_kind_is_refused() {
    for kind in [Kind::Fifo, Kind::Dir, Kind::Symlink, Kind::Other] {
        let f = Fake::with(b"x", "/srv/data/a");
        f.script(|s| s.meta.kind = kind);
        assert!(is_failed(&run(
            &f,
            job(FileMedium::File, "/srv/data/a", 0, 0, 100)
        )));
        assert_eq!(f.count("read_at"), 0, "{kind:?}");
    }
}

#[test]
fn a_file_owned_by_another_user_is_refused() {
    let f = Fake::with(b"x", "/srv/data/a");
    f.script(|s| s.meta.uid = EUID + 1);
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 0, 0, 100)
    )));
    assert_eq!(f.count("read_at"), 0);
}

#[test]
fn offset_plus_size_overflow_is_failed() {
    let f = Fake::with(b"0123", "/srv/data/a");
    assert!(is_failed(&run(
        &f,
        job(
            FileMedium::File,
            "/srv/data/a",
            u32::MAX,
            u32::MAX,
            u32::MAX
        )
    )));
    // A length near u64::MAX must not wrap the end offset.
    let big = Fake::with(b"", "/srv/data/a");
    big.script(|s| {
        s.meta.len = u64::MAX;
        s.sparse = true;
    });
    assert!(is_failed(&run(
        &big,
        job(FileMedium::File, "/srv/data/a", u32::MAX, 0, 1000)
    )));
    // Past the end, and exactly at the end, are failures.
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 5, 0, 100)
    )));
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 4, 0, 100)
    )));
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 2, 3, 100)
    )));
}

#[test]
fn sparse_huge_file_small_size_reads_only_size() {
    let f = Fake::with(b"", "/srv/data/a");
    f.script(|s| {
        s.meta.len = 1 << 40;
        s.sparse = true;
    });
    let a = run(&f, job(FileMedium::File, "/srv/data/a", 0, 16, 1 << 20));
    assert_eq!(bytes(a).len(), 16);
    assert_eq!(f.script(|s| s.asked_bytes), 16);
    // Without a size, the file is simply too big: nothing is read at all.
    let g = Fake::with(b"", "/srv/data/a");
    g.script(|s| {
        s.meta.len = 1 << 40;
        s.sparse = true;
    });
    assert!(is_failed(&run(
        &g,
        job(FileMedium::File, "/srv/data/a", 0, 0, 1 << 20)
    )));
    assert_eq!(g.count("read_at"), 0);
}

#[test]
fn the_size_cap_is_inclusive() {
    let f = Fake::with(&[7u8; 100], "/srv/data/a");
    assert_eq!(
        bytes(run(&f, job(FileMedium::File, "/srv/data/a", 0, 0, 100))).len(),
        100
    );
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 0, 0, 99)
    )));
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 0, 100, 99)
    )));
}

#[test]
fn truncation_during_read_is_failed() {
    let len = 200 * 1024;
    let f = Fake::with(&vec![1u8; len], "/srv/data/a");
    f.script(|s| s.shrink_after = Some((1, 70 * 1024)));
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 0, 0, 1 << 20)
    )));
}

#[test]
fn symlink_swapped_between_check_and_open_is_refused() {
    // The text check passes; the descriptor turns out to be /proc/self/environ.
    let f = Fake::with(b"SECRET=1", "/proc/1234/environ");
    assert!(is_failed(&run(
        &f,
        job(FileMedium::File, "/srv/data/a", 0, 0, 100)
    )));
    assert_eq!(f.count("read_at"), 0);
    // A deleted file's resolved path is refused too.
    let g = Fake::with(b"x", "/srv/data/a (deleted)");
    assert!(is_failed(&run(
        &g,
        job(FileMedium::File, "/srv/data/a", 0, 0, 100)
    )));
    assert_eq!(g.count("read_at"), 0);
}

#[test]
fn a_swap_to_a_temp_path_outside_the_roots_is_refused() {
    let path = format!("/tmp/{MARK}-1");
    let f = Fake::with(b"x", "/srv/data/other");
    assert!(is_failed(&run(
        &f,
        job(FileMedium::TempFile, &path, 0, 0, 10)
    )));
    assert_eq!(f.count("unlink"), 0);
}

#[test]
fn temp_file_deleted_only_after_validation() {
    let path = format!("/tmp/{MARK}-1");
    let f = Fake::with(b"abc", &path);
    let a = run(&f, job(FileMedium::TempFile, &path, 0, 0, 10));
    assert_eq!(bytes(a), b"abc");
    let log = f.log();
    let pos = |name: &str| log.iter().position(|l| l == name).unwrap();
    assert!(pos("open") < pos("meta"));
    assert!(pos("canonical") < pos("read_at"));
    assert!(log.iter().rposition(|l| l == "read_at").unwrap() < pos("link_meta"));
    assert!(pos("link_meta") < pos("unlink"));
    assert_eq!(f.count("unlink"), 1);
    // A file that fails validation (wrong owner) is kept.
    let g = Fake::with(b"abc", &path);
    g.script(|s| s.meta.uid = EUID + 1);
    assert!(is_failed(&run(
        &g,
        job(FileMedium::TempFile, &path, 0, 0, 10)
    )));
    assert_eq!(g.count("unlink"), 0);
    // So is one whose read failed (truncated).
    let h = Fake::with(b"ab", &path);
    h.script(|s| s.meta.len = 10);
    assert!(is_failed(&run(
        &h,
        job(FileMedium::TempFile, &path, 0, 0, 10)
    )));
    assert_eq!(h.count("unlink"), 0);
}

#[test]
fn a_regular_file_medium_is_never_unlinked() {
    let f = Fake::with(b"abc", "/srv/data/a");
    let _ = run(&f, job(FileMedium::File, "/srv/data/a", 0, 0, 10));
    assert_eq!(f.count("unlink"), 0);
    assert_eq!(f.count("link_meta"), 0);
}

#[test]
fn a_temp_file_is_not_deleted_when_the_path_was_swapped() {
    let path = format!("/tmp/{MARK}-1");
    let f = Fake::with(b"abc", &path);
    f.script(|s| s.link.ino = 99);
    assert_eq!(
        bytes(run(&f, job(FileMedium::TempFile, &path, 0, 0, 10))),
        b"abc"
    );
    assert_eq!(f.count("unlink"), 0);
    let g = Fake::with(b"abc", &path);
    g.script(|s| s.link.kind = Kind::Symlink);
    let _ = run(&g, job(FileMedium::TempFile, &path, 0, 0, 10));
    assert_eq!(g.count("unlink"), 0);
}

#[test]
fn all_file_failures_reply_identically() {
    // Every refusal is the same enum value; there is nothing else to compare.
    let cases: Vec<(Fake, MediumRead)> = vec![
        (
            Fake::with(b"x", "/a"),
            job(FileMedium::File, "rel", 0, 0, 9),
        ),
        (
            Fake::with(b"x", "/proc/x"),
            job(FileMedium::File, "/srv/a", 0, 0, 9),
        ),
        (
            Fake::with(b"x", "/srv/a"),
            job(FileMedium::File, "/srv/a", 9, 0, 9),
        ),
    ];
    for (f, j) in cases {
        assert!(matches!(run(&f, j), FileAnswer::Failed));
    }
}

#[test]
fn cancel_during_a_file_read_discards_the_late_result() {
    let f = Fake::with(&vec![1u8; 300 * 1024], "/srv/data/a");
    let j = job(FileMedium::File, "/srv/data/a", 0, 0, 1 << 20);
    let flag = Arc::clone(&j.cancel);
    f.script(|s| {
        s.on_read = Some(Box::new(move |n| {
            if n == 2 {
                flag.store(true, Ordering::Relaxed);
            }
        }))
    });
    let progress = Progress::new();
    let a = read_medium(j, &policy(), EUID, &f, &progress);
    assert!(is_failed(&a));
    assert_eq!(f.count("read_at"), 2, "no read after the flag is seen");
    assert_eq!(progress.get(), 2 * 64 * 1024);
}

#[test]
fn a_lease_returns_with_the_bytes() {
    let f = Fake::with(b"abc", "/srv/data/a");
    match run(&f, job(FileMedium::File, "/srv/data/a", 0, 0, 100)) {
        FileAnswer::Bytes { lease, .. } => assert_eq!(lease.bytes(), 100),
        FileAnswer::Failed => panic!("failed"),
    }
}

// ---------------------------------------------------------------------------
// read_medium over the real filesystem
// ---------------------------------------------------------------------------

/// A fresh directory under the target tmp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("medium-{name}"));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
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

fn real_uid() -> u32 {
    tililix_term::medium_file::effective_uid()
}

fn real(path: &Path, offset: u32, size: u32, max: u32) -> FileAnswer {
    let j = job(FileMedium::File, path.to_str().unwrap(), offset, size, max);
    read_medium(j, &policy(), real_uid(), &StdFiles, &Progress::new())
}

/// Fails the test (from a watchdog thread) when the closure hangs.
fn within_two_seconds<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(std::time::Duration::from_secs(2))
        .expect("the read hung")
}

#[test]
fn a_real_regular_file_is_read() {
    let d = Dir::new("regular");
    std::fs::write(d.path("a.bin"), b"hello world").unwrap();
    assert_eq!(bytes(real(&d.path("a.bin"), 6, 5, 100)), b"world");
}

#[test]
fn device_and_proc_paths_refused() {
    for path in [
        "/proc/self/environ",
        "/dev/zero",
        "/dev/null",
        "/sys/kernel/mm",
    ] {
        let progress = Progress::new();
        let j = job(FileMedium::File, path, 0, 16, 100);
        let a = read_medium(j, &policy(), real_uid(), &StdFiles, &progress);
        assert!(is_failed(&a), "{path}");
        assert_eq!(progress.get(), 0, "{path}");
    }
}

#[test]
fn dev_fd_and_stdin_are_refused() {
    for path in ["/dev/fd/0", "/dev/fd/3", "/dev/stdin", "/proc/self/fd/0"] {
        let j = job(FileMedium::File, path, 0, 0, 100);
        let a = read_medium(j, &policy(), real_uid(), &StdFiles, &Progress::new());
        assert!(is_failed(&a), "{path}");
    }
}

#[test]
fn a_real_final_symlink_is_refused() {
    let d = Dir::new("final-link");
    std::fs::write(d.path("target"), b"secret").unwrap();
    std::os::unix::fs::symlink(d.path("target"), d.path("link")).unwrap();
    assert!(is_failed(&real(&d.path("link"), 0, 0, 100)));
}

#[test]
fn a_real_fifo_is_refused_without_blocking() {
    let d = Dir::new("fifo");
    let fifo = d.path("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success());
    let a = within_two_seconds(move || real(&fifo, 0, 0, 100));
    assert!(is_failed(&a));
}

#[test]
fn intermediate_symlink_to_proc_is_refused() {
    let d = Dir::new("proc-link");
    std::os::unix::fs::symlink("/proc/self", d.path("link")).unwrap();
    let path = d.path("link").join("environ");
    // The text check passes (the name is under the target dir); the resolved
    // path is /proc/<pid>/environ and is refused after the open.
    let progress = Progress::new();
    let j = job(FileMedium::File, path.to_str().unwrap(), 0, 0, 1 << 20);
    let a = read_medium(j, &policy(), real_uid(), &StdFiles, &progress);
    assert!(is_failed(&a));
    assert_eq!(progress.get(), 0);
}

#[test]
fn racing_swap_soak_never_reads_outside() {
    let d = Dir::new("soak");
    std::fs::write(d.path("good"), b"GOOD").unwrap();
    let link = d.path("flip");
    let stop = Arc::new(AtomicBool::new(false));
    let flipper = {
        let (stop, link, good) = (Arc::clone(&stop), link.clone(), d.path("good"));
        std::thread::spawn(move || {
            let tmp = link.with_extension("tmp");
            while !stop.load(Ordering::Relaxed) {
                for target in [good.as_path(), Path::new("/proc/self/environ")] {
                    let _ = std::fs::remove_file(&tmp);
                    if std::os::unix::fs::symlink(target, &tmp).is_ok() {
                        let _ = std::fs::rename(&tmp, &link);
                    }
                }
            }
        })
    };
    let started = std::time::Instant::now();
    let (mut ok, mut seen) = (0u32, 0u32);
    while started.elapsed() < std::time::Duration::from_millis(300) && seen < 2000 {
        seen += 1;
        // A symlink as the last component is never followed, so every answer
        // here is Failed; Bytes would mean a link was followed.
        match real(&link, 0, 0, 1 << 20) {
            FileAnswer::Failed => {}
            FileAnswer::Bytes { buf, .. } => {
                assert_eq!(buf, b"GOOD", "read something outside the allowed file");
                ok += 1;
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    flipper.join().unwrap();
    assert!(seen > 0);
    assert_eq!(ok, 0, "the final symlink was followed");
}

#[test]
fn a_real_temp_file_is_removed_only_after_the_read() {
    let d = Dir::new("temp");
    let name = format!("{MARK}-x");
    let path = d.path(&name);
    std::fs::write(&path, b"png").unwrap();
    let root = d.0.to_str().unwrap().to_owned();
    let pol = FilePolicy::new(TempRoots::from_env_value(Some(&root)));
    let j = job(FileMedium::TempFile, path.to_str().unwrap(), 0, 0, 100);
    let a = read_medium(j, &pol, real_uid(), &StdFiles, &Progress::new());
    assert_eq!(bytes(a), b"png");
    assert!(!path.exists());
    // Too big: refused, and the file stays.
    std::fs::write(&path, b"png-too-big").unwrap();
    let j = job(FileMedium::TempFile, path.to_str().unwrap(), 0, 0, 3);
    let a = read_medium(j, &pol, real_uid(), &StdFiles, &Progress::new());
    assert!(is_failed(&a));
    assert!(path.exists());
}
