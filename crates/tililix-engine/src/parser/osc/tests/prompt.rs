//! OSC 133 marks and their options (libghostty's letters `L A N P B I C D`; there is no `M`).

use super::decode;
use crate::parser::action::{Action, PromptKind, PromptLine, PromptMark, Redraw};
use crate::parser::registry::{Decoded, Skip};

fn mark(kind: PromptKind) -> PromptMark<'static> {
    PromptMark {
        kind,
        prompt_line: None,
        redraw: None,
        exit_code: None,
        aid: None,
        continuation: false,
    }
}

fn ok(m: PromptMark<'_>) -> Decoded<'_> {
    Ok(Action::Prompt(m))
}

const LETTERS: [(&[u8], PromptKind); 8] = [
    (b"L", PromptKind::FreshLine),
    (b"A", PromptKind::PromptStart),
    (b"N", PromptKind::NewCommand),
    (b"P", PromptKind::PromptText),
    (b"B", PromptKind::InputStart),
    (b"I", PromptKind::InputToEol),
    (b"C", PromptKind::OutputStart),
    (b"D", PromptKind::CommandEnd),
];

#[test]
fn marks() {
    for (payload, kind) in LETTERS {
        assert_eq!(decode(133, payload), ok(mark(kind)), "{payload:?}");
    }
}

#[test]
fn letters_are_never_merged() {
    // The consumer treats them differently: `A` does a fresh line and `P` does not; `B` clears the input
    // explicitly and `I` at the end of the line; `N` is `A` for libghostty but stays its own kind here.
    for (i, (a, _)) in LETTERS.iter().enumerate() {
        for (b, _) in LETTERS.iter().skip(i + 1) {
            assert_ne!(
                decode(133, a),
                decode(133, b),
                "{a:?} and {b:?} decode alike"
            );
        }
    }
}

#[test]
fn options() {
    let secondary = PromptMark {
        aid: Some("1"),
        prompt_line: Some(PromptLine::Secondary),
        continuation: true,
        ..mark(PromptKind::PromptStart)
    };
    assert_eq!(decode(133, b"A;aid=1;k=s"), ok(secondary));
    for (text, line, continuation) in [
        ("i", Some(PromptLine::Initial), false),
        ("r", Some(PromptLine::Right), false),
        ("c", Some(PromptLine::Continuation), true),
        ("s", Some(PromptLine::Secondary), true),
        ("x", None, false),
        ("cc", None, false),
        ("", None, false),
    ] {
        // `A`, `N` and `P` are the letters libghostty reads `k` for.
        for (letter, kind) in [
            ("A", PromptKind::PromptStart),
            ("N", PromptKind::NewCommand),
            ("P", PromptKind::PromptText),
        ] {
            let payload = format!("{letter};k={text}");
            let want = PromptMark {
                prompt_line: line,
                continuation,
                ..mark(kind)
            };
            assert_eq!(decode(133, payload.as_bytes()), ok(want), "{payload}");
        }
    }
    for (text, redraw) in [
        ("0", Some(Redraw::False)),
        ("1", Some(Redraw::True)),
        ("last", Some(Redraw::Last)),
        ("maybe", None),
    ] {
        let payload = format!("A;redraw={text}");
        let want = PromptMark {
            redraw,
            ..mark(PromptKind::PromptStart)
        };
        assert_eq!(decode(133, payload.as_bytes()), ok(want), "{payload}");
    }
}

#[test]
fn options_are_accepted_after_every_letter_but_l() {
    // An empty option list and options libghostty reads but `PromptMark` has no field for are not errors.
    for (payload, kind) in LETTERS.into_iter().filter(|(p, _)| *p != b"L") {
        let bare = [payload, &b";"[..]].concat();
        assert_eq!(decode(133, &bare), ok(mark(kind)), "{bare:?}");
        let with = [
            payload,
            &b";cl=line;click_events=1;special_key=1;err=x;cmdline=ls"[..],
        ]
        .concat();
        assert_eq!(decode(133, &with), ok(mark(kind)), "{with:?}");
    }
}

#[test]
fn option_scanning_is_first_match_and_ignores_the_unknown() {
    let id = |s| PromptMark {
        aid: Some(s),
        ..mark(PromptKind::PromptStart)
    };
    assert_eq!(decode(133, b"A;foo=bar;aid=7"), ok(id("7")));
    assert_eq!(decode(133, b"A;aid=1;aid=2"), ok(id("1")));
    assert_eq!(decode(133, b"A;aid="), ok(id("")));
    assert_eq!(
        decode(133, b"A;aid=\xff"),
        ok(mark(PromptKind::PromptStart))
    );
    // The first `k=` decides even when its value is invalid (libghostty's `Option.read`).
    assert_eq!(decode(133, b"A;k=x;k=s"), ok(mark(PromptKind::PromptStart)));
    let all = PromptMark {
        aid: Some("q"),
        redraw: Some(Redraw::False),
        prompt_line: Some(PromptLine::Secondary),
        continuation: true,
        ..mark(PromptKind::PromptStart)
    };
    assert_eq!(decode(133, b"A;k=s;redraw=0;aid=q"), ok(all));
}

#[test]
fn exit_code_only_on_d() {
    let end = |code| PromptMark {
        exit_code: code,
        ..mark(PromptKind::CommandEnd)
    };
    assert_eq!(decode(133, b"D;0"), ok(end(Some(0))));
    assert_eq!(decode(133, b"D;137"), ok(end(Some(137))));
    assert_eq!(decode(133, b"D;-1"), ok(end(Some(-1))));
    assert_eq!(decode(133, b"D;+5"), ok(end(Some(5)))); // as libghostty's `parseInt`
    assert_eq!(decode(133, b"D;abc"), ok(end(None)));
    assert_eq!(decode(133, b"D;99999999999"), ok(end(None)));
    assert_eq!(decode(133, b"D;"), ok(end(None)));
    assert_eq!(decode(133, b"D"), ok(end(None)));
    // Only the first item is the code; `aid` is still found anywhere.
    let both = PromptMark {
        aid: Some("z"),
        ..end(Some(137))
    };
    assert_eq!(decode(133, b"D;137;aid=z"), ok(both));
    assert_eq!(
        decode(133, b"D;aid=x;5"),
        ok(PromptMark {
            aid: Some("x"),
            ..end(None)
        })
    );
    // Other marks never carry one.
    assert_eq!(decode(133, b"A;5"), ok(mark(PromptKind::PromptStart)));
    assert_eq!(decode(133, b"B;0"), ok(mark(PromptKind::InputStart)));
    assert_eq!(decode(133, b"I;0"), ok(mark(PromptKind::InputToEol)));
}

#[test]
fn bad_shapes_are_malformed() {
    // `M` is not a letter (libghostty has none); `L` takes no options.
    for bad in [
        &b""[..],
        b"Z",
        b"a",
        b"M",
        b"M;x",
        b"Ax",
        b"L;x",
        b"L;",
        b"Lx",
        b";A",
        b"AA;k=s",
        b"D0",
        b"P0",
    ] {
        assert_eq!(decode(133, bad), Err(Skip::Malformed), "{bad:?}");
    }
    // After a letter, `;` and anything (even only separators) is an option list.
    assert_eq!(decode(133, b"N;;"), ok(mark(PromptKind::NewCommand)));
}
