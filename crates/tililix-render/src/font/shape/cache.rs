//! Bounded run cache of one registry entry: exact keys (no hash-only match) and CLOCK
//! second-chance eviction. Values are position-independent (cells relative to the run).

use std::collections::HashMap;

use super::{shaped_char, CellInput, CellKind, ShapedGlyph};
use crate::types::{FeatureSetId, FontStyle};

/// Key markers above U+10FFFF, so no codepoint sequence can forge them.
const SPACER: u32 = 0xFFFF_FFFF;
const WIDE: u32 = 0xFFFF_FFFE;
const END_OF_CELL: u32 = 0xFFFF_FFFD;

/// Writes the key of a run into `key`: style, feature set, then each cell's kind and scalars.
pub(super) fn run_key(
    style: FontStyle,
    features: FeatureSetId,
    cells: &[CellInput<'_>],
    key: &mut Vec<u32>,
) {
    key.clear();
    key.push(style as u32);
    key.push(features.0);
    for cell in cells {
        match cell.kind {
            CellKind::Spacer => {
                key.push(SPACER);
                continue;
            }
            CellKind::Wide => key.push(WIDE),
            CellKind::Narrow => {}
        }
        match cell.extra {
            Some(chars) if !chars.is_empty() => {
                key.extend(chars.iter().map(|&c| u32::from(shaped_char(c))))
            }
            _ => key.push(u32::from(shaped_char(cell.c))),
        }
        key.push(END_OF_CELL);
    }
}

/// One cached run.
struct Slot {
    key: Box<[u32]>,
    glyphs: Box<[ShapedGlyph]>,
    /// Set by a hit; the CLOCK hand clears it once before evicting the slot.
    referenced: bool,
}

impl Slot {
    /// Heap bytes the run costs: its key twice (slot and index) and its glyphs.
    fn bytes(&self) -> usize {
        entry_bytes(self.key.len(), self.glyphs.len())
    }
}

/// Heap bytes of a run of `key_len` key words and `glyphs` glyphs.
fn entry_bytes(key_len: usize, glyphs: usize) -> usize {
    2 * key_len * std::mem::size_of::<u32>() + glyphs * std::mem::size_of::<ShapedGlyph>()
}

/// Holds at most `capacity` runs and `budget` heap bytes of them; a full cache evicts the
/// first unreferenced slot after the hand until the new run fits. A run larger than
/// `budget / MAX_RUN_SHARE` is never cached: a row of stacked combining marks would otherwise
/// pin megabytes per entry.
pub(super) struct RunCache {
    capacity: usize,
    budget: usize,
    bytes: usize,
    index: HashMap<Box<[u32]>, usize>,
    slots: Vec<Option<Slot>>,
    /// Slots emptied by a byte eviction, filled before the hand evicts again.
    free: Vec<usize>,
    hand: usize,
}

/// A single run may take at most this fraction of the byte budget.
const MAX_RUN_SHARE: usize = 64;

impl RunCache {
    /// An empty cache; a zero capacity or budget caches nothing.
    pub(super) fn new(capacity: usize, budget: usize) -> Self {
        Self {
            capacity,
            budget,
            bytes: 0,
            index: HashMap::with_capacity(capacity),
            slots: Vec::with_capacity(capacity),
            free: Vec::new(),
            hand: 0,
        }
    }

    /// Number of cached runs; never above the capacity. Only the bound tests read it.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.index.len()
    }

    /// Heap bytes of the cached runs; never above the budget. Only the bound tests read it.
    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    /// The run's glyphs; a hit marks the slot referenced.
    pub(super) fn get(&mut self, key: &[u32]) -> Option<&[ShapedGlyph]> {
        let &i = self.index.get(key)?;
        let slot = self.slots[i].as_mut()?;
        slot.referenced = true;
        Some(&slot.glyphs)
    }

    /// Stores a run, replacing the value of an equal key, evicting slots while full by count
    /// or by bytes; an oversized run is not stored (and drops a stale value of its key).
    pub(super) fn insert(&mut self, key: &[u32], glyphs: &[ShapedGlyph]) {
        let cost = entry_bytes(key.len(), glyphs.len());
        if let Some(&i) = self.index.get(key) {
            self.remove(i);
        }
        if self.capacity == 0 || cost > self.budget / MAX_RUN_SHARE {
            return;
        }
        while self.index.len() >= self.capacity || self.bytes + cost > self.budget {
            self.evict();
        }
        let slot = Slot {
            key: key.into(),
            glyphs: glyphs.into(),
            referenced: false,
        };
        let i = match self.free.pop() {
            Some(i) => i,
            None => {
                self.slots.push(None);
                self.slots.len() - 1
            }
        };
        self.bytes += cost;
        self.index.insert(key.into(), i);
        self.slots[i] = Some(slot);
    }

    /// Empties slot `i`, which holds a run.
    fn remove(&mut self, i: usize) {
        if let Some(slot) = self.slots[i].take() {
            self.bytes -= slot.bytes();
            self.index.remove(&slot.key);
            self.free.push(i);
        }
    }

    /// Evicts the first unreferenced run after the hand, clearing references on the way.
    /// Only called while a run is cached.
    fn evict(&mut self) {
        loop {
            let i = self.hand;
            self.hand = (self.hand + 1) % self.slots.len();
            match self.slots[i].as_mut() {
                Some(slot) if slot.referenced => slot.referenced = false,
                Some(_) => {
                    self.remove(i);
                    return;
                }
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FontId, GlyphFlags, GlyphKey};

    const FG: [u8; 4] = [200, 200, 200, 255];
    const BUDGET: usize = 1 << 20;
    const AB: [char; 2] = ['a', 'b'];

    fn glyphs(n: u32) -> Vec<ShapedGlyph> {
        let key = GlyphKey {
            font: FontId(0),
            glyph: n,
            flags: GlyphFlags::empty(),
            constraint: 0,
        };
        vec![ShapedGlyph {
            cell: 0,
            key,
            dx: 0,
            dy: 0,
        }]
    }

    fn cell(c: char) -> CellInput<'static> {
        CellInput {
            c,
            extra: None,
            kind: CellKind::Narrow,
            style: FontStyle::Regular,
            fg: FG,
            is_cursor: false,
        }
    }

    #[test]
    fn never_holds_more_than_its_capacity() {
        let mut cache = RunCache::new(8, BUDGET);
        for i in 0..100u32 {
            cache.insert(&[i], &glyphs(i));
            assert!(cache.len() <= 8);
        }
        assert_eq!(cache.len(), 8);
        assert!(cache.get(&[99]).is_some());
        assert!(cache.get(&[0]).is_none());
    }

    #[test]
    fn a_referenced_entry_gets_a_second_chance() {
        let mut cache = RunCache::new(2, BUDGET);
        cache.insert(&[1], &glyphs(1));
        cache.insert(&[2], &glyphs(2));
        assert!(cache.get(&[1]).is_some());
        cache.insert(&[3], &glyphs(3));
        assert!(cache.get(&[1]).is_some(), "referenced since its insertion");
        assert!(
            cache.get(&[2]).is_none(),
            "the unreferenced entry goes first"
        );
        assert_eq!(cache.get(&[3]), Some(&glyphs(3)[..]));
    }

    #[test]
    fn keys_compare_exactly() {
        let mut cache = RunCache::new(4, BUDGET);
        cache.insert(&[1, 2, 3], &glyphs(1));
        cache.insert(&[1, 2, 4], &glyphs(2));
        assert_eq!(cache.get(&[1, 2, 3]), Some(&glyphs(1)[..]));
        assert_eq!(cache.get(&[1, 2, 4]), Some(&glyphs(2)[..]));
        assert!(cache.get(&[1, 2]).is_none());
    }

    #[test]
    fn reinserting_a_key_replaces_its_value() {
        let mut cache = RunCache::new(4, BUDGET);
        cache.insert(&[7], &glyphs(1));
        cache.insert(&[7], &glyphs(2));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&[7]), Some(&glyphs(2)[..]));
    }

    #[test]
    fn zero_capacity_caches_nothing() {
        let mut cache = RunCache::new(0, BUDGET);
        cache.insert(&[1], &glyphs(1));
        assert!(cache.get(&[1]).is_none());
    }

    #[test]
    fn run_keys_separate_cells_kinds_and_settings() {
        let key = |style, features, cells: &[CellInput<'_>]| {
            let mut out = vec![42];
            run_key(style, features, cells, &mut out);
            out
        };
        let two_cells = key(
            FontStyle::Regular,
            FeatureSetId::DEFAULT,
            &[cell('a'), cell('b')],
        );
        let grapheme = key(
            FontStyle::Regular,
            FeatureSetId::DEFAULT,
            &[CellInput {
                extra: Some(&AB[..]),
                ..cell('a')
            }],
        );
        assert_ne!(two_cells, grapheme);
        assert_ne!(
            two_cells,
            key(
                FontStyle::Bold,
                FeatureSetId::DEFAULT,
                &[cell('a'), cell('b')]
            )
        );
        assert_ne!(
            two_cells,
            key(FontStyle::Regular, FeatureSetId(1), &[cell('a'), cell('b')])
        );
        let spacer = CellInput {
            kind: CellKind::Spacer,
            ..cell('\0')
        };
        let wide = key(
            FontStyle::Regular,
            FeatureSetId::DEFAULT,
            &[
                CellInput {
                    kind: CellKind::Wide,
                    ..cell('a')
                },
                spacer,
            ],
        );
        assert_ne!(
            wide,
            key(
                FontStyle::Regular,
                FeatureSetId::DEFAULT,
                &[cell('a'), spacer]
            )
        );
        assert_eq!(
            key(FontStyle::Regular, FeatureSetId::DEFAULT, &[cell('\0')]),
            key(FontStyle::Regular, FeatureSetId::DEFAULT, &[cell(' ')]),
            "NUL shapes as a space"
        );
    }

    #[test]
    fn a_long_combining_mark_run_is_not_cached() {
        let marks = vec!['\u{0301}'; 20_000];
        let zalgo = CellInput {
            extra: Some(&marks[..]),
            ..cell('a')
        };
        let mut key = Vec::new();
        run_key(
            FontStyle::Regular,
            FeatureSetId::DEFAULT,
            &[zalgo],
            &mut key,
        );
        let shaped: Vec<ShapedGlyph> = (0..20_001).flat_map(glyphs).collect();
        let mut cache = RunCache::new(8, BUDGET);
        cache.insert(&[1], &glyphs(1));
        cache.insert(&key, &shaped);
        assert!(cache.get(&key).is_none(), "a run over the share is cached");
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), entry_bytes(1, 1));
    }

    #[test]
    fn the_byte_budget_evicts_before_the_count_does() {
        // Runs of 100 glyphs, each under the per-run share, a hundred times over the budget.
        let budget = 64 * entry_bytes(100, 100);
        let mut cache = RunCache::new(10_000, budget);
        for i in 0..6_400u32 {
            let key: Vec<u32> = (0..100).map(|k| i * 100 + k).collect();
            let shaped: Vec<ShapedGlyph> = (0..100).flat_map(glyphs).collect();
            cache.insert(&key, &shaped);
            assert!(cache.bytes() <= budget, "{} over {budget}", cache.bytes());
        }
        assert_eq!(cache.len(), 64);
        let last: Vec<u32> = (0..100).map(|k| 6_399 * 100 + k).collect();
        assert!(cache.get(&last).is_some(), "the newest run is kept");
    }

    #[test]
    fn replacing_a_value_keeps_the_byte_count_exact() {
        let mut cache = RunCache::new(4, BUDGET);
        cache.insert(&[7], &glyphs(1));
        let two: Vec<ShapedGlyph> = (0..2).flat_map(glyphs).collect();
        cache.insert(&[7], &two);
        assert_eq!(cache.bytes(), entry_bytes(1, 2));
        cache.insert(&[8], &glyphs(1));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.bytes(), entry_bytes(1, 2) + entry_bytes(1, 1));
    }
}
