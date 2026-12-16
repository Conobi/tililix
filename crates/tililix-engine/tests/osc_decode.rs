//! OSC bytes in, actions out, through the parser: terminators, framing, the spec's table rows and the
//! notification cases carried over from the libghostty-backed `tililix-vt`.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use decode_support::{check, is, one, run};
use std::borrow::Cow;
use tililix_engine::parser::{
    Action, ColourOp, DynSlot, DynamicItems, Link, Notification, PaletteItems, PaletteResetItems,
    ProgressState, PromptKind, PromptMark, Skip, Terminator,
};

fn note(title: &'static str, body: &'static str) -> Result<Action<'static>, Skip> {
    Ok(Action::Notify(Notification {
        title: Cow::Borrowed(title),
        body: Cow::Borrowed(body),
    }))
}

fn link(id: Option<&'static str>, uri: &'static str) -> Result<Action<'static>, Skip> {
    Ok(Action::Hyperlink(Some(Link { id, uri })))
}

fn prompt(kind: PromptKind) -> PromptMark<'static> {
    PromptMark {
        kind,
        prompt_line: None,
        redraw: None,
        exit_code: None,
        aid: None,
        continuation: false,
    }
}

#[test]
fn terminators_bel_and_st_give_the_same_action() {
    for body in [
        &b"0;t"[..],
        b"7;file:///a",
        b"8;;https://a.test",
        b"9;hi",
        b"9;4;1;5",
        b"777;notify;T;B",
        b"133;A",
    ] {
        let mut bel = b"\x1b]".to_vec();
        bel.extend_from_slice(body);
        let mut st = bel.clone();
        bel.push(0x07);
        st.extend_from_slice(b"\x1b\\");
        assert_eq!(one(&bel), one(&st), "{:?}", String::from_utf8_lossy(body));
    }
}

#[test]
fn colour_actions_carry_the_terminator() {
    check(&[
        (
            b"\x1b]4;1;?\x1b\\",
            Ok(Action::Colour(ColourOp::Palette(PaletteItems::new(
                b"1;?",
                Terminator::St,
            )))),
        ),
        (
            b"\x1b]11;?\x07",
            Ok(Action::Colour(ColourOp::Dynamic(DynamicItems::new(
                DynSlot::Background,
                b"?",
                Terminator::Bel,
            )))),
        ),
        (
            b"\x1b]104;3;4\x07",
            Ok(Action::Colour(ColourOp::PaletteReset(
                PaletteResetItems::new(b"3;4"),
            ))),
        ),
    ]);
}

#[test]
fn the_specs_osc_table_rows() {
    check(&[
        (
            b"\x1b]104\x07",
            Ok(Action::Colour(ColourOp::PaletteReset(
                PaletteResetItems::new(b""),
            ))),
        ),
        (
            b"\x1b]112\x07",
            Ok(Action::Colour(ColourOp::DynamicReset(DynSlot::Cursor))),
        ),
        // `OSC 0 BEL` clears the title too: the event cannot tell it from `OSC 0 ; BEL`.
        (b"\x1b]0\x07", Ok(Action::Title(""))),
        (b"\x1b]0;\x07", Ok(Action::Title(""))),
        (b"\x1b]7;file:///a\x07", Ok(Action::Pwd(b"file:///a"))),
        (b"\x1b]7;\xff\xfe\x07", Ok(Action::Pwd(b"\xff\xfe"))),
        (
            b"\x1b]8;;https://a.test\x1b\\",
            link(None, "https://a.test"),
        ),
        (
            b"\x1b]8;id=1;https://a.test\x07",
            link(Some("1"), "https://a.test"),
        ),
        (b"\x1b]8;;\x07", Ok(Action::Hyperlink(None))),
        (b"\x1b]0;\xff\x07", Err(Skip::Malformed)),
        (
            b"\x1b]133;D;abc\x07",
            Ok(Action::Prompt(prompt(PromptKind::CommandEnd))),
        ),
        (
            b"\x1b]133;A;aid=1;k=s\x07",
            Ok(Action::Prompt(PromptMark {
                aid: Some("1"),
                prompt_line: Some(tililix_engine::parser::PromptLine::Secondary),
                continuation: true,
                ..prompt(PromptKind::PromptStart)
            })),
        ),
        (
            b"\x1b]133;D;0\x07",
            Ok(Action::Prompt(PromptMark {
                exit_code: Some(0),
                ..prompt(PromptKind::CommandEnd)
            })),
        ),
    ]);
}

#[test]
fn prompt_letters_end_to_end() {
    use PromptKind::*;
    check(&[
        (b"\x1b]133;L\x07", Ok(Action::Prompt(prompt(FreshLine)))),
        (b"\x1b]133;A\x07", Ok(Action::Prompt(prompt(PromptStart)))),
        (b"\x1b]133;N\x07", Ok(Action::Prompt(prompt(NewCommand)))),
        (
            b"\x1b]133;P;k=c\x07",
            Ok(Action::Prompt(PromptMark {
                prompt_line: Some(tililix_engine::parser::PromptLine::Continuation),
                continuation: true,
                ..prompt(PromptText)
            })),
        ),
        (b"\x1b]133;B\x1b\\", Ok(Action::Prompt(prompt(InputStart)))),
        (b"\x1b]133;I\x07", Ok(Action::Prompt(prompt(InputToEol)))),
        (b"\x1b]133;C\x07", Ok(Action::Prompt(prompt(OutputStart)))),
        (b"\x1b]133;D\x07", Ok(Action::Prompt(prompt(CommandEnd)))),
        // libghostty has no `M`, and `L` takes no options.
        (b"\x1b]133;M\x07", Err(Skip::Malformed)),
        (b"\x1b]133;L;x\x07", Err(Skip::Malformed)),
    ]);
}

#[test]
fn osc_nine_forms() {
    check(&[
        (b"\x1b]9;text\x07", note("", "text")),
        (
            b"\x1b]9;4;3;50\x07",
            Ok(Action::Progress(ProgressState::Indeterminate)),
        ),
        (b"\x1b]9;4;9\x07", Err(Skip::Malformed)),
        (b"\x1b]9;9;/path\x07", Ok(Action::Pwd(b"/path"))),
        (b"\x1b]9;1\x07", Err(Skip::Malformed)),
        (b"\x1b]9;1;100\x07", Err(Skip::Ignored)),
        (b"\x1b]9;10;1\x07", Err(Skip::Ignored)),
        (b"\x1b]9;11;comment\x07", Err(Skip::Ignored)),
        (
            b"\x1b]9;12\x07",
            Ok(Action::Prompt(prompt(PromptKind::PromptStart))),
        ),
    ]);
    for n in 1..=12u8 {
        let result = one(format!("\x1b]9;{n}\x07").as_bytes());
        assert!(!result.starts_with("Ok(Notify"), "9;{n}: {result}");
    }
}

#[test]
fn notification_cases_of_the_libghostty_backed_terminal() {
    check(&[
        (b"\x1b]9;Build done\x07", note("", "Build done")),
        (b"\x1b]9;Build done\x1b\\", note("", "Build done")),
        (
            b"\x1b]777;notify;Title;Body;with;semicolons\x07",
            note("Title", "Body;with;semicolons"),
        ),
        (b"\x1b]777;notify;T\xff;B\x07", note("T\u{FFFD}", "B")),
        (b"\x1b]9;3 tests failed\x07", note("", "3 tests failed")),
        (
            b"\x1b]9;2026-10-04 backup done\x07",
            note("", "2026-10-04 backup done"),
        ),
    ]);
    // None of these may become a notification.
    for seq in [
        &b"\x1b]9;1\x07"[..],
        b"\x1b]9;7\x07",
        b"\x1b]9;4\x07",
        b"\x1b]9;4;5\x07",
        b"\x1b]9;42;payload\x07",
        b"\x1b]9;12\x07",
        b"\x1b]9;12;x\x07",
        b"\x1b]9;1;10\x07",
        b"\x1b]9;7;touch /tmp/tililix-should-not-exist\x07",
        b"\x1b]9;9;/etc\x07",
        b"\x1b]9;4;1;50\x07",
    ] {
        let result = one(seq);
        assert!(
            !result.starts_with("Ok(Notify"),
            "{:?}: {result}",
            String::from_utf8_lossy(seq)
        );
    }
}

#[test]
fn progress_states_and_clamps() {
    use ProgressState::*;
    check(&[
        (b"\x1b]9;4;0\x07", Ok(Action::Progress(Remove))),
        (b"\x1b]9;4;1;42\x07", Ok(Action::Progress(Set(42)))),
        (b"\x1b]9;4;1\x07", Ok(Action::Progress(Set(0)))),
        (b"\x1b]9;4;2\x07", Ok(Action::Progress(Error(None)))),
        (b"\x1b]9;4;2;7\x07", Ok(Action::Progress(Error(Some(7))))),
        (b"\x1b]9;4;3\x07", Ok(Action::Progress(Indeterminate))),
        (b"\x1b]9;4;4\x07", Ok(Action::Progress(Paused(None)))),
        (
            b"\x1b]9;4;4;75\x1b\\",
            Ok(Action::Progress(Paused(Some(75)))),
        ),
        (b"\x1b]9;4;0;\x1b\\", Ok(Action::Progress(Remove))),
        (b"\x1b]9;4;1;150\x07", Ok(Action::Progress(Set(100)))),
        (
            b"\x1b]9;4;2;999\x07",
            Ok(Action::Progress(Error(Some(100)))),
        ),
    ]);
}

#[test]
fn c0_bytes_in_payloads_are_dropped_before_decoding() {
    check(&[(b"\x1b]0;a\x01b\x02c\x07", Ok(Action::Title("abc")))]);
}

#[test]
fn non_canonical_numbers_are_skipped() {
    for seq in [
        &b"\x1b]00;t\x07"[..],
        b"\x1b]+0;t\x07",
        b"\x1b]12345;t\x07",
        b"\x1b]0 ;t\x07",
        b"\x1b]5\x012;x\x07",
    ] {
        assert!(
            run(seq).results.is_empty(),
            "{:?}",
            String::from_utf8_lossy(seq)
        );
    }
}

#[test]
fn unsupported_oscs_are_skipped_without_events() {
    for number in [21, 22, 66, 72, 99, 3008, 7501] {
        let seq = format!("\x1b]{number};x\x07");
        assert!(run(seq.as_bytes()).results.is_empty(), "OSC {number}");
    }
}

#[test]
fn ignored_rows_are_counted_not_decoded() {
    for number in [1, 5, 105] {
        let seq = format!("\x1b]{number};x\x07");
        assert_eq!(one(seq.as_bytes()), is(Err(Skip::Ignored)), "OSC {number}");
    }
}

#[test]
fn stream_oscs_are_handed_on_not_decoded() {
    for seq in [
        &b"\x1b]52;c;AAAA\x07"[..],
        b"\x1b]5522;type=read\x07",
        b"\x1b]1337;Copy=:AAAA\x07",
    ] {
        let shown = run(seq);
        assert!(
            shown
                .results
                .first()
                .is_some_and(|r| r.starts_with("Ok(Stream(Begin(")),
            "{shown:?}",
            shown = shown.results
        );
        assert!(shown
            .results
            .last()
            .is_some_and(|r| r.starts_with("Ok(Stream(End(")));
        let stats = shown.decoder.stats();
        assert_eq!(
            stats.unknown + stats.unsupported + stats.malformed + stats.parsed_ignored,
            0
        );
    }
}
