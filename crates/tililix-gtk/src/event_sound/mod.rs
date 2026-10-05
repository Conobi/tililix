//! Event sounds (the bell's and the notification's), played through
//! libcanberra on one worker thread, as mutter, KDE and kitty play theirs.
//! Formats are Ogg Vorbis and PCM WAV only; nothing here is a general media
//! pipeline.

mod file;
mod theme;
mod worker;

#[cfg(test)]
pub(crate) mod test_files;
