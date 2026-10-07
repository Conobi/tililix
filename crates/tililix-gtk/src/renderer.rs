//! Terminal cell grid renderer using Pango/Cairo.
//!
//! Iterates the [`Screen`] cell grid and renders each cell using
//! `pango::Layout` for text shaping and `cairo::Context` for drawing.
//! A single `Layout` object is reused across all cells in a frame.

use std::collections::HashMap;

use tililix_core::CursorStyle;
use tililix_vt::cell::Color;
use tililix_vt::snapshot::{KittyFrame, Snapshot};
use tililix_vt::{PlacementRenderInfo, Screen};

/// Transient initial colors — overwritten by `apply_profile_scheme` before
/// the first frame renders.
const INIT_FG: (f64, f64, f64) = (1.0, 1.0, 1.0);
const INIT_BG: (f64, f64, f64) = (0.0, 0.0, 0.0);
const INIT_CURSOR: (f64, f64, f64) = (1.0, 1.0, 1.0);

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

/// Selection overlay a pane shows until its first accent resync (normally
/// replaced before the first frame).
pub const DEFAULT_SELECTION_COLOR: (f64, f64, f64, f64) = (0.4, 0.6, 1.0, 0.3);

// Renderer boundary: the widget-owned half of a frame may cross threads too.
const _: () = {
    const fn send_and_static<T: Send + 'static>() {}
    send_and_static::<RenderParams>();
};

/// Parameters for a single render call.
///
/// Bundles cursor state, viewport dimensions and widget effects to avoid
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
    /// Selection overlay colour and opacity: the pane's accent (see
    /// `tililix_core::accent::selection_alpha`).
    pub selection_color: (f64, f64, f64, f64),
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
    /// Cairo copies of snapshot images, keyed by (id, fingerprint) and pruned to the current snapshot.
    image_cache: HashMap<(u32, u64), cairo::ImageSurface>,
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

    /// Draws `snapshot` as one frame: backgrounds (run-length merged), text,
    /// decorations, Kitty images, selection, URL underline and cursor.
    ///
    /// Reads only `snapshot` and `params`, so no terminal lock is needed.
    /// Every row is painted: a DrawingArea hands over a fresh surface each frame.
    pub fn render(
        &mut self,
        ctx: &cairo::Context,
        pango_ctx: &pango::Context,
        snapshot: &Snapshot,
        params: &RenderParams,
    ) {
        let screen = snapshot.screen();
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

        self.render_kitty_placements(ctx, snapshot.kitty(), cw, ch);

        // Draw selection overlay (between text and cursor).
        if let Some(selection) = &snapshot.visible_selection() {
            self.render_selection(
                ctx,
                selection,
                screen.rows(),
                screen.cols(),
                cw,
                ch,
                params.selection_color,
            );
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
    #[allow(clippy::too_many_arguments)]
    fn render_selection(
        &self,
        ctx: &cairo::Context,
        selection: &((usize, usize), (usize, usize)),
        num_rows: usize,
        num_cols: usize,
        cw: f64,
        ch: f64,
        color: (f64, f64, f64, f64),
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

        let (sr, sg, sb, sa) = color;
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

    /// Paints the snapshot's Kitty placements from cached Cairo surfaces.
    ///
    /// Surfaces are built once per `(id, fingerprint)` and dropped as soon as
    /// the snapshot no longer holds that image. Placements with degenerate
    /// geometry are skipped; if the context still ends up in an error state,
    /// the remaining images are dropped for this frame, because a Cairo error
    /// is sticky and would also break the selection and cursor drawn afterwards.
    fn render_kitty_placements(
        &mut self,
        ctx: &cairo::Context,
        frame: &KittyFrame,
        cw: f64,
        ch: f64,
    ) {
        self.image_cache.retain(|(id, fingerprint), _| {
            frame
                .images
                .get(id)
                .is_some_and(|p| p.fingerprint == *fingerprint)
        });
        for placement in &frame.placements {
            let Some(pixels) = frame.images.get(&placement.info.image_id) else {
                continue;
            };
            let Some(geometry) = placement_geometry(&placement.info, cw, ch) else {
                continue;
            };
            let surface = self
                .image_cache
                .entry((pixels.id, pixels.fingerprint))
                .or_insert_with(|| {
                    rgba_to_cairo_surface(
                        &pixels.rgba,
                        pixels.width as usize,
                        pixels.height as usize,
                    )
                });
            paint_placement(ctx, surface, &geometry);
            if let Err(e) = ctx.status() {
                log::warn!("kitty image drawing failed, skipping remaining images: {e}");
                break;
            }
        }
    }
}

/// Where and how much to scale one Kitty image placement, in widget pixels.
///
/// Only built by [`placement_geometry`], which guarantees every value is
/// finite and every size and scale strictly positive, so the Cairo
/// transform derived from it is always invertible.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PlacementGeometry {
    dest_x: f64,
    dest_y: f64,
    scale_x: f64,
    scale_y: f64,
    src_x: f64,
    src_y: f64,
    src_w: f64,
    src_h: f64,
}

/// Computes the draw geometry of a placement, or `None` if it cannot be drawn.
///
/// Like Ghostty's renderer, the destination size is the placement's pixel
/// size from libghostty (its own rows/cols scaling or the image's native
/// size), and zero-sized placements are skipped. Non-finite or non-positive
/// cell sizes are rejected too, since a zero scale makes the Cairo matrix
/// singular and poisons the whole context.
fn placement_geometry(info: &PlacementRenderInfo, cw: f64, ch: f64) -> Option<PlacementGeometry> {
    let positive = |v: f64| v.is_finite() && v > 0.0;
    if !positive(cw) || !positive(ch) {
        return None;
    }
    let dest_w = f64::from(info.pixel_width);
    let dest_h = f64::from(info.pixel_height);
    let src_w = f64::from(info.source_width);
    let src_h = f64::from(info.source_height);
    if !positive(dest_w) || !positive(dest_h) || !positive(src_w) || !positive(src_h) {
        return None;
    }
    let geometry = PlacementGeometry {
        dest_x: f64::from(info.viewport_col) * cw + f64::from(info.x_offset),
        dest_y: f64::from(info.viewport_row) * ch + f64::from(info.y_offset),
        scale_x: dest_w / src_w,
        scale_y: dest_h / src_h,
        src_x: f64::from(info.source_x),
        src_y: f64::from(info.source_y),
        src_w,
        src_h,
    };
    let finite = geometry.dest_x.is_finite() && geometry.dest_y.is_finite();
    (finite && positive(geometry.scale_x) && positive(geometry.scale_y)).then_some(geometry)
}

/// Paints the source rectangle of `surface` at `geometry`, leaving the
/// context's transform and source as they were.
fn paint_placement(
    ctx: &cairo::Context,
    surface: &cairo::ImageSurface,
    geometry: &PlacementGeometry,
) {
    if ctx.save().is_err() {
        return;
    }
    ctx.translate(geometry.dest_x, geometry.dest_y);
    ctx.scale(geometry.scale_x, geometry.scale_y);
    // Offset into the source image for sub-image placements.
    if ctx
        .set_source_surface(surface, -geometry.src_x, -geometry.src_y)
        .is_ok()
    {
        // Clip to the source rectangle so only the requested region paints.
        ctx.rectangle(0.0, 0.0, geometry.src_w, geometry.src_h);
        let _ = ctx.fill();
    }
    let _ = ctx.restore();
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

#[cfg(test)]
mod tests {
    use super::*;
    use pangocairo::prelude::FontMapExt;
    use tililix_vt::snapshot::Snapshot;
    use tililix_vt::Terminal;

    const RED: &[u8] = b"\x1b_Ga=T,f=32,s=1,v=1,c=4,r=2,i=7,q=2;/wAA/w==\x1b\\";
    const BLUE: &[u8] = b"\x1b[H\x1b_Ga=T,f=32,s=1,v=1,c=4,r=2,i=7,q=2;AAD//w==\x1b\\";

    fn kitty_terminal() -> Terminal {
        let mut term = Terminal::new(4, 10, 0).expect("terminal");
        tililix_vt::enable_kitty_graphics(&term, 1 << 20).expect("kitty graphics");
        term.set_cell_size(10, 20);
        term
    }

    fn test_renderer() -> TerminalRenderer {
        let pango_ctx = pangocairo::FontMap::default().create_context();
        TerminalRenderer::new(&pango_ctx, "Monospace", 11.0)
    }

    fn test_params() -> RenderParams {
        RenderParams {
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: false,
            cursor_style: CursorStyle::Block,
            width: 100.0,
            height: 80.0,
            selection_color: DEFAULT_SELECTION_COLOR,
            hovered_url: None,
            viewport_top: 0,
            text_transparency: 0.0,
            text_desaturation: 0.0,
        }
    }

    /// Renders `snap` on a 100x80 surface; returns the premultiplied
    /// `(r, g, b, a)` at `(x, y)`.
    fn pixel_after_render(
        renderer: &mut TerminalRenderer,
        snap: &Snapshot,
        x: usize,
        y: usize,
    ) -> (u8, u8, u8, u8) {
        let mut surface =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 100, 80).expect("surface");
        {
            let ctx = cairo::Context::new(&surface).expect("context");
            let pango_ctx = pangocairo::FontMap::default().create_context();
            renderer.render(&ctx, &pango_ctx, snap, &test_params());
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().expect("surface data");
        let i = y * stride + x * 4;
        (data[i + 2], data[i + 1], data[i], data[i + 3])
    }

    /// The image comes from the snapshot's pixels, not from the terminal.
    #[test]
    fn kitty_image_is_drawn_from_the_snapshot() {
        let mut term = kitty_terminal();
        term.feed(RED);
        let snap = term.snapshot();
        drop(term);
        let (r, g, b, a) = pixel_after_render(&mut test_renderer(), &snap, 20, 20);
        assert!(
            r > 200 && g < 10 && b < 10 && a > 200,
            "got {:?}",
            (r, g, b, a)
        );
    }

    /// A retransmitted image (same id, same size) must not be served from a
    /// surface cached under its id alone.
    #[test]
    fn retransmitted_image_is_not_served_from_a_stale_cache() {
        let mut renderer = test_renderer();
        let mut term = kitty_terminal();
        term.feed(RED);
        pixel_after_render(&mut renderer, &term.snapshot(), 20, 20);
        term.feed(BLUE);
        let (r, _, b, _) = pixel_after_render(&mut renderer, &term.snapshot(), 20, 20);
        assert!(b > 200 && r < 10, "stale image: r={r} b={b}");
    }

    /// The overlay comes from the snapshot's selection.
    #[test]
    fn selection_overlay_comes_from_the_snapshot() {
        let mut term = Terminal::new(4, 10, 0).expect("terminal");
        let mut snap = term.snapshot();
        snap.set_selection(Some(((0, 0), (0, 3))));
        let (_, _, _, a) = pixel_after_render(&mut test_renderer(), &snap, 2, 2);
        assert!(a > 0, "no selection overlay drawn");
    }

    #[test]
    fn image_cache_is_pruned_to_the_snapshot() {
        let mut renderer = test_renderer();
        let mut term = kitty_terminal();
        term.feed(RED);
        pixel_after_render(&mut renderer, &term.snapshot(), 20, 20);
        assert_eq!(renderer.image_cache.len(), 1);
        term.feed(b"\x1b_Ga=d,d=A,q=2\x1b\\");
        pixel_after_render(&mut renderer, &term.snapshot(), 20, 20);
        assert!(renderer.image_cache.is_empty());
    }

    /// A 4x2-pixel image placed at cell (1, 2), drawn at 8x4 px.
    fn info() -> PlacementRenderInfo {
        PlacementRenderInfo {
            image_id: 1,
            viewport_col: 2,
            viewport_row: 1,
            visible: true,
            pixel_width: 8,
            pixel_height: 4,
            grid_cols: 1,
            grid_rows: 1,
            source_x: 0,
            source_y: 0,
            source_width: 4,
            source_height: 2,
            x_offset: 0,
            y_offset: 0,
        }
    }

    #[test]
    fn geometry_scales_source_to_placement_pixel_size() {
        let g = placement_geometry(&info(), 10.0, 20.0).expect("drawable placement");
        assert_eq!((g.dest_x, g.dest_y), (20.0, 20.0));
        assert_eq!((g.scale_x, g.scale_y), (2.0, 2.0));
        assert_eq!((g.src_w, g.src_h), (4.0, 2.0));
    }

    #[test]
    fn geometry_ignores_grid_size() {
        // A 0x0 grid used to produce a zero scale; the pixel size governs.
        let i = PlacementRenderInfo {
            grid_cols: 0,
            grid_rows: 0,
            ..info()
        };
        assert!(placement_geometry(&i, 10.0, 20.0).is_some());
    }

    #[test]
    fn geometry_rejects_zero_destination() {
        for (w, h) in [(0, 4), (8, 0), (0, 0)] {
            let i = PlacementRenderInfo {
                pixel_width: w,
                pixel_height: h,
                ..info()
            };
            assert_eq!(placement_geometry(&i, 10.0, 20.0), None, "dest {w}x{h}");
        }
    }

    #[test]
    fn geometry_rejects_zero_source() {
        for (w, h) in [(0, 2), (4, 0)] {
            let i = PlacementRenderInfo {
                source_width: w,
                source_height: h,
                ..info()
            };
            assert_eq!(placement_geometry(&i, 10.0, 20.0), None, "source {w}x{h}");
        }
    }

    #[test]
    fn geometry_rejects_bad_cell_size() {
        for c in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(placement_geometry(&info(), c, 20.0), None, "cw {c}");
            assert_eq!(placement_geometry(&info(), 10.0, c), None, "ch {c}");
        }
    }

    /// Mirrors the per-placement path of `render_kitty_placements`.
    fn draw(ctx: &cairo::Context, image: &cairo::ImageSurface, info: &PlacementRenderInfo) {
        if let Some(g) = placement_geometry(info, 10.0, 20.0) {
            paint_placement(ctx, image, &g);
        }
    }

    #[test]
    fn degenerate_placement_leaves_cairo_context_usable() {
        let target =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 64, 64).expect("target surface");
        let ctx = cairo::Context::new(&target).expect("cairo context");
        let image = rgba_to_cairo_surface(&[255; 4 * 2 * 4], 4, 2);

        let zero = PlacementRenderInfo {
            pixel_width: 0,
            pixel_height: 0,
            ..info()
        };
        draw(&ctx, &image, &zero);
        assert!(
            ctx.status().is_ok(),
            "zero-sized placement poisoned the context"
        );

        // What the cursor fill does right after images.
        ctx.set_source_rgb(1.0, 0.0, 0.0);
        ctx.rectangle(0.0, 0.0, 4.0, 4.0);
        assert!(ctx.fill().is_ok());
    }

    #[test]
    fn placement_paints_scaled_image() {
        let mut target =
            cairo::ImageSurface::create(cairo::Format::ARgb32, 64, 64).expect("target surface");
        {
            let ctx = cairo::Context::new(&target).expect("cairo context");
            let image = rgba_to_cairo_surface(&[255; 4 * 2 * 4], 4, 2);
            draw(&ctx, &image, &info());
            assert!(ctx.status().is_ok());
        }
        target.flush();
        let stride = target.stride() as usize;
        let data = target.data().expect("surface data");
        let alpha = |x: usize, y: usize| data[y * stride + x * 4 + 3];
        // Drawn over x 20..28, y 20..24; edge pixels are filtered, so
        // probe the interior and just outside.
        assert_eq!(alpha(22, 21), 255);
        assert_eq!(alpha(25, 22), 255);
        assert_eq!(alpha(28, 21), 0);
        assert_eq!(alpha(22, 24), 0);
        assert_eq!(alpha(19, 21), 0);
    }
}
