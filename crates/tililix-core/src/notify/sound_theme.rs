//! Freedesktop sound-theme lookup and enumeration for event sounds, as pure
//! functions, in libcanberra's search order (`src/sound-theme-spec.c`).
//!
//! The caller supplies the base data directories, theme indexes, the locale
//! and an existence test, and does the file-system probing itself. Theme,
//! directory and locale names come from user settings and theme files, so
//! any name that could leave the `sounds` tree (empty, `..`, or containing
//! `/` or NUL) is ignored. `.` is accepted as a subdirectory only, meaning
//! the theme directory itself.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::is_theme_id;

/// The event id a desktop notification sounds.
pub const EVENT_ID: &str = "message-new-instant";
/// The default theme, searched after the selected theme and its ancestors.
pub const FALLBACK_THEME: &str = "freedesktop";
/// The output profile requested (libcanberra's default too).
pub const OUTPUT_PROFILE: &str = "stereo";
/// libcanberra's `N_THEME_DIR_MAX`: themes loaded per lookup, at most.
const MAX_THEMES: usize = 8;
/// `disabled` first: a theme silences a sound with `<name>.disabled`.
const EXTENSIONS: [&str; 4] = ["disabled", "oga", "ogg", "wav"];

/// What a lookup found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sound {
    File(PathBuf),
    /// The theme disables this sound: play nothing.
    Disabled,
}

/// One `Directories` entry of `index.theme`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThemeDir {
    pub name: String,
    /// Its section's `OutputProfile`, `""` when absent (matches any profile).
    pub output_profile: String,
}

/// The parts of a theme's `index.theme` the lookup needs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThemeIndex {
    pub inherits: Vec<String>,
    /// In file order.
    pub directories: Vec<ThemeDir>,
}

/// Parses `index.theme` text. Malformed lines are ignored.
pub fn parse_index(text: &str) -> ThemeIndex {
    let mut section = String::new();
    let mut inherits = Vec::new();
    let mut declared = Vec::new();
    let mut profiles: HashMap<String, String> = HashMap::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_owned();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let list = || -> Vec<String> {
            value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        };
        match (section.as_str(), key) {
            ("Sound Theme", "Inherits") => inherits = list(),
            ("Sound Theme", "Directories") => declared = list(),
            (dir, "OutputProfile") => {
                profiles.insert(dir.to_owned(), value.to_owned());
            }
            _ => {}
        }
    }
    let directories = declared
        .into_iter()
        .map(|name| ThemeDir {
            output_profile: profiles.get(&name).cloned().unwrap_or_default(),
            name,
        })
        .collect();
    ThemeIndex {
        inherits,
        directories,
    }
}

/// One event sound of a theme chain, as the preferences list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeSound {
    /// A valid [`is_theme_id`], so `SoundChoice::Theme` can hold it.
    pub id: String,
    /// [`readable_name`] of the id.
    pub name: String,
}

/// A directory [`list_event_sounds`] asks the caller to list:
/// `<base>/sounds/<theme>/<subdir>[/<locale>]`, merged over every base
/// dir. `subdir` is `.` for the theme directory itself. Every part has
/// passed [`safe_name`] (or is `.`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listing<'a> {
    pub theme: &'a str,
    pub subdir: &'a str,
    pub locale: Option<&'a str>,
}

/// One entry of a listed directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// Every event sound `theme` offers, through its `Inherits` chain down to
/// `freedesktop` (cycle-safe, at most 8 themes, as in the lookup). Reads the
/// stereo or unprofiled directories and their locale subdirectories for
/// `.oga`, `.ogg` and `.wav` files. The first theme that has an id decides:
/// a `.disabled` there hides it (within one directory, `.disabled` wins).
/// Ids that are not [`is_theme_id`] are skipped. Sorted by readable name.
pub fn list_event_sounds(
    theme: &str,
    index_of: &dyn Fn(&str) -> Option<ThemeIndex>,
    list: &dyn Fn(&Listing) -> Vec<DirEntry>,
) -> Vec<ThemeSound> {
    let (_, dirs) = theme_dirs(theme, index_of);
    // id → playable, decided by the first directory that has it.
    let mut decided: HashMap<String, bool> = HashMap::new();
    let stereo = dirs
        .iter()
        .filter(|(_, d)| d.output_profile.is_empty() || d.output_profile == OUTPUT_PROFILE);
    for (theme, dir) in stereo {
        let listing = |locale: Option<&str>| {
            list(&Listing {
                theme: theme.as_str(),
                subdir: &dir.name,
                locale,
            })
        };
        let top = listing(None);
        // id → disabled, for this directory and its locale subdirectories.
        let mut here: HashMap<String, bool> = HashMap::new();
        let mut note = |entries: &[DirEntry]| {
            for (id, disabled) in entries
                .iter()
                .filter(|e| !e.is_dir)
                .filter_map(|e| sound_file_id(&e.name))
            {
                *here.entry(id.to_owned()).or_insert(false) |= disabled;
            }
        };
        note(&top);
        for locale in top.iter().filter(|e| e.is_dir && safe_name(&e.name)) {
            note(&listing(Some(locale.name.as_str())));
        }
        for (id, disabled) in here {
            decided.entry(id).or_insert(!disabled);
        }
    }
    let mut sounds: Vec<ThemeSound> = decided
        .into_iter()
        .filter(|(_, playable)| *playable)
        .map(|(id, _)| ThemeSound {
            name: readable_name(&id),
            id,
        })
        .collect();
    sounds.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    sounds
}

/// `bell.oga` → `("bell", false)`, `bell.disabled` → `("bell", true)`;
/// `None` for other extensions and for ids [`is_theme_id`] refuses.
fn sound_file_id(file: &str) -> Option<(&str, bool)> {
    let (id, ext) = file.rsplit_once('.')?;
    if !EXTENSIONS.contains(&ext) || !is_theme_id(id) {
        return None;
    }
    Some((id, ext == "disabled"))
}

/// `message-new-instant` → `Message new instant`.
pub fn readable_name(id: &str) -> String {
    let spaced = id.replace('-', " ");
    let mut chars = spaced.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Finds the file for `event`, in libcanberra's order: every stereo or
/// unprofiled subdirectory of `theme`, its ancestors (depth-first) and
/// `freedesktop`; then the theme's own root; then unthemed sounds. In each
/// place it tries every base dir, then the locales, then the extensions.
/// Only `event` itself matches: libcanberra would also try its
/// dash-shortened forms, which would play another sound than the one named.
///
/// `base_dirs` are data dirs (`$XDG_DATA_HOME`, then each `$XDG_DATA_DIRS`);
/// `/sounds` is appended. `locale` is `LC_MESSAGES` (`None` = `"C"`).
/// `index_of` returns a theme's parsed `index.theme`, `None` when it has none.
pub fn find_sound(
    event: &str,
    theme: &str,
    locale: Option<&str>,
    base_dirs: &[PathBuf],
    index_of: &dyn Fn(&str) -> Option<ThemeIndex>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<Sound> {
    if !safe_name(event) {
        return None;
    }
    let sounds: Vec<PathBuf> = base_dirs.iter().map(|d| d.join("sounds")).collect();
    let locales = locale_fallbacks(locale);
    let probe = |theme: &str, subdir: &str| -> Option<Sound> {
        for base in &sounds {
            for locale in &locales {
                for ext in EXTENSIONS {
                    let path = sound_path(base, theme, subdir, locale, event, ext);
                    if exists(&path) {
                        return Some(if ext == "disabled" {
                            Sound::Disabled
                        } else {
                            Sound::File(path)
                        });
                    }
                }
            }
        }
        None
    };

    let (root, dirs) = theme_dirs(theme, index_of);
    dirs.iter()
        .filter(|(_, d)| d.output_profile.is_empty() || d.output_profile == OUTPUT_PROFILE)
        .find_map(|(theme, d)| probe(theme, &d.name))
        .or_else(|| probe(&root, ""))
        .or_else(|| probe("", ""))
}

/// libcanberra's `load_theme_data`: the theme whose root is searched, and
/// the ordered `(theme, subdir)` list. A theme without an index is replaced
/// by `freedesktop`.
fn theme_dirs(
    theme: &str,
    index_of: &dyn Fn(&str) -> Option<ThemeIndex>,
) -> (String, Vec<(String, ThemeDir)>) {
    fn visit(
        name: &str,
        index_of: &dyn Fn(&str) -> Option<ThemeIndex>,
        seen: &mut HashSet<String>,
        dirs: &mut Vec<(String, ThemeDir)>,
    ) {
        if seen.len() >= MAX_THEMES || !safe_name(name) || seen.contains(name) {
            return;
        }
        let Some(index) = index_of(name) else {
            return;
        };
        seen.insert(name.to_owned());
        for dir in index.directories {
            let known = dirs.iter().any(|(t, d)| t == name && d.name == dir.name);
            if safe_subdir(&dir.name) && !known {
                dirs.push((name.to_owned(), dir));
            }
        }
        for parent in &index.inherits {
            visit(parent, index_of, seen, dirs);
        }
    }

    let root = if safe_name(theme) && index_of(theme).is_some() {
        theme
    } else {
        FALLBACK_THEME
    };
    let mut seen = HashSet::new();
    let mut dirs = Vec::new();
    visit(root, index_of, &mut seen, &mut dirs);
    if !seen.contains(FALLBACK_THEME) {
        // Like libcanberra, the fallback is loaded even past the cap.
        seen.clear();
        visit(FALLBACK_THEME, index_of, &mut seen, &mut dirs);
    }
    (root.to_owned(), dirs)
}

/// `base/theme/subdir/locale/name.ext`, skipping empty components and `.`.
fn sound_path(
    base: &Path,
    theme: &str,
    subdir: &str,
    locale: &str,
    name: &str,
    ext: &str,
) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in [theme, subdir, locale] {
        if !part.is_empty() && part != "." {
            path.push(part);
        }
    }
    path.push(format!("{name}.{ext}"));
    path
}

/// `(locale, before "@", before "_", "C", "")` without repeats, like
/// libcanberra's `find_sound_for_locale` (`""` = no locale directory).
fn locale_fallbacks(locale: Option<&str>) -> Vec<&str> {
    let mut chain = Vec::new();
    if let Some(l) = locale.filter(|l| safe_name(l)) {
        chain.push(l);
        chain.push(l.split_once('@').map_or(l, |(head, _)| head));
        chain.push(l.split_once('_').map_or(l, |(head, _)| head));
    }
    chain.extend(["C", ""]);
    let mut seen = Vec::new();
    chain.retain(|l| {
        let fresh = !seen.contains(l);
        seen.push(*l);
        fresh
    });
    chain
}

/// Whether `name` is a single path component that stays inside its parent:
/// not empty, `.` or `..`, and free of `/` and NUL. Use it for any
/// externally supplied name joined under a sounds directory.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// A theme subdirectory: a safe name, or `.` for the theme directory itself.
fn safe_subdir(name: &str) -> bool {
    name == "." || safe_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    const STEREO_INDEX: &str =
        "[Sound Theme]\nDirectories=stereo\n[stereo]\nOutputProfile=stereo\n";
    const FDO: &str = "/usr/share/sounds/freedesktop/stereo/message-new-instant.oga";

    struct World {
        indexes: HashMap<&'static str, ThemeIndex>,
        files: HashSet<PathBuf>,
    }

    impl World {
        fn new() -> Self {
            let mut indexes = HashMap::new();
            indexes.insert(FALLBACK_THEME, parse_index(STEREO_INDEX));
            Self {
                indexes,
                files: HashSet::new(),
            }
        }

        fn theme(mut self, name: &'static str, index: &str) -> Self {
            self.indexes.insert(name, parse_index(index));
            self
        }

        fn file(mut self, path: &str) -> Self {
            self.files.insert(PathBuf::from(path));
            self
        }

        fn find(&self, theme: &str, locale: Option<&str>) -> Option<Sound> {
            let index_of = |t: &str| self.indexes.get(t).cloned();
            let exists = |p: &Path| self.files.contains(p);
            let bases = [
                PathBuf::from("/xdg-data-home/.local/share"),
                PathBuf::from("/usr/share"),
            ];
            find_sound(EVENT_ID, theme, locale, &bases, &index_of, &exists)
        }
    }

    fn file(path: &str) -> Option<Sound> {
        Some(Sound::File(PathBuf::from(path)))
    }

    fn inheriting(parents: &str) -> String {
        format!("[Sound Theme]\nInherits={parents}\nDirectories=stereo\n[stereo]\nOutputProfile=stereo\n")
    }

    #[test]
    fn index_parsing_records_each_directory_profile() {
        let idx = parse_index(
            "# c\n[Sound Theme]\nInherits = a, b ,\nDirectories=stereo,5.1,plain\n[stereo]\nOutputProfile=stereo\n[5.1]\nOutputProfile=5.1\n",
        );
        assert_eq!(idx.inherits, vec!["a", "b"]);
        let dirs: Vec<(&str, &str)> = idx
            .directories
            .iter()
            .map(|d| (d.name.as_str(), d.output_profile.as_str()))
            .collect();
        assert_eq!(
            dirs,
            vec![("stereo", "stereo"), ("5.1", "5.1"), ("plain", "")]
        );
    }

    #[test]
    fn the_selected_theme_comes_first_then_freedesktop() {
        let ocean = "/usr/share/sounds/ocean/stereo/message-new-instant.oga";
        let w = World::new().theme("ocean", STEREO_INDEX).file(FDO);
        assert_eq!(w.find("ocean", None), file(FDO));
        assert_eq!(w.find("no-such-theme", None), file(FDO));
        assert_eq!(w.file(ocean).find("ocean", None), file(ocean));
    }

    #[test]
    fn a_parent_theme_wins_over_freedesktop() {
        let parent = "/usr/share/sounds/parent/stereo/message-new-instant.oga";
        let w = World::new()
            .theme("child", &inheriting("parent"))
            .theme("parent", STEREO_INDEX)
            .file(FDO)
            .file(parent);
        assert_eq!(w.find("child", None), file(parent));
    }

    #[test]
    fn inheritance_is_depth_first_and_recursive() {
        let grand = "/usr/share/sounds/grand/stereo/message-new-instant.oga";
        let b = "/usr/share/sounds/b/stereo/message-new-instant.oga";
        let w = World::new()
            .theme("child", &inheriting("a, b"))
            .theme("a", &inheriting("grand"))
            .theme("b", STEREO_INDEX)
            .theme("grand", STEREO_INDEX)
            .file(FDO)
            .file(b)
            .file(grand);
        assert_eq!(w.find("child", None), file(grand), "a's parent before b");
    }

    #[test]
    fn cycles_and_missing_parents_are_harmless() {
        let w = World::new()
            .theme("a", &inheriting("b"))
            .theme("b", &inheriting("a"))
            .file(FDO);
        assert_eq!(w.find("a", None), file(FDO));
        let parent = "/usr/share/sounds/parent/stereo/message-new-instant.oga";
        let w = World::new()
            .theme("child", &inheriting("gone, parent"))
            .theme("parent", STEREO_INDEX)
            .file(parent);
        assert_eq!(w.find("child", None), file(parent));
    }

    #[test]
    fn the_inheritance_chain_is_capped() {
        let mut w = World::new();
        let names = ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "t9"];
        for pair in names.windows(2) {
            w = w.theme(pair[0], &inheriting(pair[1]));
        }
        w = w
            .theme("t9", STEREO_INDEX)
            .file("/usr/share/sounds/t9/stereo/message-new-instant.oga")
            .file(FDO);
        assert_eq!(
            w.find("t0", None),
            file(FDO),
            "themes past the cap are never searched"
        );
    }

    #[test]
    fn a_shorter_name_never_stands_in_for_the_id() {
        let short = "/usr/share/sounds/t/stereo/message.oga";
        let w = World::new().theme("t", STEREO_INDEX).file(FDO).file(short);
        assert_eq!(
            w.find("t", None),
            file(FDO),
            "the full name in a later theme"
        );
        let w = World::new().theme("t", STEREO_INDEX).file(short);
        assert_eq!(
            w.find("t", None),
            None,
            "a shorter name alone is not the sound"
        );
    }

    #[test]
    fn base_dirs_outrank_locales() {
        let home_c =
            "/xdg-data-home/.local/share/sounds/freedesktop/stereo/C/message-new-instant.oga";
        let w = World::new().file(home_c).file(FDO);
        assert_eq!(w.find("freedesktop", None), file(home_c));
        let w = World::new()
            .file("/usr/share/sounds/freedesktop/stereo/C/message.oga")
            .file(FDO);
        assert_eq!(
            w.find("freedesktop", None),
            file(FDO),
            "a shorter name in any locale never matches"
        );
    }

    #[test]
    fn locales_narrow_to_c_then_unlocalised() {
        let base = "/usr/share/sounds/freedesktop/stereo";
        let fr = format!("{base}/fr/message-new-instant.oga");
        let c = format!("{base}/C/message-new-instant.oga");
        let w = World::new().file(&c).file(&fr).file(FDO);
        assert_eq!(w.find("freedesktop", Some("fr_FR.UTF-8@euro")), file(&fr));
        assert_eq!(w.find("freedesktop", Some("de_DE")), file(&c));
        assert_eq!(w.find("freedesktop", None), file(&c));
    }

    #[test]
    fn unprofiled_directories_match_in_list_order_and_other_profiles_never() {
        let plain = "/usr/share/sounds/t/plain/message-new-instant.oga";
        let stereo = "/usr/share/sounds/t/stereo/message-new-instant.oga";
        let surround = "/usr/share/sounds/t/surround/message-new-instant.oga";
        let index = "[Sound Theme]\nDirectories=surround,plain,stereo\n[surround]\nOutputProfile=5.1\n[stereo]\nOutputProfile=stereo\n";
        let w = World::new()
            .theme("t", index)
            .file(surround)
            .file(stereo)
            .file(plain);
        assert_eq!(w.find("t", None), file(plain));
    }

    #[test]
    fn disabled_comes_first_and_extensions_follow_in_order() {
        let base = "/usr/share/sounds/freedesktop/stereo/message-new-instant";
        let w = World::new()
            .file(&format!("{base}.wav"))
            .file(&format!("{base}.ogg"));
        assert_eq!(w.find("freedesktop", None), file(&format!("{base}.ogg")));
        let w = w.file(&format!("{base}.oga"));
        assert_eq!(w.find("freedesktop", None), file(&format!("{base}.oga")));
        let w = w.file(&format!("{base}.disabled"));
        assert_eq!(w.find("freedesktop", None), Some(Sound::Disabled));
    }

    #[test]
    fn a_theme_can_disable_a_sound_freedesktop_has() {
        let w = World::new()
            .theme("quiet", STEREO_INDEX)
            .file(FDO)
            .file("/usr/share/sounds/quiet/stereo/message-new-instant.disabled");
        assert_eq!(w.find("quiet", None), Some(Sound::Disabled));
    }

    #[test]
    fn the_theme_root_then_unthemed_come_last() {
        let root = "/usr/share/sounds/t/message-new-instant.oga";
        let unthemed = "/usr/share/sounds/message-new-instant.wav";
        let w = World::new()
            .theme("t", STEREO_INDEX)
            .file(root)
            .file(unthemed);
        assert_eq!(w.find("t", None), file(root));
        let w = World::new().theme("t", STEREO_INDEX).file(unthemed);
        assert_eq!(w.find("t", None), file(unthemed));
        let w = World::new().theme("t", STEREO_INDEX).file(root).file(FDO);
        assert_eq!(
            w.find("t", None),
            file(FDO),
            "every theme subdir before the root"
        );
        assert_eq!(World::new().find("freedesktop", None), None);
    }

    #[test]
    fn a_custom_theme_lists_its_own_directory_as_dot() {
        let custom = "/xdg-data-home/.local/share/sounds/__custom/message-new-instant.oga";
        let w = World::new()
            .theme(
                "__custom",
                "[Sound Theme]\nInherits=freedesktop\nDirectories=.\n",
            )
            .file(FDO)
            .file(custom);
        assert_eq!(w.find("__custom", None), file(custom));
    }

    #[test]
    fn unsafe_names_never_leave_the_sounds_tree() {
        let w = World::new()
            .theme(
                "evil",
                "[Sound Theme]\nInherits=../../etc,/abs\nDirectories=../x,stereo\n[stereo]\nOutputProfile=stereo\n",
            )
            .file(FDO)
            .file("/usr/share/sounds/../../etc/stereo/message-new-instant.oga")
            .file("/usr/share/sounds/evil/../x/message-new-instant.oga")
            .file("/usr/share/sounds/freedesktop/stereo/../../../z/message-new-instant.oga");
        assert_eq!(w.find("../../etc", None), file(FDO));
        assert_eq!(w.find("evil", None), file(FDO));
        assert_eq!(w.find("evil/..", None), file(FDO));
        assert_eq!(w.find("freedesktop", Some("../../../z")), file(FDO));
    }

    /// Lists `theme`'s sounds over `indexes` and `listings`, where each
    /// listing is `(theme, subdir, locale, names)` and a name ending in `/`
    /// is a directory.
    fn listed(
        theme: &str,
        indexes: &[(&str, &str)],
        listings: &[(&str, &str, Option<&str>, &str)],
    ) -> Vec<(String, String)> {
        let indexes: HashMap<String, ThemeIndex> = indexes
            .iter()
            .map(|(name, text)| ((*name).to_owned(), parse_index(text)))
            .collect();
        let shelf: HashMap<(String, String, Option<String>), Vec<DirEntry>> = listings
            .iter()
            .map(|(theme, subdir, locale, names)| {
                let entries = names
                    .split_whitespace()
                    .map(|n| match n.strip_suffix('/') {
                        Some(dir) => DirEntry {
                            name: dir.to_owned(),
                            is_dir: true,
                        },
                        None => DirEntry {
                            name: n.to_owned(),
                            is_dir: false,
                        },
                    })
                    .collect();
                (
                    (
                        (*theme).to_owned(),
                        (*subdir).to_owned(),
                        locale.map(str::to_owned),
                    ),
                    entries,
                )
            })
            .collect();
        let index_of = |t: &str| indexes.get(t).cloned();
        let list = |l: &Listing| {
            shelf
                .get(&(
                    l.theme.to_owned(),
                    l.subdir.to_owned(),
                    l.locale.map(str::to_owned),
                ))
                .cloned()
                .unwrap_or_default()
        };
        list_event_sounds(theme, &index_of, &list)
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect()
    }

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn every_sound_of_the_chain_is_listed_once_by_readable_name() {
        let child = inheriting("freedesktop");
        let got = listed(
            "child",
            &[("freedesktop", STEREO_INDEX), ("child", child.as_str())],
            &[
                (
                    "freedesktop",
                    "stereo",
                    None,
                    "bell.oga complete.oga message-new-instant.oga",
                ),
                (
                    "child",
                    "stereo",
                    None,
                    "bell.ogg dialog-warning.wav readme.txt",
                ),
            ],
        );
        assert_eq!(
            got,
            pairs(&[
                ("bell", "Bell"),
                ("complete", "Complete"),
                ("dialog-warning", "Dialog warning"),
                ("message-new-instant", "Message new instant"),
            ])
        );
    }

    #[test]
    fn the_first_theme_with_an_id_decides_whether_it_is_disabled() {
        let child = inheriting("freedesktop");
        let indexes = [("freedesktop", STEREO_INDEX), ("child", child.as_str())];
        let hidden = listed(
            "child",
            &indexes,
            &[
                ("child", "stereo", None, "bell.disabled"),
                ("freedesktop", "stereo", None, "bell.oga complete.oga"),
            ],
        );
        assert_eq!(hidden, pairs(&[("complete", "Complete")]));
        let shown = listed(
            "child",
            &indexes,
            &[
                ("child", "stereo", None, "bell.oga"),
                ("freedesktop", "stereo", None, "bell.disabled"),
            ],
        );
        assert_eq!(shown, pairs(&[("bell", "Bell")]));
    }

    #[test]
    fn disabled_wins_within_one_directory() {
        let got = listed(
            "freedesktop",
            &[("freedesktop", STEREO_INDEX)],
            &[(
                "freedesktop",
                "stereo",
                None,
                "bell.oga bell.disabled complete.oga",
            )],
        );
        assert_eq!(got, pairs(&[("complete", "Complete")]));
    }

    #[test]
    fn locale_directories_add_their_sounds_once() {
        let got = listed(
            "freedesktop",
            &[("freedesktop", STEREO_INDEX)],
            &[
                ("freedesktop", "stereo", None, "C/ fr/ ../"),
                ("freedesktop", "stereo", Some("C"), "bell.oga"),
                (
                    "freedesktop",
                    "stereo",
                    Some("fr"),
                    "bell.oga service-login.oga",
                ),
            ],
        );
        assert_eq!(
            got,
            pairs(&[("bell", "Bell"), ("service-login", "Service login")])
        );
    }

    #[test]
    fn an_inherits_cycle_ends() {
        let (a, b) = (inheriting("b"), inheriting("a"));
        let got = listed(
            "a",
            &[
                ("freedesktop", STEREO_INDEX),
                ("a", a.as_str()),
                ("b", b.as_str()),
            ],
            &[
                ("a", "stereo", None, "x.oga"),
                ("b", "stereo", None, "y.oga"),
                ("freedesktop", "stereo", None, "z.oga"),
            ],
        );
        assert_eq!(got, pairs(&[("x", "X"), ("y", "Y"), ("z", "Z")]));
    }

    #[test]
    fn other_profiles_and_ids_a_choice_cannot_hold_are_skipped() {
        let index = "[Sound Theme]\nDirectories=surround,stereo\n[surround]\nOutputProfile=5.1\n[stereo]\nOutputProfile=stereo\n";
        let got = listed(
            "t",
            &[("freedesktop", STEREO_INDEX), ("t", index)],
            &[
                ("t", "surround", None, "surround-only.oga"),
                (
                    "t",
                    "stereo",
                    None,
                    "Bell.oga a.b.oga .oga bell.mp3 bell.oga",
                ),
            ],
        );
        assert_eq!(got, pairs(&[("bell", "Bell")]));
    }

    #[test]
    fn readable_names_replace_dashes_and_capitalise() {
        assert_eq!(readable_name("bell"), "Bell");
        assert_eq!(readable_name("message-new-instant"), "Message new instant");
        assert_eq!(readable_name("0-9"), "0 9");
        assert_eq!(readable_name(""), "");
    }
}
