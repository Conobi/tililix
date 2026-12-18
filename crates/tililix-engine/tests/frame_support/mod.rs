//! A small engine fixture for the frame tests: both screens, the shared tables and the side
//! state a host would pass, plus a stream of operations and the ground truth read straight from
//! the grid (code that does not run in the frame).
#![allow(dead_code)]

use tililix_engine::parser::Rgb;
use tililix_engine::readers::frame::{
    CaptureReport, Colours, CursorCell, CursorView, Frame, FrameInputs, FrameModes, RowId,
    SideState, ViewRequest,
};
use tililix_engine::storage::{
    Cell, CellAttrs, Color, Fill, Region, RowFlags, RowKey, RowUid, Screen, ScreenKey, ScreenSet,
    Size, Style, StyleId, TableBudgets,
};

pub const D: StyleId = StyleId::DEFAULT;
pub const NONE: CellAttrs = CellAttrs::NONE;

/// The engine side of a capture: the screens, the tables and the side state the host passes.
pub struct Rig {
    pub set: ScreenSet,
    pub size: Size,
    pub cursor: CursorView,
    pub colours: Colours,
    pub modes: FrameModes,
    pub cell_px: (u32, u32),
}

impl Rig {
    pub fn new(rows: u16, cols: u16) -> Rig {
        let size = Size { rows, cols };
        Rig {
            set: ScreenSet::new(size, TableBudgets::default(), 7).unwrap(),
            size,
            cursor: CursorView::default(),
            colours: Colours::default(),
            modes: FrameModes::default(),
            cell_px: (8, 16),
        }
    }

    /// What `Engine::frame_inputs` will hand out: split borrows of the active screen.
    pub fn inputs(&mut self) -> FrameInputs<'_> {
        let side = SideState {
            cursor: self.cursor,
            colours: &self.colours,
            modes: self.modes,
            cell_px: self.cell_px,
        };
        let (screen, tables) = self.set.split_active();
        FrameInputs::new(screen, tables, side)
    }

    /// `begin` and `complete` in one call, the way the draw path will.
    pub fn capture(&mut self, frame: &mut Frame) -> CaptureReport {
        let request = ViewRequest::follow(self.size.rows);
        frame.begin(self.inputs(), request).unwrap().complete()
    }

    pub fn screen(&mut self) -> &mut Screen {
        let key = self.set.active_key();
        self.set.get_mut(key)
    }

    /// A style that differs by foreground only; `n` picks it.
    pub fn style(&mut self, n: u8) -> StyleId {
        let style = Style {
            fg: Color::Palette(n),
            ..Style::default()
        };
        self.set.tables_mut().intern_style(style)
    }

    pub fn write(&mut self, row: u16, col: u16, text: &str) {
        let _ = self
            .screen()
            .grid_mut()
            .put_ascii(row, col, text.as_bytes(), D, NONE);
    }

    pub fn set_wrap(&mut self, row: u16, on: bool) {
        self.screen()
            .grid_mut()
            .set_row_flags(row, RowFlags::EMPTY.with_wrap(on));
    }

    /// Wraps `row` into the next one, as the printer does: `wrap` on `row`, `wrap_continuation` below.
    pub fn set_chain(&mut self, row: u16) {
        let grid = self.screen().grid_mut();
        let f = grid.row_flags(row);
        grid.set_row_flags(row, f.with_wrap(true));
        let g = grid.row_flags(row + 1);
        grid.set_row_flags(row + 1, g.with_wrap_continuation(true));
    }

    pub fn scroll_up(&mut self, n: u16) {
        let full = Region::full(self.size);
        self.scroll_up_region(full, n);
    }

    /// Scrolls the active screen's region up; the width freeze runs inside `scroll_up`.
    fn scroll_up_region(&mut self, region: Region, n: u16) {
        let (screen, tables) = self.set.split_active();
        let _ = screen.scroll_up(&*tables, region, n, Fill::BLANK);
    }

    pub fn scroll_down(&mut self, n: u16) {
        let full = Region::full(self.size);
        let _ = self.screen().scroll_down(full, n, Fill::BLANK);
    }

    pub fn insert_lines(&mut self, at: u16, n: u16) {
        let full = Region::full(self.size);
        let _ = self.screen().insert_lines(at, n, full, Fill::BLANK);
    }

    pub fn delete_lines(&mut self, at: u16, n: u16) {
        let full = Region::full(self.size);
        let _ = self.screen().delete_lines(at, n, full, Fill::BLANK);
    }

    fn region(&self, margins: bool) -> Region {
        let full = Region::full(self.size);
        if !margins {
            return full;
        }
        let left = 1_u16.min(full.right);
        Region {
            top: 1_u16.min(full.bottom),
            bottom: full.bottom,
            left,
            right: full.right.saturating_sub(1).max(left),
        }
    }

    /// The live rows as the engine holds them: cells, flags, the key from `live_keys`, the uid.
    pub fn truth(&mut self) -> Vec<RowSnap> {
        let screen = self.screen();
        let mut keys = Vec::new();
        screen.live_keys(&mut keys);
        (0..screen.size().rows)
            .map(|r| {
                let live = screen.grid().live_row(r).unwrap();
                RowSnap {
                    cells: live.cells.to_vec(),
                    flags: live.flags.host_view(),
                    key: keys.get(usize::from(r)).copied(),
                    uid: Some(live.uid),
                }
            })
            .collect()
    }

    pub fn apply(&mut self, op: &Op) {
        let size = self.size;
        match *op {
            Op::Ascii {
                row,
                col,
                len,
                style,
            } => {
                let id = if style == 0 { D } else { self.style(style) };
                let text = b"abcdefghijklmnopqrstuvwxyz";
                let len = usize::from(len).min(text.len());
                let _ = self
                    .screen()
                    .grid_mut()
                    .put_ascii(row, col, &text[..len], id, NONE);
            }
            Op::Wide { row, col } => {
                let _ = self.screen().grid_mut().put(row, col, '日', 2, D, NONE);
            }
            Op::EraseCells { row, from, len } => {
                self.screen().grid_mut().erase_cells(
                    row,
                    from..from.saturating_add(len),
                    Fill::BLANK,
                );
            }
            Op::EraseRows { row, len } => {
                self.screen()
                    .grid_mut()
                    .erase_rows(row..row.saturating_add(len), Fill::BLANK);
            }
            Op::ScrollUp { n, margins } => {
                let region = self.region(margins);
                self.scroll_up_region(region, n);
            }
            Op::ScrollDown { n, margins } => {
                let region = self.region(margins);
                let _ = self.screen().scroll_down(region, n, Fill::BLANK);
            }
            Op::InsertLines { at, n } => self.insert_lines(at, n),
            Op::DeleteLines { at, n } => self.delete_lines(at, n),
            Op::InsertCells { row, col, n } => {
                let right = size.cols.saturating_sub(1);
                self.screen()
                    .grid_mut()
                    .insert_cells(row, col, n, right, Fill::BLANK);
            }
            Op::DeleteCells { row, col, n } => {
                let right = size.cols.saturating_sub(1);
                self.screen()
                    .grid_mut()
                    .delete_cells(row, col, n, right, Fill::BLANK);
            }
            Op::Wrap { row, on } => self.set_wrap(row, on),
            Op::Switch => {
                let to = match self.set.active_key() {
                    ScreenKey::Primary => ScreenKey::Alternate,
                    ScreenKey::Alternate => ScreenKey::Primary,
                };
                self.set.switch_to(to);
            }
            Op::History(on) => self.screen().set_history(on),
            Op::Cursor { row, col } => {
                self.cursor.row = row;
                self.cursor.col = col;
            }
            Op::Colours => {
                self.colours.colours_gen += 1;
                let shade = u8::try_from(self.colours.colours_gen % 200).unwrap();
                self.colours.palette[1] = Rgb::new(shade, 0, 0);
            }
            Op::Modes(bits) => {
                self.modes.reverse_video = bits & 1 != 0;
                self.modes.mouse_tracking = bits & 2 != 0;
                self.modes.sync_output = bits & 4 != 0;
            }
        }
    }
}

/// One engine operation, with arguments that may be out of range on purpose (the engine clamps).
#[derive(Clone, Debug)]
pub enum Op {
    Ascii {
        row: u16,
        col: u16,
        len: u8,
        style: u8,
    },
    Wide {
        row: u16,
        col: u16,
    },
    EraseCells {
        row: u16,
        from: u16,
        len: u16,
    },
    EraseRows {
        row: u16,
        len: u16,
    },
    ScrollUp {
        n: u16,
        margins: bool,
    },
    ScrollDown {
        n: u16,
        margins: bool,
    },
    InsertLines {
        at: u16,
        n: u16,
    },
    DeleteLines {
        at: u16,
        n: u16,
    },
    InsertCells {
        row: u16,
        col: u16,
        n: u16,
    },
    DeleteCells {
        row: u16,
        col: u16,
        n: u16,
    },
    Wrap {
        row: u16,
        on: bool,
    },
    Switch,
    History(bool),
    Cursor {
        row: u16,
        col: u16,
    },
    Colours,
    Modes(u8),
}

/// What a reader compares per row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RowSnap {
    pub cells: Vec<Cell>,
    pub flags: RowFlags,
    pub key: Option<RowKey>,
    pub uid: Option<RowUid>,
}

pub fn snap(frame: &Frame) -> Vec<RowSnap> {
    (0..frame.rows())
        .map(|r| {
            let row = frame.row(r);
            RowSnap {
                cells: row.cells().to_vec(),
                flags: row.flags(),
                key: row.key(),
                uid: match row.id() {
                    RowId::Live(uid) => Some(uid),
                    _ => None,
                },
            }
        })
        .collect()
}

/// The frame's side state, for equality against a fresh capture.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SideSnap {
    pub cursor: Option<CursorCell>,
    pub colours: Colours,
    pub modes: FrameModes,
    pub screen_key: ScreenKey,
    pub size: (usize, usize),
    pub live_epoch: u64,
}

pub fn side_snap(frame: &Frame) -> SideSnap {
    SideSnap {
        cursor: frame.cursor(),
        colours: frame.colours().clone(),
        modes: frame.modes(),
        screen_key: frame.screen_key(),
        size: frame.size(),
        live_epoch: frame.live_epoch(),
    }
}

/// Runs `steps` against one engine, capturing into an incremental frame after the steps flagged
/// `true` (and after the last), and checks each capture against the engine's own rows, a fresh
/// full capture, the stamps a redrawing reader relies on, and an immediate idle re-capture.
pub fn differential(rows: u16, cols: u16, steps: &[(Op, bool)]) -> Result<(), String> {
    let mut rig = Rig::new(rows, cols);
    let mut inc = Frame::new();
    let mut prev: Option<(Vec<RowSnap>, u64)> = None;
    let mut switched = false;
    for (n, (op, capture)) in steps.iter().enumerate() {
        rig.apply(op);
        switched |= matches!(op, Op::Switch);
        if !capture && n + 1 != steps.len() {
            continue;
        }
        let report = rig.capture(&mut inc);
        let mut fresh = Frame::new();
        rig.capture(&mut fresh);
        let got = snap(&inc);
        if got != rig.truth() {
            return Err(format!("step {n} {op:?}: rows differ from the engine"));
        }
        if got != snap(&fresh) || side_snap(&inc) != side_snap(&fresh) {
            return Err(format!(
                "step {n} {op:?}: incremental differs from a fresh capture"
            ));
        }
        let want_full = prev.is_none() || switched;
        if report.full != want_full {
            return Err(format!(
                "step {n} {op:?}: full={} expected {want_full}",
                report.full
            ));
        }
        if let Some((old, generation)) = &prev {
            for (r, row) in got.iter().enumerate() {
                if inc.row_generation(r) <= *generation && row != &old[r] {
                    return Err(format!("step {n} {op:?}: row {r} changed without a stamp"));
                }
            }
        }
        let generation = inc.generation();
        let again = rig.capture(&mut inc);
        if again.full || again.changed || again.rows_copied != 0 || inc.generation() != generation {
            return Err(format!(
                "step {n} {op:?}: an idle re-capture did work: {again:?}"
            ));
        }
        if snap(&inc) != got {
            return Err(format!("step {n} {op:?}: an idle re-capture changed rows"));
        }
        prev = Some((got, generation));
        switched = false;
    }
    Ok(())
}
