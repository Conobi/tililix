//! Per-pane attention and progress widgets, and the tab-page indicator.
//!
//! A pane's highlight is an accent outline on its wrapper (visible in a
//! single-pane tab, which has no header) plus an icon and accent on its
//! header. Progress is a thin bar along the pane's top edge. The visual bell
//! is a short translucent flash over the pane.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4::prelude::*;
use libadwaita as adw;
use tililix_core::notify::{AttentionKind, PaneStatus, ProgressState, TabStatus};

/// Wrapper class drawing the accent outline of a highlighted pane.
pub(crate) const ATTENTION_CLASS: &str = "tililix-attention";
/// Header class adding the accent underline of a highlighted pane.
const HEADER_ATTENTION_CLASS: &str = "attention";
/// How long the visual bell shows.
const FLASH: Duration = Duration::from_millis(150);
/// Pulse interval of the indeterminate bar.
const PULSE: Duration = Duration::from_millis(100);
/// Pie icon edge, in pixels.
const PIE_SIZE: i32 = 16;

/// One pane's status widgets. Cheap to clone, so callers can clone it out
/// of a registry before touching GTK.
#[derive(Clone)]
pub(crate) struct PaneStatusWidgets(Rc<Inner>);

struct Inner {
    icon: gtk4::Image,
    progress: gtk4::ProgressBar,
    flash: gtk4::Box,
    header: gtk4::Box,
    wrapper: gtk4::Overlay,
    /// Runs only while the bar shows indeterminate progress and is mapped.
    pulse: RefCell<Option<glib::SourceId>>,
    /// The bar shows indeterminate progress (whether or not it is mapped).
    indeterminate: Cell<bool>,
    /// Shared with the flash timeout, which clears it when it fires.
    flash_timer: Rc<RefCell<Option<glib::SourceId>>>,
    shown: RefCell<Option<PaneStatus>>,
}

impl Inner {
    /// Starts pulsing the bar, unless it already pulses.
    fn start_pulse(&self) {
        if self.pulse.borrow().is_some() {
            return;
        }
        let weak = self.progress.downgrade();
        let id = glib::timeout_add_local(PULSE, move || {
            if let Some(bar) = weak.upgrade() {
                bar.pulse();
            }
            glib::ControlFlow::Continue
        });
        *self.pulse.borrow_mut() = Some(id);
    }

    fn stop_pulse(&self) {
        if let Some(id) = self.pulse.take() {
            id.remove();
        }
    }
}

impl Drop for Inner {
    /// Stops the timers. They hold only weak references, but a pulse would
    /// otherwise run forever.
    fn drop(&mut self) {
        if let Some(id) = self.pulse.take() {
            id.remove();
        }
        if let Some(id) = self.flash_timer.take() {
            id.remove();
        }
    }
}

impl PaneStatusWidgets {
    /// Builds the widgets and attaches them: the icon right after the
    /// header's first child (the context badge), the bar and the flash as
    /// overlays on `wrapper`. Call it after the header revealer is overlaid,
    /// so these draw above it.
    pub(crate) fn new(wrapper: &gtk4::Overlay, header: &gtk4::Box) -> Self {
        let icon = gtk4::Image::new();
        icon.set_pixel_size(14);
        icon.set_visible(false);
        icon.set_valign(gtk4::Align::Center);
        header.insert_child_after(&icon, header.first_child().as_ref());

        let progress = gtk4::ProgressBar::new();
        progress.add_css_class("osd");
        progress.add_css_class("tililix-pane-progress");
        progress.set_valign(gtk4::Align::Start);
        progress.set_halign(gtk4::Align::Fill);
        progress.set_can_target(false);
        progress.set_visible(false);
        wrapper.add_overlay(&progress);

        let flash = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        flash.add_css_class("tililix-bell-flash");
        flash.set_halign(gtk4::Align::Fill);
        flash.set_valign(gtk4::Align::Fill);
        flash.set_can_target(false);
        flash.set_visible(false);
        wrapper.add_overlay(&flash);

        let inner = Rc::new(Inner {
            icon,
            progress,
            flash,
            header: header.clone(),
            wrapper: wrapper.clone(),
            pulse: RefCell::new(None),
            indeterminate: Cell::new(false),
            flash_timer: Rc::new(RefCell::new(None)),
            shown: RefCell::new(None),
        });
        // A hidden bar (background tab, unmapped window) does not pulse.
        let weak: Weak<Inner> = Rc::downgrade(&inner);
        inner.progress.connect_map(move |_| {
            if let Some(inner) = weak.upgrade().filter(|i| i.indeterminate.get()) {
                inner.start_pulse();
            }
        });
        let weak: Weak<Inner> = Rc::downgrade(&inner);
        inner.progress.connect_unmap(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.stop_pulse();
            }
        });
        Self(inner)
    }

    /// Shows `status`. Does nothing when it is what is already shown.
    pub(crate) fn render(&self, status: &PaneStatus) {
        if self.0.shown.borrow().as_ref() == Some(status) {
            return;
        }
        *self.0.shown.borrow_mut() = Some(*status);
        self.render_highlight(status.highlight);
        self.render_progress(status.progress);
    }

    /// Shows the visual bell for [`FLASH`], restarting it if already shown.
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

    fn render_highlight(&self, kind: Option<AttentionKind>) {
        let inner = &self.0;
        let Some(kind) = kind else {
            inner.icon.set_visible(false);
            inner.header.remove_css_class(HEADER_ATTENTION_CLASS);
            inner.wrapper.remove_css_class(ATTENTION_CLASS);
            return;
        };
        let (icon, label) = match kind {
            AttentionKind::Notification => ("tililix-notification-symbolic", "Unread notification"),
            AttentionKind::Bell => ("tililix-bell-symbolic", "Bell"),
        };
        inner.icon.set_icon_name(Some(icon));
        inner.icon.set_tooltip_text(Some(label));
        inner
            .icon
            .update_property(&[gtk4::accessible::Property::Label(label)]);
        inner.icon.set_visible(true);
        inner.header.add_css_class(HEADER_ATTENTION_CLASS);
        inner.wrapper.add_css_class(ATTENTION_CLASS);
    }

    fn render_progress(&self, progress: Option<ProgressState>) {
        let bar = &self.0.progress;
        self.0.stop_pulse();
        self.0
            .indeterminate
            .set(progress == Some(ProgressState::Indeterminate));
        bar.remove_css_class("error");
        bar.remove_css_class("paused");
        let fraction =
            |p: Option<u8>, missing: f64| p.map_or(missing, |p| f64::from(p.min(100)) / 100.0);
        match progress {
            None | Some(ProgressState::Remove) => {
                bar.set_visible(false);
                return;
            }
            Some(ProgressState::Set(p)) => bar.set_fraction(fraction(Some(p), 0.0)),
            Some(ProgressState::Error(p)) => {
                bar.add_css_class("error");
                bar.set_fraction(fraction(p, 1.0));
            }
            Some(ProgressState::Paused(p)) => {
                bar.add_css_class("paused");
                bar.set_fraction(fraction(p, 0.0));
            }
            Some(ProgressState::Indeterminate) => {}
        }
        bar.set_visible(true);
        if self.0.indeterminate.get() && bar.is_mapped() {
            self.0.start_pulse();
        }
    }

    /// Whether the highlight is shown.
    #[cfg(test)]
    pub(crate) fn highlighted(&self) -> bool {
        self.0.wrapper.has_css_class(ATTENTION_CLASS) && self.0.icon.is_visible()
    }

    /// The bar's fraction, when it is shown.
    #[cfg(test)]
    pub(crate) fn progress_shown(&self) -> Option<f64> {
        self.0
            .progress
            .is_visible()
            .then(|| self.0.progress.fraction())
    }

    /// Whether the indeterminate pulse timer is running.
    #[cfg(test)]
    pub(crate) fn pulsing(&self) -> bool {
        self.0.pulse.borrow().is_some()
    }

    /// Whether the visual bell is showing.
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
}

/// Maps a tab's status to its indicator.
pub(crate) fn tab_indicator(status: &TabStatus) -> TabIndicator {
    if let Some(kind) = status.attention {
        return TabIndicator {
            icon: Some(IndicatorIcon::Attention(kind)),
            tooltip: status.tooltip().unwrap_or_default(),
            needs_attention: true,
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
    }
}

/// Writes `indicator` to `page`. The indicator is informational only, so it
/// is never activatable.
pub(crate) fn apply_tab_indicator(page: &adw::TabPage, indicator: &TabIndicator) {
    let icon = indicator.icon.as_ref().map(indicator_gicon);
    page.set_indicator_icon(icon.as_ref());
    page.set_indicator_tooltip(&indicator.tooltip);
    page.set_indicator_activatable(false);
    page.set_needs_attention(indicator.needs_attention);
}

/// The pie is drawn in the user's accent colour, read when it is drawn.
fn indicator_gicon(icon: &IndicatorIcon) -> gio::Icon {
    let themed = |name: &str| gio::ThemedIcon::new(name).upcast::<gio::Icon>();
    match icon {
        IndicatorIcon::Attention(AttentionKind::Notification) => {
            themed("tililix-notification-symbolic")
        }
        IndicatorIcon::Attention(AttentionKind::Bell) => themed("tililix-bell-symbolic"),
        IndicatorIcon::Error => themed("tililix-progress-error-symbolic"),
        IndicatorIcon::Paused => themed("tililix-progress-paused-symbolic"),
        IndicatorIcon::Pie(p) => pie_texture(Some(*p), &accent()).upcast(),
        IndicatorIcon::Indeterminate => pie_texture(None, &accent()).upcast(),
    }
}

/// The user's accent colour (system accent, or the app's own override).
fn accent() -> gdk4::RGBA {
    adw::StyleManager::default().accent_color_rgba()
}

/// A faint disc with `percent` filled clockwise from 12 o'clock in
/// `accent`, or a quarter arc for indeterminate progress. `GdkTexture`
/// implements `GIcon`, so the texture is the icon.
fn pie_texture(percent: Option<u8>, accent: &gdk4::RGBA) -> gdk4::MemoryTexture {
    let (data, stride) = pie_pixels(percent, accent);
    gdk4::MemoryTexture::new(
        PIE_SIZE,
        PIE_SIZE,
        gdk4::MemoryFormat::B8g8r8a8Premultiplied,
        &glib::Bytes::from_owned(data),
        stride,
    )
}

/// The pie's BGRA premultiplied pixels and their stride.
fn pie_pixels(percent: Option<u8>, accent: &gdk4::RGBA) -> (Vec<u8>, usize) {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, PIE_SIZE, PIE_SIZE)
        .expect("a 16x16 image surface always allocates");
    {
        let cr = cairo::Context::new(&surface).expect("cairo context on a fresh surface");
        let c = f64::from(PIE_SIZE) / 2.0;
        let r = c - 1.0;
        let top = -std::f64::consts::FRAC_PI_2;
        cr.arc(c, c, r, 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(0.5, 0.5, 0.5, 0.35);
        let _ = cr.fill();
        cr.set_source_rgba(
            f64::from(accent.red()),
            f64::from(accent.green()),
            f64::from(accent.blue()),
            f64::from(accent.alpha()),
        );
        match percent {
            Some(p) => {
                let sweep = std::f64::consts::TAU * f64::from(p.min(100)) / 100.0;
                if sweep > 0.0 {
                    cr.move_to(c, c);
                    cr.arc(c, c, r, top, top + sweep);
                    cr.close_path();
                    let _ = cr.fill();
                }
            }
            None => {
                cr.set_line_width(2.0);
                cr.arc(c, c, r - 1.0, top, top + std::f64::consts::FRAC_PI_2);
                let _ = cr.stroke();
            }
        }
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

    #[test]
    fn attention_outranks_progress_on_the_tab() {
        let status = TabStatus {
            attention: Some(AttentionKind::Notification),
            unread: 2,
            progress: Some(ProgressState::Set(40)),
        };
        assert_eq!(
            tab_indicator(&status),
            TabIndicator {
                icon: Some(IndicatorIcon::Attention(AttentionKind::Notification)),
                tooltip: "2 unread notifications".into(),
                needs_attention: true,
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
            let got = tab_indicator(&status);
            assert_eq!(got.icon, Some(icon), "{state:?}");
            assert_eq!(got.tooltip, tooltip);
            assert!(
                !got.needs_attention,
                "progress alone does not demand attention"
            );
        }
        assert_eq!(
            tab_indicator(&TabStatus::default()),
            TabIndicator::default()
        );
    }

    #[test]
    fn the_pie_is_filled_with_the_given_accent() {
        let red = gdk4::RGBA::new(1.0, 0.0, 0.0, 1.0);
        let (pixels, stride) = pie_pixels(Some(100), &red);
        // Inside the disc, just below 12 o'clock: BGRA premultiplied.
        let at = 4 * stride + 8 * 4;
        assert_eq!(&pixels[at..at + 4], &[0, 0, 255, 255]);
    }
}
