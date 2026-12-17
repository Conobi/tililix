//! Plain rows wait in the stage; history reads and shapes do not change.

mod batch_support;
use batch_support::*;
use tililix_engine::storage::{
    Color, Fill, FreezeLimits, LineId, Region, RowFlags, Style, StyleId, Tables,
};

fn limits(staged: usize, batch: usize, seal_lines: usize) -> FreezeLimits {
    FreezeLimits {
        max_staged_bytes: staged,
        batch_rows: batch,
        seal_lines,
        ..FreezeLimits::default()
    }
}

#[test]
fn plain_rows_stay_staged_and_read_back() {
    let (mut s, t) = world(4, 10);
    s.frozen_mut().set_limits(limits(1 << 20, 2, 4096));
    for (i, w) in ["alpha", "beta", "gamma"].iter().enumerate() {
        put(&mut s, i as u16, w);
    }
    scroll(&mut s, &t, 3);
    // Two rows froze inline (a batch of 2), one is still pending.
    assert_eq!(s.frozen().staged_lines(), 2);
    assert_eq!(s.frozen().blocks().count(), 0);
    let l = lines(&s);
    assert_eq!(
        l.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(),
        ["alpha", "beta"]
    );
    assert_eq!(l[0].cells, 5);
}

#[test]
fn settle_encodes_the_stage_and_keeps_the_text() {
    let (mut s, t) = world(4, 10);
    s.frozen_mut().set_limits(limits(1 << 20, 2, 2));
    for i in 0..4 {
        put(&mut s, i, &format!("row{i}"));
    }
    scroll(&mut s, &t, 4);
    s.settle(&t);
    assert_eq!(s.frozen().staged_lines(), 0);
    assert_eq!(
        s.frozen().blocks().count(),
        2,
        "seal_lines 2 cuts two blocks after the flush"
    );
    assert_eq!(lines(&s).len(), 4);
}

#[test]
fn a_styled_row_after_plain_rows_flushes_them_in_order() {
    let (mut s, mut t) = world(4, 10);
    s.frozen_mut().set_limits(limits(1 << 20, 1, 4096));
    let red = t.intern_style(Style {
        fg: Color::Palette(1),
        ..Style::default()
    });
    put(&mut s, 0, "a");
    put(&mut s, 1, "b");
    s.grid_mut().put_ascii(2, 0, b"red", red, NONE);
    scroll(&mut s, &t, 3);
    s.settle(&t);
    let l = lines(&s);
    assert_eq!(
        l.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(),
        ["a", "b", "red"]
    );
    assert_eq!(l[2].runs.len(), 1);
    assert_eq!(s.frozen().staged_lines(), 0);
}

/// Axes varied: every sequence of up to 5 row kinds (plain, blank, styled, wrapped, wide, prompt-marked, continuation)
/// at two batch sizes. Axes fixed: 6x8 grid, seal every 2 lines. Catches: a stage that reorders, drops or
/// re-trims a line, a flush missing before a non-plain row, a flag lost on the way through the stage.
#[test]
fn staging_is_invisible_for_every_short_sequence() {
    const KINDS: usize = 7;
    let mut cases = 0;
    for len in 0..=5_usize {
        let total = KINDS.pow(u32::try_from(len).unwrap());
        for code in 0..total {
            for batch in [1_usize, 3] {
                let run = |staged: usize| {
                    let (mut s, mut t) = world(6, 8);
                    s.frozen_mut().set_limits(limits(staged, batch, 2));
                    let st = t.intern_style(Style {
                        bg: Color::Palette(2),
                        ..Style::default()
                    });
                    let mut c = code;
                    for row in 0..len as u16 {
                        match c % KINDS {
                            0 => put(&mut s, row, "plain"),
                            1 => {}
                            2 => {
                                s.grid_mut().put_ascii(row, 0, b"sty", st, NONE);
                            }
                            3 => {
                                put(&mut s, row, "wrap");
                                s.grid_mut()
                                    .set_row_flags(row, RowFlags::EMPTY.with_wrap(true));
                            }
                            4 => {
                                let _ = s.grid_mut().put(row, 0, '世', 2, D, NONE);
                            }
                            6 => {
                                put(&mut s, row, "cont");
                                s.grid_mut().set_row_flags(
                                    row,
                                    RowFlags::EMPTY.with_wrap_continuation(true),
                                );
                            }
                            _ => {
                                put(&mut s, row, "prompt");
                                s.grid_mut().set_row_flags(
                                    row,
                                    RowFlags::EMPTY.with_semantic_prompt(
                                        tililix_engine::storage::RowPrompt::Prompt,
                                    ),
                                );
                            }
                        }
                        c /= KINDS;
                    }
                    scroll(&mut s, &t, len.max(1) as u16);
                    s.settle(&t);
                    let sizes: Vec<usize> = s.frozen().blocks().map(|b| b.line_count()).collect();
                    (lines(&s), sizes)
                };
                assert_eq!(run(1 << 20), run(0), "code {code} len {len} batch {batch}");
                cases += 1;
            }
        }
    }
    assert!(cases > 10_000, "the sequences ran ({cases})");
}

#[test]
fn the_budget_encodes_the_oldest_lines_first() {
    let (mut s, t) = world(3, 8);
    s.frozen_mut().set_limits(limits(256, 4, 4096));
    for i in 0..200 {
        put(&mut s, 0, &format!("l{i:05}"));
        scroll(&mut s, &t, 1);
    }
    assert!(
        s.frozen().staged_bytes() <= 256,
        "{}",
        s.frozen().staged_bytes()
    );
    let l = lines(&s);
    assert_eq!(l.len(), 200);
    assert_eq!(l.first().map(|x| x.text.as_str()), Some("l00000"));
    assert_eq!(l.last().map(|x| x.text.as_str()), Some("l00199"));
    assert!(
        s.frozen().tail_text_bytes() > 0,
        "encoded lines reached the writer"
    );
}

#[test]
fn erase_scrollback_drops_the_stage() {
    let (mut s, t) = world(3, 8);
    s.frozen_mut().set_limits(limits(1 << 20, 1, 4096));
    put(&mut s, 0, "x");
    scroll(&mut s, &t, 3);
    assert!(s.frozen().staged_lines() > 0);
    s.erase_scrollback();
    assert_eq!(s.frozen().staged_lines(), 0);
    assert!(lines(&s).is_empty());
    assert!(s.check_history().is_ok());
}

#[test]
fn truncate_reads_staged_lines() {
    let (mut s, t) = world(3, 8);
    s.frozen_mut().set_limits(limits(1 << 20, 1, 4096));
    for w in ["a", "b", "c"] {
        put(&mut s, 0, w);
        scroll(&mut s, &t, 1);
    }
    let keep = s.frozen().first_line().saturating_add(1);
    let _ = s.truncate_tail(keep, false);
    assert_eq!(
        lines(&s).first().map(|x| x.text.as_str()),
        Some("a"),
        "line 0 is the first scrolled row"
    );
    assert_eq!(lines(&s).len(), 1);
    assert!(s.check_history().is_ok());
}

#[test]
fn flushing_is_bounded_per_call() {
    let (mut s, t) = world(3, 8);
    s.frozen_mut().set_limits(limits(1 << 20, 1, 4096));
    for _ in 0..50 {
        put(&mut s, 0, "q");
        scroll(&mut s, &t, 1);
    }
    let before = s.frozen().staged_lines();
    let r = s.frozen_mut().flush_stage(10);
    assert_eq!(r.lines_encoded, 10);
    assert_eq!(s.frozen().staged_lines(), before - 10);
}

#[test]
fn a_row_wider_than_the_line_cap_is_not_staged() {
    let (mut s, t) = world(2, 700);
    s.frozen_mut()
        .set_limits(limits(1 << 20, 1, 4096).with_max_line_bytes(520));
    s.grid_mut().put_ascii(0, 0, &[b'z'; 700], D, NONE);
    scroll(&mut s, &t, 2);
    assert_eq!(
        s.frozen().staged_lines(),
        1,
        "only the blank second row is staged"
    );
    s.settle(&t);
    assert!(lines(&s).iter().all(|l| l.text.len() <= 520));
    let _ = (
        Tables::new(Default::default(), 1),
        Fill::BLANK,
        Region::full(s.size()),
        LineId::ORIGIN,
        StyleId::DEFAULT,
    );
}

/// Catches: compacting the encoded prefix of the stage shifting a line end, so a staged line reads
/// back with another line's text. A 400-byte budget compacts every few rows.
#[test]
fn lines_read_back_whole_across_many_compactions() {
    let (mut s, t) = world(4, 16);
    s.frozen_mut().set_limits(limits(400, 1, 1 << 20));
    let want: Vec<String> = (0..600).map(|i| format!("line {i}")).collect();
    for w in &want {
        put(&mut s, 0, w);
        scroll(&mut s, &t, 1);
    }
    let staged = s.frozen().staged_lines();
    assert!(staged > 0 && staged < 100, "{staged} lines staged");
    let read = |s: &tililix_engine::storage::Screen| -> Vec<String> {
        lines(s).into_iter().map(|l| l.text).collect()
    };
    let before = read(&s);
    assert_eq!(
        before,
        want[..before.len()],
        "staged and encoded lines alike"
    );
    s.settle(&t);
    assert_eq!(read(&s), want);
}

/// Catches: line-end offsets are `u32` and absolute, so after about 4 GiB of staging `stage_row`
/// refuses; the refused rows must still freeze, in order, and the stage must start over.
#[test]
fn a_stage_whose_offsets_pass_u32_falls_back_and_keeps_every_line_in_order() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(limits(1 << 20, 1, 4096));
    s.frozen_mut().debug_age_stage(u32::MAX - 100);
    for i in 0..40 {
        put(&mut s, 0, &format!("line {i:03} {}", "y".repeat(30)));
        scroll(&mut s, &t, 1);
    }
    s.settle(&t);
    let got = lines(&s);
    assert_eq!(got.len(), 40);
    for (i, l) in got.iter().enumerate() {
        assert!(
            l.text.starts_with(&format!("line {i:03} ")),
            "line {i}: {}",
            l.text
        );
    }
    assert!(s.frozen().check().is_ok());
    assert!(
        s.frozen().staged_lines() == 0,
        "the settled stage starts over"
    );
}
