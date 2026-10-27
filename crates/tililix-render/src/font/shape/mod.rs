//! Run segmentation, Pango itemize + shape, anchoring of glyphs to cells, and the run cache.

use crate::font::features::FeatureSet;
use crate::font::fonts::{FaceSet, FontTable};
use crate::types::{FontId, FontStyle, GlyphFlags, GlyphKey};

mod anchor;
mod cache;
mod pango_run;
mod segment;

use cache::{run_key, RunCache};
use pango_run::{shape_run, RunScratch};
use segment::{segment, Run, RunKind};

/// Runs also break at blank cells. Off unless measurement shows a hit-rate gain.
pub const BREAK_AT_BLANKS: bool = false;
/// Bound on run-cache entries per registry entry.
pub const RUN_CACHE_CAPACITY: usize = 2048;
/// Bound on run-cache heap bytes (keys and glyphs) per registry entry.
pub const RUN_CACHE_BYTES: usize = 8 << 20;

/// Longest row shaped: `ShapedGlyph::cell` is a `u16`, and no terminal is wider.
const MAX_ROW_CELLS: usize = u16::MAX as usize;

/// How a cell takes part in shaping: one column, the first of two, or the second column of
/// a wide cell (skipped, keeps its column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Narrow,
    Wide,
    Spacer,
}

/// One viewport cell after colour resolution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellInput<'a> {
    /// Primary scalar; '\0' or ' ' shapes as a space. Ignored for spacers.
    pub c: char,
    /// Full grapheme when present, `c` first.
    pub extra: Option<&'a [char]>,
    pub kind: CellKind,
    pub style: FontStyle,
    /// Final straight-sRGB fg after inverse, dim, unfocused effects and reverse screen;
    /// any change breaks the run.
    pub fg: [u8; 4],
    /// The cursor's cell, whatever the blink phase or visibility: its own run.
    pub is_cursor: bool,
}

/// A positioned glyph of a row. `cell` = column it is anchored to; `dx` = device px from
/// that cell's left edge (the advance accumulator resets at every cell); `dy` = device px
/// from the baseline. A ligature is one inked glyph on the cell its font puts it on (first
/// cell for Cascadia Code, last for Fira Code); its ink may extend left or right. Glyphs
/// without ink are not emitted. Sprites: `key.font == FontId::SPRITE`, `key.glyph` =
/// codepoint, dx = dy = 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapedGlyph {
    pub cell: u16,
    pub key: GlyphKey,
    pub dx: i16,
    pub dy: i16,
}

/// Run-cache lookups since the last `take_stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShapeStats {
    pub hits: u32,
    pub misses: u32,
}

/// Run segmentation, itemize + shape, anchoring and the run cache (keyed by feature-set id;
/// values relative to the run start, flags included). One per registry entry.
pub struct Shaper {
    break_at_blanks: bool,
    runs: Vec<Run>,
    scratch: RunScratch,
    cache: RunCache,
    /// Key of the run being looked up; reused so a hit allocates nothing.
    key: Vec<u32>,
    /// Glyphs of a missed run, relative to its start, before they enter the cache.
    shaped: Vec<ShapedGlyph>,
    stats: ShapeStats,
}

impl Shaper {
    /// An empty run cache.
    pub fn new() -> Self {
        Self {
            break_at_blanks: BREAK_AT_BLANKS,
            runs: Vec::new(),
            scratch: RunScratch::default(),
            cache: RunCache::new(RUN_CACHE_CAPACITY, RUN_CACHE_BYTES),
            key: Vec::new(),
            shaped: Vec::new(),
            stats: ShapeStats::default(),
        }
    }

    /// Test hook for the blank-cell run break.
    pub fn set_break_at_blanks(&mut self, on: bool) {
        self.break_at_blanks = on;
    }

    /// Appends the row's glyphs to `out` in column order; work bounded by `cells.len()`.
    pub fn shape_row(
        &mut self,
        ctx: &pango::Context,
        fonts: &mut FontTable,
        faces: &FaceSet,
        features: &FeatureSet,
        cells: &[CellInput<'_>],
        out: &mut Vec<ShapedGlyph>,
    ) {
        let cells = &cells[..cells.len().min(MAX_ROW_CELLS)];
        segment(cells, self.break_at_blanks, &mut self.runs);
        for run in &self.runs {
            let base = u16::try_from(run.start).expect("rows are capped at u16::MAX cells");
            let run_cells = &cells[run.start..run.end];
            let Some(first) = run_cells.first() else {
                continue;
            };
            if run.kind == RunKind::Sprite {
                out.push(sprite_glyph(base, first));
                continue;
            }
            run_key(first.style, features.id(), run_cells, &mut self.key);
            if let Some(hit) = self.cache.get(&self.key) {
                self.stats.hits = self.stats.hits.saturating_add(1);
                out.extend(hit.iter().map(|g| at_column(*g, base)));
                continue;
            }
            self.stats.misses = self.stats.misses.saturating_add(1);
            self.shaped.clear();
            shape_run(
                ctx,
                fonts,
                faces,
                features,
                run_cells,
                &mut self.scratch,
                &mut self.shaped,
            );
            out.extend(self.shaped.iter().map(|g| at_column(*g, base)));
            self.cache.insert(&self.key, &self.shaped);
        }
    }

    /// Hits and misses since the last call (one per text run), which resets them.
    pub fn take_stats(&mut self) -> ShapeStats {
        std::mem::take(&mut self.stats)
    }
}

/// A run-relative glyph moved to the run's column.
fn at_column(glyph: ShapedGlyph, base: u16) -> ShapedGlyph {
    ShapedGlyph {
        cell: glyph.cell.saturating_add(base),
        ..glyph
    }
}

/// A sprite cell's glyph: the codepoint under `FontId::SPRITE`, drawn from the cell origin.
fn sprite_glyph(cell: u16, input: &CellInput<'_>) -> ShapedGlyph {
    let flags = if input.kind == CellKind::Wide {
        GlyphFlags::WIDE
    } else {
        GlyphFlags::empty()
    };
    ShapedGlyph {
        cell,
        key: GlyphKey {
            font: FontId::SPRITE,
            glyph: u32::from(input.c),
            flags,
            constraint: 0,
        },
        dx: 0,
        dy: 0,
    }
}

/// What Pango is given for a cell scalar: a never-written cell (NUL) shapes as a space.
fn shaped_char(c: char) -> char {
    if c == '\0' {
        ' '
    } else {
        c
    }
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new()
    }
}
