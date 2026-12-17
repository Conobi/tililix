//! A scrolled frame kept up to date by incremental captures equals a fresh capture of the same
//! window, over random streams of output, settling, resizes, scrollback erases, captures at
//! several anchors and captures that are begun and dropped.

mod view_support;

use proptest::prelude::*;
use tililix_engine::readers::frame::{Frame, RowKind, ViewRequest};
use view_support::*;

#[derive(Clone, Debug)]
enum Op {
    Line(u8),
    Lines(u8),
    Settle,
    Resize(u16, u16),
    EraseScrollback,
    CaptureAt { line: u16, window: u16 },
    CaptureFollow,
    DropAt { line: u16, window: u16 },
    DropFollow,
}

// proptest's `prop_oneof!` expands to a boxed union that the engine's disallowed-types lint rejects.
#[allow(clippy::disallowed_types)]
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0_u8..40).prop_map(Op::Line),
        (1_u8..14).prop_map(Op::Lines),
        Just(Op::Settle),
        (3_u16..9, 6_u16..17).prop_map(|(r, c)| Op::Resize(r, c)),
        Just(Op::EraseScrollback),
        (any::<u16>(), 1_u16..12).prop_map(|(line, window)| Op::CaptureAt { line, window }),
        Just(Op::CaptureFollow),
        (any::<u16>(), 1_u16..12).prop_map(|(line, window)| Op::DropAt { line, window }),
        Just(Op::DropFollow),
    ]
}

/// What a reader can see of a frame, rows in order.
type Seen = ((usize, usize), Vec<(RowKind, String, Option<(u64, u32)>)>);

fn seen(frame: &Frame) -> Seen {
    let rows = (0..frame.rows())
        .map(|r| {
            let row = frame.row(r);
            (
                row.kind(),
                frame_text(frame, r),
                row.key().map(|k| (k.line.get(), k.start)),
            )
        })
        .collect();
    (frame.size(), rows)
}

fn capture(v: &mut VRig, frame: &mut Frame, req: ViewRequest) -> bool {
    frame
        .begin(v.inputs(), req)
        .map(|p| p.complete().needs_retry)
        .unwrap_or(false)
}

/// Captures until no read asks for a retry (bounded), so a frame is compared once it converged.
fn settled(v: &mut VRig, frame: &mut Frame, req: ViewRequest) {
    for _ in 0..4 {
        if !capture(v, frame, req) {
            return;
        }
    }
}

fn run(steps: &[(Op, bool)]) -> Result<(), String> {
    let mut v = VRig::new(5, 12);
    let (mut a, mut b) = (Frame::new(), Frame::new());
    let mut n = 0_u32;
    // The host anchor of the last `At` request: freed before the next step, because a screen holds only a few.
    let mut held = None;
    for (i, (op, every)) in steps.iter().enumerate() {
        if let Some(anchor) = held.take() {
            v.h.s.untrack(anchor);
        }
        let request = match op {
            Op::Line(len) => {
                n += 1;
                let text = format!("{n}:{}", "x".repeat(usize::from(*len)));
                v.line(&text);
                continue;
            }
            Op::Lines(count) => {
                v.lines(usize::from(*count), "l");
                continue;
            }
            Op::Settle => {
                v.settle();
                continue;
            }
            Op::Resize(rows, cols) => {
                resize(&mut v, *rows, *cols);
                continue;
            }
            Op::EraseScrollback => {
                v.h.s.erase_scrollback();
                continue;
            }
            Op::CaptureFollow | Op::DropFollow => ViewRequest::follow(v.h.s.size().rows),
            Op::CaptureAt { line, window } | Op::DropAt { line, window } => {
                let lines = v.h.s.history_state().lines.max(1);
                let anchor = v.anchor_on_line(u64::from(*line) % lines);
                held = Some(anchor);
                ViewRequest::at(anchor, *window)
            }
        };
        if matches!(op, Op::DropAt { .. } | Op::DropFollow) {
            drop(a.begin(v.inputs(), request));
            continue;
        }
        settled(&mut v, &mut a, request);
        if *every {
            settled(&mut v, &mut b, request);
        }
        let mut fresh = Frame::new();
        settled(&mut v, &mut fresh, request);
        if seen(&a) != seen(&fresh) {
            return Err(format!(
                "step {i} {op:?}: the incremental frame differs from a fresh capture\n{:?}\n{:?}",
                seen(&a),
                seen(&fresh)
            ));
        }
        if *every && seen(&b) != seen(&fresh) {
            return Err(format!(
                "step {i} {op:?}: the sparse frame differs from a fresh capture"
            ));
        }
    }
    Ok(())
}

/// Seventeen steps that each take a host anchor once ran the screen out of them: the seed of a failure the
/// property found at a high case count.
#[test]
fn many_anchor_taking_steps_do_not_run_the_screen_out_of_anchors() {
    let at = |drop: bool| {
        let (line, window) = (0, 1);
        if drop {
            Op::DropAt { line, window }
        } else {
            Op::CaptureAt { line, window }
        }
    };
    let drops = [
        true, true, false, false, true, true, false, false, true, false, false, false, true, false,
        false, false, false,
    ];
    let steps: Vec<(Op, bool)> = drops.iter().map(|d| (at(*d), false)).collect();
    assert_eq!(run(&steps), Ok(()));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn a_scrolled_incremental_frame_equals_a_fresh_capture(
        steps in proptest::collection::vec((op(), any::<bool>()), 1..40)
    ) {
        if let Err(why) = run(&steps) {
            prop_assert!(false, "{why}");
        }
    }
}
