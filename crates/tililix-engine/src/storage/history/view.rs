//! What the engine publishes for lock-free readers, and the snapshot handle readers keep.

use crate::storage::codec::BlockCodec;
use crate::storage::freeze::{id_of, FrozenLine};
use crate::storage::ids::LineId;
use crate::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use crate::sync::{lock, Arc, Mutex};

use super::held::Held;
use super::list::BlockList;

/// Why a read failed; the consumer action is in the variant docs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum ReadError {
    /// A limit was above the maximum (caller bug).
    BudgetTooLarge,
    /// A resume point was not a cluster boundary (caller bug).
    BadResume,
    /// A line did not fit the caller's buffer limit (caller bug).
    LineTooLong,
    /// Exact row numbers need width progress that is not finished: ask again after `maintain`.
    NotReady,
    /// The ids are in an unsealed region tail: skip them or read through the screen.
    NotSealed {
        /// First id of the unsealed range.
        first_line: LineId,
        /// One past the last.
        end_line: LineId,
    },
    /// The snapshot was cleared or revoked: drop it and take a new one.
    Revoked,
    /// A block failed to decode; skip the range and tell the user.
    Corrupt {
        /// First id of the block.
        first_line: LineId,
        /// One past its last.
        end_line: LineId,
    },
}

/// An immutable published state of the sealed history.
#[derive(Debug)]
pub struct HistoryView {
    pub(crate) id: u64,
    pub(crate) list: BlockList,
    pub(crate) first_line: u64,
    pub(crate) sealed_end: u64,
    pub(crate) tail_epoch: u64,
}

/// The state one snapshot handle and the engine's registry share.
pub(crate) struct SnapshotShared {
    view: Mutex<Option<Arc<HistoryView>>>,
    pub(crate) taken_at: u64,
    clear_epoch: u64,
    revoked: AtomicBool,
    engine_clear_epoch: Arc<AtomicU64>,
    codec: Arc<dyn BlockCodec>,
}

impl SnapshotShared {
    pub(crate) fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    /// Ends the snapshot: later reads fail with `Revoked` and its blocks are released as soon
    /// as reads in flight finish.
    pub(crate) fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
        *lock(&self.view) = None;
    }
}

/// A handle to one published view. Clones share it; reads never block the writer.
#[derive(Clone)]
pub struct HistorySnapshot(pub(crate) Arc<SnapshotShared>);

impl HistorySnapshot {
    /// Whether a clear (ED3, RIS) or the held-memory cap ended this snapshot. One atomic load each.
    pub fn is_stale(&self) -> bool {
        self.0.is_revoked()
            || self.0.engine_clear_epoch.load(Ordering::Acquire) != self.0.clear_epoch
    }

    fn view(&self) -> Result<Arc<HistoryView>, ReadError> {
        if self.is_stale() {
            return Err(ReadError::Revoked);
        }
        lock(&self.0.view).clone().ok_or(ReadError::Revoked)
    }

    /// Publish id of the view: it grows whenever the engine republishes.
    pub fn view_id(&self) -> u64 {
        self.0.taken_at
    }

    /// The oldest line this view reads.
    pub fn first_line(&self) -> LineId {
        lock(&self.0.view)
            .as_ref()
            .map_or(id_of(0), |v| id_of(v.first_line))
    }

    /// One past the last sealed line: the view reads `first_line..sealed_end`.
    pub fn sealed_end(&self) -> LineId {
        lock(&self.0.view)
            .as_ref()
            .map_or(id_of(0), |v| id_of(v.sealed_end))
    }

    /// The tail epoch the view was published at.
    pub fn tail_epoch(&self) -> u64 {
        lock(&self.0.view).as_ref().map_or(0, |v| v.tail_epoch)
    }

    /// Line `id`; `Ok(None)` outside `first_line..sealed_end`.
    pub fn line(&self, id: LineId) -> Result<Option<FrozenLine>, ReadError> {
        let view = self.view()?;
        let raw = id.get();
        if raw < view.first_line || raw >= view.sealed_end {
            return Ok(None);
        }
        let Some(entry) = view.list.find(raw).and_then(|i| view.list.get(i)) else {
            return Ok(None);
        };
        let corrupt = ReadError::Corrupt {
            first_line: id_of(entry.start),
            end_line: id_of(entry.end()),
        };
        let local = usize::try_from(raw.saturating_sub(entry.start)).map_err(|_| corrupt)?;
        let block = entry.block.decode(&*self.0.codec).map_err(|_| corrupt)?;
        let l = block.line(local).ok_or(corrupt)?;
        Ok(Some(FrozenLine {
            id,
            text: l.text.to_owned(),
            cells: l.cells,
            flags: l.flags,
            runs: l.styled_runs(),
        }))
    }
}

/// The engine's side: the current view, the shared clear epoch and the held-memory registry.
pub(crate) struct Publisher {
    current: Arc<HistoryView>,
    clear_epoch: Arc<AtomicU64>,
    pub(crate) held: Held,
    codec: Arc<dyn BlockCodec>,
}

impl Publisher {
    pub(crate) fn new(codec: Arc<dyn BlockCodec>, first: u64) -> Publisher {
        let view = HistoryView {
            id: 0,
            list: BlockList::default(),
            first_line: first,
            sealed_end: first,
            tail_epoch: 0,
        };
        Publisher {
            current: Arc::new(view),
            clear_epoch: Arc::new(AtomicU64::new(0)),
            held: Held::default(),
            codec,
        }
    }

    pub(crate) fn set_codec(&mut self, codec: Arc<dyn BlockCodec>) {
        self.codec = codec;
    }

    /// The id the next publish will carry; a block pushed now is born in it.
    pub(crate) fn next_id(&self) -> u64 {
        self.current.id.saturating_add(1)
    }

    /// The epoch snapshots compare on each read.
    pub(crate) fn clear_epoch(&self) -> u64 {
        self.clear_epoch.load(Ordering::Acquire)
    }

    /// Revokes every snapshot taken so far.
    pub(crate) fn bump_clear_epoch(&self) {
        self.clear_epoch.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn publish(
        &mut self,
        list: &BlockList,
        first_line: u64,
        sealed_end: u64,
        tail_epoch: u64,
    ) {
        let id = self.next_id();
        self.current = Arc::new(HistoryView {
            id,
            list: list.clone(),
            first_line,
            sealed_end,
            tail_epoch,
        });
        self.held.settle();
    }

    pub(crate) fn snapshot(&mut self) -> HistorySnapshot {
        let shared = Arc::new(SnapshotShared {
            view: Mutex::new(Some(Arc::clone(&self.current))),
            taken_at: self.current.id,
            clear_epoch: self.clear_epoch.load(Ordering::Acquire),
            revoked: AtomicBool::new(false),
            engine_clear_epoch: Arc::clone(&self.clear_epoch),
            codec: Arc::clone(&self.codec),
        });
        self.held.register(&shared);
        HistorySnapshot(shared)
    }
}
