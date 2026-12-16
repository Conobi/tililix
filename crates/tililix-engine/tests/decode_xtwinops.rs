//! XTWINOPS: the forms the engine acts on, and the proof that nothing else decodes or replies.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use decode_support::{is, one, run};
use tililix_engine::parser::{
    Action, Csi, Decoder, Event, Query, SepSet, SizeQuery, Skip, WindowOp,
};

/// The `Debug` text of the decode result of `CSI params t`, built without the parser.
fn win(params: &[u16]) -> String {
    let csi = Csi {
        leader: None,
        params,
        colons: SepSet(0),
        intermediates: &[],
        final_byte: b't',
    };
    format!("{:?}", Decoder::new().decode_result(Event::Csi(csi)))
}

#[test]
fn resize_takes_rows_and_columns_and_zero_keeps_the_size() {
    // Catches: `8 if count <= 3` loses its guard and swapped rows and columns.
    let resize = |rows, cols| is(Ok(Action::Window(WindowOp::ResizeChars { rows, cols })));
    assert_eq!(win(&[8, 24, 80]), resize(24, 80));
    assert_eq!(win(&[8, 0, 0]), resize(0, 0));
    assert_eq!(win(&[8]), resize(0, 0));
    assert_eq!(win(&[8, 24]), resize(24, 0));
    assert_eq!(win(&[8, 1, 2, 3]), is(Err(Skip::Malformed)));
    assert_eq!(one(b"\x1b[8;24;80t"), resize(24, 80));
}

#[test]
fn size_reports_take_exactly_one_parameter() {
    // Catches: a report that also answers with extra parameters present.
    for (n, want) in [
        (14u16, SizeQuery::TextPixels),
        (16, SizeQuery::CellPixels),
        (18, SizeQuery::TextChars),
        (19, SizeQuery::ScreenChars),
    ] {
        assert_eq!(win(&[n]), is(Ok(Action::Query(Query::Size(want)))), "{n}");
        assert_eq!(win(&[n, 1]), is(Err(Skip::Malformed)), "{n};1");
        assert_eq!(win(&[n, 0, 0]), is(Err(Skip::Malformed)), "{n};0;0");
    }
    assert_eq!(
        one(b"\x1b[18t"),
        is(Ok(Action::Query(Query::Size(SizeQuery::TextChars))))
    );
}

#[test]
fn the_title_stack_pushes_and_pops_the_window_title() {
    // Catches: push and pop swapped, or the bare forms refused.
    let push = is(Ok(Action::Window(WindowOp::TitlePush)));
    let pop = is(Ok(Action::Window(WindowOp::TitlePop)));
    assert_eq!(win(&[22, 0]), push);
    assert_eq!(win(&[22, 2]), push);
    assert_eq!(win(&[22]), push, "bare 22 is parameter 0");
    assert_eq!(
        win(&[22, 2, 7]),
        push,
        "the stack index is accepted and ignored"
    );
    assert_eq!(win(&[23, 0]), pop);
    assert_eq!(win(&[23, 2]), pop);
    assert_eq!(win(&[23]), pop);
    assert_eq!(one(b"\x1b[22;2t"), push);
    assert_eq!(one(b"\x1b[23;2t"), pop);
}

#[test]
fn icon_only_title_stack_is_ignored_and_odd_forms_are_malformed() {
    // Catches: `22;1` (icon title only) pushing the window title.
    assert_eq!(win(&[22, 1]), is(Err(Skip::Ignored)));
    assert_eq!(win(&[23, 1, 5]), is(Err(Skip::Ignored)));
    assert_eq!(win(&[22, 3]), is(Err(Skip::Malformed)));
    assert_eq!(win(&[23, 9]), is(Err(Skip::Malformed)));
    assert_eq!(win(&[22, 0, 1, 2]), is(Err(Skip::Malformed)));
}

#[test]
fn title_report_is_never_answered() {
    // Catches: `CSI 21 t` turning into a query (the title-report vulnerability class).
    let shown = run(b"\x1b[21t");
    assert_eq!(shown.results, vec![is(Err(Skip::Ignored))]);
    assert_eq!(shown.decoder.stats().parsed_ignored, 1);
    assert_eq!(win(&[21, 1]), is(Err(Skip::Malformed)));
    assert_eq!(win(&[21, 2]), is(Err(Skip::Malformed)));
}

#[test]
fn decrqcra_is_never_answered() {
    // Pins the registry row (not a decoder of this file): a DECRQCRA row that stops returning `Ignored` fails here.
    assert_eq!(one(b"\x1b[1;1;1;1;2;2*y"), is(Err(Skip::Ignored)));
    assert_eq!(one(b"\x1b[*y"), is(Err(Skip::Ignored)));
}

#[test]
fn the_other_window_operations_are_unsupported() {
    // Catches: the `_ => Err(Skip::Unsupported)` arm turned into a decode of `13` or `20`.
    // Window position, de-iconify, move, raise, lower, refresh, report position and the rest: never an action.
    for first in [
        0u16, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 13, 15, 17, 20, 24, 25, 26, 27, 28, 29, 30, 31, 32,
        65535,
    ] {
        assert_eq!(win(&[first]), is(Err(Skip::Unsupported)), "{first}");
        assert_eq!(
            win(&[first, 5, 5]),
            is(Err(Skip::Unsupported)),
            "{first};5;5"
        );
    }
}

/// Every first parameter, with one to three parameters in all, the others drawn from five values: the
/// decoder produces only the listed forms, answers only 14, 16, 18 and 19 with exactly one parameter, never
/// decodes 21, and drops every other event with exactly one counter.
/// Catches: a size query for 21 or for a form with extra parameters, a resize for another first parameter.
#[test]
fn only_the_listed_forms_ever_decode_and_nothing_else_replies() {
    let extra = [0u16, 1, 2, 9, 65535];
    let mut checked = 0u64;
    for first in 0..=u16::MAX {
        let mut lists: Vec<Vec<u16>> = vec![vec![first]];
        for a in extra {
            lists.push(vec![first, a]);
            for b in extra {
                lists.push(vec![first, a, b]);
            }
        }
        for params in &lists {
            let n = params.len();
            let at = |i: usize| params.get(i).copied().unwrap_or(0);
            let csi = Csi {
                leader: None,
                params,
                colons: SepSet(0),
                intermediates: &[],
                final_byte: b't',
            };
            let mut decoder = Decoder::new();
            let result = decoder.decode_result(Event::Csi(csi));
            if !matches!(first, 8 | 14 | 16 | 18 | 19 | 21 | 22 | 23) {
                assert_eq!(result, Err(Skip::Unsupported), "{params:?}");
            }
            if let Ok(action) = &result {
                match action {
                    Action::Query(Query::Size(_)) => {
                        assert!(matches!(first, 14 | 16 | 18 | 19) && n == 1, "{params:?}");
                    }
                    Action::Window(WindowOp::ResizeChars { rows, cols }) => {
                        assert!(first == 8 && *rows == at(1) && *cols == at(2), "{params:?}");
                    }
                    Action::Window(WindowOp::TitlePush) => {
                        assert!(first == 22 && matches!(at(1), 0 | 2), "{params:?}");
                    }
                    Action::Window(WindowOp::TitlePop) => {
                        assert!(first == 23 && matches!(at(1), 0 | 2), "{params:?}");
                    }
                    other => panic!("XTWINOPS produced {other:?} for {params:?}"),
                }
            }
            assert!(!(first == 21 && result.is_ok()), "{params:?}");
            let stats = decoder.stats();
            let dropped =
                stats.unknown + stats.unsupported + stats.malformed + stats.parsed_ignored;
            assert_eq!(dropped, u64::from(result.is_err()), "{params:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 65_536 * 31, "the sweep shrank");
}
