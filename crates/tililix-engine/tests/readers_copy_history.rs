mod copy_support;
mod selection_support;

use copy_support::*;
use selection_support::Pane;
use tililix_engine::readers::copy::CopyError;
use tililix_engine::storage::ScreenKey;

fn history() -> Pane {
    let mut p = Pane::new(5, 20).small_blocks();
    p.lines(60, "row ");
    p.settle();
    p
}

#[test]
fn a_range_wholly_in_sealed_history_matches_the_lines() {
    let mut p = history();
    assert!(p.screen().history_state().sealed_end > p.first_line().saturating_add(10));
    select(&mut p, (3, 0), (12, 7));
    let text = copy_text(&mut p).unwrap().unwrap();
    assert_eq!(text.lines().count(), 10);
    // line 0 is the empty first line; line k holds "row {k-1}"; the end cuts "row 11" at offset 7
    assert!(
        text.starts_with("row 2\n") && text.ends_with("row 11"),
        "{text:?}"
    );
}

#[test]
fn a_range_crossing_sealed_end_joins_at_a_line_boundary() {
    let mut p = history();
    let sealed = p.screen().history_state().sealed_end;
    let k = sealed.get() - p.first_line().get();
    select(&mut p, (k - 3, 0), (k + 3, 99));
    let text = copy_text(&mut p).unwrap().unwrap();
    assert_eq!(text.lines().count(), 7, "{text:?}");
    assert!(!text.contains("\n\n"));
}

#[test]
fn the_first_slice_start_and_the_last_end_cut_inside_their_lines() {
    let mut p = history();
    select(&mut p, (5, 2), (6, 4));
    assert_eq!(copy_text(&mut p).unwrap().as_deref(), Some("w 4\nrow 5"));
}

#[test]
fn a_1_mib_seam_joins_without_a_newline() {
    let mut p = Pane::new(5, 200);
    let long = "x".repeat(1_700_000);
    p.feed(&format!("start\r\n{long}\r\nafter"));
    p.settle();
    select(&mut p, (0, 0), (3, 20));
    let text = copy_text(&mut p).unwrap().unwrap();
    assert_eq!(text, format!("start\n{long}\nafter"));
}

#[test]
fn interior_spaces_at_a_1_mib_cut_survive() {
    let mut p = Pane::new(5, 200);
    let line = format!("{}{}z", "x".repeat(1_048_000), " ".repeat(5000));
    p.feed(&format!("{line}\r\nend"));
    p.settle();
    select(&mut p, (0, 0), (2, 3));
    let text = copy_text(&mut p).unwrap().unwrap();
    assert_eq!(text, format!("{line}\nend"));
}

#[test]
fn slices_of_three_bytes_give_the_same_text() {
    let mut p = history();
    select(&mut p, (2, 1), (40, 3));
    let whole = copy_text(&mut p).unwrap();
    let lim = tililix_engine::readers::copy::CopyLimits {
        slice_bytes: 3,
        ..Default::default()
    };
    assert_eq!(copy_limited(&mut p, lim).unwrap(), whole);
}

#[test]
fn a_selection_wholly_pruned_before_the_cut_is_none() {
    let mut p = history();
    select(&mut p, (0, 0), (3, 0));
    p.budget_lines(5);
    p.lines(30, "more ");
    assert_eq!(copy_text(&mut p).unwrap(), None);
}

#[test]
fn a_corrupt_block_is_an_error_not_empty_text() {
    let mut p = history();
    p.rig
        .screens_mut()
        .get_mut(ScreenKey::Primary)
        .frozen_mut()
        .debug_corrupt_block(1);
    p.lines(16, "z");
    p.settle();
    select(&mut p, (0, 0), (50, 3));
    match copy_text(&mut p) {
        Err(CopyError::Corrupt {
            first_line,
            end_line,
        }) => {
            assert!(first_line < end_line);
            assert!(
                first_line >= p.first_line() && end_line <= p.screen().history_state().sealed_end
            );
        }
        other => panic!("expected Corrupt, got {other:?}"),
    }
}
