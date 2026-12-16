//! The notice queue: coalescing, the overflow flag, and what prune posts.

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::{
    HistoryBudget, Notice, NoticeKind, NoticeQueue, NoticeRegion, NOTICE_QUEUE_MAX,
};

fn notice(kind: NoticeKind, a: u64, b: u64, epoch: u64) -> Notice {
    Notice {
        region: NoticeRegion::Main,
        lines: id_at(a)..id_at(b),
        epoch,
        kind,
    }
}

const O: u64 = 1 << 48;

#[test]
fn neighbours_of_one_kind_merge_into_their_hull_with_the_latest_epoch() {
    let mut q = NoticeQueue::default();
    q.push(notice(NoticeKind::Pruned, O + 5, O + 9, 1));
    q.push(notice(NoticeKind::Pruned, O + 9, O + 20, 2));
    q.push(notice(NoticeKind::Thawed, O + 15, O + 30, 3));
    q.push(notice(NoticeKind::Thawed, O + 12, O + 30, 4));
    let mut out = Vec::new();
    let flags = q.take(&mut out);
    assert!(!flags.notices_overflowed);
    assert_eq!(
        out,
        vec![
            notice(NoticeKind::Pruned, O + 5, O + 20, 2),
            notice(NoticeKind::Thawed, O + 12, O + 30, 4)
        ]
    );
}

/// Catches: a `Cleared` that is queued behind older notices instead of replacing them.
#[test]
fn a_clear_replaces_everything_queued_before_it() {
    let mut q = NoticeQueue::default();
    q.push(notice(NoticeKind::Pruned, O, O + 3, 1));
    q.push(notice(NoticeKind::Thawed, O + 3, O + 9, 2));
    q.push(notice(NoticeKind::Cleared, O, O + 9, 3));
    let mut out = Vec::new();
    q.take(&mut out);
    assert_eq!(out, vec![notice(NoticeKind::Cleared, O, O + 9, 3)]);
}

#[test]
fn notice_queue_overflow_sets_the_flag() {
    let mut q = NoticeQueue::default();
    for i in 0..(NOTICE_QUEUE_MAX as u64 + 5) {
        let kind = if i % 2 == 0 {
            NoticeKind::Pruned
        } else {
            NoticeKind::Thawed
        };
        q.push(notice(kind, O + i, O + i + 1, i));
    }
    let mut out = Vec::new();
    let flags = q.take(&mut out);
    assert!(flags.notices_overflowed, "the queue gave up");
    assert!(out.len() < NOTICE_QUEUE_MAX);
    assert!(
        !q.take(&mut Vec::new()).notices_overflowed,
        "the flag is taken with the events"
    );
}

/// Catches: a prune that posts nothing, or one notice per batch.
#[test]
fn a_flood_of_prunes_posts_one_coalesced_notice() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    rig.s
        .set_history_budget(HistoryBudget::new(Some(50), 1 << 30, 1 << 20).unwrap());
    rig.lines(2000, "n");
    rig.s.settle(&rig.t);
    let mut out = Vec::new();
    let flags = rig.s.take_notices(&mut out);
    assert!(!flags.notices_overflowed);
    assert_eq!(out.len(), 1);
    let n = &out[0];
    assert_eq!(n.kind, NoticeKind::Pruned);
    assert_eq!(n.lines.start.get(), O);
    assert_eq!(n.lines.end, rig.s.frozen().first_line());
    assert!(
        !rig.s.take_notices(&mut out).notices_overflowed && out.len() == 1,
        "drained"
    );
}
