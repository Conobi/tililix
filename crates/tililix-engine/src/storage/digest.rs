//! Hashes of what the readers answer, for the reference recordings of the conformance harness.
//!
//! One fixed-key folded-multiply hash over words, folded over checkpoints by the caller.

use super::hash::{fold, K1, K2, STEP};
use super::{Cell, ScreenKey};
use crate::engine::Engine;

/// The engine's folded-multiply hash with a fixed key, as a running value.
#[derive(Clone, Copy, Debug)]
pub struct Digest(u64);

impl Default for Digest {
    fn default() -> Digest {
        Digest(0x5449_4c49_4c49_5821)
    }
}

impl Digest {
    /// Folds one word in.
    pub fn word(&mut self, v: u64) {
        self.0 = fold(self.0 ^ v, K1).wrapping_add(STEP);
    }

    /// Folds a byte string in; the length is part of the hash.
    pub fn bytes(&mut self, b: &[u8]) {
        self.word(u64::try_from(b.len()).unwrap_or(u64::MAX));
        for chunk in b.chunks(8) {
            let mut w = [0_u8; 8];
            for (dst, src) in w.iter_mut().zip(chunk) {
                *dst = *src;
            }
            self.word(u64::from_le_bytes(w));
        }
    }

    /// Folds a cell in as three words (content, style id, flags), so no field can overlap another.
    pub fn cell(&mut self, c: &Cell) {
        self.word(u64::from(c.content().bits()));
        self.word(u64::from(c.style().get()));
        self.word(u64::from(c.flags().bits()));
    }

    /// The hash so far.
    pub fn value(self) -> u64 {
        fold(self.0, K2)
    }
}

/// Folds the live rows of both screens (cells, reader flags, extent), their pending rows and the cursor.
pub fn live_rows(engine: &Engine, d: &mut Digest) {
    for key in [ScreenKey::Primary, ScreenKey::Alternate] {
        let screen = engine.screens().get(key);
        let grid = screen.grid();
        d.word(u64::from(grid.rows()).wrapping_shl(16) | u64::from(grid.cols()));
        for r in 0..grid.rows() {
            grid.row_cells(r).iter().for_each(|c| d.cell(c));
            d.word(u64::from(grid.row_flags(r).bits()));
            d.word(u64::from(grid.row_extent(r)));
        }
        d.word(u64::try_from(screen.pending_len()).unwrap_or(u64::MAX));
        for i in 0..screen.pending_len() {
            if let Some(row) = screen.pending_row(i) {
                row.cells.iter().for_each(|c| d.cell(c));
                d.word(u64::from(row.flags.host_view().bits()));
            }
        }
    }
    let c = engine.cursor();
    d.word(
        u64::from(c.row).wrapping_shl(32)
            | u64::from(c.col).wrapping_shl(8)
            | u64::from(c.pending_wrap),
    );
    d.word(u64::from(engine.active_screen() == ScreenKey::Alternate));
}

/// Folds the primary screen's frozen history after settling it: every stored line (id, text, cell count,
/// flags, styled runs) and the open line.
pub fn history(engine: &mut Engine, d: &mut Digest) {
    engine.screens_mut().settle();
    let frozen = engine.screens().get(ScreenKey::Primary).frozen();
    let end = frozen.frozen_end();
    let mut id = frozen.first_line();
    while id < end {
        d.bytes(format!("{:?}", frozen.line(id)).as_bytes());
        id = id.saturating_add(1);
    }
    d.bytes(format!("{:?}", frozen.open_line()).as_bytes());
}

/// Bytes of the primary history (sealed blocks plus the text of closed lines still in the tail) and the
/// freezer's counters, rendered; reported, never hashed.
pub fn history_size(engine: &mut Engine) -> (u64, String) {
    engine.screens_mut().settle();
    let frozen = engine.screens().get(ScreenKey::Primary).frozen();
    (
        frozen
            .stored_bytes()
            .saturating_add(frozen.tail_text_bytes()),
        format!("{:?}", frozen.counters()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{DrainBudget, Effects};
    use crate::engine::EngineConfig;
    use crate::storage::Size;

    fn engine() -> (Engine, Effects) {
        let cfg = EngineConfig::new(Size { rows: 4, cols: 8 }, std::num::NonZeroU64::MIN);
        (
            Engine::with_config(cfg).expect("engine"),
            Effects::new(DrainBudget::DEFAULT),
        )
    }

    fn after(bytes: &[u8]) -> (u64, u64) {
        let (mut e, mut fx) = engine();
        e.feed(bytes, &mut fx);
        let (mut rows, mut hist) = (Digest::default(), Digest::default());
        live_rows(&e, &mut rows);
        history(&mut e, &mut hist);
        (rows.value(), hist.value())
    }

    #[test]
    fn the_digest_follows_cells_flags_and_cursor_and_is_repeatable() {
        let (a, _) = after(b"hello\r\nworld");
        assert_eq!(a, after(b"hello\r\nworld").0, "repeatable");
        assert_ne!(a, after(b"hellp\r\nworld").0, "a cell");
        assert_ne!(a, after(b"hello\r\nworld\x1b[A").0, "the cursor");
        assert_ne!(
            after(b"abcdefghij").0,
            after(b"abcdefgh\x1b[1;1Hij").0,
            "a wrap flag and the cells"
        );
    }

    #[test]
    fn the_history_hash_follows_scrolled_out_lines() {
        let many: Vec<u8> = (0..20)
            .flat_map(|i| format!("line {i}\r\n").into_bytes())
            .collect();
        let (_, h) = after(&many);
        let other: Vec<u8> = (0..20)
            .flat_map(|i| format!("lime {i}\r\n").into_bytes())
            .collect();
        assert_ne!(h, after(&other).1);
        assert_ne!(h, Digest::default().value(), "history was recorded");
    }
}
