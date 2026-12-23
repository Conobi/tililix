//! The chunked persistent list of sealed blocks a publish clones in O(blocks / 256).

use crate::storage::block::Block;
use crate::sync::Arc;

const CHUNK: usize = 256;

/// One sealed block with its place in the line numbering.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The block.
    pub block: Arc<Block>,
    /// Raw id of the block's first line.
    pub start: u64,
    /// Id of the first published view that holds the block.
    pub born: u64,
}

impl Entry {
    /// Raw id one past the block's last line.
    pub fn end(&self) -> u64 {
        self.start
            .saturating_add(u64::try_from(self.block.line_count()).unwrap_or(u64::MAX))
    }
}

/// Blocks oldest first, in `Arc`ed chunks of at most 256 entries. Cloning the list shares the
/// chunks; a write to a shared chunk copies that one chunk.
#[derive(Clone, Debug, Default)]
pub struct BlockList {
    chunks: Vec<Arc<Vec<Entry>>>,
    len: usize,
    front_ord: u64,
}

impl BlockList {
    /// Blocks held.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether no block is held.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many blocks have left the front so far: the ordinal of entry 0. It never decreases, so
    /// `front_ord() + i` names the block at position `i` for as long as the block is held.
    pub fn front_ord(&self) -> u64 {
        self.front_ord
    }

    /// Chunks held.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Whether chunk `i` is the same allocation in both lists.
    pub fn shares_chunk_with(&self, other: &BlockList, i: usize) -> bool {
        matches!((self.chunks.get(i), other.chunks.get(i)), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
    }

    fn locate(&self, mut i: usize) -> Option<(usize, usize)> {
        for (c, chunk) in self.chunks.iter().enumerate() {
            if i < chunk.len() {
                return Some((c, i));
            }
            i = i.saturating_sub(chunk.len());
        }
        None
    }

    /// Entry `i`, oldest first.
    pub fn get(&self, i: usize) -> Option<&Entry> {
        let (c, o) = self.locate(i)?;
        self.chunks.get(c)?.get(o)
    }

    /// The oldest entry.
    pub fn first(&self) -> Option<&Entry> {
        self.chunks.first()?.first()
    }

    /// The newest entry.
    pub fn last(&self) -> Option<&Entry> {
        self.chunks.last()?.last()
    }

    /// Entries oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.chunks.iter().flat_map(|c| c.iter())
    }

    /// Appends; `true` when a chunk another list still shares had to be copied.
    pub fn push_back(&mut self, entry: Entry) -> bool {
        self.len = self.len.saturating_add(1);
        match self.chunks.last_mut() {
            Some(last) if last.len() < CHUNK => {
                let shared = Arc::strong_count(last) > 1;
                Arc::make_mut(last).push(entry);
                shared
            }
            _ => {
                self.chunks.push(Arc::new(vec![entry]));
                false
            }
        }
    }

    /// Removes the oldest entry.
    pub fn pop_front(&mut self) -> Option<Entry> {
        let first = self.chunks.first_mut()?;
        let e = Arc::make_mut(first).drain(..1).next()?;
        if first.is_empty() {
            self.chunks.drain(..1).for_each(drop);
        }
        self.len = self.len.saturating_sub(1);
        self.front_ord = self.front_ord.saturating_add(1);
        Some(e)
    }

    /// Removes the newest entry.
    pub fn pop_back(&mut self) -> Option<Entry> {
        let last = self.chunks.last_mut()?;
        let e = Arc::make_mut(last).pop()?;
        if last.is_empty() {
            self.chunks.pop();
        }
        self.len = self.len.saturating_sub(1);
        Some(e)
    }

    /// Replaces entry `i` (a compressed twin keeps its `start` and `born`); `false` if out of range.
    pub fn replace(&mut self, i: usize, entry: Entry) -> bool {
        let Some((c, o)) = self.locate(i) else {
            return false;
        };
        let Some(chunk) = self.chunks.get_mut(c) else {
            return false;
        };
        match Arc::make_mut(chunk).get_mut(o) {
            Some(slot) => {
                *slot = entry;
                true
            }
            None => false,
        }
    }

    /// Index of the block holding line `raw`.
    pub fn find(&self, raw: u64) -> Option<usize> {
        let mut base = 0_usize;
        for chunk in &self.chunks {
            let Some(last) = chunk.last() else { continue };
            if last.end() <= raw {
                base = base.saturating_add(chunk.len());
                continue;
            }
            let p = chunk.partition_point(|e| e.start <= raw).checked_sub(1)?;
            let e = chunk.get(p)?;
            return (raw < e.end()).then(|| base.saturating_add(p));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::block::{Block, LineFlags};

    fn entry(start: u64, lines: usize) -> Entry {
        let block = Block::from_raw_parts(
            Vec::new(),
            vec![0; lines],
            vec![LineFlags::empty(); lines],
            0,
        );
        Entry {
            block: Arc::new(block),
            start,
            born: start,
        }
    }

    fn filled(n: usize) -> BlockList {
        let mut l = BlockList::default();
        for i in 0..n {
            l.push_back(entry(i as u64 * 2, 2));
        }
        l
    }

    #[test]
    fn a_clone_shares_every_full_chunk_and_a_push_copies_only_a_shared_one() {
        let a = filled(600);
        assert_eq!(a.chunk_count(), 3);
        let mut b = a.clone();
        assert!(b.shares_chunk_with(&a, 0) && b.shares_chunk_with(&a, 2));
        let copied = b.push_back(entry(1200, 2));
        assert!(copied, "the shared last chunk is copied once");
        assert!(b.shares_chunk_with(&a, 0) && !b.shares_chunk_with(&a, 2));
        assert_eq!((a.len(), b.len()), (600, 601));
        assert!(
            !b.push_back(entry(1202, 2)),
            "a unique chunk is not copied again"
        );
    }

    #[test]
    fn find_gives_the_block_that_holds_an_id() {
        let l = filled(600);
        assert_eq!(l.find(0), Some(0));
        assert_eq!(l.find(1), Some(0));
        assert_eq!(l.find(2), Some(1));
        assert_eq!(l.find(1199), Some(599));
        assert_eq!(l.find(1200), None);
    }

    #[test]
    fn pops_at_both_ends_keep_indexes_and_lookups_consistent() {
        let mut l = filled(600);
        for i in 0..300 {
            assert_eq!(l.pop_front().map(|e| e.start), Some(i * 2));
        }
        assert_eq!(l.len(), 300);
        assert_eq!(l.get(0).map(|e| e.start), Some(600));
        assert_eq!(l.find(600), Some(0));
        assert_eq!(l.pop_back().map(|e| e.start), Some(1198));
        assert_eq!(l.last().map(|e| e.start), Some(1196));
        assert_eq!(l.iter().count(), l.len());
        while l.pop_front().is_some() {}
        assert!(l.is_empty() && l.chunk_count() == 0);
    }
}
