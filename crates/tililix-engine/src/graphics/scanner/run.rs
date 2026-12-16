//! Placeholder runs: consecutive placeholder cells that show consecutive columns of one image.

use crate::graphics::scanner::diacritics::index_of;
use crate::storage::{Color, Style};

/// The base character of a placeholder cell.
pub const PLACEHOLDER: char = '\u{10EEEE}';

/// One placeholder cell: its column, the two colours that carry the ids, and its first three
/// combining marks (0 = absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceholderCell {
    /// Column in the row.
    pub col: u16,
    /// Foreground: low 24 bits of the image id.
    pub fg: Color,
    /// Underline colour: the placement id.
    pub underline: Color,
    marks: [u32; 3],
}

impl PlaceholderCell {
    /// A cell whose text after the base character is `marks` (only the first three count).
    pub fn new(col: u16, fg: Color, underline: Color, marks: &str) -> PlaceholderCell {
        let mut m = [0_u32; 3];
        for (slot, ch) in m.iter_mut().zip(marks.chars()) {
            *slot = u32::from(ch);
        }
        PlaceholderCell {
            col,
            fg,
            underline,
            marks: m,
        }
    }
}

/// The placeholder cell of a frame cell with text `text` and style `style`, or `None` when the
/// text does not start with the placeholder base.
pub fn placeholder_cell(col: u16, text: &str, style: &Style) -> Option<PlaceholderCell> {
    let mut chars = text.chars();
    (chars.next()? == PLACEHOLDER)
        .then(|| PlaceholderCell::new(col, style.fg, style.underline_color, chars.as_str()))
}

/// A finished run on one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // `image_row` and `image_col` are the image cell the run starts at
pub struct PlaceholderRun {
    pub row: u16,
    pub col: u16,
    pub len: u16,
    pub image: u32,
    pub placement: u32,
    pub image_row: u32,
    pub image_col: u32,
}

#[derive(Clone, Copy)]
struct Part {
    low: u32,
    placement: Option<u32>,
    row: Option<u32>,
    col: Option<u32>,
    high: Option<u8>,
}

fn color_id(c: Color) -> u32 {
    match c {
        Color::Default => 0,
        Color::Palette(n) => u32::from(n),
        Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
    }
}

fn number(cp: u32) -> Option<u32> {
    if cp == 0 {
        return None;
    }
    index_of(cp).map(u32::from)
}

fn parse(c: &PlaceholderCell) -> Part {
    let [m0, m1, m2] = c.marks;
    let place = color_id(c.underline);
    Part {
        low: color_id(c.fg),
        placement: (place != 0).then_some(place),
        row: number(m0),
        col: number(m1),
        high: number(m2).and_then(|h| u8::try_from(h).ok()),
    }
}

#[derive(Clone, Copy)]
struct Open {
    col: u16,
    len: u16,
    part: Part,
}

impl Open {
    /// libghostty's `canAppend`: `next` may follow this run.
    #[inline]
    fn accepts(&self, next: &Part, col: u16) -> bool {
        let run = &self.part;
        col == self.col.saturating_add(self.len)
            && run.low == next.low
            && run.placement == next.placement
            && next.row.is_none_or(|r| Some(r) == run.row)
            && next
                .col
                .is_none_or(|c| Some(c) == run.col.map(|rc| rc.saturating_add(u32::from(self.len))))
            && next.high.is_none_or(|h| Some(h) == run.high)
    }

    fn finish(self, row: u16) -> PlaceholderRun {
        let high = self.part.high.unwrap_or(0);
        PlaceholderRun {
            row,
            col: self.col,
            len: self.len,
            image: self.part.low | u32::from_be_bytes([high, 0, 0, 0]),
            placement: self.part.placement.unwrap_or(0),
            image_row: self.part.row.unwrap_or(0),
            image_col: self.part.col.unwrap_or(0),
        }
    }
}

/// Builds the runs of one row at a time, in constant memory.
#[derive(Clone, Copy, Default)]
pub struct RunScanner {
    row: u16,
    open: Option<Open>,
}

impl RunScanner {
    /// A scanner with no open run.
    pub const fn new() -> RunScanner {
        RunScanner { row: 0, open: None }
    }

    /// Begins `row`; call `end_row` first so the last run of the previous row is emitted.
    pub fn start_row(&mut self, row: u16) {
        self.row = row;
        self.open = None;
    }

    /// Feeds the next placeholder cell of the row, in column order; emits the run it closes.
    pub fn cell(&mut self, c: &PlaceholderCell, emit: &mut dyn FnMut(PlaceholderRun)) {
        let next = parse(c);
        if let Some(open) = self.open.as_mut() {
            if open.accepts(&next, c.col) {
                open.len = open.len.saturating_add(1);
                return;
            }
            emit(open.finish(self.row));
        }
        let mut part = next;
        part.row = Some(part.row.unwrap_or(0));
        part.col = Some(part.col.unwrap_or(0));
        self.open = Some(Open {
            col: c.col,
            len: 1,
            part,
        });
    }

    /// Ends the row, emitting its last run.
    pub fn end_row(&mut self, emit: &mut dyn FnMut(PlaceholderRun)) {
        if let Some(open) = self.open.take() {
            emit(open.finish(self.row));
        }
    }
}
