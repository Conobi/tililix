//! The SGR and OSC decoders against libghostty, field by field, every difference explained.

mod decode_diff;

use decode_diff::pen::Pen;
use decode_diff::{cases, diffs, plausible, verdict, SIZE};
use tililix_conformance::divergence::{DivergenceFile, Verdict};
use tililix_conformance::dump::{attr, Colour};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::SubjectNew;
use tililix_conformance::types::SubjectConfig;
use tililix_engine::parser::{SgrAttr, SgrColour, UnderlineStyle};

const DIVERGENCES: &str = include_str!("../divergences.toml");

fn random_count() -> usize {
    std::env::var("TILILIX_DECODE_DIFF_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5_000)
}

#[test]
fn the_pen_model_folds_attributes() {
    let palette = [(1, 2, 3); 256];
    let mut p = Pen::default();
    for a in [
        SgrAttr::Bold(true),
        SgrAttr::Faint,
        SgrAttr::Fg(SgrColour::Indexed(9)),
        SgrAttr::Underline(UnderlineStyle::Curly),
    ] {
        p.apply(a);
    }
    let style = p.cell(&palette, (9, 9, 9), (8, 8, 8));
    assert_eq!(style.attrs, attr::BOLD | attr::DIM);
    assert_eq!(style.fg, Colour::Rgb(1, 2, 3));
    assert_eq!(style.bg, Colour::Default, "no background was set");
    assert_eq!(style.underline, 3);
    p.apply(SgrAttr::Bold(false));
    assert_eq!(p.cell(&palette, (9, 9, 9), (8, 8, 8)).attrs, 0);
    p.apply(SgrAttr::Inverse(true));
    let swapped = p.cell(&palette, (9, 9, 9), (8, 8, 8));
    assert_eq!(
        swapped.bg,
        Colour::Rgb(1, 2, 3),
        "inverse swaps and sets a background"
    );
    assert_eq!(swapped.fg, Colour::Rgb(8, 8, 8));
    p.apply(SgrAttr::Reset);
    assert_eq!(p, Pen::default());
}

/// A short form of `bytes` for a failure message.
fn shown(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes[..bytes.len().min(60)].as_ref()).into_owned();
    format!("{text:?} ({} bytes)", bytes.len())
}

/// The differences in a short form: the path, then each side cut to 70 characters with its length.
fn short_diffs(oracle: &mut OracleSubject, bytes: &[u8]) -> String {
    let cut = |t: &str| format!("{}..({})", t.chars().take(70).collect::<String>(), t.len());
    diffs(oracle, bytes)
        .iter()
        .map(|d| {
            format!(
                "[{} {} theirs {} ours {}]",
                d.path,
                d.at,
                cut(&d.theirs),
                cut(&d.ours)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `None` when the case gives the verdict its table row names, else the failure message.
fn check(oracle: &mut OracleSubject, div: &mut DivergenceFile, c: &cases::Case) -> Option<String> {
    let v = verdict(oracle, div, &c.bytes);
    let ok = match (&v, c.entry) {
        (Verdict::Equal, None) => true,
        (Verdict::Explained(id) | Verdict::Truncated(id), Some(want)) => id == want,
        _ => false,
    };
    (!ok).then(|| {
        let shown_diffs = short_diffs(oracle, &c.bytes);
        format!(
            "{}: {} gave {v:?}, the table says {:?}; differences: {shown_diffs}",
            c.name,
            shown(&c.bytes),
            c.entry
        )
    })
}

fn check_all(oracle: &mut OracleSubject, div: &mut DivergenceFile, cases: &[cases::Case]) {
    let failures: Vec<String> = cases.iter().filter_map(|c| check(oracle, div, c)).collect();
    assert!(
        failures.is_empty(),
        "{} cases off:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Every random input must be equal or explained by an entry that fits it; the failures are listed
/// together and the split between equal and explained is printed.
fn check_random(oracle: &mut OracleSubject, div: &mut DivergenceFile, inputs: Vec<Vec<u8>>) {
    let (mut failures, mut equal, mut explained) = (Vec::new(), 0usize, 0usize);
    for (i, bytes) in inputs.iter().enumerate() {
        match verdict(oracle, div, bytes) {
            Verdict::Equal => equal += 1,
            Verdict::Explained(id) | Verdict::Truncated(id) if plausible(&id, bytes) => {
                explained += 1;
            }
            other => {
                let d = short_diffs(oracle, bytes);
                failures.push(format!("random {i}: {} gave {other:?}: {d}", shown(bytes)));
            }
        }
    }
    println!(
        "{} random cases: {equal} equal, {explained} explained",
        inputs.len()
    );
    failures.truncate(25);
    assert!(failures.is_empty(), "off:\n{}", failures.join("\n"));
}

#[test]
fn sgr_matches_libghostty_with_every_difference_explained() {
    let mut oracle = OracleSubject::new(SIZE, &SubjectConfig::default());
    let mut div = DivergenceFile::parse(DIVERGENCES).expect("divergences.toml parses");
    check_all(&mut oracle, &mut div, &cases::sgr_cases());
    check_random(
        &mut oracle,
        &mut div,
        cases::sgr_random(random_count(), 0x5eed),
    );
}

#[test]
fn osc_matches_libghostty_with_every_difference_explained() {
    let mut oracle = OracleSubject::new(SIZE, &SubjectConfig::default());
    let mut div = DivergenceFile::parse(DIVERGENCES).expect("divergences.toml parses");
    check_all(&mut oracle, &mut div, &cases::osc_cases());
    check_random(
        &mut oracle,
        &mut div,
        cases::osc_random(random_count(), 0x05c),
    );
}

#[test]
fn ported_parser_cases_match_libghostty() {
    let mut oracle = OracleSubject::new(SIZE, &SubjectConfig::default());
    let mut div = DivergenceFile::parse(DIVERGENCES).expect("divergences.toml parses");
    let inputs = cases::ported_cases().into_iter().map(|c| c.bytes).collect();
    check_random(&mut oracle, &mut div, inputs);
}

#[test]
fn every_divergence_entry_fires_and_none_is_open() {
    let mut oracle = OracleSubject::new(SIZE, &SubjectConfig::default());
    let mut div = DivergenceFile::parse(DIVERGENCES).expect("divergences.toml parses");
    let all: Vec<cases::Case> = cases::sgr_cases()
        .into_iter()
        .chain(cases::osc_cases())
        .collect();
    check_all(&mut oracle, &mut div, &all);
    // The file is shared with other differentials: only the entries these cases name must fire.
    let owned: std::collections::BTreeSet<&str> = all.iter().filter_map(|c| c.entry).collect();
    let stale: Vec<String> = div
        .stale()
        .into_iter()
        .filter(|id| owned.contains(id.as_str()))
        .collect();
    assert!(stale.is_empty(), "stale entries: {stale:?}");
    assert!(
        div.open_todos().is_empty(),
        "open todos: {:?}",
        div.open_todos()
    );
}

#[test]
fn title_entries_fit_only_their_own_input_shape() {
    let long: Vec<u8> = [
        b"\x1b]2;".as_slice(),
        &"é".repeat(600).into_bytes(),
        b"\x07",
    ]
    .concat();
    assert!(plausible("osc-title-cut-inside-scalar", &long));
    assert!(!plausible(
        "osc-title-cut-inside-scalar",
        b"\x1b]2;short\x07"
    ));
    assert!(plausible("osc-title-without-separator", b"\x1b]0\x07"));
    assert!(!plausible("osc-title-without-separator", b"\x1b]0;t\x07"));
}
