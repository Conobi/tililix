//! Which directory a pane opened from the UI starts in.

use std::path::{Path, PathBuf};

/// The first usable directory among, in order: an explicit request, the
/// source pane's directory, the profile's directory, this process's cwd.
///
/// Usable means absolute and accepted by `is_dir` (injected so this stays
/// free of I/O). Falls back to `/` when none is, so a stale or bogus
/// candidate only ever costs the directory, never the pane.
pub fn resolve(
    explicit: Option<&Path>,
    inherited: Option<&Path>,
    profile_dir: Option<&Path>,
    process_cwd: Option<&Path>,
    is_dir: impl Fn(&Path) -> bool,
) -> PathBuf {
    [explicit, inherited, profile_dir, process_cwd]
        .into_iter()
        .flatten()
        .find(|dir| dir.is_absolute() && is_dir(dir))
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<&Path> {
        Some(Path::new(s))
    }

    #[test]
    fn earlier_candidates_win() {
        let all = |_: &Path| true;
        assert_eq!(
            resolve(p("/e"), p("/i"), p("/p"), p("/c"), all),
            Path::new("/e")
        );
        assert_eq!(
            resolve(None, p("/i"), p("/p"), p("/c"), all),
            Path::new("/i")
        );
        assert_eq!(resolve(None, None, p("/p"), p("/c"), all), Path::new("/p"));
        assert_eq!(resolve(None, None, None, p("/c"), all), Path::new("/c"));
        assert_eq!(resolve(None, None, None, None, all), Path::new("/"));
    }

    #[test]
    fn missing_and_relative_candidates_are_skipped() {
        let only_p = |d: &Path| d == Path::new("/p") || d == Path::new("rel");
        assert_eq!(
            resolve(p("/gone"), p("rel"), p("/p"), p("/c"), only_p),
            Path::new("/p")
        );
        assert_eq!(
            resolve(p("/gone"), p("/x"), None, None, |_| false),
            Path::new("/")
        );
    }
}
