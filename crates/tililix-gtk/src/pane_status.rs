//! Per-pane attention and progress widgets, and the tab-page indicator.
//!
//! A pane shows its status where the user can see it: at the end of its
//! header when it has one ([`tililix_core::notify::header_exists`]), else in
//! a corner indicator at the terminal's top-right. Attention also tints the
//! header, over the scheme and context tint, in the pane's attention colour
//! (its context colour, else the accent derived from its scheme; see
//! [`tililix_core::notify::attention_rgb`]). A header showing attention or
//! progress is pinned: the tab keeps it revealed in an unfocused pane. The
//! bell flash is a short translucent overlay. The overlays are added after
//! the context rule, so they draw above it.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4::prelude::*;
use libadwaita as adw;
use tililix_core::notify::{
    AttentionKind, PaneStatus, ProgressBadge, ProgressGlyph, ProgressState, TabStatus,
};
use tililix_core::{pane_indicators, FontZoom, PaneIndicator};

/// Header (or corner indicator) class of a pane that wants attention.
const HEADER_ATTENTION_CLASS: &str = "attention";
/// The corner indicator of a pane without a header.
pub(crate) const CORNER_CLASS: &str = "tililix-corner-indicator";
/// Every status badge, in a header or in a corner.
const BADGE_CLASS: &str = "tililix-status-badge";
/// The pie of indeterminate progress.
const PULSING_CLASS: &str = "pulsing";
/// The corner indicator while the pointer is over it.
const FADED_CLASS: &str = "faded";
/// The bell flash overlay.
pub(crate) const FLASH_CLASS: &str = "tililix-bell-flash";
/// How long the bell flash shows.
const FLASH: Duration = Duration::from_millis(150);
/// The shader icon's tooltip and accessible label.
const ICON_TOOLTIP: &str = "Custom shaders are running in this pane";
/// The icon a pane shows while custom shaders run in it.
const SHADER_ICON: &str = "tililix-shader-symbolic";
/// Tab-indicator pie edge, in logical pixels: the whole tab icon box.
const PIE_SIZE: i32 = 16;
/// Badge pie and icon edge, in logical pixels: the corner stays under one
/// cell row.
const BADGE_ICON_SIZE: i32 = 14;
/// Device pixels per logical pixel a pie is drawn at, so it stays sharp on
/// HiDPI screens; GTK scales the texture down to the icon size elsewhere.
const PIE_SCALE: i32 = 2;
/// Space kept right of the corner indicator for the overlay scrollbar.
pub(crate) const SCROLLBAR_CLEARANCE: i32 = 12;

/// The pane stylesheet's status rules, shared by every pane. The attention
/// tint is per pane, see [`attention_css`].
pub(crate) const STATUS_CSS: &str = "\
.tililix-status-badge image.failed { color: var(--error-color); }
.tililix-status-badge image.paused { color: var(--warning-color); }
.tililix-status-badge image.pulsing {
  animation: tililix-pulse 900ms ease-in-out infinite alternate;
}
@keyframes tililix-pulse { from { opacity: 1; } to { opacity: 0.25; } }
.tililix-corner-indicator {
  border-radius: 6px;
  padding: 2px 8px;
  transition: opacity 150ms ease-out;
}
.tililix-corner-indicator.faded { opacity: 0; }
.tililix-bell-flash { background-color: alpha(currentColor, 0.15); }
";

/// The attention tint of the header and corner indicator carrying `class`,
/// in `color`. It is a `background-image`, so the header's own background
/// and the pane's scheme and context tint stay visible under it, and a
/// direct property rule: overriding `--accent-bg-color` on an ancestor does
/// not reach themed widgets.
pub(crate) fn attention_css(class: &str, color: (u8, u8, u8)) -> String {
    let tint = format!(
        "color-mix(in srgb, {} 24%, transparent)",
        crate::scoped_css::rgb(color)
    );
    format!(
        ".pane-header.{class}.attention, .tililix-corner-indicator.{class}.attention {{ \
             background-image: linear-gradient({tint}, {tint}); }} "
    )
}

/// The corner indicator carrying `class` dressed like an in-window toast on
/// the pane's scheme: an unfocused tab's 4% shade, a 25% border and the
/// scheme foreground. The attention tint of [`attention_css`] layers over it.
pub(crate) fn corner_css(class: &str, colors: &crate::toast::ToastColors) -> String {
    format!(
        ".tililix-corner-indicator.{class} {{ \
             background-color: {}; \
             border: 1px solid {}; \
             color: {}; }} ",
        colors.shade(4),
        colors.shade(25),
        crate::scoped_css::rgb(colors.foreground)
    )
}

/// A progress glyph, its text and the attention icon: what a pane's header
/// ends with, and what its corner indicator holds.
struct StatusBadge {
    root: gtk4::Box,
    pie: gtk4::Image,
    text: gtk4::Label,
    attention: gtk4::Image,
    shaders: gtk4::Image,
}

impl StatusBadge {
    /// Hidden until [`Self::show`] gives it something. Its text is set in
    /// `font_family`, the pane's terminal font, at the UI size.
    fn new(font_family: &str) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        root.add_css_class(BADGE_CLASS);
        root.set_valign(gtk4::Align::Center);
        root.set_visible(false);
        let pie = gtk4::Image::new();
        pie.set_pixel_size(BADGE_ICON_SIZE);
        let text = gtk4::Label::new(None);
        text.add_css_class("numeric");
        crate::tab::apply_font_family(&text, font_family);
        let attention = gtk4::Image::new();
        attention.set_pixel_size(BADGE_ICON_SIZE);
        let shaders = gtk4::Image::from_icon_name(SHADER_ICON);
        shaders.set_pixel_size(BADGE_ICON_SIZE);
        shaders.set_tooltip_text(Some(ICON_TOOLTIP));
        shaders.update_property(&[gtk4::accessible::Property::Label(ICON_TOOLTIP)]);
        shaders.set_visible(false);
        root.append(&pie);
        root.append(&text);
        root.append(&attention);
        root.append(&shaders);
        Self {
            root,
            pie,
            text,
            attention,
            shaders,
        }
    }

    /// Shows `items`, hiding when there are none. The pie is drawn in
    /// `colors.accent`, outlined in `colors.foreground`. A zoom reset item is
    /// not shown yet.
    fn show(&self, items: &[PaneIndicator], colors: &crate::toast::ToastColors) {
        let progress = items.iter().find_map(|item| match item {
            PaneIndicator::Progress(badge) => Some(badge),
            _ => None,
        });
        let attention = items.iter().find_map(|item| match item {
            PaneIndicator::Attention(kind) => Some(*kind),
            _ => None,
        });
        self.show_progress(progress, colors);
        self.show_attention(attention);
        self.shaders
            .set_visible(items.contains(&PaneIndicator::Shaders));
        self.root.set_visible(!items.is_empty());
    }

    fn show_progress(&self, progress: Option<&ProgressBadge>, colors: &crate::toast::ToastColors) {
        let pie_of = |percent| {
            pie_texture(
                percent,
                colors.accent,
                colors.foreground,
                BADGE_ICON_SIZE * PIE_SCALE,
            )
        };
        let pie = &self.pie;
        for class in [PULSING_CLASS, "failed", "paused"] {
            pie.remove_css_class(class);
        }
        let Some(progress) = progress else {
            pie.set_visible(false);
            self.text.set_visible(false);
            return;
        };
        let label = match progress.glyph {
            ProgressGlyph::Pie(p) => {
                pie.set_paintable(Some(&pie_of(Some(p))));
                format!("{p}%")
            }
            ProgressGlyph::Pulsing => {
                pie.set_paintable(Some(&pie_of(None)));
                pie.add_css_class(PULSING_CLASS);
                "In progress".to_owned()
            }
            ProgressGlyph::Failed => {
                pie.set_icon_name(Some("tililix-progress-error-symbolic"));
                pie.add_css_class("failed");
                "Failed".to_owned()
            }
            ProgressGlyph::Paused => {
                pie.set_icon_name(Some("tililix-progress-paused-symbolic"));
                pie.add_css_class("paused");
                "Paused".to_owned()
            }
        };
        pie.update_property(&[gtk4::accessible::Property::Label(&label)]);
        pie.set_visible(true);
        self.text.set_text(progress.text.as_deref().unwrap_or(""));
        self.text.set_visible(progress.text.is_some());
    }

    fn show_attention(&self, kind: Option<AttentionKind>) {
        let Some(kind) = kind else {
            self.attention.set_visible(false);
            return;
        };
        let (icon, label) = match kind {
            AttentionKind::Notification => ("tililix-notification-symbolic", "Unread notification"),
            AttentionKind::Bell => ("tililix-bell-symbolic", "Bell"),
        };
        self.attention.set_icon_name(Some(icon));
        self.attention.set_tooltip_text(Some(label));
        self.attention
            .update_property(&[gtk4::accessible::Property::Label(label)]);
        self.attention.set_visible(true);
    }

    /// Sets the text in `font_family`, keeping the UI font size.
    fn set_font_family(&self, font_family: &str) {
        crate::tab::apply_font_family(&self.text, font_family);
    }

    /// The font family set on the text, for tests.
    #[cfg(test)]
    fn text_family(&self) -> Option<String> {
        self.text
            .attributes()?
            .attributes()
            .iter()
            .find_map(|attr| {
                let desc = attr.downcast_ref::<pango::AttrFontDesc>()?.desc();
                desc.family().map(|f| f.to_string())
            })
    }

    /// The text, while the badge and its text show.
    #[cfg(test)]
    fn text_shown(&self) -> Option<String> {
        (self.root.is_visible() && self.text.is_visible()).then(|| self.text.text().to_string())
    }
}

/// A rendered status, whether the pane had a header, its colours, and whether the shader icon
/// showed.
type Shown = (PaneStatus, bool, crate::toast::ToastColors, bool);

/// One pane's status widgets. Cheap to clone, so callers can clone it out
/// of a registry before touching GTK.
#[derive(Clone)]
pub(crate) struct PaneStatusWidgets(Rc<Inner>);

struct Inner {
    header: gtk4::Box,
    header_badge: StatusBadge,
    corner: StatusBadge,
    flash: gtk4::Box,
    /// Shared with the flash timeout, which clears it when it fires.
    flash_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// What is shown: the status, whether the pane had a header, and the
    /// pane's scheme and attention colours.
    shown: RefCell<Option<Shown>>,
    /// The pane's own class on the header and corner, carrying its tint.
    style: crate::scoped_css::ScopedStyle,
}

impl Inner {
    /// Fades the corner indicator while `pointer` (wrapper coordinates) is
    /// over its area. It takes no events itself (`can-target` is off), so
    /// the wrapper reports the pointer.
    fn track_pointer(&self, pointer: Option<(f64, f64)>) {
        let corner = &self.corner.root;
        let over = pointer.is_some_and(|(x, y)| {
            corner.is_visible()
                && corner
                    .parent()
                    .and_then(|wrapper| corner.compute_bounds(&wrapper))
                    .is_some_and(|b| {
                        b.contains_point(&gtk4::graphene::Point::new(x as f32, y as f32))
                    })
        });
        if over {
            corner.add_css_class(FADED_CLASS);
        } else {
            corner.remove_css_class(FADED_CLASS);
        }
    }
}

impl Drop for Inner {
    /// Stops the flash timeout. It holds only a weak reference, but it
    /// would fire into a dead widget.
    fn drop(&mut self) {
        if let Some(id) = self.flash_timer.take() {
            id.remove();
        }
    }
}

impl PaneStatusWidgets {
    /// Builds the widgets and attaches them: the header badge just before the
    /// header's buttons (its last child), and the corner indicator and the
    /// flash as overlays on `wrapper`. Call it after the context rule is
    /// overlaid, so these draw above it. The badge text is set in
    /// `font_family`, the pane's terminal font.
    pub(crate) fn new(wrapper: &gtk4::Overlay, header: &gtk4::Box, font_family: &str) -> Self {
        let header_badge = StatusBadge::new(font_family);
        let before_buttons = header
            .last_child()
            .and_then(|buttons| buttons.prev_sibling());
        header.insert_child_after(&header_badge.root, before_buttons.as_ref());

        let corner = StatusBadge::new(font_family);
        corner.root.add_css_class(CORNER_CLASS);
        corner.root.set_halign(gtk4::Align::End);
        corner.root.set_valign(gtk4::Align::Start);
        corner.root.set_margin_end(SCROLLBAR_CLEARANCE);
        corner.root.set_margin_top(2);
        // Never takes a click or starts a selection: the terminal under it does.
        corner.root.set_can_target(false);
        wrapper.add_overlay(&corner.root);

        let flash = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        flash.add_css_class(FLASH_CLASS);
        flash.set_halign(gtk4::Align::Fill);
        flash.set_valign(gtk4::Align::Fill);
        flash.set_can_target(false);
        flash.set_visible(false);
        wrapper.add_overlay(&flash);

        let style = crate::scoped_css::ScopedStyle::new("tililix-attention");
        header.add_css_class(style.class());
        corner.root.add_css_class(style.class());
        let inner = Rc::new(Inner {
            header: header.clone(),
            header_badge,
            corner,
            flash,
            flash_timer: Rc::new(RefCell::new(None)),
            shown: RefCell::new(None),
            style,
        });
        let motion = gtk4::EventControllerMotion::new();
        let weak: Weak<Inner> = Rc::downgrade(&inner);
        motion.connect_motion(move |_, x, y| {
            if let Some(inner) = weak.upgrade() {
                inner.track_pointer(Some((x, y)));
            }
        });
        let weak: Weak<Inner> = Rc::downgrade(&inner);
        motion.connect_leave(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.track_pointer(None);
            }
        });
        wrapper.add_controller(motion);
        Self(inner)
    }

    /// Shows `status` (and the shader icon when `shaders`: the pane is focused and runs a
    /// shader): in the header when `header_exists`, else in the corner, on the pane's scheme
    /// and in its attention colour, both from `colors`. Returns whether
    /// [`Self::pins_header`] changed, so the tab can reveal or release the header. Does
    /// nothing when this is already shown.
    pub(crate) fn render(
        &self,
        status: &PaneStatus,
        header_exists: bool,
        colors: crate::toast::ToastColors,
        shaders: bool,
    ) -> bool {
        let was_pinned = self.pins_header();
        let key = (*status, header_exists, colors, shaders);
        if self.0.shown.borrow().as_ref() == Some(&key) {
            return false;
        }
        *self.0.shown.borrow_mut() = Some(key);
        let class = self.0.style.class();
        self.0.style.set(format!(
            "{}{}",
            corner_css(class, &colors),
            attention_css(class, colors.accent)
        ));
        let items = pane_indicators(status, shaders, FontZoom::DEFAULT);
        let (in_header, in_corner): (&[_], &[_]) = if header_exists {
            (&items, &[])
        } else {
            (&[], &items)
        };
        self.0.header_badge.show(in_header, &colors);
        self.0.corner.show(in_corner, &colors);
        let attention = status.highlight.is_some();
        for (widget, on) in [
            (
                self.0.header.upcast_ref::<gtk4::Widget>(),
                header_exists && attention,
            ),
            (self.0.corner.root.upcast_ref(), !header_exists && attention),
        ] {
            if on {
                widget.add_css_class(HEADER_ATTENTION_CLASS);
            } else {
                widget.remove_css_class(HEADER_ATTENTION_CLASS);
            }
        }
        was_pinned != self.pins_header()
    }

    /// The header exists and shows attention or progress, so it must stay
    /// revealed even while the pane is unfocused.
    pub(crate) fn pins_header(&self) -> bool {
        matches!(
            *self.0.shown.borrow(),
            Some((status, true, _, _)) if status.highlight.is_some() || status.progress.is_some()
        )
    }

    /// Shows the bell flash for [`FLASH`], restarting it if already shown.
    pub(crate) fn flash(&self) {
        if let Some(id) = self.0.flash_timer.take() {
            id.remove();
        }
        self.0.flash.set_visible(true);
        let weak = self.0.flash.downgrade();
        let slot = Rc::clone(&self.0.flash_timer);
        let id = glib::timeout_add_local_once(FLASH, move || {
            // Fired: forget the id so nobody removes a finished source.
            slot.take();
            if let Some(flash) = weak.upgrade() {
                flash.set_visible(false);
            }
        });
        *self.0.flash_timer.borrow_mut() = Some(id);
    }

    /// The shader icon shows in the corner indicator (a pane without a header).
    #[cfg(test)]
    pub(crate) fn shader_icon_in_corner(&self) -> bool {
        self.0.corner.root.is_visible() && self.0.corner.shaders.is_visible()
    }

    /// The shader icon shows, in the header or in the corner.
    #[cfg(test)]
    pub(crate) fn shader_icon_shown(&self) -> bool {
        [&self.0.header_badge, &self.0.corner]
            .iter()
            .any(|badge| badge.root.is_visible() && badge.shaders.is_visible())
    }

    /// Attention shows: the header's tint and icon, or the corner's icon.
    #[cfg(test)]
    pub(crate) fn highlighted(&self) -> bool {
        let header = self.header_tinted() && self.0.header_badge.attention.is_visible();
        let corner = self.0.corner.root.is_visible() && self.0.corner.attention.is_visible();
        header || corner
    }

    #[cfg(test)]
    pub(crate) fn header_tinted(&self) -> bool {
        self.0.header.has_css_class(HEADER_ATTENTION_CLASS)
    }

    /// The attention colour last rendered.
    #[cfg(test)]
    pub(crate) fn color(&self) -> Option<(u8, u8, u8)> {
        self.0.shown.borrow().map(|(_, _, colors, _)| colors.accent)
    }

    #[cfg(test)]
    pub(crate) fn header_text(&self) -> Option<String> {
        self.0.header_badge.text_shown()
    }

    /// Sets the badge text in `font_family`, after a profile change.
    pub(crate) fn set_font_family(&self, font_family: &str) {
        self.0.header_badge.set_font_family(font_family);
        self.0.corner.set_font_family(font_family);
    }

    /// The font families of the header and corner badge texts.
    #[cfg(test)]
    pub(crate) fn text_families(&self) -> (Option<String>, Option<String>) {
        (
            self.0.header_badge.text_family(),
            self.0.corner.text_family(),
        )
    }

    #[cfg(test)]
    pub(crate) fn corner_shown(&self) -> bool {
        self.0.corner.root.is_visible()
    }

    #[cfg(test)]
    pub(crate) fn corner_text(&self) -> Option<String> {
        self.0.corner.text_shown()
    }

    /// The corner's attention icon name, while it shows.
    #[cfg(test)]
    pub(crate) fn corner_attention_icon(&self) -> Option<String> {
        let icon = &self.0.corner.attention;
        (self.corner_shown() && icon.is_visible())
            .then(|| icon.icon_name().map(|n| n.to_string()))
            .flatten()
    }

    #[cfg(test)]
    pub(crate) fn corner_can_target(&self) -> bool {
        self.0.corner.root.can_target()
    }

    /// The corner's bounds in the pane wrapper's coordinates.
    #[cfg(test)]
    pub(crate) fn corner_bounds(&self) -> Option<gtk4::graphene::Rect> {
        let corner = &self.0.corner.root;
        corner.compute_bounds(&corner.parent()?)
    }

    /// Pixels between the corner's right edge and the wrapper's.
    #[cfg(test)]
    pub(crate) fn corner_right_gap(&self) -> Option<f32> {
        let wrapper = self.0.corner.root.parent()?;
        let bounds = self.corner_bounds()?;
        Some(wrapper.width() as f32 - (bounds.x() + bounds.width()))
    }

    /// A shown badge pulses (indeterminate progress).
    #[cfg(test)]
    pub(crate) fn pulsing(&self) -> bool {
        [&self.0.header_badge, &self.0.corner].iter().any(|b| {
            b.root.is_visible() && b.pie.is_visible() && b.pie.has_css_class(PULSING_CLASS)
        })
    }

    /// Feeds a pointer position (wrapper coordinates), as the motion
    /// controller does.
    #[cfg(test)]
    pub(crate) fn pointer_at(&self, pointer: Option<(f64, f64)>) {
        self.0.track_pointer(pointer);
    }

    #[cfg(test)]
    pub(crate) fn corner_faded(&self) -> bool {
        self.0.corner.root.has_css_class(FADED_CLASS)
    }

    /// Whether the bell flash is showing.
    #[cfg(test)]
    pub(crate) fn flash_shown(&self) -> bool {
        self.0.flash.is_visible()
    }
}

/// The tab-page indicator icon. Attention outranks progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IndicatorIcon {
    Attention(AttentionKind),
    Pie(u8),
    Indeterminate,
    Error,
    Paused,
}

/// Everything the tab page shows for attention and progress. Compared to
/// skip redundant page writes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TabIndicator {
    pub(crate) icon: Option<IndicatorIcon>,
    pub(crate) tooltip: String,
    pub(crate) needs_attention: bool,
    /// The pie and attention mark colour.
    pub(crate) color: (u8, u8, u8),
    /// The tab label's colour, outlining the pie.
    pub(crate) outline: (u8, u8, u8),
}

/// Maps a tab's status to its indicator, drawn in `color` and outlined in
/// `outline`, the tab's foreground.
pub(crate) fn tab_indicator(
    status: &TabStatus,
    color: (u8, u8, u8),
    outline: (u8, u8, u8),
) -> TabIndicator {
    if let Some(kind) = status.attention {
        return TabIndicator {
            icon: Some(IndicatorIcon::Attention(kind)),
            tooltip: status.tooltip().unwrap_or_default(),
            needs_attention: true,
            color,
            outline,
        };
    }
    let (icon, tooltip) = match status.progress {
        Some(ProgressState::Set(p)) => (Some(IndicatorIcon::Pie(p)), format!("{p}%")),
        Some(ProgressState::Error(_)) => (Some(IndicatorIcon::Error), "Failed".to_owned()),
        Some(ProgressState::Paused(_)) => (Some(IndicatorIcon::Paused), "Paused".to_owned()),
        Some(ProgressState::Indeterminate) => {
            (Some(IndicatorIcon::Indeterminate), "In progress".to_owned())
        }
        None | Some(ProgressState::Remove) => (None, String::new()),
    };
    TabIndicator {
        icon,
        tooltip,
        needs_attention: false,
        color,
        outline,
    }
}

/// The rule colouring the needs-attention mark under the tab bar's tab
/// carrying `tab_class` (libadwaita paints it in the window accent).
pub(crate) fn tab_attention_css(tab_class: &str, color: (u8, u8, u8)) -> String {
    format!(
        "tab.{tab_class} > indicator {{ background: {}; }} ",
        crate::scoped_css::rgb(color)
    )
}

/// Writes `indicator` to `page`. The indicator is informational only, so it
/// is never activatable.
pub(crate) fn apply_tab_indicator(page: &adw::TabPage, indicator: &TabIndicator) {
    let icon = indicator
        .icon
        .as_ref()
        .map(|icon| indicator_gicon(icon, indicator.color, indicator.outline));
    page.set_indicator_icon(icon.as_ref());
    page.set_indicator_tooltip(&indicator.tooltip);
    page.set_indicator_activatable(false);
    page.set_needs_attention(indicator.needs_attention);
}

fn indicator_gicon(icon: &IndicatorIcon, color: (u8, u8, u8), outline: (u8, u8, u8)) -> gio::Icon {
    let themed = |name: &str| gio::ThemedIcon::new(name).upcast::<gio::Icon>();
    match icon {
        IndicatorIcon::Attention(AttentionKind::Notification) => {
            themed("tililix-notification-symbolic")
        }
        IndicatorIcon::Attention(AttentionKind::Bell) => themed("tililix-bell-symbolic"),
        IndicatorIcon::Error => themed("tililix-progress-error-symbolic"),
        IndicatorIcon::Paused => themed("tililix-progress-paused-symbolic"),
        IndicatorIcon::Pie(p) => {
            pie_texture(Some(*p), color, outline, PIE_SIZE * PIE_SCALE).upcast()
        }
        IndicatorIcon::Indeterminate => {
            pie_texture(None, color, outline, PIE_SIZE * PIE_SCALE).upcast()
        }
    }
}

/// The pie as a texture `size` device pixels square, see [`pie_pixels`].
/// `GdkTexture` implements `GIcon`, so the texture is the icon.
fn pie_texture(
    percent: Option<u8>,
    color: (u8, u8, u8),
    outline: (u8, u8, u8),
    size: i32,
) -> gdk4::MemoryTexture {
    let (data, stride) = pie_pixels(percent, color, outline, size);
    gdk4::MemoryTexture::new(
        size,
        size,
        gdk4::MemoryFormat::B8g8r8a8Premultiplied,
        &glib::Bytes::from_owned(data),
        stride,
    )
}

/// Alpha of the pie's track, the unfilled part of the disc.
const PIE_TRACK_ALPHA: f64 = 0.3;
/// Alpha of the pie's outline.
const PIE_OUTLINE_ALPHA: f64 = 0.5;

/// The pie's BGRA premultiplied pixels and their stride: a disc filling the
/// `size` box, its track in `color` at [`PIE_TRACK_ALPHA`], `percent`
/// filled clockwise from 12 o'clock in `color` (a quarter for indeterminate
/// progress), and a thin ring in `outline` at [`PIE_OUTLINE_ALPHA`]. The
/// track and the outline, in the foreground of whatever the pie sits on,
/// keep it legible on light and dark backgrounds alike.
fn pie_pixels(
    percent: Option<u8>,
    color: (u8, u8, u8),
    outline: (u8, u8, u8),
    size: i32,
) -> (Vec<u8>, usize) {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size)
        .expect("a small image surface always allocates");
    {
        let cr = cairo::Context::new(&surface).expect("cairo context on a fresh surface");
        let unit = |(r, g, b): (u8, u8, u8)| {
            (
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
            )
        };
        let (red, green, blue) = unit(color);
        let c = f64::from(size) / 2.0;
        // One logical pixel at 16 px, scaled with the box.
        let ring = f64::from(size) / 16.0;
        let r = c - ring / 2.0;
        let top = -std::f64::consts::FRAC_PI_2;
        cr.arc(c, c, r, 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(red, green, blue, PIE_TRACK_ALPHA);
        let _ = cr.fill();
        let filled = percent.map_or(25, |p| p.min(100));
        if filled > 0 {
            cr.set_source_rgb(red, green, blue);
            cr.move_to(c, c);
            let sweep = std::f64::consts::TAU * f64::from(filled) / 100.0;
            cr.arc(c, c, r, top, top + sweep);
            cr.close_path();
            let _ = cr.fill();
        }
        let (red, green, blue) = unit(outline);
        cr.set_source_rgba(red, green, blue, PIE_OUTLINE_ALPHA);
        cr.set_line_width(ring);
        cr.arc(c, c, r, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
    }
    surface.flush();
    let stride = usize::try_from(surface.stride()).expect("cairo strides are positive");
    let data = surface
        .data()
        .expect("the only cairo context was dropped above");
    (data.to_vec(), stride)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_core::notify::{AttentionKind, ProgressState, TabStatus};

    /// The badge text is read at the UI size, beside the header title,
    /// not shrunk below it.
    #[test]
    fn the_badge_text_is_not_shrunk() {
        assert!(
            !STATUS_CSS.contains("font-size"),
            "the badge text keeps the UI font size"
        );
    }

    #[test]
    fn attention_outranks_progress_on_the_tab() {
        let status = TabStatus {
            attention: Some(AttentionKind::Notification),
            unread: 2,
            progress: Some(ProgressState::Set(40)),
        };
        assert_eq!(
            tab_indicator(&status, (1, 2, 3), (4, 5, 6)),
            TabIndicator {
                icon: Some(IndicatorIcon::Attention(AttentionKind::Notification)),
                tooltip: "2 unread notifications".into(),
                needs_attention: true,
                color: (1, 2, 3),
                outline: (4, 5, 6),
            }
        );
    }

    #[test]
    fn progress_states_map_to_their_icons() {
        let cases = [
            (ProgressState::Set(40), IndicatorIcon::Pie(40), "40%"),
            (ProgressState::Error(None), IndicatorIcon::Error, "Failed"),
            (
                ProgressState::Paused(Some(5)),
                IndicatorIcon::Paused,
                "Paused",
            ),
            (
                ProgressState::Indeterminate,
                IndicatorIcon::Indeterminate,
                "In progress",
            ),
        ];
        for (state, icon, tooltip) in cases {
            let status = TabStatus {
                progress: Some(state),
                ..Default::default()
            };
            let got = tab_indicator(&status, (0, 0, 0), (0, 0, 0));
            assert_eq!(got.icon, Some(icon), "{state:?}");
            assert_eq!(got.tooltip, tooltip);
            assert!(
                !got.needs_attention,
                "progress alone does not demand attention"
            );
        }
        assert_eq!(
            tab_indicator(&TabStatus::default(), (0, 0, 0), (0, 0, 0)),
            TabIndicator::default()
        );
    }

    /// The BGRA premultiplied pixel at (`x`, `y`).
    fn pixel(pixels: &[u8], stride: usize, x: usize, y: usize) -> [u8; 4] {
        let at = y * stride + x * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    }

    const SIZE: i32 = PIE_SIZE * PIE_SCALE;

    #[test]
    fn the_wedge_is_the_attention_colour_over_a_faint_track() {
        let (pixels, stride) = pie_pixels(Some(50), (255, 0, 0), (0, 0, 255), SIZE);
        // Right half, filled: opaque red.
        assert_eq!(pixel(&pixels, stride, 24, 16), [0, 0, 255, 255]);
        // Left half, the track: red at 30%, premultiplied.
        let [b, g, r, a] = pixel(&pixels, stride, 8, 16);
        assert_eq!((b, g), (0, 0));
        assert!((70..=83).contains(&a), "track alpha {a}");
        assert_eq!(r, a, "pure red, premultiplied");
    }

    #[test]
    fn the_pie_fills_its_box_and_is_ringed_in_the_outline_colour() {
        let (pixels, stride) = pie_pixels(Some(0), (255, 0, 0), (0, 0, 255), SIZE);
        let size = usize::try_from(SIZE).expect("positive");
        // The outermost row at 12 o'clock is the ring: blue shows there.
        let [b, _, _, a] = pixel(&pixels, stride, size / 2, 0);
        assert!(a > 100, "the ring reaches the box edge, alpha {a}");
        assert!(b > 60, "the ring is the outline colour, blue {b}");
        // The corners stay clear: it is a disc.
        assert_eq!(pixel(&pixels, stride, 0, 0)[3], 0);
        // Nothing filled at 0%, only the track.
        assert!(pixel(&pixels, stride, size / 2, size / 4)[3] < 100);
    }

    #[test]
    fn indeterminate_progress_fills_a_quarter() {
        let (pixels, stride) = pie_pixels(None, (0, 255, 0), (0, 0, 0), SIZE);
        // Upper right quarter filled, lower left only tracked.
        assert_eq!(pixel(&pixels, stride, 22, 10), [0, 255, 0, 255]);
        assert!(pixel(&pixels, stride, 10, 22)[3] < 100);
    }

    #[test]
    fn the_corner_wears_the_toast_shade_of_its_scheme() {
        let colors = crate::toast::ToastColors {
            background: (20, 20, 30),
            foreground: (220, 220, 220),
            dark: true,
            accent: (0, 200, 0),
        };
        let css = corner_css("tililix-attention-4", &colors);
        assert!(css.contains(".tililix-corner-indicator.tililix-attention-4 {"));
        assert!(css.contains("background-color: color-mix(in srgb, rgb(20,20,30), white 4%)"));
        assert!(css.contains("border: 1px solid color-mix(in srgb, rgb(20,20,30), white 25%)"));
        assert!(css.contains("color: rgb(220,220,220)"));
        let light = corner_css(
            "tililix-attention-4",
            &crate::toast::ToastColors {
                dark: false,
                ..colors
            },
        );
        assert!(light.contains("black 4%"), "darker on a light scheme");
        let corner = &STATUS_CSS[STATUS_CSS
            .find(".tililix-corner-indicator {")
            .expect("rule")..];
        assert!(corner.contains("padding: 2px 8px"));
        assert!(corner.contains("border-radius"));
    }

    #[test]
    fn the_attention_tint_is_the_panes_colour_layered_over_its_background() {
        let css = attention_css("tililix-attention-7", (10, 200, 30));
        assert!(css.contains(".pane-header.tililix-attention-7.attention"));
        assert!(css.contains(".tililix-corner-indicator.tililix-attention-7.attention"));
        assert!(css.contains("background-image: linear-gradient("));
        assert!(css.contains("rgb(10,200,30) 24%"));
        for css in [css.as_str(), STATUS_CSS] {
            for gone in ["outline", "inset 0 -2px", "progressbar", "accent"] {
                assert!(!css.contains(gone), "{gone}");
            }
        }
    }

    #[test]
    fn the_tab_mark_is_the_attention_colour() {
        assert_eq!(
            tab_attention_css("tililix-t-3", (1, 2, 3)),
            "tab.tililix-t-3 > indicator { background: rgb(1,2,3); } "
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_status_stylesheet_parses"]
    fn the_status_stylesheet_parses() {
        crate::test_display::init_test_display();
        let errors = Rc::new(RefCell::new(Vec::new()));
        let provider = gtk4::CssProvider::new();
        let seen = Rc::clone(&errors);
        provider.connect_parsing_error(move |_, section, error| {
            seen.borrow_mut()
                .push(format!("{}: {error}", section.to_str()));
        });
        let colors = crate::toast::ToastColors {
            background: (1, 2, 3),
            foreground: (4, 5, 6),
            dark: true,
            accent: (7, 8, 9),
        };
        provider.load_from_string(&format!(
            "{STATUS_CSS}{}{}{}",
            corner_css("tililix-attention-1", &colors),
            attention_css("tililix-attention-1", (1, 2, 3)),
            tab_attention_css("tililix-t-1", (1, 2, 3))
        ));
        assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
    }
}
