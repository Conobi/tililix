//! Checks a custom sound file when it is picked and before each play:
//! absolute path, a regular file once symlinks are followed, at most 5 MiB,
//! and Ogg Vorbis or PCM WAV by content. It runs on the sound worker (or,
//! before the worker exists, on a short-lived thread), never on the GTK
//! thread.
//!
//! The guarantee is that a file failing these checks never reaches a decoder.
//! A file swapped between this check and libcanberra opening it is not
//! re-checked; the path comes from the user's own config.

use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use tililix_core::notify::{
    classify, is_file_path, FileStamp, Sniffed, MAX_SOUND_FILE_BYTES, SNIFF_BYTES,
};
use tililix_i18n::{gettext_in, gettext_in_f, Lang};

/// Why a custom sound file is refused. Shown on the preferences row (in the
/// session language, through [`FileProblem::message`]) and in log lines (in
/// English, through `Display`) after the path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum FileProblem {
    NotAbsolute,
    NotUtf8,
    NotStorable,
    /// System text, inserted as is.
    Unreadable(String),
    NotRegular,
    TooLarge,
    /// A format name ("MP3", "Ogg Opus"), inserted as is.
    Unsupported(&'static str),
    UnknownFormat,
    /// The sound thread did not answer in time; says nothing of the file.
    CheckTimedOut,
    /// No thread could read the file; says nothing of the file.
    CheckUnavailable,
}

impl FileProblem {
    /// Why the file is refused, after "<file path>: ", in `lang`.
    pub(crate) fn message(&self, lang: Lang) -> String {
        match self {
            // Translators: [error] Preferences › Sound row. After “<file path>: ”. The chosen path does not start at the root folder.
            Self::NotAbsolute => gettext_in(lang, "The path isn't absolute"),
            // Translators: [error] Preferences › Sound row. After “<file path>: ”. The file's name is not valid text.
            Self::NotUtf8 => gettext_in(lang, "The file name isn't valid UTF-8"),
            Self::NotStorable => gettext_in(
                lang,
                // Translators: [error] Preferences › Sound row. After “<file path>: ”. The path cannot be written to the settings file.
                "The settings can't store this path: it is too long or has control characters",
            ),
            Self::Unreadable(why) => gettext_in_f(
                lang,
                // Translators: [error] Preferences › Sound row. After “<file path>: ”. The file could not be opened or read. {reason}: the system's error, e.g. `permission denied`.
                "The file can't be read ({reason})",
                &[("reason", why)],
            ),
            // Translators: [error] Preferences › Sound row. After “<file path>: ”. The chosen file is not a regular file (a folder, a device).
            Self::NotRegular => gettext_in(lang, "This isn't a regular file"),
            // Translators: [error] Preferences › Sound row. After “<file path>: ”. The file is over the size limit; keep “MiB” or use your language's unit symbol.
            Self::TooLarge => gettext_in(lang, "The file is larger than 5 MiB"),
            Self::Unsupported(format) => gettext_in_f(
                lang,
                // Translators: [error] Preferences › Sound row. After “<file path>: ”. Keep “Ogg Vorbis” and “WAV”: format names. {format}: the file's format, e.g. `MP3`.
                "{format} isn't supported for event sounds — convert it to Ogg Vorbis or WAV",
                &[("format", format)],
            ),
            Self::UnknownFormat => gettext_in(
                lang,
                // Translators: [error] Preferences › Sound row. After “<file path>: ”. The file's content is no known sound format. Keep “Ogg Vorbis” and “WAV”: format names.
                "This file isn't Ogg Vorbis or WAV — convert it to one of them",
            ),
            // Translators: [error] Preferences › Sound row. After “<file path>: ”. The check took too long; says nothing about the file.
            Self::CheckTimedOut => gettext_in(lang, "Couldn't check this file right now"),
            Self::CheckUnavailable => gettext_in(
                lang,
                // Translators: [error] Preferences › Sound row. After “<file path>: ”. No background task could read the file; says nothing about the file.
                "Couldn't check this file right now (no thread could read it)",
            ),
        }
    }
}

impl std::fmt::Display for FileProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Lang::English))
    }
}

/// Checks `path` and returns what identifies this version of the file.
pub(crate) fn check_file(path: &Path) -> Result<FileStamp, FileProblem> {
    if !path.is_absolute() {
        return Err(FileProblem::NotAbsolute);
    }
    let unreadable = |e: std::io::Error| FileProblem::Unreadable(e.to_string());
    let usable = |meta: &fs::Metadata| {
        if !meta.is_file() {
            Err(FileProblem::NotRegular)
        } else if meta.len() > MAX_SOUND_FILE_BYTES {
            Err(FileProblem::TooLarge)
        } else {
            Ok(())
        }
    };
    // Non-blocking: opening a FIFO for reading would otherwise wait for a
    // writer. The flag does not change reads of a regular file.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(unreadable)?;
    // Judge what was opened (`fstat`), so a swapped path changes nothing.
    let meta = file.metadata().map_err(unreadable)?;
    usable(&meta)?;
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    file.take(SNIFF_BYTES as u64)
        .read_to_end(&mut head)
        .map_err(unreadable)?;
    match classify(&head) {
        Sniffed::Supported(_) => Ok(FileStamp {
            modified: meta.modified().ok(),
            size: meta.len(),
        }),
        Sniffed::Unsupported(name) => Err(FileProblem::Unsupported(name)),
        Sniffed::Unknown => Err(FileProblem::UnknownFormat),
    }
}

/// [`check_file`] for a file picked in the preferences, which must also be
/// a path the config parser accepts, so a pick always survives a reload.
pub(crate) fn check_choice(path: &Path) -> Result<FileStamp, FileProblem> {
    let Some(raw) = path.to_str() else {
        return Err(FileProblem::NotUtf8);
    };
    if !path.is_absolute() {
        return Err(FileProblem::NotAbsolute);
    }
    if !is_file_path(raw) {
        return Err(FileProblem::NotStorable);
    }
    check_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_sound::test_files::{id3_mp3, ogg_vorbis, pcm_wav, TempDir};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use tililix_core::notify::SoundUse;

    #[test]
    fn file_problems_render_english_by_default() {
        assert_eq!(
            FileProblem::Unsupported("MP3").to_string(),
            "MP3 isn't supported for event sounds — convert it to Ogg Vorbis or WAV"
        );
        assert_eq!(
            FileProblem::TooLarge.message(tililix_i18n::Lang::English),
            "The file is larger than 5 MiB"
        );
    }

    #[test]
    fn supported_files_pass_even_through_a_link() {
        let dir = TempDir::new();
        let ogg = dir.write("ding.OGA", &ogg_vorbis());
        assert!(check_file(&ogg).is_ok());
        let wav = dir.write("ding.wav", &pcm_wav());
        assert!(check_file(&wav).is_ok());
        let link = dir.path().join("link.wav");
        std::os::unix::fs::symlink(&ogg, &link).expect("symlink");
        assert!(check_file(&link).is_ok(), "the link's target is what plays");
    }

    #[test]
    fn a_link_is_judged_by_its_target() {
        let dir = TempDir::new();
        let big = dir.path().join("big.bin");
        fs::File::create(&big)
            .and_then(|f| f.set_len(MAX_SOUND_FILE_BYTES + 1))
            .expect("sparse file");
        let to_big = dir.path().join("small.ogg");
        std::os::unix::fs::symlink(&big, &to_big).expect("symlink");
        assert_eq!(check_file(&to_big), Err(FileProblem::TooLarge));
        let to_dir = dir.path().join("dir.ogg");
        std::os::unix::fs::symlink(dir.path(), &to_dir).expect("symlink");
        assert_eq!(check_file(&to_dir), Err(FileProblem::NotRegular));
        let dangling = dir.path().join("dangling.ogg");
        std::os::unix::fs::symlink(dir.path().join("nowhere"), &dangling).expect("symlink");
        assert!(matches!(
            check_file(&dangling),
            Err(FileProblem::Unreadable(_))
        ));
    }

    #[test]
    fn unusable_files_are_refused() {
        let dir = TempDir::new();
        let folder = dir.path().join("folder.oga");
        fs::create_dir(&folder).expect("dir");
        assert_eq!(check_file(&folder), Err(FileProblem::NotRegular));
        let fifo = dir.path().join("pipe.ogg");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo");
        assert!(made.success());
        assert_eq!(
            check_file(&fifo),
            Err(FileProblem::NotRegular),
            "a FIFO would block"
        );
        assert!(matches!(
            check_file(&dir.path().join("gone.ogg")),
            Err(FileProblem::Unreadable(_))
        ));
        assert_eq!(
            check_file(Path::new("relative.ogg")),
            Err(FileProblem::NotAbsolute)
        );
    }

    #[test]
    fn content_decides_and_names_what_to_convert() {
        let dir = TempDir::new();
        let mp3 = dir.write("notif-msn.mp3", &id3_mp3());
        assert_eq!(check_file(&mp3), Err(FileProblem::Unsupported("MP3")));
        assert_eq!(
            check_file(&mp3)
                .err()
                .map(|p| p.message(Lang::Ui))
                .as_deref(),
            Some("MP3 isn't supported for event sounds — convert it to Ogg Vorbis or WAV")
        );
        let renamed = dir.write("renamed.ogg", &id3_mp3());
        assert_eq!(
            check_file(&renamed),
            Err(FileProblem::Unsupported("MP3")),
            "the name is not trusted"
        );
        let text = dir.write("notes.wav", b"just text\n");
        assert_eq!(check_file(&text), Err(FileProblem::UnknownFormat));
        let empty = dir.write("empty.oga", b"");
        assert_eq!(check_file(&empty), Err(FileProblem::UnknownFormat));
    }

    #[test]
    fn a_chosen_file_must_have_a_utf8_name() {
        let path = Path::new(OsStr::from_bytes(b"/tmp/\xffding.ogg"));
        assert_eq!(check_choice(path), Err(FileProblem::NotUtf8));
        let dir = TempDir::new();
        let ok = dir.write("ding.oga", &ogg_vorbis());
        assert!(check_choice(&ok).is_ok());
    }

    #[test]
    fn a_chosen_file_must_be_a_path_the_settings_accept() {
        let dir = TempDir::new();
        for name in [
            "evil\u{202E}gpj.ogg",
            "evil\u{2066}x.ogg",
            "line\nbreak.ogg",
            "zero\u{200B}width.ogg",
            "para\u{2029}sep.ogg",
        ] {
            let path = dir.write(name, &ogg_vorbis());
            assert!(check_file(&path).is_ok(), "{name:?} plays from the config");
            assert_eq!(
                check_choice(&path),
                Err(FileProblem::NotStorable),
                "{name:?}"
            );
            let raw = path.to_str().expect("utf-8");
            assert!(tililix_core::notify::SoundChoice::parse(raw, SoundUse::Bell).is_err());
        }
        let long = PathBuf::from(format!("/{}", "a".repeat(4096)));
        assert_eq!(check_choice(&long), Err(FileProblem::NotStorable));
        assert_eq!(
            check_choice(Path::new("relative.ogg")),
            Err(FileProblem::NotAbsolute)
        );
        let ok = dir.write("ding \u{05D0}.oga", &ogg_vorbis());
        assert!(check_choice(&ok).is_ok());
        let raw = ok.to_str().expect("utf-8");
        assert_eq!(
            tililix_core::notify::SoundChoice::parse(raw, SoundUse::Bell),
            Ok(tililix_core::notify::SoundChoice::File(ok.clone())),
            "what can be picked, the config accepts"
        );
    }

    #[test]
    fn the_stamp_follows_the_file() {
        let dir = TempDir::new();
        let path = dir.write("ding.oga", &ogg_vorbis());
        let first = check_file(&path).expect("ok");
        assert_eq!(first.size, ogg_vorbis().len() as u64);
        let mut longer = ogg_vorbis();
        longer.extend([0; 10]);
        dir.write("ding.oga", &longer);
        let second = check_file(&path).expect("ok");
        assert_ne!(first, second, "a rewritten file gets a new cache name");
    }
}
