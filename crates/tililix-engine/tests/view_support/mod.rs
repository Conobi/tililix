//! A history rig with a frame: lines in history, anchors, captures at a view, text helpers.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

#[path = "../history_support/mod.rs"]
pub mod history_support;
pub use history_support::{id_at, Rig, D};

use tililix_engine::readers::frame::{
    CaptureReport, Colours, CursorView, Frame, FrameInputs, FrameModes, RowKind, SideState,
    ViewRequest,
};
use tililix_engine::storage::block::LineFlags;
use tililix_engine::storage::wrap::{rows_of_text, CLUSTER_LIMITS};
use tililix_engine::storage::{
    Anchor, AnchorPolicy, Attrs, CellAttrs, Fill, FrozenLine, HistoryBudget, HistorySnapshot,
    LineId, Pos, Region, RowFlags, Screen, Style, StyleId, WidthStep,
};
use tililix_engine::unicode::{clusters, WidthMode};

pub struct VRig {
    pub h: Rig,
    pub frame: Frame,
    pub cursor: CursorView,
    pub colours: Colours,
}

impl VRig {
    /// `rows` x `cols`, 8 lines per sealed block, history on.
    pub fn new(rows: u16, cols: u16) -> VRig {
        VRig {
            h: Rig::new(rows, cols).small_blocks(8),
            frame: Frame::new(),
            cursor: CursorView::default(),
            colours: Colours::default(),
        }
    }

    pub fn lines(&mut self, n: usize, prefix: &str) {
        self.h.lines(n, prefix);
    }

    /// Seals and flushes everything that can be: the sealed readers see all closed lines.
    pub fn settle(&mut self) {
        self.h.s.settle(&self.h.t);
        converge_widths(&mut self.h.s);
    }

    pub fn inputs(&mut self) -> FrameInputs<'_> {
        let side = SideState {
            cursor: self.cursor,
            colours: &self.colours,
            modes: FrameModes::default(),
            cell_px: (8, 16),
        };
        FrameInputs::new(&mut self.h.s, &mut self.h.t, side)
    }

    pub fn capture(&mut self) -> CaptureReport {
        let rows = self.h.s.size().rows;
        self.capture_with(ViewRequest::follow(rows))
    }

    pub fn capture_at(&mut self, a: Anchor, window: u16) -> CaptureReport {
        self.capture_with(ViewRequest::at(a, window))
    }

    pub fn capture_with(&mut self, req: ViewRequest) -> CaptureReport {
        let mut frame = std::mem::take(&mut self.frame);
        let report = frame.begin(self.inputs(), req).expect("begin").complete();
        self.frame = frame;
        report
    }

    /// A host anchor on the first cell of the `n`th kept line (0 = the oldest).
    pub fn anchor_on_line(&mut self, n: u64) -> Anchor {
        track_line(&mut self.h.s, n)
    }

    pub fn first_line(&self) -> LineId {
        self.h.s.history_state().first_line
    }

    /// The text of frame row `r`, cluster cells resolved, trailing blanks trimmed.
    pub fn text(&self, r: usize) -> String {
        frame_text(&self.frame, r)
    }

    pub fn kinds(&self) -> Vec<RowKind> {
        (0..self.frame.rows())
            .map(|r| self.frame.row(r).kind())
            .collect()
    }

    pub fn all_text(&self) -> String {
        (0..self.frame.rows())
            .map(|r| self.text(r))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Line-feeds like `Rig::line` does after its last row (that method is private to the rig).
    fn advance(&mut self) {
        if self.h.cur + 1 == self.h.s.size().rows {
            let full = Region::full(self.h.s.size());
            self.h.s.scroll_up(&self.h.t, full, 1, Fill::BLANK);
        } else {
            self.h.cur += 1;
        }
    }

    /// Prints `runs` (text and style) as one logical line, wrapping at the width exactly as
    /// `Rig::line` does (wrap flags set), then line-feeds. A wide cluster that does not fit
    /// leaves a spacer head and starts the next row.
    pub fn line_with(&mut self, runs: &[(&str, StyleId)]) {
        let cols = self.h.s.size().cols;
        let (mut col, mut first) = (0_u16, true);
        self.h
            .s
            .grid_mut()
            .set_row_flags(self.h.cur, RowFlags::EMPTY);
        for (text, style) in runs {
            for (c, w) in clusters(text, WidthMode::Grapheme, CLUSTER_LIMITS) {
                let w = u16::from(w.clamp(1, 2));
                if col + w > cols {
                    if w == 2 && col + 1 == cols {
                        self.h.s.grid_mut().set_spacer_head(self.h.cur);
                    }
                    self.h.s.grid_mut().set_row_flags(
                        self.h.cur,
                        RowFlags::EMPTY
                            .with_wrap(true)
                            .with_wrap_continuation(!first),
                    );
                    self.advance();
                    first = false;
                    col = 0;
                }
                if c.len() == 1 {
                    self.h.s.grid_mut().put_ascii(
                        self.h.cur,
                        col,
                        c.as_bytes(),
                        *style,
                        CellAttrs::NONE,
                    );
                } else {
                    let _ = self.h.s.grid_mut().put_cluster(
                        &mut self.h.t,
                        self.h.cur,
                        col,
                        c,
                        u8::try_from(w).unwrap_or(1),
                        *style,
                        CellAttrs::NONE,
                    );
                }
                col += w;
            }
        }
        self.h
            .s
            .grid_mut()
            .set_row_flags(self.h.cur, RowFlags::EMPTY.with_wrap_continuation(!first));
        self.advance();
    }

    /// One line of `text` in the default style. Unlike `Rig::line` it leaves a spacer head
    /// where a wide cluster does not fit, as the print path does.
    pub fn line(&mut self, text: &str) {
        self.line_with(&[(text, D)]);
    }

    /// One line of `text` in the style `style`.
    pub fn styled_line(&mut self, text: &str, style: StyleId) {
        self.line_with(&[(text, style)]);
    }

    /// The style id of a link (`id`, `uri`), optionally concealed (SGR 8).
    pub fn link_style(&mut self, id: Option<&str>, uri: &str, concealed: bool) -> StyleId {
        let link = self.h.t.intern_link(id, uri).expect("link accepted");
        let mut style = Style {
            link,
            ..Style::default()
        };
        if concealed {
            style.attrs = Attrs::default().with_invisible(true);
        }
        self.h.t.intern_style(style)
    }
}

/// Scans every sealed block at the screen's width, as the host's idle step does, so the row
/// counts the scrollbar reads are exact. Bounded: it panics rather than loop.
pub fn converge_widths(s: &mut Screen) {
    let width = s.size().cols;
    for _ in 0..200_000 {
        let p = s.advance_widths(
            width,
            WidthStep {
                max_scan_bytes: 1 << 20,
            },
        );
        if p.blocks_done == p.blocks_total {
            return;
        }
    }
    panic!("the width scan did not finish");
}

/// A host anchor on the first cell of the `n`th kept line of `s` (0 = the oldest).
pub fn track_line(s: &mut Screen, n: u64) -> Anchor {
    let first = s.history_state().first_line;
    s.track_host(
        Pos {
            line: first.saturating_add(n),
            off: 0,
        },
        AnchorPolicy::DropOnChange,
    )
    .expect("track")
}

/// The text of frame row `r`, cluster cells resolved, trailing blanks trimmed.
pub fn frame_text(frame: &Frame, r: usize) -> String {
    let mut s = String::new();
    for cell in frame.row(r).cells() {
        match (cell.scalar(), cell.cluster_index()) {
            (Some(ch), _) => s.push(ch),
            (None, Some(_)) => s.push_str(frame.cluster(r, cell)),
            _ => s.push(' '),
        }
    }
    s.trim_end().to_owned()
}

/// One line of `text` that is a link.
pub fn linked(v: &mut VRig, text: &str, uri: &str, id: Option<&str>) {
    let s = v.link_style(id, uri, false);
    v.styled_line(text, s);
}

/// One line of concealed text that carries a link.
pub fn linked_concealed(v: &mut VRig, text: &str, uri: &str) {
    let s = v.link_style(None, uri, true);
    v.styled_line(text, s);
}

/// One line made of a link followed by a second one (so the two are adjacent in the row).
pub fn two_links(v: &mut VRig, a: (&str, &str, Option<&str>), b: (&str, &str, Option<&str>)) {
    let (sa, sb) = (v.link_style(a.2, a.1, false), v.link_style(b.2, b.1, false));
    v.line_with(&[(a.0, sa), (b.0, sb)]);
}

/// Resizes the rig's screen (with reflow, no history pull).
pub fn resize(v: &mut VRig, rows: u16, cols: u16) {
    v.h.resize(rows, cols, true, false);
}

/// A budget that keeps at most `n` lines (the byte limits are generous).
pub fn history_budget_lines(n: u64) -> HistoryBudget {
    HistoryBudget::new(Some(n), 1 << 30, 1 << 20).expect("a valid budget")
}

/// Rows `line` takes at `width`, straight from its text.
pub fn direct_rows(line: &FrozenLine, width: u16) -> u32 {
    let mode = if line.flags.has(LineFlags::LEGACY_WIDTH) {
        WidthMode::Legacy
    } else {
        WidthMode::Grapheme
    };
    rows_of_text(&line.text, mode, width)
}

/// The rows of every sealed line of `snap` at `width`, summed from the text.
pub fn reference_total(snap: &HistorySnapshot, width: u16) -> u64 {
    (snap.first_line().get()..snap.sealed_end().get())
        .map(|raw| u64::from(direct_rows(&snap.line(id_at(raw)).unwrap().unwrap(), width)))
        .sum()
}

/// Rows of the `n` oldest kept lines at `width`: the offset of the row that starts line `n`.
pub fn rows_above(v: &VRig, n: u64, width: u16) -> u64 {
    let f = v.h.s.frozen();
    (f.first_line().get()..f.first_line().get() + n)
        .map(|raw| u64::from(direct_rows(&f.line(id_at(raw)).unwrap().unwrap(), width)))
        .sum()
}

/// Pending rows plus the rows of the open prefix: the part of the total neither sealed nor tail.
pub fn open_and_pending(v: &VRig) -> u64 {
    let cols = u64::from(v.h.s.size().cols);
    let open = u64::from(v.h.s.frozen().open_cells());
    u64::try_from(v.h.s.pending_len()).unwrap() + open.div_ceil(cols)
}

mod port;
pub use port::RealPort;

#[path = "../display_support/mod.rs"]
pub mod display_support;
use display_support::DEnv;

/// A history rig whose screen also hosts Kitty graphics: image 1 is loaded (80 x 32 px, which
/// is 10 x 2 cells at the rig's 8 x 16 px cells) and every capture resolves the draw list.
pub struct KRig {
    pub e: DEnv<RealPort>,
    pub frame: Frame,
    pub colours: Colours,
}

impl KRig {
    pub fn new(rows: u16, cols: u16) -> KRig {
        let mut e = DEnv::new(RealPort::new(Rig::new(rows, cols).small_blocks(8)));
        e.px(1, 80, 32);
        KRig {
            e,
            frame: Frame::new(),
            colours: Colours::default(),
        }
    }

    pub fn rig(&mut self) -> &mut Rig {
        &mut self.e.scr.rig
    }

    pub fn line(&mut self, text: &str) {
        self.e.scr.rig.line(text);
    }

    pub fn lines(&mut self, n: usize, prefix: &str) {
        self.e.scr.rig.lines(n, prefix);
    }

    pub fn settle(&mut self) {
        let rig = &mut self.e.scr.rig;
        rig.s.settle(&rig.t);
        converge_widths(&mut rig.s);
    }

    /// One row of Kitty Unicode placeholder cells (`cells` are the cluster texts, in the colour of
    /// image `image`), flagged as a placeholder row, then a line feed.
    pub fn placeholder_line(&mut self, cells: &[&str], image: u8) {
        let rig = &mut self.e.scr.rig;
        let style = rig.t.intern_style(Style {
            fg: tililix_engine::storage::Color::Palette(image),
            ..Style::default()
        });
        let row = rig.cur;
        for (col, c) in cells.iter().enumerate() {
            let col = u16::try_from(col).expect("column");
            let _ =
                rig.s
                    .grid_mut()
                    .put_cluster(&mut rig.t, row, col, c, 1, style, CellAttrs::NONE);
        }
        rig.s
            .grid_mut()
            .set_row_flags(row, RowFlags::EMPTY.with_kitty_placeholder(true));
        if row + 1 == rig.s.size().rows {
            let full = Region::full(rig.s.size());
            rig.s.scroll_up(&rig.t, full, 1, Fill::BLANK);
        } else {
            rig.cur += 1;
        }
    }

    /// Places image 1 as placement `p` at column `col` of the cursor row (no cursor move, so
    /// the next `line` prints on that row); returns its position.
    pub fn place(&mut self, p: u32, col: u16) -> Pos {
        use tililix_engine::graphics::store::port::ScreenPort;
        let row = self.e.scr.rig.cur;
        self.e.scr.set_cursor(row, col);
        let pos = self.e.scr.cursor_pos();
        assert_eq!(self.e.p(&format!("i=1,p={p},C=1,q=2")), "");
        pos
    }

    /// A host anchor on line `n` of the history (0 = the oldest kept line).
    pub fn anchor_on_line(&mut self, n: u64) -> Anchor {
        track_line(&mut self.e.scr.rig.s, n)
    }

    pub fn capture(&mut self, req: ViewRequest) -> CaptureReport {
        let side = SideState {
            cursor: CursorView::default(),
            colours: &self.colours,
            modes: FrameModes::default(),
            cell_px: (8, 16),
        };
        let rig = &mut self.e.scr.rig;
        let inputs = FrameInputs::new(&mut rig.s, &mut rig.t, side)
            .with_graphics(&mut self.e.state)
            .with_now_ms(5);
        self.frame.begin(inputs, req).expect("begin").complete()
    }

    pub fn text(&self, r: usize) -> String {
        frame_text(&self.frame, r)
    }

    /// `(view_row, view_col)` of every placement in the draw list, in list order.
    pub fn placed(&self) -> Vec<(i32, i32)> {
        self.frame
            .kitty()
            .placements
            .iter()
            .map(|p| (p.view_row, p.view_col))
            .collect()
    }
}
