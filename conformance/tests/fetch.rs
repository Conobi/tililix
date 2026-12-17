//! Fetched corpora are untrusted: the hash is checked before anything is read, and extraction
//! cannot escape its directory.

use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tililix_conformance::fetch::{ensure, parse_pins, Downloader, Pin};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tililix-conf-fetch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut b = tar::Builder::new(enc);
    for (name, data) in entries {
        let mut h = tar::Header::new_gnu();
        // `set_path` refuses `..`, so write the raw name bytes as a hostile archive would.
        h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append(&h, *data).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Fixed(Vec<u8>, Cell<u32>);

impl Downloader for Fixed {
    fn download(&self, _url: &str, dest: &Path) -> Result<(), String> {
        self.1.set(self.1.get() + 1);
        std::fs::File::create(dest)
            .and_then(|mut f| f.write_all(&self.0))
            .map_err(|e| e.to_string())
    }
}

fn pin(archive: &[u8]) -> Pin {
    Pin {
        name: "demo".into(),
        url: "https://example.invalid/demo.tar.gz".into(),
        commit: "abc".into(),
        sha256: sha(archive),
        size: archive.len() as u64,
        licence: "MIT".into(),
    }
}

#[test]
fn a_good_archive_is_verified_then_extracted() {
    let archive = tar_gz(&[("top/readme.txt", b"hello")]);
    let cache = scratch("good");
    let tree = ensure(&pin(&archive), &cache, &Fixed(archive, Cell::new(0))).unwrap();
    assert_eq!(
        std::fs::read(tree.join("top/readme.txt")).unwrap(),
        b"hello"
    );
}

#[test]
fn a_second_call_uses_the_verified_cache_without_downloading() {
    let archive = tar_gz(&[("top/a", b"x")]);
    let cache = scratch("cached");
    let dl = Fixed(archive.clone(), Cell::new(0));
    ensure(&pin(&archive), &cache, &dl).unwrap();
    ensure(&pin(&archive), &cache, &dl).unwrap();
    assert_eq!(dl.1.get(), 1);
}

#[test]
fn corpus_hash_mismatch_refuses() {
    let archive = tar_gz(&[("top/a", b"x")]);
    let mut p = pin(&archive);
    p.sha256 = "0".repeat(64);
    let cache = scratch("mismatch");
    let err = ensure(&p, &cache, &Fixed(archive, Cell::new(0))).unwrap_err();
    assert!(err.contains("sha256"), "{err}");
    // Nothing was extracted and no directory is left to be mistaken for a verified one.
    assert!(std::fs::read_dir(&cache).unwrap().next().is_none());
}

#[test]
fn a_wrong_size_refuses_before_hashing() {
    let archive = tar_gz(&[("top/a", b"x")]);
    let mut p = pin(&archive);
    p.size += 1;
    let err = ensure(&p, &scratch("size"), &Fixed(archive, Cell::new(0))).unwrap_err();
    assert!(err.contains("size"), "{err}");
}

#[test]
fn a_path_traversal_member_is_refused() {
    let archive = tar_gz(&[("../escape.txt", b"boom")]);
    let cache = scratch("traversal");
    let err = ensure(&pin(&archive), &cache, &Fixed(archive, Cell::new(0))).unwrap_err();
    assert!(err.contains("escape") || err.contains("unsafe"), "{err}");
    assert!(!cache.parent().unwrap().join("escape.txt").exists());
}

#[test]
fn pins_parse_and_reject_incomplete_entries() {
    let text = r#"
[[pin]]
name = "esctest2"
url = "https://github.com/x/y/archive/abc.tar.gz"
commit = "abc"
sha256 = "04b01a8343045a6801ea9a2a849b339e1b41179197102363a43fab13b25a2e1e"
size = 77783
licence = "GPL-2.0"
"#;
    assert_eq!(parse_pins(text).unwrap()[0].name, "esctest2");
    assert!(parse_pins(&text.replace("size = 77783\n", "")).is_err());
    assert!(parse_pins(&text.replace("https://", "http://"))
        .unwrap_err()
        .contains("https"));
    assert!(parse_pins(&text.replace("04b01a", "zz"))
        .unwrap_err()
        .contains("sha256"));
}

#[test]
fn the_committed_pins_parse() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/pins.toml")).unwrap();
    let pins = parse_pins(&text).unwrap();
    let esctest = pins.iter().find(|p| p.name == "esctest2").unwrap();
    assert_eq!(esctest.commit, "2798f12149a19c3295e9b4853ab2da4b2eff1b2b");
    assert_eq!(esctest.licence, "GPL-2.0");
}

#[test]
fn an_edited_file_in_the_cached_tree_is_not_trusted() {
    let archive = tar_gz(&[("top/run.py", b"print('ok')")]);
    let cache = scratch("edited");
    let dl = Fixed(archive.clone(), Cell::new(0));
    let tree = ensure(&pin(&archive), &cache, &dl).unwrap();
    std::fs::write(tree.join("top/run.py"), b"print('owned')").unwrap();
    let tree = ensure(&pin(&archive), &cache, &dl).unwrap();
    assert_eq!(dl.1.get(), 2, "the tampered cache must be fetched again");
    assert_eq!(
        std::fs::read(tree.join("top/run.py")).unwrap(),
        b"print('ok')"
    );
}

#[test]
fn an_extra_file_in_the_cached_tree_is_not_trusted() {
    let archive = tar_gz(&[("top/a", b"x")]);
    let cache = scratch("extra");
    let dl = Fixed(archive.clone(), Cell::new(0));
    let tree = ensure(&pin(&archive), &cache, &dl).unwrap();
    std::fs::write(tree.join("top/sitecustomize.py"), b"evil").unwrap();
    let tree = ensure(&pin(&archive), &cache, &dl).unwrap();
    assert_eq!(dl.1.get(), 2);
    assert!(!tree.join("top/sitecustomize.py").exists());
}

#[test]
fn a_tampered_cached_archive_is_not_trusted() {
    let archive = tar_gz(&[("top/a", b"x")]);
    let cache = scratch("archive");
    let dl = Fixed(archive.clone(), Cell::new(0));
    ensure(&pin(&archive), &cache, &dl).unwrap();
    let dir = std::fs::read_dir(&cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(dir.join("archive"), b"garbage").unwrap();
    ensure(&pin(&archive), &cache, &dl).unwrap();
    assert_eq!(dl.1.get(), 2);
}

fn refused(archive: Vec<u8>, tag: &str) -> String {
    ensure(&pin(&archive), &scratch(tag), &Fixed(archive, Cell::new(0))).unwrap_err()
}

#[test]
fn archive_with_dotdot_entry_is_refused() {
    let err = refused(tar_gz(&[("pkg/../../x", b"boom")]), "dotdot");
    assert!(err.contains("escape") || err.contains("unsafe"), "{err}");
}

#[test]
fn archive_with_absolute_entry_is_refused() {
    let err = refused(tar_gz(&[("/tmp/tililix-abs-entry", b"boom")]), "absolute");
    assert!(err.contains("escape") || err.contains("unsafe"), "{err}");
    assert!(!Path::new("/tmp/tililix-abs-entry").exists());
}

#[test]
fn archive_with_symlink_entry_is_refused() {
    let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut b = tar::Builder::new(enc);
    let mut h = tar::Header::new_gnu();
    h.as_old_mut().name[..4].copy_from_slice(b"link");
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_link_name("/etc/passwd").unwrap();
    h.set_size(0);
    h.set_cksum();
    b.append(&h, &b""[..]).unwrap();
    let archive = b.into_inner().unwrap().finish().unwrap();
    assert!(refused(archive, "symlink").contains("links"));
}

#[test]
fn archive_over_the_size_cap_is_refused() {
    let big = vec![0u8; 65 * 1024 * 1024];
    let err = refused(tar_gz(&[("big", &big)]), "bigsize");
    assert!(err.contains("cap"), "{err}");
}

#[test]
fn archive_over_the_entry_cap_is_refused() {
    let names: Vec<String> = (0..5001).map(|i| format!("f{i}")).collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    let err = refused(tar_gz(&entries), "manyentries");
    assert!(err.contains("cap"), "{err}");
}
