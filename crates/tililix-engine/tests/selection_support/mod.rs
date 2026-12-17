//! A pane for the selection tests: the byte-level engine rig, the widget's block cache and the
//! selection it holds, with the helpers a widget would have.
#![allow(dead_code)]

use tililix_engine::engine::rig::Rig;
use tililix_engine::readers::selection::{Granularity, Hit, Selection, SelectionError, Synced};
use tililix_engine::storage::{
    BlockCache, FreezeLimits, HistoryBudget, LineId, LineResume, Pos, ReadLimits, Screen,
    ScreenKey, DEFAULT_CACHE_BYTES,
};

pub const READ: ReadLimits = ReadLimits {
    max_lines: 1 << 20,
    max_bytes: 1 << 24,
    max_blocks_decoded: 1024,
};

pub struct Pane {
    pub rig: Rig,
    pub cache: BlockCache,
    pub sel: Option<Selection>,
}

impl Pane {
    pub fn new(rows: u16, cols: u16) -> Pane {
        Pane {
            rig: Rig::new(rows, cols),
            cache: BlockCache::new(DEFAULT_CACHE_BYTES),
            sel: None,
        }
    }

    /// Small raw blocks so a few lines seal: a read of old text decodes through the cache.
    pub fn small_blocks(mut self) -> Pane {
        let s = self.rig.screens_mut().get_mut(ScreenKey::Primary);
        let l = FreezeLimits {
            seal_lines: 8,
            compress_at_seal: false,
            batch_rows: 4,
            ..*s.frozen().limits()
        };
        s.frozen_mut().set_limits(l);
        self
    }

    /// The fork canaries' terminal: history `A B C 1` above live rows `2 3 4 5 6`, 5x20.
    pub fn history() -> Pane {
        let mut p = Pane::new(5, 20);
        p.feed("A\r\nB\r\nC\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6");
        p.settle();
        assert_eq!(p.screen().history_state().lines, 4, "four stored lines");
        p
    }

    pub fn feed(&mut self, text: &str) {
        self.rig.feed(text.as_bytes());
    }

    /// `n` more lines `{prefix}{i}`, each after a CR LF, so the cursor line always scrolls.
    pub fn lines(&mut self, n: usize, prefix: &str) {
        for i in 0..n {
            self.feed(&format!("\r\n{prefix}{i}"));
        }
    }

    pub fn settle(&mut self) {
        self.rig.screens_mut().settle();
    }

    pub fn budget_lines(&mut self, n: u64) {
        let b = HistoryBudget::new(Some(n), 1 << 30, 1 << 20).expect("a budget");
        self.rig
            .screens_mut()
            .get_mut(ScreenKey::Primary)
            .set_history_budget(b);
    }

    pub fn active(&self) -> ScreenKey {
        self.rig.screens().active_key()
    }

    pub fn screen(&self) -> &Screen {
        self.rig.screens().get(self.active())
    }

    pub fn first_line(&self) -> LineId {
        self.screen().history_state().first_line
    }

    /// Position of the cell (`row`, `col`) of the live grid.
    pub fn cell(&self, row: u16, col: u16) -> Pos {
        self.screen().pos_of_cell(row, col).expect("a cell")
    }

    /// Start of the `k`th kept stored line, offset `off`.
    pub fn stored(&self, k: u64, off: u32) -> Pos {
        Pos {
            line: self.first_line().saturating_add(k),
            off,
        }
    }

    /// A click on live cell (`row`, `col`) of the frame the user sees now.
    pub fn hit(&self, row: u16, col: u16) -> Hit {
        let s = self.screen();
        Hit::new(
            usize::from(row),
            usize::from(col),
            s.row_uid(row),
            self.cell(row, col),
            s.live_epoch(),
        )
    }

    /// A click on a frozen row of the frame: no row identity, a stored position.
    pub fn stored_hit(&self, k: u64, off: u32) -> Hit {
        Hit::new(0, 0, None, self.stored(k, off), self.screen().live_epoch())
    }

    /// What the widget does on a press: `start`, then release the old selection; a refused
    /// `start` keeps the old one.
    pub fn press(&mut self, hit: Hit, g: Granularity) -> Result<(), SelectionError> {
        let key = self.active();
        let new = Selection::start(self.rig.screens_mut(), key, hit, g, &mut self.cache)?;
        if let Some(old) = self.sel.replace(new) {
            old.release(self.rig.screens_mut());
        }
        Ok(())
    }

    pub fn span(&self) -> Option<(Pos, Pos)> {
        self.sel.as_ref().and_then(Selection::span)
    }

    /// The text of the span as the copy reader gives it; `None` without a span or on an error.
    pub fn text(&mut self) -> Option<String> {
        let (a, b) = self.span()?;
        let key = self.sel.as_ref()?.screen();
        let set = self.rig.screens();
        let lines = set.get(key).lines(set.tables()).ok()?;
        let mut out = String::new();
        lines
            .read_cells(
                a,
                b,
                &READ,
                LineResume::default(),
                &mut self.cache,
                &mut out,
            )
            .ok()?;
        Some(out)
    }

    /// Anchors registered on both screens, dropped ones included.
    pub fn anchors(&self) -> usize {
        let set = self.rig.screens();
        set.get(ScreenKey::Primary).anchor_count() + set.get(ScreenKey::Alternate).anchor_count()
    }

    pub fn release(&mut self) {
        if let Some(s) = self.sel.take() {
            s.release(self.rig.screens_mut());
        }
    }
    pub fn sync(&mut self) -> Synced {
        let key = self.active();
        let sel = self.sel.as_mut().expect("a selection");
        sel.sync(self.rig.screens_mut(), key)
    }

    pub fn extend(&mut self, hit: Hit, g: Granularity) -> Result<Synced, SelectionError> {
        let sel = self.sel.as_mut().expect("a selection");
        sel.extend(self.rig.screens_mut(), hit, g, &mut self.cache)
    }
}
