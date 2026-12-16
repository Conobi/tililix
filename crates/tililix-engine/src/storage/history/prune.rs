//! The prune planner: which line becomes the oldest kept, and how many whole blocks leave.

/// The two limits one plan enforces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PruneCaps {
    /// Frozen lines kept at most; `None` is unlimited.
    pub max_lines: Option<u64>,
    /// Bytes of sealed blocks kept at most.
    pub max_stored_bytes: u64,
}

/// The result of one plan.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PrunePlan {
    /// The id (raw) of the oldest line kept.
    pub new_first: u64,
    /// Blocks, from the front, that end at or below `new_first` or were dropped for bytes.
    pub blocks_dropped: usize,
}

/// Plans a prune. `first`/`frozen_end` are raw ids (kept lines are `first..frozen_end`),
/// `stored` the bytes of every sealed block, `front` yields `(end id, bytes)` of the sealed
/// blocks oldest first and is pulled only while blocks are dropped (plus the one that stops it),
/// so a call under both limits costs one step. The line limit may land inside a block or past
/// the last block (hiding lines of the open tail); the byte limit drops whole blocks only and
/// never goes past the last one.
pub fn prune_plan(
    first: u64,
    frozen_end: u64,
    stored: u64,
    caps: PruneCaps,
    front: impl Iterator<Item = (u64, u64)>,
) -> PrunePlan {
    let mut new_first = caps
        .max_lines
        .map_or(first, |m| first.max(frozen_end.saturating_sub(m)));
    let mut stored = stored;
    let mut blocks_dropped = 0_usize;
    for (end, bytes) in front {
        if end <= new_first {
            stored = stored.saturating_sub(bytes);
            blocks_dropped = blocks_dropped.saturating_add(1);
        } else if stored > caps.max_stored_bytes {
            stored = stored.saturating_sub(bytes);
            blocks_dropped = blocks_dropped.saturating_add(1);
            new_first = end;
        } else {
            break;
        }
    }
    PrunePlan {
        new_first,
        blocks_dropped,
    }
}
