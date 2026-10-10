//! Reads custom shader files off the main thread. Shader files are untrusted:
//! each path is opened with `O_PATH` (no read, no device open, never blocks on
//! a FIFO), checked with `fstat`, and only a regular file is reopened for
//! reading through `/proc/self/fd`, so the bytes read are those of the inode
//! checked. A read stops at `MAX_SOURCE_BYTES + 1`; then the text is validated.
#![cfg_attr(not(test), expect(dead_code, reason = "used by the shader registry"))]

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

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
    /// `path` is the canonical path read back from the opened fd.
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

/// Opens, checks, reads and validates one file. A device, FIFO, directory or
/// socket is refused before any read; the read is bounded at
/// `MAX_SOURCE_BYTES + 1`.
fn load_one(
    ops: &dyn FileOps,
    path: &Path,
    interner: &mut Interner,
) -> Result<(PathBuf, Arc<ShaderSource>), LoadError> {
    let fd = ops.open_path(path).map_err(open_error)?;
    let refused = match ops.kind(&fd).map_err(|e| LoadError::Io(e.to_string()))? {
        FileKind::Regular => None,
        FileKind::Fifo => Some("FIFO"),
        FileKind::Device => Some("device"),
        FileKind::Directory => Some("directory"),
        FileKind::Socket => Some("socket"),
        FileKind::Other => Some("special file"),
    };
    if let Some(what) = refused {
        return Err(LoadError::NotRegular(what));
    }
    let file = ops.reopen_read(&fd).map_err(open_error)?;
    let limit = MAX_SOURCE_BYTES as u64 + 1;
    let hint = file.metadata().map_or(0, |m| m.len()).min(limit);
    let mut bytes = Vec::with_capacity(usize::try_from(hint).unwrap_or(0));
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| LoadError::Io(e.to_string()))?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(LoadError::TooLarge);
    }
    let canonical = std::fs::read_link(fd_link(&fd)).unwrap_or_else(|_| path.to_path_buf());
    let source = validate(bytes)?;
    Ok((canonical.clone(), interner.intern(canonical, source)))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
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
}
