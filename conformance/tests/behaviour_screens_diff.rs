//! Alternate screens, replies, colours, title and resize against libghostty. Needs the oracle (Zig 0.17.x and the
//! Ghostty submodule: `export ZIG_PATH=$HOME/Logiciels/zig-x86_64-linux-0.17.1/zig`, `git submodule update
//! --init --recursive`); a missing toolchain fails the build, this file never skips.

use tililix_conformance::dump::StateDump;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};
use tililix_engine::engine::rig::Rig;

const START: &[u8] = b"\x1b[?2027l";

/// Accepted differences: (case name, the exact difference line, why the engine keeps its own behaviour). A line
/// not listed here fails its case, so a listed case cannot hide another difference.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "tcap-unknown",
        "replies: engine \"\\u{1b}P0+r\\u{1b}\\\\\", oracle \"\"",
        "XTGETTCAP for a name not in the table: the engine answers `ESC P 0 + r ESC \\`, libghostty answers no bytes",
    ),
    (
        "title-stack",
        "title: engine \"one\", oracle \"two\"",
        "XTWINOPS 22 and 23: the engine keeps a title stack and restores the pushed title; libghostty-vt has none and keeps the last one set",
    ),
];

struct Case {
    name: &'static str,
    rows: u16,
    cols: u16,
    bytes: &'static [u8],
    resize: Option<(u16, u16)>,
}

const CASES: &[Case] = &[
    Case { name: "alt-1049-round-trip", rows: 5, cols: 12, bytes: b"main\x1b[3;4H\x1b[?1049h\x1b[1;1Halt\x1b[?1049l", resize: None },
    Case { name: "alt-47-keeps-content", rows: 5, cols: 12, bytes: b"\x1b[?47hkeep\x1b[?47l\x1b[?47h", resize: None },
    Case { name: "alt-1047-clears-on-leave", rows: 5, cols: 12, bytes: b"\x1b[?1047hgone\x1b[?1047l\x1b[?1047h", resize: None },
    Case { name: "alt-copy-keeps-pending-wrap", rows: 4, cols: 5, bytes: b"abcde\x1b[?47h", resize: None },
    Case { name: "dsr-cpr", rows: 6, cols: 10, bytes: b"\x1b[3;4H\x1b[6n\x1b[?6n\x1b[5n", resize: None },
    Case { name: "cpr-origin", rows: 6, cols: 10, bytes: b"\x1b[3;5r\x1b[?6h\x1b[2;3H\x1b[6n", resize: None },
    Case { name: "decrqm", rows: 4, cols: 10, bytes: b"\x1b[?25$p\x1b[?6$p\x1b[?9999$p\x1b[4$p", resize: None },
    Case { name: "decrqss", rows: 6, cols: 10, bytes: b"\x1b[1;4;31m\x1bP$qm\x1b\\\x1b[2;3r\x1bP$qr\x1b\\\x1b[4 q\x1bP$q q\x1b\\\x1bP$qs\x1b\\", resize: None },
    Case { name: "kitty-keyboard", rows: 4, cols: 10, bytes: b"\x1b[?u\x1b[>5u\x1b[?u\x1b[=2;2u\x1b[?u\x1b[<u\x1b[?u", resize: None },
    Case { name: "size-18-19", rows: 4, cols: 10, bytes: b"\x1b[18t\x1b[19t", resize: None },
    Case { name: "colours-palette", rows: 4, cols: 10, bytes: b"\x1b]4;5;rgb:12/34/56\x07\x1b]4;5;?\x07\x1b]104;5\x07", resize: None },
    Case { name: "colours-dynamic", rows: 4, cols: 10, bytes: b"\x1b]10;rgb:01/02/03\x07\x1b]11;rgb:04/05/06\x07\x1b]10;?\x07\x1b]11;?\x1b\\", resize: None },
    Case { name: "tcap-tn", rows: 4, cols: 10, bytes: b"\x1bP+q544E\x1b\\", resize: None },
    Case { name: "tcap-unknown", rows: 4, cols: 10, bytes: b"\x1bP+q4142\x1b\\", resize: None },
    Case { name: "title-stack", rows: 4, cols: 10, bytes: b"\x1b]2;one\x07\x1b[22;0t\x1b]2;two\x07\x1b[23;0t", resize: None },
    Case { name: "fresh-line-left-of-margin", rows: 4, cols: 12, bytes: b"\x1b[?69h\x1b[5;10s\x1b[1;3H\x1b]133;L\x07x", resize: None },
    Case { name: "resize-narrow-reflow", rows: 5, cols: 12, bytes: b"0123456789abcdef\r\nrow2", resize: Some((5, 6)) },
    Case { name: "resize-widen-unwrap", rows: 5, cols: 6, bytes: b"0123456789abcdef\r\nrow2", resize: Some((5, 20)) },
    Case { name: "resize-rows-shrink", rows: 6, cols: 10, bytes: b"a\r\nb\r\nc\r\nd\r\ne", resize: Some((3, 10)) },
    Case { name: "resize-alt-no-reflow", rows: 3, cols: 6, bytes: b"\x1b[?1049h0123456789", resize: Some((3, 4)) },
    Case { name: "resize-pending-wrap", rows: 4, cols: 5, bytes: b"abcde", resize: Some((4, 8)) },
];

fn run_oracle(case: &Case) -> (StateDump, Vec<Vec<u8>>) {
    let mut o = OracleSubject::new(Size::new(case.rows, case.cols), &SubjectConfig::default());
    o.feed(START);
    o.feed(case.bytes);
    if let Some((r, c)) = case.resize {
        let _ = o.resize(Size::new(r, c));
    }
    let replies = o.replies();
    (o.dump(Level::L1), replies)
}

fn differences(case: &Case) -> Vec<String> {
    let (want, want_replies) = run_oracle(case);
    let mut rig = Rig::new(case.rows, case.cols);
    rig.feed(START);
    rig.feed(case.bytes);
    if let Some((r, c)) = case.resize {
        let _ = rig.resize(r, c);
    }
    let mut out = Vec::new();
    let rows = rig.size().rows;
    let got = rig.rows_text();
    for (r, text) in got.iter().enumerate().take(usize::from(rows)) {
        let w = want.screen.get(r).map_or("", |row| row.text.as_str());
        if text.trim_end() != w.trim_end() {
            out.push(format!("row {r}: engine {text:?}, oracle {w:?}"));
        }
    }
    let (cr, cc, cp) = rig.cursor();
    let oc = (want.cursor.row, want.cursor.col, want.cursor.pending_wrap);
    if (Some(cr), Some(cc), cp) != oc {
        out.push(format!("cursor: engine {:?}, oracle {oc:?}", (cr, cc, cp)));
    }
    if format!("{:?}", rig.screen_key()) != want.screen_key {
        out.push(format!(
            "screen: engine {:?}, oracle {}",
            rig.screen_key(),
            want.screen_key
        ));
    }
    if rig.title() != want.title {
        out.push(format!(
            "title: engine {:?}, oracle {:?}",
            rig.title(),
            want.title
        ));
    }
    let engine_replies = rig.reply_bytes();
    let oracle_replies: Vec<u8> = want_replies.concat();
    if engine_replies != oracle_replies {
        out.push(format!(
            "replies: engine {:?}, oracle {:?}",
            String::from_utf8_lossy(&engine_replies),
            String::from_utf8_lossy(&oracle_replies)
        ));
    }
    out
}

#[test]
fn the_corpus_matches_the_oracle_except_the_listed_differences() {
    let mut failures = Vec::new();
    for case in CASES {
        let unlisted: Vec<String> = differences(case)
            .into_iter()
            .filter(|line| {
                !ALLOWED
                    .iter()
                    .any(|(name, want, _)| *name == case.name && want == line)
            })
            .collect();
        if !unlisted.is_empty() {
            failures.push(format!("{}: {}", case.name, unlisted.join("; ")));
        }
    }
    assert!(failures.is_empty(), "differences:\n{}", failures.join("\n"));
}

#[test]
fn every_allowed_difference_still_differs() {
    for (name, line, why) in ALLOWED {
        let case = CASES
            .iter()
            .find(|c| c.name == *name)
            .expect("allowed case exists");
        assert!(
            differences(case).iter().any(|l| l == line),
            "`{name}` no longer differs as `{line}`; drop it from ALLOWED: {why}"
        );
    }
}
