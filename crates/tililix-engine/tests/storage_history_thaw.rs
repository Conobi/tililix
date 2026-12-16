//! Retreating the stored lines: reverse reading, the cut, and what a corrupt block does.

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::ReadError;

fn rig(n: usize) -> Rig {
    let mut rig = Rig::new(4, 20).small_blocks(4);
    rig.lines(n, "l");
    rig.s.settle(&rig.t);
    rig
}

#[test]
fn rev_lines_reads_newest_first_across_tail_and_blocks() {
    let rig = rig(60);
    let fwd = rig.frozen_lines();
    let rev: Vec<String> = rig
        .s
        .frozen()
        .rev_lines()
        .map(|l| l.expect("ok").text)
        .collect();
    assert_eq!(rev.len(), fwd.len());
    assert!(rev.iter().rev().eq(fwd.iter()));
    assert!(
        rig.s.frozen().blocks().count() > 5
            && rig.s.frozen().lines() > rig.s.frozen().blocks().count() as u64 * 4 - 1
    );
}

/// Catches: an off-by-one in the kept lines of the cut block (one line too many or too few).
#[test]
fn retreat_to_keeps_exactly_the_lines_below() {
    for cut in 0..=rig(60).s.frozen().lines() {
        let mut r = rig(60);
        let all = r.frozen_lines();
        let to = id_at(r.s.frozen().first_line().get() + cut);
        let out = r.s.frozen_mut().retreat_to(to, None);
        assert_eq!(out.to, to);
        assert_eq!(r.frozen_lines(), all[..cut as usize], "cut {cut}");
        assert_eq!(r.s.frozen().frozen_end(), to);
        r.s.frozen().check().expect("consistent store");
        // A line kept past the cut would come back as stored text when the next lines arrive.
        r.lines(30, "n");
        r.s.settle(&r.t);
        let now = r.frozen_lines();
        assert_eq!(now[..cut as usize], all[..cut as usize], "cut {cut}");
        let n0 = now.iter().position(|l| l == "n0").expect("n0 stored");
        assert_eq!(
            n0,
            cut as usize + 3,
            "cut {cut}: nothing between the cut and the new text"
        );
    }
}

#[test]
fn retreat_moves_tail_epoch_and_republishes_without_touching_old_snapshots() {
    let mut r = rig(60);
    let snap = r.s.history();
    let before: Vec<_> = (snap.first_line().get()..snap.sealed_end().get())
        .map(|raw| snap.line(id_at(raw)).unwrap().unwrap().text)
        .collect();
    let epoch = r.s.frozen().tail_epoch();
    let to = id_at(r.s.frozen().first_line().get() + 10);
    r.s.frozen_mut().retreat_to(to, None);
    assert_eq!(r.s.frozen().tail_epoch(), epoch + 1);
    let after: Vec<_> = (snap.first_line().get()..snap.sealed_end().get())
        .map(|raw| snap.line(id_at(raw)).unwrap().unwrap().text)
        .collect();
    assert_eq!(after, before, "a snapshot never sees the retreat");
    assert!(r.s.history().sealed_end().get() <= to.get());
}

/// Catches: a thaw of the open line bumping the epoch or losing a closed line.
#[test]
fn dropping_the_open_line_keeps_the_closed_lines_and_the_epoch() {
    let mut r = rig(40);
    let to = id_at(r.s.frozen().first_line().get() + 5);
    let mut prefix = r.s.frozen().line(to).unwrap().unwrap();
    prefix.text.truncate(1);
    prefix.cells = 1;
    r.s.frozen_mut().retreat_to(to, Some(&prefix));
    let (epoch, lines) = (r.s.frozen().tail_epoch(), r.frozen_lines());
    r.s.frozen_mut().drop_open_line();
    assert!(r.s.frozen().open_line().is_none());
    assert_eq!(
        (r.s.frozen().tail_epoch(), r.frozen_lines()),
        (epoch, lines)
    );
    assert_eq!(r.s.frozen().frozen_end(), to);
    r.s.frozen().check().expect("consistent store");
}

/// Catches: appending after a retreat reusing a block-local palette entry of a dropped line.
#[test]
fn appending_after_a_retreat_numbers_lines_from_the_cut() {
    let mut r = rig(40);
    let to = id_at(r.s.frozen().first_line().get() + 7);
    r.s.frozen_mut().retreat_to(to, None);
    r.lines(30, "n");
    r.s.settle(&r.t);
    let f = r.frozen_lines();
    // The three written live rows (still in the grid, as no caller thawed them) scroll out first; the
    // new text then follows them, so the numbering after the cut is dense.
    let n0 = f.iter().position(|l| l == "n0").expect("n0 stored");
    assert_eq!(n0, 7 + 3, "new text follows the cut");
    assert_eq!(f[n0 + 1], "n1");
    r.s.frozen().check().expect("consistent store");
}

#[test]
fn a_prefix_becomes_the_open_line_with_the_cut_id() {
    let mut r = rig(40);
    let to = id_at(r.s.frozen().first_line().get() + 5);
    let mut prefix = r.s.frozen().line(to).unwrap().unwrap();
    prefix.text.truncate(1);
    prefix.cells = 1;
    r.s.frozen_mut().retreat_to(to, Some(&prefix));
    let open = r.s.frozen().open_line().expect("reopened");
    assert_eq!((open.id, open.text.as_str(), open.cells), (to, "l", 1));
    assert_eq!(r.s.frozen().frozen_end(), to);
}

#[test]
fn a_corrupt_cut_block_is_dropped_and_the_cut_moves_to_its_start() {
    let mut r = rig(40);
    let f = r.s.frozen_mut();
    let first = f.first_line().get();
    f.debug_corrupt_block(2);
    let mid = id_at(first + 4 * 2 + 1);
    let out = f.retreat_to(mid, None);
    assert!(out.clamped);
    assert_eq!(out.to, id_at(first + 4 * 2));
    assert!(f.check().is_ok());
}

#[test]
fn rev_lines_reports_a_corrupt_block_once_and_goes_on_below_it() {
    let mut r = rig(40);
    r.s.frozen_mut().debug_corrupt_block(3);
    let items: Vec<_> = r.s.frozen().rev_lines().collect();
    let errs: Vec<_> = items.iter().filter(|i| i.is_err()).collect();
    assert_eq!(errs.len(), 1);
    assert!(matches!(errs[0], Err(ReadError::Corrupt { .. })));
    assert!(items.iter().filter(|i| i.is_ok()).count() as u64 >= r.s.frozen().lines() - 4 - 4);
}
