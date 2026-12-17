//! Hostile output against scrolled views, links and highlights: every outcome is exact.

mod view_support;
use tililix_engine::readers::frame::RowKind;
use tililix_engine::readers::links::uri_flags;
use tililix_engine::readers::view::{Place, TailCount, TAIL_STEP_LINES};
use tililix_engine::storage::{Color, Pos, Style};
use view_support::*;

fn scrolled(rows: u16, cols: u16, lines: usize) -> VRig {
    let mut v = VRig::new(rows, cols);
    v.lines(lines, "row ");
    v.settle();
    v
}

/// Catches: a style flood costing text; the overflow must degrade styles and nothing else.
#[test]
fn a_style_flood_in_history_degrades_styles_and_never_text() {
    let mut v = VRig::new(4, 40);
    for i in 0..300_u16 {
        let style = Style {
            fg: Color::Rgb(
                u8::try_from(i >> 8).unwrap(),
                u8::try_from(i & 0xff).unwrap(),
                7,
            ),
            ..Style::default()
        };
        let id = v.h.t.intern_style(style);
        v.styled_line(&format!("flood {i}"), id);
    }
    v.settle();
    v.frame.debug_local_style_cap(64);
    let a = v.anchor_on_line(0);
    let report = v.capture_at(a, 256);
    assert_eq!(report.frozen_styles_degraded, 256 - 64);
    for i in 0..256_usize {
        assert_eq!(v.text(i), format!("flood {i}"), "text is intact");
    }
}

/// Catches: a capture that decodes more blocks than its window covers.
#[test]
fn a_big_history_costs_bounded_work_per_capture() {
    let mut v = scrolled(4, 20, 20_000);
    let total = v.h.s.history_state().lines;
    let window = 24_u16;
    let mut last = v.frame.cache_decodes();
    for k in 0..40_u64 {
        let a = v.anchor_on_line(k * 487 % (total - 30));
        v.capture_at(a, window);
        let now = v.frame.cache_decodes();
        assert!(
            now - last <= u64::from(window).div_ceil(8) + 1,
            "capture {k} decoded {} blocks",
            now - last
        );
        last = now;
        v.h.s.untrack(a);
    }
    let mut t = TailCount::default();
    let step = t.advance(v.h.s.frozen(), 20, TAIL_STEP_LINES);
    assert!(step.lines_counted <= TAIL_STEP_LINES);
}

/// Catches: `rows_above_live` (O(line)) asked on every capture of a view inside a huge line.
#[test]
fn an_enormous_wrapped_line_is_asked_once_and_never_stalls() {
    let mut v = VRig::new(4, 100);
    v.h.line(&"w".repeat(400_000));
    v.lines(10, "tail ");
    v.settle();
    let line = v.h.s.frozen().first_line();
    let a =
        v.h.s
            .track_host(
                Pos { line, off: 250_000 },
                tililix_engine::storage::AnchorPolicy::DropOnChange,
            )
            .expect("track");
    v.capture_at(a, 6);
    let builds = v.h.s.above_builds();
    for _ in 0..20 {
        v.capture_at(a, 6);
    }
    assert_eq!(
        v.h.s.above_builds(),
        builds,
        "no rebuild while nothing moved"
    );
    assert!(
        v.frame.viewport().total > 4_000,
        "the line's rows are counted: {:?}",
        v.frame.viewport()
    );
}

#[test]
fn osc8_link_spoofing_is_data_only() {
    let hostile = [
        "https://a.test/\u{1b}[31m",
        "https://a.test/\u{202e}fdp.exe",
        "https://\u{430}pple.test/",
        "https://a.test/\u{85}",
    ];
    for (i, uri) in hostile.iter().enumerate() {
        let mut v = VRig::new(3, 40);
        linked(&mut v, "click me", uri, Some(&format!("id{i}")));
        v.capture();
        let got = v.frame.link_at(0, 2).expect("stored as given");
        assert_eq!(got.uri, *uri, "never normalised or truncated");
        assert_eq!(got.id, Some(format!("id{i}").as_str()));
        let flags = uri_flags(got.uri);
        assert!(
            flags.control || flags.bidi || flags.non_ascii_host,
            "{uri:?} is flagged"
        );
    }
    // Past the 2,083-byte limit storage refuses the link: the text is plain.
    let mut v = VRig::new(3, 40);
    assert!(v
        .h
        .t
        .intern_link(None, &format!("https://a.test/{}", "x".repeat(8_000)))
        .is_none());
    v.line("not a link");
    v.capture();
    assert!(v.frame.link_at(0, 2).is_none());
}

#[test]
fn a_link_cannot_span_unrelated_text() {
    let mut v = VRig::new(3, 30);
    let s = v.link_style(Some("k"), "https://a.test/", false);
    v.line_with(&[("AAAA", s), (" plain ", D), ("AAAA", s)]);
    v.capture();
    assert_eq!(
        v.frame.link_span_at(0, 1).map(|s| (s.first, s.last)),
        Some(((0, 0), (0, 3)))
    );
    assert_eq!(
        v.frame.link_span_at(0, 12).map(|s| (s.first, s.last)),
        Some(((0, 11), (0, 14)))
    );
    assert!(v.frame.link_span_at(0, 6).is_none());
}

#[test]
fn a_corrupt_block_is_a_marker_in_the_frame_and_a_gap_in_hit_tests() {
    let mut v = scrolled(4, 20, 80);
    v.h.s.frozen_mut().debug_corrupt_block(1);
    v.h.lines(16, "z");
    v.settle();
    let a = v.anchor_on_line(0);
    v.capture_at(a, 24);
    let bad = (0..24)
        .find(|&r| v.frame.row(r).kind() == RowKind::Corrupt)
        .expect("a marker row");
    assert_eq!(v.frame.row(bad).cells()[0].scalar(), Some('\u{FFFD}'));
    assert_eq!(v.frame.pos_at(bad, 0), None);
    let before = v.frame.pos_at(bad - 1, 0).expect("text before the block");
    let mid = Pos {
        line: before.line.saturating_add(1),
        off: 0,
    };
    assert_eq!(v.frame.cell_at(mid), Place::Gap);
}

/// Catches: the planned rows changing under a prune that happens between `begin` and `complete`.
#[test]
fn a_prune_between_begin_and_complete_leaves_the_planned_rows() {
    let mut v = scrolled(4, 20, 200);
    let a = v.anchor_on_line(150);
    let mut frame = std::mem::take(&mut v.frame);
    let pending = frame
        .begin(
            v.inputs(),
            tililix_engine::readers::frame::ViewRequest::at(a, 6),
        )
        .expect("begin");
    v.h.s.set_history_budget(history_budget_lines(100));
    let report = pending.complete();
    v.frame = frame;
    assert!(!report.needs_retry, "a prune does not revoke the snapshot");
    assert_eq!(v.text(0), "row 150");
    let after = v.capture_at(a, 6);
    assert!(
        after.frozen_rows_filled > 0,
        "the first line moved: refilled"
    );
    assert_eq!(v.text(0), "row 150");
}

#[test]
fn a_resize_to_one_column_and_wide_keeps_every_api_total() {
    for cols in [1_u16, 500] {
        let mut v = scrolled(4, 20, 60);
        let a = v.anchor_on_line(10);
        resize(&mut v, 4, cols);
        v.capture_at(a, 6);
        let (rows, width) = v.frame.size();
        for r in 0..=rows {
            for c in 0..=width {
                let _ = v.frame.pos_at(r, c);
                let _ = v.frame.link_at(r, c);
                let _ = v.frame.link_span_at(r, c);
            }
        }
        let _ = v.frame.cell_at(Pos {
            line: v.first_line(),
            off: u32::MAX,
        });
        assert!(v
            .frame
            .visible_search(v.frame.generation(), &[], None)
            .is_some());
        assert_eq!(v.frame.viewport().width, cols);
    }
}

#[test]
fn a_released_frame_answers_nothing_and_the_next_capture_is_full() {
    let mut v = scrolled(4, 20, 80);
    let a = v.anchor_on_line(10);
    v.capture_at(a, 6);
    v.frame.release();
    assert_eq!(v.frame.pos_at(0, 0), None);
    assert_eq!(v.frame.view_lines(), None);
    assert_eq!(
        v.frame.cell_at(Pos {
            line: v.first_line(),
            off: 0
        }),
        Place::Above
    );
    assert!(v.frame.link_at(0, 0).is_none());
    assert!(v.capture_at(a, 6).full);
}
