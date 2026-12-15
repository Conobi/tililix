//! Scratch directories are created race-free, private, and removed when dropped.

use std::os::unix::fs::PermissionsExt;

use tililix_conformance::scratch::Scratch;

fn base(tag: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tililix-conf-scratch-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_scratch_directory_is_private_and_unpredictable() {
    let b = base("mode");
    let (x, y) = (
        Scratch::create(&b, "t").unwrap(),
        Scratch::create(&b, "t").unwrap(),
    );
    assert_ne!(x.path(), y.path());
    let mode = std::fs::metadata(x.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(x.path().starts_with(&b));
    drop((x, y));
    std::fs::remove_dir_all(&b).unwrap();
}

#[test]
fn dropping_removes_only_the_directory_it_created() {
    let b = base("drop");
    let keep = b.join("keep");
    std::fs::create_dir(&keep).unwrap();
    let s = Scratch::create(&b, "t").unwrap();
    let path = s.path().to_owned();
    std::fs::write(path.join("f"), b"x").unwrap();
    drop(s);
    assert!(!path.exists());
    assert!(keep.exists());
    std::fs::remove_dir_all(&b).unwrap();
}

#[test]
fn a_pre_planted_directory_is_never_reused_or_removed() {
    let b = base("planted");
    let s = Scratch::create(&b, "t").unwrap();
    // Plant a directory with the next name in place of nothing: creation uses create_dir, so a
    // name that exists is retried and the planted one is left alone.
    let planted = b.join("planted");
    std::fs::create_dir(&planted).unwrap();
    std::fs::write(planted.join("precious"), b"1").unwrap();
    let t = Scratch::create(&b, "planted").unwrap();
    assert_ne!(t.path(), planted);
    drop((s, t));
    assert!(planted.join("precious").exists());
    std::fs::remove_dir_all(&b).unwrap();
}

#[test]
fn a_missing_base_is_an_error_not_a_creation() {
    let b = std::env::temp_dir().join("tililix-conf-no-such-base-dir");
    assert!(Scratch::create(&b, "t").is_err());
    assert!(!b.exists());
}
