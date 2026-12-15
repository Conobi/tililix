//! Committed conformance data stays small: no vendored corpora, no golden dumps of megabytes.

use std::path::{Path, PathBuf};

const FILE_CAP: u64 = 128 * 1024;
const CASES_CAP: u64 = 1024 * 1024;
const SMALL_CAP: u64 = 64 * 1024;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn tracked(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        if path.is_dir() {
            tracked(&path, out);
        } else {
            out.push((path.clone(), std::fs::metadata(&path).unwrap().len()));
        }
    }
}

/// Every file under the directory, except the lock file (generated, not data).
fn over_cap(dir: &Path, cap: u64) -> Vec<String> {
    let mut files = Vec::new();
    tracked(dir, &mut files);
    files
        .into_iter()
        .filter(|(p, n)| *n > cap && p.file_name().is_some_and(|f| f != "Cargo.lock"))
        .map(|(p, n)| format!("{} is {n} bytes", p.display()))
        .collect()
}

#[test]
fn conformance_data_size_budget() {
    assert!(
        over_cap(&root(), FILE_CAP).is_empty(),
        "{:?}",
        over_cap(&root(), FILE_CAP)
    );
    let mut cases = Vec::new();
    tracked(&root().join("cases"), &mut cases);
    let total: u64 = cases.iter().map(|(_, n)| n).sum();
    assert!(total <= CASES_CAP, "cases/ is {total} bytes");
    for name in [
        "pins.toml",
        "divergences.toml",
        "esctest-baseline.toml",
        "esctest-known.toml",
    ] {
        let len = std::fs::metadata(root().join(name))
            .map(|m| m.len())
            .unwrap_or(0);
        assert!(len <= SMALL_CAP, "{name} is {len} bytes");
    }
}

#[test]
fn the_budget_check_can_fail() {
    let dir = std::env::temp_dir().join(format!("tililix-conf-budget-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("big.toml"), vec![b'x'; (FILE_CAP + 1) as usize]).unwrap();
    assert_eq!(over_cap(&dir, FILE_CAP).len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}
