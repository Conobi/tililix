//! The sound theme on disk: `index.theme` files and directory listings
//! under `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`, fed to the pure lookup and
//! enumeration in `tililix_core::notify::sound_theme`. Plain std I/O, so the
//! worker thread uses it too.

use std::io::Read;
use std::path::{Path, PathBuf};

use tililix_core::notify::sound_theme::{self, DirEntry, Listing, Sound, ThemeIndex, ThemeSound};
use tililix_core::notify::SoundChoice;

/// Longer `index.theme` files are read up to this size only.
const MAX_INDEX_BYTES: u64 = 64 * 1024;
/// Entries read per directory, at most.
const MAX_ENTRIES: usize = 4096;

/// Where sound themes are installed, and the locale their sounds are picked for.
#[derive(Debug, Clone, Default)]
pub(crate) struct ThemeFiles {
    dirs: Vec<PathBuf>,
    locale: Option<String>,
}

impl ThemeFiles {
    /// `dirs` are data dirs in search order; `/sounds` is appended.
    #[cfg(test)]
    pub(crate) fn new(dirs: Vec<PathBuf>, locale: Option<String>) -> Self {
        Self { dirs, locale }
    }

    /// `$XDG_DATA_HOME`, then `$XDG_DATA_DIRS`, and the messages locale.
    /// Call on the GTK thread; the result can move to the worker.
    pub(crate) fn for_session() -> Self {
        let mut dirs = vec![glib::user_data_dir()];
        dirs.extend(glib::system_data_dirs());
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()));
        Self { dirs, locale }
    }

    /// The file `theme` plays for exactly `id`, or `Disabled`.
    pub(crate) fn find(&self, theme: &str, id: &str) -> Option<Sound> {
        sound_theme::find_sound(
            id,
            theme,
            self.locale.as_deref(),
            &self.dirs,
            &|t| read_index(&self.dirs, t),
            &|p: &Path| p.is_file(),
        )
    }

    /// [`super::resolve_notification_sound`] against `theme`'s files.
    pub(crate) fn resolve(&self, theme: &str, sound: SoundChoice) -> super::Resolved {
        super::resolve_notification_sound(sound, super::file::check_file, |id| {
            matches!(self.find(theme, id), Some(Sound::File(_)))
        })
    }

    pub(crate) fn list(&self, theme: &str) -> Vec<ThemeSound> {
        sound_theme::list_event_sounds(theme, &|t| read_index(&self.dirs, t), &|l| {
            list_dir(&self.dirs, l)
        })
    }
}

/// The first `sounds/<theme>/index.theme` among `dirs`. Only regular files
/// are opened (a FIFO would block), and the theme name must stay inside the
/// `sounds` tree.
fn read_index(dirs: &[PathBuf], theme: &str) -> Option<ThemeIndex> {
    if !sound_theme::safe_name(theme) {
        return None;
    }
    dirs.iter().find_map(|dir| {
        let path = dir.join("sounds").join(theme).join("index.theme");
        if !path.is_file() {
            return None;
        }
        let mut text = String::new();
        std::fs::File::open(&path)
            .ok()?
            .take(MAX_INDEX_BYTES)
            .read_to_string(&mut text)
            .ok()?;
        Some(sound_theme::parse_index(&text))
    })
}

/// `<dir>/sounds/<theme>/<subdir>[/<locale>]`, merged over every data dir.
/// The core has checked each name; the theme is checked again here because
/// this is where it becomes a path.
fn list_dir(dirs: &[PathBuf], listing: &Listing) -> Vec<DirEntry> {
    let mut entries = Vec::new();
    if !sound_theme::safe_name(listing.theme) {
        return entries;
    }
    for base in dirs {
        let mut path = base.join("sounds").join(listing.theme);
        if listing.subdir != "." {
            path.push(listing.subdir);
        }
        if let Some(locale) = listing.locale {
            path.push(locale);
        }
        let Ok(read) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in read.flatten().take(MAX_ENTRIES) {
            if let Some(name) = entry.file_name().to_str() {
                entries.push(DirEntry {
                    name: name.to_owned(),
                    is_dir: entry.path().is_dir(),
                });
            }
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_sound::test_files::{ogg_vorbis, TempDir};

    const STEREO: &[u8] = b"[Sound Theme]\nDirectories=stereo\n[stereo]\nOutputProfile=stereo\n";

    #[test]
    fn theme_indexes_are_read_from_the_first_dir_that_has_one() {
        let (a, b) = (TempDir::new(), TempDir::new());
        b.write(
            "sounds/ocean/index.theme",
            b"[Sound Theme]\nInherits=freedesktop\n",
        );
        let dirs = [a.0.clone(), b.0.clone()];
        let index = read_index(&dirs, "ocean").expect("found in the second dir");
        assert_eq!(index.inherits, vec!["freedesktop"]);
        assert_eq!(read_index(&dirs, "missing"), None);
        assert_eq!(
            read_index(&dirs, "../sounds/ocean"),
            None,
            "names never leave the tree"
        );
    }

    #[test]
    fn a_theme_on_disk_is_listed_and_looked_up_exactly() {
        let (home, system) = (TempDir::new(), TempDir::new());
        system.write("sounds/freedesktop/index.theme", STEREO);
        let bell = system.write("sounds/freedesktop/stereo/bell.oga", &ogg_vorbis());
        system.write("sounds/freedesktop/stereo/message.oga", &ogg_vorbis());
        let login = system.write(
            "sounds/freedesktop/stereo/fr/service-login.oga",
            &ogg_vorbis(),
        );
        home.write("sounds/freedesktop/stereo/complete.wav", &ogg_vorbis());
        let files = ThemeFiles::new(
            vec![home.0.clone(), system.0.clone()],
            Some("fr_FR.UTF-8".into()),
        );
        let ids: Vec<String> = files
            .list("freedesktop")
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, ["bell", "complete", "message", "service-login"]);
        assert_eq!(files.find("freedesktop", "bell"), Some(Sound::File(bell)));
        assert_eq!(
            files.find("freedesktop", "service-login"),
            Some(Sound::File(login))
        );
        assert_eq!(
            files.find("freedesktop", "message-new-instant"),
            None,
            "exact ids only"
        );
    }
}
