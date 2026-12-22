//! Fonts, colours, cursor style and unfocused-text appearance applied to a live pane.

use glib::prelude::ObjectExt;
use glib::subclass::types::ObjectSubclassIsExt;
use tililix_core::bench::LockSite;
use tililix_render::types::SrgbAlpha;

use tililix_engine::engine::{CursorDefault, DefaultColours};
use tililix_engine::parser::{CursorShape, Rgb};
use tililix_term::term::Term;

use crate::font_request::FontRequest;

/// The cursor DECSCUSR 0 restores for a profile's style: blinking block, bar and underline;
/// hollow is a steady block. Mirrors `CursorStyle::decscusr_param`.
pub(crate) fn profile_cursor(style: tililix_core::CursorStyle) -> CursorDefault {
    use tililix_core::CursorStyle;
    let (shape, blink) = match style {
        CursorStyle::Block => (CursorShape::Block, true),
        CursorStyle::Bar => (CursorShape::Bar, true),
        CursorStyle::Underline => (CursorShape::Underline, true),
        CursorStyle::BlockHollow => (CursorShape::Block, false),
    };
    CursorDefault {
        shape,
        blink: Some(blink),
    }
}

/// Makes `style` the terminal's cursor now and the one `CSI 0 q` restores.
pub(crate) fn write_profile_cursor(term: &mut Term, style: tililix_core::CursorStyle) {
    term.set_default_cursor(profile_cursor(style));
    term.feed(format!("\x1b[{} q", style.decscusr_param()).as_bytes());
}

impl super::TerminalWidget {
    /// The cell height in logical px (may be fractional), once a font is applied.
    #[cfg(test)]
    pub(crate) fn cell_height(&self) -> Option<f64> {
        let scale = self.imp().frame.font.get()?.scale;
        self.imp()
            .cell_metrics()
            .map(|metrics| metrics.logical(scale).1)
    }

    /// Applies a profile's font, feature switches and ligature switch. The
    /// presenter re-shapes from the next frame and the grid follows a new cell
    /// size. Called at pane creation, on profile apply and on hot reload.
    pub(crate) fn apply_font_config(&self, profile: &tililix_core::Profile) {
        let imp = self.imp();
        let request = FontRequest::from_profile(profile);
        *imp.wanted_font.borrow_mut() = Some(request.clone());
        if imp.frame.font.get().is_some() && *imp.font_request.borrow() == request {
            return;
        }
        imp.apply_font_request(request);
    }

    /// This pane's zoom over its profile's font size.
    pub(crate) fn font_zoom(&self) -> tililix_core::FontZoom {
        self.imp().font_zoom.get()
    }

    /// One step bigger, up to [`tililix_core::FontZoom::MAX`].
    pub(crate) fn zoom_in(&self) {
        self.set_zoom(self.font_zoom().zoom_in());
    }

    /// One step smaller, down to [`tililix_core::FontZoom::MIN`].
    pub(crate) fn zoom_out(&self) {
        self.set_zoom(self.font_zoom().zoom_out());
    }

    /// Back to the profile's size.
    pub(crate) fn zoom_reset(&self) {
        self.set_zoom(self.font_zoom().reset());
    }

    /// Re-applies the font at `zoom`, so cell metrics, the terminal and the
    /// PTY follow; a zoom the presenter refuses is dropped and the pane keeps
    /// its previous one. A zoom that makes the font larger is refused, with a
    /// `zoom-refused` signal, when the pane's grid at its current allocation
    /// would fall under [`tililix_core::MIN_PANE_COLS`] x
    /// [`tililix_core::MIN_PANE_ROWS`]; one that does not is always applied.
    /// The size hint shows the zoom once, with the new grid or, when the grid
    /// did not change, the current one. The pane's indicators are re-rendered
    /// (zoom reset item).
    fn set_zoom(&self, zoom: tililix_core::FontZoom) {
        let imp = self.imp();
        let current = imp.font_zoom.get();
        if current == zoom {
            return;
        }
        let grows = zoom > current;
        let grid_after = if grows { imp.grid_at_zoom(zoom) } else { None };
        if !tililix_core::zoom_allowed(grows, grid_after) {
            self.emit_by_name::<()>("zoom-refused", &[]);
            return;
        }
        let previous = imp.font_zoom.replace(zoom);
        // A grid change during the re-apply shows the hint and clears this.
        imp.zoom_hint_pending.set(true);
        let applied = imp.apply_font();
        let grid_unchanged = imp.zoom_hint_pending.replace(false);
        if !applied {
            imp.font_zoom.set(previous);
            return;
        }
        if let (true, Some(grid)) = (grid_unchanged, imp.frame.grid.get()) {
            imp.note_zoom(grid.cols, grid.rows, std::time::Instant::now());
        }
        crate::notifications::resync_default();
    }

    /// Re-applies the pane's font after a font configuration change: the profile's request
    /// first, even one refused before, then the last accepted one. The applied font is
    /// forgotten first (its grid is gone), so when both are refused the pane falls back to the
    /// fallback family instead of keeping a dropped grid.
    pub(crate) fn reload_font(&self) {
        let imp = self.imp();
        imp.frame.font.set(None);
        let wanted = imp.wanted_font.borrow().clone();
        let retry = wanted.filter(|wanted| *wanted != *imp.font_request.borrow());
        if let Some(wanted) = retry {
            if imp.apply_font_request(wanted) {
                return;
            }
        }
        imp.apply_font();
    }

    /// The family the app's font system matched for the font this pane last applied (not a
    /// pending request), at its applied scale and zoom; None before a font was applied.
    /// Test-only.
    #[cfg(test)]
    pub(crate) fn resolved_font_family(&self) -> Option<String> {
        use gtk4::prelude::WidgetExt;
        let imp = self.imp();
        let scale = imp.frame.font.get()?.scale;
        let surface = imp.surface.borrow().clone()?;
        let ctx = surface.pango_context();
        let spec = imp.font_request.borrow().spec(
            pangocairo::functions::context_get_resolution(&ctx),
            scale,
            imp.font_zoom.get().factor(),
            tililix_render::types::FontRenderOptions::from_context(&ctx),
        );
        let app = crate::gl_context::app_gl()?;
        let mut fonts = app.fonts();
        let grid = fonts.acquire(&spec).ok()?;
        fonts.family(&grid)
    }

    /// Makes `colors` the VT engine's defaults; the renderer reads the
    /// effective ones (a program's, where it set some) back from the snapshot.
    /// The find card follows them too.
    pub(crate) fn apply_color_config(&self, colors: &tililix_core::ColorConfig) {
        // Kept so a context tint can be derived from the untinted background
        // without the caller having to re-resolve this pane's profile.
        *self.imp().base_colors.borrow_mut() = Some(colors.clone());
        self.write_colors(colors);
        // The find card wears this pane's scheme.
        self.imp().update_card_style();
    }

    /// The background the pane's tint is mixed over: its scheme's, or the one
    /// a program set (OSC 11) until it resets it. `None` before a scheme.
    pub(crate) fn base_background(&self) -> Option<tililix_core::HexColor> {
        let imp = self.imp();
        let scheme = imp.base_colors.borrow().as_ref().map(|c| c.background)?;
        Some(imp.terminal_background.get().unwrap_or(scheme))
    }

    /// Stores the pane's default background and, when it changed, makes it
    /// the surface's fallback colour and queues a draw.
    ///
    /// The tab pushes it whenever the scheme, the context colour shown, the
    /// tint strength or the opacity moves; the header gradient reads it back,
    /// so the pane and the chrome above it come from one value. As the
    /// fallback it also fills a pane that was never drawn (the thumbnail or
    /// preview of a hidden tab).
    pub(crate) fn set_pane_background(&self, bg: tililix_core::PaneBackground) {
        let imp = self.imp();
        if imp.pane_background.replace(Some(bg)) == Some(bg) {
            return;
        }
        let fallback = SrgbAlpha {
            rgb: [bg.rgb.r, bg.rgb.g, bg.rgb.b],
            alpha: bg.alpha,
        };
        imp.frame.fallback.set(Some(fallback));
        match imp.surface.borrow().as_ref() {
            // The setter queues the draw.
            Some(surface) => surface.set_fallback_background(fallback),
            None => imp.queue_draw(),
        }
    }

    /// The last pushed background; `None` before the tab's first push.
    pub(crate) fn pane_background(&self) -> Option<tililix_core::PaneBackground> {
        self.imp().pane_background.get()
    }

    /// Pushes `colors` to the VT engine (see [`write_terminal_colors`]), then redraws.
    /// The background is read back at once, so the tab's next push mixes the
    /// new scheme's (or a program's that survives it), not the last frame's.
    fn write_colors(&self, colors: &tililix_core::ColorConfig) {
        let imp = self.imp();
        let background = imp.with_terminal(LockSite::Other, |t| {
            write_terminal_colors(t, colors);
            t.engine().colours().bg
        });
        if let Some(Rgb { r, g, b }) = background {
            imp.terminal_background
                .set(Some(tililix_core::HexColor { r, g, b }));
        }
        *imp.scheme_color_profile.borrow_mut() =
            Some(tililix_core::context::SchemeColorProfile::from_color_config(colors));
        self.force_repaint();
    }

    /// The cursor shape of the last copied snapshot. Test-only.
    #[cfg(test)]
    pub(crate) fn snapshot_cursor_shape(&self) -> Option<tililix_render::compat::CursorShape> {
        self.imp().snapshot().cursor().map(|cursor| cursor.shape)
    }

    /// The pane runs `profile`'s shaders from now on (spawn, profile switch, hot reload): the
    /// registry keeps every shader that is the same file with the same code. Does nothing when
    /// neither the profile nor its animation mode changed.
    pub(crate) fn apply_shader_profile(&self, profile_name: &str, profile: &tililix_core::Profile) {
        self.imp().set_shader(
            Some(profile_name.to_owned()),
            profile.custom_shader_animation,
        );
    }

    /// The pane's stack or a shader of it changed (linked, failed, skipped, restarted):
    /// forgets its settle spec, re-decides its animation and redraws; a running shader has its
    /// tab measure the layout.
    pub(crate) fn on_shader_chain_changed(&self) {
        let imp = self.imp();
        imp.frame.settle_spec.take();
        imp.update_animation();
        imp.queue_draw();
        // Layout measures skip tabs without a running shader: one that starts needs one.
        if crate::shaders::registry().pane_running(self) {
            use gtk4::prelude::*;
            if let Some(tab) = self
                .ancestor(crate::tab::TabWidget::static_type())
                .and_downcast::<crate::tab::TabWidget>()
            {
                tab.refresh_shader_layout();
            }
        }
    }

    /// Feeds the profile's cursor style (`\x1b[N q`) and makes it the terminal's default
    /// cursor (what `CSI 0 q` restores) when it differs from the one last applied, so the
    /// relayouts that re-apply every pane's profile never override a shape the program set. `force` (a config reload) feeds it anyway: the edited config wins over
    /// the program's shape.
    pub(crate) fn apply_cursor_config(&self, style: tililix_core::CursorStyle, force: bool) {
        if self.imp().applied_cursor_style.replace(Some(style)) == Some(style) && !force {
            return;
        }
        self.imp()
            .with_terminal(LockSite::Other, |t| write_profile_cursor(t, style));
    }

    /// Updates appearance settings for unfocused pane rendering.
    pub(crate) fn apply_appearance_config(&self, transparency: f64, desaturation: f64) {
        let imp = self.imp();
        imp.config_unfocused_text_transparency.set(transparency);
        imp.config_unfocused_text_desaturation.set(desaturation);
        imp.queue_draw();
    }

    /// Applies a resolved profile's colour scheme to the VT engine. Called by
    /// tab terminal creation and manual profile switching.
    pub(crate) fn apply_profile_scheme(&self, scheme: &tililix_core::ColorScheme) {
        self.apply_color_config(&tililix_core::ColorConfig {
            foreground: scheme.foreground,
            background: scheme.background,
            cursor: scheme.cursor,
            palette: scheme.palette,
        });
    }

    /// Paints the selection in `rgb` at `alpha`; redraws only on a change.
    pub(crate) fn set_selection_color(&self, rgb: (u8, u8, u8), alpha: f64) {
        let (r, g, b) = rgb;
        let rgba = (
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
            alpha,
        );
        if self.imp().selection_color.replace(rgba) != rgba {
            self.imp().queue_draw();
        }
    }

    /// The selection overlay RGBA the next frame will paint.
    #[cfg(test)]
    pub(crate) fn selection_color(&self) -> (f64, f64, f64, f64) {
        self.imp().selection_color.get()
    }

    /// Returns the cached SchemeColorProfile for context color harmonization.
    pub(crate) fn scheme_color_profile(&self) -> Option<tililix_core::context::SchemeColorProfile> {
        self.imp().scheme_color_profile.borrow().clone()
    }
}

/// The engine's default colours for `colors`: what cells draw with and OSC 10/11/12/4 queries
/// report until a program sets its own. Only the 16 ANSI entries come from the scheme; 16-255
/// stay the xterm cube and grey ramp, as in VTE terminals (Tilix, GNOME Terminal), for programs
/// that pick fixed 256-colour indices. The scheme's own background is reported, not the
/// context-tinted one the pane paints.
pub(crate) fn default_colours_of(colors: &tililix_core::ColorConfig) -> DefaultColours {
    let rgb = |c: tililix_core::HexColor| Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    };
    DefaultColours {
        ansi: colors.palette.map(rgb),
        foreground: rgb(colors.foreground),
        background: rgb(colors.background),
        cursor: Some(rgb(colors.cursor)),
    }
}

/// Makes the scheme's colours the terminal's defaults (see [`default_colours_of`]); colours a
/// program set survive.
pub(crate) fn write_terminal_colors(t: &mut Term, colors: &tililix_core::ColorConfig) {
    if let Err(e) = t.set_default_colours(default_colours_of(colors)) {
        log::warn!("the scheme colours were refused: {e}");
    }
}

#[cfg(test)]
mod scheme_color_tests {
    use super::*;
    use tililix_core::HexColor;
    use tililix_term::term::TermConfig;

    /// A pane's terminal reports its scheme's colours to colour queries.
    #[test]
    fn the_terminal_reports_the_scheme_colours() {
        let hex = |r, g, b| HexColor { r, g, b };
        let mut palette = [hex(0, 0, 0); 16];
        palette[1] = hex(0xbf, 0x61, 0x6a);
        let colors = tililix_core::ColorConfig {
            foreground: hex(0xc0, 0xc5, 0xce),
            background: hex(0x2b, 0x30, 0x3b),
            cursor: hex(0xff, 0x88, 0x00),
            palette,
        };
        let mut t = Term::new(TermConfig::test(4, 20)).expect("terminal");
        write_terminal_colors(&mut t, &colors);
        let reported = t.engine().colours();
        assert_eq!(
            reported.fg,
            Rgb {
                r: 0xc0,
                g: 0xc5,
                b: 0xce
            }
        );
        assert_eq!(
            reported.bg,
            Rgb {
                r: 0x2b,
                g: 0x30,
                b: 0x3b
            }
        );
        assert_eq!(
            reported.cursor,
            Some(Rgb {
                r: 0xff,
                g: 0x88,
                b: 0x00
            })
        );
        assert_eq!(
            reported.palette[1],
            Rgb {
                r: 0xbf,
                g: 0x61,
                b: 0x6a
            }
        );
        assert_eq!(
            reported.palette[231],
            Rgb {
                r: 0xff,
                g: 0xff,
                b: 0xff
            },
            "xterm cube past the scheme"
        );
    }

    #[test]
    fn each_profile_cursor_maps_to_the_default_cursor_decscusr_zero_restores() {
        use tililix_core::CursorStyle;
        let of = |style| {
            let cursor = profile_cursor(style);
            (cursor.shape, cursor.blink)
        };
        assert_eq!(of(CursorStyle::Block), (CursorShape::Block, Some(true)));
        assert_eq!(of(CursorStyle::Bar), (CursorShape::Bar, Some(true)));
        assert_eq!(
            of(CursorStyle::Underline),
            (CursorShape::Underline, Some(true))
        );
        assert_eq!(
            of(CursorStyle::BlockHollow),
            (CursorShape::Block, Some(false))
        );
    }

    #[test]
    fn csi_zero_q_restores_the_profile_cursor() {
        use tililix_core::CursorStyle;
        let mut t = Term::new(TermConfig::test(4, 20)).expect("terminal");
        write_profile_cursor(&mut t, CursorStyle::Underline);
        t.feed(b"\x1b[5 q\x1b[0 q");
        let cursor = t.engine().cursor();
        assert_eq!(cursor.shape, CursorShape::Underline);
        assert!(cursor.blinking);
    }

    #[test]
    fn a_profile_switch_changes_what_decscusr_zero_restores() {
        use tililix_core::CursorStyle;
        let mut t = Term::new(TermConfig::test(4, 20)).expect("terminal");
        write_profile_cursor(&mut t, CursorStyle::Underline);
        write_profile_cursor(&mut t, CursorStyle::Bar);
        t.feed(b"\x1b[2 q\x1b[0 q");
        let cursor = t.engine().cursor();
        assert_eq!(cursor.shape, CursorShape::Bar);
        assert!(cursor.blinking);
    }
}
