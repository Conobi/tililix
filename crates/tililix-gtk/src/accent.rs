//! The desktop accent colour, read from libadwaita for the `System` setting.

use tililix_core::accent::Rgb;

/// libadwaita's resolved accent: the user's GNOME accent where the platform
/// exposes one, else libadwaita's default blue.
pub(crate) fn system_rgb() -> Rgb {
    let rgba = libadwaita::StyleManager::default().accent_color_rgba();
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    (byte(rgba.red()), byte(rgba.green()), byte(rgba.blue()))
}

/// The fill of `window`'s accent, which its dialogs and the toasts no pane
/// sent wear: the focused pane's scheme accent, or libadwaita's under the
/// System setting.
pub(crate) fn window_rgb(window: &crate::window::Window) -> Rgb {
    window
        .chrome_accent()
        .map_or_else(system_rgb, |accent| accent.fill)
}

/// Resyncs every pane's accent when the desktop accent changes while the
/// setting is `System`. Connect once, at startup: the handler lives as long
/// as the default style manager and holds the app only weakly.
pub(crate) fn follow_system_accent(app: &crate::application::Application) {
    let weak = glib::prelude::ObjectExt::downgrade(app);
    libadwaita::StyleManager::default().connect_accent_color_rgba_notify(move |_| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        if app.notifications_global().accent_color == tililix_core::notify::AccentColor::System {
            crate::notifications::resync_soon(&app);
        }
    });
}

/// Gives every live pane its attention colour as the selection, at the
/// opacity that keeps its scheme's text legible. Legibility is measured
/// against the scheme's own background, not the context-tinted background
/// the pane may be painted with.
pub(crate) fn refresh_selections(app: &crate::application::Application) {
    let config = app.config();
    let themes = app.themes();
    for tab in app.tab_widgets_snapshot() {
        for pane in tab.registered_pane_ids() {
            let Some(terminal) = tab.terminal_for(pane) else {
                continue;
            };
            let scheme = tab.pane_scheme(pane, &config, &themes);
            let fill = tab.attention_rgb(pane, &config, &themes);
            let (fg, bg) = (scheme.foreground, scheme.background);
            let alpha =
                tililix_core::accent::selection_alpha((fg.r, fg.g, fg.b), (bg.r, bg.g, bg.b), fill);
            terminal.set_selection_color(fill, alpha);
        }
    }
}
