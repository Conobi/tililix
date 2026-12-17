//! ED 22 against libghostty: the table `tests/support/clear_cases.rs` is the engine's expectation;
//! this test proves libghostty agrees, so the table cannot drift from the oracle.
//!
//! Needs the oracle, which needs Zig 0.17.x at build time (`export ZIG_PATH=$HOME/Logiciels/zig-x86_64-linux-0.17.1/zig`
//! and the same directory on `PATH`, plus `git submodule update --init --recursive`). A missing
//! toolchain fails the build of `tililix-vt`; a missing submodule fails there with the same message.
//! This file never skips.
//!
//! Axes. Varied: the six cases of the table (content position, styled blank rows, cursor position).
//! Fixed, with reasons: 5 x 10 primary screen with 1000 lines of scrollback (the oracle's default
//! `SubjectConfig`; history on is the case under test); no margins (ED 22 ignores them); one ED 22 per
//! case. The oracle's `history` drops trailing blank lines, so a pushed styled-blank row (`""` at the
//! end of `case.history`) is pinned by the cursor row, not by `history`.

#[path = "../../crates/tililix-engine/tests/support/clear_cases.rs"]
mod cases;

use cases::{CASES, COLS, ROWS};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};

fn run(case: &cases::ClearCase) -> (Vec<String>, (u16, u16)) {
    let mut o = OracleSubject::new(Size::new(ROWS, COLS), &SubjectConfig::default());
    for (row, text) in case.lines {
        o.feed(format!("\x1b[{};1H{text}", row + 1).as_bytes());
    }
    if let Some(row) = case.styled_blank_row {
        o.feed(format!("\x1b[{};1H\x1b[44m\x1b[K\x1b[0m", row + 1).as_bytes());
    }
    o.feed(format!("\x1b[{};{}H\x1b[22J", case.cursor.0 + 1, case.cursor.1 + 1).as_bytes());
    let d = o.dump(Level::L0);
    let cursor = (
        d.cursor.row.expect("cursor in the viewport"),
        d.cursor.col.expect("cursor in the viewport"),
    );
    (d.history, cursor)
}

#[test]
fn libghostty_agrees_with_every_case() {
    for case in CASES {
        let (history, cursor) = run(case);
        let mut want: Vec<String> = case.history.iter().map(|s| (*s).to_owned()).collect();
        while want.last().is_some_and(String::is_empty) {
            want.pop();
        }
        assert_eq!(
            history, want,
            "{} history (trailing blank lines are dropped on both sides)",
            case.name
        );
        assert_eq!(cursor, case.cursor_after, "{} cursor", case.name);
    }
}
