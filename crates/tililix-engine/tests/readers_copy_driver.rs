mod copy_support;
mod selection_support;

use copy_support::*;
use selection_support::Pane;
use tililix_engine::readers::copy::{copy_with, CopyError, CopyLimits};
use tililix_engine::readers::selection::Selection;
use tililix_engine::storage::{HistoryBudget, ScreenKey, ScreenSet};

fn history() -> Pane {
    let mut p = Pane::new(5, 20).small_blocks();
    p.lines(80, "row ");
    p.settle();
    p
}

#[test]
fn copy_interrupted_by_ed3_delivers_nothing_erased() {
    let mut p = history();
    select(&mut p, (2, 0), (30, 3));
    let cut = take(&mut p, CopyLimits::default()).unwrap().unwrap();
    p.feed("\x1b[3J");
    let mut c = cache();
    assert_eq!(cut.finish(&mut c), Err(CopyError::Retry));
    // the driver: the selection died with the history, so nothing is copied
    assert_eq!(copy_text(&mut p).unwrap(), None);
}

#[test]
fn a_tail_only_copy_cut_before_ed3_is_not_delivered() {
    let mut p = Pane::new(5, 20);
    p.feed("alpha\r\nbeta\r\ngamma");
    select_live(&mut p, (0, 0), (2, 4));
    let cut = take(&mut p, CopyLimits::default()).unwrap().unwrap();
    p.feed("\x1b[3J");
    assert_eq!(cut.finish(&mut cache()), Err(CopyError::Retry));
    // retried through the driver the live rows are still there and are copied once
    assert_eq!(
        copy_text(&mut p).unwrap().as_deref(),
        Some("alpha\nbeta\ngamma")
    );
}

#[test]
fn ris_between_cut_and_finish_delivers_nothing() {
    let mut p = history();
    select(&mut p, (2, 0), (10, 3));
    let cut = take(&mut p, CopyLimits::default()).unwrap().unwrap();
    p.feed("\x1bc");
    assert_eq!(cut.finish(&mut cache()), Err(CopyError::Retry));
}

#[test]
fn copy_of_a_large_selection_under_a_flood() {
    let mut p = history();
    select(&mut p, (2, 0), (70, 3));
    p.rig
        .screens_mut()
        .get_mut(ScreenKey::Primary)
        .set_max_snapshot_held_bytes(1);
    let Pane { rig, sel, .. } = &mut p;
    let sel = sel.as_mut().unwrap();
    let mut floods = 0;
    let out = copy_with(
        CopyLimits::default(),
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            f(rig.screens_mut(), &mut *sel);
            floods += 1;
        },
        &mut cache(),
    );
    assert!(out.is_ok(), "{out:?}");
    assert!(floods >= 1);
}

#[test]
fn renewals_are_bounded() {
    let mut p = history();
    select(&mut p, (2, 0), (70, 3));
    let lim = CopyLimits {
        renew_max: 2,
        ..CopyLimits::default()
    };
    let Pane { rig, sel, .. } = &mut p;
    let sel = sel.as_mut().unwrap();
    let mut calls = 0;
    let out = copy_with(
        lim,
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            calls += 1;
            f(&mut *rig.screens_mut(), &mut *sel);
            // after every lock hold a prune pins the fresh snapshot's blocks and the cap revokes it
            let b = HistoryBudget::new(Some(70), 1 << 30, 1 << 20).unwrap();
            let s = rig.screens_mut().get_mut(ScreenKey::Primary);
            s.set_history_budget(b);
            s.set_max_snapshot_held_bytes(1);
            rig.feed("\r\nflood".repeat(12).as_bytes());
            rig.screens_mut()
                .get_mut(ScreenKey::Primary)
                .trim_snapshots();
        },
        &mut cache(),
    );
    assert_eq!(out, Err(CopyError::Retry));
    assert_eq!(calls, 3, "the take and the two renewals the cap allows");
}

#[test]
fn a_cleared_selection_copies_nothing_on_the_second_cut() {
    let mut p = history();
    select(&mut p, (2, 0), (10, 3));
    p.feed("\x1b[3J");
    assert_eq!(copy_text(&mut p).unwrap(), None);
}

#[test]
fn a_snapshot_revoked_by_the_cap_is_renewed_and_the_copy_goes_on() {
    let mut p = history();
    select(&mut p, (2, 0), (70, 3));
    let want = copy_text(&mut p).unwrap().unwrap();
    let Pane { rig, sel, .. } = &mut p;
    let sel = sel.as_mut().unwrap();
    let mut calls = 0;
    let out = copy_with(
        CopyLimits::default(),
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            calls += 1;
            f(rig.screens_mut(), &mut *sel);
            if calls == 1 {
                // the cut holds a snapshot; a prune pins its blocks and a one byte cap revokes it
                let b = HistoryBudget::new(Some(60), 1 << 30, 1 << 20).unwrap();
                let s = rig.screens_mut().get_mut(ScreenKey::Primary);
                s.set_history_budget(b);
                s.set_max_snapshot_held_bytes(1);
                rig.feed("\r\nflood".repeat(10).as_bytes());
                let s = rig.screens_mut().get_mut(ScreenKey::Primary);
                s.trim_snapshots();
            }
        },
        &mut cache(),
    );
    assert_eq!(calls, 2, "the take, then one renewal");
    let got = out.unwrap().expect("the lines that outlived the prune");
    assert!(got.len() < want.len() && want.ends_with(&got), "{got:?}");
    assert!(
        got.starts_with("row "),
        "the copy goes on at a line start: {got:?}"
    );
}

#[test]
fn lines_sealed_between_two_tail_cuts_are_read_from_a_new_snapshot() {
    let mut p = Pane::new(5, 20).small_blocks();
    p.lines(30, "row ");
    select(&mut p, (3, 0), (27, 3));
    let want = copy_text(&mut p).unwrap().unwrap();
    let lim = CopyLimits {
        tail_bytes: 100,
        ..CopyLimits::default()
    };
    let Pane { rig, sel, .. } = &mut p;
    let sel = sel.as_mut().unwrap();
    let mut calls = 0;
    let out = copy_with(
        lim,
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            calls += 1;
            if calls >= 2 {
                rig.screens_mut().settle();
            }
            f(&mut *rig.screens_mut(), &mut *sel);
        },
        &mut cache(),
    );
    assert!(calls >= 2, "the tail needed more than one cut: {calls}");
    assert_eq!(out.unwrap().as_deref(), Some(want.as_str()));
}

#[test]
fn a_clear_between_two_tail_cuts_never_delivers_the_erased_text() {
    let mut p = Pane::new(5, 20);
    p.lines(200, "row ");
    select(&mut p, (0, 0), (150, 5));
    let lim = CopyLimits {
        tail_bytes: 100,
        ..CopyLimits::default()
    };
    let Pane { rig, sel, .. } = &mut p;
    let sel = sel.as_mut().unwrap();
    let mut calls = 0;
    let out = copy_with(
        lim,
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            calls += 1;
            if calls == 2 {
                rig.feed(b"\x1b[3J");
            }
            f(&mut *rig.screens_mut(), &mut *sel);
        },
        &mut cache(),
    );
    assert!(
        calls >= 3,
        "the clear at the second hold restarts the copy: {calls}"
    );
    if let Ok(Some(t)) = out {
        // only what ED 3 left (the live rows) may come out
        for l in t.lines() {
            let n: u32 = l.trim_start_matches("row ").parse().unwrap_or(u32::MAX);
            assert!(n >= 195, "erased text delivered: {l:?}");
        }
    }
}

#[test]
fn a_retreat_between_two_tail_cuts_restarts_the_copy() {
    let mut p = Pane::new(5, 20);
    p.lines(200, "row ");
    select(&mut p, (0, 0), (150, 5));
    let lim = CopyLimits {
        tail_bytes: 100,
        ..CopyLimits::default()
    };
    let Pane { rig, sel, .. } = &mut p;
    let sel = sel.as_mut().unwrap();
    let mut calls = 0;
    let mut epochs = Vec::new();
    let out = copy_with(
        lim,
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            calls += 1;
            if calls == 2 {
                // a taller window pulls stored lines back into the grid: ids are about to be reused
                rig.resize(9, 20).unwrap();
            }
            epochs.push(
                rig.screens()
                    .get(ScreenKey::Primary)
                    .history_state()
                    .tail_epoch,
            );
            f(&mut *rig.screens_mut(), &mut *sel);
        },
        &mut cache(),
    );
    assert!(
        epochs.windows(2).any(|w| w[0] != w[1]),
        "the resize retreated the tail: {epochs:?}"
    );
    // a clean copy of the pane as the resize left it, and what it costs in lock holds
    let mut fresh = 0;
    let again = copy_with(
        lim,
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            fresh += 1;
            f(&mut *rig.screens_mut(), &mut *sel);
        },
        &mut cache(),
    );
    assert_eq!(calls, 2 + fresh, "the retreat discarded the first attempt");
    assert_eq!(again, out);
    let t = out.unwrap().unwrap();
    // every delivered line is one row of the pane, in order
    // the last line is cut by the end of the selection
    let mut nums: Vec<u32> = t
        .lines()
        .filter_map(|l| l.strip_prefix("row ").and_then(|n| n.parse().ok()))
        .collect();
    nums.pop();
    let bad = nums.windows(2).position(|w| w[0] + 1 != w[1]);
    assert!(
        bad.is_none(),
        "gap or repeat at {bad:?} of {}: {:?}",
        nums.len(),
        bad.map(|b| &nums[b.saturating_sub(2)..(b + 4).min(nums.len())])
    );
}
