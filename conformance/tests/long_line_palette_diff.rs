//! A long line with thousands of colours is one history line, as libghostty keeps it.

use tililix_conformance::engine::EngineSubject;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};

/// `cells` characters, each in its own foreground, then enough lines to push it into history.
fn stream(cells: usize, tail_lines: usize) -> Vec<u8> {
    let mut out = String::new();
    for i in 0..cells {
        let (r, g) = (i & 255, (i >> 8) & 255);
        out.push_str(&format!(
            "\x1b[38;2;{r};{g};9m{}",
            char::from(b'a' + (i % 26) as u8)
        ));
    }
    out.push_str("\x1b[0m\r\n");
    for i in 0..tail_lines {
        out.push_str(&format!("line {i}\r\n"));
    }
    out.into_bytes()
}

fn history_lengths(bytes: &[u8]) -> (Vec<usize>, Vec<usize>) {
    let size = Size::new(24, 80);
    let cfg = SubjectConfig::default();
    let mut engine = EngineSubject::new(size, &cfg);
    let mut oracle = OracleSubject::new(size, &cfg);
    engine.feed(bytes);
    oracle.feed(bytes);
    let lens = |h: Vec<String>| h.iter().map(|l| l.chars().count()).collect();
    (
        lens(engine.dump(Level::L1).history),
        lens(oracle.dump(Level::L1).history),
    )
}

#[test]
fn a_line_of_forty_thousand_colours_is_one_history_line_in_both() {
    for cells in [4_095, 4_096, 4_097, 8_192, 43_056] {
        let (engine, oracle) = history_lengths(&stream(cells, 60));
        assert_eq!(engine, oracle, "{cells} cells");
        assert_eq!(engine.first(), Some(&cells), "{cells} cells");
    }
}
