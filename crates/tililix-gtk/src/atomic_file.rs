//! Whole-file writes that a reader sees as the old content or the new one, never a part:
//! the shipped-file copies, Restore and the first-run `config.toml` use them. The bytes go to
//! a hidden temp file in the target folder (`O_EXCL`, synced), which is then linked or renamed
//! into place, so a symlink at the name is never written through. On a filesystem without hard
//! links (vfat, exFAT, some FUSE and network mounts) `create_new` writes the name itself with
//! `O_EXCL`: still never over anything, but a reader may then see a part.

use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

/// Temp file in `dir`, then `hard_link` to `name` (fails with AlreadyExists if present) and
/// unlink the temp. Never overwrites: a file, folder or symlink that took `name` meanwhile is
/// kept. Where the filesystem has no hard links, `name` is written directly instead (see
/// [`write_exclusive`]). `name` must be one plain file name (else `InvalidInput`).
pub(crate) fn create_new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    create_new_with(dir, name, bytes, &|temp, target| {
        std::fs::hard_link(temp, target)
    })
}

/// Links a written temp file to the target name; injected so a test can refuse hard links.
type Link<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

/// [`create_new`] with the link injected.
fn create_new_with(dir: &Path, name: &str, bytes: &[u8], link: Link) -> io::Result<()> {
    let target = target(dir, name)?;
    let temp = write_temp(dir, name, bytes, None)?;
    let linked = link_or_write(link, &temp, &target, bytes);
    // After a link the temp name is a second name of the new file; after a failure or the
    // direct write, its only one.
    let _ = std::fs::remove_file(&temp);
    linked?;
    sync_dir(dir);
    Ok(())
}

/// Hard-links the written `temp` (holding `bytes`) to a new `target`, failing with
/// AlreadyExists when anything, a symlink included, has the name. Where the filesystem has no
/// hard links, `target` is written directly instead ([`write_exclusive`]). The caller removes
/// `temp`.
pub(crate) fn link_new(temp: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    link_or_write(
        &|temp, target| std::fs::hard_link(temp, target),
        temp,
        target,
        bytes,
    )
}

/// [`link_new`] with the link injected.
fn link_or_write(link: Link, temp: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    match link(temp, target) {
        Err(error) if no_hard_links(&error) => write_exclusive(target, bytes),
        linked => linked,
    }
}

/// Whether `link(2)` failed because the filesystem has no hard links, not because of the
/// name: `EPERM` (vfat, exFAT: the temp file is ours, so no other reason applies),
/// `EOPNOTSUPP` (= `ENOTSUP`) and `ENOSYS` (FUSE and network mounts, e.g. sshfs). `EXDEV` and
/// `EMLINK` are not among them: the temp file shares the folder and has one link, so they
/// point at something else, which is reported.
fn no_hard_links(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EPERM | libc::EOPNOTSUPP | libc::ENOSYS)
    )
}

/// Writes `bytes` to a new `target` with `O_CREAT|O_EXCL`, which refuses any existing name, a
/// dangling symlink included, so nothing is overwritten or written through. Not atomic: a
/// reader may see a part. A failed write removes the partial file, so it is not mistaken for
/// a finished one.
fn write_exclusive(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o666)
        .open(target)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(target);
        return Err(error);
    }
    Ok(())
}

/// Temp file in `dir`, then `rename` over `name`: a symlink there is replaced, never followed.
/// `name` must be one plain file name (else `InvalidInput`).
pub(crate) fn replace(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    replace_with(dir, name, bytes, None)
}

/// [`replace`] with the new file's permission bits set to exactly `mode` (not reduced by the
/// umask), for files whose mode matters: private state, or a copy that keeps the original's.
pub(crate) fn replace_mode(dir: &Path, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
    replace_with(dir, name, bytes, Some(mode))
}

/// The shared body of [`replace`] and [`replace_mode`].
fn replace_with(dir: &Path, name: &str, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    let target = target(dir, name)?;
    let temp = write_temp(dir, name, bytes, mode)?;
    if let Err(error) = std::fs::rename(&temp, &target) {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    sync_dir(dir);
    Ok(())
}

/// `dir/name` when `name` is exactly one normal path component (no `/`, not `.`/`..`, not
/// empty), so a write can never leave `dir`.
fn target(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(part)), None) if part.to_str() == Some(name) => Ok(dir.join(name)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name:?} is not a plain file name"),
        )),
    }
}

/// Writes `bytes` to a new hidden `.<name>.<uuid>.tmp` in `dir` and syncs it. The file's mode
/// is 0666 minus the umask, like any new file, unless `mode` asks for exact bits. On a write
/// failure the temp file is removed.
fn write_temp(dir: &Path, name: &str, bytes: &[u8], mode: Option<u32>) -> io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let temp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode.unwrap_or(0o666))
        .open(&temp)?;
    let written = match mode {
        Some(mode) => file.set_permissions(std::fs::Permissions::from_mode(mode)),
        None => Ok(()),
    }
    .and_then(|()| file.write_all(bytes))
    .and_then(|()| file.sync_all());
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(temp)
}

/// Makes the link or rename durable. Best effort: the data is synced either way.
fn sync_dir(dir: &Path) {
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fresh scratch folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tililix-atomic-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// The names in `dir`, sorted: shows a temp file left behind.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn atomic_file_adversary_create_new_never_overwrites() {
        let dir = scratch("create");
        create_new(&dir, "new.toml", b"x = 1\n").expect("created");
        symlink(dir.join("target.toml"), dir.join("dangling.toml")).expect("symlink");
        std::fs::create_dir(dir.join("folder.toml")).expect("dir");
        for name in ["new.toml", "dangling.toml", "folder.toml"] {
            let error = create_new(&dir, name, b"other").expect_err(name);
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{name}");
        }
        assert_eq!(
            std::fs::read(dir.join("new.toml")).expect("read"),
            b"x = 1\n"
        );
        assert!(
            dir.join("target.toml").symlink_metadata().is_err(),
            "not written through a link"
        );
        assert_eq!(
            names(&dir),
            ["dangling.toml", "folder.toml", "new.toml"],
            "no temp left"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_file_adversary_create_new_without_hard_links_writes_the_name_never_over_it() {
        let dir = scratch("no-links");
        let refused = |_: &Path, _: &Path| Err(io::Error::from_raw_os_error(libc::EPERM));
        create_new_with(&dir, "new.toml", b"x = 1\n", &refused).expect("written directly");
        symlink(dir.join("target.toml"), dir.join("dangling.toml")).expect("symlink");
        std::fs::create_dir(dir.join("folder.toml")).expect("dir");
        for name in ["new.toml", "dangling.toml", "folder.toml"] {
            let error = create_new_with(&dir, name, b"other", &refused).expect_err(name);
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{name}");
        }
        let other = |_: &Path, _: &Path| Err(io::Error::from_raw_os_error(libc::EXDEV));
        let error = create_new_with(&dir, "cross.toml", b"x", &other).expect_err("EXDEV");
        assert_eq!(
            error.raw_os_error(),
            Some(libc::EXDEV),
            "only no-link errors fall back"
        );
        assert_eq!(
            std::fs::read(dir.join("new.toml")).expect("read"),
            b"x = 1\n"
        );
        assert!(
            dir.join("target.toml").symlink_metadata().is_err(),
            "not written through a link"
        );
        assert_eq!(
            names(&dir),
            ["dangling.toml", "folder.toml", "new.toml"],
            "no temp left"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_file_adversary_replace_swaps_a_symlink_never_its_target() {
        let dir = scratch("replace");
        std::fs::write(dir.join("theirs"), "theirs").expect("write");
        symlink(dir.join("theirs"), dir.join("a.toml")).expect("symlink");
        replace(&dir, "a.toml", b"ours").expect("replaced");
        assert!(dir
            .join("a.toml")
            .symlink_metadata()
            .expect("lstat")
            .file_type()
            .is_file());
        assert_eq!(
            std::fs::read_to_string(dir.join("a.toml")).expect("read"),
            "ours"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("theirs")).expect("read"),
            "theirs"
        );
        assert_eq!(names(&dir), ["a.toml", "theirs"], "no temp left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_file_adversary_only_a_plain_file_name_is_accepted() {
        let parent = scratch("names");
        let dir = parent.join("inner");
        std::fs::create_dir(&dir).expect("dir");
        for name in ["", ".", "..", "a/b", "../escape", "/tmp/abs", "x/", "./x"] {
            for result in [create_new(&dir, name, b"x"), replace(&dir, name, b"x")] {
                let error = result.expect_err(name);
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
            }
        }
        assert!(names(&dir).is_empty());
        assert_eq!(names(&parent), ["inner"]);
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[test]
    fn atomic_file_replace_mode_sets_exact_permission_bits_whatever_the_umask() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        replace_mode(&dir, "list", b"one", 0o644).expect("created");
        let mode = |name: &str| {
            std::fs::metadata(dir.join(name))
                .expect("stat")
                .permissions()
                .mode()
                & 0o7777
        };
        assert_eq!(mode("list"), 0o644);
        replace_mode(&dir, "list", b"two", 0o600).expect("replaced");
        assert_eq!(mode("list"), 0o600);
        assert_eq!(std::fs::read(dir.join("list")).expect("read"), b"two");
        std::fs::write(dir.join("theirs"), "theirs").expect("write");
        symlink(dir.join("theirs"), dir.join("linked")).expect("symlink");
        replace_mode(&dir, "linked", b"ours", 0o640).expect("a symlink is replaced");
        assert_eq!(mode("linked"), 0o640);
        assert_eq!(std::fs::read(dir.join("theirs")).expect("read"), b"theirs");
        assert_eq!(names(&dir), ["linked", "list", "theirs"], "no temp left");
        for bad in ["", "..", "a/b"] {
            let error = replace_mode(&dir, bad, b"x", 0o600).expect_err(bad);
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
