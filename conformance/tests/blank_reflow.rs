//! Resizing over the blank a wide scalar leaves at a right margin, against libghostty. A narrow cell with no text
//! and no background is empty however its pen or mark is set: reflow and trimming drop it. A background on that
//! blank is the one reviewed difference.

use tililix_conformance::diff::diff;
use tililix_conformance::divergence::{Context, DivergenceFile, Verdict};
use tililix_conformance::dump::StateDump;
use tililix_conformance::engine::EngineSubject;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};

/// A wide scalar at the right margin of columns 1 to 5, printed with `pen` on row `row` of a 10-column screen.
fn margin_blank(row: u16, pen: &str) -> String {
    format!("\x1b[?69h\x1b[1;5s\x1b[{row};5H{pen}\u{4e16}\x1b[0m\x1b[?69l")
}

/// The dumps of one subject after each size of `sizes`.
fn run<S: Subject + SubjectNew>(input: &str, sizes: &[(u16, u16)]) -> Vec<StateDump> {
    let mut s = S::new(Size::new(4, 10), &SubjectConfig::default());
    s.feed(input.as_bytes());
    sizes
        .iter()
        .map(|&(rows, cols)| {
            s.resize(Size::new(rows, cols)).expect("resize");
            s.dump(Level::L1)
        })
        .collect()
}

/// What a resize shows: row texts and wraps, history lines and the cursor, without cell attributes.
fn shape(d: &StateDump) -> String {
    let rows: Vec<(&str, bool)> = d
        .screen
        .iter()
        .map(|r| (r.text.trim_end(), r.wrapped))
        .collect();
    format!(
        "{rows:?} {:?} {:?},{:?}",
        d.history, d.cursor.row, d.cursor.col
    )
}

const PENS: [(&str, &str); 4] = [
    ("reverse", "\x1b[7m"),
    ("underline", "\x1b[4m"),
    ("link", "\x1b]8;;http://a/\x07"),
    ("plain", ""),
];

#[test]
fn live_rows_narrow_and_widen_as_libghostty_does() {
    let mut bad = Vec::new();
    for (pen_name, pen) in PENS {
        let blank = margin_blank(1, pen);
        for (name, input) in [
            ("alone", blank.clone()),
            ("after text", format!("ab{blank}")),
            ("cursor before it", format!("{blank}\x1b[1;2H")),
            ("prompt row", format!("\x1b]133;A;redraw=0\x07{blank}")),
        ] {
            let sizes = [(4, 4), (4, 10), (4, 3), (4, 12)];
            let theirs = run::<OracleSubject>(&input, &sizes);
            let ours = run::<EngineSubject>(&input, &sizes);
            for (i, (t, o)) in theirs.iter().zip(&ours).enumerate() {
                if shape(t) != shape(o) {
                    bad.push(format!(
                        "{pen_name}, {name}, {:?}:\n  oracle {}\n  engine {}",
                        sizes[i],
                        shape(t),
                        shape(o)
                    ));
                    break;
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} differ\n{}", bad.len(), bad.join("\n"));
}

/// A cursor on or past a dropped blank follows the engine's own cursor-line rule (`divergences.toml`, the
/// narrower-resize entry), so what is pinned is that the pen of the blank does not change it.
#[test]
fn a_cursor_on_the_blank_moves_as_on_an_untouched_cell() {
    for column in [5, 8] {
        let shapes: Vec<String> = PENS
            .iter()
            .map(|(_, pen)| {
                let input = format!("{}\x1b[1;{column}H", margin_blank(1, pen));
                shape(&run::<EngineSubject>(&input, &[(4, 4)])[0])
            })
            .collect();
        assert!(shapes.windows(2).all(|w| w[0] == w[1]), "{shapes:#?}");
    }
}

#[test]
fn history_narrows_and_widens_as_libghostty_does() {
    let mut bad = Vec::new();
    for (pen_name, pen) in PENS {
        let blank = margin_blank(2, pen);
        for (name, input) in [
            ("alone", format!("q\r\n{blank}")),
            ("after text", format!("q\r\nab{blank}")),
            ("prompt row", format!("q\r\n\x1b]133;A;redraw=0\x07{blank}")),
        ] {
            let input = format!("{input}\x1b[4;1H\n\n\n\nz");
            let sizes = [(4, 4), (8, 4), (8, 10), (8, 3), (8, 12)];
            let theirs = run::<OracleSubject>(&input, &sizes);
            let ours = run::<EngineSubject>(&input, &sizes);
            for (i, (t, o)) in theirs.iter().zip(&ours).enumerate() {
                if shape(t) != shape(o) {
                    bad.push(format!(
                        "{pen_name}, {name}, {:?}:\n  oracle {}\n  engine {}",
                        sizes[i],
                        shape(t),
                        shape(o)
                    ));
                    break;
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} differ\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn a_background_on_the_margin_blank_is_the_reviewed_difference() {
    let input = String::from(
        "\x1b[?69h\x1b[1;5s\x1b[5G\x1b[41m\u{4e16}\x1b[0m\x1b[?69l\x1b[2K\x1b[1d\x1b[1G",
    );
    let to = Size::new(4, 4);
    let theirs = run::<OracleSubject>(&input, &[(4, 4)]);
    let ours = run::<EngineSubject>(&input, &[(4, 4)]);
    let diffs: Vec<_> = diff(&theirs[0], &ours[0])
        .into_iter()
        .filter(|d| !d.path.starts_with("probes"))
        .collect();
    for d in &diffs {
        println!(
            "{} {}: oracle {:?} engine {:?}",
            d.path, d.at, d.theirs, d.ours
        );
    }
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/divergences.toml"))
        .expect("file");
    let mut div = DivergenceFile::parse(&text).expect("parses");
    let verdict = div.classify(&diffs, &Context::after_resize(input.as_bytes(), to));
    assert_eq!(
        verdict,
        Verdict::Truncated("resize-margin-blank-keeps-its-background".to_owned())
    );
}
