//! The scanner that picks checkpoints, matches triggers and spots DECRQCRA. It shares no code
//! with any engine's parser, so a parser bug cannot hide behind it.

use tililix_conformance::scanner::{scan, units, Kind, Scanner};

#[test]
fn ground_offsets_follow_sequence_ends() {
    let s = scan(b"ab\x1b[1;2Hc");
    assert_eq!(s.ground, vec![0, 1, 2, 8, 9]);
    assert_eq!(s.seqs.len(), 1);
}

#[test]
fn csi_parameters_markers_and_final_are_decoded() {
    let s = scan(b"\x1b[?25;1h\x1b[m\x1b[3;H");
    assert_eq!(
        (
            s.seqs[0].intro,
            s.seqs[0].params.clone(),
            s.seqs[0].final_byte
        ),
        (b'?', vec![25, 1], b'h')
    );
    assert!(s.seqs[1].params.is_empty());
    assert_eq!(s.seqs[2].params, vec![3, 0]);
}

#[test]
fn a_partial_utf8_character_is_not_a_boundary() {
    assert_eq!(scan(&[0xc3, 0xa9]).ground, vec![0, 2]);
}

#[test]
fn osc_ends_at_bel_or_st() {
    let bel = scan(b"\x1b]0;title\x07");
    assert_eq!(
        (
            bel.seqs[0].kind,
            bel.seqs[0].payload.clone(),
            bel.seqs[0].end
        ),
        (Kind::Osc, b"0;title".to_vec(), 10)
    );
    let st = scan(b"\x1b]2;x\x1b\\");
    assert_eq!(
        (st.seqs[0].kind, st.seqs[0].payload.clone()),
        (Kind::Osc, b"2;x".to_vec())
    );
}

#[test]
fn can_cancels_a_sequence() {
    assert!(scan(b"\x1b[1\x18H").seqs.is_empty());
}

#[test]
fn checksum_requests_are_recognised() {
    let s = scan(b"\x1b[7;1;1;1;3;5*y\x1b[3#y\x1bc\x1b[!p");
    assert!(s.seqs[0].is_decrqcra());
    assert!(s.seqs[1].is_xtchecksum());
    assert!(s.seqs[2].is_ris());
    assert!(s.seqs[3].is_decstr());
}

#[test]
fn units_are_whole_sequences_and_characters() {
    let bytes = "a\x1b[1m\u{e9}".as_bytes();
    assert_eq!(units(bytes), vec![0..1, 1..5, 5..7]);
}

#[test]
fn the_scanner_reports_where_an_open_sequence_began() {
    let mut sc = Scanner::new();
    for &b in b"ab\x1b[1" {
        sc.feed(b);
    }
    assert_eq!(sc.open_start(), Some(2));
    assert!(!sc.is_ground());
}
