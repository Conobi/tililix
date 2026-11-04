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

pub(crate) use restoring::{restore, restore_plan, RestorePlan};
// Only tests build a plan by hand; the app reads `RestorePlan::adds` through the plan.
#[cfg(test)]
pub(crate) use restoring::RestoreAdd;

/// Preferences' Restore: plan what to add, then write it. Its own module so its private names
/// and imports never meet the launch code's.
mod restoring {
    use std::io;
    use std::path::Path;

    use tililix_core::shipped::{
        fingerprint, judge, shipped_items, side_file_content, side_slug, Fingerprint, ShippedItem,
        ShippedKind, Verdict,
    };

    use super::{kind_dir, max_bytes, read_candidate};
    use crate::shader_loader::NoFollowFileOps;

    /// What Restore would write: every shipped file that is missing, and the side file of each
    /// edited one. Built by [`restore_plan`], shown in the confirmation, then written.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct RestorePlan {
        pub(crate) adds: Vec<RestoreAdd>,
    }

    /// One file Restore writes in `kind`'s folder. `label` is what the confirmation names: a
    /// theme's title (with the "(new)" suffix for a side file) or a shader's file stem.
    /// `replace` is set only for an outdated side file; any other file is created, never
    /// overwritten.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct RestoreAdd {
        pub(crate) kind: ShippedKind,
        pub(crate) file_name: String,
        pub(crate) label: String,
        pub(crate) replace: bool,
    }

    /// What [`restore`] did with a plan: how many files it wrote, the planned files it left
    /// alone because they changed since the plan (created meanwhile, or a side file edited
    /// meanwhile), and the writes that failed.
    #[derive(Debug, Default)]
    pub(crate) struct Restored {
        pub(crate) written: usize,
        pub(crate) skipped: Vec<String>,
        pub(crate) errors: Vec<io::Error>,
    }

    /// A file's verdict; injected so tests can stand in an older shipped version.
    type Judge<'a> = &'a dyn Fn(&ShippedItem, &Fingerprint) -> Verdict;

    /// A shipped item's file as Restore finds it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Found {
        Missing,
        /// A regular file within the cap, judged by its fingerprint.
        Judged(Verdict),
        /// A regular file over the cap: never read; no shipped version is that large.
        Oversized,
        /// A symlink, FIFO, device, folder, or anything `symlink_metadata` cannot tell.
        NotRegular,
    }

    /// `<slug>.<ext>`, or the side file's `<slug>-new.<ext>`.
    fn file_name(item: &ShippedItem, side: bool) -> String {
        if side {
            format!("{}.{}", side_slug(item.slug), item.kind.extension())
        } else {
            super::file_name(item)
        }
    }

    /// What the confirmation calls a file: a theme's title as its file will read (the side
    /// file's carries `new_suffix`), a shader's file stem (shaders have no title).
    fn label(item: &ShippedItem, side: bool, new_suffix: &str) -> String {
        match item.kind {
            ShippedKind::Theme => {
                let title = tililix_core::color_scheme::bundled_color_schemes()
                    .get(item.slug)
                    .map_or(item.slug, |scheme| scheme.display_name.as_str());
                if side {
                    format!("{title} {new_suffix}")
                } else {
                    title.to_owned()
                }
            }
            ShippedKind::Shader if side => side_slug(item.slug),
            ShippedKind::Shader => item.slug.to_owned(),
        }
    }

    /// What `path` holds for `item`, with the launch update's rules: only `symlink_metadata`
    /// looks at anything that is not a regular file within the kind's cap, and the read never
    /// follows a symlink and refuses a file swapped for a special one after the stat.
    fn look_at(path: &Path, item: &ShippedItem, judge: Judge) -> Found {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Found::Missing,
            Err(_) => return Found::NotRegular,
        };
        if !meta.file_type().is_file() {
            return Found::NotRegular;
        }
        if usize::try_from(meta.len()).map_or(true, |len| len > max_bytes(item.kind)) {
            return Found::Oversized;
        }
        match read_candidate(&NoFollowFileOps, path, item.kind) {
            Some(bytes) => Found::Judged(judge(item, &fingerprint(item.kind, &bytes))),
            // Swapped, grown or removed since the stat: nothing is added for it.
            None => Found::NotRegular,
        }
    }

    /// What Restore would add under `config_dir`: each shipped file that is missing; for a
    /// regular file that is edited (unknown fingerprint, or over the size cap), its side file
    /// when that is missing, or a replacement of it when it is an older shipped version.
    /// Nothing else, and nothing for a file that is not regular. `new_suffix` (`"(new)"`) is
    /// what a side theme's title and label carry. Reads, never writes.
    pub(crate) fn restore_plan(config_dir: &Path, new_suffix: &str) -> RestorePlan {
        plan_with(config_dir, new_suffix, &judge)
    }

    /// [`restore_plan`] with the verdict injected.
    fn plan_with(config_dir: &Path, new_suffix: &str, judge: Judge) -> RestorePlan {
        let mut adds = Vec::new();
        for item in shipped_items() {
            let dir = kind_dir(config_dir, item.kind);
            let side = match look_at(&dir.join(file_name(item, false)), item, judge) {
                Found::Missing => false,
                // Edited (or written by a newer Tililix): the shipped version goes beside it.
                Found::Judged(Verdict::Unknown) | Found::Oversized => true,
                // As shipped, outdated (the launch update's job) or not a regular file.
                Found::Judged(Verdict::Current | Verdict::Outdated) | Found::NotRegular => continue,
            };
            let replace = side
                && match look_at(&dir.join(file_name(item, true)), item, judge) {
                    Found::Missing => false,
                    Found::Judged(Verdict::Outdated) => true,
                    Found::Judged(Verdict::Current | Verdict::Unknown)
                    | Found::Oversized
                    | Found::NotRegular => continue,
                };
            adds.push(RestoreAdd {
                kind: item.kind,
                file_name: file_name(item, side),
                label: label(item, side, new_suffix),
                replace,
            });
        }
        RestorePlan { adds }
    }

    /// Writes `plan` under `config_dir`, creating a missing folder (`ensure_dir`'s mode). Each
    /// file is written on its own; the failures are logged and returned, never fatal. A file
    /// that appeared since the plan is kept; a side file is replaced only if it is still an
    /// older shipped version; a shipped item's own file is never replaced. Both kept cases are
    /// reported as skipped, not written.
    pub(crate) fn restore(config_dir: &Path, plan: &RestorePlan, new_suffix: &str) -> Restored {
        restore_with(config_dir, plan, new_suffix, &judge)
    }

    /// [`restore`] with the verdict injected.
    fn restore_with(
        config_dir: &Path,
        plan: &RestorePlan,
        new_suffix: &str,
        judge: Judge,
    ) -> Restored {
        let mut restored = Restored::default();
        for add in &plan.adds {
            match restore_one(config_dir, add, new_suffix, judge) {
                Ok(true) => restored.written += 1,
                Ok(false) => restored.skipped.push(add.file_name.clone()),
                Err(error) => {
                    log::warn!("could not restore {}: {error}", add.file_name);
                    restored.errors.push(error);
                }
            }
        }
        restored
    }

    /// The shipped item `add` names, and whether it names its side file; `None` for any
    /// name `restore_plan` never produces (a path, another kind's file).
    fn item_of(add: &RestoreAdd) -> Option<(&'static ShippedItem, bool)> {
        super::items_of(add.kind).find_map(|item| {
            [false, true]
                .into_iter()
                .find(|&side| file_name(item, side) == add.file_name)
                .map(|side| (item, side))
        })
    }

    /// Writes one planned file: the shipped content, or the side-file content. `Ok(false)`
    /// when it was left alone because it changed since the plan.
    fn restore_one(
        config_dir: &Path,
        add: &RestoreAdd,
        new_suffix: &str,
        judge: Judge,
    ) -> io::Result<bool> {
        let Some((item, side)) = item_of(add) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                // i18n-ignore: internal invariant failure, technical detail like the OS's I/O errors
                format!("{} is not a shipped file", add.file_name),
            ));
        };
        if add.replace && !side {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                // i18n-ignore: internal invariant failure, technical detail like the OS's I/O errors
                format!("Restore never replaces {}", add.file_name),
            ));
        }
        let dir = kind_dir(config_dir, add.kind);
        crate::shader_library::ensure_dir(&dir)?;
        let content = if side {
            side_file_content(item, new_suffix)
        } else {
            item.content.to_owned()
        };
        if add.replace {
            // Checked again: the side file may have been edited while the question was open.
            // An edit saved between this check and the rename is lost (sub-millisecond).
            if look_at(&dir.join(&add.file_name), item, judge) != Found::Judged(Verdict::Outdated) {
                return Ok(false);
            }
            return crate::atomic_file::replace(&dir, &add.file_name, content.as_bytes())
                .map(|()| true);
        }
        match crate::atomic_file::create_new(&dir, &add.file_name, content.as_bytes()) {
            // Written meanwhile (another instance, the user): theirs stays.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            written => written.map(|()| true),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::symlink;
        use std::path::PathBuf;

        /// The side-file suffix the app passes.
        const SUFFIX: &str = "(new)";

        /// A fresh config folder for one test, removed however the test ends.
        struct Scratch(PathBuf);

        impl Scratch {
            fn new(name: &str) -> Self {
                let dir = std::env::temp_dir()
                    .join(format!("tililix-restore-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).expect("scratch dir");
                Self(dir)
            }
        }

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// The `n`th shipped item of `kind`, in table order.
        fn nth(kind: ShippedKind, n: usize) -> &'static ShippedItem {
            shipped_items()
                .iter()
                .filter(|item| item.kind == kind)
                .nth(n)
                .expect("enough shipped items of this kind")
        }

        /// Where `item`'s file (or its side file) lives under `config`.
        fn path(config: &Path, item: &ShippedItem, side: bool) -> PathBuf {
            kind_dir(config, item.kind).join(file_name(item, side))
        }

        /// Writes every shipped file as shipped: what a first launch leaves.
        fn fill(config: &Path) {
            for item in shipped_items() {
                let file = path(config, item, false);
                std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
                std::fs::write(&file, item.content).expect("write");
            }
        }

        /// `item`'s content with `line` appended as a comment.
        fn with_comment(item: &ShippedItem, line: &str) -> String {
            let mark = match item.kind {
                ShippedKind::Theme => "#",
                ShippedKind::Shader => "//",
            };
            format!("{}\n{mark} {line}\n", item.content)
        }

        /// A user's edit of `item`.
        fn edited(item: &ShippedItem) -> String {
            with_comment(item, "my edit")
        }

        /// Content that [`older_judge`] takes for an older shipped version of `item`.
        fn older(item: &ShippedItem) -> String {
            with_comment(item, "an older default")
        }

        /// The real verdict, except that [`older`]'s content is an older version of its item
        /// (no item has had two versions yet).
        fn older_judge(item: &ShippedItem, fp: &Fingerprint) -> Verdict {
            if *fp == fingerprint(item.kind, older(item).as_bytes()) {
                Verdict::Outdated
            } else {
                judge(item, fp)
            }
        }

        fn plan(config: &Path) -> RestorePlan {
            plan_with(config, SUFFIX, &older_judge)
        }

        /// The entry the plan holds for `item` (its side file when `side`).
        fn add(item: &ShippedItem, side: bool, replace: bool) -> RestoreAdd {
            RestoreAdd {
                kind: item.kind,
                file_name: file_name(item, side),
                label: label(item, side, SUFFIX),
                replace,
            }
        }

        /// `adds` by file name, so a test does not depend on the table's order.
        fn sorted(mut adds: Vec<RestoreAdd>) -> Vec<RestoreAdd> {
            adds.sort_by(|a, b| a.file_name.cmp(&b.file_name));
            adds
        }

        /// Makes a FIFO at `path`.
        fn fifo(path: &Path) {
            let made = std::process::Command::new("mkfifo")
                .arg(path)
                .status()
                .expect("run mkfifo");
            assert!(made.success(), "mkfifo failed");
        }

        /// `plan` on a thread with a deadline: a FIFO opened for reading would block forever.
        fn plan_with_deadline(config: &Path) -> RestorePlan {
            let config = config.to_path_buf();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(plan(&config));
            });
            rx.recv_timeout(std::time::Duration::from_secs(10))
                .expect("the plan never blocks on a FIFO")
        }

        #[test]
        fn restore_plans_every_shipped_file_for_an_empty_config_folder() {
            let scratch = Scratch::new("empty");
            let planned = plan(&scratch.0);
            let expected: Vec<RestoreAdd> = shipped_items()
                .iter()
                .map(|item| add(item, false, false))
                .collect();
            assert_eq!(
                planned.adds, expected,
                "every item, in table order, created"
            );
            let theme = nth(ShippedKind::Theme, 0);
            let title =
                &tililix_core::color_scheme::bundled_color_schemes()[theme.slug].display_name;
            let shader = nth(ShippedKind::Shader, 0);
            let label_of = |name: String| {
                planned
                    .adds
                    .iter()
                    .find(|a| a.file_name == name)
                    .map(|a| a.label.clone())
            };
            assert_eq!(
                label_of(format!("{}.toml", theme.slug)),
                Some(title.clone())
            );
            assert_eq!(
                label_of(format!("{}.glsl", shader.slug)),
                Some(shader.slug.to_owned())
            );
        }

        #[test]
        fn restore_plans_a_deleted_file_and_nothing_else() {
            let scratch = Scratch::new("deleted");
            fill(&scratch.0);
            let (theme, shader) = (nth(ShippedKind::Theme, 0), nth(ShippedKind::Shader, 0));
            std::fs::remove_file(path(&scratch.0, theme, false)).expect("delete");
            std::fs::remove_file(path(&scratch.0, shader, false)).expect("delete");
            assert_eq!(
                sorted(plan(&scratch.0).adds),
                sorted(vec![add(theme, false, false), add(shader, false, false)])
            );
        }

        /// A FIFO, a device symlink, a symlink to an edited file and a folder named like
        /// shipped items are never opened and get nothing, not even a side file.
        #[test]
        fn restore_adversary_never_opens_special_files() {
            let scratch = Scratch::new("special");
            fill(&scratch.0);
            let (theme0, theme1, theme2) = (
                nth(ShippedKind::Theme, 0),
                nth(ShippedKind::Theme, 1),
                nth(ShippedKind::Theme, 2),
            );
            let shader = nth(ShippedKind::Shader, 0);
            for item in [theme0, theme1, theme2, shader] {
                std::fs::remove_file(path(&scratch.0, item, false)).expect("delete");
            }
            fifo(&path(&scratch.0, theme0, false));
            symlink("/dev/zero", path(&scratch.0, theme1, false)).expect("device symlink");
            std::fs::create_dir(path(&scratch.0, theme2, false)).expect("folder");
            let elsewhere = scratch.0.join("mine.glsl");
            std::fs::write(&elsewhere, edited(shader)).expect("write");
            symlink(&elsewhere, path(&scratch.0, shader, false)).expect("symlink");
            assert_eq!(plan_with_deadline(&scratch.0).adds, Vec::new());
        }

        /// Edited F: S is added when missing, replaced when outdated, and kept when current or
        /// edited.
        #[test]
        fn restore_plans_side_files_for_edited_files() {
            let scratch = Scratch::new("side");
            fill(&scratch.0);
            let no_side = nth(ShippedKind::Shader, 0);
            let outdated = nth(ShippedKind::Theme, 0);
            let current = nth(ShippedKind::Theme, 1);
            let mine = nth(ShippedKind::Theme, 2);
            for item in [no_side, outdated, current, mine] {
                std::fs::write(path(&scratch.0, item, false), edited(item)).expect("edit");
            }
            std::fs::write(path(&scratch.0, outdated, true), older(outdated)).expect("side");
            std::fs::write(
                path(&scratch.0, current, true),
                tililix_core::shipped::side_file_content(current, SUFFIX),
            )
            .expect("side");
            std::fs::write(path(&scratch.0, mine, true), edited(mine)).expect("side");
            let planned = sorted(plan(&scratch.0).adds);
            assert_eq!(
                planned,
                sorted(vec![add(no_side, true, false), add(outdated, true, true)])
            );
            let title =
                &tililix_core::color_scheme::bundled_color_schemes()[outdated.slug].display_name;
            assert!(planned.iter().any(|a| a.label == format!("{title} (new)")));
            assert!(planned
                .iter()
                .any(|a| a.label == format!("{}-new", no_side.slug)));
        }

        /// An outdated file is the launch update's job, and a title-only edit is no edit.
        #[test]
        fn restore_leaves_an_outdated_or_retitled_file_alone() {
            let scratch = Scratch::new("outdated");
            fill(&scratch.0);
            let theme = nth(ShippedKind::Theme, 0);
            std::fs::write(path(&scratch.0, theme, false), older(theme)).expect("older");
            let retitled = nth(ShippedKind::Theme, 1);
            let body = retitled
                .content
                .split_once('\n')
                .map_or("", |(_, rest)| rest);
            std::fs::write(
                path(&scratch.0, retitled, false),
                format!("name = \"Mine\"\n{body}"),
            )
            .expect("retitle");
            assert_eq!(plan(&scratch.0).adds, Vec::new());
        }

        /// An oversized regular F is never read and counts as edited; a side file that is a
        /// FIFO is never opened and never replaced.
        #[test]
        fn restore_adversary_an_oversized_file_counts_as_edited() {
            let scratch = Scratch::new("oversized");
            fill(&scratch.0);
            let big = nth(ShippedKind::Theme, 0);
            let cap = tililix_core::theme_library::MAX_THEME_BYTES;
            std::fs::write(path(&scratch.0, big, false), vec![b'#'; cap + 1]).expect("big");
            let fifo_side = nth(ShippedKind::Shader, 0);
            std::fs::write(path(&scratch.0, fifo_side, false), edited(fifo_side)).expect("edit");
            fifo(&path(&scratch.0, fifo_side, true));
            assert_eq!(
                plan_with_deadline(&scratch.0).adds,
                vec![add(big, true, false)]
            );
        }

        /// The file's text, for assertions.
        fn read(path: &Path) -> String {
            std::fs::read_to_string(path).expect("read")
        }

        /// A missing folder is created, a missing file created, an outdated side file
        /// replaced, an edited file untouched; afterwards nothing is left to add.
        #[test]
        fn restore_writes_the_plan_and_a_second_plan_is_empty() {
            use tililix_core::shipped::side_file_content;
            let scratch = Scratch::new("write");
            fill(&scratch.0);
            std::fs::remove_dir_all(kind_dir(&scratch.0, ShippedKind::Shader)).expect("rm shaders");
            let theme = nth(ShippedKind::Theme, 0);
            std::fs::write(path(&scratch.0, theme, false), edited(theme)).expect("edit");
            std::fs::write(path(&scratch.0, theme, true), older(theme)).expect("side");
            let planned = plan(&scratch.0);

            let errors = restore_with(&scratch.0, &planned, SUFFIX, &older_judge).errors;
            assert!(errors.is_empty(), "{errors:?}");
            for shader in shipped_items()
                .iter()
                .filter(|i| i.kind == ShippedKind::Shader)
            {
                assert_eq!(read(&path(&scratch.0, shader, false)), shader.content);
            }
            assert_eq!(
                read(&path(&scratch.0, theme, true)),
                side_file_content(theme, SUFFIX)
            );
            assert_eq!(read(&path(&scratch.0, theme, false)), edited(theme));
            assert_eq!(plan(&scratch.0).adds, Vec::new(), "nothing left to add");
        }

        #[test]
        fn restore_keeps_a_file_that_appeared_after_the_plan() {
            let scratch = Scratch::new("appeared");
            fill(&scratch.0);
            let theme = nth(ShippedKind::Theme, 0);
            std::fs::remove_file(path(&scratch.0, theme, false)).expect("delete");
            let planned = plan(&scratch.0);
            std::fs::write(path(&scratch.0, theme, false), "mine").expect("write");
            let restored = restore_with(&scratch.0, &planned, SUFFIX, &older_judge);
            assert!(restored.errors.is_empty(), "{:?}", restored.errors);
            assert_eq!(read(&path(&scratch.0, theme, false)), "mine");
            assert_eq!(
                restored.skipped,
                [file_name(theme, false)],
                "reported as skipped"
            );
            assert_eq!(
                restored.written,
                planned.adds.len() - 1,
                "only written files count"
            );
        }

        /// Each file is written on its own: `themes` being a plain file fails every theme and
        /// no shader.
        #[test]
        fn restore_reports_each_failure_and_writes_the_rest() {
            let scratch = Scratch::new("failures");
            let planned = plan(&scratch.0);
            std::fs::write(scratch.0.join("themes"), "not a folder").expect("write");
            let errors = restore_with(&scratch.0, &planned, SUFFIX, &older_judge).errors;
            let themes = shipped_items()
                .iter()
                .filter(|item| item.kind == ShippedKind::Theme)
                .count();
            assert_eq!(errors.len(), themes, "{errors:?}");
            assert_eq!(
                read(&path(&scratch.0, nth(ShippedKind::Shader, 0), false)),
                nth(ShippedKind::Shader, 0).content
            );
        }

        /// Only names `restore_plan` produces are written: a path or another kind's file is
        /// refused before any folder is created.
        #[test]
        fn restore_adversary_refuses_files_it_never_plans() {
            let scratch = Scratch::new("refused");
            let theme = nth(ShippedKind::Theme, 0);
            let entry = |kind, file_name: String| RestoreAdd {
                kind,
                file_name,
                label: "x".to_owned(),
                replace: false,
            };
            let planned = RestorePlan {
                adds: vec![
                    entry(ShippedKind::Theme, "../escape.toml".to_owned()),
                    entry(ShippedKind::Shader, file_name(theme, false)),
                    // Restore replaces side files only, never a shipped item's own file.
                    RestoreAdd {
                        replace: true,
                        ..add(theme, false, false)
                    },
                ],
            };
            let errors = restore_with(&scratch.0, &planned, SUFFIX, &older_judge).errors;
            assert_eq!(errors.len(), 3, "{errors:?}");
            assert!(errors
                .iter()
                .all(|e| e.kind() == io::ErrorKind::InvalidInput));
            assert!(!scratch.0.join("escape.toml").exists());
            assert!(!kind_dir(&scratch.0, ShippedKind::Theme).exists());
            assert!(!kind_dir(&scratch.0, ShippedKind::Shader).exists());
        }

        /// The question can stay open for minutes: a side file edited meanwhile is kept.
        #[test]
        fn restore_keeps_a_side_file_edited_after_the_plan() {
            let scratch = Scratch::new("edited-side");
            fill(&scratch.0);
            let theme = nth(ShippedKind::Theme, 0);
            std::fs::write(path(&scratch.0, theme, false), edited(theme)).expect("edit");
            std::fs::write(path(&scratch.0, theme, true), older(theme)).expect("side");
            let planned = plan(&scratch.0);
            assert_eq!(planned.adds, vec![add(theme, true, true)]);
            std::fs::write(path(&scratch.0, theme, true), "mine").expect("edit the side file");
            let errors = restore_with(&scratch.0, &planned, SUFFIX, &older_judge).errors;
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(read(&path(&scratch.0, theme, true)), "mine");
        }
    }
}
