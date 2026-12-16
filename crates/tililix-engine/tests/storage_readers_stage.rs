//! Lines waiting in the freeze stage read, locate and anchor like the same lines after `settle`.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::block::LinkOwned;
use tililix_engine::storage::{
    Anchor, AnchorPolicy, AnchorState, BlockCache, Cell, FreezeLimits, Gen, HeldRow, LineCell,
    LineId, LineResume, LinkId, LocateLimits, Pos, ReadLimits, RowFlags, RowSink, RowUid, Style,
    StyleId, ViewTop, DEFAULT_CACHE_BYTES, UNSEEN,
};

/// A rig whose plain rows go to the stage (`staged`) or straight to the writer (`!staged`);
/// blocks never seal on their own, so staged lines stay staged until a flush.
fn rig(staged: bool) -> Rig {
    let mut rig = Rig::new(4, 20);
    let limits = FreezeLimits {
        max_staged_bytes: if staged { 1 << 20 } else { 0 },
        batch_rows: 4,
        seal_lines: 1 << 20,
        compress_at_seal: false,
        ..*rig.s.frozen().limits()
    };
    rig.s.frozen_mut().set_limits(limits);
    rig
}

/// Prints plain lines, a few soft-wrapped, enough to push many into the stage.
fn fill(rig: &mut Rig, n: usize) {
    for i in 0..n {
        let pad = if i % 7 == 3 { 45 } else { i % 11 };
        rig.line(&format!("row {i:03} {}", "x".repeat(pad)));
    }
}

fn read_all(rig: &Rig, from: Option<Pos>) -> String {
    let lines = rig.s.lines(&rig.t).expect("lines");
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::new();
    let b = lines.bounds();
    let first = from.unwrap_or(Pos {
        line: b.first_line,
        off: 0,
    });
    let lim = ReadLimits {
        max_lines: usize::MAX,
        max_bytes: 1 << 24,
        max_blocks_decoded: 64,
    };
    lines
        .read_lines(first, &lim, LineResume::default(), &mut cache, &mut out)
        .expect("read");
    out
}

fn locate_all(rig: &Rig, line: LineId, offsets: &[usize]) -> Vec<LineCell> {
    let lines = rig.s.lines(&rig.t).expect("lines");
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = Vec::new();
    lines
        .locate(
            rig.s.size().cols,
            line,
            offsets,
            &LocateLimits {
                max_scan_bytes: 1 << 20,
            },
            &mut cache,
            &mut out,
        )
        .expect("locate");
    out
}

/// Frozen text of the rows a Follow plan shows, one entry per row.
#[derive(Default)]
struct Shown(Vec<String>);

impl RowSink for Shown {
    fn push_live_copy(&mut self, _: RowUid, _: u64, _: RowFlags, _: &[Cell]) {
        self.0.push("<live>".into());
    }
    fn push_live_keep(&mut self, _: RowUid) {
        self.0.push("<keep>".into());
    }
    fn push_frozen(&mut self, _: RowFlags, cells: &[Cell]) {
        let t: String = cells.iter().filter_map(|c| c.scalar()).collect();
        self.0.push(t.trim_end().to_owned());
    }
    fn push_blank(&mut self) {
        self.0.push("<blank>".into());
    }
    fn push_corrupt(&mut self) {
        self.0.push("<corrupt>".into());
    }
    fn local_style(&mut self, _: &Style) -> StyleId {
        StyleId::DEFAULT
    }
    fn local_cluster(&mut self, _: &str) -> u32 {
        0
    }
    fn local_link(&mut self, _: &LinkOwned) -> LinkId {
        LinkId::NONE
    }
}

fn shown(rig: &mut Rig, top: ViewTop, rows: u16) -> Vec<String> {
    let held: &[HeldRow] = &[];
    let seen: Gen = UNSEEN;
    let plan = rig.s.plan_view(top, rows, held, seen);
    let mut sink = Shown::default();
    plan.fill(&mut BlockCache::new(DEFAULT_CACHE_BYTES), &mut sink)
        .expect("fill");
    sink.0
}

fn pos_state(rig: &Rig, a: Anchor) -> Pos {
    match rig.s.anchor_pos(a) {
        AnchorState::At(p) => p,
        other => panic!("anchor not at a position: {other:?}"),
    }
}

/// Catches: reads that only look at sealed blocks and so miss, reorder or truncate staged lines.
#[test]
fn screen_lines_serve_staged_lines_like_after_settle() {
    let mut staged = rig(true);
    let mut control = rig(false);
    fill(&mut staged, 60);
    fill(&mut control, 60);
    assert!(staged.s.frozen().staged_lines() > 0, "the stage is in use");
    let before = read_all(&staged, None);
    assert_eq!(before, read_all(&control, None));
    staged.s.settle(&staged.t);
    assert_eq!(staged.s.frozen().staged_lines(), 0);
    assert_eq!(read_all(&staged, None), before);
}

/// Catches: a start position inside a staged line resolving against the wrong line or offset.
#[test]
fn read_lines_from_inside_a_staged_line() {
    let mut staged = rig(true);
    fill(&mut staged, 60);
    assert!(staged.s.frozen().staged_lines() > 0);
    let first = staged.s.frozen().first_line();
    let mid = Pos {
        line: first.saturating_add(20),
        off: 4,
    };
    let before = read_all(&staged, Some(mid));
    assert!(before.starts_with("020"), "{before:?}");
    staged.s.settle(&staged.t);
    assert_eq!(read_all(&staged, Some(mid)), before);
}

/// Catches: `locate` on a staged line answering from the sealed blocks only.
#[test]
fn locate_on_a_staged_line_matches_after_settle() {
    let mut staged = rig(true);
    fill(&mut staged, 60);
    assert!(staged.s.frozen().staged_lines() > 0);
    let line = staged.s.frozen().first_line().saturating_add(10);
    let offsets = [0, 3, 8];
    let before = locate_all(&staged, line, &offsets);
    assert_eq!(before.len(), offsets.len());
    staged.s.settle(&staged.t);
    assert_eq!(locate_all(&staged, line, &offsets), before);
}

/// Catches: an anchor taken on a live row that scrolls into the stage not landing on its line,
/// or moving when the stage is encoded.
#[test]
fn an_anchor_on_a_row_that_gets_staged_lands_and_survives_the_flush() {
    let mut rig = rig(true);
    fill(&mut rig, 8);
    let p = at(&rig.s, 0, 2);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).expect("anchor");
    fill(&mut rig, 40);
    assert!(rig.s.frozen().staged_lines() > 0);
    let landed = pos_state(&rig, a);
    assert_eq!(landed, p, "the same logical position, now in the stage");
    let above = rig.s.rows_above_live(a);
    assert!(above.is_some_and(|n| n > 0));
    let _ = rig.s.frozen_mut().flush_stage(usize::MAX);
    assert_eq!(pos_state(&rig, a), p, "encoding does not move it");
    rig.s.settle(&rig.t);
    assert_eq!(pos_state(&rig, a), p);
    assert_eq!(rig.s.rows_above_live(a), above);
}

/// Catches: tracking a position on a staged line being refused or placed on another line.
#[test]
fn an_anchor_tracked_on_a_staged_line_reads_back() {
    let mut rig = rig(true);
    fill(&mut rig, 60);
    assert!(rig.s.frozen().staged_lines() > 0);
    let p = Pos {
        line: rig.s.frozen().first_line().saturating_add(12),
        off: 3,
    };
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).expect("anchor");
    assert_eq!(pos_state(&rig, a), p);
    let above = rig.s.rows_above_live(a);
    rig.s.settle(&rig.t);
    assert_eq!(pos_state(&rig, a), p);
    assert_eq!(rig.s.rows_above_live(a), above);
}

/// Catches: a viewport plan that shows sealed history only, so staged rows vanish from view.
#[test]
fn plan_view_shows_staged_rows_like_after_the_flush() {
    let mut staged = rig(true);
    fill(&mut staged, 60);
    assert!(staged.s.frozen().staged_lines() > 0);
    let follow = shown(&mut staged, ViewTop::Follow, 12);
    assert!(follow.iter().any(|r| r.starts_with("row ")), "{follow:?}");
    let p = Pos {
        line: staged.s.frozen().first_line().saturating_add(30),
        off: 0,
    };
    let a = staged
        .s
        .track(p, AnchorPolicy::DropOnChange)
        .expect("anchor");
    let at_anchor = shown(&mut staged, ViewTop::At(a), 6);
    let _ = staged.s.frozen_mut().flush_stage(usize::MAX);
    assert_eq!(staged.s.frozen().staged_lines(), 0);
    assert_eq!(shown(&mut staged, ViewTop::Follow, 12), follow);
    assert_eq!(shown(&mut staged, ViewTop::At(a), 6), at_anchor);
}

/// Catches: a staged run of history that, once settled, shows differently from the same output
/// printed with the stage off.
#[test]
fn settled_plans_do_not_depend_on_the_stage() {
    let mut staged = rig(true);
    let mut control = rig(false);
    fill(&mut staged, 60);
    fill(&mut control, 60);
    staged.s.settle(&staged.t);
    control.s.settle(&control.t);
    assert_eq!(
        shown(&mut staged, ViewTop::Follow, 12),
        shown(&mut control, ViewTop::Follow, 12)
    );
}
