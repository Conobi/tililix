//! `MarkResolver`: byte ranges of lines to cells of the frame, in bounded steps.

mod search_support;

use search_support::ERig;
use tililix_engine::readers::search::{
    LineMarks, MarkResolver, ResolveLimits, ResolveStep, SearchCells,
};
use tililix_engine::storage::{BlockCache, DEFAULT_CACHE_BYTES};

fn drive(r: &mut MarkResolver, v: &mut ERig, cache: &mut BlockCache) -> (usize, ResolveStep) {
    let mut steps = 0;
    loop {
        steps += 1;
        let hs = v.engine.history_snapshot();
        match r.step(&v.frame, &hs, cache) {
            ResolveStep::More => assert!(steps < 10_000, "a resolver that never ends"),
            other => return (steps, other),
        }
    }
}

fn cache() -> BlockCache {
    BlockCache::new(DEFAULT_CACHE_BYTES)
}

fn done(out: (usize, ResolveStep)) -> SearchCells {
    match out.1 {
        ResolveStep::Done(c) => c,
        other => panic!("expected Done, got {other:?}"),
    }
}

#[test]
fn marks_in_sealed_history_become_runs_on_the_right_rows() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    v.scroll_to_line(100);
    let line = v.line_id(105);
    let marks = vec![LineMarks {
        line,
        matches: vec![(5, 8)],
    }];
    let mut r = v.resolver(marks, Some((line, 5)), ResolveLimits::DEFAULT);
    let cells = done(drive(&mut r, &mut v, &mut cache()));
    assert_eq!(cells.matches.len(), 1);
    let run = cells.matches[0];
    assert_eq!((run.row, run.first, run.last), (v.row_of_line(105), 5, 7));
    assert_eq!(
        cells.selected, cells.matches,
        "the selected match is marked too"
    );
}

#[test]
fn a_clear_between_steps_stops_the_resolve_without_an_answer() {
    let mut v = ERig::numbered_lines(24, 80, 400);
    v.scroll_to_line(100);
    let marks: Vec<LineMarks> = (100..124)
        .map(|n| LineMarks {
            line: v.line_id(n),
            matches: vec![(0, 4)],
        })
        .collect();
    let limits = ResolveLimits {
        step_lines: 4,
        ..ResolveLimits::DEFAULT
    };
    let mut r = v.resolver(marks, None, limits);
    let mut c = cache();
    let hs = v.engine.history_snapshot();
    assert!(matches!(r.step(&v.frame, &hs, &mut c), ResolveStep::More));
    v.feed(b"\x1b[3J");
    let hs = v.engine.history_snapshot();
    assert!(matches!(r.step(&v.frame, &hs, &mut c), ResolveStep::Stale));
}

#[test]
fn the_first_256_matches_are_exact_and_the_rest_are_whole_rows() {
    let mut v = ERig::repeated_lines(24, 80, 24, "aaaa aaaa aaaa aaaa aaaa");
    // the last visible line is the empty cursor line: nothing to mark
    let lines = {
        let mut l = v.visible_lines();
        l.pop();
        l
    };
    let marks: Vec<LineMarks> = v
        .visible_lines()
        .into_iter()
        .map(|l| LineMarks {
            line: l,
            matches: (0..5).map(|k| (k * 5, k * 5 + 4)).collect(),
        })
        .collect();
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert_eq!(c.matches.len(), 5 * lines.len());
    let marks: Vec<LineMarks> = v
        .visible_lines()
        .into_iter()
        .map(|l| LineMarks {
            line: l,
            matches: (0..50).map(|k| (k, k + 1)).collect(),
        })
        .collect();
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert!(
        c.matches
            .iter()
            .filter(|m| m.first == 0 && m.last == 79)
            .count()
            >= 10
    );
    assert!(
        c.matches.len() <= 256 + 24,
        "bounded by the cap plus one run per row"
    );
}

#[test]
fn work_per_step_is_bounded_and_the_resolve_resumes() {
    let mut v = ERig::numbered_lines(24, 80, 400);
    v.scroll_to_line(100);
    let marks: Vec<LineMarks> = (100..124)
        .map(|n| LineMarks {
            line: v.line_id(n),
            matches: vec![(0, 4)],
        })
        .collect();
    let limits = ResolveLimits {
        step_lines: 4,
        ..ResolveLimits::DEFAULT
    };
    let mut r = v.resolver(marks, None, limits);
    let (steps, out) = drive(&mut r, &mut v, &mut cache());
    assert!(steps >= 6, "24 lines at 4 per step, got {steps} steps");
    assert_eq!(done((steps, out)).matches.len(), 24);
}

#[test]
fn unsorted_offsets_are_sorted_not_an_error() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    v.scroll_to_line(100);
    let line = v.line_id(105);
    let marks = vec![LineMarks {
        line,
        matches: vec![(9, 10), (2, 3), (2, 3)],
    }];
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    let cols: Vec<(usize, usize)> = c.matches.iter().map(|m| (m.first, m.last)).collect();
    assert_eq!(cols, [(2, 2), (9, 9)]);
}

#[test]
fn a_snapshot_with_another_first_line_than_the_frames_base_is_stale() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    v.scroll_to_line(100);
    let marks = vec![LineMarks {
        line: v.line_id(105),
        matches: vec![(5, 8)],
    }];
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    v.budget_lines(50);
    v.push_lines(100);
    let hs = v.engine.history_snapshot();
    assert!(matches!(
        r.step(&v.frame, &hs, &mut cache()),
        ResolveStep::Stale
    ));
}

#[test]
fn marks_outside_the_frame_are_skipped() {
    let mut v = ERig::numbered_lines(24, 80, 400);
    v.scroll_to_line(100);
    let marks: Vec<LineMarks> = (0..90)
        .map(|n| LineMarks {
            line: v.line_id(n),
            matches: vec![(0, 4)],
        })
        .collect();
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let mut c = cache();
    let (steps, out) = drive(&mut r, &mut v, &mut c);
    assert_eq!(steps, 1, "skipping costs no step");
    assert_eq!(c.decodes(), 0, "marks outside the frame decode nothing");
    assert!(done((steps, out)).matches.is_empty());
}

#[test]
fn an_unsealed_line_is_located_from_frame_rows() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    let sealed_end = v.engine.history_snapshot().sealed_end();
    let line = v
        .visible_lines()
        .into_iter()
        .find(|l| *l >= sealed_end)
        .expect("a visible unsealed line");
    let row = (0..v.frame.rows())
        .find(|&r| v.frame.row(r).key().is_some_and(|k| k.line == line))
        .expect("its row");
    let marks = vec![LineMarks {
        line,
        matches: vec![(5, 8)],
    }];
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert_eq!(c.matches.len(), 1);
    assert_eq!(
        (c.matches[0].row, c.matches[0].first, c.matches[0].last),
        (row, 5, 7)
    );
}

#[test]
fn a_match_wrapping_over_two_rows_gives_two_runs() {
    let mut v = ERig::repeated_lines(24, 10, 40, "abcdefghijklmnopqrst");
    v.scroll_to_line(6);
    let line = v.visible_lines()[1];
    let marks = vec![LineMarks {
        line,
        matches: vec![(8, 12)],
    }];
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert_eq!(c.matches.len(), 2);
    assert_eq!((c.matches[0].first, c.matches[0].last), (8, 9));
    assert_eq!((c.matches[1].first, c.matches[1].last), (0, 1));
    assert_eq!(c.matches[1].row, c.matches[0].row + 1);
}

#[test]
fn a_huge_wrapped_line_is_whole_rows_not_a_scan() {
    let mut v = ERig::new(24, 80);
    v.feed(&[b"x".repeat(80 * 400), b"\r\n".to_vec()].concat());
    v.push_lines(40);
    v.settle();
    v.engine
        .scroll_view(tililix_engine::engine::ViewScroll::Top);
    v.capture();
    let line = v.line_id(0);
    let marks = vec![LineMarks {
        line,
        matches: vec![(0, 4)],
    }];
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert!(!c.matches.is_empty());
    assert!(
        c.matches.iter().all(|m| m.first == 0 && m.last == 79),
        "400 rows > locate_rows"
    );
}

#[test]
fn unscanned_widths_still_end_with_an_answer() {
    let mut v = ERig::new(24, 80);
    v.push_lines(600);
    v.engine.screens_mut().settle();
    v.capture();
    let marks: Vec<LineMarks> = v
        .visible_lines()
        .into_iter()
        .map(|l| LineMarks {
            line: l,
            matches: vec![(0, 4)],
        })
        .collect();
    let n = marks.len();
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let (_, out) = drive(&mut r, &mut v, &mut cache());
    match out {
        ResolveStep::Done(c) => assert!(c.matches.len() >= n.saturating_sub(1)),
        ResolveStep::Stale => {}
        ResolveStep::More => panic!("never More at the end"),
    }
}

/// The line `hidden visible` with `hidden` concealed (SGR 8), then a space and `visible`.
const CONCEALED: &[u8] = b"\x1b[8mhidden\x1b[28m visible\r\n";

fn runs(c: &SearchCells) -> Vec<(usize, usize)> {
    c.matches.iter().map(|m| (m.first, m.last)).collect()
}

#[test]
fn a_sealed_match_over_concealed_text_leaves_the_concealed_cells_out() {
    let mut v = ERig::new(24, 80);
    v.feed(CONCEALED);
    v.push_lines(100);
    v.settle();
    v.scroll_to_line(0);
    let line = v.line_id(0);
    let marks = vec![LineMarks {
        line,
        matches: vec![(0, 14)],
    }];
    let mut r = v.resolver(marks, Some((line, 0)), ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert_eq!(runs(&c), [(6, 13)], "only the visible cells are marked");
    assert_eq!(
        c.selected, c.matches,
        "the selected match is filtered the same way"
    );
}

#[test]
fn an_unsealed_match_over_concealed_text_leaves_the_concealed_cells_out() {
    let mut v = ERig::new(24, 80);
    v.feed(CONCEALED);
    v.capture();
    let line = v.visible_lines()[0];
    assert!(
        line >= v.engine.history_snapshot().sealed_end(),
        "the line is unsealed"
    );
    let marks = vec![LineMarks {
        line,
        matches: vec![(0, 14)],
    }];
    let mut r = v.resolver(marks, Some((line, 0)), ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert_eq!(runs(&c), [(6, 13)]);
    assert_eq!(c.selected, c.matches);
}

#[test]
fn a_fully_concealed_match_marks_nothing_even_as_a_whole_row() {
    let mut v = ERig::new(24, 80);
    v.feed(b"\x1b[8msecret\x1b[28m\r\n");
    v.capture();
    let line = v.visible_lines()[0];
    let marks = vec![LineMarks {
        line,
        matches: vec![(0, 6)],
    }];
    for limits in [
        ResolveLimits::DEFAULT,
        ResolveLimits {
            cap_matches: 0,
            ..ResolveLimits::DEFAULT
        },
    ] {
        let mut r = v.resolver(marks.clone(), Some((line, 0)), limits);
        let c = done(drive(&mut r, &mut v, &mut cache()));
        assert!(
            c.matches.is_empty() && c.selected.is_empty(),
            "no run reveals {c:?}"
        );
    }
}

#[test]
fn the_whole_row_fallback_skips_rows_holding_concealed_cells() {
    let mut v = ERig::new(24, 80);
    v.feed(CONCEALED);
    v.capture();
    let line = v.visible_lines()[0];
    let marks = vec![LineMarks {
        line,
        matches: vec![(0, 14)],
    }];
    let limits = ResolveLimits {
        cap_matches: 0,
        ..ResolveLimits::DEFAULT
    };
    let mut r = v.resolver(marks, None, limits);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert!(
        c.matches.is_empty(),
        "a row with hidden text gets no whole-row run, got {c:?}"
    );
}

#[test]
fn a_marked_long_line_is_bounded_before_any_piece_is_decoded() {
    let mut v = ERig::new(24, 80);
    v.feed(&[b"x".repeat(2_600_000), b"\r\n".to_vec()].concat());
    v.push_lines(40);
    v.settle();
    v.engine
        .scroll_view(tililix_engine::engine::ViewScroll::Top);
    v.capture();
    let line = v.line_id(0);
    let marks = vec![LineMarks {
        line,
        matches: vec![(0, 4)],
    }];
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let mut c = cache();
    let out = done(drive(&mut r, &mut v, &mut c));
    assert!(!out.matches.is_empty());
    assert_eq!(
        c.decodes(),
        0,
        "the resolver's cache decoded nothing for a line that cannot fit"
    );
}

#[test]
fn many_marks_past_the_frame_take_few_steps() {
    let mut v = ERig::numbered_lines(24, 80, 400);
    v.scroll_to_line(100);
    let past = v.line_id(300);
    let marks: Vec<LineMarks> = (0..10_000)
        .map(|_| LineMarks {
            line: past,
            matches: vec![(0, 4)],
        })
        .collect();
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let (steps, out) = drive(&mut r, &mut v, &mut cache());
    assert!(steps <= 4, "{steps} steps");
    assert!(done((steps, out)).matches.is_empty());
}

#[test]
fn a_corrupt_block_under_a_mark_is_skipped_not_fatal() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    v.scroll_to_line(4);
    let (ok_a, bad, ok_b) = (v.line_id(5), v.line_id(10), v.line_id(20));
    v.corrupt_block(1); // lines 8..16
    let marks = [ok_a, bad, ok_b]
        .iter()
        .map(|&line| LineMarks {
            line,
            matches: vec![(5, 8)],
        })
        .collect();
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    let rows: Vec<usize> = c.matches.iter().map(|m| m.row).collect();
    assert!(
        rows.contains(&(5 - 4)) && rows.contains(&(20 - 4)),
        "the good lines resolve: {rows:?}"
    );
    assert!(
        !rows.contains(&(10 - 4)),
        "the corrupt line gets no run, however it is read: {rows:?}"
    );
}

#[test]
fn a_new_width_with_no_counts_still_places_the_match_exactly() {
    // A wide cell on each line: lines with none are counted from their cells, with no scan to wait for.
    let mut v = ERig::numbered_lines_ending(24, 80, 3_000, " \u{4e2d}");
    v.scroll_to_line(1_000);
    let line = v.line_id(1_005);
    // A new width whose row counts the inline scan cannot reach: the answer is not ready.
    let mut fx =
        tililix_engine::effects::Effects::new(tililix_engine::effects::DrainBudget::DEFAULT);
    v.engine
        .resize(tililix_engine::storage::Size { rows: 24, cols: 5 }, &mut fx)
        .expect("resize");
    v.capture();
    let marks = vec![LineMarks {
        line,
        matches: vec![(5, 8)],
    }];
    let mut r = v.resolver(marks.clone(), None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert!(!c.matches.is_empty());
    // The match is placed from its line's own text: counts are not waited for.
    assert_eq!(c.matches.len(), 1, "{c:?}");
    assert_eq!(
        (c.matches[0].first, c.matches[0].last),
        (0, 2),
        "exact before the scan"
    );
    v.scan_widths_at(5);
    v.capture(); // the numbers are exact now
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let c = done(drive(&mut r, &mut v, &mut cache()));
    assert_eq!(c.matches.len(), 1);
    assert_eq!(
        (c.matches[0].first, c.matches[0].last),
        (0, 2),
        "the retry is exact"
    );
}

#[test]
fn the_scan_budget_is_per_step_not_per_line() {
    let mut v = ERig::repeated_lines(24, 20, 60, &"x".repeat(100));
    v.scroll_to_line(50); // five rows a line: row 50 starts line 10
    let lines = v.visible_lines();
    let marks: Vec<LineMarks> = lines
        .iter()
        .map(|&l| LineMarks {
            line: l,
            matches: vec![(0, 4)],
        })
        .collect();
    let n = marks.len();
    assert!(n >= 4, "several long lines are visible");
    // each line holds 100 cells; a 150-cell budget lets one line (the first always goes) and
    // not a second, whatever `step_lines` says
    let limits = ResolveLimits {
        step_scan_bytes: 150,
        ..ResolveLimits::DEFAULT
    };
    let mut r = v.resolver(marks, None, limits);
    let (steps, out) = drive(&mut r, &mut v, &mut cache());
    assert!(steps >= n - 1, "{steps} steps for {n} long lines");
    assert!(!done((steps, out)).matches.is_empty());
}

#[test]
fn an_unbroken_long_line_is_gated_before_its_rows_are_counted() {
    let mut v = ERig::new(24, 80);
    v.feed(&[b"x".repeat(200_000), b"\r\n".to_vec()].concat());
    v.push_lines(40);
    v.settle();
    v.engine
        .scroll_view(tililix_engine::engine::ViewScroll::Top);
    v.capture();
    let line = v.line_id(0);
    let marks = vec![LineMarks {
        line,
        matches: vec![(0, 4)],
    }];
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let mut c = cache();
    let out = done(drive(&mut r, &mut v, &mut c));
    assert_eq!(c.decodes(), 0, "its 2,500 rows were not counted");
    assert!(!out.matches.is_empty());
    assert!(out.matches.iter().all(|m| m.first == 0 && m.last == 79));
}
