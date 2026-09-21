//! Terminal cell grid renderer using Pango/Cairo.
//!
//! Iterates the [`Screen`] cell grid and renders each cell using
//! `pango::Layout` for text shaping and `cairo::Context` for drawing.
//! A single `Layout` object is reused across all cells in a frame.

use std::collections::HashMap;

use tililix_core::CursorStyle;
use tililix_vt::cell::Color;
use tililix_vt::ffi::GhosttyTerminal;
use tililix_vt::{KittyGraphics, PlacementIterator, PlacementLayer, Screen};

/// Transient initial colors — overwritten by `apply_profile_scheme` before
/// the first frame renders.
const INIT_FG: (f64, f64, f64) = (1.0, 1.0, 1.0);
const INIT_BG: (f64, f64, f64) = (0.0, 0.0, 0.0);
const INIT_CURSOR: (f64, f64, f64) = (1.0, 1.0, 1.0);

/// Computes WCAG 2.0 relative luminance from linear sRGB components in [0.0, 1.0].
///
/// Returns a value between 0.0 (black) and 1.0 (white). A threshold of 0.179
/// separates "dark" backgrounds (below) from "light" backgrounds (above),
/// matching the WCAG AA contrast boundary against white text.
pub fn relative_luminance(r: f64, g: f64, b: f64) -> f64 {
    fn linearize(c: f64) -> f64 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
}

/// Returns true if the given color is perceptually dark (luminance below
/// the WCAG threshold).
pub fn is_dark_background(r: f64, g: f64, b: f64) -> bool {
    relative_luminance(r, g, b) < 0.179
}

/// Minimum opacity before switching to redacted mode.
const REDACT_THRESHOLD: f64 = 0.2;

/// Applies unfocused-pane foreground effects: desaturation + transparency.
///
/// Desaturation blends each channel toward its WCAG luminance gray.
/// Transparency reduces the alpha channel. When the resulting opacity
/// drops below [`REDACT_THRESHOLD`], the function signals redacted mode:
/// the caller should draw a colored block instead of text.
#[inline]
fn apply_unfocused_effects(
    mut r: f64,
    mut g: f64,
    mut b: f64,
    mut a: f64,
    desaturation: f64,
    transparency: f64,
) -> (f64, f64, f64, f64, bool) {
    if desaturation > 0.0 {
        let gray = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r += (gray - r) * desaturation;
        g += (gray - g) * desaturation;
        b += (gray - b) * desaturation;
    }
    if transparency > 0.0 {
        let opacity = 1.0 - transparency;
        if opacity < REDACT_THRESHOLD {
            return (r, g, b, REDACT_THRESHOLD, true);
        }
        a *= opacity;
    }
    (r, g, b, a, false)
}

/// Selection highlight color (semi-transparent blue).
const SELECTION_COLOR: (f64, f64, f64, f64) = (0.4, 0.6, 1.0, 0.3);

/// Parameters for a single render call.
///
/// Bundles cursor state, viewport dimensions, and selection range to avoid
/// long argument lists on the render method.
pub struct RenderParams {
    /// Cursor row in the visible grid.
    pub cursor_row: usize,
    /// Cursor column in the visible grid.
    pub cursor_col: usize,
    /// Whether the cursor should be drawn.
    pub cursor_visible: bool,
    /// Cursor visual style.
    pub cursor_style: CursorStyle,
    /// Viewport width in pixels.
    pub width: f64,
    /// Viewport height in pixels.
    pub height: f64,
    /// Active selection range as `((start_row, start_col), (end_row, end_col))`.
    ///
    /// `None` when no selection is active. The renderer normalizes the
    /// coordinates so that `start <= end` regardless of drag direction.
    pub selection: Option<((usize, usize), (usize, usize))>,
    /// Hovered URL cell range for underline decoration: (row, start_col, end_col).
    pub hovered_url: Option<(usize, usize, usize)>,
    /// Absolute scrollback row at the top of the visible viewport.
    pub viewport_top: u64,
    /// Text transparency for unfocused panes (0.0 = fully opaque, no effect).
    pub text_transparency: f64,
    /// Desaturation strength for unfocused panes (0.0 = full color, no effect).
    pub text_desaturation: f64,
}

/// Cached rendering state reused across frames.
///
/// Pre-builds four font description variants (regular, bold, italic,
/// bold-italic) and caches cell pixel dimensions to avoid remeasuring
/// every frame.
pub struct TerminalRenderer {
    font_regular: pango::FontDescription,
    font_bold: pango::FontDescription,
    font_italic: pango::FontDescription,
    font_bold_italic: pango::FontDescription,
    cell_width: f64,
    cell_height: f64,
    image_cache: HashMap<u32, cairo::ImageSurface>,
    default_fg: (f64, f64, f64),
    default_bg: (f64, f64, f64),
    cursor_color: (f64, f64, f64),
}

impl TerminalRenderer {
    /// Create a new renderer with the given font family and size.
    ///
    /// Uses Pango font metrics (`approximate_char_width`, `ascent + descent`)
    /// to determine cell dimensions, and pre-builds font variants for
    /// bold/italic combinations.
    pub fn new(pango_ctx: &pango::Context, family: &str, size_pt: f64) -> Self {
        let mut font_regular = pango::FontDescription::new();
        font_regular.set_family(family);
        font_regular.set_size((size_pt * pango::SCALE as f64) as i32);

        let mut font_bold = font_regular.clone();
        font_bold.set_weight(pango::Weight::Bold);

        let mut font_italic = font_regular.clone();
        font_italic.set_style(pango::Style::Italic);

        let mut font_bold_italic = font_regular.clone();
        font_bold_italic.set_weight(pango::Weight::Bold);
        font_bold_italic.set_style(pango::Style::Italic);

        let (cell_width, cell_height) = measure_cell(pango_ctx, &font_regular);

        Self {
            font_regular,
            font_bold,
            font_italic,
            font_bold_italic,
            cell_width,
            cell_height,
            image_cache: HashMap::new(),
            default_fg: INIT_FG,
            default_bg: INIT_BG,
            cursor_color: INIT_CURSOR,
        }
    }

    /// Remeasure cell dimensions after a font change.
    pub fn update_font(&mut self, pango_ctx: &pango::Context, family: &str, size_pt: f64) {
        self.font_regular.set_family(family);
        self.font_regular
            .set_size((size_pt * pango::SCALE as f64) as i32);

        self.font_bold = self.font_regular.clone();
        self.font_bold.set_weight(pango::Weight::Bold);

        self.font_italic = self.font_regular.clone();
        self.font_italic.set_style(pango::Style::Italic);

        self.font_bold_italic = self.font_regular.clone();
        self.font_bold_italic.set_weight(pango::Weight::Bold);
        self.font_bold_italic.set_style(pango::Style::Italic);

        let (w, h) = measure_cell(pango_ctx, &self.font_regular);
        self.cell_width = w;
        self.cell_height = h;
    }

    /// Updates the default foreground, background, and cursor colors.
    ///
    /// Takes effect on the next `render()` call. Does not queue a redraw —
    /// the caller is responsible for that.
    pub fn set_default_colors(
        &mut self,
        fg: (f64, f64, f64),
        bg: (f64, f64, f64),
        cursor: (f64, f64, f64),
    ) {
        self.default_fg = fg;
        self.default_bg = bg;
        self.cursor_color = cursor;
    }

    /// Cell width in pixels.
    pub fn cell_width(&self) -> f64 {
        self.cell_width
    }

    /// Cell height in pixels.
    pub fn cell_height(&self) -> f64 {
        self.cell_height
    }

    /// Compute the grid size that fits the given pixel dimensions.
    pub fn grid_size(&self, width_px: f64, height_px: f64) -> (usize, usize) {
        let cols = (width_px / self.cell_width).max(1.0) as usize;
        let rows = (height_px / self.cell_height).max(1.0) as usize;
        (rows, cols)
    }

    /// Render the terminal screen to a Cairo context.
    ///
    /// Draws the full cell grid: background fills (run-length merged),
    /// foreground text via Pango, underline/strikethrough decorations,
    /// Kitty graphics image placements, and the cursor.
    pub fn render(
        &mut self,
        ctx: &cairo::Context,
        pango_ctx: &pango::Context,
        screen: &Screen,
        params: &RenderParams,
        terminal_handle: GhosttyTerminal,
        placement_iter: Option<&PlacementIterator>,
    ) {
        // Fill the surface with the per-pane default background color so
        // each pane can have its own scheme. Transparent areas would show
        // the window CSS background, which is global and wrong for
        // per-profile color schemes.
        ctx.set_operator(cairo::Operator::Source);
        ctx.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        if let Err(e) = ctx.paint() {
            log::warn!("surface clear failed: {e}");
            return;
        }
        ctx.set_operator(cairo::Operator::Over);

        let layout = pango::Layout::new(pango_ctx);
        let cw = self.cell_width;
        let ch = self.cell_height;

        for row in 0..screen.rows() {
            let y = row as f64 * ch;
            if y > params.height {
                break;
            }

            let cells = screen.row(row);

            // Pass 1: backgrounds (run-length merged).
            self.render_row_backgrounds(
                ctx,
                cells,
                y,
                cw,
                ch,
                params.width,
                params.text_transparency,
                params.text_desaturation,
            );

            // Pass 2: foreground text + decorations.
            self.render_row_text(
                ctx,
                &layout,
                cells,
                y,
                cw,
                ch,
                params.width,
                params.text_transparency,
                params.text_desaturation,
            );
        }

        // Render Kitty graphics image placements via libghostty.
        if let Some(iter) = placement_iter {
            if let Some(gfx) = KittyGraphics::from_terminal(terminal_handle) {
                self.render_kitty_placements(ctx, &gfx, iter, cw, ch);
            }
        }

        // Draw selection overlay (between text and cursor).
        if let Some(selection) = &params.selection {
            self.render_selection(ctx, selection, screen.rows(), screen.cols(), cw, ch);
        }

        // URL hover underline.
        if let Some((url_row, url_start, url_end)) = params.hovered_url {
            self.render_url_underline(ctx, url_row, url_start, url_end, cw, ch);
        }

        // Draw cursor.
        if params.cursor_visible
            && params.cursor_row < screen.rows()
            && params.cursor_col < screen.cols()
        {
            self.render_cursor(ctx, &layout, screen, params, cw, ch);
        }
    }

    /// Render explicit cell background colors for a row with run-length merging.
    ///
    /// Only affects cells with explicit `Color::Rgb` backgrounds (ANSI SGR
    /// sequences). The terminal's default background is untouched.
    #[allow(clippy::too_many_arguments)]
    fn render_row_backgrounds(
        &self,
        ctx: &cairo::Context,
        cells: &[tililix_vt::Cell],
        y: f64,
        cw: f64,
        ch: f64,
        max_width: f64,
        text_transparency: f64,
        text_desaturation: f64,
    ) {
        let mut col = 0;
        while col < cells.len() {
            let x = col as f64 * cw;
            if x > max_width {
                break;
            }

            let bg = &cells[col].attrs.bg;
            if let Color::Rgb(r, g, b) = bg {
                let (cr, cg, cb) = rgb_to_f64(*r, *g, *b);
                let run_start = col;
                col += 1;

                // Extend the run while adjacent cells have the same bg.
                while col < cells.len() {
                    if let Color::Rgb(r2, g2, b2) = &cells[col].attrs.bg {
                        if *r2 == *r && *g2 == *g && *b2 == *b {
                            col += 1;
                            continue;
                        }
                    }
                    break;
                }

                let (cr, cg, cb, alpha, _redacted) =
                    apply_unfocused_effects(cr, cg, cb, 1.0, text_desaturation, text_transparency);
                let run_len = col - run_start;
                ctx.set_source_rgba(cr, cg, cb, alpha);
                ctx.rectangle(run_start as f64 * cw, y, run_len as f64 * cw, ch);
                if let Err(e) = ctx.fill() {
                    log::warn!("bg fill failed: {e}");
                }
            } else {
                col += 1;
            }
        }
    }

    /// Render foreground text and decorations for a row.
    ///
    /// Draws each cell at its exact grid position to avoid sub-pixel drift
    /// between Pango's natural glyph advance and the rounded cell width.
    /// Font descriptions are cached across cells — `set_font_description()`
    /// is only called when the bold/italic variant actually changes.
    #[allow(clippy::too_many_arguments)]
    fn render_row_text(
        &self,
        ctx: &cairo::Context,
        layout: &pango::Layout,
        cells: &[tililix_vt::Cell],
        y: f64,
        cw: f64,
        ch: f64,
        max_width: f64,
        text_transparency: f64,
        text_desaturation: f64,
    ) {
        let mut grapheme_buf = String::with_capacity(8);
        let mut current_font_variant: u8 = 255; // sentinel: no font set yet

        for (col, cell) in cells.iter().enumerate() {
            let x = col as f64 * cw;
            if x > max_width {
                break;
            }

            // Skip spacer cells (trailing column of a wide character).
            if cell.flags.contains(tililix_vt::CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }

            if !cell.has_text() && !cell.attrs.underline && !cell.attrs.strikethrough {
                continue;
            }

            // Select font variant, caching across cells.
            let variant = match (cell.attrs.bold, cell.attrs.italic) {
                (false, false) => 0u8,
                (true, false) => 1,
                (false, true) => 2,
                (true, true) => 3,
            };
            if variant != current_font_variant {
                let font = match variant {
                    0 => &self.font_regular,
                    1 => &self.font_bold,
                    2 => &self.font_italic,
                    _ => &self.font_bold_italic,
                };
                layout.set_font_description(Some(font));
                current_font_variant = variant;
            }

            // Set foreground color with unfocused-pane effects.
            let (fr, fg, fb) = color_to_f64(&cell.attrs.fg, self.default_fg);
            let alpha = if cell.attrs.dim { 0.5 } else { 1.0 };
            let (fr, fg, fb, alpha, redacted) =
                apply_unfocused_effects(fr, fg, fb, alpha, text_desaturation, text_transparency);

            if redacted {
                // Redacted mode: fill the cell with fg color at low alpha.
                if cell.has_text() {
                    ctx.set_source_rgba(fr, fg, fb, alpha);
                    ctx.rectangle(x, y, cw, ch);
                    if let Err(e) = ctx.fill() {
                        log::warn!("redacted fill failed: {e}");
                    }
                }
                continue;
            }

            // Draw text or block element.
            if cell.has_text() {
                grapheme_buf.clear();
                cell.write_grapheme(&mut grapheme_buf);
                if let Some(block_rect) = block_element_rect(&grapheme_buf, x, y, cw, ch) {
                    ctx.set_source_rgba(fr, fg, fb, alpha);
                    ctx.rectangle(block_rect.0, block_rect.1, block_rect.2, block_rect.3);
                    if let Err(e) = ctx.fill() {
                        log::warn!("block element fill failed: {e}");
                    }
                } else {
                    layout.set_text(&grapheme_buf);
                    ctx.set_source_rgba(fr, fg, fb, alpha);
                    ctx.move_to(x, y);
                    pangocairo::functions::show_layout(ctx, layout);
                }
            }

            // Draw underline.
            if cell.attrs.underline {
                ctx.set_source_rgba(fr, fg, fb, alpha);
                ctx.set_line_width(1.0);
                ctx.move_to(x, y + ch - 1.0);
                ctx.line_to(x + cw, y + ch - 1.0);
                if let Err(e) = ctx.stroke() {
                    log::warn!("underline stroke failed: {e}");
                }
            }

            // Draw strikethrough.
            if cell.attrs.strikethrough {
                ctx.set_source_rgba(fr, fg, fb, alpha);
                ctx.set_line_width(1.0);
                ctx.move_to(x, y + ch / 2.0);
                ctx.line_to(x + cw, y + ch / 2.0);
                if let Err(e) = ctx.stroke() {
                    log::warn!("strikethrough stroke failed: {e}");
                }
            }
        }
    }

    /// Draw the selection highlight overlay.
    ///
    /// Normalizes the selection endpoints so that `start <= end`, then
    /// fills each selected cell with a semi-transparent rectangle.
    /// The first row is highlighted from `start_col` to the end,
    /// intermediate rows are fully highlighted, and the last row is
    /// highlighted from the beginning to `end_col`.
    fn render_selection(
        &self,
        ctx: &cairo::Context,
        selection: &((usize, usize), (usize, usize)),
        num_rows: usize,
        num_cols: usize,
        cw: f64,
        ch: f64,
    ) {
        let ((r1, c1), (r2, c2)) = *selection;

        // Normalize so start <= end (reading order).
        let (start_row, start_col, end_row, end_col) = if (r1, c1) <= (r2, c2) {
            (r1, c1, r2, c2)
        } else {
            (r2, c2, r1, c1)
        };

        // Clamp to grid bounds.
        let start_row = start_row.min(num_rows.saturating_sub(1));
        let end_row = end_row.min(num_rows.saturating_sub(1));
        let start_col = start_col.min(num_cols.saturating_sub(1));
        let end_col = end_col.min(num_cols.saturating_sub(1));

        let (sr, sg, sb, sa) = SELECTION_COLOR;
        ctx.set_source_rgba(sr, sg, sb, sa);

        for row in start_row..=end_row {
            let y = row as f64 * ch;
            let (col_start, col_end) = if start_row == end_row {
                // Single-row selection.
                (start_col, end_col)
            } else if row == start_row {
                // First row: from start_col to end of row.
                (start_col, num_cols.saturating_sub(1))
            } else if row == end_row {
                // Last row: from beginning to end_col.
                (0, end_col)
            } else {
                // Middle rows: full row.
                (0, num_cols.saturating_sub(1))
            };

            let x = col_start as f64 * cw;
            let width = (col_end - col_start + 1) as f64 * cw;
            ctx.rectangle(x, y, width, ch);
            if let Err(e) = ctx.fill() {
                log::warn!("selection fill failed: {e}");
            }
        }
    }

    /// Draw the cursor at the given cell position.
    fn render_cursor(
        &self,
        ctx: &cairo::Context,
        layout: &pango::Layout,
        screen: &Screen,
        params: &RenderParams,
        cw: f64,
        ch: f64,
    ) {
        let row = params.cursor_row;
        let col = params.cursor_col;
        let style = params.cursor_style;
        let cx = col as f64 * cw;
        let cy = row as f64 * ch;
        let (cr, cg, cb) = self.cursor_color;
        let (cr, cg, cb, cursor_alpha, _redacted) = apply_unfocused_effects(
            cr,
            cg,
            cb,
            1.0,
            params.text_desaturation,
            params.text_transparency,
        );
        ctx.set_source_rgba(cr, cg, cb, cursor_alpha);

        match style {
            CursorStyle::Block => {
                ctx.rectangle(cx, cy, cw, ch);
                if let Err(e) = ctx.fill() {
                    log::warn!("cursor fill failed: {e}");
                    return;
                }

                // Redraw the character under the cursor in the background color.
                let cell = screen.cell(row, col);
                if cell.has_text() {
                    let (bg_r, bg_g, bg_b) = color_to_f64(&cell.attrs.bg, self.default_bg);
                    ctx.set_source_rgb(bg_r, bg_g, bg_b);
                    layout.set_font_description(Some(&self.font_regular));
                    let mut cursor_buf = String::with_capacity(4);
                    cell.write_grapheme(&mut cursor_buf);
                    layout.set_text(&cursor_buf);
                    ctx.move_to(cx, cy);
                    pangocairo::functions::show_layout(ctx, layout);
                }
            }
            CursorStyle::Bar => {
                ctx.set_line_width(2.0);
                ctx.move_to(cx, cy);
                ctx.line_to(cx, cy + ch);
                if let Err(e) = ctx.stroke() {
                    log::warn!("cursor bar stroke failed: {e}");
                }
            }
            CursorStyle::Underline => {
                ctx.set_line_width(2.0);
                ctx.move_to(cx, cy + ch - 1.0);
                ctx.line_to(cx + cw, cy + ch - 1.0);
                if let Err(e) = ctx.stroke() {
                    log::warn!("cursor underline stroke failed: {e}");
                }
            }
            CursorStyle::BlockHollow => {
                ctx.set_line_width(1.0);
                ctx.rectangle(cx + 0.5, cy + 0.5, cw - 1.0, ch - 1.0);
                if let Err(e) = ctx.stroke() {
                    log::warn!("cursor hollow stroke failed: {e}");
                }
            }
        }
    }

    /// Draw an underline across the hovered URL cells.
    ///
    /// Uses the default foreground color so the underline is visible
    /// regardless of the cell's own color.
    fn render_url_underline(
        &self,
        ctx: &cairo::Context,
        row: usize,
        start_col: usize,
        end_col: usize,
        cw: f64,
        ch: f64,
    ) {
        let (fg_r, fg_g, fg_b) = self.default_fg;
        ctx.set_source_rgb(fg_r, fg_g, fg_b);
        ctx.set_line_width(1.0);

        let y = row as f64 * ch + ch - 1.0;
        let x_start = start_col as f64 * cw;
        let x_end = end_col as f64 * cw;
        ctx.move_to(x_start, y);
        ctx.line_to(x_end, y);
        if let Err(e) = ctx.stroke() {
            log::warn!("URL underline stroke failed: {e}");
        }
    }

    /// Render Kitty graphics placements from libghostty.
    fn render_kitty_placements(
        &mut self,
        ctx: &cairo::Context,
        gfx: &KittyGraphics,
        iter: &PlacementIterator,
        cw: f64,
        ch: f64,
    ) {
        let cache = &mut self.image_cache;
        gfx.for_each_placement(iter, PlacementLayer::All, |info, image| {
            let dest_x = info.viewport_col as f64 * cw + info.x_offset as f64;
            let dest_y = info.viewport_row as f64 * ch + info.y_offset as f64;
            let dest_w = info.grid_cols as f64 * cw;
            let dest_h = info.grid_rows as f64 * ch;

            let src_w = info.source_width as usize;
            let src_h = info.source_height as usize;

            if src_w == 0 || src_h == 0 {
                return;
            }

            let surface = cache.entry(info.image_id).or_insert_with(|| {
                rgba_to_cairo_surface(image.pixels, image.width as usize, image.height as usize)
            });

            let scale_x = dest_w / src_w as f64;
            let scale_y = dest_h / src_h as f64;

            if ctx.save().is_err() {
                return;
            }
            ctx.translate(dest_x, dest_y);
            ctx.scale(scale_x, scale_y);
            // Offset into the source image for sub-image placements.
            let src_offset_x = -(info.source_x as f64);
            let src_offset_y = -(info.source_y as f64);
            if ctx
                .set_source_surface(surface, src_offset_x, src_offset_y)
                .is_err()
            {
                let _ = ctx.restore();
                return;
            }
            // Clip to the source rectangle so only the requested region paints.
            ctx.rectangle(0.0, 0.0, src_w as f64, src_h as f64);
            let _ = ctx.fill();
            let _ = ctx.restore();
        });
    }
}

/// Measure cell dimensions using Pango font metrics.
///
/// Uses `approximate_char_width` for width and `ascent + descent` for
/// height, then rounds to integers. Ghostty uses the same approach:
/// `@round()` limits the difference from the true glyph advance to at
/// most 0.5px, preventing visible gaps between adjacent block characters.
fn measure_cell(pango_ctx: &pango::Context, font_desc: &pango::FontDescription) -> (f64, f64) {
    let metrics = pango_ctx.metrics(Some(font_desc), None);
    let w = metrics.approximate_char_width() as f64 / pango::SCALE as f64;
    let h = (metrics.ascent() + metrics.descent()) as f64 / pango::SCALE as f64;

    if w > 0.0 && h > 0.0 {
        (w.round(), h.round())
    } else {
        let layout = pango::Layout::new(pango_ctx);
        layout.set_font_description(Some(font_desc));
        layout.set_text("M");
        let (lw, lh) = layout.pixel_size();
        (lw as f64, lh as f64)
    }
}

/// Convert a `Color` to f64 RGB tuple, using the given default for `Color::Default`.
fn color_to_f64(color: &Color, default: (f64, f64, f64)) -> (f64, f64, f64) {
    match color {
        Color::Default => default,
        Color::Rgb(r, g, b) => rgb_to_f64(*r, *g, *b),
    }
}

/// Convert u8 RGB to f64 RGB (0.0–1.0).
fn rgb_to_f64(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)
}

/// Convert RGBA pixel data to a Cairo ARGB32 ImageSurface.
///
/// Performs alpha premultiplication and byte-order swap (RGBA → BGRA on LE)
/// required by Cairo's ARGB32 format.
fn rgba_to_cairo_surface(pixels: &[u8], width: usize, height: usize) -> cairo::ImageSurface {
    let Ok(stride) = cairo::Format::ARgb32.stride_for_width(width as u32) else {
        return cairo::ImageSurface::create(cairo::Format::ARgb32, 0, 0)
            .expect("zero-size surface");
    };
    let mut argb_data = vec![0u8; (stride as usize) * height];

    for row in 0..height {
        for col in 0..width {
            let src = (row * width + col) * 4;
            if src + 3 >= pixels.len() {
                continue;
            }
            let r = pixels[src];
            let g = pixels[src + 1];
            let b = pixels[src + 2];
            let a = pixels[src + 3];

            let ra = (r as u32 * a as u32 / 255) as u8;
            let ga = (g as u32 * a as u32 / 255) as u8;
            let ba = (b as u32 * a as u32 / 255) as u8;

            let dst = row * stride as usize + col * 4;
            if dst + 3 >= argb_data.len() {
                continue;
            }
            argb_data[dst] = ba;
            argb_data[dst + 1] = ga;
            argb_data[dst + 2] = ra;
            argb_data[dst + 3] = a;
        }
    }

    cairo::ImageSurface::create_for_data(
        argb_data,
        cairo::Format::ARgb32,
        width as i32,
        height as i32,
        stride,
    )
    .unwrap_or_else(|_| {
        cairo::ImageSurface::create(cairo::Format::ARgb32, 0, 0).expect("zero-size surface")
    })
}

/// Return a filled rectangle (x, y, w, h) for Unicode block elements.
///
/// Block elements (U+2580–U+2588) are drawn as filled rectangles instead
/// of text glyphs to ensure they fill the entire cell with no gaps. This
/// prevents the striped appearance that occurs when the font's block glyph
/// is narrower than the cell width.
fn block_element_rect(
    grapheme: &str,
    x: f64,
    y: f64,
    cw: f64,
    ch: f64,
) -> Option<(f64, f64, f64, f64)> {
    let c = grapheme.chars().next()?;
    match c {
        '█' => Some((x, y, cw, ch)),                        // FULL BLOCK
        '▀' => Some((x, y, cw, ch / 2.0)),                  // UPPER HALF BLOCK
        '▄' => Some((x, y + ch / 2.0, cw, ch / 2.0)),       // LOWER HALF BLOCK
        '▌' => Some((x, y, cw / 2.0, ch)),                  // LEFT HALF BLOCK
        '▐' => Some((x + cw / 2.0, y, cw / 2.0, ch)),       // RIGHT HALF BLOCK
        '▖' => Some((x, y + ch / 2.0, cw / 2.0, ch / 2.0)), // LOWER LEFT QUADRANT
        '▗' => Some((x + cw / 2.0, y + ch / 2.0, cw / 2.0, ch / 2.0)), // LOWER RIGHT
        '▘' => Some((x, y, cw / 2.0, ch / 2.0)),            // UPPER LEFT QUADRANT
        '▝' => Some((x + cw / 2.0, y, cw / 2.0, ch / 2.0)), // UPPER RIGHT
        // Eighth blocks (vertical)
        '▁' => Some((x, y + ch * 7.0 / 8.0, cw, ch / 8.0)),
        '▂' => Some((x, y + ch * 3.0 / 4.0, cw, ch / 4.0)),
        '▃' => Some((x, y + ch * 5.0 / 8.0, cw, ch * 3.0 / 8.0)),
        '▅' => Some((x, y + ch * 3.0 / 8.0, cw, ch * 5.0 / 8.0)),
        '▆' => Some((x, y + ch / 4.0, cw, ch * 3.0 / 4.0)),
        '▇' => Some((x, y + ch / 8.0, cw, ch * 7.0 / 8.0)),
        // Eighth blocks (horizontal)
        '▉' => Some((x, y, cw * 7.0 / 8.0, ch)),
        '▊' => Some((x, y, cw * 3.0 / 4.0, ch)),
        '▋' => Some((x, y, cw * 5.0 / 8.0, ch)),
        '▍' => Some((x, y, cw * 3.0 / 8.0, ch)),
        '▎' => Some((x, y, cw / 4.0, ch)),
        '▏' => Some((x, y, cw / 8.0, ch)),
        '▕' => Some((x + cw * 7.0 / 8.0, y, cw / 8.0, ch)),
        _ => None,
    }
}
