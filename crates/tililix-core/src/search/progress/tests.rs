use super::*;

#[test]
fn progress_three_states() {
    let mut t = Tracker::default();
    assert_eq!(t.state(), Progress::Complete, "nothing to do is complete");
    t.new_epoch(100);
    assert_eq!(
        t.state(),
        Progress::Building {
            scanned: 0,
            backlog: 100
        }
    );
    t.scanned(40);
    assert_eq!(
        t.state(),
        Progress::Building {
            scanned: 40,
            backlog: 100
        }
    );
    t.scanned(60);
    assert_eq!(t.state(), Progress::Complete);
    t.disable();
    assert_eq!(t.state(), Progress::CannotComplete(Why::MaintainerDisabled));
}

#[test]
fn progress_never_complete_before_backlog_scanned_and_gap_closed() {
    let mut t = Tracker::default();
    t.new_epoch(100);
    t.scanned(99);
    assert!(matches!(t.state(), Progress::Building { .. }));
    t.scanned(1);
    assert_eq!(t.state(), Progress::Complete);

    t.new_epoch(100);
    t.gap_open(0, 50);
    t.scanned(150);
    assert!(
        matches!(t.state(), Progress::Building { .. }),
        "the gap is still open"
    );
    t.gap_closed();
    assert_eq!(t.state(), Progress::Complete);

    t.new_epoch(10);
    t.scanned(5_000);
    assert_eq!(t.state(), Progress::Complete, "over-reporting is clamped");
    assert_eq!(t.remaining(), 0);
}

#[test]
fn progress_given_up_lines_leave_the_denominator() {
    let mut t = Tracker::default();
    t.new_epoch(100);
    t.scanned(60);
    t.given_up(40);
    assert_eq!(
        t.remaining(),
        0,
        "the count cannot stall on lines nobody reads"
    );
    assert_eq!(t.state(), Progress::CannotComplete(Why::ChunkGivenUp));
}

#[test]
fn progress_below_floor_lines_leave_the_denominator() {
    let mut t = Tracker::default();
    t.new_epoch(100);
    t.scanned(30);
    t.below_floor(70);
    assert_eq!(t.remaining(), 0);
    assert_eq!(t.state(), Progress::CannotComplete(Why::CeilingStopped));
}

#[test]
fn progress_a_cut_line_cannot_complete_and_ranks_between_given_up_and_ceiling() {
    let mut t = Tracker::default();
    t.new_epoch(10);
    t.scanned(10);
    t.line_cut();
    assert_eq!(t.state(), Progress::CannotComplete(Why::LineCut));
    t.below_floor(1);
    assert_eq!(t.state(), Progress::CannotComplete(Why::LineCut));
    t.given_up(1);
    assert_eq!(t.state(), Progress::CannotComplete(Why::ChunkGivenUp));
    t.new_epoch(10);
    t.scanned(10);
    assert_eq!(t.state(), Progress::Complete, "an epoch starts clean");
}

#[test]
fn progress_cannot_complete_on_ceiling_double_failure_or_disabled() {
    let mut t = Tracker::default();
    t.new_epoch(100);
    t.below_floor(1);
    assert_eq!(t.state(), Progress::CannotComplete(Why::CeilingStopped));
    t.given_up(1);
    assert_eq!(
        t.state(),
        Progress::CannotComplete(Why::ChunkGivenUp),
        "a failed chunk outranks the ceiling"
    );
    t.disable();
    assert_eq!(t.state(), Progress::CannotComplete(Why::MaintainerDisabled));
    t.new_epoch(5);
    assert_eq!(
        t.state(),
        Progress::CannotComplete(Why::MaintainerDisabled),
        "a disabled maintainer stays disabled"
    );
}

#[test]
fn progress_resets_on_new_epoch() {
    let mut t = Tracker::default();
    t.new_epoch(100);
    let first = t.epoch();
    t.scanned(70);
    t.given_up(5);
    t.gap_open(0, 10);
    t.new_epoch(50);
    assert_ne!(t.epoch(), first);
    assert_eq!(
        t.state(),
        Progress::Building {
            scanned: 0,
            backlog: 50
        }
    );
}

#[test]
fn percent_rounds_down_and_is_absent_without_a_share() {
    let building = |scanned, backlog| Progress::Building { scanned, backlog };
    assert_eq!(building(0, 100).percent(), Some(0));
    assert_eq!(building(404, 1000).percent(), Some(40));
    assert_eq!(building(999, 1000).percent(), Some(99), "100 means done");
    assert_eq!(building(0, 0).percent(), None, "nothing counted yet");
    assert_eq!(building(50, 50).percent(), None, "only a gap is left");
    assert_eq!(Progress::Complete.percent(), None);
    assert_eq!(Progress::CannotComplete(Why::LineCut).percent(), None);
}

#[test]
fn a_gap_that_grows_counts_its_old_lines_once() {
    let mut t = Tracker::default();
    t.new_epoch(100);
    t.gap_open(100, 200); // 100 lines missing
    t.gap_open(100, 300); // the same gap, 100 lines longer
    t.gap_open(100, 300); // told again, nothing new
    assert_eq!(t.remaining(), 300, "100 + 200 gap lines, counted once");
    t.scanned(300);
    t.gap_closed();
    assert_eq!(t.state(), Progress::Complete);
}

mod properties {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Op {
        Scan(u64),
        Grow(u64),
        Close,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0..5_000u64).prop_map(Op::Scan),
            (1..5_000u64).prop_map(Op::Grow),
            Just(Op::Close),
        ]
    }

    proptest! {
        /// Whatever a flood does (gaps opening, growing, closing, scans
        /// between), once everything is scanned and no gap is open the state
        /// is Complete.
        #[test]
        fn everything_scanned_and_no_gap_is_complete(
            backlog in 0..100_000u64,
            ops in proptest::collection::vec(op(), 0..60),
        ) {
            let mut t = Tracker::default();
            t.new_epoch(backlog);
            let (mut start, mut end, mut open) = (backlog, backlog, false);
            for op in ops {
                match op {
                    Op::Scan(n) => t.scanned(n.min(t.remaining())),
                    Op::Grow(n) => {
                        if !open {
                            start = end;
                        }
                        end += n;
                        open = true;
                        t.gap_open(start, end);
                    }
                    Op::Close => {
                        open = false;
                        t.gap_closed();
                    }
                }
            }
            t.gap_closed();
            t.scanned(t.remaining());
            prop_assert_eq!(t.state(), Progress::Complete);
        }
    }
}
