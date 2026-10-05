//! Temp dirs and just enough header bytes for the sniffer. No test file
//! holds audible data.

use std::path::{Path, PathBuf};

/// A fresh directory under the system temp dir, removed on drop.
pub(crate) struct TempDir(pub PathBuf);

impl TempDir {
    pub(crate) fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("tililix-sound-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&path).expect("temp dir");
        Self(path)
    }

    /// Writes `bytes` at `relative`, creating its parent directories.
    pub(crate) fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dirs");
        }
        std::fs::write(&path, bytes).expect("write");
        path
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The first page of an Ogg Vorbis stream: its packet is the Vorbis id header.
pub(crate) fn ogg_vorbis() -> Vec<u8> {
    let mut page = b"OggS".to_vec();
    page.extend([0, 0x02]);
    page.extend([0; 20]);
    page.extend([1, 30]);
    page.extend(b"\x01vorbis");
    page.resize(page.len() + 23, 0);
    page
}

/// A 16-bit mono PCM WAV with one silent sample.
pub(crate) fn pcm_wav() -> Vec<u8> {
    let mut fmt = Vec::new();
    fmt.extend(1u16.to_le_bytes());
    fmt.extend(1u16.to_le_bytes());
    fmt.extend(44_100u32.to_le_bytes());
    fmt.extend(88_200u32.to_le_bytes());
    fmt.extend(2u16.to_le_bytes());
    fmt.extend(16u16.to_le_bytes());
    let mut body = b"WAVEfmt ".to_vec();
    body.extend(16u32.to_le_bytes());
    body.extend(fmt);
    body.extend(b"data");
    body.extend(2u32.to_le_bytes());
    body.extend([0, 0]);
    let mut file = b"RIFF".to_vec();
    file.extend(u32::try_from(body.len()).expect("small").to_le_bytes());
    file.extend(body);
    file
}

/// An ID3v2-tagged MP3, the kind that aborted GStreamer: a 10-byte tag, then
/// an MPEG-1 Layer III frame header.
pub(crate) fn id3_mp3() -> Vec<u8> {
    let mut bytes = b"ID3\x04\x00\x00\x00\x00\x00\x0a".to_vec();
    bytes.extend([0; 10]);
    bytes.extend([0xFF, 0xFB, 0x90, 0x64]);
    bytes.resize(bytes.len() + 400, 0);
    bytes
}
