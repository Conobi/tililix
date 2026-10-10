//! Reads custom shader files off the main thread. Shader files are untrusted:
//! each path is opened with `O_PATH` (no read, no device open, never blocks on
//! a FIFO), checked with `fstat`, and only a regular file is reopened for
//! reading through `/proc/self/fd`, so the bytes read are those of the inode
//! checked. A read stops at `MAX_SOURCE_BYTES + 1`; then the text is validated.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};

use tililix_core::ChainKey;
use tililix_render::shader::source::{validate, ShaderSource, SourceError, MAX_SOURCE_BYTES};

/// What `fstat` says an opened path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileKind {
    Regular,
    Fifo,
    Device,
    Directory,
    Socket,
    Other,
}

/// Why one shader file did not load. Messages never name the path (the caller has it).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LoadError {
    #[error("file not found")]
    NotFound,
    /// "FIFO" | "device" | "directory" | "socket" | "special file".
    #[error("not a regular file ({0})")]
    NotRegular(&'static str),
    #[error("permission denied")]
    Permission,
    #[error("too many symbolic links")]
    SymlinkLoop,
    #[error("larger than 4 MiB")]
    TooLarge,
    #[error("{0}")]
    Io(String),
    #[error(transparent)]
    Invalid(#[from] SourceError),
}

/// One requested file's fate.
#[derive(Debug, Clone)]
pub(crate) enum FileOutcome {
    /// `path` is the canonical path read back from the opened fd, or the path opened when
    /// that cannot be read or the file was deleted meanwhile.
    Loaded {
        path: PathBuf,
        source: Arc<ShaderSource>,
    },
    /// An optional (`?`) file that does not exist.
    SkippedOptional {
        path: PathBuf,
    },
    Failed {
        path: PathBuf,
        error: LoadError,
    },
}

/// The open/fstat/reopen steps, replaced by a recording fake in tests.
pub(crate) trait FileOps: Send + Sync {
    /// `O_PATH | O_CLOEXEC`, symlinks followed; never reads, never blocks on a FIFO.
    fn open_path(&self, path: &Path) -> io::Result<OwnedFd>;
    /// `fstat` of the opened fd: what the path named when it was opened.
    fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind>;
    /// `/proc/self/fd/N`, `O_RDONLY | O_CLOEXEC`; only ever called for `Regular`.
    fn reopen_read(&self, fd: &OwnedFd) -> io::Result<File>;
}

/// The real syscalls behind [`FileOps`]; safe Rust, `libc` constants only.
pub(crate) struct SystemFileOps;

impl FileOps for SystemFileOps {
    /// `read(true)` only satisfies `OpenOptions`; `O_PATH` grants no read.
    fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_CLOEXEC)
            .open(path)
            .map(OwnedFd::from)
    }

    /// Character and block devices are both `Device`.
    fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
        let kind = File::from(fd.try_clone()?).metadata()?.file_type();
        Ok(if kind.is_file() {
            FileKind::Regular
        } else if kind.is_fifo() {
            FileKind::Fifo
        } else if kind.is_char_device() || kind.is_block_device() {
            FileKind::Device
        } else if kind.is_dir() {
            FileKind::Directory
        } else if kind.is_socket() {
            FileKind::Socket
        } else {
            FileKind::Other
        })
    }

    /// Opens the inode `fd` holds, wherever its path now points.
    fn reopen_read(&self, fd: &OwnedFd) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC)
            .open(fd_link(fd))
    }
}

/// The `/proc` magic link naming `fd`'s open file.
fn fd_link(fd: &OwnedFd) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

/// An open or reopen error as the user reads it.
fn open_error(error: io::Error) -> LoadError {
    match error.kind() {
        io::ErrorKind::NotFound => LoadError::NotFound,
        io::ErrorKind::PermissionDenied => LoadError::Permission,
        _ if error.raw_os_error() == Some(libc::ELOOP) => LoadError::SymlinkLoop,
        _ => LoadError::Io(error.to_string()),
    }
}

/// A reopen error as the user reads it. The inode is held by the `O_PATH` fd, so a missing
/// `/proc/self/fd` link means `/proc` is unusable, not that the file is gone: never
/// `NotFound`, which would skip an optional file silently.
fn reopen_error(error: io::Error) -> LoadError {
    match open_error(error) {
        LoadError::NotFound => LoadError::Io("cannot reopen through /proc/self/fd".to_owned()),
        other => other,
    }
}

/// The path `fd` was opened at, read back from `/proc`; `None` when unreadable or when the
/// file has since been deleted (the kernel then appends " (deleted)", which names nothing).
fn canonical_path(fd: &OwnedFd) -> Option<PathBuf> {
    std::fs::read_link(fd_link(fd))
        .ok()
        .filter(|link| !link.as_os_str().as_bytes().ends_with(b" (deleted)"))
}

/// Opens `path` with `O_PATH`, refuses anything but a regular file before any read, and
/// reopens the very inode for reading. The checked fd is returned too, for its path.
fn open_regular(ops: &dyn FileOps, path: &Path) -> Result<(OwnedFd, File), LoadError> {
    let fd = open_checked(ops, path)?;
    let file = ops.reopen_read(&fd).map_err(reopen_error)?;
    Ok((fd, file))
}

/// `O_PATH` open of `path`, refused (unread) unless `fstat` says it is a regular file.
fn open_checked(ops: &dyn FileOps, path: &Path) -> Result<OwnedFd, LoadError> {
    let fd = ops.open_path(path).map_err(open_error)?;
    let refused = match ops.kind(&fd).map_err(|e| LoadError::Io(e.to_string()))? {
        FileKind::Regular => None,
        FileKind::Fifo => Some("FIFO"),
        FileKind::Device => Some("device"),
        FileKind::Directory => Some("directory"),
        FileKind::Socket => Some("socket"),
        FileKind::Other => Some("special file"),
    };
    match refused {
        Some(what) => Err(LoadError::NotRegular(what)),
        None => Ok(fd),
    }
}

/// Which file an opened fd holds, and which version of it: a file replaced in place or a
/// re-pointed symlink changes the device or inode, an edit the change time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    dev: u64,
    ino: u64,
    ctime: (i64, i64),
    mtime: (i64, i64),
    size: u64,
}

/// The regular file at `path`, opened `O_PATH` (never read), and its stamp from `fstat` on
/// that very fd.
pub(crate) fn open_stamped(
    ops: &dyn FileOps,
    path: &Path,
) -> Result<(OwnedFd, FileStamp), LoadError> {
    use std::os::unix::fs::MetadataExt;
    let fd = open_checked(ops, path)?;
    let meta = fd
        .try_clone()
        .map(File::from)
        .and_then(|file| file.metadata())
        .map_err(|e| LoadError::Io(e.to_string()))?;
    let stamp = FileStamp {
        dev: meta.dev(),
        ino: meta.ino(),
        ctime: (meta.ctime(), meta.ctime_nsec()),
        mtime: (meta.mtime(), meta.mtime_nsec()),
        size: meta.size(),
    };
    Ok((fd, stamp))
}

/// The first `max` bytes at most of the regular file `fd` holds, checked by
/// [`open_stamped`]: only that inode is reopened for reading.
pub(crate) fn read_prefix_of(
    ops: &dyn FileOps,
    fd: &OwnedFd,
    max: usize,
) -> Result<Vec<u8>, LoadError> {
    let file = ops.reopen_read(fd).map_err(reopen_error)?;
    let mut bytes = Vec::with_capacity(max.min(64 * 1024));
    file.take(max as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| LoadError::Io(e.to_string()))?;
    Ok(bytes)
}

/// Shares one `ShaderSource` per (canonical path, content) across requests,
/// for as long as something holds it.
#[derive(Default)]
struct Interner(HashMap<(PathBuf, [u8; 32]), Weak<ShaderSource>>);

impl Interner {
    /// The live shared copy of an identical source, else `source` newly shared; forgets
    /// entries nothing holds any more.
    fn intern(&mut self, path: PathBuf, source: ShaderSource) -> Arc<ShaderSource> {
        self.0.retain(|_, held| held.strong_count() > 0);
        let key = (path, source.sha256());
        if let Some(shared) = self.0.get(&key).and_then(Weak::upgrade) {
            return shared;
        }
        let shared = Arc::new(source);
        self.0.insert(key, Arc::downgrade(&shared));
        shared
    }
}

/// Opens, checks, reads and validates one file, interning its source.
fn load_one(
    ops: &dyn FileOps,
    path: &Path,
    interner: &mut Interner,
) -> Result<(PathBuf, Arc<ShaderSource>), LoadError> {
    let (canonical, bytes) = read_regular(ops, path)?;
    let source = validate(bytes)?;
    Ok((canonical.clone(), interner.intern(canonical, source)))
}

/// The bytes of the regular file at `path` and its canonical path (the opened one when that
/// cannot be read back). A device, FIFO, directory or socket is refused before any read; the
/// read stops at `MAX_SOURCE_BYTES + 1`. Shared by the loader and the library import.
pub(crate) fn read_regular(
    ops: &dyn FileOps,
    path: &Path,
) -> Result<(PathBuf, Vec<u8>), LoadError> {
    let (fd, file) = open_regular(ops, path)?;
    let limit = MAX_SOURCE_BYTES as u64 + 1;
    let hint = file.metadata().map_or(0, |m| m.len()).min(limit);
    let mut bytes = Vec::with_capacity(usize::try_from(hint).unwrap_or(0));
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| LoadError::Io(e.to_string()))?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(LoadError::TooLarge);
    }
    let canonical = canonical_path(&fd).unwrap_or_else(|| path.to_path_buf());
    Ok((canonical, bytes))
}

/// Loads `files` in order: a path listed twice is read once, a missing
/// optional file is skipped, and the first other failure ends the list.
fn load_files(
    ops: &dyn FileOps,
    files: &[(PathBuf, bool)],
    interner: &mut Interner,
) -> Vec<FileOutcome> {
    let mut read: HashMap<&Path, Result<(PathBuf, Arc<ShaderSource>), LoadError>> = HashMap::new();
    let mut outcomes = Vec::with_capacity(files.len());
    for (path, optional) in files {
        let result = read
            .entry(path.as_path())
            .or_insert_with(|| load_one(ops, path, interner))
            .clone();
        let outcome = match result {
            Ok((canonical, source)) => FileOutcome::Loaded {
                path: canonical,
                source,
            },
            Err(LoadError::NotFound) if *optional => {
                FileOutcome::SkippedOptional { path: path.clone() }
            }
            Err(error) => FileOutcome::Failed {
                path: path.clone(),
                error,
            },
        };
        let failed = matches!(outcome, FileOutcome::Failed { .. });
        outcomes.push(outcome);
        if failed {
            break;
        }
    }
    outcomes
}

/// A request's answer, delivered on the loader's main context.
#[derive(Debug, Clone)]
pub(crate) enum LoadResult {
    /// In request order; stops after the first failure (the chain fails anyway).
    Done(Vec<FileOutcome>),
    /// A newer generation of the same profile replaced this request: no notice, no state.
    Superseded,
    /// The queue was full of current-generation requests ("loader busy").
    Busy,
}

/// Requests the loader queues at most; a request carries paths, not contents.
pub(crate) const LOADER_QUEUE: usize = 64;

/// A callback waiting for a request's answer.
type Done = Box<dyn FnOnce(LoadResult)>;

thread_local! {
    /// Callbacks by (loader, request); only the thread that requests touches them.
    static WAITING: RefCell<HashMap<(u64, u64), Vec<Done>>> = RefCell::default();
}

/// Loader ids, so two loaders on one thread never share callbacks.
static NEXT_LOADER: AtomicU64 = AtomicU64::new(1);

/// One queued request.
struct Job {
    id: u64,
    key: ChainKey,
    files: Vec<(PathBuf, bool)>,
}

/// What both threads see, under one mutex.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// The request being read, and whether a newer generation made it moot.
    in_flight: Option<(u64, ChainKey, bool)>,
    /// The newest generation asked for per profile; older ones are answered `Superseded`.
    latest: HashMap<String, u64>,
    stopped: bool,
}

/// What `request` does with a new request.
#[derive(Debug, PartialEq, Eq)]
enum Admit {
    /// Same key queued or in flight: wait for that request.
    Attach(u64),
    Queued,
    /// Older than a generation already asked for.
    Stale,
    Busy,
}

impl Queue {
    /// Admits `key` as request `id`; the ids of requests it replaced go to `superseded`.
    fn admit(
        &mut self,
        id: u64,
        key: ChainKey,
        files: Vec<(PathBuf, bool)>,
        capacity: usize,
        superseded: &mut Vec<u64>,
    ) -> Admit {
        if self.stopped {
            return Admit::Busy;
        }
        if let Some(job) = self.jobs.iter().find(|job| job.key == key) {
            return Admit::Attach(job.id);
        }
        if let Some((running, running_key, false)) = &self.in_flight {
            if *running_key == key {
                return Admit::Attach(*running);
            }
        }
        let latest = self
            .latest
            .entry(key.profile.clone())
            .or_insert(key.generation);
        if key.generation < *latest {
            return Admit::Stale;
        }
        *latest = key.generation;
        self.jobs.retain(|job| {
            let older = job.key.profile == key.profile;
            if older {
                superseded.push(job.id);
            }
            !older
        });
        if let Some((running, running_key, moot)) = &mut self.in_flight {
            if running_key.profile == key.profile && !*moot {
                *moot = true;
                superseded.push(*running);
            }
        }
        if self.jobs.len() >= capacity {
            return Admit::Busy;
        }
        self.jobs.push_back(Job { id, key, files });
        Admit::Queued
    }
}

impl Queue {
    /// `profile` is gone: its queued and in-flight requests go to `superseded` and its newest
    /// generation is forgotten, so the map holds only live profiles.
    fn forget(&mut self, profile: &str, superseded: &mut Vec<u64>) {
        self.jobs.retain(|job| {
            let gone = job.key.profile == profile;
            if gone {
                superseded.push(job.id);
            }
            !gone
        });
        if let Some((running, running_key, moot)) = &mut self.in_flight {
            if running_key.profile == profile && !*moot {
                *moot = true;
                superseded.push(*running);
            }
        }
        self.latest.remove(profile);
    }
}

/// The queue and the loader thread's wake-up.
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    /// The queue, even after a panic elsewhere: its state stays consistent between steps.
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One loader thread, a bounded queue of path lists, coalesced per `ChainKey`; results and
/// callbacks on the main context. Never used inside a frame.
pub(crate) struct ShaderLoader {
    id: u64,
    shared: Arc<Shared>,
    /// Where answers run: the creating thread's default main context.
    ctx: glib::MainContext,
    capacity: usize,
    last_request: Cell<u64>,
}

impl ShaderLoader {
    /// The real file system and a queue of [`LOADER_QUEUE`].
    pub(crate) fn new() -> Self {
        Self::with_ops(Arc::new(SystemFileOps), LOADER_QUEUE)
    }

    /// `ops` and a queue of `queue` requests. Answers run on the calling thread's default
    /// main context, and `request` must be called on this same thread.
    pub(crate) fn with_ops(ops: Arc<dyn FileOps>, queue: usize) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            wake: Condvar::new(),
        });
        let ctx = glib::MainContext::ref_thread_default();
        let id = NEXT_LOADER.fetch_add(1, Ordering::Relaxed);
        let spawned = {
            let (shared, ctx) = (Arc::clone(&shared), ctx.clone());
            std::thread::Builder::new()
                .name("shader-loader".into())
                .spawn(move || run(&shared, ops.as_ref(), &ctx, id))
        };
        if let Err(error) = spawned {
            log::error!("no shader loader thread, every load is refused: {error}");
            shared.lock().stopped = true;
        }
        Self {
            id,
            shared,
            ctx,
            capacity: queue,
            last_request: Cell::new(0),
        }
    }

    /// `files` = resolved paths with their optional flag. Same key queued or in flight →
    /// `done` attached; a newer generation of the same profile supersedes the older request
    /// (all its callbacks get `Superseded`); queue full → `done(Busy)`. `done` always runs
    /// from a later main-context idle, never inside this call.
    ///
    /// `Superseded` covers only requests still queued or in flight. A read that finished just
    /// before a newer generation arrived is already on its way and still answers `Done`, so
    /// callers must drop results for keys they have evicted.
    pub(crate) fn request(
        &self,
        key: ChainKey,
        files: Vec<(PathBuf, bool)>,
        done: impl FnOnce(LoadResult) + 'static,
    ) {
        let id = self.last_request.get() + 1;
        self.last_request.set(id);
        let mut superseded = Vec::new();
        let admit = self
            .shared
            .lock()
            .admit(id, key, files, self.capacity, &mut superseded);
        for old in superseded {
            post(&self.ctx, self.id, old, LoadResult::Superseded);
        }
        let waits_on = match admit {
            Admit::Attach(on) => on,
            Admit::Queued | Admit::Stale | Admit::Busy => id,
        };
        WAITING.with(|waiting| {
            waiting
                .borrow_mut()
                .entry((self.id, waits_on))
                .or_default()
                .push(Box::new(done));
        });
        match admit {
            Admit::Queued => self.shared.wake.notify_one(),
            Admit::Stale => post(&self.ctx, self.id, id, LoadResult::Superseded),
            Admit::Busy => post(&self.ctx, self.id, id, LoadResult::Busy),
            Admit::Attach(_) => {}
        }
    }
}

impl ShaderLoader {
    /// The profile was deleted: every request of it still queued or in flight is answered
    /// `Superseded` (from a later idle) and never read further, and its newest generation is
    /// forgotten. A read that finished just before is already on its way and answers `Done`.
    pub(crate) fn forget_profile(&self, profile: &str) {
        let mut superseded = Vec::new();
        self.shared.lock().forget(profile, &mut superseded);
        for old in superseded {
            post(&self.ctx, self.id, old, LoadResult::Superseded);
        }
    }
}

impl Drop for ShaderLoader {
    /// Stops the thread without joining it: it finishes the whole request in flight (every
    /// file of it), discards the result and exits. Waiting callbacks are dropped uncalled.
    fn drop(&mut self) {
        {
            let mut queue = self.shared.lock();
            queue.stopped = true;
            queue.jobs.clear();
        }
        self.shared.wake.notify_all();
        let id = self.id;
        let dropped: Vec<Vec<Done>> = WAITING
            .try_with(|waiting| {
                let mut waiting = waiting.borrow_mut();
                let mine: Vec<(u64, u64)> = waiting
                    .keys()
                    .filter(|(loader, _)| *loader == id)
                    .copied()
                    .collect();
                mine.into_iter()
                    .filter_map(|key| waiting.remove(&key))
                    .collect()
            })
            .unwrap_or_default();
        drop(dropped);
    }
}

/// The loader thread: reads one request at a time until the loader is dropped.
fn run(shared: &Shared, ops: &dyn FileOps, ctx: &glib::MainContext, loader: u64) {
    let mut interner = Interner::default();
    loop {
        let job = {
            let mut queue = shared.lock();
            loop {
                if queue.stopped {
                    return;
                }
                if let Some(job) = queue.jobs.pop_front() {
                    queue.in_flight = Some((job.id, job.key.clone(), false));
                    break job;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let outcomes = load_files(ops, &job.files, &mut interner);
        let moot = {
            let mut queue = shared.lock();
            let moot = queue.in_flight.take().is_some_and(|(_, _, moot)| moot);
            moot || queue.stopped
        };
        if !moot {
            post(ctx, loader, job.id, LoadResult::Done(outcomes));
        }
    }
}

/// Answers request `id` from `ctx`'s loop at default priority, never inline.
fn post(ctx: &glib::MainContext, loader: u64, id: u64, result: LoadResult) {
    let mut pending = Some(result);
    let source = glib::idle_source_new(None, glib::Priority::DEFAULT, move || {
        if let Some(result) = pending.take() {
            deliver(loader, id, result);
        }
        glib::ControlFlow::Break
    });
    source.attach(Some(ctx));
}

/// Hands `result` to every callback waiting for request `id`, outside any borrow.
fn deliver(loader: u64, id: u64, result: LoadResult) {
    let waiting = WAITING
        .with(|waiting| waiting.borrow_mut().remove(&(loader, id)))
        .unwrap_or_default();
    for done in waiting {
        done(result.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    const SHADER: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {\n    \
                          fragColor = vec4(fragCoord, 0.0, 1.0);\n}\n";

    /// A fresh scratch directory for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tililix-shader-loader-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// Writes `bytes` to `dir/name`.
    fn file(dir: &Path, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("write a scratch file");
        path
    }

    /// Loads `paths`, all required, with a fresh interner.
    fn load(ops: &dyn FileOps, paths: &[&Path]) -> Vec<FileOutcome> {
        let files: Vec<(PathBuf, bool)> = paths.iter().map(|p| (p.to_path_buf(), false)).collect();
        load_files(ops, &files, &mut Interner::default())
    }

    /// The error of a single failed outcome.
    fn failure(outcomes: &[FileOutcome]) -> LoadError {
        match outcomes {
            [FileOutcome::Failed { error, .. }] => error.clone(),
            other => panic!("expected one failure, got {other:?}"),
        }
    }

    /// The real syscalls, counting opens and reads; `forced` replaces `fstat`'s answer.
    struct RecordingOps {
        forced: Option<FileKind>,
        opened: AtomicUsize,
        reopened: AtomicUsize,
    }

    impl RecordingOps {
        /// Counters at zero; `forced` as for the struct.
        fn new(forced: Option<FileKind>) -> Self {
            Self {
                forced,
                opened: AtomicUsize::new(0),
                reopened: AtomicUsize::new(0),
            }
        }
    }

    impl FileOps for RecordingOps {
        /// Counts, then opens for real.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            self.opened.fetch_add(1, Ordering::SeqCst);
            SystemFileOps.open_path(path)
        }
        /// The forced kind, else the real `fstat`.
        fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
            self.forced.map_or_else(|| SystemFileOps.kind(fd), Ok)
        }
        /// Counts, then reopens for real.
        fn reopen_read(&self, fd: &OwnedFd) -> io::Result<File> {
            self.reopened.fetch_add(1, Ordering::SeqCst);
            SystemFileOps.reopen_read(fd)
        }
    }

    #[test]
    fn shader_loader_adversary_a_fifo_is_refused_without_blocking() {
        let dir = scratch("fifo");
        let fifo = dir.join("pipe.glsl");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("run mkfifo");
        assert!(made.success(), "mkfifo failed");
        let (tx, rx) = mpsc::channel();
        let path = fifo.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let outcomes = load(&SystemFileOps, &[path.as_path()]);
            let _ = tx.send((start.elapsed(), outcomes));
        });
        let (elapsed, outcomes) = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("a FIFO without a writer must not block the loader");
        assert!(elapsed < Duration::from_millis(100), "took {elapsed:?}");
        assert_eq!(failure(&outcomes), LoadError::NotRegular("FIFO"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shader_loader_adversary_devices_are_refused_unread() {
        let mut devices = vec!["/dev/zero", "/dev/null"];
        if Path::new("/dev/tty").exists() {
            devices.push("/dev/tty");
        }
        for device in devices {
            let ops = RecordingOps::new(None);
            assert_eq!(
                failure(&load(&ops, &[Path::new(device)])),
                LoadError::NotRegular("device"),
                "{device}"
            );
            assert_eq!(
                ops.reopened.load(Ordering::SeqCst),
                0,
                "{device} was opened for reading"
            );
        }
    }

    /// Whatever `fstat` reports other than a regular file, `reopen_read` is
    /// never called: a device is never opened for reading.
    #[test]
    fn shader_loader_adversary_a_device_is_never_opened_for_reading() {
        let dir = scratch("seam");
        let regular = file(&dir, "a.glsl", SHADER);
        for (kind, label) in [
            (FileKind::Device, "device"),
            (FileKind::Fifo, "FIFO"),
            (FileKind::Directory, "directory"),
            (FileKind::Socket, "socket"),
            (FileKind::Other, "special file"),
        ] {
            let ops = RecordingOps::new(Some(kind));
            assert_eq!(
                failure(&load(&ops, &[regular.as_path()])),
                LoadError::NotRegular(label)
            );
            assert_eq!(ops.reopened.load(Ordering::SeqCst), 0, "{kind:?} reopened");
        }
        let ops = RecordingOps::new(Some(FileKind::Regular));
        assert!(matches!(
            &load(&ops, &[regular.as_path()])[..],
            [FileOutcome::Loaded { .. }]
        ));
        assert_eq!(
            ops.reopened.load(Ordering::SeqCst),
            1,
            "only a regular file is read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shader_loader_adversary_a_directory_and_a_socket_are_refused() {
        let dir = scratch("special");
        let sub = dir.join("shaders.glsl");
        std::fs::create_dir(&sub).expect("a directory");
        let socket = dir.join("sock.glsl");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind a socket");
        let ops = RecordingOps::new(None);
        assert_eq!(
            failure(&load(&ops, &[sub.as_path()])),
            LoadError::NotRegular("directory")
        );
        assert_eq!(
            failure(&load(&ops, &[socket.as_path()])),
            LoadError::NotRegular("socket")
        );
        assert_eq!(ops.reopened.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shader_loader_adversary_symlinks() {
        use std::os::unix::fs::symlink;
        let dir = scratch("links");
        let target = file(&dir, "real.glsl", SHADER);
        let link = dir.join("link.glsl");
        symlink(&target, &link).expect("link");
        let (a, b) = (dir.join("a.glsl"), dir.join("b.glsl"));
        symlink(&b, &a).expect("loop a");
        symlink(&a, &b).expect("loop b");
        let dangling = dir.join("dangling.glsl");
        symlink(dir.join("absent.glsl"), &dangling).expect("dangling");

        match &load(&SystemFileOps, &[link.as_path()])[..] {
            [FileOutcome::Loaded { path, source }] => {
                assert_eq!(
                    path,
                    &std::fs::canonicalize(&target).expect("canonical"),
                    "the path read from the fd"
                );
                assert_eq!(source.text(), SHADER);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            failure(&load(&SystemFileOps, &[a.as_path()])),
            LoadError::SymlinkLoop
        );
        assert_eq!(
            failure(&load(&SystemFileOps, &[dangling.as_path()])),
            LoadError::NotFound
        );
        let optional = load_files(
            &SystemFileOps,
            &[(dangling.clone(), true)],
            &mut Interner::default(),
        );
        assert!(
            matches!(&optional[..], [FileOutcome::SkippedOptional { path }] if *path == dangling),
            "{optional:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shader_loader_adversary_an_unreadable_file_is_permission_denied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("eacces");
        let locked = file(&dir, "locked.glsl", SHADER);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 000");
        if File::open(&locked).is_ok() {
            eprintln!("skipped: this user reads mode-000 files (root or CAP_DAC_OVERRIDE)");
        } else {
            assert_eq!(
                failure(&load(&SystemFileOps, &[locked.as_path()])),
                LoadError::Permission
            );
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600))
            .expect("chmod back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `len` bytes: a valid shader padded with spaces.
    fn padded(len: usize) -> Vec<u8> {
        let mut bytes = SHADER.as_bytes().to_vec();
        bytes.resize(len, b' ');
        bytes
    }

    #[test]
    fn shader_loader_adversary_the_size_limit_is_exact() {
        let dir = scratch("size");
        let at = file(&dir, "at.glsl", padded(MAX_SOURCE_BYTES));
        let over = file(&dir, "over.glsl", padded(MAX_SOURCE_BYTES + 1));
        assert!(matches!(
            &load(&SystemFileOps, &[at.as_path()])[..],
            [FileOutcome::Loaded { source, .. }] if source.text().len() == MAX_SOURCE_BYTES
        ));
        assert_eq!(
            failure(&load(&SystemFileOps, &[over.as_path()])),
            LoadError::TooLarge
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Passes an endless pipe off as the regular file and counts the bytes written to it.
    struct EndlessOps {
        written: Arc<AtomicUsize>,
    }

    impl FileOps for EndlessOps {
        /// The real open: the path must exist.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            SystemFileOps.open_path(path)
        }
        /// Always claims a regular file.
        fn kind(&self, _: &OwnedFd) -> io::Result<FileKind> {
            Ok(FileKind::Regular)
        }
        /// A pipe a writer thread fills until the reader goes.
        fn reopen_read(&self, _: &OwnedFd) -> io::Result<File> {
            let (reader, mut writer) = std::io::pipe()?;
            let written = Arc::clone(&self.written);
            std::thread::spawn(move || {
                let chunk = vec![b' '; 1 << 16];
                while let Ok(n) = writer.write(&chunk) {
                    written.fetch_add(n, Ordering::SeqCst);
                }
            });
            Ok(File::from(OwnedFd::from(reader)))
        }
    }

    /// A file that never ends (or a `/proc` file reporting size 0) is read
    /// no further than 4 MiB + 1.
    #[test]
    fn shader_loader_adversary_an_endless_file_is_read_no_further_than_the_limit() {
        let dir = scratch("endless");
        let any = file(&dir, "any.glsl", SHADER);
        let written = Arc::new(AtomicUsize::new(0));
        let ops = EndlessOps {
            written: Arc::clone(&written),
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(&ops, &[any.as_path()]));
        });
        let outcomes = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("an endless file must not hang the loader");
        assert_eq!(failure(&outcomes), LoadError::TooLarge);
        // Everything written beyond what was read sits in one pipe buffer (≤ 1 MiB).
        let written = written.load(Ordering::SeqCst);
        assert!(
            written <= MAX_SOURCE_BYTES + 1 + (1 << 20),
            "read past the limit: {written} bytes written"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shader_loader_adversary_invalid_text_is_refused_with_its_line() {
        let dir = scratch("text");
        let mut not_utf8 = b"// 1\n// 2\n// 3\n// 4\n// 5\n// 6\n// \xff\n".to_vec();
        not_utf8.extend_from_slice(SHADER.as_bytes());
        let mut nul = b"// 1\n// 2\nfloat x\0;\n".to_vec();
        nul.extend_from_slice(SHADER.as_bytes());
        let cases = [
            ("utf8.glsl", not_utf8, SourceError::NotUtf8 { line: 7 }),
            ("nul.glsl", nul, SourceError::Nul { line: 3 }),
            (
                "empty.glsl",
                b"// only a comment\n".to_vec(),
                SourceError::Empty,
            ),
            (
                "version.glsl",
                format!("#version 330\n{SHADER}").into_bytes(),
                SourceError::VersionDirective { line: 1 },
            ),
        ];
        for (name, bytes, want) in cases {
            let path = file(&dir, name, bytes);
            assert_eq!(
                failure(&load(&SystemFileOps, &[path.as_path()])),
                LoadError::Invalid(want),
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A missing optional file is skipped; any other failure ends the
    /// request there (the chain fails anyway).
    #[test]
    fn shader_loader_adversary_missing_files_and_the_chain_rule() {
        let dir = scratch("missing");
        let good = file(&dir, "good.glsl", SHADER);
        let other = file(&dir, "other.glsl", SHADER);
        let ops = RecordingOps::new(None);
        let files = vec![
            (dir.join("absent.glsl"), true),
            (good, false),
            (dir.join("deleted.glsl"), false),
            (other, false),
        ];
        let outcomes = load_files(&ops, &files, &mut Interner::default());
        assert!(
            matches!(
                &outcomes[..],
                [
                    FileOutcome::SkippedOptional { .. },
                    FileOutcome::Loaded { .. },
                    FileOutcome::Failed {
                        path,
                        error: LoadError::NotFound,
                    },
                ] if *path == dir.join("deleted.glsl")
            ),
            "{outcomes:?}"
        );
        assert_eq!(
            ops.opened.load(Ordering::SeqCst),
            3,
            "nothing is opened after a failure"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Swaps another file in at `path` between the open and the read.
    struct SwappingOps {
        path: PathBuf,
        replacement: PathBuf,
    }

    impl FileOps for SwappingOps {
        /// The real open, before the swap.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            SystemFileOps.open_path(path)
        }
        /// Renames the replacement over the path, then `fstat`s the fd.
        fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
            std::fs::rename(&self.replacement, &self.path)?;
            SystemFileOps.kind(fd)
        }
        /// The real reopen, after the swap.
        fn reopen_read(&self, fd: &OwnedFd) -> io::Result<File> {
            SystemFileOps.reopen_read(fd)
        }
    }

    #[test]
    fn shader_loader_adversary_a_file_replaced_while_loading_is_read_as_opened() {
        let dir = scratch("swap");
        let path = file(&dir, "a.glsl", SHADER);
        let swapped_in = format!("// swapped in\n{SHADER}");
        let replacement = file(&dir, "b.glsl", &swapped_in);
        let ops = SwappingOps {
            path: path.clone(),
            replacement,
        };
        let outcomes = load(&ops, &[path.as_path()]);
        let [FileOutcome::Loaded { source, .. }] = &outcomes[..] else {
            panic!("{outcomes:?}");
        };
        assert_eq!(source.text(), SHADER, "the inode opened and checked");
        let expected = validate(SHADER.as_bytes().to_vec()).expect("valid");
        assert_eq!(
            source.sha256(),
            expected.sha256(),
            "the hash of what was read"
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            swapped_in,
            "the path now names the other file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shader_loader_adversary_the_same_file_is_read_once_and_shared() {
        let dir = scratch("dedupe");
        let a = file(&dir, "a.glsl", SHADER);
        let link = dir.join("link.glsl");
        std::os::unix::fs::symlink(&a, &link).expect("link");
        let ops = RecordingOps::new(None);
        let mut interner = Interner::default();
        let first = load_files(
            &ops,
            &[(a.clone(), false), (a.clone(), false)],
            &mut interner,
        );
        assert_eq!(
            ops.reopened.load(Ordering::SeqCst),
            1,
            "read once per request"
        );
        let second = load_files(&ops, &[(link, false)], &mut interner);
        let sources: Vec<&Arc<ShaderSource>> = first
            .iter()
            .chain(&second)
            .map(|outcome| match outcome {
                FileOutcome::Loaded { source, .. } => source,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(sources.len(), 3);
        assert!(
            sources.windows(2).all(|w| Arc::ptr_eq(w[0], w[1])),
            "one shared copy for one canonical path and content"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The loader gets resolved paths; an unresolved `~` is a relative
    /// directory name, never `$HOME`.
    #[test]
    fn shader_loader_adversary_never_expands_a_tilde_itself() {
        assert_eq!(
            failure(&load(
                &SystemFileOps,
                &[Path::new("~/tililix-no-such-shader.glsl")]
            )),
            LoadError::NotFound
        );
    }

    // -----------------------------------------------------------------------
    // The loader thread
    // -----------------------------------------------------------------------

    /// Runs `test` with a fresh main context as this thread's default.
    fn on_own_context(test: impl FnOnce(&glib::MainContext)) {
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(|| test(&ctx))
            .expect("own the test context");
    }

    /// Iterates `ctx` until `done()` holds, failing after 5 s.
    fn pump_until(ctx: &glib::MainContext, what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Iterates `ctx` for `ms` milliseconds.
    fn pump_for(ctx: &glib::MainContext, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Every answer, tagged by the request that got it.
    type Answers = Rc<RefCell<Vec<(&'static str, LoadResult)>>>;

    /// A callback recording its answer under `tag`.
    fn answer(answers: &Answers, tag: &'static str) -> impl FnOnce(LoadResult) + 'static {
        let answers = Rc::clone(answers);
        move |result| answers.borrow_mut().push((tag, result))
    }

    /// `(tag, "done" | "superseded" | "busy")` per answer, in arrival order.
    fn kinds(answers: &Answers) -> Vec<(&'static str, &'static str)> {
        answers
            .borrow()
            .iter()
            .map(|(tag, result)| {
                let kind = match result {
                    LoadResult::Done(_) => "done",
                    LoadResult::Superseded => "superseded",
                    LoadResult::Busy => "busy",
                };
                (*tag, kind)
            })
            .collect()
    }

    /// The key of `profile` at `generation`.
    fn key(profile: &str, generation: u64) -> ChainKey {
        ChainKey {
            profile: profile.to_owned(),
            generation,
        }
    }

    /// The real syscalls behind a gate: every `open_path` waits until
    /// `release`, like a file on a hung NFS mount.
    #[derive(Default)]
    struct GatedOps {
        open: Mutex<bool>,
        changed: Condvar,
        entered: AtomicUsize,
        reads: AtomicUsize,
    }

    impl GatedOps {
        /// Lets every waiting and future open through.
        fn release(&self) {
            *self.open.lock().expect("gate") = true;
            self.changed.notify_all();
        }

        /// Waits (at most 5 s) until `n` opens have started.
        fn wait_entered(&self, n: usize) {
            let guard = self.open.lock().expect("gate");
            let (_guard, wait) = self
                .changed
                .wait_timeout_while(guard, Duration::from_secs(5), |_| {
                    self.entered.load(Ordering::SeqCst) < n
                })
                .expect("gate");
            assert!(!wait.timed_out(), "the loader never started {n} opens");
        }
    }

    impl FileOps for GatedOps {
        /// Counts the attempt, blocks until `release`, then opens for real.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            let mut open = self.open.lock().expect("gate");
            self.entered.fetch_add(1, Ordering::SeqCst);
            self.changed.notify_all();
            while !*open {
                open = self.changed.wait(open).expect("gate");
            }
            drop(open);
            SystemFileOps.open_path(path)
        }
        /// The real `fstat`.
        fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
            SystemFileOps.kind(fd)
        }
        /// Counts the read, then reopens for real.
        fn reopen_read(&self, fd: &OwnedFd) -> io::Result<File> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            SystemFileOps.reopen_read(fd)
        }
    }

    #[test]
    fn loader_reads_real_files_by_default() {
        let dir = scratch("real");
        let a = file(&dir, "a.glsl", SHADER);
        on_own_context(|ctx| {
            let loader = ShaderLoader::new();
            let answers: Answers = Rc::default();
            loader.request(
                key("work", 1),
                vec![(a.clone(), false), (dir.join("absent.glsl"), true)],
                answer(&answers, "work"),
            );
            pump_until(ctx, "the answer", || answers.borrow().len() == 1);
            assert!(
                matches!(
                    &answers.borrow()[0].1,
                    LoadResult::Done(outcomes) if matches!(
                        &outcomes[..],
                        [FileOutcome::Loaded { .. }, FileOutcome::SkippedOptional { .. }]
                    )
                ),
                "{:?}",
                answers.borrow()
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Twenty panes of one profile spawned at once: one request, one read per file.
    #[test]
    fn loader_coalesces_one_key() {
        let dir = scratch("coalesce");
        let files = vec![
            (file(&dir, "a.glsl", SHADER), false),
            (file(&dir, "b.glsl", SHADER), false),
        ];
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            for _ in 0..20 {
                loader.request(key("work", 1), files.clone(), answer(&answers, "pane"));
            }
            ops.release();
            pump_until(ctx, "20 answers", || answers.borrow().len() == 20);
            assert_eq!(ops.reads.load(Ordering::SeqCst), 2, "one read per file");
            assert!(answers
                .borrow()
                .iter()
                .all(|(_, r)| matches!(r, LoadResult::Done(o) if o.len() == 2)));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_attaches_to_in_flight() {
        let dir = scratch("in-flight");
        let one = vec![(file(&dir, "a.glsl", SHADER), false)];
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(key("work", 1), one.clone(), answer(&answers, "first"));
            ops.wait_entered(1);
            loader.request(key("work", 1), one.clone(), answer(&answers, "second"));
            ops.release();
            pump_until(ctx, "both answers", || answers.borrow().len() == 2);
            assert_eq!(kinds(&answers), [("first", "done"), ("second", "done")]);
            assert_eq!(
                ops.reads.load(Ordering::SeqCst),
                1,
                "the second waited for the first read"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The profile's list is edited while its load still waits in the queue.
    #[test]
    fn loader_newer_generation_supersedes() {
        let dir = scratch("supersede");
        let one = vec![(file(&dir, "a.glsl", SHADER), false)];
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(key("blocker", 1), one.clone(), answer(&answers, "blocker"));
            ops.wait_entered(1);
            loader.request(key("work", 1), one.clone(), answer(&answers, "old"));
            loader.request(key("work", 1), one.clone(), answer(&answers, "old"));
            loader.request(key("work", 2), one.clone(), answer(&answers, "new"));
            pump_until(ctx, "the old answers", || answers.borrow().len() == 2);
            assert_eq!(
                kinds(&answers),
                [("old", "superseded"), ("old", "superseded")],
                "answered while the loader is still blocked"
            );
            ops.release();
            pump_until(ctx, "every answer", || answers.borrow().len() == 4);
            assert_eq!(kinds(&answers)[2..], [("blocker", "done"), ("new", "done")]);
            loader.request(key("work", 1), one.clone(), answer(&answers, "late"));
            pump_until(ctx, "the late answer", || answers.borrow().len() == 5);
            assert_eq!(
                kinds(&answers)[4],
                ("late", "superseded"),
                "an older generation"
            );
            assert_eq!(
                ops.reads.load(Ordering::SeqCst),
                2,
                "the old one was never read"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_supersedes_an_in_flight_request() {
        let dir = scratch("supersede-in-flight");
        let one = vec![(file(&dir, "a.glsl", SHADER), false)];
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(key("work", 1), one.clone(), answer(&answers, "old"));
            ops.wait_entered(1);
            loader.request(key("work", 2), one.clone(), answer(&answers, "new"));
            pump_until(ctx, "the old answer", || answers.borrow().len() == 1);
            assert_eq!(kinds(&answers), [("old", "superseded")]);
            ops.release();
            pump_until(ctx, "the new answer", || answers.borrow().len() == 2);
            pump_for(ctx, 50);
            assert_eq!(
                kinds(&answers),
                [("old", "superseded"), ("new", "done")],
                "the discarded read never answers"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_forgetting_a_profile_cancels_its_requests() {
        let dir = scratch("forget");
        let one = vec![(file(&dir, "a.glsl", SHADER), false)];
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(key("gone", 5), one.clone(), answer(&answers, "in flight"));
            ops.wait_entered(1);
            loader.request(key("gone", 6), one.clone(), answer(&answers, "queued"));
            loader.request(key("kept", 1), one.clone(), answer(&answers, "kept"));
            loader.forget_profile("gone");
            pump_until(ctx, "the cancelled answers", || answers.borrow().len() == 2);
            assert_eq!(
                kinds(&answers),
                [("in flight", "superseded"), ("queued", "superseded")],
                "answered while the loader is still blocked"
            );
            ops.release();
            pump_until(ctx, "the kept answer", || answers.borrow().len() == 3);
            pump_for(ctx, 50);
            assert_eq!(
                kinds(&answers)[2..],
                [("kept", "done")],
                "the cancelled read never answers"
            );
            assert_eq!(
                ops.reads.load(Ordering::SeqCst),
                2,
                "the queued one was never read"
            );
            loader.request(key("gone", 1), one.clone(), answer(&answers, "re-added"));
            pump_until(ctx, "the re-added answer", || answers.borrow().len() == 4);
            assert_eq!(
                kinds(&answers)[3],
                ("re-added", "done"),
                "a profile of that name later is not compared to the deleted one's generations"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_full_queue_is_busy() {
        let dir = scratch("busy");
        let one = vec![(file(&dir, "a.glsl", SHADER), false)];
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), 2);
            let answers: Answers = Rc::default();
            loader.request(key("blocker", 1), one.clone(), answer(&answers, "blocker"));
            ops.wait_entered(1);
            loader.request(key("x", 1), one.clone(), answer(&answers, "x"));
            loader.request(key("y", 1), one.clone(), answer(&answers, "y"));
            loader.request(key("z", 1), one.clone(), answer(&answers, "z"));
            pump_until(ctx, "the busy answer", || answers.borrow().len() == 1);
            assert_eq!(kinds(&answers), [("z", "busy")]);
            loader.request(key("x", 2), one.clone(), answer(&answers, "x2"));
            pump_until(ctx, "the superseded answer", || answers.borrow().len() == 2);
            assert_eq!(
                kinds(&answers)[1],
                ("x", "superseded"),
                "a newer generation replaces its queued request instead of being refused"
            );
            ops.release();
            pump_until(ctx, "every answer", || answers.borrow().len() == 5);
            assert_eq!(
                kinds(&answers)[2..],
                [("blocker", "done"), ("y", "done"), ("x2", "done")]
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_dropped_mid_read_answers_nothing() {
        let dir = scratch("dropped");
        let one = vec![(file(&dir, "a.glsl", SHADER), false)];
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(key("work", 1), one.clone(), answer(&answers, "work"));
            ops.wait_entered(1);
            drop(loader);
            ops.release();
            pump_for(ctx, 100);
            assert!(answers.borrow().is_empty(), "{:?}", kinds(&answers));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unlinks the opened file before it is read, as if deleted mid-load.
    struct DeletingOps;

    impl FileOps for DeletingOps {
        /// The real open.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            SystemFileOps.open_path(path)
        }
        /// Unlinks the file the fd names, then `fstat`s the fd.
        fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
            std::fs::remove_file(std::fs::read_link(fd_link(fd))?)?;
            SystemFileOps.kind(fd)
        }
        /// The real reopen: the inode lives on through the fd.
        fn reopen_read(&self, fd: &OwnedFd) -> io::Result<File> {
            SystemFileOps.reopen_read(fd)
        }
    }

    /// The kernel names a deleted file's fd "<path> (deleted)": that name is
    /// never reported nor used as the intern key.
    #[test]
    fn shader_loader_adversary_a_file_deleted_while_loading_keeps_its_opened_path() {
        let dir = scratch("deleted");
        let path = std::fs::canonicalize(&dir)
            .expect("canonical")
            .join("a.glsl");
        std::fs::write(&path, SHADER).expect("write");
        let mut interner = Interner::default();
        let outcomes = load_files(&DeletingOps, &[(path.clone(), false)], &mut interner);
        let [FileOutcome::Loaded {
            path: loaded,
            source,
        }] = &outcomes[..]
        else {
            panic!("{outcomes:?}");
        };
        assert_eq!(
            loaded, &path,
            "the path opened, not the fd's (deleted) name"
        );
        assert_eq!(source.text(), SHADER);
        assert!(
            interner.0.keys().all(|(key, _)| *key == path),
            "{:?}",
            interner.0.keys()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opens for real; the reopen fails as it does where `/proc` is not mounted.
    struct NoProcOps;

    impl FileOps for NoProcOps {
        /// The real open.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            SystemFileOps.open_path(path)
        }
        /// The real `fstat`.
        fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
            SystemFileOps.kind(fd)
        }
        /// `ENOENT` on the `/proc/self/fd` link.
        fn reopen_read(&self, _: &OwnedFd) -> io::Result<File> {
            Err(io::Error::from_raw_os_error(libc::ENOENT))
        }
    }

    /// Without `/proc` the file exists but cannot be read: an error, never
    /// "missing", so an optional file is not skipped silently.
    #[test]
    fn shader_loader_adversary_no_proc_is_an_error_not_a_missing_file() {
        let dir = scratch("no-proc");
        let path = file(&dir, "a.glsl", SHADER);
        for optional in [false, true] {
            let outcomes = load_files(
                &NoProcOps,
                &[(path.clone(), optional)],
                &mut Interner::default(),
            );
            assert!(
                matches!(
                    &outcomes[..],
                    [FileOutcome::Failed {
                        error: LoadError::Io(_),
                        ..
                    }]
                ),
                "optional {optional}: {outcomes:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
