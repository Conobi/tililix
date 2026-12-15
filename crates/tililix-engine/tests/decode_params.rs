//! Defaults, clamps, arity and totality of the decoder, through the parser.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use decode_support::{is, one, run};
use tililix_engine::parser::{
    Action, CursorOp, EditOp, EraseDisplay, EraseLine, EraseOp, KittyKeyboardOp, MarginOp, SeqKind,
    Skip, Support, REGISTRY,
};

#[test]
fn counts_default_to_one_and_saturate() {
    assert_eq!(one(b"\x1b[A"), is(Ok(Action::Cursor(CursorOp::Up(1)))));
    assert_eq!(one(b"\x1b[0A"), is(Ok(Action::Cursor(CursorOp::Up(1)))));
    assert_eq!(
        one(b"\x1b[65535A"),
        is(Ok(Action::Cursor(CursorOp::Up(65535))))
    );
    assert_eq!(
        one(b"\x1b[99999999A"),
        is(Ok(Action::Cursor(CursorOp::Up(65535))))
    );
    assert_eq!(
        one(b"\x1b[0;0H"),
        is(Ok(Action::Cursor(CursorOp::Position { row: 1, col: 1 })))
    );
    assert_eq!(one(b"\x1b[P"), is(Ok(Action::Edit(EditOp::DeleteChars(1)))));
}

#[test]
fn extra_parameters_are_malformed() {
    assert_eq!(one(b"\x1b[1;2A"), is(Err(Skip::Malformed)));
    assert_eq!(one(b"\x1b[1;2;3H"), is(Err(Skip::Malformed)));
    assert_eq!(one(b"\x1b[?1;2$p"), is(Err(Skip::Malformed)));
}

#[test]
fn erase_modes_follow_the_terminal_library() {
    let erase = |m, s| {
        Ok(Action::Erase(EraseOp::Display {
            mode: m,
            selective: s,
        }))
    };
    assert_eq!(one(b"\x1b[J"), is(erase(EraseDisplay::Below, false)));
    assert_eq!(
        one(b"\x1b[22J"),
        is(erase(EraseDisplay::ScrollThenClear, false))
    );
    assert_eq!(one(b"\x1b[7J"), is(Err(Skip::Malformed)));
    assert_eq!(
        one(b"\x1b[2K"),
        is(Ok(Action::Erase(EraseOp::Line {
            mode: EraseLine::All,
            selective: false
        })))
    );
    assert_eq!(one(b"\x1b[4K"), is(Err(Skip::Malformed)));
}

#[test]
fn margins_and_keyboard_forms() {
    assert_eq!(
        one(b"\x1b[r"),
        is(Ok(Action::Margins(MarginOp::TopBottom {
            top: None,
            bottom: None
        })))
    );
    assert_eq!(
        one(b"\x1b[3;9s"),
        is(Ok(Action::Margins(MarginOp::LeftRight {
            left: Some(3),
            right: Some(9)
        })))
    );
    assert_eq!(one(b"\x1b[>99u"), is(Err(Skip::Malformed)));
    assert_eq!(
        one(b"\x1b[>1;2u"),
        is(Ok(Action::KittyKeyboard(KittyKeyboardOp::Push(0))))
    );
    assert_eq!(
        one(b"\x1b[<u"),
        is(Ok(Action::KittyKeyboard(KittyKeyboardOp::Pop(1))))
    );
    assert_eq!(one(b"\x1b[=1;9u"), is(Err(Skip::Malformed)));
}

#[test]
fn unknown_sequences_are_counted_not_decoded() {
    let shown = run(b"\x1b[?5z\x1b[42;1#z\x1bX");
    assert!(
        shown.results.iter().all(|r| r.starts_with("Err")),
        "{:?}",
        shown.results
    );
    let stats = shown.decoder.stats();
    assert!(stats.unknown >= 2, "{stats:?}");
}

#[test]
fn sweep_never_panics_and_ok_only_for_supported_keys() {
    let mut keys = std::collections::BTreeSet::new();
    for d in REGISTRY.iter().filter(|d| d.kind == SeqKind::Csi) {
        keys.insert((d.leader, d.intermediates.to_vec(), d.final_or_number));
    }
    for leader in [None, Some(b'?'), Some(b'>'), Some(b'<'), Some(b'=')] {
        for inter in [&b""[..], b" ", b"!", b"\"", b"#", b"$", b"'", b"*"] {
            for fin in 0x40u8..=0x7e {
                for params in ["", "0", "1", "1;2", "1;2;3", "99999", "1;2;3;4;5;6;7"] {
                    let mut bytes = b"\x1b[".to_vec();
                    bytes.extend(leader);
                    bytes.extend(params.as_bytes());
                    bytes.extend(inter);
                    bytes.push(fin);
                    let shown = run(&bytes);
                    let ok = shown.results.iter().any(|r| r.starts_with("Ok"));
                    if ok {
                        assert!(
                            keys.contains(&(leader, inter.to_vec(), u16::from(fin))),
                            "{bytes:?}"
                        );
                    }
                }
            }
        }
    }
    let _ = Support::Supported;
}
