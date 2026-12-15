//! The per-block memo of "rows at width W", filled by the readers.

/// How far a width scan got.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WidthState {
    /// The whole block was scanned.
    Exact {
        /// Rows the block takes at the width.
        rows: u32,
    },
    /// A scan stopped at a cluster boundary and can resume.
    Partial {
        /// Next line to scan.
        next_line: u32,
        /// Byte offset inside that line.
        byte_in_line: u32,
        /// Column inside the current row.
        col_in_row: u16,
        /// Rows counted before the stop.
        rows_so_far: u32,
    },
}

/// One remembered width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WidthEntry {
    /// The width in columns.
    pub width: u16,
    /// The state of the scan at that width.
    pub state: WidthState,
}

/// Two remembered widths, least recently used evicted.
#[derive(Clone, Copy, Default, Debug)]
pub struct WidthMemo {
    slots: [Option<WidthEntry>; 2],
    newest: usize,
}

impl WidthMemo {
    /// The state remembered for `width`; a hit becomes the most recently used.
    pub fn get(&mut self, width: u16) -> Option<WidthState> {
        let hit = self
            .slots
            .iter()
            .position(|s| s.is_some_and(|e| e.width == width))?;
        self.newest = hit;
        self.slots.get(hit).copied().flatten().map(|e| e.state)
    }

    /// Remembers `state` for `width`, replacing that width or else the older slot.
    pub fn put(&mut self, width: u16, state: WidthState) {
        let entry = Some(WidthEntry { width, state });
        let hit = self
            .slots
            .iter()
            .position(|s| s.is_some_and(|e| e.width == width));
        let slot = hit.unwrap_or(usize::from(self.newest == 0));
        if let Some(s) = self.slots.get_mut(slot) {
            *s = entry;
            self.newest = slot;
        }
    }
}
