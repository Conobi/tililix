//! Tail and region changes a host must react to, coalesced into a bounded queue.

use std::collections::VecDeque;
use std::ops::Range;

use crate::storage::ids::LineId;

/// Notices queued at most; past it the queue gives up and sets the overflow flag.
pub const NOTICE_QUEUE_MAX: usize = 256;

/// Where a notice applies; only the ordinary scrollback exists for now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum NoticeRegion {
    /// The ordinary scrollback.
    Main,
}

/// What happened to the lines of a notice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum NoticeKind {
    /// Closed lines were pulled back into the live grid or cut off the tail.
    Thawed,
    /// The oldest lines were dropped by a budget.
    Pruned,
    /// ED3, RIS or history switched off: everything is gone.
    Cleared,
}

/// One change over a range of line ids.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Notice {
    /// Where.
    pub region: NoticeRegion,
    /// The lines changed (for `Pruned` the lines removed, for `Thawed` the retreated range).
    pub lines: Range<LineId>,
    /// The tail epoch after the change.
    pub epoch: u64,
    /// What happened.
    pub kind: NoticeKind,
}

/// What `take` found besides the notices.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct EventFlags {
    /// The queue overflowed: refresh the tail, compare `clear_epoch` and retake snapshots.
    pub notices_overflowed: bool,
}

/// The queue: a push merges into the last notice when the kind matches.
#[derive(Default, Debug)]
pub struct NoticeQueue {
    items: VecDeque<Notice>,
    overflowed: bool,
}

impl NoticeQueue {
    /// Queues `n`. `Cleared` supersedes everything queued; a notice of the same kind as the
    /// last one merges into its hull; a full queue is emptied and the overflow flag set.
    pub fn push(&mut self, n: Notice) {
        if n.kind == NoticeKind::Cleared {
            self.items.clear();
            self.items.push_back(n);
            return;
        }
        if let Some(last) = self.items.back_mut() {
            if last.kind == n.kind && last.region == n.region {
                let start = last.lines.start.min(n.lines.start);
                let end = last.lines.end.max(n.lines.end);
                last.lines = start..end;
                last.epoch = n.epoch;
                return;
            }
        }
        if self.items.len() >= NOTICE_QUEUE_MAX {
            self.items.clear();
            self.overflowed = true;
            return;
        }
        self.items.push_back(n);
    }

    /// Moves every queued notice to `out` and takes the overflow flag.
    pub fn take(&mut self, out: &mut Vec<Notice>) -> EventFlags {
        out.extend(self.items.drain(..));
        EventFlags {
            notices_overflowed: std::mem::take(&mut self.overflowed),
        }
    }

    /// Notices were dropped since the last `take`.
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// Notices queued.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}
