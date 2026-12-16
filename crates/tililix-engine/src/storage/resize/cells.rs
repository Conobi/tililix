//! Stored text and runs back into grid cells.

use crate::storage::block::LineFlags;
use crate::storage::cell::{Cell, CellFlags, Content, Semantic, Wide};
use crate::storage::freeze::FrozenLine;
use crate::storage::grid::{RowFlags, RowPrompt};
use crate::storage::style::{LinkId, Style, StyleId};
use crate::storage::tables::Tables;
use crate::storage::wrap::CLUSTER_LIMITS;
use crate::unicode::{clusters, WidthMode};

/// The flags of the first row a stored line stands for: OSC 133 mark, Kitty placeholder,
/// legacy width and no-reflow. The wrap flags come from the placement, not from here.
pub(crate) fn row_flags_of(flags: LineFlags) -> RowFlags {
    let prompt = match flags.prompt() {
        1 => RowPrompt::Prompt,
        2 => RowPrompt::Continuation,
        _ => RowPrompt::None,
    };
    RowFlags::EMPTY
        .with_semantic_prompt(prompt)
        .with_kitty_placeholder(flags.has(LineFlags::KITTY_PLACEHOLDER))
        .with_legacy_width(flags.has(LineFlags::LEGACY_WIDTH))
        .with_no_reflow(flags.has(LineFlags::NO_REFLOW))
}

/// Cells of one stored line: one per cluster, a wide cluster as `Wide` plus its spacer tail.
/// Spaces come back as written spaces and `PROTECTED` is not stored, so both are lost. Styles,
/// links and OSC 133 marks are interned again in `tables`; a cluster the pool refuses degrades
/// to its first scalar. The up-front reserve is bounded by the text, never by the stored
/// `cells` count; `None` when a reserve fails.
pub fn cells_of_line(line: &FrozenLine, tables: &mut Tables) -> Option<Vec<Cell>> {
    let mode = if line.flags.bits() & LineFlags::LEGACY_WIDTH.bits() != 0 {
        WidthMode::Legacy
    } else {
        WidthMode::Grapheme
    };
    let cap = usize::try_from(line.cells)
        .ok()?
        .min(line.text.len().saturating_mul(2));
    let mut cells: Vec<Cell> = Vec::new();
    cells.try_reserve_exact(cap).ok()?;
    let mut runs = line.runs.iter().peekable();
    let (mut style, mut mark) = (StyleId::DEFAULT, Semantic::None);
    let mut at = 0_u32;
    for (text, w) in clusters(&line.text, mode, CLUSTER_LIMITS) {
        while let Some(r) = runs.next_if(|r| r.start <= at) {
            let link = r
                .link
                .as_ref()
                .and_then(|l| tables.intern_link(l.id.as_deref(), &l.uri))
                .unwrap_or(LinkId::NONE);
            style = tables.intern_style(Style { link, ..r.style });
            mark = r.semantic;
        }
        let first = text.chars().next().unwrap_or(' ');
        let content = if text.chars().nth(1).is_none() {
            Content::scalar(first)
        } else {
            tables
                .intern_cluster(text)
                .and_then(Content::cluster)
                .unwrap_or(Content::scalar(first))
        };
        let wide = w >= 2;
        cells.try_reserve(2).ok()?;
        let kind = if wide { Wide::Wide } else { Wide::Narrow };
        cells.push(Cell::new(content, style, CellFlags::new(kind, mark, false)));
        at = at.saturating_add(1);
        if wide {
            cells.push(Cell::spacer_tail(style));
            at = at.saturating_add(1);
        }
    }
    Some(cells)
}
