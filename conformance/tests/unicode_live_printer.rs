//! The engine's per-code-point widths against what libghostty's printer does, while
//! `tililix-vt` exists. A uucode or UCD bump in the fork fails this test.

use tililix_engine::unicode::{props, Gb};
use tililix_vt::Terminal;

/// A 2x8 terminal with grapheme clustering (mode 2027) off: the legacy rule, which reads the
/// width table scalar by scalar.
fn legacy_terminal() -> Terminal {
    let mut term = Terminal::new(2, 8, 0).expect("terminal");
    term.feed(b"\x1b[?2027l");
    term
}

/// Prints `first` then `second` at the origin of a cleared line; returns the cursor column
/// afterwards and the cluster stored in cell (0, 0).
fn print_pair(term: &mut Terminal, first: char, second: char) -> (usize, String) {
    let mut bytes = b"\x1b[H\x1b[2K".to_vec();
    let mut utf8 = [0_u8; 4];
    bytes.extend_from_slice(first.encode_utf8(&mut utf8).as_bytes());
    bytes.extend_from_slice(second.encode_utf8(&mut utf8).as_bytes());
    term.feed(&bytes);
    let snapshot = term.snapshot();
    let column = snapshot
        .cursor()
        .expect("the cursor is in the viewport")
        .col;
    let mut cluster = String::new();
    snapshot.screen().cell(0, 0).write_grapheme(&mut cluster);
    (column, cluster)
}

#[test]
#[ignore = "1.1M snapshots: run with --release -- --include-ignored"]
fn props_agree_with_the_live_printer() {
    let mut term = legacy_terminal();
    let (mut checked, mut wrong) = (0_u32, Vec::new());
    for cp in 0x100_u32..=0x10_FFFF {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        if cp == 0xFE0E || cp == 0xFE0F {
            continue; // attach rule, checked by its own test
        }
        let (column, _) = print_pair(&mut term, 'x', c);
        let advance = column - 1;
        checked += 1;
        if advance != usize::from(props(cp).cell_width()) && wrong.len() < 30 {
            wrong.push(format!(
                "U+{cp:04X}: libghostty advanced {advance}, table says {}",
                props(cp).cell_width()
            ));
        }
    }
    assert!(checked > 1_000_000, "{checked} scalars checked");
    assert!(
        wrong.is_empty(),
        "the printer and the table disagree:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn variation_selectors_attach_only_after_an_extended_pictographic_first_scalar() {
    let mut term = legacy_terminal();
    for selector in ['\u{FE0E}', '\u{FE0F}'] {
        let (column, cluster) = print_pair(&mut term, '\u{2764}', selector);
        let attached = format!("\u{2764}{selector}");
        assert_eq!(
            (column, cluster.as_str()),
            (1, attached.as_str()),
            "U+2764 {selector:?}"
        );
        let (column, cluster) = print_pair(&mut term, 'A', selector);
        assert_eq!(
            (column, cluster.as_str()),
            (1, "A"),
            "A {selector:?}: dropped"
        );
    }
    assert_eq!(props(0x2764).gb(), Gb::ExtendedPictographic);
    assert_ne!(props(0x41).gb(), Gb::ExtendedPictographic);
}
