//! Downloads are accepted only with the pinned hash, and never leave a partial file.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use xtask::fetch::{fetch_verified, sha256_hex, FetchError};
use xtask::pins::Pin;

/// sha256 of the bytes `hello`.
const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
const PIN: Pin = Pin {
    name: "hello.txt",
    url: "https://example.invalid/hello.txt",
    sha256: HELLO,
};

/// A fresh directory under the system temp dir, removed on drop.
struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let dir = std::env::temp_dir().join(format!("xtask-fetch-{tag}-{}", std::process::id()));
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

#[test]
fn sha256_hex_matches_a_known_value() {
    assert_eq!(sha256_hex(b"hello"), HELLO);
}

#[test]
fn fetch_refuses_a_file_with_a_wrong_hash() {
    let dir = Tmp::new("wrong");
    let calls = Cell::new(0);
    let download = |_: &str, dest: &Path| {
        calls.set(calls.get() + 1);
        fs::write(dest, b"not hello")
    };
    let got = fetch_verified(&PIN, &dir.0, &download);
    assert!(
        matches!(got, Err(FetchError::HashMismatch { .. })),
        "{got:?}"
    );
    assert!(
        !dir.0.join("hello.txt").exists(),
        "a refused file must not be kept"
    );
    assert_eq!(
        fs::read_dir(&dir.0).expect("read").count(),
        0,
        "no partial file stays"
    );
    assert_eq!(calls.get(), 1);
}

#[test]
fn a_matching_download_is_kept_and_returned() {
    let dir = Tmp::new("good");
    let download = |_: &str, dest: &Path| fs::write(dest, b"hello");
    let got = fetch_verified(&PIN, &dir.0, &download).expect("fetch");
    assert_eq!(got, dir.0.join("hello.txt"));
    assert_eq!(fs::read(&got).expect("read"), b"hello");
}

#[test]
fn a_cached_file_with_the_right_hash_is_not_downloaded_again() {
    let dir = Tmp::new("cached");
    fs::write(dir.0.join("hello.txt"), b"hello").expect("seed");
    let download = |_: &str, _: &Path| -> std::io::Result<()> { panic!("must not download") };
    assert!(fetch_verified(&PIN, &dir.0, &download).is_ok());
}

#[test]
fn a_cached_file_with_the_wrong_hash_is_replaced() {
    let dir = Tmp::new("stale");
    fs::write(dir.0.join("hello.txt"), b"tampered").expect("seed");
    let download = |_: &str, dest: &Path| fs::write(dest, b"hello");
    let got = fetch_verified(&PIN, &dir.0, &download).expect("fetch");
    assert_eq!(fs::read(got).expect("read"), b"hello");
}

#[test]
fn a_failing_download_leaves_nothing_behind() {
    let dir = Tmp::new("fails");
    let download = |_: &str, dest: &Path| {
        fs::write(dest, b"half")?;
        Err(std::io::Error::other("connection reset"))
    };
    let got = fetch_verified(&PIN, &dir.0, &download);
    assert!(matches!(got, Err(FetchError::Download(_))), "{got:?}");
    assert_eq!(fs::read_dir(&dir.0).expect("read").count(), 0);
}

#[test]
fn a_symlink_planted_at_the_part_path_is_never_written_through() {
    let dir = Tmp::new("symlink");
    let victim = dir.0.join("victim.txt");
    fs::write(&victim, b"precious").expect("seed");
    std::os::unix::fs::symlink(&victim, dir.0.join("hello.txt.part")).expect("plant");
    let download = |_: &str, dest: &Path| fs::write(dest, b"hello");
    let got = fetch_verified(&PIN, &dir.0, &download).expect("fetch");
    assert_eq!(fs::read(&got).expect("read"), b"hello");
    assert_eq!(
        fs::read(&victim).expect("read"),
        b"precious",
        "written through the symlink"
    );
}
