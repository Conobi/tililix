//! Limits validation, the kind tables and the small event helpers.

use crate::parser::kinds::{apc_kind, dcs_kind, osc_kind, Handling};
use crate::parser::{
    Leader, Limits, LimitsError, SepSet, StrKind, ValidatedLimits, STRING_BUFFER_MAX, STR_KINDS,
};

#[test]
fn default_limits_validate_and_match_the_constant() {
    assert!(Limits::DEFAULT.validated().is_ok());
    assert_eq!(ValidatedLimits::DEFAULT.get(), &Limits::DEFAULT);
}

#[test]
fn a_zero_budget_is_refused_for_every_kind() {
    for kind in StrKind::ALL {
        let limits = Limits::DEFAULT.with_budget(kind, 0);
        assert_eq!(
            limits.validated(),
            Err(LimitsError::ZeroBudget(kind.name())),
            "{kind:?}"
        );
    }
}

#[test]
fn a_small_budget_above_the_buffer_is_refused() {
    let over = u32::try_from(STRING_BUFFER_MAX + 1).unwrap();
    for kind in StrKind::ALL.into_iter().filter(|k| !k.is_stream()) {
        let limits = Limits::DEFAULT.with_budget(kind, over);
        assert_eq!(
            limits.validated(),
            Err(LimitsError::SmallAboveBuffer(kind.name()))
        );
        let at = Limits::DEFAULT.with_budget(kind, over - 1);
        assert!(at.validated().is_ok(), "{kind:?} at the buffer size");
    }
}

#[test]
fn a_budget_above_one_gibibyte_is_refused() {
    for kind in StrKind::ALL.into_iter().filter(|k| k.is_stream()) {
        let over = Limits::DEFAULT.with_budget(kind, (1 << 30) + 1);
        assert_eq!(over.validated(), Err(LimitsError::Absurd(kind.name())));
        assert!(Limits::DEFAULT
            .with_budget(kind, 1 << 30)
            .validated()
            .is_ok());
    }
}

#[test]
fn tiny_limits_are_valid_and_two_bytes_everywhere() {
    let tiny = ValidatedLimits::tiny();
    for kind in StrKind::ALL {
        assert_eq!(tiny.get().budget(kind), 2, "{kind:?}");
    }
}

#[test]
fn kind_indexes_are_dense_and_named() {
    assert_eq!(StrKind::ALL.len(), STR_KINDS);
    for (i, kind) in StrKind::ALL.into_iter().enumerate() {
        assert_eq!(kind.index(), i);
        assert!(!kind.name().is_empty());
    }
}

#[test]
fn osc_kind_table() {
    use StrKind::*;
    for (n, kind) in [
        (0, OscTitle),
        (1, OscTitle),
        (2, OscTitle),
        (7, OscPwd),
        (4, OscPalette),
        (5, OscPalette),
        (104, OscPalette),
        (105, OscPalette),
        (10, OscDynamicColour),
        (19, OscDynamicColour),
        (110, OscDynamicColour),
        (119, OscDynamicColour),
        (8, OscHyperlink),
        (9, OscNotify),
        (777, OscNotify),
        (133, OscPrompt),
    ] {
        assert_eq!(osc_kind(n), Handling::Small(kind), "OSC {n}");
    }
    assert_eq!(osc_kind(52), Handling::Stream(Osc52));
    assert_eq!(osc_kind(5522), Handling::Stream(Osc5522));
    assert_eq!(osc_kind(1337), Handling::Stream(Osc1337));
    for n in [3, 6, 20, 21, 66, 99, 120, 9999, 65535] {
        assert_eq!(osc_kind(n), Handling::Skip, "OSC {n}");
    }
}

#[test]
fn dcs_and_apc_kind_tables() {
    assert_eq!(dcs_kind(b"$", b'q'), Handling::Small(StrKind::DcsDecrqss));
    assert_eq!(dcs_kind(b"+", b'q'), Handling::Small(StrKind::DcsXtgettcap));
    for (inter, fin) in [
        (&b""[..], b'q'),
        (b"$", b'p'),
        (b"$$", b'q'),
        (b"+", b'r'),
        (b"", b'p'),
    ] {
        assert_eq!(dcs_kind(inter, fin), Handling::Skip);
    }
    assert_eq!(apc_kind(b'G'), Handling::Stream(StrKind::ApcKitty));
    assert_eq!(apc_kind(b'g'), Handling::Skip);
    assert_eq!(apc_kind(0xC4), Handling::Skip);
}

#[test]
fn leaders_and_separator_sets() {
    for (byte, leader) in [
        (b'<', Leader::Lt),
        (b'=', Leader::Eq),
        (b'>', Leader::Gt),
        (b'?', Leader::Question),
    ] {
        assert_eq!(Leader::from_byte(byte), Some(leader));
        assert_eq!(leader.byte(), byte);
    }
    assert_eq!(Leader::from_byte(b'@'), None);
    let seps = SepSet(0b101);
    assert!(seps.is_colon(0) && !seps.is_colon(1) && seps.is_colon(2));
    assert!(!seps.is_colon(31) && !seps.is_colon(32) && !seps.is_colon(usize::MAX));
}
