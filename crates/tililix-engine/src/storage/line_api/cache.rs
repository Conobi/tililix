//! A bounded cache of decoded blocks, one per reader. The key is the block's address; the entry
//! holds an `Arc` of the block, so the address cannot be reused while it is cached.

use std::collections::BTreeMap;

use crate::storage::block::{Block, DecodedBlock};
use crate::storage::codec::{BlockCodec, CodecError};
use crate::sync::Arc;

/// The smallest budget a cache accepts.
pub const MIN_CACHE_BYTES: u64 = 1 << 20;
/// The budget readers use unless they know better.
pub const DEFAULT_CACHE_BYTES: u64 = 4 << 20;

struct Hit {
    _block: Arc<Block>,
    decoded: Arc<DecodedBlock>,
    tick: u64,
    bytes: u64,
}

/// Decoded blocks by LRU, bounded by a byte budget; a block above half the budget is read
/// through without being kept.
pub struct BlockCache {
    budget: u64,
    bytes: u64,
    tick: u64,
    by_key: BTreeMap<usize, Hit>,
    by_tick: BTreeMap<u64, usize>,
    decodes: u64,
    hits: u64,
    transient: u64,
    evictions: u64,
    /// The last cut a `read_lines` made inside a line, `(line, byte)`: a resume at exactly that
    /// point is known to be a cluster boundary without rescanning the line.
    last_cut: Option<(u64, usize)>,
    resume_scans: u64,
}

impl BlockCache {
    /// A cache of at most `budget` decoded bytes (never less than [`MIN_CACHE_BYTES`]).
    pub fn new(budget: u64) -> BlockCache {
        BlockCache {
            budget: budget.max(MIN_CACHE_BYTES),
            bytes: 0,
            tick: 0,
            by_key: BTreeMap::new(),
            by_tick: BTreeMap::new(),
            decodes: 0,
            hits: 0,
            transient: 0,
            evictions: 0,
            last_cut: None,
            resume_scans: 0,
        }
    }

    /// Records that a read stopped inside `line` at the cluster boundary `byte`.
    pub(crate) fn note_cut(&mut self, line: u64, byte: usize) {
        self.last_cut = Some((line, byte));
    }

    /// Whether `byte` of `line` is the cut this cache's last read made; otherwise counts a scan.
    pub(crate) fn is_known_cut(&mut self, line: u64, byte: usize) -> bool {
        if self.last_cut == Some((line, byte)) {
            return true;
        }
        self.resume_scans = self.resume_scans.saturating_add(1);
        false
    }

    /// Resumes whose cluster boundary had to be found by scanning the line from its start.
    pub fn resume_scans(&self) -> u64 {
        self.resume_scans
    }

    fn key(block: &Arc<Block>) -> usize {
        Arc::as_ptr(block).addr()
    }

    /// Whether `block` is cached, so reading it costs no decode.
    pub(crate) fn holds(&self, block: &Arc<Block>) -> bool {
        self.by_key.contains_key(&Self::key(block))
    }

    /// The decoded block, from the cache or decoded now. An `Err` is never cached.
    pub(crate) fn get(
        &mut self,
        block: &Arc<Block>,
        codec: &dyn BlockCodec,
    ) -> Result<Arc<DecodedBlock>, CodecError> {
        let key = Self::key(block);
        if let Some(h) = self.by_key.get_mut(&key) {
            self.by_tick.remove(&h.tick);
            self.tick = self.tick.wrapping_add(1);
            h.tick = self.tick;
            self.by_tick.insert(self.tick, key);
            self.hits = self.hits.saturating_add(1);
            return Ok(Arc::clone(&h.decoded));
        }
        let decoded = Arc::new(block.decode(codec)?);
        self.decodes = self.decodes.saturating_add(1);
        let size = decoded.heap_bytes();
        if size > self.budget / 2 {
            self.transient = self.transient.saturating_add(1);
            return Ok(decoded);
        }
        while self.bytes.saturating_add(size) > self.budget {
            if !self.evict_oldest() {
                break;
            }
        }
        self.tick = self.tick.wrapping_add(1);
        self.by_tick.insert(self.tick, key);
        self.by_key.insert(
            key,
            Hit {
                _block: Arc::clone(block),
                decoded: Arc::clone(&decoded),
                tick: self.tick,
                bytes: size,
            },
        );
        self.bytes = self.bytes.saturating_add(size);
        Ok(decoded)
    }

    /// Like [`BlockCache::get`], but a decode needs one unit of `left` (a hit is free); `None`
    /// when `left` is spent.
    pub(crate) fn get_limited(
        &mut self,
        block: &Arc<Block>,
        codec: &dyn BlockCodec,
        left: &mut usize,
    ) -> Result<Option<Arc<DecodedBlock>>, CodecError> {
        if !self.holds(block) {
            if *left == 0 {
                return Ok(None);
            }
            *left = left.saturating_sub(1);
        }
        self.get(block, codec).map(Some)
    }

    fn evict_oldest(&mut self) -> bool {
        let Some((_, key)) = self.by_tick.pop_first() else {
            return false;
        };
        if let Some(h) = self.by_key.remove(&key) {
            self.bytes = self.bytes.saturating_sub(h.bytes);
            self.evictions = self.evictions.saturating_add(1);
        }
        true
    }

    /// Drops every entry.
    pub fn clear(&mut self) {
        self.by_key.clear();
        self.by_tick.clear();
        self.bytes = 0;
    }

    /// Decoded bytes held.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    /// The byte budget.
    pub fn budget(&self) -> u64 {
        self.budget
    }
    /// Reads served from the cache.
    pub fn hits(&self) -> u64 {
        self.hits
    }
    /// Blocks decoded, kept or not.
    pub fn decodes(&self) -> u64 {
        self.decodes
    }
    /// Decodes read through because the block was too large to keep.
    pub fn transient(&self) -> u64 {
        self.transient
    }
    /// Entries evicted to make room.
    pub fn evictions(&self) -> u64 {
        self.evictions
    }
}
