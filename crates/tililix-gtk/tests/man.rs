//! `tililix man` prints a page that the installed roff tools accept without
//! a warning. Each linter is skipped when it is not installed.

use std::io::Write;
use std::process::{Command, Stdio};

/// The page `tililix man` prints; it needs no display, config or instance.
fn page() -> Vec<u8> {
    let out = Command::new(env!("CARGO_BIN_EXE_tililix"))
        .arg("man")
        .env_remove("COMPLETE")
        .output()
        .expect("run tililix");
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    out.stdout
}

/// Runs `tool args` on the page; `None` when the tool is not installed.
fn lint(tool: &str, args: &[&str]) -> Option<std::process::Output> {
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&page())
        .expect("write the page");
    Some(child.wait_with_output().expect("wait for the linter"))
}

#[test]
fn groff_renders_the_page_without_warnings() {
    match lint("groff", &["-ww", "-z", "-man"]) {
        Some(out) => assert!(out.status.success() && out.stderr.is_empty(), "{out:?}"),
        None => eprintln!("skipped: groff is not installed"),
    }
}

#[test]
fn mandoc_lints_the_page_clean() {
    match lint("mandoc", &["-T", "lint", "-W", "warning"]) {
        Some(out) => assert!(
            out.status.success() && out.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        ),
        None => eprintln!("skipped: mandoc is not installed"),
    }
}

#[test]
fn the_page_starts_with_its_title() {
    let page = String::from_utf8(page()).expect("UTF-8");
    assert!(page.contains(".TH TILILIX 1"), "{page}");
}
