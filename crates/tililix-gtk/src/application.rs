//! Tililix GApplication subclass.
//!
//! Wraps [`libadwaita::Application`] to provide the main application
//! lifecycle: activation, window creation, and single-instance management.

use tililix_core::color::{oklab_to_srgb, srgb_to_oklab};

/// Generates OKLab-interpolated stops between two colors.
#[allow(clippy::too_many_arguments)]
fn interpolate_stops(
    r1: f64,
    g1: f64,
    b1: f64,
    pos1: f64,
    r2: f64,
    g2: f64,
    b2: f64,
    pos2: f64,
    count: usize,
) -> Vec<GradientStop> {
    let (l1, a1, b1_ok) = srgb_to_oklab(r1, g1, b1);
    let (l2, a2, b2_ok) = srgb_to_oklab(r2, g2, b2);
    (1..count)
        .map(|i| {
            let t = i as f64 / count as f64;
            let l = l1 + (l2 - l1) * t;
            let a = a1 + (a2 - a1) * t;
            let ob = b1_ok + (b2_ok - b1_ok) * t;
            let (r, g, b) = oklab_to_srgb(l, a, ob);
            GradientStop {
                r,
                g,
                b,
                position: pos1 + (pos2 - pos1) * t,
            }
        })
        .collect()
}

/// A color stop for the header bar gradient.
///
/// Each stop has an RGB color (in `[0.0, 1.0]`) and a horizontal position
/// (as a percentage `0.0..=100.0`) within the header bar.
#[derive(Debug, Clone)]
pub(crate) struct GradientStop {
    /// Red channel (0.0..=1.0).
    pub r: f64,
    /// Green channel (0.0..=1.0).
    pub g: f64,
    /// Blue channel (0.0..=1.0).
    pub b: f64,
    /// Horizontal position in the header (0.0..=100.0 percent).
    pub position: f64,
}

/// Whether the default profile's theme, looked up in `themes`, has a dark background.
pub(crate) fn is_default_profile_dark(
    config: &tililix_core::Config,
    themes: &tililix_core::ThemeLibrary,
) -> bool {
    let scheme_name = config
        .profiles
        .get(&config.default_profile)
        .map(|p| p.color_scheme.as_str())
        .unwrap_or(tililix_core::DEFAULT_SCHEME);
    let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(scheme_name, themes);
    let (r, g, b) = scheme.background.to_f64();
    tililix_core::color::is_dark_background(r, g, b)
}

/// The desktop's brightness as libadwaita saw it before the first `apply_color_scheme`, which
/// forces it from the default profile's theme and makes `is_dark()` follow that theme.
static DESKTOP_DARK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether the desktop prefers dark; the live `is_dark()` when startup has not recorded it.
fn desktop_is_dark() -> bool {
    DESKTOP_DARK
        .get()
        .copied()
        .unwrap_or_else(|| libadwaita::StyleManager::default().is_dark())
}

/// A profile for a new setup or a new Preferences entry: the default, with the theme chosen
/// by the desktop's brightness at creation (never switched afterwards).
pub(crate) fn new_profile() -> tililix_core::Profile {
    tililix_core::Profile {
        color_scheme: tililix_core::default_scheme_for(desktop_is_dark()).to_owned(),
        ..tililix_core::Profile::default()
    }
}

/// Derives ForceDark/ForceLight from the default profile's theme.
fn default_profile_color_scheme(
    config: &tililix_core::Config,
    themes: &tililix_core::ThemeLibrary,
) -> libadwaita::ColorScheme {
    if is_default_profile_dark(config, themes) {
        libadwaita::ColorScheme::ForceDark
    } else {
        libadwaita::ColorScheme::ForceLight
    }
}

/// Forces libadwaita's light/dark mode from the default profile's theme and returns the
/// manager it set.
///
/// Set on the default manager: it is a separate object from `StyleManager::for_display`, which
/// does not propagate to it, so a reader of `default()` (the setup's theme step, the accent
/// colour) would keep following the desktop. Setting it propagates to every display.
fn apply_color_scheme(
    config: &tililix_core::Config,
    themes: &tililix_core::ThemeLibrary,
) -> libadwaita::StyleManager {
    let style_manager = libadwaita::StyleManager::default();
    DESKTOP_DARK.get_or_init(|| style_manager.is_dark());
    style_manager.set_color_scheme(default_profile_color_scheme(config, themes));
    style_manager
}

/// `slug` as one CSS identifier fragment: ASCII letters, digits, `-`, `_` and non-ASCII
/// characters as they are, anything else as a CSS hex escape, so a theme file name can never
/// close a selector or start a rule of its own.
fn css_ident(slug: &str) -> String {
    slug.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii() {
                c.to_string()
            } else {
                format!("\\{:x} ", u32::from(c))
            }
        })
        .collect()
}

/// Builds the display-wide chrome CSS: the rules every Tililix window shares.
///
/// One provider serves every window, so nothing here may depend on a pane's
/// scheme or on which pane has focus — a colour written into it would follow
/// whichever window repainted last. Every theme `themes` lists (the `tililix`
/// fallback included) gets its `scheme-<slug>` class rule, for its foreground;
/// the provider is reloaded when the library changes. The pane background is
/// the renderer's, so no rule here paints one. Everything derived
/// from a window's focused pane — header foreground, gradient, popover palette
/// — lives in that window's own stylesheet. See [`build_window_css`].
///
/// Everything that repaints the window from the terminal palette is scoped to
/// [`crate::window::TILILIX_WINDOW_CLASS`]. Unscoped, `window { background:
/// transparent }` also reaches the dialogs GTK opens on our behalf — the color
/// chooser rendered see-through because of exactly that.
///
/// The tab rules settle two inconsistencies of the stock stylesheet under our
/// gradient: separators are hidden outright (libadwaita fades only the ones
/// adjacent to the selected tab, so they appeared at some positions and not
/// others), and the selected tab gets a stronger fill plus an outline, since
/// the stock 10%-of-`currentColor` fill is invisible over a tinted tab.
///
/// Resting tabs get a wash of their own at half the strength of the hover
/// state, which gives every tab an edge now that the separators are gone. It
/// is keyed on `currentColor`, so it darkens a tab sitting on the light end of
/// a gradient and lightens one on the dark end. The `:hover` and `:selected`
/// rules are more specific and still win. A lone tab keeps no wash at all —
/// there is nothing to tell it apart from.
fn build_chrome_css(themes: &tililix_core::ThemeLibrary) -> String {
    let mut scheme_rules = String::new();
    for scheme in themes.listed(|_| ()) {
        let slug = css_ident(&scheme.name);
        let (br, bg_f, bb) = scheme.background.to_f64();
        let sfg = if tililix_core::color::is_dark_background(br, bg_f, bb) {
            "white"
        } else {
            "black"
        };
        scheme_rules.push_str(&format!(
            "window.{win} .scheme-{slug} {{ color: {sfg}; }} ",
            win = crate::window::TILILIX_WINDOW_CLASS,
        ));
    }

    let win = crate::window::TILILIX_WINDOW_CLASS;

    format!(
        "window.{win}, window.{win}:backdrop {{ \
             background-color: transparent; \
             --headerbar-backdrop-color: transparent; \
             --headerbar-shade-color: transparent; \
             --headerbar-darker-shade-color: transparent; \
         }} \
         window.{win} tabbar tabbox > separator {{ opacity: 0; }} \
         window.{win} tabbar tab image {{ -gtk-icon-size: 12px; }} \
         window.{win} tabbar tab .tab-indicator image {{ -gtk-icon-size: 16px; }} \
         window.{win} tabbar tab {{ \
             background-color: color-mix(in srgb, currentColor 4%, transparent); \
         }} \
         window.{win} tabbar tabbox.single-tab {{ background-color: transparent; }} \
         window.{win} tabbar tab:selected {{ \
             background-color: color-mix(in srgb, currentColor 18%, transparent); \
             box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor 35%, transparent); \
         }} \
         window.{win} tabbar tab:selected:hover {{ \
             background-color: color-mix(in srgb, currentColor 22%, transparent); \
         }} \
         window.{win} tabbar tabbox.single-tab:selected {{ box-shadow: none; }} \
         window.{win} headerbar, window.{win} headerbar:backdrop {{ background: none; }} \
         window.{win} windowcontrols button {{ \
             background: none; \
             box-shadow: none; \
         }} \
         window.{win} tabbar > .box {{ background: none; box-shadow: none; }} \
         window.{win} toolbarview > .top-bar:backdrop > windowhandle {{ \
             filter: opacity(0.85); \
             transition: filter 200ms ease-out; \
         }} \
         window.{win} tabbar .box:backdrop > scrolledwindow, \
         window.{win} tabbar .box:backdrop > .start-action, \
         window.{win} tabbar .box:backdrop > .end-action {{ \
             filter: opacity(0.85); \
             transition: filter 200ms ease-out; \
         }} \
         {scheme_rules}",
    )
}

/// The gradient colour at `pct` (0..=100) along the header.
///
/// Linear in sRGB between the two bracketing stops, which is not how the
/// gradient itself is interpolated (that one goes through OKLCH), but the only
/// question asked of this is "light or dark", and no interpolation that stays
/// between two colours can change that answer at the ends or cross it in the
/// middle. Positions outside the stop range clamp to the nearest stop.
pub(crate) fn sample_stops(stops: &[GradientStop], pct: f64) -> (f64, f64, f64) {
    match stops {
        [] => (0.0, 0.0, 0.0),
        [only] => (only.r, only.g, only.b),
        _ => {
            let first = &stops[0];
            if pct <= first.position {
                return (first.r, first.g, first.b);
            }
            for pair in stops.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                if pct <= b.position {
                    let span = b.position - a.position;
                    let t = if span.abs() < f64::EPSILON {
                        0.0
                    } else {
                        ((pct - a.position) / span).clamp(0.0, 1.0)
                    };
                    return (
                        a.r + (b.r - a.r) * t,
                        a.g + (b.g - a.g) * t,
                        a.b + (b.b - a.b) * t,
                    );
                }
            }
            let last = stops.last().expect("at least two stops in this arm");
            (last.r, last.g, last.b)
        }
    }
}

/// Everything a window's chrome is painted from, read off its active tab's
/// focused pane (and the panes along that tab's top edge).
///
/// Built by [`crate::tab::TabWidget::window_chrome`], or by
/// [`WindowChrome::from_default_profile`] for a window with no tab yet, and
/// turned into the window's stylesheet by [`build_window_css`].
#[derive(Debug, Clone)]
pub(crate) struct WindowChrome {
    /// Gradient stops under the header, from the top-edge panes.
    pub(crate) stops: Vec<GradientStop>,
    /// Whether the header is dark under the `[left, center, right]` zones.
    pub(crate) zone_dark: [bool; 3],
    /// Whether the focused pane's (tinted) background is dark; picks the
    /// header foreground and libadwaita's header colour variables.
    pub(crate) focus_dark: bool,
    /// The focused pane's scheme, which every popover of the window wears.
    pub(crate) scheme: tililix_core::ColorScheme,
    /// The colour of the active tab's own context, drawn as a rule under the
    /// window bar; `None` without one or with the rule turned off.
    pub(crate) tab_rule: Option<(u8, u8, u8)>,
    /// The focused pane's scheme accent, handed to libadwaita; `None` under
    /// the System setting. Never the context colour, so focusing a coloured
    /// pane does not recolour the dialogs.
    pub(crate) accent: Option<tililix_core::accent::Accent>,
}

impl WindowChrome {
    /// The chrome of a window with no tab to read: a flat header in the
    /// default profile's scheme, so even a window still waiting for its first
    /// tab has themed menus.
    pub(crate) fn from_default_profile(
        config: &tililix_core::Config,
        themes: &tililix_core::ThemeLibrary,
    ) -> Self {
        let (profile, _) =
            tililix_core::resolve_profile(None, &config.default_profile, &config.profiles);
        let (scheme, _) =
            tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, themes);
        let (r, g, b) = scheme.background.to_f64();
        let dark = tililix_core::color::is_dark_background(r, g, b);
        Self {
            stops: vec![GradientStop {
                r,
                g,
                b,
                position: 50.0,
            }],
            zone_dark: [dark; 3],
            focus_dark: dark,
            scheme: scheme.clone(),
            tab_rule: None,
            accent: config.notifications.accent_color.scheme_accent(scheme),
        }
    }
}

/// Builds the stylesheet of the one window carrying `css_class`: header
/// gradient, header foreground, per-zone label colours and popover palette.
///
/// This is the only place a window's scheme-derived colours are written. The
/// provider is display-wide like every GTK provider, but every rule is keyed
/// on the window's unique class, so two windows never see each other's.
/// With 1 stop or all-identical stops, a flat `background-color` is emitted;
/// otherwise a `linear-gradient`.
///
/// The header's foreground splits into three zones, and the middle one covers
/// the whole tab strip with a single colour — `.toolbar-center *` reaches every
/// tab label. The per-tab colours therefore have to be emitted *here* rather
/// than with the rest of the tab styling: this provider is registered a
/// priority level above the chrome one, so a rule over there cannot outrank the
/// zone rule no matter how specific it is. Sitting alongside it, `.toolbar-center
/// tab.<class> *` wins on specificity, which is what makes a per-tab label
/// colour possible at all.
///
/// Those `*` rules reach further than the header, though: a popover is
/// parented to the widget it points at, so the menu opened from a tab is a CSS
/// descendant of that tab and took the tab's label colour — black text on a
/// dark menu whenever a light tab sat under a dark theme. A menu wears the
/// palette of the focused pane's scheme, not the gradient it was opened over,
/// so the popover rules hand the popover node that palette's foreground and
/// put everything inside it back to inheriting. See [`build_popover_css`].
///
/// A colour given to the whole active tab is a rule along the bottom of the
/// window bar ([`WindowChrome::tab_rule`]); pane headers carry a rule only for
/// a pane coloured on its own.
///
/// Dialogs presented on the window (preferences, shortcuts, about, alerts)
/// live inside it too, so they wear the same scheme from rules keyed on the
/// same class, and follow the focused pane on every refresh. See
/// [`build_dialog_css`].
///
/// The window also hands libadwaita its accent ([`WindowChrome::accent`]),
/// so dialogs, popovers, the tab overview and focus rings match the pane
/// chrome. See [`build_accent_css`].
pub(crate) fn build_window_css(chrome: &WindowChrome, opacity: f64, css_class: &str) -> String {
    let stops = chrome.stops.as_slice();
    let bg_rule = if stops.len() <= 1 {
        let (r, g, b) = if let Some(s) = stops.first() {
            (s.r, s.g, s.b)
        } else {
            (0.0, 0.0, 0.0)
        };
        format!(
            "background-color: rgba({},{},{},{opacity});",
            (r * 255.0) as u8,
            (g * 255.0) as u8,
            (b * 255.0) as u8,
        )
    } else {
        let first = &stops[0];
        let all_same = stops.iter().all(|s| {
            (s.r * 255.0) as u8 == (first.r * 255.0) as u8
                && (s.g * 255.0) as u8 == (first.g * 255.0) as u8
                && (s.b * 255.0) as u8 == (first.b * 255.0) as u8
        });
        if all_same {
            format!(
                "background-color: rgba({},{},{},{opacity});",
                (first.r * 255.0) as u8,
                (first.g * 255.0) as u8,
                (first.b * 255.0) as u8,
            )
        } else {
            // Build OKLCH-interpolated stops between each pair of
            // distinct adjacent colors for perceptually smooth blending.
            const INTERP_STEPS: usize = 8;
            let mut all_stops: Vec<GradientStop> = Vec::new();
            all_stops.push(stops[0].clone());
            for pair in stops.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                let same = (a.r * 255.0) as u8 == (b.r * 255.0) as u8
                    && (a.g * 255.0) as u8 == (b.g * 255.0) as u8
                    && (a.b * 255.0) as u8 == (b.b * 255.0) as u8;
                if !same {
                    all_stops.extend(interpolate_stops(
                        a.r,
                        a.g,
                        a.b,
                        a.position,
                        b.r,
                        b.g,
                        b.b,
                        b.position,
                        INTERP_STEPS,
                    ));
                }
                all_stops.push(b.clone());
            }
            let color_stops: Vec<String> = all_stops
                .iter()
                .map(|s| {
                    format!(
                        "rgba({},{},{},{opacity}) {:.1}%",
                        (s.r * 255.0) as u8,
                        (s.g * 255.0) as u8,
                        (s.b * 255.0) as u8,
                        s.position,
                    )
                })
                .collect();
            format!(
                "background: linear-gradient(105deg, {});",
                color_stops.join(", "),
            )
        }
    };
    let fg = |dark: bool| if dark { "white" } else { "black" };
    let [left_dark, center_dark, right_dark] = chrome.zone_dark;
    let focus_fg = fg(chrome.focus_dark);
    let on_dark = crate::tab_bar::TAB_ON_DARK_CLASS;
    let on_light = crate::tab_bar::TAB_ON_LIGHT_CLASS;
    let popover_fg = crate::scoped_css::rgb(scheme_ui_text(&chrome.scheme).1.fg);
    let popover_css = build_popover_css(css_class, &chrome.scheme);
    let dialog_css = build_dialog_css(css_class, &chrome.scheme);
    let accent_css = build_accent_css(css_class, chrome.accent.as_ref());
    let bar_rule = chrome
        .tab_rule
        .map(|(r, g, b)| {
            format!(
                ".{css_class} windowhandle.{bar} {{ box-shadow: inset 0 -{h}px 0 rgb({r},{g},{b}); }}",
                bar = crate::window::WINDOW_BAR_CLASS,
                h = crate::tab::CONTEXT_RULE_HEIGHT,
            )
        })
        .unwrap_or_default();
    format!(
        ".{css_class}, .{css_class}:backdrop {{ \
             --headerbar-fg-color: {focus_fg}; \
             --headerbar-border-color: {focus_fg}; \
             --window-fg-color: {focus_fg}; \
         }} \
         .{css_class} headerbar, .{css_class} headerbar:backdrop, \
         .{css_class} headerbar button, \
         .{css_class} headerbar .title {{ color: {focus_fg}; }} \
         .{css_class} toolbarview > .top-bar {{ {bg_rule} }} \
         .{css_class} .toolbar-start, \
         .{css_class} .toolbar-start button {{ color: {}; }} \
         .{css_class} .toolbar-center, \
         .{css_class} .toolbar-center * {{ color: {}; }} \
         .{css_class} .toolbar-center tab.{on_dark}, \
         .{css_class} .toolbar-center tab.{on_dark} * {{ color: white; }} \
         .{css_class} .toolbar-center tab.{on_light}, \
         .{css_class} .toolbar-center tab.{on_light} * {{ color: black; }} \
         .{css_class} .toolbar-end, \
         .{css_class} .toolbar-end button, \
         .{css_class} .toolbar-end menubutton {{ color: {}; }} \
         .{css_class} popover, \
         .{css_class} .toolbar-center popover, \
         .{css_class} .toolbar-center tab.{on_dark} popover, \
         .{css_class} .toolbar-center tab.{on_light} popover {{ color: {popover_fg}; }} \
         .{css_class} .toolbar-center popover *, \
         .{css_class} .toolbar-center tab.{on_dark} popover *, \
         .{css_class} .toolbar-center tab.{on_light} popover * {{ color: inherit; }} \
         {bar_rule} \
         {accent_css} \
         {popover_css} \
         {dialog_css}",
        fg(left_dark),
        fg(center_dark),
        fg(right_dark),
    )
}

/// libadwaita's `--dim-opacity` under `prefers-contrast: more`.
const HIGH_CONTRAST_DIM_OPACITY: f64 = 0.9;

/// The surfaces and UI text of `scheme`'s popovers and dialogs. Text is held
/// to its contrast targets on every surface either paints, so a menu and a
/// dialog of one scheme share one text colour.
pub(crate) fn scheme_ui_text(
    scheme: &tililix_core::ColorScheme,
) -> (
    tililix_core::ui_text::UiSurfaces,
    tililix_core::ui_text::UiText,
) {
    ui_text_for(scheme.foreground, scheme.background)
}

/// [`scheme_ui_text`] for a scheme's `foreground` and `background` alone.
pub(crate) fn ui_text_for(
    foreground: tililix_core::HexColor,
    background: tililix_core::HexColor,
) -> (
    tililix_core::ui_text::UiSurfaces,
    tililix_core::ui_text::UiText,
) {
    let hex = |c: tililix_core::HexColor| (c.r, c.g, c.b);
    let surfaces = tililix_core::ui_text::ui_surfaces(hex(background));
    let text = tililix_core::ui_text::ui_text(hex(foreground), &surfaces.all());
    (surfaces, text)
}

/// A CSS percentage, as libadwaita writes `--dim-opacity` (`color-mix()`
/// reads it too, and only takes a percentage).
pub(crate) fn percent(opacity: f64) -> String {
    format!("{}%", (opacity * 100.0).round())
}

/// `selector`'s `--dim-opacity` under `prefers-contrast: more`, where
/// libadwaita raises its own to 90 %: the derived opacity would otherwise
/// override that.
pub(crate) fn high_contrast_dim(selector: &str, dim_opacity: f64) -> String {
    format!(
        "@media (prefers-contrast: more) {{ {selector} {{ --dim-opacity: {}; }} }}",
        percent(dim_opacity.max(HIGH_CONTRAST_DIM_OPACITY))
    )
}

/// The popover palette for the window carrying `css_class`, derived from
/// `scheme`: its background shifted, and the scheme's UI text
/// ([`tililix_core::ui_text`]) rather than its terminal foreground.
///
/// Libadwaita colours a popover through `--popover-*` and the other named
/// colour variables, but an inherited variable does not reach `popover >
/// contents` once the theme has set it there, so the background and
/// foreground are also set as direct properties on `contents` and `arrow`.
///
/// A tooltip over a popover's widget (the context colour dots) is styled like a descendant
/// of that popover: without its own direct colour rules it inherits the popover's
/// foreground, dark in a light scheme, over libadwaita's black tooltip background.
///
/// The tab switcher card takes the same palette: it floats over the terminal
/// like a menu and must be as opaque as one.
///
/// Keyed on the window's own class: every popover is parented somewhere inside
/// its window, so `.<css_class> popover` reaches the same menus a
/// `window.tililix-window popover` rule did, but only this window's.
fn build_popover_css(css_class: &str, scheme: &tililix_core::ColorScheme) -> String {
    let (surfaces, text) = scheme_ui_text(scheme);
    let rgb = crate::scoped_css::rgb;
    let pop_bg = rgb(surfaces.raised);
    let pop_fg = rgb(text.fg);
    let base_bg = rgb(surfaces.window);
    let view_bg = rgb(surfaces.view);
    let card_bg = format!("rgba(255,255,255,{})", surfaces.card_alpha());
    let shade = if surfaces.dark {
        "rgba(0,0,0,0.36)"
    } else {
        "rgba(0,0,0,0.07)"
    };
    let dim = percent(text.dim_opacity);
    let c = css_class;
    let card = crate::switcher_card::SWITCHER_CARD_CLASS;
    let high_contrast = high_contrast_dim(&format!(".{c} popover, .{c} .{card}"), text.dim_opacity);
    format!(
        ".{c} popover {{ \
             --window-bg-color: {base_bg}; \
             --window-fg-color: {pop_fg}; \
             --view-bg-color: {view_bg}; \
             --view-fg-color: {pop_fg}; \
             --dialog-bg-color: {pop_bg}; \
             --dialog-fg-color: {pop_fg}; \
             --card-bg-color: {card_bg}; \
             --card-fg-color: {pop_fg}; \
             --card-shade-color: {shade}; \
             --shade-color: {shade}; \
             --popover-bg-color: {pop_bg}; \
             --popover-fg-color: {pop_fg}; \
             --dim-opacity: {dim}; \
             color: {pop_fg}; \
         }} \
         {high_contrast} \
         .{c} popover > contents, \
         .{c} popover > arrow {{ \
             background-color: {pop_bg}; \
             color: {pop_fg}; \
         }} \
         .{c} popover > contents label, \
         .{c} popover > contents button {{ color: {pop_fg}; }} \
         .{c} tooltip.background, \
         .{c} tooltip.background label {{ color: {pop_fg}; }} \
         .{c} tooltip.background {{ background-color: {pop_bg}; }} \
         .{c} .{card} {{ \
             --popover-bg-color: {pop_bg}; \
             --popover-fg-color: {pop_fg}; \
             --dim-opacity: {dim}; \
             background-color: {pop_bg}; \
             color: {pop_fg}; \
         }} \
         .{c} .{card} label {{ color: {pop_fg}; }}",
    )
}

/// The dialog palette for the window carrying `css_class`, derived from
/// `scheme` like [`build_popover_css`].
///
/// An `AdwDialog` presented on an `AdwApplicationWindow` is a CSS descendant
/// of it, so these rules reach every dialog of that window and none of
/// another's. They also have to undo the window header's rules, which match
/// a dialog's header too: its gradient and the `.toolbar-*` foregrounds
/// picked for that gradient. Their accent is the window's (see
/// [`build_accent_css`]). A flat header (the first-run welcome and last steps) and the About
/// dialog's headers show the dialog's own background, with no band.
fn build_dialog_css(css_class: &str, scheme: &tililix_core::ColorScheme) -> String {
    let (surfaces, text) = scheme_ui_text(scheme);
    let rgb = crate::scoped_css::rgb;
    let base_bg = rgb(surfaces.window);
    let fg = rgb(text.fg);
    let dialog_bg = rgb(surfaces.raised);
    let header_bg = rgb(surfaces.header);
    let view_bg = rgb(surfaces.view);
    let card_bg = format!("rgba(255,255,255,{})", surfaces.card_alpha());
    let shade = if surfaces.dark {
        "rgba(0,0,0,0.36)"
    } else {
        "rgba(0,0,0,0.07)"
    };
    let dim = percent(text.dim_opacity);
    let d = format!(".{css_class} dialog");
    let high_contrast = high_contrast_dim(&d, text.dim_opacity);
    format!(
        "{d} {{ \
             --window-bg-color: {base_bg}; \
             --window-fg-color: {fg}; \
             --view-bg-color: {view_bg}; \
             --view-fg-color: {fg}; \
             --headerbar-bg-color: {header_bg}; \
             --headerbar-fg-color: {fg}; \
             --headerbar-backdrop-color: {base_bg}; \
             --headerbar-border-color: {fg}; \
             --headerbar-shade-color: {shade}; \
             --headerbar-darker-shade-color: {shade}; \
             --dialog-bg-color: {dialog_bg}; \
             --dialog-fg-color: {fg}; \
             --card-bg-color: {card_bg}; \
             --card-fg-color: {fg}; \
             --card-shade-color: {shade}; \
             --shade-color: {shade}; \
             --popover-bg-color: {dialog_bg}; \
             --popover-fg-color: {fg}; \
             --dim-opacity: {dim}; \
             color: {fg}; \
         }} \
         {high_contrast} \
         {d} sheet.background {{ background-color: {dialog_bg}; }} \
         {d} toolbarview > .top-bar {{ background: initial; }} \
         {d} headerbar, \
         {d} headerbar:backdrop {{ background: {header_bg}; color: {fg}; }} \
         {d} headerbar.flat, \
         {d} headerbar.flat:backdrop, \
         {d}.about headerbar, \
         {d}.about headerbar:backdrop {{ background: none; box-shadow: none; }} \
         {d} headerbar button, \
         {d} headerbar .title, \
         {d} .toolbar-start, \
         {d} .toolbar-start button, \
         {d} .toolbar-center, \
         {d} .toolbar-center *, \
         {d} .toolbar-end, \
         {d} .toolbar-end button {{ color: {fg}; }} \
         {d} headerbar button.suggested-action:disabled {{ opacity: 0.5; }}",
    )
}

/// The accent of the window carrying `css_class`, from its focused pane's
/// scheme ([`WindowChrome::accent`]).
///
/// libadwaita's three accent variables go on the window, and every theme rule
/// that reads them follows: switches, checks, focus rings, sliders, links,
/// the tab bar's marks, `.accent` text. Direct rules cover the rest:
/// - suggested-action buttons get the fill and its text colour outright: a
///   theme or the user's `gtk.css` may pin `@accent_bg_color` to a literal
///   and style these buttons from it, which no variable reaches. Our
///   provider's priority beats theirs whatever the selector or state;
/// - the overview's attention dot wears the fill, like the Apply button,
///   where libadwaita would use the standalone colour.
///
/// `None` (the System setting) writes no colour, so the theme's accent shows;
/// only the suggested-action text is pointed back at the variable, since the
/// window's own rules give header bar and popover buttons a plain `color`.
fn build_accent_css(css_class: &str, accent: Option<&tililix_core::accent::Accent>) -> String {
    let c = css_class;
    let suggested =
        // i18n-ignore: CSS
        format!(".{c} button.suggested-action, .{c} dialog headerbar button.suggested-action");
    let Some(accent) = accent else {
        return format!("{suggested} {{ color: var(--accent-fg-color); }}");
    };
    let fill = crate::scoped_css::rgb(accent.fill);
    let on_fill = accent.on_fill.css();
    let standalone = crate::scoped_css::rgb(accent.standalone);
    format!(
        ".{c} {{ \
             --accent-bg-color: {fill}; \
             --accent-fg-color: {on_fill}; \
             --accent-color: {standalone}; \
         }} \
         {suggested} {{ background-color: {fill}; color: {on_fill}; }} \
         .{c} tabthumbnail .needs-attention > widget {{ \
             background: {fill}; \
             box-shadow: 0 1px 2px color-mix(in srgb, {fill} 40%, transparent); \
         }}"
    )
}

/// The D-Bus application id: `TILILIX_APP_ID` (test isolation; inherited by
/// panes, so verbs run inside a test instance reach that instance) or
/// [`tililix_core::APP_ID`].
pub(crate) fn app_id() -> String {
    std::env::var("TILILIX_APP_ID").unwrap_or_else(|_| tililix_core::APP_ID.to_string())
}

#[cfg(test)]
thread_local! {
    /// What tests make [`display_is_composited`] answer: `Some(true)` by default, so display
    /// tests on a bare Xvfb keep the opacity they configure; `None` reads the real display.
    static FORCED_COMPOSITED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(Some(true)) };
}

/// Overrides the compositing probe for this thread; `None` restores the real one.
#[cfg(test)]
pub(crate) fn force_composited_for_test(forced: Option<bool>) {
    FORCED_COMPOSITED.with(|cell| cell.set(forced));
}

/// Whether the default display has a compositing manager. Always true on Wayland; on X11 it
/// follows the `_NET_WM_CM_S<n>` selection and changes while the app runs.
pub(crate) fn display_is_composited() -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED_COMPOSITED.with(std::cell::Cell::get) {
        return forced;
    }
    gdk4::Display::default()
        .is_none_or(|display| gdk4::prelude::DisplayExt::is_composited(&display))
}

/// The `background_opacity` to draw with: `configured` while the display is composited,
/// 1 otherwise. The config keeps the user's value.
pub(crate) fn effective_background_opacity(configured: f64) -> f64 {
    tililix_core::effective_opacity(configured, display_is_composited())
}

mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;

    use glib::subclass::prelude::*;
    use gtk4::prelude::*;

    use super::build_chrome_css;
    use gtk4::subclass::prelude::*;
    use libadwaita::subclass::prelude::*;

    use tililix_core::{TabId, WindowId};

    /// Inner implementation for [`super::Application`].
    ///
    /// Holds the single authoritative [`tililix_core::Workspace`] and the two
    /// id→widget registries that resolve model ids to live GTK widgets. The
    /// `workspace` is an `Option` because it is seeded lazily on the first
    /// `activate` (a fresh `Workspace` before then would be replaced and orphan
    /// every window on a re-activation).
    #[derive(Default)]
    pub struct Application {
        /// The single source of truth, seeded once by `seed_workspace`.
        pub(super) workspace: RefCell<Option<Rc<RefCell<tililix_core::Workspace>>>>,
        /// Registry resolving a `TabId` to its live tab widget.
        pub(super) tab_widgets: RefCell<HashMap<TabId, crate::tab::TabWidget>>,
        /// Registry resolving a `WindowId` to its live window widget.
        pub(super) windows_by_id: RefCell<HashMap<WindowId, crate::window::Window>>,
        /// The current parsed configuration (hot-reloadable).
        pub(super) config: RefCell<tililix_core::Config>,
        /// File watcher for config hot-reload (None if watching failed).
        pub(super) config_watcher: RefCell<Option<crate::config_watcher::ConfigWatcher>>,
        /// The themes folder, parsed; replaced whole by `reload_themes`, shared by `themes()`.
        pub(super) themes: RefCell<Rc<tililix_core::ThemeLibrary>>,
        /// Watcher of the themes folder (None if watching failed).
        pub(super) theme_watcher: RefCell<Option<crate::theme_folder::ThemeWatcher>>,
        /// The display-wide chrome provider, reloaded when the themes change.
        pub(super) chrome_css: RefCell<Option<gtk4::CssProvider>>,
        /// Origin guard for a close in flight: set to the `TabId` whose page
        /// libadwaita's user tab-close is already removing (via
        /// `close_page_finish`), so the reconcile's tab teardown does **not**
        /// `close_page` it a second time and loop. `None` for a model-originated
        /// removal (last pane closed, window emptied), where the reconcile owns
        /// closing the page.
        pub(super) closing_from_ui: Cell<Option<TabId>>,
        /// The reconcile re-entrancy guard: set while a reconcile is applying,
        /// so view→model handlers (`focus-in`, `selected-page`, paned position,
        /// `page-attached`, `page-reordered`) return early.
        pub(super) applying: Cell<bool>,
        /// Pending debounced config write-back timer, if a write is scheduled.
        /// Cancelled and replaced on every call to `schedule_config_write()` so
        /// rapid consecutive profile edits coalesce into a single disk write.
        pub(super) write_timer: Cell<Option<glib::SourceId>>,
        /// Open Preferences switches showing `[behavior]` keys, with the key
        /// each shows; `apply_config_changes` sets them when the table
        /// changes elsewhere (the close dialog's "Don't ask again", a reload).
        pub(super) behavior_rows: RefCell<Vec<crate::preferences::BehaviorRow>>,
        /// Why the last save of the config failed; `None` once one succeeds.
        pub(super) save_error: RefCell<Option<String>>,
        /// A window toast already told of the current save failure.
        pub(super) save_error_toasted: Cell<bool>,
        /// The Preferences banners showing `save_error`, one per page that
        /// has a header bar.
        pub(super) save_banners: RefCell<Vec<glib::WeakRef<libadwaita::Banner>>>,
        /// Launches validated by the CLI, keyed by the pane they are for;
        /// `create_terminal` takes them. A pane without one runs its profile's shell.
        pub(super) pending_launches:
            RefCell<HashMap<tililix_core::PaneId, tililix_pty::PaneLaunch>>,
        /// Directories of the panes a new tab, split or window was opened
        /// from, keyed by the new pane; `create_terminal` takes them.
        pub(super) pending_dirs: RefCell<HashMap<tililix_core::PaneId, std::path::PathBuf>>,
        /// The request bare `tililix` validated before `run`; the first `activate` opens it.
        pub(super) startup_request: RefCell<Option<crate::cli_ops::NewPane>>,
        /// The `Cli1` registration on GApplication's connection, made in the
        /// primary's `startup` and dropped in `dbus_unregister`.
        pub(super) cli_registration: RefCell<Option<gio::RegistrationId>>,
        /// Public pane numbers. The model is the source of truth: numbers are
        /// released after each reconcile, never on widget drop.
        pub(super) pane_numbers: RefCell<tililix_core::PaneNumbers>,
        /// Pane attention: notifier, toasts, timers, desktop sink.
        pub(super) attention: crate::notifications::Runtime,
        /// OpenGL is unusable: the alert is the only window and the process exits 1.
        pub(super) gl_unavailable: Cell<bool>,
        /// Started with `--no-shaders`: the shader registry reads, compiles and runs nothing.
        pub(super) shaders_disabled: Cell<bool>,
        /// Shader tab clock origins (µs of `glib::monotonic_time`), by the `TabId`'s first
        /// registration in this process; never removed, so a tab moved between windows keeps
        /// its clock.
        pub(super) tab_origins: RefCell<HashMap<TabId, i64>>,
        /// The first-run setup holds config writes while its draft is in memory:
        /// `schedule_config_write` then only notes that one is due.
        pub(super) config_writes_held: Cell<bool>,
        /// A write was asked for while held; the release schedules it.
        pub(super) config_write_pending: Cell<bool>,
        /// Set as `shutdown` starts, before its flush: a window going away from then on is
        /// the app quitting, not one window closing.
        pub(super) shutting_down: Cell<bool>,
        /// What `startup` read of `config.toml`, until the first window takes it to decide on
        /// the first-run setup; `None` afterwards, so no later window shows it.
        pub(super) first_run_read: RefCell<Option<std::io::Result<String>>>,
        /// How this process was launched (`-e`, `--profile`), for the first-run setup.
        pub(super) launch_kind: Cell<crate::first_run::LaunchKind>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Application {
        const NAME: &'static str = "TililixApplication";
        type Type = super::Application;
        type ParentType = libadwaita::Application;
    }

    impl ObjectImpl for Application {}

    impl ApplicationImpl for Application {
        fn startup(&self) {
            self.parent_startup();
            let display = gdk4::Display::default().expect("display should exist");
            // Before the first window and before anything is exported: an
            // instance without usable OpenGL shows one alert, then exits 1.
            if let Err(e) = crate::gl_context::init(&display) {
                crate::gl_context::show_unavailable(&self.obj(), &e);
                return;
            }
            // Blocks on two Wayland roundtrips, once, before any window.
            crate::compositor_blur::probe(&display);
            // Before any pane exists: the boost is asynchronous and never
            // delays startup; shells forked later start at nice 0 either way.
            crate::priority::boost_main_thread(crate::priority::system_backend());
            crate::host_mode::warm_up();

            // Fonts installed or removed while running: the panes draw through the
            // renderer's own font map, which GTK's reload never reaches.
            super::fontconfig_refresh::watch(&gtk4::Settings::for_display(&display));

            // `startup` runs only in the primary instance, so `Cli1` is never
            // exported by a process that merely forwards or lost the race.
            let app = self.obj();
            // X11 without a compositor draws opaque, and the compositor can come and go.
            app.watch_compositing(&display);
            if let (Some(connection), Some(path)) = (app.dbus_connection(), app.dbus_object_path())
            {
                match crate::cli_server::register(&app, &connection, &path) {
                    Ok(id) => *self.cli_registration.borrow_mut() = Some(id),
                    Err(e) => log::warn!("could not export Cli1: {e}"),
                }
            }

            // Make bundled symbolic icons discoverable by name. GTK looks
            // for `<path>/scalable/actions/<name>.svg`, and recolors any
            // `-symbolic` icon to the current foreground color.
            gtk4::IconTheme::for_display(&display).add_resource_path("/tililix/icons");
            // Must precede the first window: GTK captures it at realize and
            // sends the rendered pixels over X11 or xdg-toplevel-icon-v1
            // (KWin, labwc). GNOME Shell ignores both and takes the icon
            // from the installed desktop entry only.
            gtk4::Window::set_default_icon_name(tililix_core::APP_ID);

            // Before the themes folder is read and before the first window: copy Tililix's
            // themes and shaders into a missing folder and update untouched older copies.
            crate::shipped_files::run_at_launch(&crate::config_watcher::config_dir());

            // The themes folder, before the first scheme is resolved.
            let (themes, theme_warnings) = crate::theme_folder::read_folder(
                &crate::theme_folder::themes_dir(),
                &tililix_core::ThemeLibrary::default(),
            );
            for w in &theme_warnings {
                log::warn!("themes: {w}");
            }
            *self.themes.borrow_mut() = Rc::new(themes);

            // Load initial config from file (missing file → defaults). The read is kept for
            // the first window, which decides on the first-run setup.
            let config_path = crate::config_watcher::config_path();
            let config_read = std::fs::read_to_string(&config_path);
            let (initial_config, _) = match &config_read {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    log::info!(
                        "no config file at {}, using defaults",
                        config_path.display()
                    );
                    (tililix_core::Config::default(), Vec::new())
                }
                _ => crate::config_watcher::load_config_file(&config_path)
                    .unwrap_or_else(|| (tililix_core::Config::default(), Vec::new())),
            };
            *self.first_run_read.borrow_mut() = Some(config_read);

            // Drive dark/light mode from the default profile's color scheme
            // so the preferences dialog matches the terminal.
            let (profile, _) = tililix_core::resolve_profile(
                None,
                &initial_config.default_profile,
                &initial_config.profiles,
            );
            let themes = self.themes.borrow().clone();
            let (scheme, _) =
                tililix_core::color_scheme::resolve_color_scheme(&profile.color_scheme, &themes);
            let (bg_r, bg_g, bg_b) = scheme.background.to_f64();
            let style_manager = super::apply_color_scheme(&initial_config, &themes);
            crate::accent::follow_system_accent(&app);
            log::info!(
                "color scheme: {:?} (terminal luminance={:.4})",
                style_manager.color_scheme(),
                tililix_core::color::relative_luminance(bg_r, bg_g, bg_b)
            );

            // The app-wide chrome: transparent windows and the scheme classes'
            // foreground. Colours derived from a window's focused pane are that
            // window's own (`Window::refresh_chrome`).
            let css = gtk4::CssProvider::new();
            css.load_from_string(&build_chrome_css(&themes));
            gtk4::style_context_add_provider_for_display(
                &display,
                &css,
                gtk4::STYLE_PROVIDER_PRIORITY_USER,
            );
            *self.chrome_css.borrow_mut() = Some(css);

            // Pane chrome CSS — no backgrounds, inherit from window.
            let pane_css = gtk4::CssProvider::new();
            let dark_bg = tililix_core::color::is_dark_background(bg_r, bg_g, bg_b);
            let separator_color = if dark_bg {
                format!(
                    "rgb({},{},{})",
                    ((bg_r * 255.0) as u8).saturating_add(40),
                    ((bg_g * 255.0) as u8).saturating_add(40),
                    ((bg_b * 255.0) as u8).saturating_add(40),
                )
            } else {
                format!(
                    "rgb({},{},{})",
                    ((bg_r * 255.0) as u8).saturating_sub(40),
                    ((bg_g * 255.0) as u8).saturating_sub(40),
                    ((bg_b * 255.0) as u8).saturating_sub(40),
                )
            };
            pane_css.load_from_string(&super::pane_chrome_css(&separator_color));
            gtk4::style_context_add_provider_for_display(
                &display,
                &pane_css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            let toast_css = gtk4::CssProvider::new();
            toast_css.load_from_string(crate::toast::TOAST_CSS);
            gtk4::style_context_add_provider_for_display(
                &display,
                &toast_css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            crate::kbd::install_css(&display);

            // Keyboard shortcuts are handled by the keybind resolver in the
            // terminal widget's key handler (see keybinds.rs). No
            // set_accels_for_action calls needed — the resolver dispatches
            // via activate_action directly.

            // App-level menu actions
            let app = self.obj();
            let action_new_window = gio::SimpleAction::new("new-window", None);
            let app_weak = app.downgrade();
            action_new_window.connect_activate(move |_, _| {
                if let Some(app) = app_weak.upgrade() {
                    // Read before the new window takes focus.
                    let dir = app.focused_dir();
                    // Borrow dropped at the semicolon, before `apply` re-enters GTK.
                    let summary = app
                        .workspace()
                        .borrow_mut()
                        .new_window()
                        .expect("new_window never refuses");
                    app.stash_dir_for_new_tab(&summary, dir);
                    crate::reconcile::apply(&app, &summary);
                }
            });
            app.add_action(&action_new_window);

            let action_prefs = gio::SimpleAction::new("preferences", None);
            let app_weak = app.downgrade();
            action_prefs.connect_activate(move |_, _| {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let Some(win) = app.active_window() else {
                    return;
                };
                let Some(win) = win.downcast_ref::<crate::window::Window>() else {
                    return;
                };
                crate::preferences::show_preferences(win);
            });
            app.add_action(&action_prefs);

            let action_shortcuts = gio::SimpleAction::new("shortcuts", None);
            let app_weak = app.downgrade();
            action_shortcuts.connect_activate(move |_, _| {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                if let Some(win) = app.active_window() {
                    crate::shortcuts_window::show_shortcuts_dialog(&win);
                }
            });
            app.add_action(&action_shortcuts);

            let action_about = gio::SimpleAction::new("about", None);
            let app_weak = app.downgrade();
            action_about.connect_activate(move |_, _| {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                crate::about_dialog::present(&app);
            });
            app.add_action(&action_about);
            crate::notifications::install_focus_action(&app);
            crate::desktop_notify::install(&app);
            crate::event_sound::install();

            // Debug introspection for the UI harness: activating refreshes the
            // action's string state with the workspace serialized as JSON.
            // Registered only when TILILIX_DEBUG is set.
            if std::env::var_os("TILILIX_DEBUG").is_some() {
                let dump = gio::SimpleAction::new_stateful(
                    "dump-workspace",
                    None,
                    &String::new().to_variant(),
                );
                let app_weak = app.downgrade();
                dump.connect_activate(move |action, _| {
                    let Some(app) = app_weak.upgrade() else {
                        return;
                    };
                    let json = {
                        let ws = app.workspace();
                        let ws = ws.borrow();
                        serde_json::to_string(&*ws)
                            .unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
                    };
                    action.set_state(&json.to_variant());
                });
                app.add_action(&dump);
            }

            // Apply initial keybinding overrides from config.
            if !initial_config.keybindings.is_empty() {
                crate::keybinds::reload_keybinds(&initial_config.keybindings);
            }

            // Every profile gets its shader generation before any pane exists.
            crate::shaders::registry().set_disabled(self.shaders_disabled.get());
            crate::shaders::registry().on_config_replaced(None, &initial_config);
            // Store initial config and start the file watchers.
            *self.config.borrow_mut() = initial_config;
            self.obj().start_watchers();
        }

        fn activate(&self) {
            self.parent_activate();
            // Without OpenGL the alert is the only window.
            if self.gl_unavailable.get() {
                return;
            }

            // Every activation opens a window: the first seeds the workspace
            // (with bare `tililix`'s validated request, if any); a later one,
            // e.g. a desktop launcher's `Activate`, adds a default window.
            let request = self.startup_request.borrow_mut().take();
            crate::cli_ops::open_window(&self.obj(), request);
            crate::first_run::on_first_window(&self.obj(), self.launch_kind.get());
        }

        fn shutdown(&self) {
            self.shutting_down.set(true);
            // A change made just before the last window closed (its close
            // dialog's "Don't ask again") is still waiting on the debounce.
            if let Some(pending) = self.write_timer.take() {
                pending.remove();
                if let Err(failure) = self.obj().write_config() {
                    log::warn!(
                        "not saving settings to {}: {failure}",
                        crate::config_watcher::config_path().display()
                    );
                }
            }
            crate::notifications::shutdown(&self.obj());
            // While the windows and GDK's Wayland connection are still alive.
            crate::compositor_blur::shutdown();
            self.parent_shutdown();
        }

        fn dbus_unregister(&self, connection: &gio::DBusConnection, object_path: &str) {
            let registration = self.cli_registration.borrow_mut().take();
            if let Some(id) = registration {
                if let Err(e) = connection.unregister_object(id) {
                    log::warn!("could not unregister Cli1: {e}");
                }
            }
            self.parent_dbus_unregister(connection, object_path);
        }
    }

    impl GtkApplicationImpl for Application {}
    impl AdwApplicationImpl for Application {}
}

use glib::prelude::*;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;

glib::wrapper! {
    /// The main Tililix application.
    ///
    /// Subclasses [`libadwaita::Application`] to manage the application
    /// lifecycle. On activation, creates and presents the main window.
    pub struct Application(ObjectSubclass<imp::Application>)
        @extends libadwaita::Application, gtk4::Application, gio::Application,
        @implements gio::ActionMap, gio::ActionGroup;
}

impl Application {
    /// Creates the application with `flags`: `FLAGS_NONE` for the usual single
    /// instance, `NON_UNIQUE` when there is no session bus to be unique on.
    pub fn new(flags: gio::ApplicationFlags) -> Self {
        Object::builder()
            .property("application-id", app_id())
            .property("flags", flags)
            .build()
    }

    /// Queues `launch` as what `pane` runs; `create_terminal` takes it when the pane is built.
    pub(crate) fn stash_launch(&self, pane: tililix_core::PaneId, launch: tililix_pty::PaneLaunch) {
        self.imp()
            .pending_launches
            .borrow_mut()
            .insert(pane, launch);
    }

    /// Takes the launch a CLI request queued for `pane`, if any.
    pub(crate) fn take_launch(
        &self,
        pane: tililix_core::PaneId,
    ) -> Option<tililix_pty::PaneLaunch> {
        self.imp().pending_launches.borrow_mut().remove(&pane)
    }

    /// Queues `dir` as where `pane` starts, unless a stashed launch overrides
    /// it; `None` (no source pane, or its directory is unknown) queues nothing.
    pub(crate) fn stash_dir(&self, pane: tililix_core::PaneId, dir: Option<std::path::PathBuf>) {
        if let Some(dir) = dir {
            self.imp().pending_dirs.borrow_mut().insert(pane, dir);
        }
    }

    /// [`Self::stash_dir`] for the pane of the tab a model op just created.
    pub(crate) fn stash_dir_for_new_tab(
        &self,
        created: &tililix_core::ChangeSummary,
        dir: Option<std::path::PathBuf>,
    ) {
        let pane = created
            .created_tabs
            .first()
            .and_then(|&tid| Some(self.workspace().borrow().tab(tid)?.layout.focused()));
        if let Some(pane) = pane {
            self.stash_dir(pane, dir);
        }
    }

    /// Takes the directory queued for `pane`, if any.
    pub(crate) fn take_dir(&self, pane: tililix_core::PaneId) -> Option<std::path::PathBuf> {
        self.imp().pending_dirs.borrow_mut().remove(&pane)
    }

    /// The current directory of the focused pane in the most recently active
    /// Tililix window (GTK lists windows by focus; dialogs are skipped).
    pub(crate) fn focused_dir(&self) -> Option<std::path::PathBuf> {
        gtk4::prelude::GtkApplicationExt::windows(self)
            .into_iter()
            .find_map(|w| w.downcast::<crate::window::Window>().ok())?
            .focused_dir()
    }

    /// Whether the workspace exists yet (the first activation seeds it).
    pub(crate) fn is_seeded(&self) -> bool {
        self.imp().workspace.borrow().is_some()
    }

    /// Numbers `pane` if it has no number yet. Called before its child is
    /// forked, so the child can be told its number (`TILILIX_PANE`).
    pub(crate) fn assign_pane_number(&self, pane: tililix_core::PaneId) -> u32 {
        self.imp().pane_numbers.borrow_mut().assign(pane)
    }

    /// The public number of `pane`; `None` once the model dropped it.
    pub(crate) fn pane_number(&self, pane: tililix_core::PaneId) -> Option<u32> {
        self.imp().pane_numbers.borrow().number(pane)
    }

    /// The live pane with public number `n`.
    pub(crate) fn pane_for_number(&self, n: u32) -> Option<tililix_core::PaneId> {
        self.imp().pane_numbers.borrow().resolve(n)
    }

    /// Pane attention state (see `crate::notifications`).
    pub(crate) fn attention(&self) -> &crate::notifications::Runtime {
        &self.imp().attention
    }

    /// The notification settings of `profile` (`None` = the default
    /// profile), read from the current config.
    pub(crate) fn notification_settings(
        &self,
        profile: Option<&str>,
    ) -> tililix_core::notify::NotificationSettings {
        let config = self.imp().config.borrow();
        tililix_core::resolve_profile(profile, &config.default_profile, &config.profiles)
            .0
            .notifications
            .clone()
    }

    /// The global `[notifications]` settings, read when an event or a toast
    /// needs them.
    pub(crate) fn notifications_global(&self) -> tililix_core::notify::GlobalNotificationSettings {
        self.imp().config.borrow().notifications
    }

    /// The `[clipboard]` settings, read when a program's request is applied.
    pub(crate) fn clipboard_config(&self) -> tililix_core::clipboard::ClipboardConfig {
        self.imp().config.borrow().clipboard
    }

    /// Releases the numbers of panes the model no longer holds.
    pub(crate) fn release_pane_numbers(&self) {
        let live = self.workspace().borrow().pane_ids();
        self.imp().pane_numbers.borrow_mut().retain(&live);
    }

    /// Keeps bare `tililix`'s validated request for the first `activate`.
    pub(crate) fn set_startup_request(&self, request: crate::cli_ops::NewPane) {
        *self.imp().startup_request.borrow_mut() = Some(request);
    }

    /// `--no-shaders`: no custom shader runs in this process. Before `run`.
    pub(crate) fn set_shaders_disabled(&self, disabled: bool) {
        self.imp().shaders_disabled.set(disabled);
    }

    /// How bare `tililix` was launched, for the first-run setup. Before `run`.
    pub(crate) fn set_launch_kind(&self, kind: crate::first_run::LaunchKind) {
        self.imp().launch_kind.set(kind);
    }

    /// Takes what `startup` read of `config.toml`; `None` once taken or before `startup`.
    pub(crate) fn take_first_run_read(&self) -> Option<std::io::Result<String>> {
        self.imp().first_run_read.borrow_mut().take()
    }

    /// Stages what `startup` would have read, for a display test of the first window.
    #[cfg(test)]
    pub(crate) fn set_first_run_read_for_test(&self, read: std::io::Result<String>) {
        *self.imp().first_run_read.borrow_mut() = Some(read);
    }

    /// Marks this run as failed for lack of OpenGL: no window opens and `main` exits 1.
    pub(crate) fn set_gl_unavailable(&self) {
        self.imp().gl_unavailable.set(true);
    }

    /// Whether this run quit because OpenGL is unusable.
    pub(crate) fn gl_unavailable(&self) -> bool {
        self.imp().gl_unavailable.get()
    }

    /// Whether the app is quitting: `shutdown` has started, so every window is going.
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.imp().shutting_down.get()
    }

    /// Returns the shared workspace model.
    ///
    /// Clones the `Rc` handle out of the cell so no `RefCell` borrow of the
    /// registry outlives the call. Panics if invoked before `seed_workspace`
    /// seeds the workspace — an unreachable ordering, since every gesture runs
    /// after the first `activate`.
    pub(crate) fn workspace(&self) -> std::rc::Rc<std::cell::RefCell<tililix_core::Workspace>> {
        self.imp()
            .workspace
            .borrow()
            .clone()
            .expect("workspace is seeded by seed_workspace before any op")
    }

    /// Returns a clone of the current config.
    ///
    /// Used by terminal creation to read scrollback, shell, and cursor settings.
    pub(crate) fn config(&self) -> tililix_core::Config {
        self.imp().config.borrow().clone()
    }

    /// Repaints on every change of the display's compositing state: window chrome and
    /// every pane's background take the new effective opacity. Called once from `startup`.
    pub(crate) fn watch_compositing(&self, display: &gdk4::Display) {
        let weak = self.downgrade();
        gdk4::prelude::DisplayExt::connect_composited_notify(display, move |_| {
            if let Some(app) = weak.upgrade() {
                app.refresh_opacity();
            }
        });
    }

    /// Rebuilds every window's stylesheet and re-pushes every pane's background.
    fn refresh_opacity(&self) {
        self.refresh_all_window_chrome();
        for tab in self.tab_widgets_snapshot() {
            tab.repaint_pane_tints();
        }
    }

    /// The themes folder's library, shared: a reload replaces it, so a held `Rc` keeps the
    /// library it was taken from.
    pub(crate) fn themes(&self) -> std::rc::Rc<tililix_core::ThemeLibrary> {
        std::rc::Rc::clone(&self.imp().themes.borrow())
    }

    /// Creates the config folder when missing, then watches `config.toml` and `themes/`, so
    /// hot reload works on a first run too. Never creates `themes/`: its absence is what
    /// tells the first copy to fill it.
    fn start_watchers(&self) {
        let dir = crate::config_watcher::config_dir();
        if let Err(e) = crate::shader_library::ensure_dir(&dir) {
            log::warn!("cannot create the config folder {}: {e}", dir.display());
        }
        *self.imp().config_watcher.borrow_mut() = crate::config_watcher::ConfigWatcher::start();
        let weak = self.downgrade();
        *self.imp().theme_watcher.borrow_mut() =
            crate::theme_folder::ThemeWatcher::start(move || {
                if let Some(app) = weak.upgrade() {
                    app.reload_themes();
                }
            });
    }

    /// Re-reads the themes folder (a broken file keeps its last good version) and, when the
    /// library changed, applies it as a `COLOR_SCHEMES` change: panes, chrome and light/dark
    /// mode follow. Before the first window there is nothing to repaint: only stored.
    pub(crate) fn reload_themes(&self) {
        let previous = self.themes();
        let (themes, warnings) =
            crate::theme_folder::read_folder(&crate::theme_folder::themes_dir(), &previous);
        for w in &warnings {
            log::warn!("themes: {w}");
        }
        if themes == *previous {
            return;
        }
        log::info!("themes changed: {} in the folder", themes.len());
        *self.imp().themes.borrow_mut() = std::rc::Rc::new(themes);
        if self.imp().workspace.borrow().is_none() {
            return;
        }
        let config = self.config();
        self.apply_config_changes(&config, tililix_core::ConfigChange::COLOR_SCHEMES);
    }

    /// Replaces the themes without reading the folder, so a display test can stage them.
    #[cfg(test)]
    pub(crate) fn set_themes_for_test(&self, themes: tililix_core::ThemeLibrary) {
        *self.imp().themes.borrow_mut() = std::rc::Rc::new(themes);
    }

    /// Registers a tab widget under its `TabId`.
    pub(crate) fn register_tab(&self, id: tililix_core::TabId, widget: &crate::tab::TabWidget) {
        self.imp()
            .tab_origins
            .borrow_mut()
            .entry(id)
            .or_insert_with(glib::monotonic_time);
        self.imp()
            .tab_widgets
            .borrow_mut()
            .insert(id, widget.clone());
    }

    /// Drops a tab widget from the registry.
    pub(crate) fn unregister_tab(&self, id: tililix_core::TabId) {
        self.imp().tab_widgets.borrow_mut().remove(&id);
    }

    /// Origin of `tab`'s shader clock: the instant it was first registered in this process
    /// (µs of `glib::monotonic_time`). A tab never registered gets this instant.
    pub(crate) fn tab_origin_us(&self, tab: tililix_core::TabId) -> i64 {
        *self
            .imp()
            .tab_origins
            .borrow_mut()
            .entry(tab)
            .or_insert_with(glib::monotonic_time)
    }

    /// Resolves a `TabId` to a clone of its live tab widget, if any.
    pub(crate) fn tab_widget(&self, id: tililix_core::TabId) -> Option<crate::tab::TabWidget> {
        self.imp().tab_widgets.borrow().get(&id).cloned()
    }

    /// Registers a window widget under its `WindowId`.
    pub(crate) fn register_window(
        &self,
        id: tililix_core::WindowId,
        widget: &crate::window::Window,
    ) {
        self.imp()
            .windows_by_id
            .borrow_mut()
            .insert(id, widget.clone());
    }

    /// Drops a window widget from the registry.
    pub(crate) fn unregister_window(&self, id: tililix_core::WindowId) {
        self.imp().windows_by_id.borrow_mut().remove(&id);
    }

    /// Sets (or clears) the origin guard for a close in flight.
    ///
    /// Pass `Some(tid)` before letting libadwaita complete a user tab-close of
    /// `tid`'s page, so the reconcile's tab teardown skips `close_page`;
    /// clear it (`None`) once the reconcile has run.
    pub(crate) fn set_closing_from_ui(&self, tab: Option<tililix_core::TabId>) {
        self.imp().closing_from_ui.set(tab);
    }

    /// Returns the tab whose page a user tab-close is already removing, if
    /// any. The reconcile's `remove_tab` skips `close_page` for a match.
    pub(crate) fn closing_from_ui(&self) -> Option<tililix_core::TabId> {
        self.imp().closing_from_ui.get()
    }

    /// The re-entrancy guard cell, for [`crate::reconcile::ApplyGuard`].
    pub(crate) fn applying_flag(&self) -> &std::cell::Cell<bool> {
        &self.imp().applying
    }

    /// Whether a reconcile is currently applying (view→model handlers must
    /// return early).
    pub(crate) fn is_applying(&self) -> bool {
        self.imp().applying.get()
    }

    /// Resolves a `WindowId` to a clone of its live window widget, if any.
    pub(crate) fn window_widget(
        &self,
        id: tililix_core::WindowId,
    ) -> Option<crate::window::Window> {
        self.imp().windows_by_id.borrow().get(&id).cloned()
    }

    /// Cancels the recent-use tab cycle of every window.
    pub(crate) fn cancel_recent_cycles(&self) {
        // Cloned out so no registry borrow is held while a window applies.
        let windows: Vec<crate::window::Window> = self
            .imp()
            .windows_by_id
            .borrow()
            .values()
            .cloned()
            .collect();
        for window in windows {
            window.cancel_recent_cycle();
        }
    }

    /// Snapshots every registered tab widget (clones the handles out) so the
    /// orphan sweep can iterate them without holding the registry borrow across
    /// a `drop_pane` GTK call.
    pub(crate) fn tab_widgets_snapshot(&self) -> Vec<crate::tab::TabWidget> {
        self.imp().tab_widgets.borrow().values().cloned().collect()
    }

    /// Re-reads the config file, diffs against current, and applies changes.
    ///
    /// Called by `ConfigWatcher` on the GTK main thread after debounce.
    /// If the config file was deleted, the current config is preserved
    /// (spec: "Config file deleted while running → keep current config").
    /// A file loaded while the first-run setup's page 1 is open ends the setup
    /// ([`crate::first_run::config_file_loaded`]).
    pub fn reload_config(&self) {
        let path = crate::config_watcher::config_path();
        let Some((new_config, _)) = crate::config_watcher::load_config_file(&path) else {
            log::info!("config file missing, keeping current config");
            return;
        };
        // Before the diff: a file equal to the in-memory draft still ends the setup.
        crate::first_run::config_file_loaded();
        let changes = self.replace_config(new_config);
        if !changes.is_empty() {
            log::info!("config changed: {changes:?}");
        }
    }

    /// Keeps `row` showing `key` of `[behavior]` while it lives; see
    /// `apply_config_changes`.
    pub(crate) fn track_behavior_row(
        &self,
        row: &libadwaita::SwitchRow,
        key: fn(&mut tililix_core::BehaviorConfig) -> &mut bool,
    ) {
        self.imp()
            .behavior_rows
            .borrow_mut()
            .push((row.downgrade(), key));
    }

    /// Schedules a debounced write of the current config to the config file.
    ///
    /// Cancels any pending write timer and starts a fresh 500ms one-shot
    /// timer that calls `persist_config()`. Coalesces rapid consecutive
    /// profile edits into a single disk write instead of one per edit.
    ///
    /// The timer clears its own cell when it fires, so a later call never
    /// removes a consumed source (which glib treats as fatal). While writes are
    /// held ([`Self::hold_config_writes`]) it only notes that one is due.
    pub(crate) fn schedule_config_write(&self) {
        let imp = self.imp();
        if imp.config_writes_held.get() {
            imp.config_write_pending.set(true);
            return;
        }

        if let Some(source_id) = imp.write_timer.take() {
            source_id.remove();
        }

        let app_weak = self.downgrade();
        let source_id =
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                if let Some(app) = app_weak.upgrade() {
                    app.imp().write_timer.set(None);
                    app.persist_config();
                }
            });
        imp.write_timer.set(Some(source_id));
    }

    /// Holds or releases config writes. While they are held, nothing reaches the disk: a write
    /// already scheduled is cancelled and a new one is only noted. The release schedules one
    /// if any was due. Shutdown flushes only a scheduled write, so quitting while writes are
    /// held writes nothing.
    pub(crate) fn hold_config_writes(&self, held: bool) {
        let imp = self.imp();
        imp.config_writes_held.set(held);
        if held {
            if let Some(pending) = imp.write_timer.take() {
                pending.remove();
                imp.config_write_pending.set(true);
            }
        } else if imp.config_write_pending.replace(false) {
            self.schedule_config_write();
        }
    }

    /// Forgets the write noted while writes were held, so their release schedules none. For a
    /// `config.toml` another instance wrote meanwhile: it wins, and is never rewritten.
    pub(crate) fn discard_held_config_write(&self) {
        self.imp().config_write_pending.set(false);
    }

    /// Serializes the saved parts of the current config into the config TOML
    /// and writes it to disk, then shows how that went: see
    /// [`Self::report_save`].
    fn persist_config(&self) {
        let result = self.write_config();
        self.report_save(result);
    }

    /// Reads the existing config file (an empty document if it is missing),
    /// edits the profiles and the global notifications, appearance and
    /// clipboard keys in place, keeping everything else, then marks the
    /// resulting content on the config watcher — via `mark_self_write()` —
    /// *before* writing, so the file-system event this write triggers is
    /// recognized as our own and doesn't cause a reload. A file that cannot be
    /// read or edited is left untouched rather than overwritten, and the write
    /// itself is atomic: see [`crate::config_save::write_atomically`].
    fn write_config(&self) -> Result<(), crate::config_save::SaveFailure> {
        use crate::config_save::SaveFailure;
        let path = crate::config_watcher::config_path();
        let existing = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(SaveFailure::Read(e)),
        };

        let config = self.config();
        let new_content = tililix_core::Config::write_profiles_to_toml(
            &existing,
            &config.default_profile,
            &config.profile_order,
            &config.profiles,
        )
        .and_then(|text| {
            tililix_core::Config::write_notifications_to_toml(&text, &config.notifications)
        })
        .and_then(|text| tililix_core::Config::write_appearance_to_toml(&text, &config.appearance))
        .and_then(|text| tililix_core::Config::write_clipboard_to_toml(&text, &config.clipboard))
        .and_then(|text| tililix_core::Config::write_behavior_to_toml(&text, &config.behavior))
        .map_err(SaveFailure::Edit)?;

        if let Some(watcher) = self.imp().config_watcher.borrow().as_ref() {
            watcher.mark_self_write(&new_content);
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(SaveFailure::CreateDir)?;
        }
        crate::config_save::write_atomically(&path, &new_content).map_err(SaveFailure::Write)?;
        log::info!("wrote config to {}", path.display());
        Ok(())
    }

    /// Logs a failed save and shows it: in every Preferences banner, or, when
    /// no Preferences dialog is open, as one toast in the active window per
    /// run of failures. A successful save hides the banners.
    fn report_save(&self, result: Result<(), crate::config_save::SaveFailure>) {
        use gtk4::prelude::WidgetExt;
        let imp = self.imp();
        let failure = result.err();
        if let Some(failure) = &failure {
            log::warn!(
                "not saving settings to {}: {failure}",
                crate::config_watcher::config_path().display()
            );
        }
        let message = failure
            .as_ref()
            .map(crate::config_save::SaveFailure::message);
        imp.save_banners
            .borrow_mut()
            .retain(|banner| banner.upgrade().is_some());
        let banners: Vec<_> = imp
            .save_banners
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .collect();
        for banner in &banners {
            show_save_error(banner, message.as_deref());
        }
        let dialog_open = banners.iter().any(|banner| banner.root().is_some());
        match &failure {
            None => imp.save_error_toasted.set(false),
            Some(failure) if !dialog_open && !imp.save_error_toasted.get() => {
                imp.save_error_toasted
                    .set(self.toast_save_error(&failure.reason()));
            }
            Some(_) => {}
        }
        *imp.save_error.borrow_mut() = message;
    }

    /// Shows a failed save's `reason` as a toast in the active window, or in
    /// any terminal window when none is active. Returns whether a window showed it.
    fn toast_save_error(&self, reason: &str) -> bool {
        self.toast_host_notice(&tililix_i18n::gettext(crate::config_save::HEADLINE), reason)
    }

    /// Shows `title` and `body` as a toast in the active window (or any terminal
    /// window), outside the notification routing: no pane sent it. Returns
    /// whether a window showed it.
    pub(crate) fn toast_host_notice(&self, title: &str, body: &str) -> bool {
        use gtk4::prelude::GtkApplicationExt;
        let window = self
            .active_window()
            .and_downcast::<crate::window::Window>()
            .or_else(|| self.imp().windows_by_id.borrow().values().next().cloned());
        let Some(window) = window else {
            return false;
        };
        let content = crate::toast::ToastContent {
            origin: "",
            dot: None,
            colors: crate::notifications::window_toast_colors(self, &window),
            title,
            body,
            target: None,
        };
        window
            .show_toast(&content, self.notifications_global().toast_position)
            .is_some()
    }

    /// Keeps `banner` showing the last save failure until a save succeeds.
    pub(crate) fn track_save_banner(&self, banner: &libadwaita::Banner) {
        show_save_error(banner, self.imp().save_error.borrow().as_deref());
        self.imp()
            .save_banners
            .borrow_mut()
            .push(banner.downgrade());
    }

    /// Makes `new_config` the live config and applies what changed, like a reload, without
    /// writing it. Returns the change, empty when there was none (then nothing happens).
    pub(crate) fn replace_config(
        &self,
        new_config: tililix_core::Config,
    ) -> tililix_core::ConfigChange {
        let changes = self.imp().config.borrow().diff(&new_config);
        if changes.is_empty() {
            return changes;
        }
        let old = std::mem::replace(&mut *self.imp().config.borrow_mut(), new_config.clone());
        crate::shaders::registry().on_config_replaced(Some(&old), &new_config);
        self.apply_config_changes(&new_config, changes);
        changes
    }

    /// Replaces the current config, diffs, applies changes, and persists.
    /// Any non-empty change is written, a `PROFILE_ORDER`-only one included.
    pub(crate) fn apply_and_persist_config(&self, new_config: tililix_core::Config) {
        if !self.replace_config(new_config).is_empty() {
            self.schedule_config_write();
        }
    }

    /// Dispatches config changes to the appropriate subsystems.
    ///
    /// Each flag in `changes` gates one subsystem update, so unchanged
    /// sections incur zero work. Order matters only insofar as keybinds
    /// should reload before any action that might trigger a bound key.
    /// `PROFILE_ORDER` needs nothing here: the menus, the creation picker and
    /// Preferences read the order each time they open.
    pub(crate) fn apply_config_changes(
        &self,
        config: &tililix_core::Config,
        changes: tililix_core::ConfigChange,
    ) {
        // A reload may rebind or switch off the cycle's key, and a release
        // matched against the old table could never end it.
        self.cancel_recent_cycles();

        if changes.contains(tililix_core::ConfigChange::KEYBINDINGS) {
            crate::keybinds::reload_keybinds(&config.keybindings);
        }

        // Turning a kind off clears the indicators it left on every pane.
        if changes.contains(tililix_core::ConfigChange::NOTIFICATIONS) {
            crate::notifications::resync(self);
        }
        // Events and toasts read the rest of `NOTIFICATIONS_GLOBAL` when they
        // happen, so toasts already shown keep their position; the accent
        // colour repaints what is shown, the windows' dialogs included.
        if changes.contains(tililix_core::ConfigChange::NOTIFICATIONS_GLOBAL) {
            crate::notifications::resync_soon(self);
            self.refresh_all_window_chrome();
        }

        // Deny lives in each pane's terminal (it acts on the parse thread);
        // Allow and Ask are read when a request is applied.
        if changes.contains(tililix_core::ConfigChange::CLIPBOARD) {
            for tab in &self.tab_widgets_snapshot() {
                tab.apply_clipboard_to_terminals(&config.clipboard);
            }
        }

        // The appearance keys are the context indicators — the frame and the
        // background tint — and both are drawn by the same pass, so a repaint
        // is the whole of applying them. Without this the values only took
        // effect the next time something else happened to repaint a tab.
        if changes.contains(tililix_core::ConfigChange::APPEARANCE) {
            for tab in &self.tab_widgets_snapshot() {
                tab.update_context_visuals();
                tab.apply_appearance_to_terminals(&config.appearance);
            }
        }

        // Setting a row fires its notify handler, which applies the value
        // the config already holds: an empty diff, so nothing loops back.
        // The list is copied out first, so no borrow is held while it runs.
        if changes.contains(tililix_core::ConfigChange::BEHAVIOR) {
            let rows = {
                let mut rows = self.imp().behavior_rows.borrow_mut();
                rows.retain(|(row, _)| row.upgrade().is_some());
                rows.clone()
            };
            for (row, key) in rows {
                if let Some(row) = row.upgrade() {
                    let mut behavior = config.behavior;
                    row.set_active(*key(&mut behavior));
                }
            }
        }

        let recolors = changes.contains(tililix_core::ConfigChange::PROFILES)
            || changes.contains(tililix_core::ConfigChange::COLOR_SCHEMES);
        if recolors {
            let ws = self.workspace();
            let ws = ws.borrow();
            for tab in &self.tab_widgets_snapshot() {
                if let Some(tid) = tab.tab_id() {
                    if let Some(model_tab) = ws.tab(tid) {
                        tab.force_apply_profiles(&model_tab.layout);
                    }
                }
                tab.update_context_visuals();
            }
            // Attention colours come from each pane's scheme.
            crate::notifications::resync_soon(self);
        }

        // The background opacity lives in both stylesheets, and a profile or
        // scheme edit moves every window's colours. Windows, not tabs, are
        // iterated: each reads its own active tab, so a background tab can
        // never repaint the chrome it sits under.
        if recolors || changes.contains(tililix_core::ConfigChange::APPEARANCE) {
            self.apply_color_changes(config);
            self.refresh_all_window_chrome();
        }
    }

    /// Reloads the display-wide chrome stylesheet (header rules of the current themes) and
    /// re-asserts libadwaita's light/dark mode from the default profile.
    pub(crate) fn apply_color_changes(&self, config: &tililix_core::Config) {
        let themes = self.themes();
        if let Some(css) = self.imp().chrome_css.borrow().as_ref() {
            css.load_from_string(&build_chrome_css(&themes));
        }
        apply_color_scheme(config, &themes);
    }

    /// Rebuilds every window's own stylesheet from that window's active tab.
    pub(crate) fn refresh_all_window_chrome(&self) {
        for window in self.known_windows() {
            window.refresh_chrome();
        }
    }

    /// Every terminal window, once each: GTK's window list plus the app's
    /// registry. GTK's list reaches windows the app never modelled (a torn-off
    /// tab the model does not know is presented unregistered); the registry reaches
    /// the windows of an app that was never registered, whose GTK list is
    /// empty (display tests).
    pub(crate) fn known_windows(&self) -> Vec<crate::window::Window> {
        let mut windows: Vec<crate::window::Window> =
            gtk4::prelude::GtkApplicationExt::windows(self)
                .into_iter()
                .filter_map(|w| w.downcast::<crate::window::Window>().ok())
                .collect();
        for window in self.imp().windows_by_id.borrow().values() {
            if !windows.contains(window) {
                windows.push(window.clone());
            }
        }
        windows
    }

    /// Replaces the config without the diff, reload or disk write, so a
    /// display test can stage profiles and then drive the reload itself.
    #[cfg(test)]
    pub(crate) fn set_config_for_test(&self, config: tililix_core::Config) {
        *self.imp().config.borrow_mut() = config;
    }

    /// Seeds the workspace on first use and returns the summary that builds its
    /// first window, or `None` once seeded — a second activation must never
    /// re-seed, or every open window would be orphaned.
    pub(crate) fn seed_workspace(&self) -> Option<tililix_core::ChangeSummary> {
        if self.imp().workspace.borrow().is_some() {
            return None;
        }
        let ws = tililix_core::Workspace::new(tililix_core::IdSource::random());
        let first = &ws.windows()[0];
        let summary = tililix_core::ChangeSummary {
            created_windows: vec![first.id],
            created_tabs: vec![first.tabs[0]],
            ..Default::default()
        };
        *self.imp().workspace.borrow_mut() = Some(std::rc::Rc::new(std::cell::RefCell::new(ws)));
        Some(summary)
    }
}

impl Default for Application {
    fn default() -> Self {
        Self::new(gio::ApplicationFlags::FLAGS_NONE)
    }
}

/// Shows `message` in `banner`, or hides the banner when there is none. The
/// text is never parsed as markup: it can hold a profile name.
fn show_save_error(banner: &libadwaita::Banner, message: Option<&str>) {
    banner.set_use_markup(false);
    if let Some(message) = message {
        banner.set_title(message);
    }
    banner.set_revealed(message.is_some());
}

/// Fonts installed or removed while Tililix runs. On a `gtk-fontconfig-timestamp` bump GTK
/// reloads Fontconfig only when Fontconfig reports its files changed (a change within the same
/// second, or a file dated in the future, defeats that check) and refreshes only its own
/// default font map. The panes draw through the renderer's private font map, which keeps the
/// old configuration until it is rebuilt.
mod fontconfig_refresh {
    use std::cell::{Cell, RefCell};

    use gtk4::prelude::*;

    use crate::ffi;
    use crate::subscribers::{self, Subscribers, Subscription};

    thread_local! {
        /// The FcConfig current after the last reload seen (GTK's or ours); None until the
        /// first window is realised.
        static BASELINE: Cell<Option<usize>> = const { Cell::new(None) };
        /// Watchers waiting for the first realised window; disconnected once it is.
        static WATCHERS: RefCell<Watchers> = const {
            RefCell::new(Watchers {
                toplevels: None,
                realize: Vec::new(),
            })
        };
        /// An idle is queued: later bumps ride on it.
        static QUEUED: Cell<bool> = const { Cell::new(false) };
        /// Reloads run, for the coalescing test.
        #[cfg(test)]
        static REFRESHES: Cell<u32> = const { Cell::new(0) };
        /// Baseline watchers run after the baseline was recorded, for the disconnect test.
        #[cfg(test)]
        static LATE_WATCHER_RUNS: Cell<u32> = const { Cell::new(0) };
        /// Callbacks run after every completed reload.
        static SUBSCRIBERS: Subscribers = const { Subscribers::new() };
    }

    /// Handlers that only exist to record the baseline.
    struct Watchers {
        toplevels: Option<glib::SignalHandlerId>,
        realize: Vec<(glib::WeakRef<gtk4::Window>, glib::SignalHandlerId)>,
    }

    /// Who reloads Fontconfig for a bump.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Reload {
        /// GTK made a new config current first: only the renderer and the panes follow.
        DoneByGtk,
        /// Nobody did: reload, then clear GTK's default font map as GTK would have.
        Ours,
    }

    /// A current config other than the recorded one means GTK reloaded. Without a record, or
    /// when Fontconfig reused the old address, we reload: at worst once too often, never a
    /// missed reload.
    fn reload_for(baseline: Option<usize>, current: usize) -> Reload {
        match baseline {
            Some(seen) if seen != current => Reload::DoneByGtk,
            _ => Reload::Ours,
        }
    }

    /// Main thread, once per process, before the first window: every later bump of
    /// `gtk-fontconfig-timestamp` reaches every pane through one idle.
    pub(super) fn watch(settings: &gtk4::Settings) {
        settings.connect_gtk_fontconfig_timestamp_notify(|_| schedule());
        let id =
            gtk4::Window::toplevels().connect_items_changed(|model, position, _removed, added| {
                count_late_run();
                for index in position..position.saturating_add(added) {
                    let Some(window) = model.item(index).and_downcast::<gtk4::Window>() else {
                        continue;
                    };
                    if window.is_realized() {
                        note_baseline();
                        return;
                    }
                    let id = window.connect_realize(|_| {
                        count_late_run();
                        note_baseline();
                    });
                    WATCHERS.with_borrow_mut(|w| w.realize.push((window.downgrade(), id)));
                }
            });
        WATCHERS.with_borrow_mut(|w| w.toplevels = Some(id));
    }

    /// Counts a watcher run once the baseline is recorded; nothing outside tests.
    fn count_late_run() {
        #[cfg(test)]
        if BASELINE.get().is_some() {
            LATE_WATCHER_RUNS.set(LATE_WATCHER_RUNS.get() + 1);
        }
    }

    /// Records the current config once, then disconnects every baseline watcher. Fontconfig is
    /// loaded by the time a window is realised, so this read never starts its first scan on
    /// the main thread.
    fn note_baseline() {
        if BASELINE.get().is_some() {
            return;
        }
        BASELINE.set(Some(ffi::fc_current_config()));
        let watchers = WATCHERS.with_borrow_mut(|w| Watchers {
            toplevels: w.toplevels.take(),
            realize: std::mem::take(&mut w.realize),
        });
        if let Some(id) = watchers.toplevels {
            gtk4::Window::toplevels().disconnect(id);
        }
        for (window, id) in watchers.realize {
            if let Some(window) = window.upgrade() {
                window.disconnect(id);
            }
        }
    }

    /// One reload per burst of bumps.
    fn schedule() {
        if QUEUED.replace(true) {
            return;
        }
        glib::idle_add_local_once(|| {
            QUEUED.set(false);
            reload();
        });
    }

    /// Reloads Fontconfig unless GTK just did, then rebuilds the renderer's font map, has
    /// every pane re-apply its font (cell metrics may change: grid and PTY follow) and tells
    /// the subscribers. A reload Fontconfig refuses stops before all of that.
    fn reload() {
        #[cfg(test)]
        REFRESHES.set(REFRESHES.get() + 1);
        let by = reload_for(BASELINE.get(), ffi::fc_current_config());
        if by == Reload::Ours && !ffi::fc_reinitialize() {
            log::warn!("Fontconfig could not reload its configuration; fonts stay as they were");
            return;
        }
        BASELINE.set(Some(ffi::fc_current_config()));
        if by == Reload::Ours {
            ffi::fc_font_map_config_changed(&pangocairo::FontMap::default());
        }
        if let Some(app) = crate::gl_context::app_gl() {
            app.fonts().fontconfig_changed();
        }
        let panes = terminals();
        for pane in &panes {
            pane.reload_font();
        }
        log::info!(
            "font configuration reloaded ({by:?}): {} panes re-applied their font",
            panes.len()
        );
        subscribers::notify(&SUBSCRIBERS);
    }

    /// Main thread: `f` runs at the end of every reload that reached the panes, after they
    /// re-applied their fonts; never for a reload Fontconfig refused.
    pub(crate) fn subscribe(f: impl Fn() + 'static) -> Subscription {
        subscribers::subscribe(&SUBSCRIBERS, f)
    }

    /// Every pane under GTK's toplevel windows, background tabs included (a tab view keeps
    /// every page in the widget tree).
    fn terminals() -> Vec<crate::terminal_widget::TerminalWidget> {
        let mut found = Vec::new();
        let mut pending = gtk4::Window::list_toplevels();
        while let Some(widget) = pending.pop() {
            if let Some(pane) = widget.downcast_ref::<crate::terminal_widget::TerminalWidget>() {
                found.push(pane.clone());
                continue;
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                pending.push(next);
            }
        }
        found
    }

    /// A Fontconfig configuration a test rewrites, to change the installed fonts mid-test.
    #[cfg(test)]
    pub(crate) mod test_support {
        use std::path::{Path, PathBuf};
        use std::time::{Duration, SystemTime};

        /// Makes every later timestamp bump reload, as the app does at startup.
        pub(crate) fn watch(settings: &gtk4::Settings) {
            super::watch(settings);
        }

        /// Bundled fonts by the directory they are copied to: `mono` is listed from the
        /// start, `code` only once the configuration is rewritten.
        const FONTS: [(&str, &str); 4] = [
            ("mono", "FiraMono-Regular.ttf"),
            ("mono", "FiraMono-Bold.ttf"),
            ("code", "FiraCode-Regular.ttf"),
            ("code", "FiraCode-Bold.ttf"),
        ];

        /// Writes `root/fonts.conf` listing `mono` (and `code` when asked), its cache under
        /// `root`, dated a minute ago: Fontconfig's own staleness check, which gates GTK's
        /// reload, sees nothing newer than its last scan.
        pub(crate) fn write_conf(root: &Path, with_code: bool) -> PathBuf {
            let dir = |name: &str| format!("  <dir>{}</dir>\n", root.join(name).display());
            let mut dirs = dir("mono");
            if with_code {
                dirs.push_str(&dir("code"));
            }
            let text = format!(
                "<?xml version=\"1.0\"?>\n\
                 <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
                 <fontconfig>\n{dirs}  <cachedir>{}</cachedir>\n</fontconfig>\n",
                root.join("cache").display()
            );
            let conf = root.join("fonts.conf");
            std::fs::write(&conf, text).expect("fonts.conf written");
            std::fs::File::options()
                .write(true)
                .open(&conf)
                .expect("fonts.conf reopened")
                .set_modified(SystemTime::now() - Duration::from_secs(60))
                .expect("mtime set in the past");
            conf
        }

        /// Copies the bundled fonts under a fresh directory, configures only `mono`, points
        /// Fontconfig at it and starts GTK; returns the directory for `write_conf`.
        pub(crate) fn start_with_mono_only() -> PathBuf {
            let root =
                std::env::temp_dir().join(format!("tililix-fontconfig-{}", std::process::id()));
            let bundled = crate::test_display::test_fonts_conf()
                .parent()
                .expect("the bundled fonts directory")
                .to_path_buf();
            for (dir, file) in FONTS {
                std::fs::create_dir_all(root.join(dir)).expect("font dir");
                std::fs::copy(bundled.join(file), root.join(dir).join(file)).expect("font copied");
            }
            let conf = write_conf(&root, false);
            std::env::set_var("FONTCONFIG_FILE", &conf);
            crate::test_display::init_test_display();
            root
        }

        /// Two timestamp bumps in a row, as a burst.
        pub(crate) fn bump_twice(settings: &gtk4::Settings) {
            let stamp = settings.gtk_fontconfig_timestamp();
            settings.set_gtk_fontconfig_timestamp(stamp.wrapping_add(1));
            settings.set_gtk_fontconfig_timestamp(stamp.wrapping_add(2));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::test_support::{bump_twice, start_with_mono_only, write_conf};
        use super::*;
        use crate::presenter::test_support::pump_until;
        use crate::terminal_widget::TerminalWidget;
        use std::path::Path;
        use std::time::Duration;

        #[test]
        fn reload_for_reloads_unless_the_config_moved() {
            assert_eq!(
                reload_for(None, 0x10),
                Reload::Ours,
                "no record yet: reload"
            );
            assert_eq!(
                reload_for(Some(0x10), 0x10),
                Reload::Ours,
                "same config: GTK skipped (or Fontconfig reused the address)"
            );
            assert_eq!(
                reload_for(Some(0x10), 0x20),
                Reload::DoneByGtk,
                "a new current config: GTK reloaded"
            );
        }

        /// A pane running `cat`, not yet in a window.
        fn new_pane() -> TerminalWidget {
            let launch = tililix_pty::Launch::command(&["cat".into()], Path::new("/"))
                .expect("cat is on PATH");
            crate::terminal_widget::set_pending_launch(launch, None);
            TerminalWidget::new()
        }

        /// A profile asking for `family` at 11 pt.
        fn profile(family: &str) -> tililix_core::Profile {
            tililix_core::Profile {
                font_family: family.into(),
                font_size: 11.0,
                ..tililix_core::Profile::default()
            }
        }

        /// Pumps until `pane` drew a frame.
        fn drew(pane: &TerminalWidget) -> bool {
            pump_until(Duration::from_secs(5), || {
                pane.last_frame_params().is_some()
            })
        }

        /// A pane on "Fira Code" while only Fira Mono is configured resolves Fira Mono; once
        /// the configuration lists Fira Code and the timestamp is bumped (twice, as a burst),
        /// the pane resolves Fira Code and its cells grow to Fira Code's height.
        #[test]
        #[ignore = "needs a display; run alone via scripts/gtk-test.sh fontconfig_reload_reaches_panes"]
        fn fontconfig_reload_reaches_panes() {
            let root = start_with_mono_only();
            let settings = gtk4::Settings::default().expect("GTK is initialised");
            watch(&settings);

            let term = new_pane();
            let window = gtk4::Window::new();
            window.set_child(Some(&term));
            window.present();
            term.apply_font_config(&profile("Fira Code"));
            assert!(drew(&term), "the pane never drew");
            let before = term.cell_height();
            assert!(before.is_some(), "precondition: a font is applied");
            assert_eq!(
                term.resolved_font_family().as_deref(),
                Some("Fira Mono"),
                "precondition: Fira Code is not configured yet"
            );

            let runs = REFRESHES.get();
            write_conf(&root, true);
            bump_twice(&settings);
            let reached = pump_until(Duration::from_secs(5), || {
                term.resolved_font_family().as_deref() == Some("Fira Code")
            });
            let family = term.resolved_font_family();
            let after = term.cell_height();
            window.destroy();
            let _ = std::fs::remove_dir_all(&root);

            assert!(
                reached,
                "the pane still resolves {family:?} after the font configuration changed"
            );
            assert!(
                after > before,
                "the pane kept its old cell height: {before:?} -> {after:?}"
            );
            assert_eq!(
                REFRESHES.get() - runs,
                1,
                "a burst of two bumps reloads once"
            );
        }

        /// The bounding box (width, height) of the magenta pixels `cursor_probe.glsl` paints
        /// where the current-cursor uniform points; None when there are none.
        fn probed_cursor(texture: &gdk4::Texture) -> Option<(usize, usize)> {
            let mut downloader = gdk4::TextureDownloader::new(texture);
            downloader.set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied);
            let (bytes, stride) = downloader.download_bytes();
            let width = usize::try_from(texture.width()).unwrap_or(0);
            let height = usize::try_from(texture.height()).unwrap_or(0);
            let mut cols = (usize::MAX, 0);
            let mut rows = (usize::MAX, 0);
            for y in 0..height {
                for x in 0..width {
                    let at = y * stride + x * 4;
                    if bytes.get(at..at + 4) == Some(&[255, 0, 255, 255][..]) {
                        cols = (cols.0.min(x), cols.1.max(x));
                        rows = (rows.0.min(y), rows.1.max(y));
                    }
                }
            }
            (cols.0 != usize::MAX).then(|| (cols.1 - cols.0 + 1, rows.1 - rows.0 + 1))
        }

        /// Whether the pane's newest frame is shaded and its probed cursor (a bar: only its
        /// height is a cell's) is as tall as a cell of the presenter's current metrics.
        fn cursor_matches_cells(term: &TerminalWidget) -> bool {
            let shaded = term
                .last_frame_params()
                .is_some_and(|params| params.shader.is_some());
            let cell_height = term.device_cell_for_test().map(|(_, h)| h as usize);
            let probed_height = term
                .latest_texture_for_test()
                .as_ref()
                .and_then(probed_cursor)
                .map(|(_, h)| h);
            shaded && cell_height.is_some() && probed_height == cell_height
        }

        /// A shaded pane whose cells grow with the font configuration: the reload rebuilds its
        /// scene (rows drawn again through the chain) and moves the cursor uniform to the new
        /// cell size.
        #[test]
        #[ignore = "needs a display; run alone via scripts/gtk-test.sh fontconfig_reload_reaches_shaded_panes"]
        fn fontconfig_reload_reaches_shaded_panes() {
            use crate::presenter::test_support::corpus_path;
            let root = start_with_mono_only();
            let settings = gtk4::Settings::default().expect("GTK is initialised");
            watch(&settings);
            let shaded = tililix_core::Profile {
                custom_shaders: vec![tililix_core::ShaderPath {
                    raw: corpus_path("cursor_probe.glsl").display().to_string(),
                    optional: false,
                }],
                custom_shader_animation: tililix_core::ShaderAnimation::Off,
                ..profile("Fira Code")
            };
            let mut config = tililix_core::Config::default();
            config.profiles.insert("fx".into(), shaded.clone());
            crate::shaders::registry().on_config_replaced(None, &config);

            let term = new_pane();
            let window = gtk4::Window::new();
            window.set_child(Some(&term));
            window.present();
            term.apply_font_config(&shaded);
            term.apply_shader_profile("fx", &shaded);
            let linked = pump_until(Duration::from_secs(20), || cursor_matches_cells(&term));
            let before = term.device_cell_for_test();
            let first = term.latest_texture_for_test();

            write_conf(&root, true);
            bump_twice(&settings);
            let followed = pump_until(Duration::from_secs(5), || {
                term.device_cell_for_test() != before && cursor_matches_cells(&term)
            });
            let after = term.device_cell_for_test();
            let probed = (
                first.as_ref().and_then(probed_cursor),
                term.latest_texture_for_test()
                    .as_ref()
                    .and_then(probed_cursor),
            );
            let family = term.resolved_font_family();
            window.destroy();
            let _ = std::fs::remove_dir_all(&root);

            assert!(linked, "the chain never shaded the pane: probed {probed:?}");
            assert_eq!(
                family.as_deref(),
                Some("Fira Code"),
                "precondition: reloaded"
            );
            assert!(
                followed,
                "cells {before:?} -> {after:?}, probed cursor (before, after) {probed:?}"
            );
            assert!(
                after.map(|c| c.1) > before.map(|c| c.1),
                "the cells did not grow: {before:?} -> {after:?}"
            );
        }

        /// A pane in a background tab (drawn once, then hidden behind another tab) takes the
        /// new configuration too: its cells grow to Fira Code's height.
        #[test]
        #[ignore = "needs a display; run alone via scripts/gtk-test.sh fontconfig_reload_reaches_background_tabs"]
        fn fontconfig_reload_reaches_background_tabs() {
            let root = start_with_mono_only();
            let settings = gtk4::Settings::default().expect("GTK is initialised");
            watch(&settings);

            let tabs = libadwaita::TabView::new();
            let window = gtk4::Window::new();
            window.set_child(Some(&tabs));
            window.present();
            let panes = [new_pane(), new_pane()];
            for pane in &panes {
                let page = tabs.append(pane);
                tabs.set_selected_page(&page);
                pane.apply_font_config(&profile("Fira Code"));
                assert!(drew(pane), "a tab never drew");
            }
            let [background, foreground] = &panes;
            assert!(
                !background.is_mapped() && foreground.is_mapped(),
                "precondition: the first tab is in the background"
            );
            let before = background.cell_height();
            assert!(before.is_some(), "precondition: a font is applied");

            write_conf(&root, true);
            bump_twice(&settings);
            let grew = pump_until(Duration::from_secs(5), || {
                background.cell_height() > before && foreground.cell_height() > before
            });
            let heights = (background.cell_height(), foreground.cell_height());
            window.destroy();
            let _ = std::fs::remove_dir_all(&root);

            assert!(
                grew,
                "from {before:?}, (background, foreground) cell heights are {heights:?}"
            );
        }

        /// Once the first window is realised and the baseline recorded, neither the toplevel
        /// list watcher nor the realize watchers of windows still unrealised then run again.
        #[test]
        #[ignore = "needs a display; run alone via scripts/gtk-test.sh fontconfig_reload_stops_watching_windows"]
        fn fontconfig_reload_stops_watching_windows_once_the_baseline_is_set() {
            crate::test_display::init_test_display();
            watch(&gtk4::Settings::default().expect("GTK is initialised"));
            let first = gtk4::Window::new();
            let waiting = gtk4::Window::new();
            first.present();
            assert!(
                pump_until(Duration::from_secs(5), || BASELINE.get().is_some()),
                "the first realised window set no baseline"
            );
            waiting.present();
            let later = gtk4::Window::new();
            later.present();
            pump_until(Duration::from_millis(200), || false);
            let late = LATE_WATCHER_RUNS.get();
            for window in [first, waiting, later] {
                window.destroy();
            }
            assert_eq!(late, 0, "a watcher still ran after the baseline was set");
        }

        /// A profile font refused while the pane kept its previous one (as a family not
        /// installed yet can be) is requested again once the configuration changes.
        #[test]
        #[ignore = "needs a display; run alone via scripts/gtk-test.sh fontconfig_reload_retries_a_refused_font"]
        fn fontconfig_reload_retries_a_refused_font() {
            use crate::presenter::test_support::refuse_family;
            let root = start_with_mono_only();
            let settings = gtk4::Settings::default().expect("GTK is initialised");
            watch(&settings);

            let term = new_pane();
            let window = gtk4::Window::new();
            window.set_child(Some(&term));
            window.present();
            term.apply_font_config(&profile("Fira Mono"));
            assert!(drew(&term), "the pane never drew");
            refuse_family(Some("Fira Code"));
            term.apply_font_config(&profile("Fira Code"));
            assert_eq!(
                term.font_family(),
                "Fira Mono",
                "precondition: the pane kept its previous font"
            );

            refuse_family(None);
            write_conf(&root, true);
            bump_twice(&settings);
            let retried = pump_until(Duration::from_secs(5), || term.font_family() == "Fira Code");
            let family = term.font_family();
            window.destroy();
            let _ = std::fs::remove_dir_all(&root);

            assert!(
                retried,
                "the refused profile font was not retried: the pane is on {family:?}"
            );
        }

        /// A completed reload notifies subscribers once per burst, after the panes, and the
        /// font catalogue (subscribed itself) lists the new family afterwards.
        #[test]
        #[ignore = "needs a display; run alone via scripts/gtk-test.sh fontconfig_reload_notifies_subscribers"]
        fn fontconfig_reload_notifies_subscribers_and_rebuilds_the_catalogue() {
            use std::cell::Cell;
            use std::rc::Rc;
            let root = start_with_mono_only();
            let settings = gtk4::Settings::default().expect("GTK is initialised");
            watch(&settings);
            let has_code = || crate::font_catalog::catalog().lookup("Fira Code").is_some();
            assert!(!has_code(), "precondition: Fira Code is not configured yet");
            let notified = Rc::new(Cell::new(0));
            let _subscription = {
                let notified = notified.clone();
                subscribe(move || notified.set(notified.get() + 1))
            };

            write_conf(&root, true);
            bump_twice(&settings);
            let rebuilt = pump_until(Duration::from_secs(5), || notified.get() > 0 && has_code());
            pump_until(Duration::from_millis(200), || false);
            let count = notified.get();
            let _ = std::fs::remove_dir_all(&root);

            assert!(
                rebuilt,
                "the catalogue still lacks Fira Code after the reload ({count} notifications)"
            );
            assert_eq!(count, 1, "a burst of two bumps notifies once");
        }
    }
}

pub(crate) use fontconfig_refresh::subscribe as on_fontconfig_change;
#[cfg(test)]
pub(crate) use fontconfig_refresh::test_support as fontconfig_test_support;

/// The pane chrome stylesheet (separators, header, scrollbar, dots, status
/// pills, find card) for a background of `separator_color`.
fn pane_chrome_css(separator_color: &str) -> String {
    let win = crate::window::TILILIX_WINDOW_CLASS;
    let status_css = crate::pane_status::STATUS_CSS;
    let find_css = crate::find_card::FIND_CARD_CSS;
    let switcher_css = crate::switcher_card::SWITCHER_CARD_CSS;
    let handle = crate::tab::SPLIT_HANDLE;
    let percent_css = crate::preferences::percent_scale::PERCENT_SCALE_CSS;
    format!(
        "window.{win} paned > separator {{ \
                     background-color: {separator_color}; \
                     min-width: {handle}px; \
                     min-height: {handle}px; \
                 }} \
                 .pane-header {{ \
                     background: rgba(255,255,255,0.06); \
                     padding: 4px 8px; \
                     font-size: 0.9em; \
                     min-height: 26px; \
                 }} \
                 .pane-header button {{ \
                     min-width: 20px; \
                     min-height: 20px; \
                     padding: 2px; \
                     -gtk-icon-size: 14px; \
                 }} \
                 .terminal-scrollbar {{ \
                     opacity: 0.3; \
                 }} \
                 .terminal-scrollbar:hover {{ \
                     opacity: 0.7; \
                 }} \
                 .terminal-scrollbar range trough {{ \
                     min-width: 6px; \
                 }} \
                 .terminal-scrollbar range slider {{ \
                     min-width: 4px; \
                 }} \
                 button.circular.context-dot {{ \
                     min-width: 12px; \
                     min-height: 12px; \
                     padding: 4px; \
                     margin: 0; \
                 }} \
                 button.circular.context-picker {{ \
                     min-width: 16px; \
                     min-height: 16px; \
                     padding: 2px; \
                     margin: 0; \
                 }} \
                 {status_css} {find_css} {switcher_css} {percent_css}"
    )
}

#[cfg(test)]
pub(crate) fn pane_chrome_css_for_test() -> String {
    pane_chrome_css("rgb(0,0,0)")
}

#[cfg(test)]
mod tests {
    use super::{
        build_chrome_css, build_dialog_css, build_popover_css, build_window_css, sample_stops,
        GradientStop, WindowChrome,
    };

    /// A scheme with the given background and foreground, `#rrggbb` each.
    fn scheme(bg: &str, fg: &str) -> tililix_core::ColorScheme {
        let base = tililix_core::color_scheme::default_scheme();
        tililix_core::ColorScheme {
            background: tililix_core::HexColor::from_hex(bg).expect("valid hex"),
            foreground: tililix_core::HexColor::from_hex(fg).expect("valid hex"),
            ..base.clone()
        }
    }

    #[test]
    fn a_tooltip_over_a_popover_gets_its_own_readable_colours() {
        for (bg, fg) in [("#fafafa", "#222222"), ("#101010", "#eeeeee")] {
            let css = build_popover_css("tililix-w-1", &scheme(bg, fg));
            let label = rule_body(&css, ".tililix-w-1 tooltip.background label")
                .expect("a tooltip label rule");
            assert!(label.contains("color:"), "{label}");
            assert!(
                css.contains(".tililix-w-1 tooltip.background { background-color:"),
                "{css}"
            );
        }
    }

    #[test]
    fn a_flat_or_about_dialog_header_wears_the_body_colour() {
        let css = build_dialog_css("tililix-w-1", tililix_core::color_scheme::default_scheme());
        for selector in [
            ".tililix-w-1 dialog headerbar.flat",
            ".tililix-w-1 dialog.about headerbar",
        ] {
            let body =
                rule_body(&css, selector).unwrap_or_else(|| panic!("no rule for {selector}"));
            assert!(body.contains("background: none"), "{selector}: {body}");
        }
    }

    #[test]
    fn the_chrome_css_keeps_percent_values_from_shifting_their_slider() {
        let css = super::pane_chrome_css_for_test();
        let rule = rule_body(&css, "scale.percent-scale value").expect("the percent value rule");
        assert!(rule.contains("tnum"), "{rule}");
        assert!(rule.contains("min-width"), "{rule}");
    }

    #[test]
    fn the_chrome_css_gives_percent_sliders_a_slim_upright_knob() {
        let css = super::pane_chrome_css_for_test();
        let rule = rule_body(&css, "scale.percent-scale.horizontal > trough > slider")
            .expect("the percent knob rule");
        assert!(rule.contains("transform: none"), "no rotation: {rule}");
        assert!(rule.contains("min-width: 6px"), "slim: {rule}");
        assert!(rule.contains("min-height: 20px"), "{rule}");
        assert!(rule.contains("margin: -8px -3px"), "centred: {rule}");
        assert!(rule.contains("border-radius: 3px"), "{rule}");
        assert!(!rule.contains("rotate"), "{rule}");
    }

    /// The declarations of the first rule whose selector list contains
    /// `selector`, or `None`.
    fn rule_body<'a>(css: &'a str, selector: &str) -> Option<&'a str> {
        let at = css.find(selector)?;
        let open = at + css[at..].find('{')?;
        let close = open + css[open..].find('}')?;
        Some(&css[open + 1..close])
    }

    #[test]
    fn app_icon_is_bundled_under_the_canonical_id() {
        use gtk4::gio;
        gio::resources_register_include!("tililix.gresource").expect("resources register");
        let path = format!("/tililix/icons/scalable/apps/{}.svg", tililix_core::APP_ID);
        gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE)
            .expect("app icon should be bundled where the icon theme looks for it");
    }

    /// GTK 4.22 fills every path of a symbolic icon with the foreground, so
    /// a stroke-only path (as Tabler ships them) draws as a solid blob: the
    /// strokes must be converted to filled outlines first.
    #[test]
    fn symbolic_icons_are_filled_outlines() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/scalable/actions");
        for entry in std::fs::read_dir(&dir).expect("the action icons") {
            let path = entry.expect("an icon").path();
            let svg = std::fs::read_to_string(&path).expect("readable icon");
            assert!(
                !svg.contains("stroke") && !svg.contains("fill=\"none\""),
                "{} draws strokes, which GTK fills solid",
                path.display()
            );
        }
    }

    #[test]
    fn data_files_are_named_after_the_app_id() {
        use tililix_core::APP_ID;
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        for icon in [
            format!("icons/hicolor/scalable/apps/{APP_ID}.svg"),
            format!("icons/hicolor/symbolic/apps/{APP_ID}-symbolic.svg"),
        ] {
            assert!(data.join(&icon).is_file(), "missing data/{icon}");
        }
        let desktop = std::fs::read_to_string(data.join(format!("{APP_ID}.desktop")))
            .expect("desktop entry should be named after the app id");
        for key in ["Icon=", "StartupWMClass="] {
            let value = desktop.lines().find_map(|l| l.strip_prefix(key));
            assert_eq!(value, Some(APP_ID), "{key}");
        }
    }

    /// The chrome of a window whose every pane shows `scheme`, with the
    /// default (Auto) accent.
    fn chrome_of(scheme: tililix_core::ColorScheme) -> WindowChrome {
        chrome_with(scheme, tililix_core::notify::AccentColor::Auto)
    }

    /// [`chrome_of`] with the accent `setting` gives (`None` for System).
    fn chrome_with(
        scheme: tililix_core::ColorScheme,
        setting: tililix_core::notify::AccentColor,
    ) -> WindowChrome {
        let (r, g, b) = scheme.background.to_f64();
        let dark = tililix_core::color::is_dark_background(r, g, b);
        let accent = setting.scheme_accent(&scheme);
        WindowChrome {
            stops: vec![GradientStop {
                r,
                g,
                b,
                position: 50.0,
            }],
            zone_dark: [dark; 3],
            focus_dark: dark,
            scheme,
            tab_rule: None,
            accent,
        }
    }

    /// The window gives libadwaita its focused scheme's accent: fill,
    /// text on the fill, and the standalone colour, on its own class.
    #[test]
    fn window_css_hands_libadwaita_the_focused_scheme_accent() {
        use tililix_core::accent::{derive_accent, AccentSource};
        let dark = scheme("#101010", "#eeeeee");
        let accent = derive_accent(&dark, AccentSource::Auto);
        let css = build_window_css(&chrome_of(dark), 1.0, "tililix-w-7");
        let vars = rule_body(&css, ".tililix-w-7 {").expect("the window's accent variables");
        let rgb = crate::scoped_css::rgb;
        assert!(
            vars.contains(&format!("--accent-bg-color: {};", rgb(accent.fill))),
            "{vars}"
        );
        assert!(
            vars.contains(&format!("--accent-fg-color: {};", accent.on_fill.css())),
            "{vars}"
        );
        assert!(
            vars.contains(&format!("--accent-color: {};", rgb(accent.standalone))),
            "{vars}"
        );
    }

    /// The overview's attention dot and suggested buttons wear the fill
    /// directly, so a theme that pins `@accent_bg_color` cannot repaint them;
    /// the buttons' text is the colour chosen for that fill.
    #[test]
    fn the_overview_dot_and_suggested_buttons_wear_the_accent() {
        use tililix_core::notify::AccentColor;
        let dark = scheme("#101010", "#eeeeee");
        let accent = AccentColor::Red.scheme_accent(&dark).expect("not System");
        let css = build_window_css(&chrome_with(dark, AccentColor::Red), 1.0, "tililix-w-7");
        let fill = crate::scoped_css::rgb(accent.fill);
        let dot = rule_body(&css, ".tililix-w-7 tabthumbnail .needs-attention > widget")
            .expect("the overview's attention dot");
        assert!(dot.contains(&format!("background: {fill};")), "{dot}");
        assert!(
            dot.contains(&format!("color-mix(in srgb, {fill} 40%, transparent)")),
            "{dot}"
        );
        for selector in [
            ".tililix-w-7 button.suggested-action",
            ".tililix-w-7 dialog headerbar button.suggested-action",
        ] {
            let body =
                rule_body(&css, selector).unwrap_or_else(|| panic!("no rule for {selector}"));
            assert!(
                body.contains(&format!("background-color: {fill};")),
                "{selector}: {body}"
            );
            assert!(
                body.contains(&format!(" color: {};", accent.on_fill.css())),
                "{selector}: {body}"
            );
        }
    }

    /// Under System the window writes no accent colour at all, no fill
    /// either; the suggested buttons' text still points at libadwaita's
    /// variable.
    #[test]
    fn the_system_accent_is_left_to_libadwaita() {
        use tililix_core::notify::AccentColor;
        let chrome = chrome_with(scheme("#101010", "#eeeeee"), AccentColor::System);
        let css = build_window_css(&chrome, 1.0, "tililix-w-7");
        for absent in [
            "--accent-bg-color:",
            "--accent-fg-color:",
            "--accent-color:",
            "tabthumbnail",
            "switch:checked",
            "check:checked",
        ] {
            assert!(!css.contains(absent), "System writes no `{absent}`: {css}");
        }
        let suggested = rule_body(&css, ".tililix-w-7 button.suggested-action")
            .expect("the suggested buttons' text rule");
        assert_eq!(suggested.trim(), "color: var(--accent-fg-color);");
    }

    /// The dialog Apply button used to take the scheme's cursor colour; the
    /// accent setting decides now.
    #[test]
    fn the_dialog_apply_button_no_longer_takes_the_cursor_colour() {
        use tililix_core::notify::AccentColor;
        let mut dark = scheme("#101010", "#eeeeee");
        dark.cursor = tililix_core::HexColor::from_hex("#00ff00").expect("valid hex");
        let css = build_window_css(&chrome_with(dark, AccentColor::Red), 1.0, "tililix-w-7");
        assert!(!css.contains("rgb(0,255,0)"), "{css}");
    }

    /// Switches, checks and radios inherit the window's variables (measured
    /// by `dialogs_inherit_the_window_accent`), so no rule names them.
    #[test]
    fn inherited_accent_widgets_get_no_direct_rule() {
        let css = build_window_css(&chrome_of(scheme("#101010", "#eeeeee")), 1.0, "tililix-w-7");
        for absent in ["switch:checked", "check:checked", "radio:checked"] {
            assert!(!css.contains(absent), "no direct `{absent}` rule: {css}");
        }
    }

    /// The three schemes the accent is checked on give the window the fills
    /// pinned when the derivation was tuned.
    #[test]
    fn bundled_schemes_give_the_window_their_pinned_accent() {
        let themes = crate::theme_folder::bundled_library();
        for (slug, fill, on_fill) in [
            ("dracula", "rgb(189,147,249)", "rgba(0,0,0,0.8)"),
            ("catppuccin-latte", "rgb(76,79,105)", "white"),
            ("synthwave-84", "rgb(3,237,249)", "rgba(0,0,0,0.8)"),
        ] {
            let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(slug, &themes);
            let css = build_window_css(&chrome_of(scheme.clone()), 1.0, "tililix-w-3");
            let vars = rule_body(&css, ".tililix-w-3 {").expect(slug);
            assert!(
                vars.contains(&format!("--accent-bg-color: {fill};")),
                "{slug}: {vars}"
            );
            assert!(
                vars.contains(&format!("--accent-fg-color: {on_fill};")),
                "{slug}: {vars}"
            );
        }
    }

    /// The display-wide chrome provider is shared by every window, so any
    /// colour in it that comes from a pane would leak the last-painted
    /// window's theme into all the others: no popover palette, no header
    /// foreground, no libadwaita foreground variables.
    #[test]
    fn chrome_css_carries_no_focus_derived_colors() {
        let css = build_chrome_css(&crate::theme_folder::bundled_library());
        for leak in [
            "popover",
            "--headerbar-fg-color",
            "--headerbar-border-color",
            "--window-fg-color",
            ".title",
            "headerbar button",
        ] {
            assert!(
                !css.contains(leak),
                "the shared chrome CSS must not carry `{leak}`: {css}"
            );
        }
        let header = rule_body(&css, "headerbar:backdrop").expect("the header rule");
        assert!(
            !header.contains("color:"),
            "the shared header rule sets no foreground: {header}"
        );
    }

    /// The pane background is the renderer's: a scheme class only sets the
    /// foreground that the header, scrollbar and bell flash draw with.
    #[test]
    fn chrome_css_paints_no_pane_background() {
        let css = build_chrome_css(&crate::theme_folder::bundled_library());
        for slug in tililix_core::color_scheme::bundled_color_schemes().keys() {
            let selector = format!(".scheme-{slug} {{");
            let body = rule_body(&css, &selector)
                .unwrap_or_else(|| panic!("no rule for .scheme-{slug}: {css}"));
            assert!(
                body.contains("color:"),
                ".scheme-{slug} keeps its foreground: {body}"
            );
            assert!(
                !body.contains("background"),
                ".scheme-{slug} paints a background: {body}"
            );
        }
    }

    /// A dark focused scheme gives this window a white header foreground,
    /// its gradient, and popovers with a dark surface and that scheme's light
    /// foreground set directly on `contents` — all keyed on its own class.
    #[test]
    fn window_css_from_a_dark_scheme() {
        let css = build_window_css(&chrome_of(scheme("#101010", "#eeeeee")), 1.0, "tililix-w-7");
        let vars = rule_body(&css, ".tililix-w-7, .tililix-w-7:backdrop").expect("header vars");
        assert!(vars.contains("--headerbar-fg-color: white"), "{vars}");
        assert!(vars.contains("--window-fg-color: white"), "{vars}");
        let title = rule_body(&css, ".tililix-w-7 headerbar .title").expect("header title");
        assert!(title.contains("color: white"), "{title}");
        let bar = rule_body(&css, ".tililix-w-7 toolbarview > .top-bar").expect("gradient");
        assert!(bar.contains("rgba(16,16,16,1)"), "{bar}");
        let body = rule_body(&css, ".tililix-w-7 popover > contents")
            .expect("the window's popover contents are styled");
        assert!(body.contains("background-color: rgb(31,31,31)"), "{body}");
        assert!(body.contains("color: rgb(238,238,238)"), "{body}");
        assert!(
            !css.contains("window.tililix-window"),
            "every rule is keyed on the window's own class"
        );
    }

    /// The inverse: a light focused scheme gives a black header foreground, a
    /// light popover surface and the scheme's dark foreground.
    #[test]
    fn window_css_from_a_light_scheme() {
        let css = build_window_css(&chrome_of(scheme("#fafafa", "#202020")), 1.0, "tililix-w-8");
        let vars = rule_body(&css, ".tililix-w-8, .tililix-w-8:backdrop").expect("header vars");
        assert!(vars.contains("--headerbar-fg-color: black"), "{vars}");
        let title = rule_body(&css, ".tililix-w-8 headerbar .title").expect("header title");
        assert!(title.contains("color: black"), "{title}");
        let bar = rule_body(&css, ".tililix-w-8 toolbarview > .top-bar").expect("gradient");
        assert!(bar.contains("rgba(250,250,250,1)"), "{bar}");
        let body = rule_body(&css, ".tililix-w-8 popover > contents")
            .expect("the window's popover contents are styled");
        assert!(
            body.contains("background-color: rgb(234,234,234)"),
            "{body}"
        );
        assert!(body.contains("color: rgb(32,32,32)"), "{body}");
        let vars = rule_body(&css, ".tililix-w-8 popover {").expect("popover variables");
        assert!(
            vars.contains("--popover-bg-color: rgb(234,234,234)"),
            "{vars}"
        );
        // The high-contrast rule names the card too; its own rule follows.
        let card_rule = ".tililix-w-8 .switcher-card {";
        let opaque = css.match_indices(card_rule).any(|(at, _)| {
            rule_body(&css[at..], card_rule)
                .is_some_and(|b| b.contains("background-color: rgb(234,234,234)"))
        });
        assert!(opaque, "the switcher card is as opaque as a popover: {css}");
    }

    /// Dialogs presented on a window (preferences, shortcuts, about, alerts)
    /// wear the focused pane's scheme like its popovers do, keyed on the
    /// window's class, and their header is not handed the window header's
    /// gradient or foreground.
    #[test]
    fn window_css_themes_its_dialogs_from_the_focused_scheme() {
        let css = build_window_css(&chrome_of(scheme("#101010", "#eeeeee")), 1.0, "tililix-w-7");
        let vars = rule_body(&css, ".tililix-w-7 dialog {").expect("dialog palette");
        assert!(vars.contains("--dialog-bg-color: rgb(31,31,31)"), "{vars}");
        assert!(
            vars.contains("--dialog-fg-color: rgb(238,238,238)"),
            "{vars}"
        );
        assert!(
            vars.contains("--window-fg-color: rgb(238,238,238)"),
            "{vars}"
        );
        let bar = rule_body(&css, ".tililix-w-7 dialog toolbarview > .top-bar").expect("reset");
        assert!(bar.contains("background: initial"), "{bar}");
        let center = rule_body(&css, ".tililix-w-7 dialog .toolbar-center *").expect("title");
        assert!(center.contains("color: rgb(238,238,238)"), "{center}");

        let light = build_window_css(&chrome_of(scheme("#fafafa", "#202020")), 1.0, "tililix-w-8");
        let vars = rule_body(&light, ".tililix-w-8 dialog {").expect("dialog palette");
        assert!(vars.contains("--dialog-fg-color: rgb(32,32,32)"), "{vars}");
    }

    /// Menus and dialogs use the scheme's derived UI text, not its raw
    /// terminal foreground: gruvbox-dark's beige toned down, solarized-dark's
    /// faint grey-teal lightened, and a dim opacity that keeps secondary text
    /// legible, never under libadwaita's 55 %.
    #[test]
    fn menus_and_dialogs_use_the_derived_ui_text() {
        use tililix_core::ui_text::{ui_surfaces, ui_text};
        let themes = crate::theme_folder::bundled_library();
        let rgb = crate::scoped_css::rgb;
        for slug in ["gruvbox-dark", "solarized-dark"] {
            let (scheme, _) = tililix_core::color_scheme::resolve_color_scheme(slug, &themes);
            let hex = |c: tililix_core::HexColor| (c.r, c.g, c.b);
            let raw = hex(scheme.foreground);
            let text = ui_text(raw, &ui_surfaces(hex(scheme.background)).all());
            assert_ne!(text.fg, raw, "{slug}");
            let (fg, raw) = (rgb(text.fg), rgb(raw));
            let dim = format!("--dim-opacity: {}%;", (text.dim_opacity * 100.0).round());
            assert!(text.dim_opacity >= 0.55, "{slug}");
            // System accent: gruvbox's cursor-derived accent is its raw
            // foreground, which is not text.
            let chrome = chrome_with(scheme.clone(), tililix_core::notify::AccentColor::System);
            let css = build_window_css(&chrome, 1.0, "tililix-w-4");
            assert!(
                !css.contains(&raw),
                "{slug}: raw foreground {raw} left in {css}"
            );
            for (selector, vars) in [
                (".tililix-w-4 popover {", "popover"),
                (".tililix-w-4 dialog {", "dialog"),
            ] {
                let body = rule_body(&css, selector).expect(selector);
                for var in ["window", "view", "card", vars] {
                    assert!(
                        body.contains(&format!("--{var}-fg-color: {fg};")),
                        "{slug} {selector} --{var}-fg-color: {body}"
                    );
                }
                assert!(body.contains(&dim), "{slug} {selector}: {body}");
            }
            let contents = rule_body(&css, ".tililix-w-4 popover > contents").expect("contents");
            assert!(contents.contains(&format!("color: {fg};")), "{contents}");
            let header = rule_body(&css, ".tililix-w-4 dialog headerbar,").expect("header");
            assert!(header.contains(&format!("color: {fg};")), "{header}");
            assert!(
                css.contains("@media (prefers-contrast: more)"),
                "high contrast keeps libadwaita's stronger dim: {css}"
            );
        }
    }

    /// A window with no tab yet still gets a full palette from the default
    /// profile, so its menus are never unstyled.
    #[test]
    fn a_tabless_window_wears_the_default_profile() {
        let config = tililix_core::Config::default();
        let chrome =
            WindowChrome::from_default_profile(&config, &tililix_core::ThemeLibrary::default());
        let css = build_window_css(&chrome, 1.0, "tililix-w-9");
        assert!(rule_body(&css, ".tililix-w-9 popover > contents").is_some());
        assert_eq!(chrome.stops.len(), 1);
    }

    /// The default profile's scheme comes from the themes folder: a folder theme dresses a
    /// tabless window and sets light or dark; without it the window wears tililix.
    #[test]
    fn a_tabless_window_wears_the_default_profile_s_folder_theme() {
        let mut paper = tililix_core::color_scheme::default_scheme().clone();
        paper.name = "paper".into();
        paper.background = tililix_core::HexColor::from_hex("#fafafa").expect("hex");
        let themes = tililix_core::ThemeLibrary::from_schemes([paper.clone()]);
        let mut config = tililix_core::Config::default();
        config.profiles.insert(
            config.default_profile.clone(),
            tililix_core::Profile {
                color_scheme: "paper".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            WindowChrome::from_default_profile(&config, &themes).scheme,
            paper
        );
        assert!(!super::is_default_profile_dark(&config, &themes));
    }

    /// Header rules come from the library: a folder theme gets one, the tililix fallback is
    /// always there, a compiled-in theme the folder lacks has none, and a slug cannot leave
    /// its selector (adversary).
    #[test]
    fn chrome_css_has_a_header_rule_per_listed_theme() {
        let mut mine = tililix_core::color_scheme::default_scheme().clone();
        mine.name = "mine".into();
        let mut evil = mine.clone();
        evil.name = "x{}window{background:red}".into();
        let css = build_chrome_css(&tililix_core::ThemeLibrary::from_schemes([mine, evil]));
        assert!(rule_body(&css, ".scheme-mine {").is_some(), "{css}");
        assert!(rule_body(&css, ".scheme-tililix {").is_some(), "{css}");
        assert!(rule_body(&css, ".scheme-dracula {").is_none(), "{css}");
        assert!(
            css.contains(r".scheme-x\7b \7d window\7b background\3a red\7d  {"),
            "escaped as one identifier: {css}"
        );
        assert!(!css.contains("background:red"), "{css}");
    }

    /// A stop list for `positions`, alternating black and white so every
    /// sample has an unambiguous expected value.
    fn stops(positions: &[(f64, f64)]) -> Vec<GradientStop> {
        positions
            .iter()
            .map(|&(position, level)| GradientStop {
                r: level,
                g: level,
                b: level,
                position,
            })
            .collect()
    }

    /// A sample inside a segment lands proportionally between its two stops.
    #[test]
    fn sample_stops_interpolates_within_a_segment() {
        let s = stops(&[(0.0, 0.0), (100.0, 1.0)]);
        let (r, _, _) = sample_stops(&s, 25.0);
        assert!(
            (r - 0.25).abs() < 1e-9,
            "expected 0.25 at a quarter, got {r}"
        );
    }

    /// Positions before the first stop and after the last one clamp rather
    /// than extrapolating: a tab can sit outside the stop range when the
    /// gradient's first pane does not start at the window edge.
    #[test]
    fn sample_stops_clamps_outside_the_stop_range() {
        let s = stops(&[(20.0, 0.0), (80.0, 1.0)]);
        assert_eq!(sample_stops(&s, 0.0).0, 0.0);
        assert_eq!(sample_stops(&s, 100.0).0, 1.0);
    }

    /// Two stops at the same position must not divide by zero.
    #[test]
    fn sample_stops_survives_coincident_stops() {
        let s = stops(&[(50.0, 0.0), (50.0, 1.0)]);
        let (r, _, _) = sample_stops(&s, 50.0);
        assert!(r.is_finite(), "a zero-width segment produced {r}");
    }

    /// No stops at all is the flat-header case, and must not panic.
    #[test]
    fn sample_stops_handles_an_empty_gradient() {
        assert_eq!(sample_stops(&[], 50.0), (0.0, 0.0, 0.0));
    }

    /// One stop is a flat fill: every position reports that colour.
    #[test]
    fn sample_stops_handles_a_single_stop() {
        let s = stops(&[(37.0, 0.5)]);
        assert_eq!(sample_stops(&s, 0.0).0, 0.5);
        assert_eq!(sample_stops(&s, 100.0).0, 0.5);
    }

    #[test]
    fn the_desktop_entry_declares_notifications() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../data/{}.desktop", tililix_core::APP_ID));
        let desktop = std::fs::read_to_string(path).expect("desktop entry");
        assert!(desktop
            .lines()
            .any(|l| l == "X-GNOME-UsesNotifications=true"));
    }

    /// A first run has no config folder: it is created before the watchers start, so
    /// `config.toml` hot-reloads, and a `themes/` folder created later is watched. `themes/`
    /// itself is never created here.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_first_run_watches_the_config_and_the_themes"]
    fn a_first_run_watches_the_config_and_the_themes() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let home =
            std::env::temp_dir().join(format!("tililix-first-run-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let config_dir = crate::config_watcher::config_dir();
        assert!(
            config_dir.starts_with(&home) && !config_dir.exists(),
            "a first run"
        );

        let app = super::Application::default();
        let _ = app.seed_workspace();
        app.start_watchers();
        assert!(config_dir.is_dir(), "created before watching");
        assert!(
            !crate::theme_folder::themes_dir().exists(),
            "themes/ is left to the first copy"
        );

        let settle = |done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !done() && std::time::Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            done()
        };
        std::fs::write(
            crate::config_watcher::config_path(),
            "[keybindings]\n\"ctrl+shift+y\" = \"terminal.paste\"\n",
        )
        .expect("write config.toml");
        assert!(
            settle(&|| app.config().keybindings.contains_key("ctrl+shift+y")),
            "config.toml hot-reloads on a first run"
        );

        let themes = crate::theme_folder::themes_dir();
        std::fs::create_dir(&themes).expect("themes/");
        std::fs::write(
            themes.join("mine.toml"),
            include_str!("../../../data/themes/nord.toml"),
        )
        .expect("a theme");
        assert!(
            settle(&|| app.themes().get("mine").is_some()),
            "a themes folder created after startup is watched"
        );
        std::fs::remove_file(themes.join("mine.toml")).expect("remove");
        assert!(
            settle(&|| app.themes().is_empty()),
            "a removed theme leaves the library"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
