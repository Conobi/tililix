//! L2 probes read state through the reply path, on a replayed copy, without disturbing the
//! subject that is being compared.

use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::probe::MODES;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};

#[test]
fn the_mode_table_has_43_modes_4_ansi_and_39_dec() {
    assert_eq!(MODES.len(), 43);
    assert_eq!(MODES.iter().filter(|m| m.1).count(), 4);
}

#[test]
fn an_l2_dump_does_not_change_the_subject() {
    let mut s = OracleSubject::new(Size::new(3, 30), &SubjectConfig::default());
    s.feed(b"hi\x1b[?1049h\x1b[2;5Hxyz");
    let before = s.read_state(Level::L1);
    let _ = s.dump(Level::L2);
    assert_eq!(s.read_state(Level::L1), before);
    assert!(
        s.replies().is_empty(),
        "the probes' replies must not leak into the subject"
    );
}

#[test]
fn two_l2_dumps_of_the_same_state_are_equal() {
    let mut s = OracleSubject::new(Size::new(4, 40), &SubjectConfig::default());
    s.feed(b"\x1b[1;31mred\x1b[0m\r\nmore");
    assert_eq!(s.dump(Level::L2).probes, s.dump(Level::L2).probes);
}
