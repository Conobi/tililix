//! The drawing surface: the inner `DrawingArea`, its draw function and the
//! bench frame hooks.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::RefCell;
use tililix_core::bench::LockSite;
use tililix_core::CursorStyle;
use tililix_vt::PlacementIterator;

use crate::renderer::{RenderParams, TerminalRenderer};

/// The renderer and what it reuses between frames.
#[derive(Default)]
pub(in crate::terminal_widget) struct FrameState {
    /// The Pango/Cairo renderer (created lazily on first draw).
    pub(in crate::terminal_widget) renderer: RefCell<Option<TerminalRenderer>>,
    /// Reusable placement iterator for Kitty graphics rendering.
    pub(in crate::terminal_widget) placement_iter: RefCell<Option<PlacementIterator>>,
}

impl super::TerminalWidget {
    /// Creates the Kitty placement iterator, the inner `DrawingArea`, its
    /// bench frame hooks and its draw function, parents it to the widget and
    /// stores it. Called once, from `constructed`.
    pub(super) fn install_drawing_area(&self) {
        // Reusable placement iterator for Kitty graphics rendering.
        *self.frame.placement_iter.borrow_mut() = PlacementIterator::new().ok();

        let widget = self.obj();
        // --- Create the inner DrawingArea ---
        let da = gtk4::DrawingArea::new();
        da.set_cursor_from_name(Some("text"));
        da.set_hexpand(true);
        da.set_vexpand(true);
        da.set_parent(&*widget);

        // Bench: log each painted frame at the end of the frame
        // (after-paint), on whichever frame clock the pane is realized with.
        #[cfg(feature = "bench")]
        {
            let weak = widget.downgrade();
            da.connect_realize(move |da| {
                let (Some(widget), Some(clock)) = (weak.upgrade(), da.frame_clock()) else {
                    return;
                };
                let weak_inner = widget.downgrade();
                let handler = clock.connect_after_paint(move |clock| {
                    if let Some(widget) = weak_inner.upgrade() {
                        let imp = widget.imp();
                        imp.bench
                            .borrow_mut()
                            .on_after_paint(imp.pane_number.get(), clock);
                    }
                });
                widget.imp().bench.borrow_mut().watch_frames(clock, handler);
            });
            let weak = widget.downgrade();
            da.connect_unrealize(move |_| {
                if let Some(widget) = weak.upgrade() {
                    widget.imp().bench.borrow_mut().unwatch_frames();
                }
            });
        }

        // --- Draw function ---
        // We need a weak reference to the widget to access imp fields
        // from inside the draw closure.
        let weak_widget = widget.downgrade();
        da.set_draw_func(move |da, cr, width, height| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();
            #[cfg(feature = "bench")]
            if let Some(clock) = da.frame_clock() {
                imp.bench.borrow_mut().on_draw(clock.frame_counter());
            }
            let pango_ctx = da.pango_context();

            // Lazily create the renderer on first draw (needs PangoContext).
            // On first creation, synchronize the terminal grid size with
            // the actual window dimensions — connect_resize fires before
            // the renderer exists and silently skips.
            let mut renderer_ref = imp.frame.renderer.borrow_mut();
            let first_draw = renderer_ref.is_none();
            if first_draw {
                let font_family = imp.config_font_family.borrow();
                let font_size = imp.config_font_size.get();
                let mut renderer = TerminalRenderer::new(&pango_ctx, &font_family, font_size);
                renderer.set_default_colors(
                    imp.config_fg.get(),
                    imp.config_bg.get(),
                    imp.config_cursor_color.get(),
                );
                *renderer_ref = Some(renderer);
                log::debug!("renderer created lazily on first draw");
            }
            let Some(renderer) = renderer_ref.as_mut() else {
                return;
            };

            // Widget state the frame needs, read before taking the lock.
            let focused = imp.focus.has_focus.get();
            let blink_visible = imp.focus.cursor_blink_visible.get();
            let selection_abs = (
                *imp.sel.selection_start.borrow(),
                *imp.sel.selection_end.borrow(),
            );
            let hovered_url = imp
                .sel
                .hovered_url
                .borrow()
                .as_ref()
                .map(|h| (h.row, h.start_col, h.end_col));
            let selection_color = imp.selection_color.get();
            let (text_transparency, text_desaturation) = if focused {
                (0.0, 0.0)
            } else {
                (
                    imp.config_unfocused_text_transparency.get(),
                    imp.config_unfocused_text_desaturation.get(),
                )
            };
            let placement_iter_ref = imp.frame.placement_iter.borrow();

            // Until the renderer reads a snapshot, it paints from the live
            // terminal, so the frame is painted while the terminal is held.
            let first_grid = imp
                .with_terminal(LockSite::Draw, |terminal| {
                    let mut first_grid = None;
                    if first_draw {
                        // Cell size goes first so any resize below sizes
                        // libghostty's pixel dimensions with the real font.
                        terminal.set_cell_size(
                            renderer.cell_width() as u32,
                            renderer.cell_height() as u32,
                        );
                        let (rows, cols) = renderer.grid_size(f64::from(width), f64::from(height));
                        if rows > 0 && cols > 0 {
                            if let Err(e) = terminal.resize(rows, cols) {
                                log::warn!("first-draw resize to {cols}x{rows} failed: {e}");
                            }
                            first_grid = Some((rows, cols));
                        }
                    }

                    // Read cursor BEFORE screen to avoid aliasing issues with
                    // the internal UnsafeCell cache. `None` means the cursor is
                    // scrolled out of the viewport (e.g. browsing scrollback), so
                    // it must not be drawn — hence `cursor_present` gates below.
                    let cursor = terminal.cursor();
                    let cursor_present = cursor.is_some();
                    let (cursor_row, cursor_col) = cursor.unwrap_or((0, 0));
                    let cursor_blinking = terminal.cursor_blinking();
                    let cursor_visible = terminal.cursor_visible();
                    let cursor_style = if !focused {
                        // Unfocused: always show a hollow block cursor.
                        CursorStyle::BlockHollow
                    } else {
                        match terminal.cursor_style_raw() {
                            tililix_vt::ffi::GHOSTTY_CURSOR_STYLE_BAR => CursorStyle::Bar,
                            tililix_vt::ffi::GHOSTTY_CURSOR_STYLE_UNDERLINE => {
                                CursorStyle::Underline
                            }
                            tililix_vt::ffi::GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => {
                                CursorStyle::BlockHollow
                            }
                            _ => CursorStyle::Block,
                        }
                    };
                    let (_total, viewport_top, _len) = terminal.scrollbar_state();
                    let screen = terminal.screen();

                    // Convert absolute selection to viewport-relative, clipping
                    // to the visible region. Hide if entirely off-screen.
                    let selection = {
                        let vp = viewport_top as usize;
                        let vp_end = vp + terminal.rows();
                        match selection_abs {
                            (Some((sr, sc)), Some((er, ec))) => {
                                // Normalize so s <= e
                                let (sr, sc, er, ec) = if (sr, sc) <= (er, ec) {
                                    (sr, sc, er, ec)
                                } else {
                                    (er, ec, sr, sc)
                                };
                                // Entirely above or below viewport → no selection
                                if er < vp || sr >= vp_end {
                                    None
                                } else {
                                    // Clip to viewport bounds
                                    let vis_sr = sr.saturating_sub(vp);
                                    let vis_er = er
                                        .saturating_sub(vp)
                                        .min(terminal.rows().saturating_sub(1));
                                    let vis_sc = if sr < vp { 0 } else { sc };
                                    let vis_ec = if er >= vp_end {
                                        terminal.cols().saturating_sub(1)
                                    } else {
                                        ec
                                    };
                                    Some(((vis_sr, vis_sc), (vis_er, vis_ec)))
                                }
                            }
                            _ => None,
                        }
                    };

                    let params = RenderParams {
                        cursor_row,
                        cursor_col,
                        cursor_visible: cursor_present
                            && cursor_visible
                            && (!focused || !cursor_blinking || blink_visible),
                        cursor_style,
                        width: f64::from(width),
                        height: f64::from(height),
                        selection,
                        selection_color,
                        hovered_url,
                        viewport_top,
                        text_transparency,
                        text_desaturation,
                    };

                    renderer.render(
                        cr,
                        &pango_ctx,
                        screen,
                        &params,
                        terminal,
                        placement_iter_ref.as_ref(),
                    );
                    first_grid
                })
                .flatten();

            // The PTY learns the first grid once the terminal is released:
            // resizing it signals the child and needs no terminal access.
            if let Some((rows, cols)) = first_grid {
                if let Some(pty) = imp.io.pty_process.borrow().as_ref() {
                    let _ = pty.resize(cols as u16, rows as u16, width as u16, height as u16);
                }
            }
        });

        *self.drawing_area.borrow_mut() = Some(da);
    }

    /// Request a redraw of the inner drawing area.
    pub(super) fn queue_draw(&self) {
        let da_ref = self.drawing_area.borrow();
        if let Some(da) = da_ref.as_ref() {
            da.queue_draw();
        }
    }
}
