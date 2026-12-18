//! A wide row that adds a palette or link entry in every cell cannot push a block past the size the decoder
//! accepts: the bulk paths charge what such a row can add, and a row that does not fit goes cell by cell.

use crate::storage::block::{LineFlags, MAX_BLOCK_PAYLOAD_BYTES, PIECE_PAYLOAD_BYTES};
use crate::storage::cell::Semantic;
use crate::storage::grid::{CellAttrs, Fill, Region, RowFlags, Size};
use crate::storage::style::{Color, Style};
use crate::storage::tables::Tables;
use crate::storage::FreezeLimits;
use crate::storage::{Screen, ScreenKey, StyleId, TableBudgets};

const NONE: CellAttrs = CellAttrs::NONE;

/// A line of `fill_rows` full rows of plain ASCII followed by a last, styled row of `cells` cells made by
/// `cell`; returns the sealed lines' runs flattened and the text of the whole line.
fn stored_line(
    cols: u16,
    fill_rows: usize,
    cells: usize,
    ch: char,
    cell: impl Fn(&mut Tables, usize) -> (StyleId, Semantic),
) -> (Screen, String, Vec<crate::storage::block::StyledRun>) {
    let size = Size { rows: 4, cols };
    let mut s = Screen::new(ScreenKey::Primary, size).expect("screen");
    s.frozen_mut().set_limits(FreezeLimits {
        seal_lines: 1,
        ..FreezeLimits::default()
    });
    let mut t = Tables::new(TableBudgets::default(), 5);
    let full = Region::full(size);
    let fill = vec![b'a'; usize::from(cols)];
    for i in 0..fill_rows {
        s.grid_mut().put_ascii(0, 0, &fill, StyleId::DEFAULT, NONE);
        s.grid_mut().set_row_flags(
            0,
            RowFlags::EMPTY
                .with_wrap(true)
                .with_wrap_continuation(i > 0),
        );
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    for c in 0..cells {
        let (id, semantic) = cell(&mut t, c);
        let attrs = CellAttrs { semantic, ..NONE };
        let _ = s.grid_mut().put(0, c as u16, ch, 1, id, attrs);
    }
    s.grid_mut()
        .set_row_flags(0, RowFlags::EMPTY.with_wrap_continuation(fill_rows > 0));
    s.scroll_up(&t, full, 4, Fill::BLANK);
    s.settle(&t);
    let f = s.frozen();
    let (mut text, mut runs) = (String::new(), Vec::new());
    let mut id = f.first_line();
    while id < f.frozen_end() {
        let line = f.line(id).expect("in range").expect("a block that decodes");
        if line.cells > 0 {
            text.push_str(line.text.trim_end_matches(' '));
            runs.extend(line.runs);
        }
        id = id.saturating_add(1);
    }
    (s, text, runs)
}

fn assert_blocks_within_the_decoder_limit(s: &Screen) {
    assert!(s.frozen().blocks().count() > 0);
    for b in s.frozen().blocks() {
        assert!(
            b.raw_len() <= MAX_BLOCK_PAYLOAD_BYTES,
            "a block of {} bytes",
            b.raw_len()
        );
    }
}

/// 248 rows of 4,096 cells nearly fill the piece; the last row then adds 2,000 distinct maximum-size links.
#[test]
fn a_row_of_maximum_size_links_after_a_nearly_full_piece_keeps_every_block_decodable() {
    const CELLS: usize = 2_000;
    let uri = |i: usize| format!("{i:0>2083}");
    let (s, text, runs) = stored_line(4096, 248, CELLS, 'x', |t, c| {
        let link = t.intern_link(None, &uri(c)).expect("a link");
        (
            t.intern_style(Style {
                link,
                ..Style::default()
            }),
            Semantic::None,
        )
    });
    assert_blocks_within_the_decoder_limit(&s);
    assert_eq!(text.len(), 248 * 4096 + CELLS, "no text is lost");
    assert_eq!(runs.len(), CELLS);
    for (i, r) in runs.iter().enumerate() {
        assert_eq!(
            r.link.as_ref().map(|l| l.uri.as_str()),
            Some(uri(i).as_str())
        );
    }
}

/// Three rows of 65,535 cells nearly fill the piece; the last row adds 60,000 distinct styles of 15 bytes.
#[test]
fn a_widest_row_of_distinct_styles_after_a_nearly_full_piece_keeps_every_block_decodable() {
    const CELLS: usize = 60_000;
    let style = |c: usize| Style {
        fg: Color::Rgb((c & 255) as u8, ((c >> 8) & 255) as u8, 1),
        bg: Color::Rgb(9, 9, 9),
        underline_color: Color::Rgb(7, 7, 7),
        ..Style::default()
    };
    let (s, text, runs) = stored_line(65_535, 3, CELLS, '\u{1D400}', |t, c| {
        (t.intern_style(style(c)), Semantic::None)
    });
    assert_blocks_within_the_decoder_limit(&s);
    assert_eq!(text.chars().count(), 3 * 65_535 + CELLS, "no text is lost");
    assert_eq!(runs.len(), CELLS);
    assert!(runs.iter().enumerate().all(|(c, r)| r.style == style(c)));
    let _ = (PIECE_PAYLOAD_BYTES, LineFlags::CONTINUES);
}

/// The most one block holds: 64 KiB of closed lines and a piece held to 1 MiB.
const BLOCK_BOUND: usize = 65_536 + PIECE_PAYLOAD_BYTES + 15;

/// A palette entry is keyed on style, link and mark, so one style adds up to four entries. Seven rows of
/// 65,535 cells nearly fill the piece; the last row has 30,000 cells on 7,500 live styles, each with the four
/// marks, so the tables hold a quarter as many styles as the row adds entries.
#[test]
fn a_widest_row_whose_cells_differ_by_mark_stays_within_the_block_bound() {
    const CELLS: usize = 30_000;
    let style = |c: usize| Style {
        fg: Color::Rgb((c & 255) as u8, ((c >> 8) & 255) as u8, 1),
        bg: Color::Rgb(9, 9, 9),
        underline_color: Color::Rgb(7, 7, 7),
        ..Style::default()
    };
    let mark = |c: usize| match c % 4 {
        0 => Semantic::None,
        1 => Semantic::Prompt,
        2 => Semantic::Input,
        _ => Semantic::Output,
    };
    let (s, text, runs) = stored_line(65_535, 7, CELLS, '\u{1D400}', |t, c| {
        (t.intern_style(style(c / 4)), mark(c))
    });
    assert_blocks_within_the_decoder_limit(&s);
    for b in s.frozen().blocks() {
        assert!(
            b.raw_len() <= BLOCK_BOUND,
            "a block of {} bytes passes the stated bound of {BLOCK_BOUND}",
            b.raw_len()
        );
    }
    assert_eq!(text.chars().count(), 7 * 65_535 + CELLS, "no text is lost");
    assert_eq!(runs.len(), CELLS);
    assert!(runs
        .iter()
        .enumerate()
        .all(|(c, r)| r.style == style(c / 4) && r.semantic == mark(c)));
}
