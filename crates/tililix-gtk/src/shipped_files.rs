//! Tililix's themes and shaders in the user's folders: the first copy into a missing folder,
//! and the launch update that replaces untouched older copies. A file is judged by its content
//! alone (`tililix_core::shipped`). Nothing records what was written, so a file the user
//! deleted stays deleted and a file the user edited is never touched.

use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use tililix_core::profile::shader_library_dir;
use tililix_core::shipped::{fingerprint, judge, shipped_items, ShippedItem, ShippedKind, Verdict};
use tililix_core::theme_library::MAX_THEME_BYTES;
use tililix_render::shader::source::MAX_SOURCE_BYTES;

use crate::shader_loader::{read_regular, FileOps, LoadError, NoFollowFileOps};

/// The two folders, in the order they are handled.
const KINDS: [ShippedKind; 2] = [ShippedKind::Theme, ShippedKind::Shader];

/// Primary GUI process only, before the first window: fill a missing `themes/` or
/// `shaders/`, then the launch update. Errors are logged, never fatal. Blocking I/O on
/// about fifty small files.
pub(crate) fn run_at_launch(config_dir: &Path) {
    run_with(&NoFollowFileOps, config_dir);
}

/// [`run_at_launch`] reading files through `ops`: the seam the tests record opens with.
/// A folder just filled is not updated: its files are current by construction.
fn run_with(ops: &dyn FileOps, config_dir: &Path) {
    for kind in KINDS {
        let dir = kind_dir(config_dir, kind);
        match folder_state(&dir) {
            FolderState::Folder => update(ops, &dir, kind),
            FolderState::Missing => {
                if let Err(error) = first_copy(config_dir, &dir, kind) {
                    log::warn!("could not create {}: {error}", dir.display());
                }
            }
            FolderState::NotAFolder => {
                log::warn!(
                    "{} is not a folder; its shipped files are left alone",
                    dir.display()
                );
            }
            FolderState::Unreadable(error) => log::warn!("cannot check {}: {error}", dir.display()),
        }
    }
}

/// What is at a kind's folder path, judged once for the whole folder.
#[derive(Debug)]
enum FolderState {
    /// Nothing, not even a dangling link: the first copy fills it.
    Missing,
    /// A folder, or a symlink to one (the readers follow it too).
    Folder,
    /// A file, a dangling link or anything else: never filled, never updated.
    NotAFolder,
    Unreadable(io::Error),
}

/// `lstat` for absence (a dangling link is not absent), then `stat` for a folder.
fn folder_state(dir: &Path) -> FolderState {
    match dir.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => FolderState::Missing,
        Err(error) => FolderState::Unreadable(error),
        Ok(_) if dir.is_dir() => FolderState::Folder,
        Ok(_) => FolderState::NotAFolder,
    }
}

/// `themes/` or `shaders/` under `config_dir`: the folders the theme reader and the shader
/// library read.
fn kind_dir(config_dir: &Path, kind: ShippedKind) -> PathBuf {
    match kind {
        ShippedKind::Theme => config_dir.join("themes"),
        ShippedKind::Shader => shader_library_dir(config_dir),
    }
}

/// The shipped items of `kind`.
fn items_of(kind: ShippedKind) -> impl Iterator<Item = &'static ShippedItem> {
    shipped_items().iter().filter(move |item| item.kind == kind)
}

/// `<slug>.<extension>`.
fn file_name(item: &ShippedItem) -> String {
    format!("{}.{}", item.slug, item.kind.extension())
}

/// Writes every item of `kind` into a hidden staging folder in `config_dir`, then renames it
/// to `dir`. A copy that fails half-way leaves no `dir`, so the next launch tries again. When
/// another instance (or the user) made `dir` meanwhile, theirs is kept. The one exception is
/// an empty folder made in the sub-millisecond window before the rename, which `rename`
/// replaces.
fn first_copy(config_dir: &Path, dir: &Path, kind: ShippedKind) -> io::Result<()> {
    crate::shader_library::ensure_dir(config_dir)?;
    let staging = config_dir.join(format!(
        ".{}-{}.tmp",
        kind.tag(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::DirBuilder::new().mode(0o755).create(&staging)?;
    let filled = items_of(kind)
        .try_for_each(|item| {
            crate::atomic_file::create_new(&staging, &file_name(item), item.content.as_bytes())
        })
        .and_then(|()| std::fs::rename(&staging, dir));
    match filled {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            if dir.symlink_metadata().is_ok() {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

/// Replaces each item's file in `dir` whose fingerprint is an older version of that item, and
/// leaves every other file as it is. Side files and items no longer shipped are never looked
/// at. A failed replace is logged; the file stays outdated, so the next launch tries again.
fn update(ops: &dyn FileOps, dir: &Path, kind: ShippedKind) {
    for item in items_of(kind) {
        let name = file_name(item);
        let Some(bytes) = read_candidate(ops, &dir.join(&name), kind) else {
            continue;
        };
        if judge(item, &fingerprint(kind, &bytes)) != Verdict::Outdated {
            continue;
        }
        if let Err(error) = crate::atomic_file::replace(dir, &name, item.content.as_bytes()) {
            log::warn!("could not update {}: {error}", dir.join(&name).display());
        }
    }
}

/// The size limit of `kind`'s files: the reader's own (themes 64 KiB, shaders 4 MiB).
fn max_bytes(kind: ShippedKind) -> usize {
    match kind {
        ShippedKind::Theme => MAX_THEME_BYTES,
        ShippedKind::Shader => MAX_SOURCE_BYTES,
    }
}

/// The bytes of the file at `path` when `lstat` says it is a regular file within `kind`'s
/// size limit. Anything else (missing, a symlink, a FIFO, a device, a folder, too large) is
/// `None` and is never opened. The read itself refuses a file swapped for a special one after
/// the `lstat` (`fstat` before any read). B's Restore uses the same rules.
fn read_candidate(ops: &dyn FileOps, path: &Path, kind: ShippedKind) -> Option<Vec<u8>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            log::warn!("cannot check {}: {error}", path.display());
            return None;
        }
    };
    let within = usize::try_from(meta.len()).is_ok_and(|len| len <= max_bytes(kind));
    if !meta.file_type().is_file() || !within {
        return None;
    }
    match read_regular(ops, path) {
        Ok((_, bytes)) if bytes.len() <= max_bytes(kind) => Some(bytes),
        Ok(_) | Err(LoadError::NotFound) => None,
        Err(error) => {
            log::warn!("cannot read {}: {error}", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::os::unix::fs::MetadataExt;

    /// A fresh scratch root; returns its `tililix` config folder (not created).
    fn config_dir(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("tililix-shipped-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch dir");
        root.join("tililix")
    }

    /// Removes the scratch root of `config`.
    fn cleanup(config: &Path) {
        if let Some(root) = config.parent() {
            let _ = std::fs::remove_dir_all(root);
        }
    }

    /// Name → (inode, bytes) of every entry in `dir`, bytes only for regular files; an absent
    /// folder is empty. A replaced file shows as a new inode.
    fn snapshot(dir: &Path) -> BTreeMap<String, (u64, Vec<u8>)> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return BTreeMap::new();
        };
        entries
            .map(|entry| {
                let path = entry.expect("entry").path();
                let meta = path.symlink_metadata().expect("lstat");
                let bytes = if meta.file_type().is_file() {
                    std::fs::read(&path).expect("read")
                } else {
                    Vec::new()
                };
                let name = path
                    .file_name()
                    .expect("a name")
                    .to_string_lossy()
                    .into_owned();
                (name, (meta.ino(), bytes))
            })
            .collect()
    }

    #[test]
    fn a_missing_folder_gets_every_shipped_item() {
        let config = config_dir("first-copy");
        run_at_launch(&config);
        for kind in KINDS {
            let expected: BTreeMap<String, Vec<u8>> = items_of(kind)
                .map(|item| (file_name(item), item.content.as_bytes().to_vec()))
                .collect();
            let found: BTreeMap<String, Vec<u8>> = snapshot(&kind_dir(&config, kind))
                .into_iter()
                .map(|(name, (_, bytes))| (name, bytes))
                .collect();
            assert!(
                found == expected,
                "{kind:?}: {:?}",
                found.keys().collect::<Vec<_>>()
            );
        }
        let left: Vec<String> = snapshot(&config).into_keys().collect();
        assert_eq!(left, ["shaders", "themes"], "no staging folder left");
        cleanup(&config);
    }

    #[test]
    fn an_existing_folder_is_never_filled() {
        let config = config_dir("existing");
        let themes = kind_dir(&config, ShippedKind::Theme);
        let shaders = kind_dir(&config, ShippedKind::Shader);
        std::fs::create_dir_all(&themes).expect("themes");
        std::fs::create_dir_all(&shaders).expect("shaders");
        std::fs::write(shaders.join("mine.glsl"), "void main() {}\n").expect("write");
        run_at_launch(&config);
        assert!(snapshot(&themes).is_empty());
        assert_eq!(
            snapshot(&shaders).into_keys().collect::<Vec<_>>(),
            ["mine.glsl"]
        );
        cleanup(&config);
    }

    #[test]
    fn the_kind_folders_are_the_ones_the_readers_use() {
        let config = crate::config_watcher::config_dir();
        assert_eq!(
            kind_dir(&config, ShippedKind::Theme),
            crate::theme_folder::themes_dir()
        );
        assert_eq!(
            kind_dir(&config, ShippedKind::Shader),
            crate::shader_library::library_dir()
        );
    }

    /// The shipped item `slug` of `kind`.
    fn item(kind: ShippedKind, slug: &str) -> &'static ShippedItem {
        items_of(kind)
            .find(|i| i.slug == slug)
            .unwrap_or_else(|| panic!("{slug} is shipped"))
    }

    /// An older shipped `paper.toml`: its first version differed only in lower-case colours.
    /// If `paper.toml` changes, the outdated-row test fails: derive another older version.
    fn old_paper() -> String {
        item(ShippedKind::Theme, "paper")
            .content
            .to_ascii_lowercase()
    }

    /// A config folder whose `themes/` and `shaders/` hold the current shipped items.
    fn filled(name: &str) -> PathBuf {
        let config = config_dir(name);
        run_at_launch(&config);
        config
    }

    /// The text of `path`.
    fn text(path: &Path) -> String {
        std::fs::read_to_string(path).expect("read")
    }

    #[test]
    fn launch_update_a_missing_file_stays_missing() {
        let config = filled("row-missing");
        let nord = kind_dir(&config, ShippedKind::Theme).join("nord.toml");
        let koi = kind_dir(&config, ShippedKind::Shader).join("koi-pond.glsl");
        std::fs::remove_file(&nord).expect("delete");
        std::fs::remove_file(&koi).expect("delete");
        run_with(&NoFollowFileOps, &config);
        assert!(nord.symlink_metadata().is_err() && koi.symlink_metadata().is_err());
        cleanup(&config);
    }

    #[test]
    fn launch_update_an_outdated_file_is_replaced() {
        let config = filled("row-outdated");
        let paper = kind_dir(&config, ShippedKind::Theme).join("paper.toml");
        std::fs::write(&paper, old_paper()).expect("write");
        run_with(&NoFollowFileOps, &config);
        assert_eq!(text(&paper), item(ShippedKind::Theme, "paper").content);
        cleanup(&config);
    }

    #[test]
    fn launch_update_an_edited_file_is_left_alone() {
        let config = filled("row-edited");
        let shader = kind_dir(&config, ShippedKind::Shader).join("typewriter.glsl");
        let edited = format!(
            "{}// mine\n",
            item(ShippedKind::Shader, "typewriter").content
        );
        std::fs::write(&shader, &edited).expect("write");
        run_with(&NoFollowFileOps, &config);
        assert_eq!(text(&shader), edited);
        cleanup(&config);
    }

    #[test]
    fn launch_update_current_files_and_a_second_run_change_nothing() {
        let config = config_dir("second-run");
        let themes = kind_dir(&config, ShippedKind::Theme);
        std::fs::create_dir_all(&themes).expect("themes");
        std::fs::write(themes.join("paper.toml"), old_paper()).expect("write");
        run_with(&NoFollowFileOps, &config);
        let all = |c: &Path| -> Vec<_> {
            std::iter::once(snapshot(c))
                .chain(KINDS.map(|k| snapshot(&kind_dir(c, k))))
                .collect()
        };
        let first = all(&config);
        run_with(&NoFollowFileOps, &config);
        assert_eq!(first, all(&config), "same inodes, same bytes");
        cleanup(&config);
    }

    use crate::shader_loader::FileKind;
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::{symlink, FileTypeExt};
    use std::sync::Mutex;

    /// The real syscalls, recording every path opened (even only with `O_PATH`).
    #[derive(Default)]
    struct RecordingOps(Mutex<Vec<PathBuf>>);

    impl RecordingOps {
        /// Whether `path` was opened.
        fn opened(&self, path: &Path) -> bool {
            self.0.lock().expect("lock").iter().any(|p| p == path)
        }
    }

    impl FileOps for RecordingOps {
        /// Records, then opens for real.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            self.0.lock().expect("lock").push(path.to_path_buf());
            NoFollowFileOps.open_path(path)
        }
        /// The real `fstat`.
        fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
            NoFollowFileOps.kind(fd)
        }
        /// The real reopen.
        fn reopen_read(&self, fd: &OwnedFd) -> io::Result<std::fs::File> {
            NoFollowFileOps.reopen_read(fd)
        }
    }

    #[test]
    fn launch_update_adversary_a_symlink_to_an_untouched_copy_is_left_alone() {
        let config = filled("symlink");
        let paper = kind_dir(&config, ShippedKind::Theme).join("paper.toml");
        let outside = config.parent().expect("scratch root").join("outside.toml");
        std::fs::write(&outside, old_paper()).expect("write");
        std::fs::remove_file(&paper).expect("delete");
        symlink(&outside, &paper).expect("symlink");
        let ops = RecordingOps::default();
        run_with(&ops, &config);
        assert!(paper
            .symlink_metadata()
            .expect("lstat")
            .file_type()
            .is_symlink());
        assert_eq!(
            text(&outside),
            old_paper(),
            "the link's target is untouched"
        );
        assert!(!ops.opened(&paper), "never opened");
        cleanup(&config);
    }

    #[test]
    fn launch_update_adversary_special_files_are_never_opened_and_never_block() {
        let config = filled("special");
        let themes = kind_dir(&config, ShippedKind::Theme);
        let theme_fifo = themes.join("dracula.toml");
        let shader_fifo = kind_dir(&config, ShippedKind::Shader).join("koi-pond.glsl");
        let (folder, device) = (themes.join("nord.toml"), themes.join("aci.toml"));
        let special = [&theme_fifo, &shader_fifo, &folder, &device];
        for path in special {
            std::fs::remove_file(path).expect("delete");
        }
        for fifo in [&theme_fifo, &shader_fifo] {
            let made = std::process::Command::new("mkfifo")
                .arg(fifo)
                .status()
                .expect("mkfifo");
            assert!(made.success(), "mkfifo failed");
        }
        std::fs::create_dir(&folder).expect("folder");
        symlink("/dev/zero", &device).expect("device symlink");
        let ops = RecordingOps::default();
        let start = std::time::Instant::now();
        run_with(&ops, &config);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "nothing blocked"
        );
        for path in special {
            assert!(!ops.opened(path), "{} was opened", path.display());
        }
        let kind = |p: &Path| p.symlink_metadata().expect("lstat").file_type();
        assert!(kind(&theme_fifo).is_fifo() && kind(&shader_fifo).is_fifo());
        assert!(kind(&folder).is_dir() && kind(&device).is_symlink());
        cleanup(&config);
    }

    #[test]
    fn launch_update_adversary_an_oversized_file_is_never_opened() {
        let config = filled("oversized");
        let theme = kind_dir(&config, ShippedKind::Theme).join("paper.toml");
        let shader = kind_dir(&config, ShippedKind::Shader).join("typewriter.glsl");
        let big_theme = format!("{}{}", old_paper(), "#".repeat(MAX_THEME_BYTES));
        std::fs::write(&theme, &big_theme).expect("write");
        std::fs::write(&shader, vec![b' '; MAX_SOURCE_BYTES + 1]).expect("write");
        let ops = RecordingOps::default();
        run_with(&ops, &config);
        assert!(
            !ops.opened(&theme) && !ops.opened(&shader),
            "an oversized file was opened"
        );
        assert_eq!(text(&theme), big_theme);
        cleanup(&config);
    }

    /// The launch update's opens, with the file at `path` swapped for a symlink to `target`
    /// just before it is opened: the race between the `lstat` and the open.
    struct SwappingOps {
        path: PathBuf,
        target: PathBuf,
    }

    impl FileOps for SwappingOps {
        /// Swaps `path` for the symlink, then opens as the launch update does.
        fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
            if path == self.path {
                std::fs::remove_file(path)?;
                symlink(&self.target, path)?;
            }
            NoFollowFileOps.open_path(path)
        }
        /// The real `fstat`.
        fn kind(&self, fd: &OwnedFd) -> io::Result<FileKind> {
            NoFollowFileOps.kind(fd)
        }
        /// The real reopen.
        fn reopen_read(&self, fd: &OwnedFd) -> io::Result<std::fs::File> {
            NoFollowFileOps.reopen_read(fd)
        }
    }

    #[test]
    fn launch_update_adversary_a_file_swapped_for_a_symlink_is_not_followed() {
        let config = filled("swap");
        let paper = kind_dir(&config, ShippedKind::Theme).join("paper.toml");
        std::fs::write(&paper, old_paper()).expect("write");
        let outside = config.parent().expect("scratch root").join("outside.toml");
        std::fs::write(&outside, old_paper()).expect("write");
        let ops = SwappingOps {
            path: paper.clone(),
            target: outside.clone(),
        };
        run_with(&ops, &config);
        assert!(
            paper
                .symlink_metadata()
                .expect("lstat")
                .file_type()
                .is_symlink(),
            "kept"
        );
        assert_eq!(
            text(&outside),
            old_paper(),
            "the link's target is untouched"
        );
        cleanup(&config);
    }

    #[test]
    fn a_kind_path_is_judged_once_as_a_folder_or_not() {
        let config = config_dir("folder-state");
        std::fs::create_dir_all(&config).expect("config");
        let (folder, file) = (config.join("folder"), config.join("file"));
        std::fs::create_dir(&folder).expect("folder");
        std::fs::write(&file, "").expect("file");
        let (to_folder, dangling) = (config.join("to-folder"), config.join("dangling"));
        symlink(&folder, &to_folder).expect("symlink");
        symlink(config.join("nowhere"), &dangling).expect("symlink");
        assert!(matches!(folder_state(&folder), FolderState::Folder));
        assert!(
            matches!(folder_state(&to_folder), FolderState::Folder),
            "a linked folder"
        );
        assert!(matches!(folder_state(&file), FolderState::NotAFolder));
        assert!(matches!(folder_state(&dangling), FolderState::NotAFolder));
        assert!(matches!(
            folder_state(&config.join("none")),
            FolderState::Missing
        ));
        cleanup(&config);
    }
}
