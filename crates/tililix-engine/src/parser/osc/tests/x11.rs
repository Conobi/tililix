//! The generated X11 table: current with `rgb.txt`, sorted, looked up without regard to case.

use crate::parser::osc::x11::lookup;
use crate::parser::osc::x11_names::NAMES;
use crate::parser::protocol::Rgb;

const RGB_TXT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../tililix-vt/ghostty/src/terminal/res/rgb.txt"
);
const OUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/parser/osc/x11_names.rs");
const HEADER: &str = "//! X11 colour names, generated from Ghostty's `rgb.txt` by the test `x11_table_is_current`
//! (bless with `TILILIX_BLESS=1`). Names are lowercase and sorted bytewise; `x11::lookup` folds the probe's
//! case. Do not edit.

/// Lowercase name and `[red, green, blue]`.
#[rustfmt::skip]
pub(super) static NAMES: &[(&str, [u8; 3])] = &[
";

/// The table source for the text of `rgb.txt` (`RRR GGG BBB<TAB><TAB>name` per line).
fn render(text: &str) -> String {
    let mut rows: Vec<(String, [u8; 3])> = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let channel = |from: usize, to: usize| -> u8 {
            line.get(from..to)
                .and_then(|c| c.trim().parse().ok())
                .unwrap_or_else(|| panic!("bad channel in rgb.txt line {line:?}"))
        };
        let name = line
            .get(12..)
            .unwrap_or_else(|| panic!("short rgb.txt line {line:?}"))
            .trim_matches(|c| c == ' ' || c == '\t')
            .to_ascii_lowercase();
        rows.push((name, [channel(0, 3), channel(4, 7), channel(8, 11)]));
    }
    rows.sort();
    assert!(
        rows.windows(2).all(|w| w[0].0 != w[1].0),
        "rgb.txt has two names equal up to case"
    );
    let mut out = String::from(HEADER);
    for (name, [r, g, b]) in &rows {
        out.push_str(&format!("    (\"{name}\", [{r}, {g}, {b}]),\n"));
    }
    out.push_str("];\n");
    out
}

#[test]
fn x11_table_is_current() {
    let text = std::fs::read_to_string(RGB_TXT).unwrap_or_else(|e| {
        panic!("cannot read {RGB_TXT}: {e}; run `git submodule update --init --recursive`")
    });
    let want = render(&text);
    if std::env::var_os("TILILIX_BLESS").is_some() {
        std::fs::write(OUT, &want).expect("write x11_names.rs");
        return;
    }
    let have = std::fs::read_to_string(OUT).expect("read x11_names.rs");
    assert_eq!(
        have, want,
        "x11_names.rs is stale: run `TILILIX_BLESS=1 /mnt/stockage/tililix-engine/build.sh parser-osc cargo test -p tililix-engine --lib x11_table_is_current`"
    );
}

#[test]
fn table_is_sorted_unique_and_lowercase() {
    assert!(
        NAMES.len() > 700,
        "table is empty or truncated: {}",
        NAMES.len()
    );
    assert!(
        NAMES.windows(2).all(|w| w[0].0 < w[1].0),
        "not strictly sorted"
    );
    assert!(NAMES.iter().all(|(n, _)| *n == n.to_ascii_lowercase()));
}

#[test]
fn lookup_ignores_case_and_keeps_spaces() {
    let cases: &[(&str, [u8; 3])] = &[
        ("snow", [255, 250, 250]),
        ("SNOW", [255, 250, 250]),
        ("LawnGreen", [124, 252, 0]),
        ("medium spring green", [0, 250, 154]),
        ("Forest Green", [34, 139, 34]),
        ("forestgreen", [34, 139, 34]),
        ("DarkSlateGray", [47, 79, 79]),
        ("dark slate grey", [47, 79, 79]),
        ("black", [0, 0, 0]),
        ("white", [255, 255, 255]),
    ];
    for (name, [r, g, b]) in cases {
        assert_eq!(
            lookup(name.as_bytes()),
            Some(Rgb::new(*r, *g, *b)),
            "{name}"
        );
    }
}

#[test]
fn every_entry_is_found_in_any_case() {
    for (name, [r, g, b]) in NAMES {
        let want = Some(Rgb::new(*r, *g, *b));
        assert_eq!(lookup(name.as_bytes()), want, "{name}");
        assert_eq!(lookup(name.to_ascii_uppercase().as_bytes()), want, "{name}");
    }
}

#[test]
fn lookup_misses() {
    for name in [
        "",
        " ",
        "nosuchcolor",
        "re",
        "reds",
        "dark  slate gray",
        "rgb",
    ] {
        assert_eq!(lookup(name.as_bytes()), None, "{name:?}");
    }
    assert_eq!(lookup(&vec![b'a'; 6000]), None);
}
