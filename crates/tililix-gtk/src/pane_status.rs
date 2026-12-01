//! Per-pane indicators, size-hint pill and bell flash, and the tab-page
//! indicator.
//!
//! A pane shows its indicators (progress, attention, a bell just rung,
//! shaders, zoom reset;
//! see [`tililix_core::pane_indicators`]) where the user can see them: at
//! the end of its header when it has one
//! ([`tililix_core::notify::header_exists`]), else in a corner group at the
//! terminal's top-right where each item is its own floating pill. Attention
//! also tints the header, or every corner pill, over the scheme and context
//! tint, in the pane's attention colour (its context colour, else the accent
//! derived from its scheme; see [`tililix_core::notify::attention_rgb`]). A
//! header showing attention or progress is pinned: the tab keeps it revealed
//! in an unfocused pane. The bell flash is a tint of the attention colour
//! rippling out under the header's contents ([`BellFlash`], also used under
//! the window bar of a lone pane); the size hint is a centred transient pill
//! in the same floating look, never tinted. The overlays are added after the
//! context rule, so they draw above it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use libadwaita as adw;
use tililix_core::notify::{
    AttentionKind, PaneStatus, ProgressBadge, ProgressGlyph, ProgressState, TabStatus,
};
use tililix_core::{pane_indicators, FontZoom, PaneIndicator};
use tililix_i18n::{gettext, gettext_f, gettext_noop};

/// Header (or corner pill) class of a pane that wants attention.
const HEADER_ATTENTION_CLASS: &str = "attention";
/// The corner group of a pane without a header.
pub(crate) const CORNER_CLASS: &str = "tililix-corner-indicator";
/// Each item of the corner group, so the attention tint reaches it.
const CORNER_ITEM_CLASS: &str = "tililix-corner-item";
/// The bordered floating look: corner pills and the size hint.
const FLOATING_CLASS: &str = "tililix-floating";
/// Every indicator row, in a header or in a corner.
const BADGE_CLASS: &str = "tililix-status-badge";
/// The zoom reset button.
const ZOOM_RESET_CLASS: &str = "tililix-zoom-reset";
/// The pie of indeterminate progress.
const PULSING_CLASS: &str = "pulsing";
/// A floating pill while the pointer is over it, or a transient pill on
/// its way out.
const FADED_CLASS: &str = "faded";
/// The bell flash's own widget, under the header or bar it flashes.
pub(crate) const FLASH_CLASS: &str = "tililix-bell-flash";
/// How long a bell flash takes to spread over its strip.
const FLASH_SPREAD: Duration = Duration::from_millis(250);
/// How long a bell flash holds once spread.
const FLASH: Duration = Duration::from_millis(150);
/// How long a bell flash takes to fade back out.
const FLASH_OUT: Duration = Duration::from_millis(300);
/// The bell flash's opacity: a tint of the attention colour, like the
/// attention tint, so the text over it keeps its colour.
const FLASH_TINT: f64 = 0.25;
/// How long the bell indicator outlasts a bell's flash.
const BELL_LINGER: Duration = Duration::from_millis(300);
/// How long the bell indicator shows after the last bell before it fades:
/// a little longer than the flash, so it is still there as the tint goes.
const BELL_SHOWN: Duration = FLASH_SPREAD
    .saturating_add(FLASH)
    .saturating_add(FLASH_OUT)
    .saturating_add(BELL_LINGER);
/// The bell indicator, which fades out on its own in [`PILL_FADE`] (its
/// stylesheet transition).
const BELL_ITEM_CLASS: &str = "tililix-rang";
/// The bell indicator on its way out.
const LEAVING_CLASS: &str = "leaving";
/// The bell indicator's tooltip and accessible label (a msgid).
// Translators: [tooltip] Pane header › Bell icon. Shown while the pane's program rings the bell. Also the accessible name. Max 40 chars.
const BELL_TOOLTIP: &str = gettext_noop("Bell");
/// The size hint's pill.
pub(crate) const SIZE_HINT_CLASS: &str = "tililix-size-hint";
/// How long the size hint shows before fading.
const SIZE_HINT: Duration = Duration::from_millis(750);
/// How long a transient pill takes to fade out; matches the
/// `.tililix-floating` opacity transition.
const PILL_FADE: Duration = Duration::from_millis(150);
/// The OSC 8 target pill.
pub(crate) const LINK_PILL_CLASS: &str = "tililix-link-pill";
/// Least space between the link pill and the pane's left side.
const LINK_PILL_MARGIN: i32 = 4;
/// Space between the link pill and the link it describes.
const LINK_PILL_OFFSET: i32 = 2;
/// How long a link is hovered before its pill shows: GTK's tooltip delay.
const LINK_PILL_DELAY: Duration = Duration::from_millis(500);
/// How long after the pill hides another link's pill shows at once, as
/// GTK's tooltip browse mode does.
const LINK_PILL_BROWSE: Duration = Duration::from_millis(500);
/// The shader icon's tooltip and accessible label (a msgid).
// Translators: [tooltip] Pane header › Shader icon. Says why the pane looks different: custom shaders draw it. Also the accessible name.
const ICON_TOOLTIP: &str = gettext_noop("Custom shaders are running in this pane");
/// The zoom reset button's tooltip (a msgid).
// Translators: [tooltip] Pane header › Zoom button. A click puts the pane's font size back to the default. Max 40 chars.
const ZOOM_RESET_TOOLTIP: &str = gettext_noop("Reset zoom");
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
/// Space kept right of the corner group for the overlay scrollbar.
pub(crate) const SCROLLBAR_CLEARANCE: i32 = 12;
/// Space between indicator items, in a header or in the corner.
const ITEM_SPACING: i32 = 4;

/// The pane stylesheet's status rules, shared by every pane. Colours are
/// per pane, see [`floating_css`] and [`attention_css`].
pub(crate) const STATUS_CSS: &str = "\
.tililix-status-badge image.failed { color: var(--error-color); }
.tililix-status-badge image.paused { color: var(--warning-color); }
.tililix-status-badge image.pulsing {
  animation: tililix-pulse 900ms ease-in-out infinite alternate;
}
@keyframes tililix-pulse { from { opacity: 1; } to { opacity: 0.25; } }
.tililix-floating {
  border-radius: 6px;
  padding: 2px 8px;
  transition: opacity 150ms ease-out;
}
.tililix-floating.faded { opacity: 0; }
button.tililix-floating { min-width: 0; min-height: 0; }
button.tililix-floating:hover {
  background-image: linear-gradient(alpha(currentColor, 0.1), alpha(currentColor, 0.1));
}
.pane-header button.tililix-zoom-reset { padding: 2px 6px; }
.tililix-rang { transition: opacity 150ms ease-out; }
.tililix-rang.leaving { opacity: 0; }
";

/// The attention tint of the header and corner pills carrying `class`, in
/// `color`. It is a `background-image`, so the header's own background and
/// the pane's scheme and context tint stay visible under it, and a direct
/// property rule: overriding `--accent-bg-color` on an ancestor does not
/// reach themed widgets.
pub(crate) fn attention_css(class: &str, color: (u8, u8, u8)) -> String {
    let tint = format!(
        // i18n-ignore: CSS
        "color-mix(in srgb, {} 24%, transparent)",
        crate::scoped_css::rgb(color)
    );
    format!(
        ".pane-header.{class}.attention, .tililix-corner-item.{class}.attention {{ \
             background-image: linear-gradient({tint}, {tint}); }} "
    )
}

/// Floating pills carrying `class` dressed like an in-window toast on the
/// pane's scheme: an unfocused tab's 4% shade, a 25% border and the scheme
/// foreground. The attention tint of [`attention_css`] layers over corner
/// pills.
pub(crate) fn floating_css(class: &str, colors: &crate::toast::ToastColors) -> String {
    format!(
        ".tililix-floating.{class} {{ \
             background-color: {}; \
             border: 1px solid {}; \
             color: {}; }} ",
        colors.shade(4),
        colors.shade(25),
        crate::scoped_css::rgb(colors.foreground)
    )
}

/// Adds `class` to `widget` when `on`, else removes it.
fn set_class(widget: &impl IsA<gtk4::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// The font family set on `label`, for tests.
#[cfg(test)]
fn label_family(label: &gtk4::Label) -> Option<String> {
    label.attributes()?.attributes().iter().find_map(|attr| {
        let desc = attr.downcast_ref::<pango::AttrFontDesc>()?.desc();
        desc.family().map(|f| f.to_string())
    })
}

mod pass_through_imp {
    use gtk4::subclass::prelude::*;

    #[derive(Default)]
    pub struct PassThroughBox;

    #[glib::object_subclass]
    impl ObjectSubclass for PassThroughBox {
        const NAME: &'static str = "TililixPassThroughBox";
        type Type = super::PassThroughBox;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for PassThroughBox {}

    impl WidgetImpl for PassThroughBox {
        /// Never: GTK tries the children first, so only they are picked.
        fn contains(&self, _x: f64, _y: f64) -> bool {
            false
        }
    }

    impl BoxImpl for PassThroughBox {}
}

glib::wrapper! {
    /// A box whose children can be picked but whose own area cannot, so the
    /// gaps between them fall through to the terminal. A parent with
    /// `can-target` off would block its children too, and the corner's zoom
    /// reset button must take clicks.
    pub struct PassThroughBox(ObjectSubclass<pass_through_imp::PassThroughBox>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget,
            gtk4::Orientable;
}

impl PassThroughBox {
    fn new(orientation: gtk4::Orientation, spacing: i32) -> Self {
        glib::Object::builder()
            .property("orientation", orientation)
            .property("spacing", spacing)
            .build()
    }
}

/// The kinds of [`PaneIndicator`], one [`IndicatorItem`] each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Progress,
    Attention,
    Rang,
    Shaders,
    ZoomReset,
}

/// Every kind, in [`pane_indicators`]' display order.
const KINDS: [Kind; 5] = [
    Kind::Progress,
    Kind::Attention,
    Kind::Rang,
    Kind::Shaders,
    Kind::ZoomReset,
];

impl Kind {
    fn of(indicator: &PaneIndicator) -> Self {
        match indicator {
            PaneIndicator::Progress(_) => Self::Progress,
            PaneIndicator::Attention(_) => Self::Attention,
            PaneIndicator::Rang => Self::Rang,
            PaneIndicator::Shaders => Self::Shaders,
            PaneIndicator::ZoomReset(_) => Self::ZoomReset,
        }
    }
}

/// The widget of one indicator kind. Hidden until shown.
enum IndicatorItem {
    Progress {
        root: gtk4::Box,
        pie: gtk4::Image,
        text: gtk4::Label,
    },
    Attention(gtk4::Image),
    Rang(gtk4::Image),
    Shaders(gtk4::Image),
    ZoomReset {
        button: gtk4::Button,
        label: gtk4::Label,
    },
}

impl IndicatorItem {
    /// Text is set in `font_family`, the pane's terminal font, at the UI
    /// size. The zoom reset button calls `on_reset` when clicked.
    fn build(kind: Kind, font_family: &str, on_reset: &Rc<dyn Fn()>) -> Self {
        let icon = || {
            let image = gtk4::Image::new();
            image.set_pixel_size(BADGE_ICON_SIZE);
            image
        };
        let label = || {
            let label = gtk4::Label::new(None);
            label.add_css_class("numeric");
            crate::tab::apply_font_family(&label, font_family);
            label
        };
        let item = match kind {
            Kind::Progress => {
                let root = gtk4::Box::new(gtk4::Orientation::Horizontal, ITEM_SPACING);
                let pie = icon();
                let text = label();
                root.append(&pie);
                root.append(&text);
                Self::Progress { root, pie, text }
            }
            Kind::Attention => Self::Attention(icon()),
            Kind::Rang => {
                let bell = icon();
                bell.set_icon_name(Some("tililix-bell-symbolic"));
                let bell_label = gettext(BELL_TOOLTIP);
                bell.set_tooltip_text(Some(&bell_label));
                bell.update_property(&[gtk4::accessible::Property::Label(&bell_label)]);
                bell.add_css_class(BELL_ITEM_CLASS);
                Self::Rang(bell)
            }
            Kind::Shaders => {
                let shaders = icon();
                shaders.set_icon_name(Some(SHADER_ICON));
                let shaders_label = gettext(ICON_TOOLTIP);
                shaders.set_tooltip_text(Some(&shaders_label));
                shaders.update_property(&[gtk4::accessible::Property::Label(&shaders_label)]);
                Self::Shaders(shaders)
            }
            Kind::ZoomReset => {
                let label = label();
                let button = gtk4::Button::new();
                button.set_child(Some(&label));
                button.add_css_class("flat");
                button.add_css_class(ZOOM_RESET_CLASS);
                button.set_tooltip_text(Some(&gettext(ZOOM_RESET_TOOLTIP)));
                // A click resets the zoom without moving the focus off the
                // terminal.
                button.set_focus_on_click(false);
                button.set_focusable(false);
                let on_reset = Rc::clone(on_reset);
                button.connect_clicked(move |_| on_reset());
                Self::ZoomReset { button, label }
            }
        };
        item.root().set_visible(false);
        item
    }

    fn root(&self) -> &gtk4::Widget {
        match self {
            Self::Progress { root, .. } => root.upcast_ref(),
            Self::Attention(image) | Self::Rang(image) | Self::Shaders(image) => image.upcast_ref(),
            Self::ZoomReset { button, .. } => button.upcast_ref(),
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Self::Progress { .. } => Kind::Progress,
            Self::Attention(_) => Kind::Attention,
            Self::Rang(_) => Kind::Rang,
            Self::Shaders(_) => Kind::Shaders,
            Self::ZoomReset { .. } => Kind::ZoomReset,
        }
    }

    /// Takes clicks; it never fades under the pointer.
    fn interactive(&self) -> bool {
        matches!(self, Self::ZoomReset { .. })
    }

    /// Shows `indicator`, which is of this item's kind. A pie is drawn in
    /// `colors.accent`, outlined in `colors.foreground`.
    fn update(&self, indicator: &PaneIndicator, colors: &crate::toast::ToastColors) {
        match (self, indicator) {
            (Self::Progress { pie, text, .. }, PaneIndicator::Progress(badge)) => {
                show_progress(pie, text, badge, colors);
            }
            (Self::Attention(image), PaneIndicator::Attention(kind)) => {
                let (icon, label) = match kind {
                    AttentionKind::Notification => (
                        "tililix-notification-symbolic",
                        // Translators: [tooltip] Pane header › Attention icon. The pane's program sent a notification not seen yet. Also the accessible name. Max 40 chars.
                        gettext("Unread notification"),
                    ),
                    AttentionKind::Bell => ("tililix-bell-symbolic", gettext(BELL_TOOLTIP)),
                };
                image.set_icon_name(Some(icon));
                image.set_tooltip_text(Some(&label));
                image.update_property(&[gtk4::accessible::Property::Label(&label)]);
            }
            (Self::Rang(_), PaneIndicator::Rang) | (Self::Shaders(_), PaneIndicator::Shaders) => {}
            (Self::ZoomReset { button, label }, PaneIndicator::ZoomReset(zoom)) => {
                let text = zoom.label();
                label.set_text(&text);
                let name = gettext_f(
                    // Translators: [a11y-name] Pane header › Zoom button. Read by screen readers; a click resets the font zoom. {zoom}: the zoom level, e.g. `130%`.
                    "Reset zoom ({zoom})",
                    &[("zoom", &text)],
                );
                button.update_property(&[gtk4::accessible::Property::Label(&name)]);
            }
            _ => debug_assert!(false, "an indicator shown on another kind's item"),
        }
        self.root().set_visible(true);
    }

    /// The item's text, if it has any.
    fn label(&self) -> Option<&gtk4::Label> {
        match self {
            Self::Progress { text, .. } => Some(text),
            Self::ZoomReset { label, .. } => Some(label),
            Self::Attention(_) | Self::Rang(_) | Self::Shaders(_) => None,
        }
    }
}

/// Shows `progress` on `pie` and `text`.
fn show_progress(
    pie: &gtk4::Image,
    text: &gtk4::Label,
    progress: &ProgressBadge,
    colors: &crate::toast::ToastColors,
) {
    let pie_of = |percent| {
        pie_texture(
            percent,
            colors.accent,
            colors.foreground,
            BADGE_ICON_SIZE * PIE_SCALE,
        )
    };
    for class in [PULSING_CLASS, "failed", "paused"] {
        pie.remove_css_class(class);
    }
    let label = match progress.glyph {
        ProgressGlyph::Pie(p) => {
            pie.set_paintable(Some(&pie_of(Some(p))));
            // Translators: [status] Pane header › Progress badge, zoom button and tab indicator tooltip; Preferences › opacity, tint and unfocused-text sliders. A percentage: the progress of a program, the font zoom level or the value of a slider. Use your language's percent typography (French: “40 %” with a no-break space). {percent}: a whole number, e.g. `40`.
            gettext_f("{percent}%", &[("percent", &p)])
        }
        ProgressGlyph::Pulsing => {
            pie.set_paintable(Some(&pie_of(None)));
            pie.add_css_class(PULSING_CLASS);
            // Translators: [status] Pane header › Progress badge. The program is busy and reports no percentage. Max 20 chars.
            gettext("In progress")
        }
        ProgressGlyph::Failed => {
            pie.set_icon_name(Some("tililix-progress-error-symbolic"));
            pie.add_css_class("failed");
            // Translators: [status] Pane header › Progress badge. The program reported that its task failed. Max 20 chars.
            gettext("Failed")
        }
        ProgressGlyph::Paused => {
            pie.set_icon_name(Some("tililix-progress-paused-symbolic"));
            pie.add_css_class("paused");
            // Translators: [status] Pane header › Progress badge. The program paused its task. Max 20 chars.
            gettext("Paused")
        }
    };
    pie.update_property(&[gtk4::accessible::Property::Label(&label)]);
    text.set_text(progress.text.as_deref().unwrap_or(""));
    text.set_visible(progress.text.is_some());
}

/// Where an [`IndicatorRow`] sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    /// Inline at the end of the pane header, before its buttons.
    Header,
    /// The top-right corner of a pane without a header: one floating pill
    /// per item.
    Corner,
}

/// One item of each kind in a container, in display order.
struct IndicatorRow {
    container: gtk4::Box,
    items: Vec<IndicatorItem>,
}

impl IndicatorRow {
    /// Hidden until [`Self::show`] gives it something. In the corner, each
    /// item wears the floating look in the pane's colours (`class`), and
    /// only the zoom reset can be picked: the others leave clicks and
    /// selections to the terminal.
    fn new(placement: Placement, font_family: &str, class: &str, on_reset: &Rc<dyn Fn()>) -> Self {
        let container = match placement {
            Placement::Header => {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, ITEM_SPACING);
                row.set_valign(gtk4::Align::Center);
                row
            }
            Placement::Corner => {
                let row = PassThroughBox::new(gtk4::Orientation::Horizontal, ITEM_SPACING);
                row.add_css_class(CORNER_CLASS);
                row.set_halign(gtk4::Align::End);
                row.set_valign(gtk4::Align::Start);
                row.set_margin_end(SCROLLBAR_CLEARANCE);
                row.set_margin_top(2);
                row.upcast()
            }
        };
        container.add_css_class(BADGE_CLASS);
        container.set_visible(false);
        let items: Vec<_> = KINDS
            .iter()
            .map(|&kind| IndicatorItem::build(kind, font_family, on_reset))
            .collect();
        for item in &items {
            let root = item.root();
            if placement == Placement::Corner {
                for c in [FLOATING_CLASS, CORNER_ITEM_CLASS, class] {
                    root.add_css_class(c);
                }
                root.set_can_target(item.interactive());
            }
            container.append(root);
        }
        Self { container, items }
    }

    /// Shows `indicators`, hiding the row when there are none.
    fn show(&self, indicators: &[PaneIndicator], colors: &crate::toast::ToastColors) {
        for item in &self.items {
            match indicators.iter().find(|i| Kind::of(i) == item.kind()) {
                Some(indicator) => item.update(indicator, colors),
                None => item.root().set_visible(false),
            }
        }
        self.container.set_visible(!indicators.is_empty());
    }

    /// The item of `kind`.
    fn item(&self, kind: Kind) -> Option<&IndicatorItem> {
        self.items.iter().find(|item| item.kind() == kind)
    }

    /// Sets the item texts in `font_family`, keeping the UI font size.
    fn set_font_family(&self, font_family: &str) {
        for label in self.items.iter().filter_map(IndicatorItem::label) {
            crate::tab::apply_font_family(label, font_family);
        }
    }

    /// The item of `kind`, while the row and the item show.
    #[cfg(test)]
    fn shown(&self, kind: Kind) -> Option<&IndicatorItem> {
        self.item(kind)
            .filter(|item| self.container.is_visible() && item.root().is_visible())
    }

    /// The progress text, while it shows.
    #[cfg(test)]
    fn text_shown(&self) -> Option<String> {
        match self.shown(Kind::Progress)? {
            IndicatorItem::Progress { text, .. } if text.is_visible() => {
                Some(text.text().to_string())
            }
            _ => None,
        }
    }

    /// The font family set on the progress text.
    #[cfg(test)]
    fn text_family(&self) -> Option<String> {
        self.items.iter().find_map(|item| match item {
            IndicatorItem::Progress { text, .. } => label_family(text),
            _ => None,
        })
    }
}

/// A short-lived floating pill holding one line of text. Never takes a
/// click or a selection; the caller positions and overlays [`Self::root`].
pub(crate) struct TransientPill {
    root: gtk4::Box,
    label: gtk4::Label,
    /// Shared with the timeout, which clears it when it fires.
    timer: Rc<RefCell<Option<glib::SourceId>>>,
}

impl TransientPill {
    /// Hidden until shown. It wears the floating look in the pane's
    /// colours (`class`); its text is in `font_family`, class `numeric`.
    pub(crate) fn new(font_family: &str, class: &str) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        root.add_css_class(FLOATING_CLASS);
        root.add_css_class(class);
        root.set_can_target(false);
        root.set_visible(false);
        let label = gtk4::Label::new(None);
        label.add_css_class("numeric");
        crate::tab::apply_font_family(&label, font_family);
        root.append(&label);
        Self {
            root,
            label,
            timer: Rc::new(RefCell::new(None)),
        }
    }

    pub(crate) fn root(&self) -> &gtk4::Widget {
        self.root.upcast_ref()
    }

    /// Shows `text` for `duration`, then fades out (GTK skips the fade when
    /// animations are off). A pill already showing restarts its time.
    pub(crate) fn show(&self, text: &str, duration: Duration) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        self.label.set_text(text);
        self.root.remove_css_class(FADED_CLASS);
        self.root.set_visible(true);
        let weak = self.root.downgrade();
        let slot = Rc::clone(&self.timer);
        let id = glib::timeout_add_local_once(duration, move || {
            let Some(root) = weak.upgrade() else {
                slot.take();
                return;
            };
            root.add_css_class(FADED_CLASS);
            let weak = root.downgrade();
            let inner_slot = Rc::clone(&slot);
            let id = glib::timeout_add_local_once(PILL_FADE, move || {
                // Fired: forget the id so nobody removes a finished source.
                inner_slot.take();
                if let Some(root) = weak.upgrade() {
                    root.set_visible(false);
                }
            });
            *slot.borrow_mut() = Some(id);
        });
        *self.timer.borrow_mut() = Some(id);
    }

    /// Sets the text in `font_family`, after a profile change.
    pub(crate) fn set_font_family(&self, font_family: &str) {
        crate::tab::apply_font_family(&self.label, font_family);
    }

    /// The text, while the pill shows and has not started fading.
    #[cfg(test)]
    pub(crate) fn text_shown(&self) -> Option<String> {
        (self.root.is_visible() && !self.root.has_css_class(FADED_CLASS))
            .then(|| self.label.text().to_string())
    }
}

impl Drop for TransientPill {
    /// Stops the timeout: it would fire into a dead widget.
    fn drop(&mut self) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
    }
}

/// Where a hovered link sits, in logical px of the widget it was read from:
/// the pointer's x and the top and bottom edges of the link's rows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct LinkAnchor {
    pub(crate) x: f64,
    pub(crate) top: f64,
    pub(crate) bottom: f64,
}

/// The OSC 8 target under the pointer, shown like a tooltip next to the link
/// (see [`Self::place`]). The origin (see
/// [`tililix_core::link::display_parts`]) and the rest are two labels: the
/// origin is never ellipsized (a host too long for the pane wraps), so its
/// host always shows; only the rest is middle-ellipsized. Never takes a click
/// or a selection.
struct LinkPill {
    root: gtk4::Box,
    origin: gtk4::Label,
    rest: gtk4::Label,
}

impl LinkPill {
    /// Hidden until shown. It wears the floating look in the pane's colours
    /// (`class`); its text is in `font_family`.
    fn new(font_family: &str, class: &str) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        for c in [FLOATING_CLASS, LINK_PILL_CLASS, class] {
            root.add_css_class(c);
        }
        root.set_can_target(false);
        root.set_visible(false);
        root.set_halign(gtk4::Align::Start);
        root.set_valign(gtk4::Align::Start);
        let label = || {
            let label = gtk4::Label::new(None);
            label.set_xalign(0.0);
            crate::tab::apply_font_family(&label, font_family);
            root.append(&label);
            label
        };
        let (origin, rest) = (label(), label());
        origin.set_wrap(true);
        origin.set_wrap_mode(gtk4::pango::WrapMode::Char);
        rest.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        rest.set_single_line_mode(true);
        Self { root, origin, rest }
    }

    /// Shows `target`, escaped, origin first (when it has a host), next to
    /// `anchor` (wrapper coordinates).
    fn show(&self, target: &str, anchor: LinkAnchor) {
        use tililix_core::text::{escape_for_display, EscapeMode};
        let parts = tililix_core::link::display_parts(target);
        let origin = parts.origin_label();
        self.origin.set_visible(origin.is_some());
        self.origin.set_text(&escape_for_display(
            origin.as_deref().unwrap_or_default(),
            EscapeMode::Inline,
        ));
        self.rest
            .set_text(&escape_for_display(&parts.rest, EscapeMode::Inline));
        self.rest.set_visible(!parts.rest.is_empty());
        // Visible first: a hidden widget measures as empty.
        self.root.set_visible(true);
        self.place(anchor);
    }

    fn hide(&self) {
        self.root.set_visible(false);
    }

    /// Just above the link's top edge, or just below its bottom edge when
    /// there is no room above, so it never covers the link; starting at the
    /// pointer's x, kept inside the wrapper. Its width is its natural width,
    /// at most the wrapper's minus the margins. Placed by margins on a
    /// start-aligned overlay child, measured for the text just set.
    fn place(&self, anchor: LinkAnchor) {
        let Some(wrapper) = self.root.parent() else {
            return;
        };
        // `measure` counts the margins, which hold the previous placement.
        self.root.set_margin_start(0);
        self.root.set_margin_end(0);
        self.root.set_margin_top(0);
        let (_, natural, _, _) = self.root.measure(gtk4::Orientation::Horizontal, -1);
        let room = wrapper.width() - LINK_PILL_MARGIN - SCROLLBAR_CLEARANCE;
        let width = natural.min(room).max(0);
        let (_, height, _, _) = self.root.measure(gtk4::Orientation::Vertical, width);
        let right = (wrapper.width() - SCROLLBAR_CLEARANCE - width).max(LINK_PILL_MARGIN);
        let left = (anchor.x.round() as i32).clamp(LINK_PILL_MARGIN, right);
        let above = anchor.top.floor() as i32 - LINK_PILL_OFFSET - height;
        let top = if above >= 0 {
            above
        } else {
            anchor.bottom.ceil() as i32 + LINK_PILL_OFFSET
        };
        self.root.set_margin_start(left);
        self.root
            .set_margin_end((wrapper.width() - left - width).max(0));
        self.root.set_margin_top(top.max(0));
    }
}

/// A link waiting for [`LINK_PILL_DELAY`] before its pill shows.
struct PendingLink {
    target: String,
    /// Wrapper coordinates.
    anchor: LinkAnchor,
    timer: glib::SourceId,
}

/// Monotonic microseconds, as `glib::monotonic_time` and the frame clock
/// count them.
type Micros = i64;

/// Microseconds in `d`.
fn micros(d: Duration) -> Micros {
    Micros::try_from(d.as_micros()).unwrap_or(Micros::MAX)
}

/// The timeline of one bell flash, apart from any widget: a circle spreads
/// over [`FLASH_SPREAD`], holds [`FLASH`], then fades over [`FLASH_OUT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ripple {
    /// When the circle started spreading.
    start: Micros,
    /// When the fade-out starts.
    release: Micros,
}

impl Ripple {
    /// A ripple rung at `now`.
    fn new(now: Micros) -> Self {
        Self {
            start: now,
            release: now + micros(FLASH_SPREAD + FLASH),
        }
    }

    /// Another bell at `now`: the hold restarts once the spread is done,
    /// which keeps going; a bell during the fade-out brings the tint back
    /// at full strength, already spread.
    fn ring(&mut self, now: Micros) {
        self.release = (self.start + micros(FLASH_SPREAD)).max(now) + micros(FLASH);
    }

    /// When the fade-out ends.
    fn end(&self) -> Micros {
        self.release + micros(FLASH_OUT)
    }

    /// How far the circle has spread (0 at the bell, 1 once it covers the
    /// strip, eased out) and the tint's opacity (1, then eased in to 0 over
    /// the fade-out) at `now`. Without `animate` the tint shows whole and
    /// unfaded until the end.
    fn frame(&self, now: Micros, animate: bool) -> Option<(f64, f64)> {
        if now >= self.end() {
            return None;
        }
        if !animate {
            return Some((1.0, 1.0));
        }
        let part = |from: Micros, length: Duration| {
            ((now - from) as f64 / micros(length) as f64).clamp(0.0, 1.0)
        };
        let spread = 1.0 - (1.0 - part(self.start, FLASH_SPREAD)).powi(3);
        let opacity = 1.0 - part(self.release, FLASH_OUT).powi(2);
        Some((spread, opacity))
    }
}

/// The ripple's radius in a `width` × `height` strip at `spread`: from a
/// quarter of the strip's height (a small dot at its centre) out to the
/// corners.
fn ripple_radius(spread: f64, width: f64, height: f64) -> f64 {
    let small = width.min(height) / 4.0;
    let full = (width / 2.0).hypot(height / 2.0);
    small + (full - small) * spread
}

/// What a [`BellFlash`] runs when it ends.
type FlashEnd = Box<dyn FnOnce()>;

/// What the flash draws, shared with its draw function.
#[derive(Default)]
struct FlashState {
    accent: (u8, u8, u8),
    /// The running flash.
    ripple: Option<Ripple>,
    /// `gtk-enable-animations` when the last bell rang.
    animate: bool,
}

/// The visual bell's flash: the ringing pane's attention colour as a
/// [`FLASH_TINT`] tint that ripples out from the centre of its strip (see
/// [`Ripple`]). It is a widget of its own, placed under the header or bar
/// it flashes, so their text and buttons draw on top; it takes no pointer
/// events. A glib timeout ends it, so a flash that is never drawn (its
/// window hidden) still ends and runs `on_end`; a tick callback redraws it
/// while it runs. Dropping it stops both.
pub(crate) struct BellFlash {
    widget: gtk4::DrawingArea,
    state: Rc<RefCell<FlashState>>,
    /// The end's timeout, shared with it; it clears it when it fires.
    timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// Shared with the end, which removes it.
    tick: Rc<RefCell<Option<gtk4::TickCallbackId>>>,
    on_end: Rc<RefCell<Option<FlashEnd>>>,
}

impl BellFlash {
    /// An idle flash filling its overlay; the caller places it.
    pub(crate) fn new() -> Self {
        let widget = gtk4::DrawingArea::new();
        widget.add_css_class(FLASH_CLASS);
        widget.set_halign(gtk4::Align::Fill);
        widget.set_valign(gtk4::Align::Fill);
        widget.set_can_target(false);
        let state = Rc::new(RefCell::new(FlashState::default()));
        let drawn = Rc::clone(&state);
        widget.set_draw_func(move |area, cr, width, height| {
            let state = drawn.borrow();
            let Some(ripple) = state.ripple else {
                return;
            };
            let now = area
                .frame_clock()
                .map_or_else(glib::monotonic_time, |clock| clock.frame_time());
            let Some((spread, opacity)) = ripple.frame(now, state.animate) else {
                return;
            };
            let (w, h) = (f64::from(width), f64::from(height));
            let (r, g, b) = state.accent;
            cr.set_source_rgba(
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                FLASH_TINT * opacity,
            );
            cr.arc(
                w / 2.0,
                h / 2.0,
                ripple_radius(spread, w, h),
                0.0,
                std::f64::consts::TAU,
            );
            let _ = cr.fill();
        });
        Self {
            widget,
            state,
            timer: Rc::new(RefCell::new(None)),
            tick: Rc::new(RefCell::new(None)),
            on_end: Rc::new(RefCell::new(None)),
        }
    }

    pub(crate) fn widget(&self) -> &gtk4::DrawingArea {
        &self.widget
    }

    /// Flashes in `accent`. `on_end` runs once, when the fade-out has
    /// finished; a bell during a flash keeps the earlier bell's `on_end` (it
    /// saw the state to restore before this flash changed it) and drops its
    /// own. See [`Ripple::ring`] for a burst.
    pub(crate) fn show(&self, accent: (u8, u8, u8), on_end: Option<FlashEnd>) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        {
            let mut pending = self.on_end.borrow_mut();
            if pending.is_none() {
                *pending = on_end;
            }
        }
        let now = glib::monotonic_time();
        let end = {
            let mut state = self.state.borrow_mut();
            state.accent = accent;
            state.animate = self.widget.settings().is_gtk_enable_animations();
            let ripple = match state.ripple {
                Some(mut ripple) => {
                    ripple.ring(now);
                    ripple
                }
                None => Ripple::new(now),
            };
            state.ripple = Some(ripple);
            ripple.end()
        };
        if self.tick.borrow().is_none() {
            let id = self.widget.add_tick_callback(|widget, _| {
                widget.queue_draw();
                glib::ControlFlow::Continue
            });
            *self.tick.borrow_mut() = Some(id);
        }
        self.widget.queue_draw();

        let weak = self.widget.downgrade();
        let slot = Rc::clone(&self.timer);
        let state = Rc::clone(&self.state);
        let tick = Rc::clone(&self.tick);
        let ending = Rc::clone(&self.on_end);
        let left = u64::try_from(end - now).unwrap_or(0);
        let id = glib::timeout_add_local_once(Duration::from_micros(left), move || {
            // Fired: forget the id so nobody removes a finished source.
            slot.take();
            state.borrow_mut().ripple = None;
            if let Some(id) = tick.take() {
                id.remove();
            }
            if let Some(widget) = weak.upgrade() {
                widget.queue_draw();
            }
            // Taken before the call, which may re-enter and flash again.
            let on_end = ending.take();
            if let Some(on_end) = on_end {
                on_end();
            }
        });
        *self.timer.borrow_mut() = Some(id);
    }

    /// The running flash's spread (0 to 1) and tint colour, alpha included,
    /// now; `None` once it has faded out.
    #[cfg(test)]
    pub(crate) fn tint_now(&self) -> Option<(f64, (u8, u8, u8), f64)> {
        let state = self.state.borrow();
        let (spread, opacity) = state.ripple?.frame(glib::monotonic_time(), state.animate)?;
        Some((spread, state.accent, FLASH_TINT * opacity))
    }

    /// Whether the flash is under way, its fade-out included.
    #[cfg(test)]
    pub(crate) fn running(&self) -> bool {
        self.timer.borrow().is_some()
    }

    /// Whether the flash redraws on every frame.
    #[cfg(test)]
    pub(crate) fn ticking(&self) -> bool {
        self.tick.borrow().is_some()
    }
}

impl Drop for BellFlash {
    /// Stops the timeout, which would otherwise run `on_end` for a dead pane
    /// or window, and the tick callback.
    fn drop(&mut self) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        if let Some(id) = self.tick.take() {
            id.remove();
        }
    }
}

/// What a pane's status widgets last rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    status: PaneStatus,
    /// The pane had a header.
    header: bool,
    colors: crate::toast::ToastColors,
    /// The shader icon showed.
    shaders: bool,
    /// The bell indicator showed.
    rang: bool,
    zoom: FontZoom,
}

/// One pane's status widgets. Cheap to clone, so callers can clone it out
/// of a registry before touching GTK.
#[derive(Clone)]
pub(crate) struct PaneStatusWidgets(Rc<Inner>);

struct Inner {
    header: gtk4::Box,
    header_row: IndicatorRow,
    corner: IndicatorRow,
    /// Under the header, across its strip.
    flash: BellFlash,
    size_hint: TransientPill,
    link: LinkPill,
    /// The hovered link whose pill waits for its delay.
    pending_link: RefCell<Option<PendingLink>>,
    /// Until when a newly hovered link shows its pill at once.
    browse_until: Cell<Option<Instant>>,
    shown: RefCell<Option<Shown>>,
    /// The bell indicator is up, from a bell until it has faded.
    rang: Cell<bool>,
    /// The bell indicator's next phase.
    bell_timer: RefCell<Option<glib::SourceId>>,
    /// What runs once the bell indicator has gone.
    bell_end: RefCell<Option<FlashEnd>>,
    /// The pane's own class on the header and floating pills, carrying its
    /// colours.
    style: crate::scoped_css::ScopedStyle,
}

impl Inner {
    /// Starts or stops the bell indicator's fade-out, wherever it shows.
    fn set_bell_leaving(&self, leaving: bool) {
        for row in [&self.header_row, &self.corner] {
            if let Some(item) = row.item(Kind::Rang) {
                set_class(item.root(), LEAVING_CLASS, leaving);
            }
        }
    }

    /// Fades the passive corner item under `pointer` (wrapper coordinates).
    /// Those items take no events (`can-target` is off), so the wrapper
    /// reports the pointer. The zoom reset never fades: it is there to be
    /// clicked.
    fn track_pointer(&self, pointer: Option<(f64, f64)>) {
        let wrapper = self.corner.container.parent();
        for item in self.corner.items.iter().filter(|item| !item.interactive()) {
            let root = item.root();
            let over = pointer.is_some_and(|(x, y)| {
                self.corner.container.is_visible()
                    && root.is_visible()
                    && wrapper
                        .as_ref()
                        .and_then(|wrapper| root.compute_bounds(wrapper))
                        .is_some_and(|b| {
                            b.contains_point(&gtk4::graphene::Point::new(x as f32, y as f32))
                        })
            });
            set_class(root, FADED_CLASS, over);
        }
    }
}

impl Drop for Inner {
    /// Stops the link and bell timeouts. They hold only weak references,
    /// but they would fire into dead widgets.
    fn drop(&mut self) {
        if let Some(pending) = self.pending_link.take() {
            pending.timer.remove();
        }
        if let Some(id) = self.bell_timer.take() {
            id.remove();
        }
    }
}

impl PaneStatusWidgets {
    /// Builds the widgets and attaches them: the header row just before the
    /// header's buttons (its last child), and the corner group, the size hint
    /// and the link pill as overlays on `wrapper`, and the bell flash as an
    /// overlay just under the header's revealer (the header's parent), so the
    /// header draws over it. Call it after the
    /// context rule is overlaid, so these draw above it. Text is set in
    /// `font_family`, the pane's terminal font. Clicking the zoom reset
    /// calls `on_zoom_reset`.
    pub(crate) fn new(
        wrapper: &gtk4::Overlay,
        header: &gtk4::Box,
        font_family: &str,
        on_zoom_reset: impl Fn() + 'static,
    ) -> Self {
        let style = crate::scoped_css::ScopedStyle::new("tililix-attention");
        let class = style.class();
        let on_reset: Rc<dyn Fn()> = Rc::new(on_zoom_reset);
        let header_row = IndicatorRow::new(Placement::Header, font_family, class, &on_reset);
        let before_buttons = header
            .last_child()
            .and_then(|buttons| buttons.prev_sibling());
        header.insert_child_after(&header_row.container, before_buttons.as_ref());

        let corner = IndicatorRow::new(Placement::Corner, font_family, class, &on_reset);
        wrapper.add_overlay(&corner.container);
        wrapper.set_measure_overlay(&corner.container, false);

        let flash = BellFlash::new();
        flash.widget().set_valign(gtk4::Align::Start);
        flash
            .widget()
            .insert_before(wrapper, header.parent().as_ref());
        wrapper.set_measure_overlay(flash.widget(), false);

        let size_hint = TransientPill::new(font_family, class);
        let hint = size_hint.root();
        hint.add_css_class(SIZE_HINT_CLASS);
        hint.set_halign(gtk4::Align::Center);
        hint.set_valign(gtk4::Align::Center);
        wrapper.add_overlay(hint);
        wrapper.set_measure_overlay(hint, false);

        let link = LinkPill::new(font_family, class);
        wrapper.add_overlay(&link.root);
        wrapper.set_measure_overlay(&link.root, false);

        header.add_css_class(class);
        let inner = Rc::new(Inner {
            header: header.clone(),
            header_row,
            corner,
            flash,
            size_hint,
            link,
            pending_link: RefCell::new(None),
            browse_until: Cell::new(None),
            shown: RefCell::new(None),
            rang: Cell::new(false),
            bell_timer: RefCell::new(None),
            bell_end: RefCell::new(None),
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

    /// Shows `status`, the shader icon when `shaders` (the pane is focused
    /// and runs a shader) and the zoom reset when `zoom` is not the default:
    /// in the header when `header_exists`, else in the corner, on the pane's
    /// scheme and in its attention colour, both from `colors`. Returns
    /// whether [`Self::pins_header`] changed, so the tab can reveal or
    /// release the header. Does nothing when this is already shown.
    pub(crate) fn render(
        &self,
        status: &PaneStatus,
        header_exists: bool,
        colors: crate::toast::ToastColors,
        shaders: bool,
        zoom: FontZoom,
    ) -> bool {
        let was_pinned = self.pins_header();
        let key = Shown {
            status: *status,
            header: header_exists,
            colors,
            shaders,
            rang: self.0.rang.get(),
            zoom,
        };
        if *self.0.shown.borrow() == Some(key) {
            return false;
        }
        *self.0.shown.borrow_mut() = Some(key);
        let class = self.0.style.class();
        self.0.style.set(format!(
            "{}{}",
            floating_css(class, &colors),
            attention_css(class, colors.accent)
        ));
        let items = pane_indicators(status, shaders, key.rang, zoom);
        let (in_header, in_corner): (&[_], &[_]) = if header_exists {
            (&items, &[])
        } else {
            (&[], &items)
        };
        self.0.header_row.show(in_header, &colors);
        self.0.corner.show(in_corner, &colors);
        let attention = status.highlight.is_some();
        set_class(
            &self.0.header,
            HEADER_ATTENTION_CLASS,
            header_exists && attention,
        );
        for item in &self.0.corner.items {
            set_class(
                item.root(),
                HEADER_ATTENTION_CLASS,
                !header_exists && attention,
            );
        }
        was_pinned != self.pins_header()
    }

    /// The header exists and shows attention or progress, so it must stay
    /// revealed even while the pane is unfocused.
    pub(crate) fn pins_header(&self) -> bool {
        matches!(
            *self.0.shown.borrow(),
            Some(Shown { status, header: true, .. })
                if status.highlight.is_some() || status.progress.is_some()
        )
    }

    /// Flashes the header strip in the attention colour, under the header's
    /// title and indicators (the header's height across the top of the pane,
    /// whether or not it is revealed yet, so the caller reveals it), and
    /// shows the bell in the header. `on_end` runs once the bell has gone;
    /// see [`Self::show_bell`].
    pub(crate) fn flash_header(&self, on_end: Box<dyn FnOnce()>) {
        let (_, height, _, _) = self.0.header.measure(gtk4::Orientation::Vertical, -1);
        self.0.flash.widget().set_height_request(height);
        self.0.flash.show(self.attention_color(), None);
        self.show_bell(Some(on_end));
    }

    /// Shows the bell among the pane's indicators, where its shader icon
    /// would show (the header, else its own corner pill), for
    /// [`BELL_SHOWN`] and then a [`PILL_FADE`] fade-out; nothing is added
    /// next to an unread bell. A bell while it shows restarts its time.
    /// `on_end` runs once, when it has gone; a later bell keeps the earlier
    /// bell's `on_end` and drops its own, as [`BellFlash::show`] does.
    pub(crate) fn show_bell(&self, on_end: Option<FlashEnd>) {
        let inner = &self.0;
        if let Some(id) = inner.bell_timer.take() {
            id.remove();
        }
        {
            let mut pending = inner.bell_end.borrow_mut();
            if pending.is_none() {
                *pending = on_end;
            }
        }
        inner.set_bell_leaving(false);
        inner.rang.set(true);
        self.rerender();
        let weak = Rc::downgrade(inner);
        let id = glib::timeout_add_local_once(BELL_SHOWN, move || {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            // Fired: forget the id so nobody removes a finished source.
            inner.bell_timer.take();
            inner.set_bell_leaving(true);
            let weak = Rc::downgrade(&inner);
            let id = glib::timeout_add_local_once(PILL_FADE, move || {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                inner.bell_timer.take();
                inner.rang.set(false);
                let widgets = PaneStatusWidgets(inner);
                widgets.rerender();
                widgets.0.set_bell_leaving(false);
                // Taken before the call, which may re-enter and ring again.
                let on_end = widgets.0.bell_end.take();
                if let Some(on_end) = on_end {
                    on_end();
                }
            });
            *inner.bell_timer.borrow_mut() = Some(id);
        });
        *inner.bell_timer.borrow_mut() = Some(id);
    }

    /// Renders again what was last rendered, for a change only this type
    /// tracks (the bell indicator). Pinning does not depend on it.
    fn rerender(&self) {
        let last = *self.0.shown.borrow();
        if let Some(last) = last {
            self.render(
                &last.status,
                last.header,
                last.colors,
                last.shaders,
                last.zoom,
            );
        }
    }

    /// The attention colour last rendered, else libadwaita's blue before the
    /// first render.
    pub(crate) fn attention_color(&self) -> (u8, u8, u8) {
        self.color()
            .unwrap_or(tililix_core::accent::FALLBACK_ACCENT)
    }

    /// Shows the size hint `text` (see [`tililix_core::size_hint_text`]),
    /// restarting it if already shown.
    pub(crate) fn show_size_hint(&self, text: &str) {
        self.0.size_hint.show(text, SIZE_HINT);
    }

    /// Shows the pill for the OSC 8 `target` under the pointer, next to
    /// `anchor` (in `from`'s coordinates), after [`LINK_PILL_DELAY`] of
    /// hovering it. It shows at once when `now` (Ctrl is held: the pill is
    /// what a Ctrl+click opens), while the pill already shows (another link
    /// replaces it), or within [`LINK_PILL_BROWSE`] of it hiding. The same
    /// target again keeps its running delay.
    pub(crate) fn show_link(
        &self,
        target: &str,
        from: &impl IsA<gtk4::Widget>,
        anchor: LinkAnchor,
        now: bool,
    ) {
        let inner = &self.0;
        let anchor = inner
            .link
            .root
            .parent()
            .map_or(anchor, |wrapper| to_wrapper(from, &wrapper, anchor));
        let browsing = inner
            .browse_until
            .get()
            .is_some_and(|until| Instant::now() < until);
        if now || browsing || inner.link.root.is_visible() {
            if let Some(pending) = inner.pending_link.take() {
                pending.timer.remove();
            }
            inner.link.show(target, anchor);
            return;
        }
        if let Some(pending) = inner.pending_link.borrow_mut().as_mut() {
            if pending.target == target {
                pending.anchor = anchor;
                return;
            }
        }
        if let Some(pending) = inner.pending_link.take() {
            pending.timer.remove();
        }
        let weak = Rc::downgrade(inner);
        let timer = glib::timeout_add_local_once(LINK_PILL_DELAY, move || {
            if let Some(inner) = weak.upgrade() {
                // Fired: taken so nobody removes a finished source.
                if let Some(pending) = inner.pending_link.take() {
                    inner.link.show(&pending.target, pending.anchor);
                }
            }
        });
        *inner.pending_link.borrow_mut() = Some(PendingLink {
            target: target.to_owned(),
            anchor,
            timer,
        });
    }

    /// Hides the link pill at once and drops a pending one: no link is
    /// hovered any more.
    pub(crate) fn hide_link(&self) {
        let inner = &self.0;
        if let Some(pending) = inner.pending_link.take() {
            pending.timer.remove();
        }
        if inner.link.root.is_visible() {
            inner
                .browse_until
                .set(Some(Instant::now() + LINK_PILL_BROWSE));
            inner.link.hide();
        }
    }

    /// Sets the indicator and pill texts in `font_family`, after a profile
    /// change.
    pub(crate) fn set_font_family(&self, font_family: &str) {
        self.0.header_row.set_font_family(font_family);
        self.0.corner.set_font_family(font_family);
        self.0.size_hint.set_font_family(font_family);
        crate::tab::apply_font_family(&self.0.link.origin, font_family);
        crate::tab::apply_font_family(&self.0.link.rest, font_family);
    }

    /// The size hint's text, while it shows.
    #[cfg(test)]
    pub(crate) fn size_hint_shown(&self) -> Option<String> {
        self.0.size_hint.text_shown()
    }

    /// The size hint can be picked, taking clicks and selections from the
    /// terminal.
    #[cfg(test)]
    pub(crate) fn size_hint_can_target(&self) -> bool {
        self.0.size_hint.root().can_target()
    }

    /// Where the bell indicator shows, header first, while it has not
    /// started fading.
    #[cfg(test)]
    pub(crate) fn bell_shown(&self) -> Option<Placement> {
        let up = |row: &IndicatorRow| {
            row.shown(Kind::Rang)
                .is_some_and(|item| !item.root().has_css_class(LEAVING_CLASS))
        };
        if up(&self.0.header_row) {
            Some(Placement::Header)
        } else if up(&self.0.corner) {
            Some(Placement::Corner)
        } else {
            None
        }
    }

    /// Whether the bell indicator is up, its fade-out included.
    #[cfg(test)]
    pub(crate) fn bell_running(&self) -> bool {
        self.0.rang.get()
    }

    /// The bell indicator's tooltip, for display tests.
    #[cfg(test)]
    pub(crate) fn bell_tooltip(&self) -> Option<String> {
        self.0
            .header_row
            .item(Kind::Rang)
            .and_then(|item| item.root().tooltip_text())
            .map(|t| t.to_string())
    }

    /// The shader icon shows in the corner (a pane without a header).
    #[cfg(test)]
    pub(crate) fn shader_icon_in_corner(&self) -> bool {
        self.0.corner.shown(Kind::Shaders).is_some()
    }

    /// The shader icon shows, in the header or in the corner.
    #[cfg(test)]
    pub(crate) fn shader_icon_shown(&self) -> bool {
        self.0.header_row.shown(Kind::Shaders).is_some() || self.shader_icon_in_corner()
    }

    /// Attention shows: the header's tint and icon, or the corner's icon.
    #[cfg(test)]
    pub(crate) fn highlighted(&self) -> bool {
        let header = self.header_tinted() && self.0.header_row.shown(Kind::Attention).is_some();
        header || self.0.corner.shown(Kind::Attention).is_some()
    }

    #[cfg(test)]
    pub(crate) fn header_tinted(&self) -> bool {
        self.0.header.has_css_class(HEADER_ATTENTION_CLASS)
    }

    /// The attention colour last rendered.
    pub(crate) fn color(&self) -> Option<(u8, u8, u8)> {
        self.0.shown.borrow().map(|shown| shown.colors.accent)
    }

    #[cfg(test)]
    pub(crate) fn header_text(&self) -> Option<String> {
        self.0.header_row.text_shown()
    }

    /// The font families of the header and corner progress texts.
    #[cfg(test)]
    pub(crate) fn text_families(&self) -> (Option<String>, Option<String>) {
        (self.0.header_row.text_family(), self.0.corner.text_family())
    }

    #[cfg(test)]
    pub(crate) fn corner_shown(&self) -> bool {
        self.0.corner.container.is_visible()
    }

    #[cfg(test)]
    pub(crate) fn corner_text(&self) -> Option<String> {
        self.0.corner.text_shown()
    }

    /// The corner's attention icon name, while it shows.
    #[cfg(test)]
    pub(crate) fn corner_attention_icon(&self) -> Option<String> {
        match self.0.corner.shown(Kind::Attention)? {
            IndicatorItem::Attention(icon) => icon.icon_name().map(|n| n.to_string()),
            _ => None,
        }
    }

    /// The corner's zoom reset button and its text, while it shows.
    #[cfg(test)]
    pub(crate) fn corner_zoom_reset(&self) -> Option<(gtk4::Button, String)> {
        match self.0.corner.shown(Kind::ZoomReset)? {
            IndicatorItem::ZoomReset { button, label } => {
                Some((button.clone(), label.text().to_string()))
            }
            _ => None,
        }
    }

    /// Some passive corner item can be picked, taking clicks and
    /// selections from the terminal.
    #[cfg(test)]
    pub(crate) fn corner_can_target(&self) -> bool {
        self.0
            .corner
            .items
            .iter()
            .any(|item| !item.interactive() && item.root().can_target())
    }

    /// Every shown corner pill wears the attention tint.
    #[cfg(test)]
    pub(crate) fn corner_tinted(&self) -> bool {
        let mut shown = self
            .0
            .corner
            .items
            .iter()
            .filter(|item| item.root().is_visible())
            .peekable();
        shown.peek().is_some()
            && shown.all(|item| item.root().has_css_class(HEADER_ATTENTION_CLASS))
    }

    /// The corner group's bounds in the pane wrapper's coordinates.
    #[cfg(test)]
    pub(crate) fn corner_bounds(&self) -> Option<gtk4::graphene::Rect> {
        let corner = &self.0.corner.container;
        corner.compute_bounds(&corner.parent()?)
    }

    /// Pixels between the corner group's right edge and the wrapper's.
    #[cfg(test)]
    pub(crate) fn corner_right_gap(&self) -> Option<f32> {
        let wrapper = self.0.corner.container.parent()?;
        let bounds = self.corner_bounds()?;
        Some(wrapper.width() as f32 - (bounds.x() + bounds.width()))
    }

    /// A shown progress pie pulses (indeterminate progress).
    #[cfg(test)]
    pub(crate) fn pulsing(&self) -> bool {
        [&self.0.header_row, &self.0.corner].iter().any(|row| {
            matches!(
                row.shown(Kind::Progress),
                Some(IndicatorItem::Progress { pie, .. }) if pie.has_css_class(PULSING_CLASS)
            )
        })
    }

    /// Feeds a pointer position (wrapper coordinates), as the motion
    /// controller does.
    #[cfg(test)]
    pub(crate) fn pointer_at(&self, pointer: Option<(f64, f64)>) {
        self.0.track_pointer(pointer);
    }

    /// Some corner item is faded.
    #[cfg(test)]
    pub(crate) fn corner_faded(&self) -> bool {
        self.0
            .corner
            .items
            .iter()
            .any(|item| item.root().has_css_class(FADED_CLASS))
    }

    /// The link pill's `(origin, rest)` texts, while it shows.
    #[cfg(test)]
    pub(crate) fn link_shown(&self) -> Option<(String, String)> {
        let link = &self.0.link;
        link.root
            .is_visible()
            .then(|| (link.origin.text().to_string(), link.rest.text().to_string()))
    }

    /// The link pill can be picked, taking clicks and selections from the
    /// terminal.
    #[cfg(test)]
    pub(crate) fn link_can_target(&self) -> bool {
        self.0.link.root.can_target()
    }

    /// A link's pill waits for its delay.
    #[cfg(test)]
    pub(crate) fn link_pending(&self) -> bool {
        self.0.pending_link.borrow().is_some()
    }

    /// The link pill's bounds in the pane wrapper's coordinates.
    #[cfg(test)]
    pub(crate) fn link_bounds(&self) -> Option<gtk4::graphene::Rect> {
        let root = &self.0.link.root;
        root.compute_bounds(&root.parent()?)
    }

    /// `point` in `from`'s coordinates, in the pane wrapper's.
    #[cfg(test)]
    pub(crate) fn wrapper_point(
        &self,
        from: &impl IsA<gtk4::Widget>,
        point: (f64, f64),
    ) -> Option<(f64, f64)> {
        let wrapper = self.0.link.root.parent()?;
        let p = from.compute_point(
            &wrapper,
            &gtk4::graphene::Point::new(point.0 as f32, point.1 as f32),
        )?;
        Some((f64::from(p.x()), f64::from(p.y())))
    }

    /// Whether the header's bell flash is under way, its fade-out included.
    #[cfg(test)]
    pub(crate) fn flash_shown(&self) -> bool {
        self.0.flash.running()
    }

    /// The header's bell flash, for display tests.
    #[cfg(test)]
    pub(crate) fn header_flash(&self) -> &BellFlash {
        &self.0.flash
    }
}

/// `anchor` in `from`'s coordinates, in `wrapper`'s; as it is when the two
/// share no common ancestor.
fn to_wrapper(
    from: &impl IsA<gtk4::Widget>,
    wrapper: &gtk4::Widget,
    anchor: LinkAnchor,
) -> LinkAnchor {
    let point = |y: f64| {
        from.compute_point(
            wrapper,
            &gtk4::graphene::Point::new(anchor.x as f32, y as f32),
        )
    };
    match (point(anchor.top), point(anchor.bottom)) {
        (Some(top), Some(bottom)) => LinkAnchor {
            x: f64::from(top.x()),
            top: f64::from(top.y()),
            bottom: f64::from(bottom.y()),
        },
        _ => anchor,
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
    /// The tab's context dot, drawn beside the icon, or in its place when
    /// there is none.
    pub(crate) badge: Option<TabBadge>,
}

/// A tab's context dot: its colours with their fractions in thousandths, so
/// two badges compare exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabBadge(Vec<((u8, u8, u8), u16)>);

impl TabBadge {
    /// The dot for `colors`, each with its share of the dot; `None` without
    /// colours.
    pub(crate) fn new(colors: &[((u8, u8, u8), f64)]) -> Option<Self> {
        if colors.is_empty() {
            return None;
        }
        Some(Self(
            colors
                .iter()
                .map(|(rgb, frac)| (*rgb, (frac.clamp(0.0, 1.0) * 1000.0).round() as u16))
                .collect(),
        ))
    }

    /// The dot centred in a tab icon box, as a texture `GIcon`.
    fn texture(&self) -> gdk4::MemoryTexture {
        let size = PIE_SIZE * PIE_SCALE;
        let (data, stride) = badge_pixels(&self.0, size);
        gdk4::MemoryTexture::new(
            size,
            size,
            gdk4::MemoryFormat::B8g8r8a8Premultiplied,
            &glib::Bytes::from_owned(data),
            stride,
        )
    }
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
            badge: None,
        };
    }
    let (icon, tooltip) = match status.progress {
        Some(ProgressState::Set(p)) => (
            Some(IndicatorIcon::Pie(p)),
            // Translators: [status] Pane header › Progress badge, zoom button and tab indicator tooltip; Preferences › opacity, tint and unfocused-text sliders. A percentage: the progress of a program, the font zoom level or the value of a slider. Use your language's percent typography (French: “40 %” with a no-break space). {percent}: a whole number, e.g. `40`.
            gettext_f("{percent}%", &[("percent", &p)]),
        ),
        Some(ProgressState::Error(_)) => (
            Some(IndicatorIcon::Error),
            // Translators: [status] Tab bar › Tab indicator tooltip. The tab's program reported that its task failed. Max 20 chars.
            gettext("Failed"),
        ),
        Some(ProgressState::Paused(_)) => (
            Some(IndicatorIcon::Paused),
            // Translators: [status] Tab bar › Tab indicator tooltip. The tab's program paused its task. Max 20 chars.
            gettext("Paused"),
        ),
        Some(ProgressState::Indeterminate) => (
            Some(IndicatorIcon::Indeterminate),
            // Translators: [status] Tab bar › Tab indicator tooltip. The tab's program is busy and reports no percentage. Max 20 chars.
            gettext("In progress"),
        ),
        None | Some(ProgressState::Remove) => (None, String::new()),
    };
    TabIndicator {
        icon,
        tooltip,
        needs_attention: false,
        color,
        outline,
        badge: None,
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

/// Room the context dot takes after a status icon in the tab's indicator
/// button, in logical pixels: 4 px clear between a full 16 px icon and the dot.
const TAB_DOT_ROOM: i32 = 14;

/// The rule drawing `indicator`'s context dot after its status icon, in the
/// indicator button of the tab carrying `tab_class`; empty unless both show.
///
/// libadwaita lays the indicator button out at the tab's start edge, apart
/// from the centred icon and title, and sizes it from its CSS box, while its
/// image keeps a square icon box. So the dot is the button's background, in
/// padding the rule adds after the icon, rather than part of the icon.
pub(crate) fn tab_badge_css(tab_class: &str, indicator: &TabIndicator) -> String {
    let (Some(_), Some(badge)) = (&indicator.icon, &indicator.badge) else {
        return String::new();
    };
    let png = badge
        .texture()
        .upcast::<gdk4::Texture>()
        .save_to_png_bytes();
    let url = format!("data:image/png;base64,{}", glib::base64_encode(&png));
    format!(
        "tab.{tab_class} button.tab-indicator {{ \
             padding-right: {TAB_DOT_ROOM}px; \
             background-image: url(\"{url}\"); \
             background-size: {PIE_SIZE}px {PIE_SIZE}px; \
             background-repeat: no-repeat; \
             background-position: right center; \
         }} \
         tab.{tab_class} button.tab-indicator:dir(rtl) {{ \
             padding-right: 0; \
             padding-left: {TAB_DOT_ROOM}px; \
             background-position: left center; \
         }} "
    )
}

/// Writes `indicator` to `page`, the context dot standing in for a missing
/// status icon. The indicator is informational only, so it is never
/// activatable.
pub(crate) fn apply_tab_indicator(page: &adw::TabPage, indicator: &TabIndicator) {
    page.set_indicator_icon(tab_indicator_gicon(indicator).as_ref());
    page.set_indicator_tooltip(glib::markup_escape_text(&indicator.tooltip).as_str());
    page.set_indicator_activatable(false);
    page.set_needs_attention(indicator.needs_attention);
}

fn tab_indicator_gicon(indicator: &TabIndicator) -> Option<gio::Icon> {
    match (&indicator.icon, &indicator.badge) {
        (Some(icon), _) => Some(indicator_gicon(icon, indicator.color, indicator.outline)),
        (None, Some(badge)) => Some(badge.texture().upcast()),
        (None, None) => None,
    }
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

/// Diameter of the context dot, in logical pixels.
const TAB_DOT_SIZE: i32 = 12;

/// The context dot's BGRA premultiplied pixels and their stride: a disc
/// [`TAB_DOT_SIZE`]/[`PIE_SIZE`] of the `size` box, centred. One colour fills
/// it; several split it into 45° bands, bottom-left to top-right, each as
/// wide as its share in thousandths.
fn badge_pixels(colors: &[((u8, u8, u8), u16)], size: i32) -> (Vec<u8>, usize) {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size)
        .expect("a small image surface always allocates");
    {
        let cr = cairo::Context::new(&surface).expect("cairo context on a fresh surface");
        let unit = |v: u8| f64::from(v) / 255.0;
        let box_size = f64::from(size);
        let c = box_size / 2.0;
        let r = box_size * f64::from(TAB_DOT_SIZE) / f64::from(PIE_SIZE) / 2.0;
        cr.arc(c, c, r, 0.0, std::f64::consts::TAU);
        cr.clip();
        if let [((red, green, blue), _)] = colors {
            cr.set_source_rgb(unit(*red), unit(*green), unit(*blue));
        } else {
            // Across the dot's own square, so the bands split the dot itself.
            let grad = cairo::LinearGradient::new(c - r, c + r, c + r, c - r);
            let mut offset = 0.0_f64;
            for (i, ((red, green, blue), share)) in colors.iter().enumerate() {
                let (red, green, blue) = (unit(*red), unit(*green), unit(*blue));
                grad.add_color_stop_rgb(offset, red, green, blue);
                offset += f64::from(*share) / 1000.0;
                if i + 1 < colors.len() {
                    grad.add_color_stop_rgb(offset, red, green, blue);
                }
            }
            let _ = cr.set_source(&grad);
        }
        let _ = cr.paint();
    }
    surface.flush();
    let stride = usize::try_from(surface.stride()).expect("cairo strides are positive");
    let data = surface
        .data()
        .expect("the only cairo context was dropped above");
    (data.to_vec(), stride)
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
                badge: None,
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
    fn the_dot_is_centred_in_the_icon_box_with_a_clear_rim() {
        let (pixels, stride) = badge_pixels(&[((255, 0, 0), 1000)], SIZE);
        let size = usize::try_from(SIZE).expect("positive");
        assert_eq!(pixel(&pixels, stride, size / 2, size / 2), [0, 0, 255, 255]);
        // 12 of 16 px: a 2 px clear rim, so the dot matches the icons' inset.
        let rim = size * 2 / 16;
        assert_eq!(pixel(&pixels, stride, size / 2, rim - 1)[3], 0);
        assert_eq!(pixel(&pixels, stride, size / 2, rim + 1)[3], 255);
        assert_eq!(pixel(&pixels, stride, 0, 0)[3], 0);
    }

    #[test]
    fn a_split_dot_runs_its_colours_bottom_left_to_top_right() {
        let (pixels, stride) = badge_pixels(&[((255, 0, 0), 500), ((0, 0, 255), 500)], SIZE);
        let size = usize::try_from(SIZE).expect("positive");
        let (low, high) = (size * 3 / 8, size * 5 / 8);
        assert_eq!(pixel(&pixels, stride, low, high), [0, 0, 255, 255], "red");
        assert_eq!(pixel(&pixels, stride, high, low), [255, 0, 0, 255], "blue");
    }

    fn badged(icon: Option<IndicatorIcon>) -> TabIndicator {
        TabIndicator {
            icon,
            badge: TabBadge::new(&[((1, 2, 3), 1.0)]),
            ..TabIndicator::default()
        }
    }

    #[test]
    fn the_dot_stands_in_for_a_missing_status_icon() {
        let alone = tab_indicator_gicon(&badged(None)).expect("the dot");
        assert!(alone.is::<gdk4::Texture>());
        let bell =
            tab_indicator_gicon(&badged(Some(IndicatorIcon::Attention(AttentionKind::Bell))))
                .expect("the bell");
        assert!(bell.is::<gio::ThemedIcon>(), "the dot moves to the CSS");
        assert!(tab_indicator_gicon(&TabIndicator::default()).is_none());
        assert_eq!(TabBadge::new(&[]), None);
    }

    #[test]
    fn the_dot_rule_pads_the_indicator_only_beside_an_icon() {
        assert_eq!(tab_badge_css("tililix-t-2", &badged(None)), "");
        let bare = TabIndicator {
            badge: None,
            ..badged(Some(IndicatorIcon::Pie(40)))
        };
        assert_eq!(tab_badge_css("tililix-t-2", &bare), "");
        let css = tab_badge_css("tililix-t-2", &badged(Some(IndicatorIcon::Pie(40))));
        assert!(css.contains("tab.tililix-t-2 button.tab-indicator {"));
        assert!(css.contains("padding-right: 14px"));
        assert!(css.contains("background-image: url(\"data:image/png;base64,"));
        assert!(css.contains("background-size: 16px 16px"));
        assert!(css.contains("button.tab-indicator:dir(rtl) {"));
        assert!(css.contains("padding-left: 14px"));
    }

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
    fn floating_pills_wear_the_toast_shade_of_their_scheme() {
        let colors = crate::toast::ToastColors {
            background: (20, 20, 30),
            foreground: (220, 220, 220),
            dark: true,
            accent: (0, 200, 0),
        };
        let css = floating_css("tililix-attention-4", &colors);
        assert!(css.contains(".tililix-floating.tililix-attention-4 {"));
        assert!(css.contains("background-color: color-mix(in srgb, rgb(20,20,30), white 4%)"));
        assert!(css.contains("border: 1px solid color-mix(in srgb, rgb(20,20,30), white 25%)"));
        assert!(css.contains("color: rgb(220,220,220)"));
        let light = floating_css(
            "tililix-attention-4",
            &crate::toast::ToastColors {
                dark: false,
                ..colors
            },
        );
        assert!(light.contains("black 4%"), "darker on a light scheme");
        let floating = &STATUS_CSS[STATUS_CSS.find(".tililix-floating {").expect("rule")..];
        assert!(floating.contains("padding: 2px 8px"));
        assert!(floating.contains("border-radius: 6px"));
    }

    #[test]
    fn the_attention_tint_is_the_panes_colour_layered_over_its_background() {
        let css = attention_css("tililix-attention-7", (10, 200, 30));
        assert!(css.contains(".pane-header.tililix-attention-7.attention"));
        assert!(css.contains(".tililix-corner-item.tililix-attention-7.attention"));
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

    /// Milliseconds as [`Micros`].
    fn ms(n: i64) -> Micros {
        n * 1000
    }

    #[test]
    fn a_ripple_spreads_eased_out_then_holds_then_fades() {
        let ripple = Ripple::new(0);
        let (spread, opacity) = ripple.frame(0, true).expect("running");
        assert_eq!((spread, opacity), (0.0, 1.0), "a dot at full strength");
        let (half, _) = ripple.frame(ms(125), true).expect("running");
        assert!(half > 0.5 && half < 1.0, "eased out: {half}");
        assert_eq!(ripple.frame(ms(250), true), Some((1.0, 1.0)), "spread");
        assert_eq!(ripple.frame(ms(399), true), Some((1.0, 1.0)), "held");
        let (_, fading) = ripple.frame(ms(550), true).expect("fading");
        assert!(fading > 0.5 && fading < 1.0, "eased in: {fading}");
        assert_eq!(ripple.end(), ms(700));
        assert_eq!(ripple.frame(ms(700), true), None, "faded out");
    }

    #[test]
    fn without_animations_the_tint_shows_whole_until_the_end() {
        let ripple = Ripple::new(0);
        assert_eq!(ripple.frame(0, false), Some((1.0, 1.0)));
        assert_eq!(ripple.frame(ms(600), false), Some((1.0, 1.0)));
        assert_eq!(ripple.frame(ms(700), false), None);
    }

    #[test]
    fn a_burst_extends_the_hold_without_restarting_the_spread() {
        let mut ripple = Ripple::new(0);
        ripple.ring(ms(100));
        assert_eq!(ripple.release, ms(400), "the spread finishes first");
        let (spread, _) = ripple.frame(ms(100), true).expect("running");
        assert!(spread > 0.5, "still spreading from the first bell");
        ripple.ring(ms(300));
        assert_eq!(ripple.release, ms(450));
        // A bell while fading brings the tint back, already spread.
        ripple.ring(ms(500));
        assert_eq!(ripple.frame(ms(500), true), Some((1.0, 1.0)));
        assert_eq!(ripple.end(), ms(950));
    }

    #[test]
    fn the_bell_outlasts_the_flash_by_a_little() {
        assert_eq!(BELL_SHOWN, Duration::from_millis(1000));
        assert!(micros(BELL_SHOWN) > Ripple::new(0).end());
    }

    #[test]
    fn the_ripple_grows_from_a_dot_to_the_corners() {
        assert_eq!(ripple_radius(0.0, 400.0, 40.0), 10.0);
        assert!((ripple_radius(1.0, 400.0, 40.0) - 200.0_f64.hypot(20.0)).abs() < 1e-9);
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
            floating_css("tililix-attention-1", &colors),
            attention_css("tililix-attention-1", (1, 2, 3)),
            tab_attention_css("tililix-t-1", (1, 2, 3))
        ));
        assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
    }
}
