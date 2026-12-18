//! CUP and SGR taken straight from the parser's event give what the decoder path gives, for every shape.
//! Key mutations: a parameter default of 0 instead of 1; a private marker or intermediate taken; the
//! parameter limit of CUP not refused; the colon list of SGR dropped; the decode count skipped.

use super::*;
use crate::engine::apply::HOT_CSI_OFF;
use crate::engine::rig::{cell_text, Rig};
use proptest::prelude::*;

/// Everything a later byte could observe: the cells and their styles, the cursor, the pen and the counters.
fn dump(e: &Engine) -> String {
    let screen = e.m.screens.get(e.m.term.active);
    let tables = e.m.screens.tables();
    let mut out = String::new();
    for row in 0..e.m.term.size.rows {
        for cell in screen.grid().row_cells(row) {
            out.push_str(&format!(
                "{:?}{:?}|",
                cell_text(cell, tables),
                tables.style(cell.style())
            ));
        }
        out.push('\n');
    }
    format!(
        "{out}{:?} {:?} {:?} {:?}",
        e.cursor(),
        e.m.term.screen_state().pen.style.style(),
        e.wiring_stats().decoded,
        e.decode_stats()
    )
}

fn run(hot: bool, chunks: &[&[u8]]) -> (Engine, Vec<String>) {
    HOT_CSI_OFF.with(|c| c.set(!hot));
    let mut e = engine(6, 12);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for chunk in chunks {
        e.feed(chunk, &mut fx);
    }
    HOT_CSI_OFF.with(|c| c.set(false));
    let rows = text(&e);
    (e, rows)
}

/// The setups the position and the pen are read against: plain, origin mode with margins, a pending wrap.
const SETUPS: &[&[u8]] = &[
    b"",
    b"\x1b[?6h\x1b[2;4r\x1b[?69h\x1b[3;9s",
    b"\x1b[1;12Hxx",
    b"\x1b[1;31;4m\x1b[3;3H",
];

const PARAMS: &[&str] = &[
    "",
    "0",
    "1",
    "5",
    "7",
    "24",
    "80",
    "999",
    "65535",
    "65536",
    "99999999999",
    ";",
    "1;",
    ";2",
    "0;0",
    "1;2",
    "5;7",
    "2;3;4",
    ";;",
    "1;2;3;4;5",
    "1:2",
    "1;2:3",
    "38:2::1:2:3",
    "4:3",
    "38;5;9",
    "48;2;1;2;3",
    "1;31;4",
    "0;1;22",
    "38;2;1",
    "58;5;3",
    "1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1",
    "1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1",
];

fn check(setup: &[u8], seq: &[u8]) {
    let mut whole = setup.to_vec();
    whole.extend_from_slice(seq);
    whole.extend_from_slice(b"xy");
    let (hot, _) = run(true, &[&whole]);
    let (cold, _) = run(false, &[&whole]);
    assert_eq!(
        dump(&hot),
        dump(&cold),
        "{:?}",
        String::from_utf8_lossy(&whole)
    );
    // Cut at every byte: the same dump.
    for cut in 0..=whole.len() {
        let (head, tail) = whole.split_at(cut);
        let (split, _) = run(true, &[head, tail]);
        assert_eq!(
            dump(&split),
            dump(&cold),
            "{:?} at {cut}",
            String::from_utf8_lossy(&whole)
        );
    }
}

#[test]
fn every_small_parameter_shape_matches_the_decoder_path() {
    for setup in SETUPS {
        for leader in ["", "?", ">"] {
            for inter in ["", " "] {
                for fin in ['H', 'm', 'f'] {
                    for params in PARAMS {
                        let seq = format!("\x1b[{leader}{params}{inter}{fin}");
                        check(setup, seq.as_bytes());
                    }
                }
            }
        }
    }
}

#[test]
fn cup_and_sgr_agree_with_the_rig_on_text_and_cursor() {
    for setup in SETUPS {
        for params in PARAMS {
            for fin in ['H', 'm'] {
                let mut bytes = setup.to_vec();
                bytes.extend_from_slice(format!("\x1b[{params}{fin}zz").as_bytes());
                let (hot, rows) = run(true, &[&bytes]);
                let mut rig = Rig::new(6, 12);
                rig.feed(&bytes);
                assert_eq!(rows, rig.rows_text(), "{params:?}{fin}");
                let c = hot.cursor();
                assert_eq!(
                    (c.row, c.col, c.pending_wrap),
                    rig.cursor(),
                    "{params:?}{fin}"
                );
            }
        }
    }
}

#[test]
fn a_taken_sequence_counts_as_decoded_once_and_a_refused_one_as_malformed() {
    let (e, _) = run(true, &[b"\x1b[1;2H\x1b[1m\x1b[1;2;3H"]);
    assert_eq!(e.wiring_stats().decoded, 3);
    assert_eq!(
        e.decode_stats().malformed,
        1,
        "CUP takes at most two parameters"
    );
}

proptest! {
    #[test]
    #[allow(clippy::disallowed_types, reason = "proptest's prop_oneof! uses std::sync::Arc")]
    fn random_csi_streams_match_the_decoder_path_at_any_split(
        pieces in proptest::collection::vec(prop_oneof![
            4 => Just(&b"\x1b["[..]), 3 => Just(&b"1"[..]), 2 => Just(&b";"[..]), 1 => Just(&b":"[..]),
            3 => Just(&b"H"[..]), 3 => Just(&b"m"[..]), 1 => Just(&b"?"[..]), 1 => Just(&b" "[..]),
            2 => Just(&b"38;5;"[..]), 2 => Just(&b"99"[..]), 2 => Just(&b"ab"[..]), 1 => Just(&b"\r\n"[..]),
            1 => Just(&b"\x1b[?6h\x1b[2;4r"[..]), 1 => Just(&b"\x1b[2J"[..]), 1 => Just(&b"\x1b[0m"[..]),
        ], 0..40),
        cut in 0usize..200,
    ) {
        let bytes: Vec<u8> = pieces.concat();
        let cut = cut.min(bytes.len());
        let (cold, _) = run(false, &[&bytes]);
        let (hot, _) = run(true, &[&bytes]);
        let (head, tail) = bytes.split_at(cut);
        let (split, _) = run(true, &[head, tail]);
        prop_assert_eq!(dump(&hot), dump(&cold));
        prop_assert_eq!(dump(&split), dump(&cold));
    }
}
