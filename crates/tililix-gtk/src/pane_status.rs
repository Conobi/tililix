//! Per-pane indicators, size-hint pill and bell flash, and the tab-page
//! indicator.
//!
//! A pane shows its indicators (progress, attention, shaders, zoom reset;
//! see [`tililix_core::pane_indicators`]) where the user can see them: at
//! the end of its header when it has one
//! ([`tililix_core::notify::header_exists`]), else in a corner group at the
//! terminal's top-right where each item is its own floating pill. Attention
//! also tints the header, or every corner pill, over the scheme and context
//! tint, in the pane's attention colour (its context colour, else the accent
//! derived from its scheme; see [`tililix_core::notify::attention_rgb`]). A
//! header showing attention or progress is pinned: the tab keeps it revealed
//! in an unfocused pane. The bell flash is a short translucent overlay over
//! the pane's header strip ([`BellFlash`], also used over the window bar); the
//! size hint is a centred transient pill in the same floating look, never
//! tinted. The overlays are added
//! after the context rule, so they draw above it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use libadwaita as adw;
use tililix_core::notify::{
    AttentionKind, PaneStatus, ProgressBadge, ProgressGlyph, ProgressState, TabStatus,
};
use tililix_core::{pane_indicators, FontZoom, PaneIndicator};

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
/// The bell flash overlay.
pub(crate) const FLASH_CLASS: &str = "tililix-bell-flash";
/// A bell flash over a dark surface: it brightens in white.
const FLASH_ON_DARK_CLASS: &str = "on-dark";
/// A bell flash over a light surface: it darkens in black.
const FLASH_ON_LIGHT_CLASS: &str = "on-light";
/// How long the bell flash shows.
const FLASH: Duration = Duration::from_millis(150);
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
/// The shader icon's tooltip and accessible label.
const ICON_TOOLTIP: &str = "Custom shaders are running in this pane";
/// The zoom reset button's tooltip.
const ZOOM_RESET_TOOLTIP: &str = "Reset zoom";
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
.tililix-bell-flash { background-color: alpha(currentColor, 0.15); }
.tililix-bell-flash.on-dark { color: white; }
.tililix-bell-flash.on-light { color: black; }
";

/// The attention tint of the header and corner pills carrying `class`, in
/// `color`. It is a `background-image`, so the header's own background and
/// the pane's scheme and context tint stay visible under it, and a direct
/// property rule: overriding `--accent-bg-color` on an ancestor does not
/// reach themed widgets.
pub(crate) fn attention_css(class: &str, color: (u8, u8, u8)) -> String {
    let tint = format!(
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
    Shaders,
    ZoomReset,
}

/// Every kind, in [`pane_indicators`]' display order.
const KINDS: [Kind; 4] = [
    Kind::Progress,
    Kind::Attention,
    Kind::Shaders,
    Kind::ZoomReset,
];

impl Kind {
    fn of(indicator: &PaneIndicator) -> Self {
        match indicator {
            PaneIndicator::Progress(_) => Self::Progress,
            PaneIndicator::Attention(_) => Self::Attention,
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
            Kind::Shaders => {
                let shaders = icon();
                shaders.set_icon_name(Some(SHADER_ICON));
                shaders.set_tooltip_text(Some(ICON_TOOLTIP));
                shaders.update_property(&[gtk4::accessible::Property::Label(ICON_TOOLTIP)]);
                Self::Shaders(shaders)
            }
            Kind::ZoomReset => {
                let label = label();
                let button = gtk4::Button::new();
                button.set_child(Some(&label));
                button.add_css_class("flat");
                button.add_css_class(ZOOM_RESET_CLASS);
                button.set_tooltip_text(Some(ZOOM_RESET_TOOLTIP));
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
            Self::Attention(image) | Self::Shaders(image) => image.upcast_ref(),
            Self::ZoomReset { button, .. } => button.upcast_ref(),
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Self::Progress { .. } => Kind::Progress,
            Self::Attention(_) => Kind::Attention,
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
                    AttentionKind::Notification => {
                        ("tililix-notification-symbolic", "Unread notification")
                    }
                    AttentionKind::Bell => ("tililix-bell-symbolic", "Bell"),
                };
                image.set_icon_name(Some(icon));
                image.set_tooltip_text(Some(label));
                image.update_property(&[gtk4::accessible::Property::Label(label)]);
            }
            (Self::Shaders(_), PaneIndicator::Shaders) => {}
            (Self::ZoomReset { button, label }, PaneIndicator::ZoomReset(zoom)) => {
                let text = zoom.label();
                label.set_text(&text);
                let name = format!("{ZOOM_RESET_TOOLTIP} ({text})");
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
            Self::Attention(_) | Self::Shaders(_) => None,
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
    text.set_text(progress.text.as_deref().unwrap_or(""));
    text.set_visible(progress.text.is_some());
}

/// Where an [`IndicatorRow`] sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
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

    /// Sets the item texts in `font_family`, keeping the UI font size.
    fn set_font_family(&self, font_family: &str) {
        for label in self.items.iter().filter_map(IndicatorItem::label) {
            crate::tab::apply_font_family(label, font_family);
        }
    }

    /// The item of `kind`, while the row and the item show.
    #[cfg(test)]
    fn shown(&self, kind: Kind) -> Option<&IndicatorItem> {
        self.items
            .iter()
            .find(|item| item.kind() == kind)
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

/// What a [`BellFlash`] runs when it ends.
type FlashEnd = Box<dyn FnOnce()>;

/// A translucent box shown for [`FLASH`] per bell, over whatever it is
/// overlaid on; it takes no pointer events. A bell while it shows restarts the
/// timer, so a burst of bells is one flash that ends [`FLASH`] after the last.
/// Dropping it stops the timer.
pub(crate) struct BellFlash {
    widget: gtk4::Box,
    /// Shared with the timeout, which clears it when it fires.
    timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// What runs when the flash ends.
    on_end: Rc<RefCell<Option<FlashEnd>>>,
}

impl BellFlash {
    /// A hidden flash filling its overlay; the caller places it.
    pub(crate) fn new() -> Self {
        let widget = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        widget.add_css_class(FLASH_CLASS);
        widget.set_halign(gtk4::Align::Fill);
        widget.set_valign(gtk4::Align::Fill);
        widget.set_can_target(false);
        widget.set_visible(false);
        Self {
            widget,
            timer: Rc::new(RefCell::new(None)),
            on_end: Rc::new(RefCell::new(None)),
        }
    }

    pub(crate) fn widget(&self) -> &gtk4::Box {
        &self.widget
    }

    /// Draws the flash in white over a `dark` surface, else in black, instead
    /// of the inherited foreground.
    pub(crate) fn set_on_dark(&self, dark: bool) {
        set_class(&self.widget, FLASH_ON_DARK_CLASS, dark);
        set_class(&self.widget, FLASH_ON_LIGHT_CLASS, !dark);
    }

    /// Shows the flash for [`FLASH`]. `on_end` runs once, when it ends; a
    /// bell while it shows keeps the earlier bell's `on_end` (it saw the state
    /// to restore before this flash changed it) and drops its own.
    pub(crate) fn show(&self, on_end: Option<FlashEnd>) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        {
            let mut pending = self.on_end.borrow_mut();
            if pending.is_none() {
                *pending = on_end;
            }
        }
        self.widget.set_visible(true);
        let weak = self.widget.downgrade();
        let slot = Rc::clone(&self.timer);
        let ending = Rc::clone(&self.on_end);
        let id = glib::timeout_add_local_once(FLASH, move || {
            // Fired: forget the id so nobody removes a finished source.
            slot.take();
            if let Some(widget) = weak.upgrade() {
                widget.set_visible(false);
            }
            // Taken before the call, which may re-enter and flash again.
            let on_end = ending.take();
            if let Some(on_end) = on_end {
                on_end();
            }
        });
        *self.timer.borrow_mut() = Some(id);
    }

    /// Whether the flash is showing.
    #[cfg(test)]
    pub(crate) fn shown(&self) -> bool {
        self.widget.is_visible()
    }
}

impl Drop for BellFlash {
    /// Stops the timeout, which would otherwise run `on_end` for a dead pane
    /// or window.
    fn drop(&mut self) {
        if let Some(id) = self.timer.take() {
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
    /// Over the header strip, in the pane's foreground.
    flash: BellFlash,
    size_hint: TransientPill,
    link: LinkPill,
    /// The hovered link whose pill waits for its delay.
    pending_link: RefCell<Option<PendingLink>>,
    /// Until when a newly hovered link shows its pill at once.
    browse_until: Cell<Option<Instant>>,
    shown: RefCell<Option<Shown>>,
    /// The pane's own class on the header and floating pills, carrying its
    /// colours.
    style: crate::scoped_css::ScopedStyle,
}

impl Inner {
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
    /// Stops the link timeout. It holds only weak references, but it would
    /// fire into dead widgets.
    fn drop(&mut self) {
        if let Some(pending) = self.pending_link.take() {
            pending.timer.remove();
        }
    }
}

impl PaneStatusWidgets {
    /// Builds the widgets and attaches them: the header row just before the
    /// header's buttons (its last child), and the corner group, the flash, the
    /// size hint and the link pill as overlays on `wrapper`. Call it after the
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

        let flash = BellFlash::new();
        flash.widget().set_valign(gtk4::Align::Start);
        wrapper.add_overlay(flash.widget());

        let size_hint = TransientPill::new(font_family, class);
        let hint = size_hint.root();
        hint.add_css_class(SIZE_HINT_CLASS);
        hint.set_halign(gtk4::Align::Center);
        hint.set_valign(gtk4::Align::Center);
        wrapper.add_overlay(hint);

        let link = LinkPill::new(font_family, class);
        wrapper.add_overlay(&link.root);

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
        let items = pane_indicators(status, shaders, zoom);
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

    /// Flashes the header strip: the header's height across the top of the
    /// pane, whether or not the header is revealed yet, so the caller reveals
    /// it. See [`BellFlash::show`] for repeats and `on_end`.
    pub(crate) fn flash_header(&self, on_end: Box<dyn FnOnce()>) {
        let (_, height, _, _) = self.0.header.measure(gtk4::Orientation::Vertical, -1);
        self.0.flash.widget().set_height_request(height);
        self.0.flash.show(Some(on_end));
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
    #[cfg(test)]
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

    /// Whether the header strip's bell flash is showing.
    #[cfg(test)]
    pub(crate) fn flash_shown(&self) -> bool {
        self.0.flash.shown()
    }

    /// The header strip's bell flash box, for display tests.
    #[cfg(test)]
    pub(crate) fn flash_widget(&self) -> gtk4::Box {
        self.0.flash.widget().clone()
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
