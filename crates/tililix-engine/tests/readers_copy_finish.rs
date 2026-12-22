//! `finish_with` runs a cut taken under the lock to its end on another thread.

mod copy_support;
mod selection_support;

use copy_support::{cache, copy_text, select, take};
use selection_support::Pane;
use tililix_engine::readers::copy::{copy_with, finish_with, CopyError, CopyLimits};
use tililix_engine::readers::selection::Selection;
use tililix_engine::storage::ScreenSet;

/// 40,000 history lines in small blocks, all selected; the expected text from the shipped driver.
fn selected_history() -> (Pane, String) {
    let mut p = Pane::new(24, 80).small_blocks();
    p.lines(40_000, "row ");
    p.settle();
    select(&mut p, (0, 0), (39_990, 3));
    let expected = copy_text(&mut p).expect("copy").expect("text");
    (p, expected)
}

#[test]
fn a_cut_taken_on_one_thread_finishes_on_another() {
    let (mut p, expected) = selected_history();
    let cut = take(&mut p, CopyLimits::default())
        .expect("cut")
        .expect("a selection");
    let Pane { rig, .. } = &mut p;
    let text = std::thread::scope(|s| {
        s.spawn(|| {
            finish_with(
                CopyLimits::default(),
                cut,
                |f: &mut dyn FnMut(&mut ScreenSet)| f(rig.screens_mut()),
                &mut cache(),
            )
        })
        .join()
        .expect("worker")
    });
    assert_eq!(text.expect("copied").expect("text"), expected);
}

#[test]
fn a_clear_during_the_finish_is_a_retry_not_a_stale_copy() {
    let (mut p, _) = selected_history();
    let cut = take(&mut p, CopyLimits::default())
        .expect("cut")
        .expect("a selection");
    p.feed("\x1b[3J");
    let Pane { rig, .. } = &mut p;
    let got = finish_with(
        CopyLimits::default(),
        cut,
        |f: &mut dyn FnMut(&mut ScreenSet)| f(rig.screens_mut()),
        &mut cache(),
    );
    assert_eq!(got, Err(CopyError::Retry), "erased history is never copied");
}

#[test]
fn copy_with_still_retakes_once_after_a_clear_and_never_a_third_time() {
    let (mut p, _) = selected_history();
    let Pane { rig, sel, .. } = &mut p;
    let sel = sel.as_mut().expect("a selection");
    let mut locks = 0;
    let got = copy_with(
        CopyLimits::default(),
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| {
            locks += 1;
            f(rig.screens_mut(), &mut *sel);
            rig.feed(b"\x1b[3J");
        },
        &mut cache(),
    );
    assert_eq!(got, Err(CopyError::Retry));
    assert_eq!(locks, 2, "one take, one retake, never a third");
}
