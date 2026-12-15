//! Pinned downloads: a file enters the cache only after its sha256 matched.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cache::CacheError;
use crate::pins::Pin;

/// The download step, a parameter so tests need no network: fetches `url` into `dest`.
pub type Downloader<'a> = dyn Fn(&str, &Path) -> io::Result<()> + 'a;

/// Why a pinned file could not be provided.
#[derive(Debug)]
pub enum FetchError {
    /// No usable cache directory.
    Cache(CacheError),
    /// Reading or writing the cache failed.
    Io(io::Error),
    /// The downloader failed; the message names the cause.
    Download(String),
    /// The bytes do not have the pinned hash; the file was discarded.
    HashMismatch {
        /// Cache file name.
        name: &'static str,
        /// The pinned hash.
        expected: &'static str,
        /// The hash of what arrived.
        actual: String,
    },
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::Cache(e) => write!(f, "{e}"),
            FetchError::Io(e) => write!(f, "{e}"),
            FetchError::Download(e) => write!(f, "download failed: {e}"),
            FetchError::HashMismatch {
                name,
                expected,
                actual,
            } => write!(
                f,
                "{name} has sha256 {actual}, the pin says {expected}; the file was discarded"
            ),
        }
    }
}

impl std::error::Error for FetchError {}

impl From<io::Error> for FetchError {
    fn from(e: io::Error) -> Self {
        FetchError::Io(e)
    }
}

impl From<CacheError> for FetchError {
    fn from(e: CacheError) -> Self {
        FetchError::Cache(e)
    }
}

/// Lower-case hex sha256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The cached copy of `pin` in `dir`, when it exists and has the pinned hash.
pub fn cached(pin: &Pin, dir: &Path) -> Option<PathBuf> {
    let path = dir.join(pin.name);
    let bytes = fs::read(&path).ok()?;
    (sha256_hex(&bytes) == pin.sha256).then_some(path)
}

/// Provides `pin` in `dir`: the cached copy when its hash is right, else a fresh download
/// that is renamed into place only after the hash matched. A file with another hash is
/// deleted, so the cache never holds data that was not pinned.
pub fn fetch_verified(
    pin: &Pin,
    dir: &Path,
    download: &Downloader<'_>,
) -> Result<PathBuf, FetchError> {
    if let Some(path) = cached(pin, dir) {
        return Ok(path);
    }
    fs::create_dir_all(dir)?;
    let dest = dir.join(pin.name);
    let part = dir.join(format!("{}.part", pin.name));
    let _ = fs::remove_file(&dest);
    // A stale or planted `.part` (a symlink, say) is removed itself, never followed; the
    // downloader then writes to a regular file this process just created.
    match fs::remove_file(&part) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)?;
    if let Err(e) = download(pin.url, &part) {
        let _ = fs::remove_file(&part);
        return Err(FetchError::Download(e.to_string()));
    }
    let actual = sha256_hex(&fs::read(&part)?);
    if actual != pin.sha256 {
        let _ = fs::remove_file(&part);
        return Err(FetchError::HashMismatch {
            name: pin.name,
            expected: pin.sha256,
            actual,
        });
    }
    fs::rename(&part, &dest)?;
    Ok(dest)
}

/// The real downloader: `curl`, https only (redirects included), a size cap, no output but
/// the file. The URLs come from `pins`, never from the command line.
pub fn curl(url: &str, dest: &Path) -> io::Result<()> {
    let status = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--max-filesize",
            "4194304",
            "--output",
        ])
        .arg(dest)
        .arg("--url")
        .arg(url)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("curl exited with {status}")))
    }
}
