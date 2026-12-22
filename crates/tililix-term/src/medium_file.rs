//! Host rules for Kitty file mediums (`t=f`, `t=t`).
//!
//! A program on the PTY chooses the path, so nothing here trusts it: the
//! textual rules run before any open, and every failure is one value the
//! program cannot tell apart (see the descriptor-based read below).

use std::fmt;
use std::fs::OpenOptions;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tililix_engine::graphics::request::{FileAnswer, FileMedium, MediumRead};

/// Longest path a program may name, in bytes (the engine enforces it too).
const PATH_MAX: usize = 4096;

/// Substring a temporary file's name must carry (the Kitty protocol's marker).
const TEMP_MARKER: &[u8] = b"tty-graphics-protocol";

/// Roots the host accepts for `t=t` files, and `$TMPDIR` when it is sane.
const FIXED_ROOTS: [&str; 3] = ["/tmp", "/var/tmp", "/dev/shm"];

/// Why the textual policy refused a path. For the debug log only: the program
/// is told nothing but "could not be read".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyError {
    /// Empty, NUL inside, or longer than 4096 bytes.
    Malformed,
    /// Not absolute.
    Relative,
    /// A `..` component.
    ParentComponent,
    /// Under `/proc`, `/sys` or `/dev` (except `/dev/shm` for temp files).
    Blocked,
    /// A temp file outside the temp roots or without the marker in its name.
    NotATempFile,
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed path",
            Self::Relative => "relative path",
            Self::ParentComponent => "path has a parent component",
            Self::Blocked => "path is in a blocked tree",
            Self::NotATempFile => "not a Kitty temporary file",
        })
    }
}

impl std::error::Error for PolicyError {}

/// Non-empty, non-`.` components of an absolute path.
fn components(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(|&b| b == b'/')
        .filter(|c| !c.is_empty() && *c != b".")
}

/// Whether `path` lies in a tree no program may name.
fn in_blocked_tree(path: &[u8]) -> bool {
    matches!(components(path).next(), Some(b"proc" | b"sys" | b"dev"))
}

/// Whether `path` is below `/dev/shm` (not `/dev/shm` itself).
fn below_dev_shm(path: &[u8]) -> bool {
    let mut it = components(path);
    it.next() == Some(b"dev") && it.next() == Some(b"shm") && it.next().is_some()
}

/// The directories `t=t` files may live in: three fixed ones plus, at most,
/// the sane `$TMPDIR`.
#[derive(Clone, Debug)]
pub struct TempRoots {
    fixed: Vec<String>,
    extra: Vec<String>,
}

impl TempRoots {
    /// Exactly these roots (tests); no `$TMPDIR`.
    pub fn fixed(roots: &[&str]) -> Self {
        Self {
            fixed: roots.iter().map(|r| (*r).to_owned()).collect(),
            extra: Vec::new(),
        }
    }

    /// The fixed roots plus `value` (a `$TMPDIR`), kept only when it is
    /// absolute, not `/`, free of NUL and `..`, and outside the blocked trees.
    /// A hostile environment variable therefore cannot widen what is readable.
    pub fn from_env_value(value: Option<&str>) -> Self {
        let mut roots = Self::fixed(&FIXED_ROOTS);
        if let Some(v) = value {
            let b = v.as_bytes();
            let sane = b.first() == Some(&b'/')
                && b.len() <= PATH_MAX
                && !b.contains(&0)
                && components(b).next().is_some()
                && components(b).all(|c| c != b"..")
                && !in_blocked_tree(b);
            if sane && !FIXED_ROOTS.contains(&v) {
                roots.extra.push(v.trim_end_matches('/').to_owned());
            }
        }
        roots
    }

    /// The fixed roots plus the process's `$TMPDIR`, read once.
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var("TMPDIR").ok().as_deref())
    }

    /// Roots beyond the fixed three.
    pub fn extra(&self) -> &[String] {
        &self.extra
    }

    /// Whether `path` is strictly below one of the roots, component-wise
    /// (`/tmpx` is not below `/tmp`).
    fn contains(&self, path: &[u8]) -> bool {
        self.fixed.iter().chain(&self.extra).any(|root| {
            let mut rest = components(path);
            components(root.as_bytes()).all(|rc| rest.next() == Some(rc)) && rest.next().is_some()
        })
    }
}

/// Textual path rules, applied before any open and again to the path the
/// opened descriptor resolves to. Never touches the filesystem.
#[derive(Clone, Debug)]
pub struct FilePolicy {
    roots: TempRoots,
}

impl FilePolicy {
    /// A policy over the given temp roots.
    pub fn new(roots: TempRoots) -> Self {
        Self { roots }
    }

    /// Accepts or refuses a path a program named.
    ///
    /// Refused: empty, NUL, over 4096 bytes, relative, any `..`, and anything
    /// under `/proc`, `/sys` or `/dev` (`//proc` and `/./proc` count as
    /// `/proc`). `/dev/shm` is open to [`FileMedium::TempFile`] only. A temp
    /// file must lie below a temp root and carry the protocol marker in its
    /// file name.
    pub fn check(&self, medium: FileMedium, path: &[u8]) -> Result<(), PolicyError> {
        if path.is_empty() || path.len() > PATH_MAX || path.contains(&0) {
            return Err(PolicyError::Malformed);
        }
        if path.first() != Some(&b'/') {
            return Err(PolicyError::Relative);
        }
        if components(path).any(|c| c == b"..") {
            return Err(PolicyError::ParentComponent);
        }
        let shm_for_temp = medium == FileMedium::TempFile && below_dev_shm(path);
        if in_blocked_tree(path) && !shm_for_temp {
            return Err(PolicyError::Blocked);
        }
        if medium == FileMedium::TempFile {
            let named = components(path)
                .last()
                .is_some_and(|name| name.windows(TEMP_MARKER.len()).any(|w| w == TEMP_MARKER));
            if !named || !self.roots.contains(path) {
                return Err(PolicyError::NotATempFile);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The read
// ---------------------------------------------------------------------------

/// Bytes read per step; the cancel flag and the length are checked between steps.
const CHUNK: usize = 64 * 1024;

/// Interrupted reads retried before giving up.
const INTERRUPTED_RETRIES: u32 = 8;

/// What a directory entry or open descriptor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A regular file: the only kind ever read.
    Regular,
    /// A named pipe: opening it for read can block, reading it never ends.
    Fifo,
    /// A directory.
    Dir,
    /// A symbolic link (only from `link_meta`).
    Symlink,
    /// A socket, device or anything else.
    Other,
}

/// What the read needs to know about a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    /// What it is.
    pub kind: Kind,
    /// Owning user.
    pub uid: u32,
    /// Length in bytes.
    pub len: u64,
    /// Device and inode: identify the file across a path swap.
    pub dev: u64,
    /// See `dev`.
    pub ino: u64,
}

impl Meta {
    fn of(m: &std::fs::Metadata) -> Self {
        let t = m.file_type();
        let kind = if t.is_file() {
            Kind::Regular
        } else if t.is_dir() {
            Kind::Dir
        } else if t.is_symlink() {
            Kind::Symlink
        } else if std::os::unix::fs::FileTypeExt::is_fifo(&t) {
            Kind::Fifo
        } else {
            Kind::Other
        };
        Self {
            kind,
            uid: m.uid(),
            len: m.len(),
            dev: m.dev(),
            ino: m.ino(),
        }
    }
}

/// An opened file: every question about it goes to the descriptor, never to
/// the path, so a path swapped after the open changes nothing.
pub trait OpenFile {
    /// `fstat` of the descriptor.
    fn meta(&self) -> io::Result<Meta>;
    /// Where the descriptor really points (`/proc/self/fd/N`).
    fn canonical(&self) -> io::Result<PathBuf>;
    /// One positioned read.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
}

/// The one seam between the read and the filesystem; a test double drives
/// races deterministically.
pub trait FileSource {
    /// The descriptor type.
    type File: OpenFile;
    /// Opens read-only with `O_NONBLOCK | O_NOFOLLOW | O_NOCTTY | O_CLOEXEC`:
    /// never blocks on a FIFO and never follows a final symlink.
    fn open(&self, path: &Path) -> io::Result<Self::File>;
    /// `lstat`: for the temp-file unlink guard only.
    fn link_meta(&self, path: &Path) -> io::Result<Meta>;
    /// Removes `path`.
    fn unlink(&self, path: &Path) -> io::Result<()>;
}

/// Bytes read so far, shared with the supervisor: a stalled read stops
/// growing it and the idle deadline fires.
#[derive(Debug, Default)]
pub struct Progress(AtomicU64);

impl Progress {
    /// A counter at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes read so far.
    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    /// Records `n` more bytes read.
    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }
}

/// The real filesystem.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdFiles;

/// A real descriptor.
#[derive(Debug)]
pub struct StdFile(std::fs::File);

impl OpenFile for StdFile {
    fn meta(&self) -> io::Result<Meta> {
        self.0.metadata().map(|m| Meta::of(&m))
    }

    fn canonical(&self) -> io::Result<PathBuf> {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_at(buf, offset)
    }
}

impl FileSource for StdFiles {
    type File = StdFile;

    fn open(&self, path: &Path) -> io::Result<StdFile> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY | libc::O_CLOEXEC)
            .open(path)
            .map(StdFile)
    }

    fn link_meta(&self, path: &Path) -> io::Result<Meta> {
        std::fs::symlink_metadata(path).map(|m| Meta::of(&m))
    }

    fn unlink(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

/// The effective user id the owner check compares against.
pub fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Reads the bytes a program asked for, or fails with the one value that
/// tells it nothing.
///
/// Order: textual policy; open; the descriptor must be a regular file owned
/// by `euid` whose resolved path passes the policy again (it defeats a
/// symlinked directory into `/proc`); offset and size are checked in `u64`
/// against the length and `max_bytes` before any byte is read; the read goes
/// in 64 KiB steps, each checking `cancel` and that the file did not shrink.
/// A `t=t` file is unlinked only after a complete read, and only if the path
/// still names the same device and inode. The job's lease goes back with the
/// bytes.
pub fn read_medium<S: FileSource>(
    job: MediumRead,
    policy: &FilePolicy,
    euid: u32,
    src: &S,
    progress: &Progress,
) -> FileAnswer {
    match read_inner(&job, policy, euid, src, progress) {
        Some(buf) => FileAnswer::Bytes {
            buf,
            lease: job.lease,
        },
        None => FileAnswer::Failed,
    }
}

fn read_inner<S: FileSource>(
    job: &MediumRead,
    policy: &FilePolicy,
    euid: u32,
    src: &S,
    progress: &Progress,
) -> Option<Vec<u8>> {
    if let Err(e) = policy.check(job.medium, &job.path) {
        log::debug!("kitty file medium refused: {e}");
        return None;
    }
    let path = Path::new(std::ffi::OsStr::from_bytes(&job.path));
    let mut file = src.open(path).ok()?;
    let meta = file.meta().ok()?;
    if meta.kind != Kind::Regular || meta.uid != euid {
        return None;
    }
    let resolved = file.canonical().ok()?;
    let resolved = resolved.as_os_str().as_bytes();
    if resolved.ends_with(b" (deleted)") || policy.check(job.medium, resolved).is_err() {
        return None;
    }

    let offset = u64::from(job.offset);
    let rest = meta.len.checked_sub(offset)?;
    let want = match job.size {
        0 => rest,
        size => {
            let size = u64::from(size);
            (size <= rest).then_some(size)?
        }
    };
    if want == 0 || want > u64::from(job.max_bytes) {
        return None;
    }
    let end = offset.checked_add(want)?;
    let want = usize::try_from(want).ok()?;

    let mut buf = Vec::with_capacity(want);
    while buf.len() < want {
        if job.cancel.load(Ordering::Relaxed) {
            return None;
        }
        let at = buf.len();
        let step = (want - at).min(CHUNK);
        buf.resize(at + step, 0);
        let slice = buf.get_mut(at..at + step)?;
        let n = read_step(&mut file, offset + at as u64, slice)?;
        buf.truncate(at + n);
        progress.add(n as u64);
        if file.meta().ok()?.len < end {
            return None;
        }
    }

    if job.medium == FileMedium::TempFile {
        remove_if_same(src, path, &meta);
    }
    Some(buf)
}

/// One non-empty positioned read; end of file, `WouldBlock` and any error are
/// failures (a regular file never legitimately returns the first two early).
fn read_step<F: OpenFile>(file: &mut F, at: u64, buf: &mut [u8]) -> Option<usize> {
    for _ in 0..INTERRUPTED_RETRIES {
        match file.read_at(at, buf) {
            Ok(0) => return None,
            Ok(n) => return Some(n.min(buf.len())),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    None
}

/// Deletes a read temp file when `path` still names the file we opened.
fn remove_if_same<S: FileSource>(src: &S, path: &Path, opened: &Meta) {
    let same = src
        .link_meta(path)
        .is_ok_and(|m| m.kind == Kind::Regular && m.dev == opened.dev && m.ino == opened.ino);
    if same {
        if let Err(e) = src.unlink(path) {
            log::debug!("kitty temp file not removed: {e}");
        }
    }
}
