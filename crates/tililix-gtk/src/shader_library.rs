//! The shader library folder on disk: listing it, creating it, and importing a file into it.
//! Names and their rules live in `tililix_core::profile`; this module only does the I/O.
//! Listing uses `read_dir` and `stat` (which never opens a file); an import reads its source
//! with the shader loader's rules and writes through a temp file renamed into place.

use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use tililix_core::profile::{
    check_shader_name, library_names, shader_library_dir, ShaderPathError, SHADER_SUFFIX,
};
use tililix_i18n::{gettext_in, gettext_in_f, Lang};

use std::collections::HashMap;

use tililix_render::shader::header::{header_sentence, HEADER_READ_BYTES};
use tililix_render::text::display_safe;

use crate::shader_loader::{
    open_stamped, read_prefix_of, read_regular, FileOps, FileStamp, LoadError, SystemFileOps,
};

/// The library folder: `$XDG_CONFIG_HOME/tililix/shaders`.
pub(crate) fn library_dir() -> PathBuf {
    shader_library_dir(&crate::config_watcher::config_dir())
}

/// The library's names, and a warning to log when part of it could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Listing {
    pub(crate) names: Vec<String>,
    pub(crate) warning: Option<String>,
}

/// The names in `dir`, read flat. A missing folder is an empty library; an unreadable one is
/// empty with a warning. Symlinks count when `stat` (which never opens) says their target is
/// a regular file, so a symlink to a device or a FIFO is not offered.
pub(crate) fn list(dir: &Path) -> Listing {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Listing::default(),
        Err(error) => {
            return Listing {
                names: Vec::new(),
                warning: Some(format!("cannot read the shader library: {error}")),
            }
        }
    };
    let files = entries.filter_map(Result::ok).filter_map(|entry| {
        let kind = entry.file_type().ok()?;
        let regular = kind.is_file()
            || (kind.is_symlink() && std::fs::metadata(entry.path()).is_ok_and(|m| m.is_file()));
        regular.then(|| entry.file_name())
    });
    let (names, skipped) = library_names(files);
    let warning = (skipped > 0).then(|| {
        format!(
            "skipped {skipped} shader file(s) in the library whose name is not UTF-8 or \
             starts with ~"
        )
    });
    Listing { names, warning }
}

/// Creates the library folder and its parents (`0755`) when missing.
pub(crate) fn ensure_dir(dir: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(dir)
}

/// Why an import wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ImportError {
    NotUtf8Name,
    BadName(#[from] ShaderPathError),
    Load(#[from] LoadError),
    /// The library already holds this name; the caller asks before replacing it.
    Exists(String),
    /// The copy task ended without an answer.
    Interrupted,
    /// System text, shown without control or format characters.
    Io(String),
}

impl ImportError {
    /// Why nothing was imported, after "Import failed: ", in `lang`.
    pub(crate) fn message(&self, lang: Lang) -> String {
        match self {
            // Translators: [error] Preferences › Shaders › Import note. Follows “Import failed: ”. The chosen file's name is not valid text.
            Self::NotUtf8Name => gettext_in(lang, "its file name is not UTF-8"),
            Self::BadName(e) => e.message(lang),
            Self::Load(e) => e.message(lang),
            Self::Exists(name) => gettext_in_f(
                lang,
                // Translators: [error] Preferences › Shaders › Import note. Follows “Import failed: ”. {name}: the shader's name, e.g. `crt`.
                "the library already has a shader named {name}",
                &[("name", &crate::bidi::user_text_in(lang, name))],
            ),
            // Translators: [error] Preferences › Shaders › Import note. Follows “Import failed: ”. The copy stopped before it finished.
            Self::Interrupted => gettext_in(lang, "the import stopped unexpectedly"),
            Self::Io(text) => display_safe(text),
        }
    }
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Lang::English))
    }
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Imported {
    Copied(String),
    /// The chosen file already is that library file: nothing copied.
    AlreadyThere(String),
}

/// The name `source` gets in the library: its file name without control or format characters
/// other than joiners ([`display_safe`]) and without `.glsl` (the whole file name when it lacks
/// one, `.glsl` then being added), under the name rules. Cleaned here once, so the library file, the notes, the
/// replace dialog and the log all get the same safe name.
pub(crate) fn import_name(source: &Path) -> Result<String, ImportError> {
    let file_name = source.file_name().unwrap_or_default();
    let text = display_safe(file_name.to_str().ok_or(ImportError::NotUtf8Name)?);
    let text = text.as_str();
    if text.starts_with('.') {
        // A hidden file, `.glsl` itself included.
        return Err(ShaderPathError::HiddenName.into());
    }
    let name = text.strip_suffix(SHADER_SUFFIX).unwrap_or(text);
    check_shader_name(name)?;
    Ok(name.to_owned())
}

/// Why a folder (the shader library, or the themes or shaders folder) was not opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OpenFolderError {
    /// The configured folder is relative: `xdg-open` could read it as an option.
    NotAbsolute(PathBuf),
    /// System text, shown without control or format characters.
    Io(String),
}

impl OpenFolderError {
    /// Why, after "Could not open the folder: ", in `lang`.
    pub(crate) fn message(&self, lang: Lang) -> String {
        match self {
            Self::NotAbsolute(dir) => gettext_in_f(
                lang,
                // Translators: [error] Preferences › Shaders note, General › Themes and Shaders toast, and first-run setup. Follows “Could not open the folder: ”. {folder}: the folder, e.g. `shaders`.
                "the folder {folder} is not an absolute path",
                &[(
                    "folder",
                    &crate::bidi::user_text_in(lang, &dir.display().to_string()),
                )],
            ),
            Self::Io(text) => display_safe(text),
        }
    }
}

impl std::fmt::Display for OpenFolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Lang::English))
    }
}

/// `dir` when it may be handed to `xdg-open`: an absolute path, which can never start with
/// `-` and be read as an option. The refusal names no particular folder: the Shader Library
/// and the themes and shaders rows all show it.
pub(crate) fn openable_folder(dir: &Path) -> Result<&Path, OpenFolderError> {
    if dir.is_absolute() {
        Ok(dir)
    } else {
        Err(OpenFolderError::NotAbsolute(dir.to_path_buf()))
    }
}

/// Descriptions already read, by path, with the stamp of the file they were read from.
pub(crate) type DescriptionCache = HashMap<PathBuf, (FileStamp, Option<String>)>;

/// The description of the shader file at `path` (`header::header_sentence`, not capped: the
/// caller caps it once it has dropped the row's title), or `None`. `stat` (which never opens) skips anything but a regular file; the first 8 KiB are
/// then read with the loader's rules, so a file swapped for a device or FIFO meanwhile is
/// still refused unread. Cached per path while the file's stamp (device, inode, change and
/// modification times, size, from `fstat` on the `O_PATH` fd) holds, so a file replaced in
/// place or a re-pointed symlink is read again. The cache is locked only to look up and to
/// store, never across file I/O. Blocking I/O: call it off the main thread.
pub(crate) fn describe_with(
    ops: &dyn FileOps,
    cache: &Mutex<DescriptionCache>,
    path: &Path,
) -> Option<String> {
    let lock = || cache.lock().unwrap_or_else(PoisonError::into_inner);
    std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let (fd, stamp) = open_stamped(ops, path).ok()?;
    let hit = lock()
        .get(path)
        .filter(|(cached, _)| *cached == stamp)
        .map(|(_, description)| description.clone());
    if let Some(description) = hit {
        return description;
    }
    let description = read_prefix_of(ops, &fd, HEADER_READ_BYTES)
        .ok()
        .and_then(|bytes| header_sentence(&bytes));
    lock().insert(path.to_path_buf(), (stamp, description.clone()));
    description
}

/// Descriptions read by this process, shared by every editor.
static DESCRIPTIONS: std::sync::LazyLock<Mutex<DescriptionCache>> =
    std::sync::LazyLock::new(Default::default);

/// [`describe_with`] for each of `paths`, through the real syscalls and the shared cache.
/// Blocking I/O: call it off the main thread.
pub(crate) fn describe(paths: &[PathBuf]) -> Vec<Option<String>> {
    paths
        .iter()
        .map(|path| describe_with(&SystemFileOps, &DESCRIPTIONS, path))
        .collect()
}

/// The first sentence of each of `paths`' leading comment ([`header_sentence`], not capped),
/// for the first-run setup's rows; `None` where the file is not a regular one or says
/// nothing. Read with [`describe_with`]'s rules (stat first, no device ever opened) but not
/// cached: the setup reads once. Blocking I/O: call it off the main thread.
pub(crate) fn describe_sentences(paths: &[PathBuf]) -> Vec<Option<String>> {
    paths
        .iter()
        .map(|path| {
            std::fs::metadata(path)
                .ok()
                .filter(std::fs::Metadata::is_file)?;
            let (fd, _) = open_stamped(&SystemFileOps, path).ok()?;
            read_prefix_of(&SystemFileOps, &fd, HEADER_READ_BYTES)
                .ok()
                .and_then(|bytes| header_sentence(&bytes))
        })
        .collect()
}

/// Tells temp files of concurrent imports apart.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Copies `source` into `dir` as `<name>.glsl`, creating `dir`. The source is read with the
/// loader's rules (regular files only, ≤ 4 MiB, no device ever read). An existing name is
/// `Exists` unless `replace`, including one created while the copy was written; the copy
/// goes to a hidden temp file (`O_EXCL`) then is put in place by [`publish`], never written
/// through a symlink. Blocking I/O: call it off the main thread.
pub(crate) fn import(source: &Path, dir: &Path, replace: bool) -> Result<Imported, ImportError> {
    import_with(source, dir, replace, |_| {})
}

/// [`import`] with `before_publish` run on the destination once the temp file is written,
/// just before it is put in place: the seam a test uses to create the name meanwhile.
fn import_with(
    source: &Path,
    dir: &Path,
    replace: bool,
    before_publish: impl FnOnce(&Path),
) -> Result<Imported, ImportError> {
    let name = import_name(source)?;
    let (canonical, bytes) = read_regular(&SystemFileOps, source)?;
    let io = |error: io::Error| ImportError::Io(error.to_string());
    ensure_dir(dir).map_err(io)?;
    let dest = dir.join(format!("{name}{SHADER_SUFFIX}"));
    if std::fs::canonicalize(&dest).is_ok_and(|existing| existing == canonical) {
        return Ok(Imported::AlreadyThere(name));
    }
    if !replace && dest.symlink_metadata().is_ok() {
        return Err(ImportError::Exists(name));
    }
    let temp = dir.join(format!(
        ".tililix-import-{}-{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_CLOEXEC)
        .open(&temp)
        .and_then(|mut file| {
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .and_then(|()| {
            before_publish(&dest);
            publish(&temp, &dest, &bytes, replace)
        });
    // After a link (or a failure) the temp name is left over; after a rename it is gone.
    let _ = std::fs::remove_file(&temp);
    match written {
        Ok(()) => Ok(Imported::Copied(name)),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(ImportError::Exists(name))
        }
        Err(error) => Err(io(error)),
    }
}

/// Puts the written `temp` file (holding `bytes`) in place at `dest`. Without `replace` it is
/// hard-linked, which fails atomically (`EEXIST`) when anything, a symlink included, took the
/// name since the check, or written with `O_EXCL` where hard links are refused
/// ([`crate::atomic_file::link_new`]); with `replace` it is renamed over whatever is there (a
/// symlink is replaced, never written through).
fn publish(temp: &Path, dest: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    if replace {
        std::fs::rename(temp, dest)
    } else {
        crate::atomic_file::link_new(temp, dest, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_errors_nest_their_causes() {
        let bad = ImportError::BadName(ShaderPathError::HiddenName);
        assert_eq!(
            bad.message(tililix_i18n::Lang::English),
            "a shader name cannot start with `.`"
        );
        assert_eq!(
            ImportError::Interrupted.to_string(),
            "the import stopped unexpectedly"
        );
    }
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{symlink, PermissionsExt};

    use tililix_render::shader::source::MAX_SOURCE_BYTES;

    const SHADER: &str = "void mainImage(out vec4 c, in vec2 p) { c = vec4(1.0); }\n";

    /// A fresh scratch directory for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tililix-shader-library-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// Makes a FIFO at `path`.
    fn fifo(path: &Path) {
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("run mkfifo");
        assert!(made.success(), "mkfifo failed");
    }

    #[test]
    fn the_library_is_the_shaders_folder_of_the_config_dir() {
        assert_eq!(
            library_dir(),
            crate::config_watcher::config_dir().join("shaders")
        );
    }

    /// Only regular `*.glsl` files (or symlinks `stat` says are one) are listed; a FIFO, a
    /// device symlink, a dangling symlink, a folder, hidden and non-UTF-8 names are not.
    #[test]
    fn shader_library_adversary_listing_keeps_regular_glsl_files_only() {
        let dir = scratch("list");
        let outside = scratch("list-outside");
        for name in [
            "crt.glsl",
            "CRT.glsl",
            "crt.v2.glsl",
            ".hidden.glsl",
            "notes.txt",
        ] {
            std::fs::write(dir.join(name), SHADER).expect("write");
        }
        std::fs::write(outside.join("real.glsl"), SHADER).expect("write");
        symlink(outside.join("real.glsl"), dir.join("linked.glsl")).expect("symlink");
        symlink("/dev/zero", dir.join("zero.glsl")).expect("symlink");
        symlink(dir.join("missing.glsl"), dir.join("dangling.glsl")).expect("symlink");
        std::fs::create_dir(dir.join("sub.glsl")).expect("subfolder");
        std::fs::write(dir.join("sub.glsl/inner.glsl"), SHADER).expect("write");
        fifo(&dir.join("pipe.glsl"));
        std::fs::write(dir.join(OsStr::from_bytes(b"\xffbad.glsl")), SHADER).expect("write");
        std::fs::write(dir.join("~home.glsl"), SHADER).expect("write");

        let listing = list(&dir);
        assert_eq!(listing.names, ["CRT", "crt", "crt.v2", "linked"]);
        let warning = listing
            .warning
            .expect("the non-UTF-8 and ~ names are reported");
        assert!(warning.contains('2'), "{warning}");
        assert!(!warning.contains("home"), "never echoes a name: {warning}");
        assert!(
            !warning.contains('\u{fffd}'),
            "never echoes the bytes: {warning}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// A missing folder is an empty library without a warning; a symlinked folder is
    /// followed; an unreadable one is empty with a warning.
    #[test]
    fn shader_library_folder_missing_symlinked_or_unreadable() {
        let root = scratch("folder");
        assert_eq!(list(&root.join("absent")), Listing::default());

        let real = root.join("real");
        std::fs::create_dir(&real).expect("dir");
        std::fs::write(real.join("vhs.glsl"), SHADER).expect("write");
        symlink(&real, root.join("linked")).expect("symlink");
        assert_eq!(list(&root.join("linked")).names, ["vhs"]);

        let file = root.join("plain");
        std::fs::write(&file, "x").expect("write");
        let listing = list(&file);
        assert!(listing.names.is_empty());
        assert!(listing.warning.is_some(), "not a folder: warned");

        // Root reads anything: the check only means something for a normal user.
        let locked = root.join("locked");
        std::fs::create_dir(&locked).expect("dir");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::read_dir(&locked).is_err() {
            let listing = list(&locked);
            assert!(listing.names.is_empty());
            assert!(listing.warning.is_some(), "unreadable: warned");
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A library symlink to `/dev/zero`, named by hand, is refused by the loader unread.
    #[test]
    fn shader_library_adversary_a_device_symlink_is_refused_by_the_loader() {
        let config = scratch("zero");
        let dir = tililix_core::profile::shader_library_dir(&config);
        ensure_dir(&dir).expect("create the library");
        symlink("/dev/zero", dir.join("zero.glsl")).expect("symlink");
        let path = tililix_core::profile::resolve_shader_path("zero", None, &config)
            .expect("a valid name");
        assert_eq!(path, dir.join("zero.glsl"));
        assert_eq!(
            crate::shader_loader::read_regular(&crate::shader_loader::SystemFileOps, &path)
                .map(|_| ()),
            Err(LoadError::NotRegular("device"))
        );
        assert!(list(&dir).names.is_empty(), "not listed either");
        let _ = std::fs::remove_dir_all(&config);
    }

    /// Adversary: only an absolute folder reaches `xdg-open`, so its argument can never start
    /// with `-` and be read as an option.
    #[test]
    fn shader_library_adversary_only_an_absolute_folder_is_opened() {
        let ok = Path::new("/h/ann/.config/tililix/shaders");
        assert_eq!(openable_folder(ok), Ok(ok));
        for relative in ["-n/tililix/shaders", "--help", "shaders", ""] {
            let refused = openable_folder(Path::new(relative));
            assert!(refused.is_err(), "{relative:?}");
            let reason = refused.unwrap_err().to_string();
            assert!(reason.contains("not an absolute path"), "{relative:?}");
            assert!(
                !reason.contains("shader library"),
                "names no particular folder: {reason}"
            );
        }
    }

    /// The real syscalls, counting opens and read reopens.
    #[derive(Default)]
    struct CountingOps {
        opened: std::sync::atomic::AtomicUsize,
        reopened: std::sync::atomic::AtomicUsize,
        /// Replaces `fstat`'s answer, to stand for a file swapped after the `stat`.
        forced: Option<crate::shader_loader::FileKind>,
    }

    impl FileOps for CountingOps {
        /// Counts, then opens for real.
        fn open_path(&self, path: &Path) -> io::Result<std::os::fd::OwnedFd> {
            self.opened.fetch_add(1, Ordering::SeqCst);
            SystemFileOps.open_path(path)
        }
        /// The forced kind, else the real `fstat`.
        fn kind(&self, fd: &std::os::fd::OwnedFd) -> io::Result<crate::shader_loader::FileKind> {
            self.forced.map_or_else(|| SystemFileOps.kind(fd), Ok)
        }
        /// Counts, then reopens for real.
        fn reopen_read(&self, fd: &std::os::fd::OwnedFd) -> io::Result<std::fs::File> {
            self.reopened.fetch_add(1, Ordering::SeqCst);
            SystemFileOps.reopen_read(fd)
        }
    }

    /// A described file gives its comment; special files are skipped from their `stat`
    /// (never opened); an unchanged file is read once; a changed one again.
    #[test]
    fn shader_library_adversary_descriptions_never_open_special_files() {
        let dir = scratch("describe");
        let crt = dir.join("crt.glsl");
        std::fs::write(&crt, "// Old screen glow\nvoid mainImage() {}\n").expect("write");
        let bare = dir.join("bare.glsl");
        std::fs::write(&bare, SHADER).expect("write");
        fifo(&dir.join("pipe.glsl"));
        symlink("/dev/zero", dir.join("zero.glsl")).expect("symlink");
        std::fs::create_dir(dir.join("sub.glsl")).expect("dir");

        let ops = CountingOps::default();
        let cache = std::sync::Mutex::new(DescriptionCache::new());
        let start = std::time::Instant::now();
        for special in ["pipe.glsl", "zero.glsl", "sub.glsl", "missing.glsl"] {
            assert_eq!(
                describe_with(&ops, &cache, &dir.join(special)),
                None,
                "{special}"
            );
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "nothing blocked"
        );
        assert_eq!(
            ops.opened.load(Ordering::SeqCst),
            0,
            "special files are never opened"
        );

        assert_eq!(
            describe_with(&ops, &cache, &crt),
            Some("Old screen glow".into())
        );
        assert_eq!(describe_with(&ops, &cache, &bare), None, "no comment");
        assert_eq!(ops.reopened.load(Ordering::SeqCst), 2);
        assert_eq!(
            describe_with(&ops, &cache, &crt),
            Some("Old screen glow".into())
        );
        assert_eq!(
            ops.reopened.load(Ordering::SeqCst),
            2,
            "cached while unchanged"
        );
        std::fs::write(&crt, "// A new description, longer\n").expect("rewrite");
        assert_eq!(
            describe_with(&ops, &cache, &crt),
            Some("A new description, longer".into())
        );
        assert_eq!(
            ops.reopened.load(Ordering::SeqCst),
            3,
            "read again once changed"
        );

        // A regular file at stat time that is something else once opened is still refused
        // before any read.
        let swapped = CountingOps {
            forced: Some(crate::shader_loader::FileKind::Device),
            ..CountingOps::default()
        };
        assert_eq!(
            describe_with(
                &swapped,
                &std::sync::Mutex::new(DescriptionCache::new()),
                &crt
            ),
            None
        );
        assert_eq!(swapped.reopened.load(Ordering::SeqCst), 0, "never read");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Adversary: a file replaced in place, or a symlink re-pointed, with the same size and
    /// modification time is read again, not served from the cache.
    #[test]
    fn shader_library_adversary_a_replaced_file_is_described_afresh() {
        let dir = scratch("replaced");
        let crt = dir.join("crt.glsl");
        let when =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let write = |path: &Path, text: &str| {
            std::fs::write(path, text).expect("write");
            std::fs::File::options()
                .write(true)
                .open(path)
                .and_then(|f| f.set_modified(when))
                .expect("set mtime");
        };
        write(&crt, "// first take\n");
        let cache = std::sync::Mutex::new(DescriptionCache::new());
        assert_eq!(
            describe_with(&SystemFileOps, &cache, &crt),
            Some("first take".into())
        );
        let other = dir.join("other.glsl");
        write(&other, "// other take\n");
        std::fs::rename(&other, &crt).expect("replace in place");
        assert_eq!(
            describe_with(&SystemFileOps, &cache, &crt),
            Some("other take".into()),
            "same size and mtime, another inode"
        );

        let a = dir.join("a.glsl");
        let b = dir.join("b.glsl");
        write(&a, "// from a\n");
        write(&b, "// from b\n");
        let link = dir.join("link.glsl");
        symlink(&a, &link).expect("symlink");
        assert_eq!(
            describe_with(&SystemFileOps, &cache, &link),
            Some("from a".into())
        );
        std::fs::remove_file(&link).expect("unlink");
        symlink(&b, &link).expect("re-point");
        assert_eq!(
            describe_with(&SystemFileOps, &cache, &link),
            Some("from b".into()),
            "the link now names another file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Checks, while reading, that the description cache is free.
    struct LockProbe {
        cache: std::sync::Arc<std::sync::Mutex<DescriptionCache>>,
        reads: std::sync::atomic::AtomicUsize,
        free: std::sync::atomic::AtomicBool,
    }

    impl FileOps for LockProbe {
        /// Opens for real.
        fn open_path(&self, path: &Path) -> io::Result<std::os::fd::OwnedFd> {
            SystemFileOps.open_path(path)
        }
        /// The real `fstat`.
        fn kind(&self, fd: &std::os::fd::OwnedFd) -> io::Result<crate::shader_loader::FileKind> {
            SystemFileOps.kind(fd)
        }
        /// Records whether the cache could be locked during the read.
        fn reopen_read(&self, fd: &std::os::fd::OwnedFd) -> io::Result<std::fs::File> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.cache.try_lock().is_err() {
                self.free.store(false, Ordering::SeqCst);
            }
            SystemFileOps.reopen_read(fd)
        }
    }

    /// The shared cache is never held across file I/O, so one slow file cannot stall every
    /// other editor's descriptions.
    #[test]
    fn the_description_cache_is_free_while_a_file_is_read() {
        let dir = scratch("lock");
        let crt = dir.join("crt.glsl");
        std::fs::write(&crt, "// glow\n").expect("write");
        let cache = std::sync::Arc::new(std::sync::Mutex::new(DescriptionCache::new()));
        let probe = LockProbe {
            cache: std::sync::Arc::clone(&cache),
            reads: std::sync::atomic::AtomicUsize::new(0),
            free: std::sync::atomic::AtomicBool::new(true),
        };
        assert_eq!(describe_with(&probe, &cache, &crt), Some("glow".into()));
        assert_eq!(probe.reads.load(Ordering::SeqCst), 1);
        assert!(
            probe.free.load(Ordering::SeqCst),
            "the cache was locked during the read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only the first 8 KiB are read.
    #[test]
    fn a_description_read_stops_at_eight_kib() {
        let dir = scratch("prefix");
        let big = dir.join("big.glsl");
        let mut text = vec![b' '; 3 * tililix_render::shader::header::HEADER_READ_BYTES];
        text.extend_from_slice(b"// too late\n");
        std::fs::write(&big, &text).expect("write");
        let (fd, _) = open_stamped(&SystemFileOps, &big).expect("a regular file");
        let bytes = read_prefix_of(
            &SystemFileOps,
            &fd,
            tililix_render::shader::header::HEADER_READ_BYTES,
        )
        .expect("read");
        assert_eq!(
            bytes.len(),
            tililix_render::shader::header::HEADER_READ_BYTES
        );
        assert_eq!(
            describe_with(
                &SystemFileOps,
                &std::sync::Mutex::new(DescriptionCache::new()),
                &big
            ),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_dir_creates_the_folder_and_its_parents() {
        let root = scratch("ensure");
        let dir = root.join("a/b/shaders");
        ensure_dir(&dir).expect("created");
        assert!(dir.is_dir());
        ensure_dir(&dir).expect("idempotent");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Adversary: the imported name follows the name rules; `.glsl` is added when missing.
    #[test]
    fn shader_library_adversary_import_names() {
        let name = |p: &str| import_name(Path::new(p));
        assert_eq!(name("/x/crt.glsl"), Ok("crt".into()));
        assert_eq!(name("/x/x.glsl.glsl"), Ok("x.glsl".into()));
        assert_eq!(name("/x/foo.frag"), Ok("foo.frag".into()));
        assert_eq!(
            name("/x/~crt.glsl"),
            Err(ImportError::BadName(ShaderPathError::TildeName))
        );
        assert_eq!(
            name("/x/.hidden.glsl"),
            Err(ImportError::BadName(ShaderPathError::HiddenName))
        );
        assert_eq!(
            name("/x/.glsl"),
            Err(ImportError::BadName(ShaderPathError::HiddenName))
        );
        assert_eq!(
            name(&format!("/x/{}.glsl", "n".repeat(300))),
            Err(ImportError::BadName(ShaderPathError::NameTooLong))
        );
        assert_eq!(
            name(&format!("/x/{}", "n".repeat(251))),
            Err(ImportError::BadName(ShaderPathError::NameTooLong)),
            "no .glsl: the whole name must fit with it"
        );
        assert_eq!(
            import_name(Path::new(OsStr::from_bytes(b"/x/\xff.glsl"))),
            Err(ImportError::NotUtf8Name)
        );
        assert_eq!(name("/"), Err(ImportError::BadName(ShaderPathError::Empty)));
    }

    /// Adversary: the name loses its control and format characters before the rules and every
    /// consumer (the library file, notes, the replace dialog, the log) see it.
    #[test]
    fn shader_library_adversary_import_names_are_display_safe() {
        let name = |p: &str| import_name(Path::new(p));
        assert_eq!(
            name("/x/a\u{202E}b\u{2069}c\u{1b}[31md\u{9b}e\u{200B}.glsl"),
            Ok("abc[31mde".into())
        );
        assert_eq!(
            name("/x/\u{200B}.hidden.glsl"),
            Err(ImportError::BadName(ShaderPathError::HiddenName)),
            "an invisible first character cannot hide a dot file"
        );
        assert_eq!(
            name("/x/\u{202E}\u{7}"),
            Err(ImportError::BadName(ShaderPathError::Empty))
        );
        let exists = ImportError::Exists("crt".into()).message(Lang::English);
        assert_eq!(exists, "the library already has a shader named crt");
    }

    /// A name that appears between the existence check and the publish is never overwritten
    /// without the user's say: the import reports `Exists`, the newcomer stays, no temp file
    /// is left. With `replace`, the copy wins.
    #[test]
    fn shader_library_adversary_a_name_created_during_import_is_not_overwritten() {
        let root = scratch("race");
        let lib = root.join("shaders");
        let crt = root.join("crt.glsl");
        std::fs::write(&crt, SHADER).expect("write");
        let racer = |dest: &Path| std::fs::write(dest, "// theirs\n").expect("racer writes");
        assert_eq!(
            import_with(&crt, &lib, false, racer),
            Err(ImportError::Exists("crt".into()))
        );
        assert_eq!(
            std::fs::read_to_string(lib.join("crt.glsl")).expect("there"),
            "// theirs\n"
        );
        assert_eq!(
            import_with(&crt, &lib, true, |_| {}),
            Ok(Imported::Copied("crt".into()))
        );
        assert_eq!(
            std::fs::read_to_string(lib.join("crt.glsl")).expect("there"),
            SHADER
        );
        let left: Vec<_> = std::fs::read_dir(&lib)
            .expect("lib")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert_eq!(left, ["crt.glsl"], "no temp file left behind");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A file without `.glsl` is accepted and gains it: `foo.frag` is stored as
    /// `foo.frag.glsl`, listed as `foo.frag`, and the entry `foo.frag` names it.
    #[test]
    fn importing_a_file_without_the_glsl_extension_adds_it() {
        let root = scratch("frag");
        let config = root.join("config");
        let lib = tililix_core::profile::shader_library_dir(&config);
        let frag = root.join("foo.frag");
        std::fs::write(&frag, SHADER).expect("write");
        assert_eq!(
            import(&frag, &lib, false),
            Ok(Imported::Copied("foo.frag".into()))
        );
        assert!(lib.join("foo.frag.glsl").is_file());
        assert_eq!(list(&lib).names, ["foo.frag"]);
        assert_eq!(
            tililix_core::profile::resolve_shader_path("foo.frag", None, &config),
            Ok(lib.join("foo.frag.glsl"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Import copies into the library (creating it), refuses what the loader refuses, asks
    /// before replacing, and replaces a symlink rather than writing through it.
    #[test]
    fn shader_library_adversary_import() {
        let root = scratch("import");
        let lib = root.join("config/shaders");
        let src = root.join("src");
        std::fs::create_dir(&src).expect("dir");
        let crt = src.join("crt.glsl");
        std::fs::write(&crt, SHADER).expect("write");

        assert_eq!(
            import(&crt, &lib, false),
            Ok(Imported::Copied("crt".into()))
        );
        assert_eq!(
            std::fs::read_to_string(lib.join("crt.glsl")).expect("copied"),
            SHADER
        );
        assert_eq!(list(&lib).names, ["crt"]);

        std::fs::write(&crt, "// v2\n").expect("write");
        assert_eq!(
            import(&crt, &lib, false),
            Err(ImportError::Exists("crt".into()))
        );
        assert_eq!(
            std::fs::read_to_string(lib.join("crt.glsl")).expect("kept"),
            SHADER,
            "nothing written before the user agrees"
        );
        assert_eq!(import(&crt, &lib, true), Ok(Imported::Copied("crt".into())));
        assert_eq!(
            std::fs::read_to_string(lib.join("crt.glsl")).expect("replaced"),
            "// v2\n"
        );

        assert_eq!(
            import(&lib.join("crt.glsl"), &lib, false),
            Ok(Imported::AlreadyThere("crt".into())),
            "a library file imported again"
        );

        // A destination symlink is replaced, its target left alone.
        let victim = root.join("victim.txt");
        std::fs::write(&victim, "keep me").expect("write");
        symlink(&victim, lib.join("vhs.glsl")).expect("symlink");
        let vhs = src.join("vhs.glsl");
        std::fs::write(&vhs, SHADER).expect("write");
        assert_eq!(
            import(&vhs, &lib, false),
            Err(ImportError::Exists("vhs".into()))
        );
        assert_eq!(import(&vhs, &lib, true), Ok(Imported::Copied("vhs".into())));
        assert_eq!(std::fs::read_to_string(&victim).expect("victim"), "keep me");
        assert!(!lib
            .join("vhs.glsl")
            .symlink_metadata()
            .expect("there")
            .file_type()
            .is_symlink());

        // The loader's file rules.
        let pipe = src.join("pipe.glsl");
        fifo(&pipe);
        assert_eq!(
            import(&pipe, &lib, false),
            Err(ImportError::Load(LoadError::NotRegular("FIFO")))
        );
        let zero = src.join("zero.glsl");
        symlink("/dev/zero", &zero).expect("symlink");
        assert_eq!(
            import(&zero, &lib, false),
            Err(ImportError::Load(LoadError::NotRegular("device")))
        );
        let big = src.join("big.glsl");
        std::fs::write(&big, vec![b' '; MAX_SOURCE_BYTES + 1]).expect("write");
        assert_eq!(
            import(&big, &lib, false),
            Err(ImportError::Load(LoadError::TooLarge))
        );
        let hidden = src.join(".hidden.glsl");
        std::fs::write(&hidden, SHADER).expect("write");
        assert_eq!(
            import(&hidden, &lib, false),
            Err(ImportError::BadName(ShaderPathError::HiddenName))
        );
        assert_eq!(
            import(&src.join("absent.glsl"), &lib, false),
            Err(ImportError::Load(LoadError::NotFound))
        );

        let mut left: Vec<String> = std::fs::read_dir(&lib)
            .expect("lib")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["crt.glsl", "vhs.glsl"], "no temp file left behind");
        let _ = std::fs::remove_dir_all(&root);
    }
}
