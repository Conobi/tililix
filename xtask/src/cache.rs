//! Where fetched Unicode and test data live: always outside the repository.
//!
//! Order: `$TILILIX_XTASK_CACHE` (absolute), else `$XDG_CACHE_HOME/tililix/ucd`
//! (ignored when relative), else `$HOME/.cache/tililix/ucd`. Empty values count as
//! unset. A result with a `..` component, or one that resolves (symlinks of its longest
//! existing ancestor followed) into the repository, is refused: data fetched from the
//! network must never become a tracked file by accident.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Environment variable that overrides the cache location.
pub const OVERRIDE_ENV: &str = "TILILIX_XTASK_CACHE";

/// Why no cache directory could be chosen.
#[derive(Debug, PartialEq, Eq)]
pub enum CacheError {
    /// None of the override, `XDG_CACHE_HOME` or `HOME` gave an absolute path.
    NoHome,
    /// The override is not an absolute path.
    Relative(PathBuf),
    /// The path contains a `..` component, so its real place cannot be judged lexically.
    ParentComponent(PathBuf),
    /// The path is, or resolves to, a place inside the repository.
    InsideRepo {
        /// The refused cache path as configured.
        cache: PathBuf,
        /// The repository root it fell into.
        repo: PathBuf,
    },
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CacheError::NoHome => write!(
                f,
                "no cache directory: set {OVERRIDE_ENV}, XDG_CACHE_HOME or HOME to an absolute path"
            ),
            CacheError::Relative(p) => {
                write!(f, "{OVERRIDE_ENV} must be absolute, got `{}`", p.display())
            }
            CacheError::ParentComponent(p) => {
                write!(f, "the cache path `{}` must not contain `..`", p.display())
            }
            CacheError::InsideRepo { cache, repo } => write!(
                f,
                "the cache `{}` is inside the repository `{}`; fetched data must stay outside it",
                cache.display(),
                repo.display()
            ),
        }
    }
}

impl std::error::Error for CacheError {}

/// The cache directory for this process's environment and this repository.
pub fn cache_dir() -> Result<PathBuf, CacheError> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")));
    resolve(&|name| std::env::var_os(name), repo)
}

/// [`cache_dir`] with the environment and the repository root passed in, for tests.
pub fn resolve(
    get: &dyn Fn(&str) -> Option<OsString>,
    repo_root: &Path,
) -> Result<PathBuf, CacheError> {
    let set = |name: &str| get(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if let Some(path) = set(OVERRIDE_ENV) {
        if !path.is_absolute() {
            return Err(CacheError::Relative(path));
        }
        path
    } else if let Some(xdg) = set("XDG_CACHE_HOME").filter(|p| p.is_absolute()) {
        xdg.join("tililix").join("ucd")
    } else if let Some(home) = set("HOME").filter(|p| p.is_absolute()) {
        home.join(".cache").join("tililix").join("ucd")
    } else {
        return Err(CacheError::NoHome);
    };
    if base.components().any(|c| c == Component::ParentDir) {
        return Err(CacheError::ParentComponent(base));
    }
    if real_path(&base).starts_with(real_path(repo_root)) {
        return Err(CacheError::InsideRepo {
            cache: base,
            repo: repo_root.to_path_buf(),
        });
    }
    Ok(base)
}

/// `path` with the symlinks of its longest existing ancestor resolved; the part that
/// does not exist yet is appended unchanged.
fn real_path(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut missing: Vec<&OsStr> = Vec::new();
    loop {
        if let Ok(mut real) = existing.canonicalize() {
            real.extend(missing.iter().rev());
            return real;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    /// A fresh directory under the system temp dir, removed on drop.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let dir =
                std::env::temp_dir().join(format!("xtask-cache-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Tmp(dir)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(*v))
        }
    }

    const REPO: &str = "/nonexistent/repo";

    fn resolve_in(pairs: &[(&str, &str)]) -> Result<PathBuf, CacheError> {
        resolve(&env(pairs), Path::new(REPO))
    }

    #[test]
    fn the_override_wins_over_xdg_and_home() {
        let got = resolve_in(&[
            (OVERRIDE_ENV, "/data/ucd"),
            ("XDG_CACHE_HOME", "/xdg"),
            ("HOME", "/srv/u"),
        ]);
        assert_eq!(got, Ok(PathBuf::from("/data/ucd")));
    }

    #[test]
    fn xdg_cache_home_gets_tililix_ucd() {
        let got = resolve_in(&[("XDG_CACHE_HOME", "/xdg"), ("HOME", "/srv/u")]);
        assert_eq!(got, Ok(PathBuf::from("/xdg/tililix/ucd")));
    }

    #[test]
    fn home_is_the_last_resort() {
        assert_eq!(
            resolve_in(&[("HOME", "/srv/u")]),
            Ok(PathBuf::from("/srv/u/.cache/tililix/ucd"))
        );
    }

    #[test]
    fn a_relative_xdg_cache_home_is_ignored() {
        let got = resolve_in(&[("XDG_CACHE_HOME", "cache"), ("HOME", "/srv/u")]);
        assert_eq!(got, Ok(PathBuf::from("/srv/u/.cache/tililix/ucd")));
    }

    #[test]
    fn empty_values_count_as_unset() {
        let got = resolve_in(&[
            (OVERRIDE_ENV, ""),
            ("XDG_CACHE_HOME", ""),
            ("HOME", "/srv/u"),
        ]);
        assert_eq!(got, Ok(PathBuf::from("/srv/u/.cache/tililix/ucd")));
    }

    #[test]
    fn a_relative_override_is_refused() {
        assert_eq!(
            resolve_in(&[(OVERRIDE_ENV, "cache")]),
            Err(CacheError::Relative(PathBuf::from("cache")))
        );
    }

    #[test]
    fn no_variable_at_all_is_an_error() {
        assert_eq!(resolve_in(&[]), Err(CacheError::NoHome));
    }

    #[test]
    fn parent_components_are_refused() {
        let got = resolve_in(&[(OVERRIDE_ENV, "/data/../nonexistent/repo/cache")]);
        assert!(
            matches!(got, Err(CacheError::ParentComponent(_))),
            "{got:?}"
        );
    }

    #[test]
    fn a_cache_inside_the_repository_is_refused() {
        let tmp = Tmp::new("inside");
        let repo = tmp.0.join("repo");
        fs::create_dir_all(&repo).expect("mkdir");
        let cache = repo.join(".cache");
        let got = resolve(
            &env(&[(OVERRIDE_ENV, cache.to_str().expect("utf-8"))]),
            &repo,
        );
        assert!(matches!(got, Err(CacheError::InsideRepo { .. })), "{got:?}");
    }

    #[test]
    fn the_repository_root_itself_is_refused() {
        let tmp = Tmp::new("root");
        let repo = tmp.0.join("repo");
        fs::create_dir_all(&repo).expect("mkdir");
        let got = resolve(
            &env(&[(OVERRIDE_ENV, repo.to_str().expect("utf-8"))]),
            &repo,
        );
        assert!(matches!(got, Err(CacheError::InsideRepo { .. })), "{got:?}");
    }

    #[test]
    fn a_symlink_into_the_repository_is_refused() {
        let tmp = Tmp::new("link");
        let repo = tmp.0.join("repo");
        fs::create_dir_all(&repo).expect("mkdir");
        let link = tmp.0.join("elsewhere");
        symlink(&repo, &link).expect("symlink");
        let cache = link.join("not-yet-created");
        let got = resolve(
            &env(&[(OVERRIDE_ENV, cache.to_str().expect("utf-8"))]),
            &repo,
        );
        assert!(matches!(got, Err(CacheError::InsideRepo { .. })), "{got:?}");
    }

    #[test]
    fn a_sibling_that_shares_the_repository_name_prefix_is_accepted() {
        let tmp = Tmp::new("sibling");
        let repo = tmp.0.join("repo");
        let sibling = tmp.0.join("repo-cache");
        fs::create_dir_all(&repo).expect("mkdir");
        fs::create_dir_all(&sibling).expect("mkdir");
        let got = resolve(
            &env(&[(OVERRIDE_ENV, sibling.to_str().expect("utf-8"))]),
            &repo,
        );
        assert_eq!(got, Ok(sibling));
    }
}
