//! Fonts, colours, cursor style and unfocused-text appearance applied to a live pane.

use glib::subclass::types::ObjectSubclassIsExt;
use tililix_core::bench::LockSite;
use tililix_render::types::{FeatureSetting, FontRenderOptions, FontSpec, SrgbAlpha};

/// A pane's font as its profile asks for it; becomes a `FontSpec` at the
/// surface's current scale and the pane's zoom. The zoom stays out of the
/// request, so profile comparisons ignore it and a profile edit re-applies
/// with the pane's zoom on top.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::terminal_widget) struct FontRequest {
    pub(in crate::terminal_widget) family: String,
    /// Points, at the widget Pango context's resolution.
    pub(in crate::terminal_widget) points: f64,
    pub(in crate::terminal_widget) features: Vec<FeatureSetting>,
    pub(in crate::terminal_widget) ligatures: bool,
}

impl FontRequest {
    /// The profile's family, size, feature switches (tag order) and ligature switch.
    pub(in crate::terminal_widget) fn from_profile(profile: &tililix_core::Profile) -> Self {
        Self {
            family: profile.font_family.clone(),
            points: profile.font_size,
            features: profile
                .font_features
                .iter()
                .map(|(tag, on)| FeatureSetting {
                    tag: tag.bytes(),
                    on: *on,
                })
                .collect(),
            ligatures: profile.ligatures,
        }
    }

    /// The spec at `scale` with the points multiplied by `zoom` (a
    /// [`tililix_core::FontZoom::factor`]); a `dpi` ≤ 0 (context resolution
    /// unset) reads as 96.
    pub(in crate::terminal_widget) fn spec(
        &self,
        dpi: f64,
        scale: f64,
        zoom: f64,
        options: FontRenderOptions,
    ) -> FontSpec {
        let dpi = if dpi > 0.0 { dpi } else { 96.0 };
        FontSpec::new(&self.family, self.points * zoom, dpi, scale, options)
    }
}

impl Default for FontRequest {
    fn default() -> Self {
        Self::from_profile(&tililix_core::Profile::default())
    }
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
    /// its previous one. The size hint shows the zoom once, with the new grid
    /// or, when the grid did not change, the current one. The pane's
    /// indicators are re-rendered (zoom reset item).
    fn set_zoom(&self, zoom: tililix_core::FontZoom) {
        let imp = self.imp();
        let previous = imp.font_zoom.replace(zoom);
        if previous == zoom {
            return;
        }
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

    /// The family the app's font system matched for this pane's current request at its
    /// current scale (the pane draws with that entry); None before a font was applied.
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
            FontRenderOptions::from_context(&ctx),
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
            t.reported_colors().background
        });
        if let Some(Some((r, g, b))) = background {
            imp.terminal_background
                .set(Some(tililix_core::HexColor { r, g, b }));
        }
        *imp.scheme_color_profile.borrow_mut() =
            Some(tililix_core::context::SchemeColorProfile::from_color_config(colors));
        self.force_repaint();
    }

    /// The cursor shape of the last copied snapshot. Test-only.
    #[cfg(test)]
    pub(crate) fn snapshot_cursor_shape(&self) -> Option<tililix_vt::snapshot::CursorShape> {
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

    /// Feeds the profile's cursor style (`\x1b[N q`) when it differs from the one last
    /// applied, so the relayouts that re-apply every pane's profile never override a shape
    /// the program set. `force` (a config reload) feeds it anyway: the edited config wins over
    /// the program's shape.
    pub(crate) fn apply_cursor_config(&self, style: tililix_core::CursorStyle, force: bool) {
        if self.imp().applied_cursor_style.replace(Some(style)) == Some(style) && !force {
            return;
        }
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

/// Makes the scheme's colours libghostty's defaults: what cells draw with and
/// OSC 10/11/12/4 queries report until a program sets its own. Only the 16
/// ANSI entries come from the scheme; 16-255 stay the xterm cube and grey
/// ramp, as in VTE terminals (Tilix, GNOME Terminal), for programs that pick
/// fixed 256-colour indices. The scheme's own background is reported, not the
/// context-tinted one the pane paints.
fn write_terminal_colors(t: &mut tililix_vt::Terminal, colors: &tililix_core::ColorConfig) {
    let rgb = |c: tililix_core::HexColor| (c.r, c.g, c.b);
    let (fg, bg, cursor) = (
        rgb(colors.foreground),
        rgb(colors.background),
        rgb(colors.cursor),
    );
    t.set_default_colors(fg, bg, Some(cursor), &colors.palette.map(rgb));
}

#[cfg(test)]
mod scheme_color_tests {
    use super::*;
    use tililix_core::HexColor;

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
        let mut t = tililix_vt::Terminal::new(4, 20, 0).expect("terminal");
        write_terminal_colors(&mut t, &colors);
        let reported = t.reported_colors();
        assert_eq!(reported.foreground, Some((0xc0, 0xc5, 0xce)));
        assert_eq!(reported.background, Some((0x2b, 0x30, 0x3b)));
        assert_eq!(reported.cursor, Some((0xff, 0x88, 0x00)));
        let palette = reported.palette.expect("palette");
        assert_eq!(palette[1], (0xbf, 0x61, 0x6a));
        assert_eq!(
            palette[231],
            (0xff, 0xff, 0xff),
            "xterm cube past the scheme"
        );
    }
}

#[cfg(test)]
mod font_request_tests {
    use super::*;
    use tililix_core::FeatureTag;
    use tililix_render::types::{FeatureSetting, FontRenderOptions, FontSpec};

    #[test]
    fn a_profile_s_switches_and_ligatures_reach_the_request() {
        let mut profile = tililix_core::Profile {
            font_family: "Fira Code".into(),
            font_size: 11.0,
            ligatures: false,
            ..tililix_core::Profile::default()
        };
        profile
            .font_features
            .insert(FeatureTag::parse("zero").expect("a valid tag"), true);
        profile
            .font_features
            .insert(FeatureTag::parse("ss01").expect("a valid tag"), false);

        let request = FontRequest::from_profile(&profile);

        assert_eq!(request.family, "Fira Code");
        assert_eq!(request.points, 11.0);
        assert!(!request.ligatures);
        assert_eq!(
            request.features,
            vec![
                FeatureSetting {
                    tag: *b"ss01",
                    on: false
                },
                FeatureSetting {
                    tag: *b"zero",
                    on: true
                },
            ],
            "tag order, switches kept as written"
        );
    }

    #[test]
    fn the_spec_is_in_device_px_and_an_unset_resolution_reads_96_dpi() {
        let request = FontRequest {
            family: "Fira Code".into(),
            points: 12.0,
            features: Vec::new(),
            ligatures: true,
        };
        let spec = request.spec(-1.0, 1.5, 1.0, FontRenderOptions::default());
        assert_eq!(
            spec,
            FontSpec::new("Fira Code", 12.0, 96.0, 1.5, FontRenderOptions::default())
        );
        assert!(
            (spec.size_px - 24.0).abs() < 1e-9,
            "12 pt at 96 dpi × 1.5 = 24 px"
        );
    }

    #[test]
    fn the_zoom_multiplies_the_points_but_not_the_request() {
        let request = FontRequest {
            family: "Fira Code".into(),
            points: 10.0,
            features: Vec::new(),
            ligatures: true,
        };
        let zoom = tililix_core::FontZoom::from_percent(130);
        let spec = request.spec(96.0, 1.0, zoom.factor(), FontRenderOptions::default());
        assert_eq!(
            spec,
            FontSpec::new("Fira Code", 13.0, 96.0, 1.0, FontRenderOptions::default())
        );
        assert_eq!(request.points, 10.0, "the profile's size is kept");
    }
}
