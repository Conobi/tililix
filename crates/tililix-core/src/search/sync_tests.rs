use super::*;

fn cov(older: Range<u64>, newest: Range<u64>) -> Coverage {
    Coverage { older, newest }
}

fn limits() -> Limits {
    Limits {
        gap_lines: 1000,
        recent: 100,
    }
}

fn edit(first_line: u64, lines: u64) -> LineEdit {
    LineEdit {
        seq: 0,
        first_line,
        lines,
    }
}

fn run(c: &Coverage, first: u64, end: u64, edit: Option<LineEdit>) -> Vec<Step> {
    plan(c, first, end, edit, &limits())
}

#[test]
fn plan_nothing_to_do_plans_nothing() {
    let c = cov(0..0, 0..1000);
    assert_eq!(run(&c, 0, 1000, None), vec![]);
}

#[test]
fn plan_height_grow_cuts_the_end_and_height_shrink_appends() {
    let c = cov(0..0, 0..1000);
    assert_eq!(run(&c, 0, 990, None), vec![Step::CutEnd(990)]);
    assert_eq!(run(&c, 0, 1012, None), vec![Step::Append(1000..1012)]);
}

#[test]
fn plan_prune_drops_old() {
    let c = cov(100..100, 100..1000);
    assert_eq!(run(&c, 300, 1000, None), vec![Step::DropOld(300)]);
    assert_eq!(run(&c, 100, 1000, None), vec![]);
}

#[test]
fn plan_an_edit_is_applied_then_the_end_is_cut_or_appended() {
    let c = cov(0..0, 0..1000);
    let e = edit(60, 2);
    assert_eq!(
        run(&c, 50, 990, Some(e)),
        vec![Step::DropOld(50), Step::Edit(60..62), Step::CutEnd(990)]
    );
    assert_eq!(
        run(&c, 0, 1010, Some(e)),
        vec![Step::Edit(60..62), Step::Append(1000..1010)]
    );
    // An edit past the copy's end, or one that straddles it, is not applied.
    assert_eq!(run(&c, 0, 1000, Some(edit(1500, 1))), vec![]);
    assert_eq!(
        run(&c, 0, 1003, Some(edit(998, 5))),
        vec![Step::CutEnd(998), Step::Append(998..1003)]
    );
}

#[test]
fn plan_an_edit_in_the_older_part_leaves_the_gap_and_the_newest_part_alone() {
    let open = cov(0..1000, 5000..5200);
    assert_eq!(
        run(&open, 0, 5200, Some(edit(500, 10))),
        vec![Step::Edit(500..510)]
    );
    // The parts of an edit that the copy does not hold are clipped away.
    assert_eq!(
        run(&open, 0, 5200, Some(edit(990, 20))),
        vec![Step::Edit(990..1000)]
    );
    assert_eq!(
        run(&open, 0, 5200, Some(edit(4990, 20))),
        vec![Step::Edit(5000..5010)]
    );
    assert_eq!(run(&open, 0, 5200, Some(edit(2000, 5))), vec![]);
}

#[test]
fn plan_an_edit_spanning_the_gap_cuts_the_copy_back_and_drops_the_newest_part() {
    let open = cov(0..1000, 5000..5200);
    // Both parts hold lines of it: the copy ends at its first line again and
    // the lines from there on are read anew, newest first.
    assert_eq!(
        run(&open, 0, 5200, Some(edit(990, 4020))),
        vec![
            Step::CutEnd(990),
            Step::OpenGap {
                gap: 990..5100,
                newest_from: 5100
            },
            Step::Append(5100..5200)
        ]
    );
}

#[test]
fn plan_flood_opens_one_gap_newest_first() {
    let c = cov(0..0, 0..100);
    assert_eq!(
        run(&c, 0, 1_000_000, None),
        vec![
            Step::OpenGap {
                gap: 100..999_900,
                newest_from: 999_900
            },
            Step::Append(999_900..1_000_000)
        ]
    );
    // Just under the limit: plain catch-up.
    assert_eq!(run(&c, 0, 1100, None), vec![Step::Append(100..1100)]);
    // A second flood while a gap is open starts again from the gap's start.
    let open = cov(0..100, 5000..5050);
    assert_eq!(
        run(&open, 0, 900_000, None),
        vec![
            Step::OpenGap {
                gap: 100..899_900,
                newest_from: 899_900
            },
            Step::Append(899_900..900_000)
        ]
    );
    // A pane with history and no copy yet builds from its first line.
    assert_eq!(
        run(&cov(0..0, 0..0), 40, 5000, None),
        vec![
            Step::OpenGap {
                gap: 40..4900,
                newest_from: 4900
            },
            Step::Append(4900..5000)
        ]
    );
    assert_eq!(
        run(&cov(0..0, 0..0), 40, 400, None),
        vec![Step::Append(40..400)]
    );
}

// A model terminal and a store driven by the production step dispatch, to
// check that the copy ends up equal to a fresh read of the post-edit lines.
mod world {
    use super::*;
    use crate::search::store::Store;
    use crate::search::testing::IdentityCodec;

    fn line(tag: &str, id: u64) -> Vec<u8> {
        format!("{tag}{id:06}\n").into_bytes()
    }

    fn text(model: &[Vec<u8>], r: Range<u64>) -> Vec<u8> {
        model[r.start as usize..r.end as usize].concat()
    }

    struct World {
        model: Vec<Vec<u8>>,
        store: Store,
    }

    /// Lines `0..n` in the model; the store holds `[start, n)`, with the
    /// lines `[gap.start, gap.end)` left unread behind a gap.
    fn world(n: u64, start: u64, gap: Option<Range<u64>>) -> World {
        let model: Vec<Vec<u8>> = (0..n).map(|i| line("L", i)).collect();
        let mut store = Store::new(usize::MAX);
        let mut c = IdentityCodec;
        match gap {
            None => store.append_lines(start, &text(&model, start..n), &mut c),
            Some(g) => {
                store
                    .append_lines(start, &text(&model, start..g.start), &mut c)
                    .unwrap();
                store.open_gap(g.end);
                store.append_lines(g.end, &text(&model, g.end..n), &mut c)
            }
        }
        .unwrap();
        World { model, store }
    }

    impl World {
        /// One turn: the terminal rewrites the lines `edits`, a maintainer
        /// plans and applies one edit at a time, then the growth plan, and
        /// the backward fill reads what is left in front, newest first.
        fn turn(&mut self, edits: &[(u64, u64)], first: u64) {
            for (k, &(from, to)) in edits.iter().enumerate() {
                let fresh: Vec<Vec<u8>> = (from..to).map(|i| line(&format!("N{k}"), i)).collect();
                self.model.splice(from as usize..to as usize, fresh);
            }
            let rewrites = edits.iter().map(|&(from, to)| Some(edit(from, to - from)));
            for e in rewrites.chain([None]) {
                let cov_end = self.store.coverage().newest.end;
                let end = if e.is_some() {
                    cov_end
                } else {
                    self.model.len() as u64
                };
                let lim = Limits {
                    gap_lines: 100_000,
                    ..limits()
                };
                for step in plan(&self.store.coverage(), first, end, e, &lim) {
                    let read = match &step {
                        Step::Edit(r) | Step::Append(r) => text(&self.model, r.clone()),
                        _ => Vec::new(),
                    };
                    apply_step(&mut self.store, &step, &read, &mut IdentityCodec).unwrap();
                    let cov = self.store.coverage();
                    assert!(cov.older.end <= cov.newest.start, "one gap at most");
                }
            }
            // The fill stops at the floor; the gap then shrinks to it.
            let mut c = IdentityCodec;
            self.store.drop_below(self.store.floor());
            while let Some(g) = self.store.gap().filter(|g| !g.is_empty()) {
                let lo = g.end.saturating_sub(300).max(g.start);
                self.store
                    .prepend_lines(g.end, &text(&self.model, lo..g.end), &mut c)
                    .unwrap();
            }
            self.store.close_gap();
            let front = self.store.coverage().newest.start;
            let lo = first.max(self.store.floor());
            if front > lo {
                self.store
                    .prepend_lines(front, &text(&self.model, lo..front), &mut c)
                    .unwrap();
            }
        }

        /// The copy equals the model from `start` to the end.
        fn check(&mut self, start: u64) {
            let cov = self.store.coverage();
            assert_eq!(self.store.gap(), None);
            assert_eq!(cov.newest, start..self.model.len() as u64);
            let mut out = Vec::new();
            self.store
                .read_lines(cov.newest.clone(), &mut IdentityCodec, &mut out)
                .unwrap();
            assert!(
                out == text(&self.model, cov.newest),
                "copy differs from a fresh read"
            );
        }
    }

    #[test]
    fn plan_edit_straddling_the_front_is_clipped_and_the_fill_reads_the_rest() {
        let mut w = world(300, 100, None);
        w.turn(&[(95, 105)], 95);
        w.check(95);
    }

    #[test]
    fn plan_edit_straddling_the_floor_leaves_the_lines_below_it() {
        let mut w = world(300, 100, None);
        w.store.drop_below(100);
        w.turn(&[(95, 105)], 0);
        w.check(100);
    }

    #[test]
    fn plan_edit_below_the_copy_changes_nothing_it_holds() {
        let mut w = world(300, 100, None);
        w.store.drop_below(100);
        w.turn(&[(60, 70)], 50);
        w.check(100);
    }

    #[test]
    fn plan_edit_straddling_the_edges_of_the_gap_is_clipped_to_the_parts() {
        let mut w = world(5200, 0, Some(1000..5000));
        w.turn(&[(990, 1010)], 0);
        w.check(0);
        let mut w = world(5200, 0, Some(1000..5000));
        w.turn(&[(4990, 5010)], 0);
        w.check(0);
    }

    #[test]
    fn plan_edit_inside_the_gap_changes_nothing_the_copy_holds() {
        let mut w = world(5200, 0, Some(1000..5000));
        w.turn(&[(2000, 2005)], 0);
        w.check(0);
    }

    #[test]
    fn plan_edit_spanning_the_gap_rebuilds_from_its_first_line() {
        let mut w = world(5200, 0, Some(1000..5000));
        w.turn(&[(990, 5010)], 0);
        w.check(0);
        let mut w = world(5200, 100, Some(1000..5000));
        w.store.drop_below(100);
        w.turn(&[(50, 5100)], 50);
        w.check(100);
    }

    #[test]
    fn plan_two_edits_on_different_edges_keep_one_gap() {
        let mut w = world(5200, 0, Some(1000..5000));
        w.turn(&[(990, 1010), (5000, 5010)], 0);
        w.check(0);
    }

    #[test]
    fn plan_edit_reaching_the_end_is_read_again_from_its_first_line() {
        let mut w = world(300, 0, None);
        w.turn(&[(290, 300)], 0);
        w.check(0);
    }
}
