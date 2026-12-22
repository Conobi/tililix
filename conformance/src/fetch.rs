//! Pinned downloads: verify first, extract safely, cache the verified tree.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// One pinned archive.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Pin {
    pub name: String,
    pub url: String,
    pub commit: String,
    pub sha256: String,
    pub size: u64,
    pub licence: String,
}

#[derive(Deserialize)]
struct PinFile {
    pin: Vec<Pin>,
}

/// Parses and validates `pins.toml`: https URLs, 64-digit lower-case hex hashes, a size.
pub fn parse_pins(text: &str) -> Result<Vec<Pin>, String> {
    let file: PinFile = toml::from_str(text).map_err(|e| e.to_string())?;
    for p in &file.pin {
        if !p.url.starts_with("https://") {
            return Err(format!("pin {}: the url must be https", p.name));
        }
        if p.sha256.len() != 64
            || !p
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(format!(
                "pin {}: sha256 must be 64 lower-case hex digits",
                p.name
            ));
        }
        if p.size == 0 || p.name.is_empty() || p.name.contains(['/', '\\', '.']) {
            return Err(format!(
                "pin {}: a plain name and a non-zero size are required",
                p.name
            ));
        }
    }
    Ok(file.pin)
}

/// Fetches `url` into the file `dest`.
pub trait Downloader {
    /// # Errors
    ///
    /// A message when the transfer fails.
    fn download(&self, url: &str, dest: &Path) -> Result<(), String>;
}

/// `curl`, https only, no other scheme after a redirect, bounded in time.
pub struct Curl;

impl Downloader for Curl {
    fn download(&self, url: &str, dest: &Path) -> Result<(), String> {
        let status = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--max-time",
                "300",
            ])
            .args([
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-filesize",
                "67108864",
                "--output",
            ])
            .arg(dest)
            .arg("--")
            .arg(url)
            .status()
            .map_err(|e| format!("curl: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("curl failed for {url}: {status}"))
        }
    }
}

/// The cache root: `$TILILIX_CONFORMANCE_CACHE`, else `$XDG_CACHE_HOME/tililix/conformance`, else
/// `$HOME/.cache/tililix/conformance`.
pub fn cache_root() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("TILILIX_CONFORMANCE_CACHE") {
        return Ok(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("XDG_CACHE_HOME") {
        return Ok(PathBuf::from(d).join("tililix/conformance"));
    }
    let home = std::env::var_os("HOME").ok_or("no HOME and no TILILIX_CONFORMANCE_CACHE")?;
    Ok(PathBuf::from(home).join(".cache/tililix/conformance"))
}

const MAX_ENTRIES: usize = 5000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The lower-case hex sha256 of the file at `path`.
pub(crate) fn sha256_of(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let (mut hasher, mut buf) = (Sha256::new(), vec![0u8; 64 * 1024]);
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let (mut entries, mut bytes) = (0usize, 0u64);
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        entries += 1;
        bytes += entry.size();
        if entries > MAX_ENTRIES || bytes > MAX_BYTES {
            return Err("archive over its entry or size cap".to_owned());
        }
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            return Err("unsafe archive: links are refused".to_owned());
        }
        if !(kind.is_file() || kind.is_dir()) {
            continue;
        }
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let safe = path.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        if !safe {
            return Err(format!(
                "unsafe archive: member {} would escape",
                path.display()
            ));
        }
        if !entry.unpack_in(into).map_err(|e| e.to_string())? {
            return Err(format!(
                "unsafe archive: member {} would escape",
                path.display()
            ));
        }
    }
    Ok(())
}

type Manifest = std::collections::BTreeMap<PathBuf, String>;

/// Relative path and sha256 of every regular file the archive would extract, read in memory.
fn archive_manifest(archive: &Path) -> Result<Manifest, String> {
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut out = Manifest::new();
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let clean: PathBuf = path
            .components()
            .filter(|c| matches!(c, std::path::Component::Normal(_)))
            .collect();
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = entry.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        out.insert(
            clean,
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        );
    }
    Ok(out)
}

/// The same listing for a directory on disk; anything that is not a plain file or directory
/// (a symlink, a device) is an error.
fn tree_manifest(root: &Path, dir: &Path, out: &mut Manifest) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let kind = fs::symlink_metadata(&path)
            .map_err(|e| e.to_string())?
            .file_type();
        if kind.is_dir() {
            tree_manifest(root, &path, out)?;
        } else if kind.is_file() {
            let rel = path.strip_prefix(root).map_err(|e| e.to_string())?;
            out.insert(rel.to_path_buf(), sha256_of(&path)?);
        } else {
            return Err(format!("{} is not a plain file", path.display()));
        }
    }
    Ok(())
}

/// Whether the cached archive still hashes to the pin and the extracted tree is exactly what that
/// archive holds: a marker file alone proves nothing about what Python is about to import.
fn cache_is_intact(pin: &Pin, dir: &Path, tree: &Path) -> bool {
    let archive = dir.join("archive");
    let intact = || -> Result<bool, String> {
        if fs::metadata(&archive).map_err(|e| e.to_string())?.len() != pin.size
            || sha256_of(&archive)? != pin.sha256
        {
            return Ok(false);
        }
        let mut on_disk = Manifest::new();
        tree_manifest(tree, tree, &mut on_disk)?;
        Ok(on_disk == archive_manifest(&archive)?)
    };
    intact().unwrap_or(false)
}

/// The verified, extracted tree of `pin` under `cache`, downloading it first when needed.
/// The size and sha256 are checked before anything is extracted; a mismatch deletes the
/// download and leaves no directory behind.
///
/// # Errors
///
/// A message naming the failed check.
pub fn ensure(pin: &Pin, cache: &Path, dl: &dyn Downloader) -> Result<PathBuf, String> {
    let dir = cache.join(format!("{}-{}", pin.name, &pin.sha256[..12]));
    let tree = dir.join("tree");
    if dir.join("VERIFIED").is_file() && tree.is_dir() && cache_is_intact(pin, &dir, &tree) {
        return Ok(tree);
    }
    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let result = (|| {
        let archive = dir.join("archive");
        dl.download(&pin.url, &archive)?;
        let size = fs::metadata(&archive).map_err(|e| e.to_string())?.len();
        if size != pin.size {
            return Err(format!("{}: size {size}, pinned {}", pin.name, pin.size));
        }
        let got = sha256_of(&archive)?;
        if got != pin.sha256 {
            return Err(format!("{}: sha256 {got}, pinned {}", pin.name, pin.sha256));
        }
        fs::create_dir(&tree).map_err(|e| e.to_string())?;
        extract(&archive, &tree)?;
        fs::write(dir.join("VERIFIED"), &pin.sha256).map_err(|e| e.to_string())
    })();
    match result {
        Ok(()) => Ok(tree),
        Err(e) => {
            let _ = fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}
