//! Private scratch directories for child processes: created race-free, removed on drop.

use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

/// A directory this process just created (mode 0700, random name), removed with its contents on
/// drop. Only a directory created here is ever removed, never a path found on disk.
#[derive(Debug)]
pub struct Scratch {
    path: PathBuf,
}

fn random_hex() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("/dev/urandom: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Scratch {
    /// Creates `<base>/tililix-conformance-<tag>-<random>` with `create_dir`, retrying a fresh
    /// name when one already exists. `base` must exist: it is never created.
    ///
    /// # Errors
    ///
    /// The creation error, or sixteen names in a row that already existed.
    pub fn create(base: &Path, tag: &str) -> Result<Self, String> {
        for _ in 0..16 {
            let path = base.join(format!("tililix-conformance-{tag}-{}", random_hex()?));
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err("no free scratch directory name after 16 tries".to_owned())
    }

    /// The directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
