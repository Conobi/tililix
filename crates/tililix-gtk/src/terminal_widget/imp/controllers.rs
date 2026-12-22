//! Wires every event controller and the surface's geometry hook: the font and
//! the grid follow the surface's size, scale and top inset.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tililix_render::types::{CellMetrics, FeatureSetId, FontRenderOptions, FontSpec};

use super::draw::AppliedFont;
use crate::pane_surface::{PaneSurface, SurfaceGeometry};
use tililix_core::FontZoom;

/// Fontconfig's generic monospace alias: what a pane whose first font is refused shows.
const FALLBACK_FAMILY: &str = "monospace";

/// A refused fallback means no font loads at all; every pane would log it.
static FALLBACK_REFUSED_LOGGED: AtomicBool = AtomicBool::new(false);

/// The grid for one surface geometry and font, in the units libghostty and
/// the PTY take: device px (CSI 14t/16t and Kitty report device pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::terminal_widget) struct GridSize {
    pub(in crate::terminal_widget) rows: usize,
    pub(in crate::terminal_widget) cols: usize,
    pub(in crate::terminal_widget) cell_px: (u32, u32),
    /// PTY `ws_xpixel`/`ws_ypixel`: exactly cols x cell width and rows x cell
    /// height, as CSI 14t reports, saturated to u16. Programs divide these by
    /// the cell counts to size images, so the slivers must not count.
    pub(in crate::terminal_widget) pty_px: (u16, u16),
}

impl GridSize {
    /// PTY `(ws_col, ws_row)`, saturated to u16.
    pub(in crate::terminal_widget) fn pty_cells(&self) -> (u16, u16) {
        let cells = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        (cells(self.cols), cells(self.rows))
    }
}

/// The grid fitting `geometry` below its inset at `metrics`; `None` while the
/// surface has no size yet.
pub(in crate::terminal_widget) fn grid_for(
    metrics: &CellMetrics,
    geometry: &SurfaceGeometry,
) -> Option<GridSize> {
    let (width, height) = geometry.size_px;
    if width == 0 || height == 0 {
        return None;
    }
    let (rows, cols) = metrics.grid_size(geometry.size_px, geometry.top_inset_px);
    let span = |cells: usize, cell: u32| {
        let px = u32::try_from(cells)
            .unwrap_or(u32::MAX)
            .saturating_mul(cell);
        u16::try_from(px).unwrap_or(u16::MAX)
    };
    Some(GridSize {
        rows,
        cols,
        cell_px: (metrics.width, metrics.height),
        pty_px: (span(cols, metrics.width), span(rows, metrics.height)),
    })
}

impl super::TerminalWidget {
    /// Connects the input method, then attaches the keyboard controller, the
    /// pointer and focus controllers and the scrollbar adjustment, in that
    /// order.
    pub(super) fn setup_event_controllers(&self) {
        self.install_im_context();
        self.install_key_controller();
        self.install_pointer_controllers();
        self.install_focus_controller();
        self.setup_scroll_adjustment();
    }

    /// The surface's size, scale or inset changed: re-measures the font when
    /// the scale moved, then resizes the grid to what fits below the inset.
    pub(super) fn on_geometry(&self, geometry: SurfaceGeometry) {
        let scale_moved = self
            .frame
            .font
            .get()
            .is_none_or(|font| font.scale != geometry.scale);
        if scale_moved {
            self.apply_font();
        } else {
            self.resize_grid();
        }
    }

    /// Builds the font spec from the pane's request at the surface's scale and
    /// hands it to the presenter; on success stores the metrics and feature
    /// set, then resizes the grid and redraws. A refused font keeps the
    /// previous one (or, for a pane that has none yet, falls back to
    /// [`FALLBACK_FAMILY`]) and is logged; the grid still follows the surface.
    /// Returns whether the presenter accepted it.
    pub(in crate::terminal_widget) fn apply_font(&self) -> bool {
        let request = self.font_request.borrow().clone();
        self.apply_font_request(request)
    }

    /// [`Self::apply_font`] with `request`, which becomes the pane's request
    /// only once the presenter accepted it: a refused one is not stored, so
    /// applying it again retries. Returns whether it was accepted.
    pub(in crate::terminal_widget) fn apply_font_request(
        &self,
        request: crate::font_request::FontRequest,
    ) -> bool {
        let Some(surface) = self.surface.borrow().clone() else {
            return false;
        };
        let (spec, scale) = self.font_spec_for(&surface, &request, self.font_zoom.get());
        let set = |spec: &FontSpec| {
            surface.with_presenter(|p| p.set_font(spec, &request.features, request.ligatures))
        };
        let refused = match set(&spec) {
            Ok(state) => {
                self.store_font(state.feature_set, request.ligatures, scale);
                *self.font_request.borrow_mut() = request;
                self.resize_grid();
                self.queue_draw();
                return true;
            }
            Err(e) => e,
        };
        log::warn!(
            "font {:?} at scale {scale} refused: {refused}",
            request.family
        );
        if self.frame.font.get().is_none() {
            // Without any font the pane would stay blank.
            let fallback = FontSpec {
                family: FALLBACK_FAMILY.to_owned(),
                ..spec
            };
            match set(&fallback) {
                Ok(state) => self.store_font(state.feature_set, request.ligatures, scale),
                Err(e) => {
                    if !FALLBACK_REFUSED_LOGGED.swap(true, Ordering::Relaxed) {
                        log::error!("the fallback font {FALLBACK_FAMILY:?} is refused too: {e}");
                    }
                }
            }
        } else if let Some(font) = self.frame.font.get() {
            // The previous font stays, measured at its old scale: stop treating this scale
            // as new, or every later geometry change would retry and skip the grid.
            self.frame.font.set(Some(AppliedFont { scale, ..font }));
        }
        self.resize_grid();
        self.queue_draw();
        false
    }

    /// The font spec for `request` at `zoom` and the surface's scale, with
    /// that scale (the integer widget scale before the surface has one).
    fn font_spec_for(
        &self,
        surface: &PaneSurface,
        request: &crate::font_request::FontRequest,
        zoom: FontZoom,
    ) -> (FontSpec, f64) {
        let geometry = surface.geometry();
        let scale = if geometry.scale > 0.0 {
            geometry.scale
        } else {
            f64::from(surface.scale_factor())
        };
        let ctx = surface.pango_context();
        let spec = request.spec(
            pangocairo::functions::context_get_resolution(&ctx),
            scale,
            zoom.factor(),
            FontRenderOptions::from_context(&ctx),
        );
        (spec, scale)
    }

    /// The `(cols, rows)` this pane's grid would have at `zoom`, at its
    /// current allocation and header inset: the new metrics through
    /// [`grid_for`], as [`Self::resize_grid`] will size it. `None` when the
    /// pane has no surface or size yet, or the font cannot be measured.
    pub(in crate::terminal_widget) fn grid_at_zoom(
        &self,
        zoom: FontZoom,
    ) -> Option<(usize, usize)> {
        let surface = self.surface.borrow().clone()?;
        let geometry = surface.geometry();
        let request = self.font_request.borrow().clone();
        let (spec, _) = self.font_spec_for(&surface, &request, zoom);
        let metrics = surface.with_presenter(|p| p.probe_metrics(&spec)).ok()?;
        grid_for(&metrics, &geometry).map(|grid| (grid.cols, grid.rows))
    }

    /// Records the font the presenter accepted.
    fn store_font(&self, feature_set: FeatureSetId, ligatures: bool, scale: f64) {
        self.frame.font.set(Some(AppliedFont {
            feature_set,
            ligatures,
            scale,
        }));
    }

    /// Cell metrics of the applied font, device px, read from the presenter
    /// (the only copy); `None` before a font was accepted. Never call it from
    /// the frame func, which runs with the presenter borrowed.
    pub(in crate::terminal_widget) fn cell_metrics(&self) -> Option<CellMetrics> {
        self.surface
            .borrow()
            .as_ref()?
            .with_presenter(|p| p.metrics())
    }

    /// [`tililix_core::split_fits`] for a `pane`-sized slot of this
    /// terminal's: each half becomes a surface of this one's scale with
    /// `inset` logical px on top, sized by [`grid_for`] exactly as
    /// [`Self::resize_grid`] will size it. True before the pane has a font or
    /// a surface.
    pub(in crate::terminal_widget) fn split_fits(
        &self,
        pane: (i32, i32),
        direction: tililix_core::SplitDirection,
        handle: i32,
        inset: i32,
    ) -> bool {
        let Some(metrics) = self.cell_metrics() else {
            return true;
        };
        let Some(scale) = self.surface.borrow().as_ref().map(|s| s.geometry().scale) else {
            return true;
        };
        tililix_core::split_fits(pane, direction, handle, |half| {
            let geometry = SurfaceGeometry {
                size_px: crate::pane_surface::device_size(half, scale),
                scale,
                top_inset_px: crate::pane_surface::inset_px(inset, scale),
            };
            grid_for(&metrics, &geometry).map_or((0, 0), |g| (g.cols, g.rows))
        })
    }

    /// Sizes the terminal (cell size first, so libghostty's pixel sizes use
    /// the new font) and then the PTY to the current font and geometry, in
    /// device px. A no-op when the grid did not change; a refused terminal
    /// resize is retried at the next geometry change. The snapshot is copied
    /// in the same terminal lock hold, so a draw whose try-lock then times out
    /// still shows the new grid. Pokes the search maintainer. Refreshes the
    /// surface's minimum size ([`tililix_core::MIN_PANE_COLS`] x [`tililix_core::MIN_PANE_ROWS`] cells) first, whatever the grid does.
    pub(in crate::terminal_widget) fn resize_grid(&self) {
        let Some(metrics) = self.cell_metrics() else {
            return;
        };
        let Some(surface) = self.surface.borrow().clone() else {
            return;
        };
        // Every font, zoom, scale and inset change lands here: the pane's
        // minimum size is refreshed whether or not the grid moves.
        surface.set_min_metrics(Some(metrics));
        let geometry = surface.geometry();
        let Some(grid) = grid_for(&metrics, &geometry) else {
            return;
        };
        if self.frame.grid.get() == Some(grid) {
            return;
        }
        let (cols, rows) = grid.pty_cells();
        let resized = self.resize_terminal_and_copy(|t| {
            t.set_cell_px(grid.cell_px)?;
            t.resize(rows, cols).map(|report| {
                if report.dropped_rows > 0 {
                    log::debug!(
                        "resize dropped {} rows below the cursor",
                        report.dropped_rows
                    );
                }
            })
        });
        match resized {
            Some(Ok(())) => log::debug!(
                "resize: {:?} px, inset {} px -> {}x{} cells",
                geometry.size_px,
                geometry.top_inset_px,
                grid.cols,
                grid.rows
            ),
            Some(Err(e)) => {
                log::warn!("terminal resize failed: {e}");
                return;
            }
            None => return,
        }
        // The PTY learns the grid once the terminal is released: resizing it
        // signals the child and needs no terminal access.
        let pty = {
            let pty_ref = self.io.pty_process.borrow();
            pty_ref
                .as_ref()
                .map(|pty| pty.resize(cols, rows, grid.pty_px.0, grid.pty_px.1))
        };
        if let Some(Err(e)) = pty {
            log::warn!("PTY resize failed: {e}");
        }
        self.frame.grid.set(Some(grid));
        self.note_grid(grid.cols, grid.rows);
        // The search maintainer sees the new grid.
        self.search_poke();
        self.sync_adjustment_from_terminal();
        self.queue_draw();
    }

    /// The grid just became `cols` × `rows`: shows the size hint when the
    /// tracker allows it, with the zoom while `set_zoom` re-applies the font.
    fn note_grid(&self, cols: usize, rows: usize) {
        let now = Instant::now();
        let changed = self.size_hint.borrow_mut().on_grid(cols, rows, now);
        if self.zoom_hint_pending.replace(false) {
            self.note_zoom(cols, rows, now);
        } else if changed.is_some() {
            self.emit_size_hint(tililix_core::size_hint_text(cols, rows, None));
        }
    }

    /// The pane zoomed and its grid is `cols` × `rows`: shows the zoom with
    /// the size, unless the pane is settling after being mapped.
    pub(in crate::terminal_widget) fn note_zoom(&self, cols: usize, rows: usize, now: Instant) {
        if self.size_hint.borrow().on_zoom(now) {
            let zoom = Some(self.font_zoom.get());
            self.emit_size_hint(tililix_core::size_hint_text(cols, rows, zoom));
        }
    }

    /// Emits `size-hint` from an idle: grids change during size allocation,
    /// where the tab must not show an overlay.
    fn emit_size_hint(&self, text: String) {
        let weak = self.obj().downgrade();
        glib::idle_add_local_once(move || {
            if let Some(widget) = weak.upgrade() {
                widget.emit_by_name::<()>("size-hint", &[&text]);
            }
        });
    }
}

#[cfg(test)]
mod grid_tests {
    use super::*;

    fn metrics(width: u32, height: u32) -> CellMetrics {
        CellMetrics {
            width,
            height,
            baseline: height * 3 / 4,
            underline_position: height * 7 / 8,
            underline_thickness: 1,
            strikethrough_position: height / 2,
            strikethrough_thickness: 1,
        }
    }

    fn geometry(size_px: (u32, u32), scale: f64, top_inset_px: u32) -> SurfaceGeometry {
        SurfaceGeometry {
            size_px,
            scale,
            top_inset_px,
        }
    }

    #[test]
    fn the_header_inset_takes_rows_off_the_grid() {
        let m = metrics(10, 20);
        let full = grid_for(&m, &geometry((800, 600), 1.0, 0)).expect("a grid");
        let split = grid_for(&m, &geometry((800, 600), 1.0, 34)).expect("a grid");
        assert_eq!((full.rows, full.cols), m.grid_size((800, 600), 0));
        assert_eq!((split.rows, split.cols), m.grid_size((800, 600), 34));
        assert!(split.rows < full.rows);
        assert_eq!(
            split.pty_px,
            (800, 560),
            "the PTY's pixels exclude the header"
        );
    }

    /// `kitten icat` divides these by the cell counts to get the cell size; the
    /// slivers around the grid would skew it (11x24 cells read as 11.1x24.6).
    #[test]
    fn the_pty_pixels_are_exactly_the_grid() {
        let m = metrics(11, 24);
        let grid = grid_for(&m, &geometry((1105, 789), 1.0, 34)).expect("a grid");
        assert_eq!((grid.cols, grid.rows), (100, 31));
        assert_eq!(grid.pty_px, (1100, 744));
    }

    #[test]
    fn the_cell_size_is_in_device_px() {
        let grid = grid_for(&metrics(13, 26), &geometry((1000, 750), 1.25, 0)).expect("a grid");
        assert_eq!(grid.cell_px, (13, 26));
    }

    #[test]
    fn a_surface_without_size_has_no_grid() {
        assert_eq!(
            grid_for(&metrics(10, 20), &geometry((0, 600), 1.0, 0)),
            None
        );
        assert_eq!(
            grid_for(&metrics(10, 20), &geometry((800, 0), 1.0, 0)),
            None
        );
    }

    #[test]
    fn huge_surfaces_saturate_the_pty_size() {
        let grid = grid_for(&metrics(1, 1), &geometry((70_000, 70_000), 1.0, 0)).expect("a grid");
        assert_eq!(grid.pty_px, (u16::MAX, u16::MAX));
        assert_eq!(grid.pty_cells(), (u16::MAX, u16::MAX));
    }
}
