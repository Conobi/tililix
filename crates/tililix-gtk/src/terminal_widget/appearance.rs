//! Fonts, colours, cursor style and unfocused-text appearance applied to a live pane.

use glib::subclass::types::ObjectSubclassIsExt;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

impl super::TerminalWidget {
    /// The renderer's cell height in pixels, once it has one.
    #[cfg(test)]
    pub(crate) fn cell_height(&self) -> Option<f64> {
        self.imp()
            .frame
            .renderer
            .borrow()
            .as_ref()
            .map(|r| r.cell_height())
    }

    /// Updates the renderer's font and resizes the terminal grid if cell dimensions changed.
    ///
    /// Called by the config hot-reload pipeline when `ConfigChange::FONT` is set.
    /// Remeasures cell dimensions via the renderer's `update_font`, and if they
    /// differ from the previous frame, resizes both the VT terminal and the PTY.
    pub(crate) fn apply_font_config(&self, family: &str, size: f64) {
        let imp = self.imp();
        let da = {
            let da_ref = imp.drawing_area.borrow();
            let Some(ref da) = *da_ref else { return };
            da.clone()
        };
        let pango_ctx = da.pango_context();

        let old_size = {
            let r = imp.frame.renderer.borrow();
            let Some(ref r) = *r else { return };
            (r.cell_width(), r.cell_height())
        };

        {
            let mut r = imp.frame.renderer.borrow_mut();
            if let Some(ref mut r) = *r {
                r.update_font(&pango_ctx, family, size);
            }
        }

        let new_size = {
            let r = imp.frame.renderer.borrow();
            let Some(ref r) = *r else { return };
            (r.cell_width(), r.cell_height())
        };

        if (new_size.0 - old_size.0).abs() > f64::EPSILON
            || (new_size.1 - old_size.1).abs() > f64::EPSILON
        {
            let width = da.width() as f64;
            let height = da.height() as f64;
            let cols = (width / new_size.0).max(1.0) as usize;
            let rows = (height / new_size.1).max(1.0) as usize;

            let resized = imp.with_terminal(LockSite::Other, |t| {
                t.set_cell_size(new_size.0 as u32, new_size.1 as u32);
                t.resize(rows, cols)
            });
            if let Some(Err(e)) = resized {
                log::warn!("terminal resize after font change failed: {e}");
            }

            let resize_result = {
                let pty_ref = imp.io.pty_process.borrow();
                pty_ref
                    .as_ref()
                    .map(|pty| pty.resize(cols as u16, rows as u16, width as u16, height as u16))
            };
            if let Some(Err(e)) = resize_result {
                log::warn!("PTY resize failed during font change: {e}");
            }
        }

        self.queue_draw();
    }

    /// Updates the renderer's default colors and sets VT palette overrides.
    pub(crate) fn apply_color_config(
        &self,
        fg: (f64, f64, f64),
        bg: (f64, f64, f64),
        cursor: (f64, f64, f64),
        colors: &tililix_core::ColorConfig,
    ) {
        // Kept so a context tint can be derived from the untinted background
        // without the caller having to re-resolve this pane's profile.
        *self.imp().base_colors.borrow_mut() = Some(colors.clone());
        self.write_colors(fg, bg, cursor, colors);
    }

    /// The background this pane's scheme asks for, before any context tint.
    pub(crate) fn base_background(&self) -> Option<tililix_core::HexColor> {
        self.imp()
            .base_colors
            .borrow()
            .as_ref()
            .map(|c| c.background)
    }

    /// Stores the pane's default background and queues a draw when it changed.
    ///
    /// The tab pushes it whenever the scheme, the context colour shown, the
    /// tint strength or the opacity moves; the header gradient reads it back,
    /// so the pane and the chrome above it come from one value.
    pub(crate) fn set_pane_background(&self, bg: tililix_core::PaneBackground) {
        if self.imp().pane_background.replace(Some(bg)) != Some(bg) {
            self.queue_draw();
        }
    }

    /// The last pushed background; `None` before the tab's first push.
    pub(crate) fn pane_background(&self) -> Option<tililix_core::PaneBackground> {
        self.imp().pane_background.get()
    }

    /// Pushes colours straight through to the renderer and the VT engine.
    fn write_colors(
        &self,
        fg: (f64, f64, f64),
        bg: (f64, f64, f64),
        cursor: (f64, f64, f64),
        colors: &tililix_core::ColorConfig,
    ) {
        let imp = self.imp();
        if let Some(ref mut r) = *imp.frame.renderer.borrow_mut() {
            r.set_default_colors(fg, bg, cursor);
        }
        imp.with_terminal(LockSite::Other, |t| {
            t.set_default_color_overrides(
                Some((
                    colors.foreground.r,
                    colors.foreground.g,
                    colors.foreground.b,
                )),
                Some((
                    colors.background.r,
                    colors.background.g,
                    colors.background.b,
                )),
            );
            // Only override the 16 ANSI palette colors (0-15) from the scheme.
            // Indices 16-255 stay as the standard xterm 256-color cube and
            // grayscale ramp — matching VTE-based terminals (Tilix, GNOME
            // Terminal) and preserving compatibility with programs that choose
            // specific 256-color indices (powerlevel10k, vim themes, etc.).
            for (i, hex) in colors.palette.iter().enumerate() {
                t.set_palette_override(i as u8, Some((hex.r, hex.g, hex.b)));
            }
        });
        *self.imp().scheme_color_profile.borrow_mut() =
            Some(tililix_core::context::SchemeColorProfile::from_color_config(colors));
        self.force_repaint();
    }

    /// Feeds a cursor-style DECSCUSR escape sequence to the terminal.
    ///
    /// Called by the config hot-reload pipeline when `ConfigChange::CURSOR` is set.
    /// Sends `\x1b[N q` where N is the DECSCUSR parameter for the given style.
    pub(crate) fn apply_cursor_config(&self, style: tililix_core::CursorStyle) {
        let param = style.decscusr_param();
        let escape = format!("\x1b[{param} q");
        self.imp()
            .with_terminal(LockSite::Other, |t| t.feed(escape.as_bytes()));
    }

    /// Updates appearance settings for unfocused pane rendering.
    pub(crate) fn apply_appearance_config(&self, transparency: f64, desaturation: f64) {
        let imp = self.imp();
        imp.config_unfocused_text_transparency.set(transparency);
        imp.config_unfocused_text_desaturation.set(desaturation);
        self.queue_draw();
    }

    /// Applies a color scheme from a resolved profile.
    ///
    /// Builds the renderer colors and full 256-color palette from the
    /// scheme, then pushes them to the terminal and renderer. Called by
    /// tab terminal creation and manual profile switching.
    pub(crate) fn apply_profile_scheme(&self, scheme: &tililix_core::ColorScheme) {
        let fg = scheme.foreground.to_f64();
        let bg = scheme.background.to_f64();
        let cursor = scheme.cursor.to_f64();
        let colors = tililix_core::ColorConfig {
            foreground: scheme.foreground,
            background: scheme.background,
            cursor: scheme.cursor,
            palette: scheme.palette,
        };
        self.apply_color_config(fg, bg, cursor, &colors);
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
            self.queue_draw();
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
