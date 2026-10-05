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
use std::path::Path;

use tililix_core::notify::{classify, FileStamp, Sniffed, MAX_SOUND_FILE_BYTES, SNIFF_BYTES};

/// Why a custom sound file is refused. Shown on the preferences row and in
/// log lines after the path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum FileProblem {
    #[error("The path isn't absolute")]
    NotAbsolute,
    #[error("The file name isn't valid UTF-8")]
    NotUtf8,
    #[error("The file can't be read ({0})")]
    Unreadable(String),
    #[error("This isn't a regular file")]
    NotRegular,
    #[error("The file is larger than 5 MiB")]
    TooLarge,
    #[error("{0} isn't supported for event sounds — convert it to Ogg Vorbis or WAV")]
    Unsupported(&'static str),
    #[error("This file isn't Ogg Vorbis or WAV — convert it to one of them")]
    UnknownFormat,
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
    // `stat` first: opening a FIFO would block.
    usable(&fs::metadata(path).map_err(unreadable)?)?;
    let file = fs::File::open(path).map_err(unreadable)?;
    // Judge what was opened, in case the path changed since the `stat`.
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
/// storable in TOML.
pub(crate) fn check_choice(path: &Path) -> Result<FileStamp, FileProblem> {
    if path.to_str().is_none() {
        return Err(FileProblem::NotUtf8);
    }
    check_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_sound::test_files::{id3_mp3, ogg_vorbis, pcm_wav, TempDir};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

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
            check_file(&mp3).err().map(|p| p.to_string()).as_deref(),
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
