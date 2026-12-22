//! Build script for the tililix binary crate: embeds the bundled icons and
//! compiles the translation catalogues for development runs.
//!
//! No RUNPATH is set: libghostty-vt is linked statically, and every other
//! library is a system one found through the default search path.

use std::path::{Path, PathBuf};
use std::process::Command;

mod symbolic_icons;

fn main() {
    // Compile bundled SVG icons into a GResource embedded in the binary.
    // The app icon is read from the hicolor tree that packaging installs,
    // so the embedded and installed copies cannot drift apart.
    // The symbolic icons are compiled from normalised copies (see
    // `symbolic_icons`); sources are searched in order, so the copies win.
    let normalised = normalise_symbolic_icons();
    glib_build_tools::compile_resources(
        &[
            normalised.to_str().expect("OUT_DIR is UTF-8"),
            "resources",
            "../../data/icons/hicolor",
        ],
        "resources/icons.gresource.xml",
        "tililix.gresource",
    );
    compile_catalogues();
}

/// Keeps `$OUT_DIR/icons/scalable/actions` equal to the normalised copies of
/// `resources/scalable/actions/*.svg` and returns `$OUT_DIR/icons`.
///
/// A copy is written only when its bytes differ, and only copies whose source
/// is gone are deleted. `compile_resources` asks cargo to watch every copy, so
/// a copy rewritten during the run would look newer than the run itself and
/// make every later cargo call rerun this script and rebuild the binary.
/// The sources stay untouched. Panics, failing the build with the icon's
/// name, on an SVG `symbolic_icons::normalise` refuses.
fn normalise_symbolic_icons() -> PathBuf {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let root = out_dir.join("icons");
    let out = root.join("scalable/actions");
    let src = Path::new("resources/scalable/actions");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed=symbolic_icons.rs");
    std::fs::create_dir_all(&out).expect("create normalised icon dir");
    let mut kept = std::collections::HashSet::new();
    for entry in std::fs::read_dir(src).expect("read icon dir").flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "svg") {
            continue;
        }
        let svg = std::fs::read_to_string(&path).expect("read icon");
        let fixed = symbolic_icons::normalise(&svg)
            .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
        let copy = out.join(entry.file_name());
        if std::fs::read(&copy).ok().as_deref() != Some(fixed.as_bytes()) {
            std::fs::write(&copy, fixed).expect("write icon");
        }
        kept.insert(entry.file_name());
    }
    for entry in std::fs::read_dir(&out)
        .expect("read normalised icon dir")
        .flatten()
    {
        if !kept.contains(&entry.file_name()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    root
}

/// Compiles `po/*.po` and the identity `en` catalogue into `$OUT_DIR/locale`,
/// the last catalogue dir a debug binary tries (`TILILIX_DEV_LOCALEDIR`), so
/// `cargo run` is translated without an install step. Release binaries never
/// read it; `scripts/ui-test.sh` copies a release build's into a staged
/// install prefix instead.
///
/// Writes nothing outside `OUT_DIR` and never fails the build: without the
/// gettext tools it prints one warning and the build shows English only; a
/// po that `msgfmt -c` rejects is skipped with a warning.
fn compile_catalogues() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let out = out_dir.join("locale");
    let po_dir = Path::new("../../po");
    println!("cargo:rerun-if-changed={}", po_dir.display());
    println!("cargo:rerun-if-changed=../../scripts/i18n/en-identity.sh");
    println!("cargo:rustc-env=TILILIX_DEV_LOCALEDIR={}", out.display());

    // Rebuilt from scratch: a deleted or now-rejected po leaves no stale catalogue.
    let _ = std::fs::remove_dir_all(&out);
    if !["msgfmt", "msgen", "msgcat"].into_iter().all(found) {
        println!("cargo:warning=gettext tools not found: this build shows English only");
        return;
    }
    let mut pos: Vec<PathBuf> = std::fs::read_dir(po_dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    pos.retain(|p| p.extension().is_some_and(|e| e == "po"));
    pos.sort();
    for po in &pos {
        compile_po(po, &out);
    }
    let pot = po_dir.join("tililix.pot");
    // The script's `mktemp -d` honours TMPDIR: keep its scratch dir in OUT_DIR.
    let identity = Command::new("bash")
        .env("TMPDIR", &out_dir)
        .arg("../../scripts/i18n/en-identity.sh")
        .arg(&pot)
        .arg(&out)
        .status();
    if !identity.is_ok_and(|s| s.success()) {
        println!(
            "cargo:warning=no identity en catalogue: en-identity.sh failed on {}",
            pot.display()
        );
    }
}

/// `msgfmt -c` of one po into `<out>/<lang>/LC_MESSAGES/tililix.mo`, through
/// a temp file so a rejected po leaves no catalogue.
fn compile_po(po: &Path, out: &Path) {
    let lang = po.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    if !is_language_code(lang) {
        println!(
            "cargo:warning={}: not a language code, skipped",
            po.display()
        );
        return;
    }
    let dir = out.join(lang).join("LC_MESSAGES");
    if std::fs::create_dir_all(&dir).is_err() {
        println!("cargo:warning=cannot create {}", dir.display());
        return;
    }
    let tmp = dir.join(".tililix.mo.tmp");
    let compiled = Command::new("msgfmt")
        .arg("-c")
        .arg("-o")
        .arg(&tmp)
        .arg(po)
        .status()
        .is_ok_and(|s| s.success());
    if !compiled || std::fs::rename(&tmp, dir.join("tililix.mo")).is_err() {
        let _ = std::fs::remove_file(&tmp);
        println!(
            "cargo:warning={}: rejected by msgfmt -c, language skipped",
            po.display()
        );
    }
}

/// `^[a-z]{2,3}(_[A-Z]{2})?(@[a-z]+)?$`, the codes glibc looks up: anything
/// else never becomes a path component.
fn is_language_code(code: &str) -> bool {
    let (base, modifier) = match code.split_once('@') {
        Some((base, modifier)) => (base, Some(modifier)),
        None => (code, None),
    };
    let (lang, region) = match base.split_once('_') {
        Some((lang, region)) => (lang, Some(region)),
        None => (base, None),
    };
    (2..=3).contains(&lang.len())
        && lang.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_uppercase()))
        && modifier.is_none_or(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_lowercase()))
}

/// Whether `tool --version` runs.
fn found(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}
