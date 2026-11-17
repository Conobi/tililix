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

use tililix_core::shader_loads::LoadTicket;
use tililix_i18n::{gettext_in, gettext_in_f, gettext_noop, Lang};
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
    NotFound,
    /// A `gettext_noop` msgid ("FIFO", "device", "directory", "socket", "special file"),
    /// translated by `message`.
    NotRegular(&'static str),
    Permission,
    SymlinkLoop,
    TooLarge,
    /// System or library text, shown without control or format characters.
    Io(String),
    Invalid(#[from] SourceError),
}

impl LoadError {
    /// Why the file did not load, without its path (the caller prefixes it), in `lang`.
    pub(crate) fn message(&self, lang: Lang) -> String {
        match self {
            // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”.
            Self::NotFound => gettext_in(lang, "file not found"),
            Self::NotRegular(kind) => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The path is not a file that can be read. {kind}: what the path is instead, e.g. `device`.
                "not a regular file ({kind})",
                &[("kind", &gettext_in(lang, kind))],
            ),
            // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”.
            Self::Permission => gettext_in(lang, "permission denied"),
            // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The path loops through symbolic links.
            Self::SymlinkLoop => gettext_in(lang, "too many symbolic links"),
            // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. MiB is the binary megabyte unit.
            Self::TooLarge => gettext_in(lang, "larger than 4 MiB"),
            Self::Io(text) => tililix_render::text::display_safe(text),
            Self::Invalid(source) => source.message(lang),
        }
    }
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Lang::English))
    }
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
    /// `O_PATH | O_CLOEXEC`; never reads, never blocks on a FIFO. [`SystemFileOps`] follows
    /// symlinks, [`NoFollowFileOps`] opens the link itself, which `kind` then refuses.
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

/// [`SystemFileOps`] that never follows a symlink at the last path component: a link opens
/// as itself, so `kind` refuses it before any read. For the shipped-file update, which must
/// not read through a file swapped for a link after its `lstat`; the shader and theme readers
/// keep following links.
pub(crate) struct NoFollowFileOps;

impl FileOps for NoFollowFileOps {
    /// `O_PATH | O_NOFOLLOW | O_CLOEXEC`.
    fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map(OwnedFd::from)
    }

    /// The real `fstat`; a symlink is `Other`.
    fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
        SystemFileOps.kind(fd)
    }

    /// The real reopen.
    fn reopen_read(&self, fd: &OwnedFd) -> io::Result<File> {
        SystemFileOps.reopen_read(fd)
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
        FileKind::Fifo => Some(
            // Translators: [error] Shader notice › Not a regular file. Fills the parentheses of “not a regular file (…)”. A named pipe. Max 20 chars.
            gettext_noop("FIFO"),
        ),
        FileKind::Device => Some(
            // Translators: [error] Shader notice › Not a regular file. Fills the parentheses of “not a regular file (…)”. A device file. Max 20 chars.
            gettext_noop("device"),
        ),
        FileKind::Directory => Some(
            // Translators: [error] Shader notice › Not a regular file. Fills the parentheses of “not a regular file (…)”. A folder. Max 20 chars.
            gettext_noop("directory"),
        ),
        FileKind::Socket => Some(
            // Translators: [error] Shader notice › Not a regular file. Fills the parentheses of “not a regular file (…)”. A network or local socket file. Max 20 chars.
            gettext_noop("socket"),
        ),
        FileKind::Other => Some(
            // Translators: [error] Shader notice › Not a regular file. Fills the parentheses of “not a regular file (…)”. Any other kind of file that is not plain data. Max 20 chars.
            gettext_noop("special file"),
        ),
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

/// Opens, checks, reads and validates the file at `path`; a missing `optional` file is
/// skipped. Each file is read on its own: one failure never stops another.
fn load_file(
    ops: &dyn FileOps,
    path: &Path,
    optional: bool,
    interner: &mut Interner,
) -> FileOutcome {
    match load_one(ops, path, interner) {
        Ok((canonical, source)) => FileOutcome::Loaded {
            path: canonical,
            source,
        },
        Err(LoadError::NotFound) if optional => FileOutcome::SkippedOptional {
            path: path.to_path_buf(),
        },
        Err(error) => FileOutcome::Failed {
            path: path.to_path_buf(),
            error,
        },
    }
}

/// [`load_file`] for each of `files`, in order.
#[cfg(test)]
fn load_files(
    ops: &dyn FileOps,
    files: &[(PathBuf, bool)],
    interner: &mut Interner,
) -> Vec<FileOutcome> {
    files
        .iter()
        .map(|(path, optional)| load_file(ops, path, *optional, interner))
        .collect()
}

/// A request's answer, delivered on the loader's main context.
#[derive(Debug, Clone)]
pub(crate) enum LoadResult {
    Done(FileOutcome),
    /// The ticket was forgotten before its read ended: no notice, no state.
    Superseded,
    /// The queue was full ("loader busy").
    Busy,
}

/// Reads the loader queues at most; a request carries a path, not contents. A profile lists
/// at most 16 files, so this holds a reload of many profiles at once.
pub(crate) const LOADER_QUEUE: usize = 256;

/// A callback waiting for a request's answer.
type Done = Box<dyn FnOnce(LoadResult)>;

thread_local! {
    /// Callbacks by (loader, request); only the thread that requests touches them.
    static WAITING: RefCell<HashMap<(u64, u64), Vec<Done>>> = RefCell::default();
}

/// Loader ids, so two loaders on one thread never share callbacks.
static NEXT_LOADER: AtomicU64 = AtomicU64::new(1);

/// One queued read.
struct Job {
    id: u64,
    ticket: LoadTicket,
    path: PathBuf,
    optional: bool,
}

/// What both threads see, under one mutex.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// The read in progress, and whether its ticket was forgotten meanwhile.
    in_flight: Option<(u64, LoadTicket, bool)>,
    stopped: bool,
}

/// What `request` does with a new request.
#[derive(Debug, PartialEq, Eq)]
enum Admit {
    /// The same ticket is queued or being read: wait for that read.
    Attach(u64),
    Queued,
    Busy,
}

impl Queue {
    /// Admits `job`, or attaches it to the read of the same ticket.
    fn admit(&mut self, job: Job, capacity: usize) -> Admit {
        if self.stopped {
            return Admit::Busy;
        }
        if let Some(queued) = self.jobs.iter().find(|queued| queued.ticket == job.ticket) {
            return Admit::Attach(queued.id);
        }
        if let Some((running, ticket, false)) = &self.in_flight {
            if *ticket == job.ticket {
                return Admit::Attach(*running);
            }
        }
        if self.jobs.len() >= capacity {
            return Admit::Busy;
        }
        self.jobs.push_back(job);
        Admit::Queued
    }

    /// `tickets` no longer matter: their queued reads go and a read in progress is discarded
    /// when it ends; the request ids cancelled go to `superseded`.
    fn forget(&mut self, tickets: &[LoadTicket], superseded: &mut Vec<u64>) {
        self.jobs.retain(|job| {
            let gone = tickets.contains(&job.ticket);
            if gone {
                superseded.push(job.id);
            }
            !gone
        });
        if let Some((running, ticket, moot)) = &mut self.in_flight {
            if tickets.contains(ticket) && !*moot {
                *moot = true;
                superseded.push(*running);
            }
        }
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

/// One loader thread and a bounded queue of single-file reads, one per `LoadTicket` (repeats
/// attach); results and callbacks on the main context. Never used inside a frame.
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

    /// Reads `path` for `ticket` (`optional`: a missing file is skipped). The same ticket
    /// queued or being read → `done` attached; queue full → `done(Busy)`. `done` always runs
    /// from a later main-context idle, never inside this call.
    pub(crate) fn request(
        &self,
        ticket: LoadTicket,
        path: PathBuf,
        optional: bool,
        done: impl FnOnce(LoadResult) + 'static,
    ) {
        let id = self.last_request.get() + 1;
        self.last_request.set(id);
        let job = Job {
            id,
            ticket,
            path,
            optional,
        };
        let admit = self.shared.lock().admit(job, self.capacity);
        let waits_on = match admit {
            Admit::Attach(on) => on,
            Admit::Queued | Admit::Busy => id,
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
            Admit::Busy => post(&self.ctx, self.id, id, LoadResult::Busy),
            Admit::Attach(_) => {}
        }
    }

    /// `tickets` were dropped: their queued or running reads answer `Superseded` (from a later
    /// idle) and are never read further. A read that ended just before is already on its way
    /// and answers `Done`, so callers ignore answers for tickets they dropped.
    pub(crate) fn forget(&self, tickets: &[LoadTicket]) {
        let mut superseded = Vec::new();
        self.shared.lock().forget(tickets, &mut superseded);
        for old in superseded {
            post(&self.ctx, self.id, old, LoadResult::Superseded);
        }
    }
}

impl Drop for ShaderLoader {
    /// Stops the thread without joining it: it finishes the read in flight, discards
    /// the result and exits. Waiting callbacks are dropped uncalled.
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
                    queue.in_flight = Some((job.id, job.ticket, false));
                    break job;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let outcome = load_file(ops, &job.path, job.optional, &mut interner);
        let moot = {
            let mut queue = shared.lock();
            let moot = queue.in_flight.take().is_some_and(|(_, _, moot)| moot);
            moot || queue.stopped
        };
        if !moot {
            post(ctx, loader, job.id, LoadResult::Done(outcome));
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

    #[test]
    fn load_errors_render_english_by_default() {
        assert_eq!(
            LoadError::NotRegular("device").to_string(),
            "not a regular file (device)"
        );
        let nested = LoadError::Invalid(SourceError::Empty);
        assert_eq!(
            nested.message(tililix_i18n::Lang::English),
            "empty or comments only"
        );
    }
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

    /// A missing optional file is skipped, a missing required one fails, and neither stops
    /// the files after it: each file is read on its own.
    #[test]
    fn shader_loader_adversary_each_file_is_read_on_its_own() {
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
                    FileOutcome::Loaded { .. },
                ] if *path == dir.join("deleted.glsl")
            ),
            "{outcomes:?}"
        );
        assert_eq!(
            ops.opened.load(Ordering::SeqCst),
            4,
            "a failure never stops the next file"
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
    fn shader_loader_adversary_the_same_file_is_shared() {
        let dir = scratch("dedupe");
        let a = file(&dir, "a.glsl", SHADER);
        let link = dir.join("link.glsl");
        std::os::unix::fs::symlink(&a, &link).expect("link");
        let ops = RecordingOps::new(None);
        let mut interner = Interner::default();
        let outcomes = load_files(
            &ops,
            &[(a.clone(), false), (a, false), (link, false)],
            &mut interner,
        );
        assert_eq!(
            ops.reopened.load(Ordering::SeqCst),
            3,
            "each read reads the file"
        );
        let sources: Vec<&Arc<ShaderSource>> = outcomes
            .iter()
            .map(|outcome| match outcome {
                FileOutcome::Loaded { source, .. } => source,
                other => panic!("{other:?}"),
            })
            .collect();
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

    /// Ticket `n`.
    fn ticket(n: u64) -> LoadTicket {
        LoadTicket(n)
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
            loader.request(ticket(1), a.clone(), false, answer(&answers, "a"));
            loader.request(
                ticket(2),
                dir.join("absent.glsl"),
                true,
                answer(&answers, "absent"),
            );
            pump_until(ctx, "both answers", || answers.borrow().len() == 2);
            let answers = answers.borrow();
            assert!(
                answers.iter().any(|(tag, r)| *tag == "a"
                    && matches!(r, LoadResult::Done(FileOutcome::Loaded { .. }))),
                "{answers:?}"
            );
            assert!(
                answers.iter().any(|(tag, r)| *tag == "absent"
                    && matches!(r, LoadResult::Done(FileOutcome::SkippedOptional { .. }))),
                "{answers:?}"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Twenty panes of one profile spawned at once: one read.
    #[test]
    fn loader_coalesces_one_ticket() {
        let dir = scratch("coalesce");
        let a = file(&dir, "a.glsl", SHADER);
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            for _ in 0..20 {
                loader.request(ticket(1), a.clone(), false, answer(&answers, "pane"));
            }
            ops.release();
            pump_until(ctx, "20 answers", || answers.borrow().len() == 20);
            assert_eq!(ops.reads.load(Ordering::SeqCst), 1, "one read");
            assert!(answers
                .borrow()
                .iter()
                .all(|(_, r)| matches!(r, LoadResult::Done(FileOutcome::Loaded { .. }))));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_attaches_to_in_flight() {
        let dir = scratch("in-flight");
        let a = file(&dir, "a.glsl", SHADER);
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(ticket(1), a.clone(), false, answer(&answers, "first"));
            ops.wait_entered(1);
            loader.request(ticket(1), a.clone(), false, answer(&answers, "second"));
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

    /// A file unticked while its read still waits in the queue.
    #[test]
    fn loader_forgetting_a_ticket_cancels_its_read() {
        let dir = scratch("forget");
        let a = file(&dir, "a.glsl", SHADER);
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(ticket(1), a.clone(), false, answer(&answers, "blocker"));
            ops.wait_entered(1);
            loader.request(ticket(2), a.clone(), false, answer(&answers, "old"));
            loader.request(ticket(2), a.clone(), false, answer(&answers, "old"));
            loader.request(ticket(3), a.clone(), false, answer(&answers, "kept"));
            loader.forget(&[ticket(2)]);
            pump_until(ctx, "the cancelled answers", || answers.borrow().len() == 2);
            assert_eq!(
                kinds(&answers),
                [("old", "superseded"), ("old", "superseded")],
                "answered while the loader is still blocked"
            );
            ops.release();
            pump_until(ctx, "every answer", || answers.borrow().len() == 4);
            assert_eq!(
                kinds(&answers)[2..],
                [("blocker", "done"), ("kept", "done")]
            );
            assert_eq!(
                ops.reads.load(Ordering::SeqCst),
                2,
                "the forgotten read never ran"
            );
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_forgetting_an_in_flight_read_discards_it() {
        let dir = scratch("forget-in-flight");
        let a = file(&dir, "a.glsl", SHADER);
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(ticket(1), a.clone(), false, answer(&answers, "old"));
            ops.wait_entered(1);
            loader.forget(&[ticket(1)]);
            pump_until(ctx, "the old answer", || answers.borrow().len() == 1);
            assert_eq!(kinds(&answers), [("old", "superseded")]);
            ops.release();
            loader.request(ticket(2), a.clone(), false, answer(&answers, "new"));
            pump_until(ctx, "the new answer", || answers.borrow().len() == 2);
            // Time wait: a stray answer from the discarded read would arrive from its worker.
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
    fn loader_full_queue_is_busy() {
        let dir = scratch("busy");
        let a = file(&dir, "a.glsl", SHADER);
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), 2);
            let answers: Answers = Rc::default();
            loader.request(ticket(1), a.clone(), false, answer(&answers, "blocker"));
            ops.wait_entered(1);
            loader.request(ticket(2), a.clone(), false, answer(&answers, "x"));
            loader.request(ticket(3), a.clone(), false, answer(&answers, "y"));
            loader.request(ticket(4), a.clone(), false, answer(&answers, "z"));
            pump_until(ctx, "the busy answer", || answers.borrow().len() == 1);
            assert_eq!(kinds(&answers), [("z", "busy")]);
            loader.forget(&[ticket(2)]);
            pump_until(ctx, "the cancelled answer", || answers.borrow().len() == 2);
            assert_eq!(kinds(&answers)[1], ("x", "superseded"));
            loader.request(ticket(5), a.clone(), false, answer(&answers, "x2"));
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
        let a = file(&dir, "a.glsl", SHADER);
        on_own_context(|ctx| {
            let ops = Arc::new(GatedOps::default());
            let loader = ShaderLoader::with_ops(ops.clone(), LOADER_QUEUE);
            let answers: Answers = Rc::default();
            loader.request(ticket(1), a.clone(), false, answer(&answers, "work"));
            ops.wait_entered(1);
            drop(loader);
            ops.release();
            // Time wait: an answer from the dropped loader's worker would arrive late.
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
