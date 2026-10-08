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

/// Holds at most `capacity` runs; a full cache evicts the first unreferenced slot after the hand.
pub(super) struct RunCache {
    capacity: usize,
    index: HashMap<Box<[u32]>, usize>,
    slots: Vec<Slot>,
    hand: usize,
}

impl RunCache {
    /// An empty cache; a zero capacity caches nothing.
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            index: HashMap::with_capacity(capacity),
            slots: Vec::with_capacity(capacity),
            hand: 0,
        }
    }

    /// Number of cached runs; never above the capacity. Only the bound tests read it.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    /// The run's glyphs; a hit marks the slot referenced.
    pub(super) fn get(&mut self, key: &[u32]) -> Option<&[ShapedGlyph]> {
        let &i = self.index.get(key)?;
        let slot = &mut self.slots[i];
        slot.referenced = true;
        Some(&slot.glyphs)
    }

    /// Stores a run, replacing the value of an equal key or evicting one slot when full.
    pub(super) fn insert(&mut self, key: &[u32], glyphs: &[ShapedGlyph]) {
        if self.capacity == 0 {
            return;
        }
        if let Some(&i) = self.index.get(key) {
            self.slots[i].glyphs = glyphs.into();
            return;
        }
        let slot = Slot {
            key: key.into(),
            glyphs: glyphs.into(),
            referenced: false,
        };
        if self.slots.len() < self.capacity {
            self.index.insert(key.into(), self.slots.len());
            self.slots.push(slot);
            return;
        }
        while self.slots[self.hand].referenced {
            self.slots[self.hand].referenced = false;
            self.hand = (self.hand + 1) % self.capacity;
        }
        let victim = std::mem::replace(&mut self.slots[self.hand], slot);
        self.index.remove(&victim.key);
        self.index.insert(key.into(), self.hand);
        self.hand = (self.hand + 1) % self.capacity;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FontId, GlyphFlags, GlyphKey};

    const FG: [u8; 4] = [200, 200, 200, 255];
    const AB: [char; 2] = ['a', 'b'];

    fn glyphs(n: u32) -> Vec<ShapedGlyph> {
        let key = GlyphKey {
            font: FontId(0),
            glyph: n,
            flags: GlyphFlags::empty(),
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
        let mut cache = RunCache::new(8);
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
        let mut cache = RunCache::new(2);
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
        let mut cache = RunCache::new(4);
        cache.insert(&[1, 2, 3], &glyphs(1));
        cache.insert(&[1, 2, 4], &glyphs(2));
        assert_eq!(cache.get(&[1, 2, 3]), Some(&glyphs(1)[..]));
        assert_eq!(cache.get(&[1, 2, 4]), Some(&glyphs(2)[..]));
        assert!(cache.get(&[1, 2]).is_none());
    }

    #[test]
    fn reinserting_a_key_replaces_its_value() {
        let mut cache = RunCache::new(4);
        cache.insert(&[7], &glyphs(1));
        cache.insert(&[7], &glyphs(2));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&[7]), Some(&glyphs(2)[..]));
    }

    #[test]
    fn zero_capacity_caches_nothing() {
        let mut cache = RunCache::new(0);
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
}
