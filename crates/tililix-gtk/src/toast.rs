//! In-window toasts.
//!
//! Each window owns a [`ToastLayer`]: one stack per [`ToastPosition`], laid
//! over the window's whole content, the tab overview included. A toast wears
//! the colour scheme of the tab its window shows, tinted the way the
//! selected tab is, and shows plain text only: a small origin line, the
//! title and the body's first line. It activates `app.focus-pane` when
//! clicked, and leaves on its own after [`TOAST_LIFETIME`] unless the pointer
//! rests on it. Which notification toasts exist (one per pane across the
//! application) is decided in `crate::notifications`; this module only shows
//! and removes them.
//!
//! A confirmation toast ([`ToastLayer::show_confirmation`], such as the copy
//! confirmation) looks and behaves like any other but lives
//! [`CONFIRMATION_LIFETIME`] and stays outside [`MAX_TOASTS`]: it never
//! pushes out a notification toast, and none pushes it out.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use libadwaita as adw;
use tililix_core::notify::{Column, ToastPosition};
use tililix_i18n::gettext;

/// How long a toast stays while the pointer is not on it.
pub(crate) const TOAST_LIFETIME: Duration = Duration::from_secs(5);
/// How long a confirmation toast stays while the pointer is not on it: a
/// passing acknowledgement, not something to read twice.
pub(crate) const CONFIRMATION_LIFETIME: Duration = Duration::from_secs(2);
/// Toasts one window shows at once, every position together, confirmation
/// toasts aside. A newer one pushes out the oldest.
pub(crate) const MAX_TOASTS: usize = 3;
/// Space between a stack and the window edges, below the header bar at the top.
const EDGE_GAP: i32 = 12;
/// Duration of the slide in and out.
const SLIDE_MS: u32 = 200;
/// Characters after which a toast line is ellipsised.
const LINE_CHARS: i32 = 48;

/// Toast styling shared by every toast; each one's colours come from
/// [`toast_css`]. The whole toast takes the hover and pressed states, so the
/// main button draws no highlight of its own. The stacks draw nothing.
pub(crate) const TOAST_CSS: &str = "\
.tililix-toast { \
    background-color: var(--popover-bg-color); \
    color: var(--popover-fg-color); \
    border-radius: 12px; \
    padding: 3px; \
    margin: 6px; \
    box-shadow: 0 1px 4px alpha(black, 0.06); \
    transition: background-color 150ms ease-out; \
} \
.tililix-toast > button.tililix-toast-main, \
.tililix-toast > button.tililix-toast-main:hover, \
.tililix-toast > button.tililix-toast-main:active { \
    padding: 6px 10px; \
    border-radius: 9px; \
    min-width: 260px; \
    background: none; \
    box-shadow: none; \
    color: inherit; \
} \
.tililix-toast-origin { font-size: 0.8em; } \
.tililix-toast-dot { \
    min-width: 8px; \
    min-height: 8px; \
    border-radius: 4px; \
}";

/// The colours of one toast (the scheme of the tab its window shows) or of
/// a pane's corner indicator (the pane's scheme), with the source pane's
/// attention colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToastColors {
    pub background: (u8, u8, u8),
    pub foreground: (u8, u8, u8),
    /// `background` is dark: the tint lightens it, else it darkens it.
    pub dark: bool,
    /// The source pane's attention colour.
    pub accent: (u8, u8, u8),
}

impl ToastColors {
    /// `scheme`'s colours, accented with `accent`.
    pub(crate) fn on_scheme(scheme: &tililix_core::ColorScheme, accent: (u8, u8, u8)) -> Self {
        let (r, g, b) = scheme.background.to_f64();
        Self {
            background: (
                scheme.background.r,
                scheme.background.g,
                scheme.background.b,
            ),
            foreground: (
                scheme.foreground.r,
                scheme.foreground.g,
                scheme.foreground.b,
            ),
            dark: tililix_core::color::is_dark_background(r, g, b),
            accent,
        }
    }

    /// A CSS colour: the background shaded `pct`% toward white on a dark
    /// scheme, toward black on a light one. 4% is an unfocused tab's shade.
    pub(crate) fn shade(&self, pct: u8) -> String {
        let shade = if self.dark { "white" } else { "black" };
        format!(
            // i18n-ignore: CSS
            "color-mix(in srgb, {}, {shade} {pct}%)",
            crate::scoped_css::rgb(self.background)
        )
    }
}

/// The rules of the toast carrying `class`: the scheme background with the
/// selected tab's tint (18% of white on a dark scheme, of black on a light
/// one), more on hover and press, a border stronger still, the scheme
/// foreground, the attention colour as the accent, and the origin dot.
pub(crate) fn toast_css(class: &str, colors: &ToastColors, dot: Option<(u8, u8, u8)>) -> String {
    use crate::scoped_css::rgb;
    let tint = |pct: u8| colors.shade(pct);
    let (fg, accent) = (rgb(colors.foreground), rgb(colors.accent));
    let mut css = format!(
        ".tililix-toast.{class} {{ \
             background-color: {rest}; \
             border: 1px solid {border}; \
             color: {fg}; \
             --accent-color: {accent}; \
             --accent-bg-color: {accent}; \
         }} \
         .tililix-toast.{class}:hover {{ background-color: {hover}; }} \
         .tililix-toast.{class}:active {{ background-color: {active}; }} ",
        // The same 4% shade as an unfocused tab in the header bar, with the
        // tab's doubled shade on hover; the border sets the toast apart.
        rest = tint(4),
        border = tint(25),
        hover = tint(8),
        active = tint(12),
    );
    if let Some(dot) = dot {
        css.push_str(&format!(
            ".{class} .tililix-toast-dot {{ background-color: {}; }} ",
            rgb(dot)
        ));
    }
    css
}

/// What one toast shows. Every string is already sanitised plain text.
pub(crate) struct ToastContent<'a> {
    /// The origin line: tab, pane, and the window when it is another one.
    pub origin: &'a str,
    /// The source's context colour, shown as a dot before the origin.
    pub dot: Option<(u8, u8, u8)>,
    pub colors: ToastColors,
    pub title: &'a str,
    /// Only its first line is shown.
    pub body: &'a str,
    /// The `app.focus-pane` parameter; with `None` a click dismisses the
    /// toast instead, for a message with no pane to go to.
    pub target: Option<&'a str>,
}

/// The slide for a toast at `position`: from the edge it is anchored to, or
/// none when animations are off.
pub(crate) fn transition(position: ToastPosition, animate: bool) -> gtk4::RevealerTransitionType {
    match (animate, position.at_top()) {
        (false, _) => gtk4::RevealerTransitionType::None,
        (true, true) => gtk4::RevealerTransitionType::SlideDown,
        (true, false) => gtk4::RevealerTransitionType::SlideUp,
    }
}

/// `gtk-enable-animations`, on when there are no settings.
fn animations_enabled() -> bool {
    gtk4::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

#[cfg(test)]
thread_local! {
    /// A shorter lifetime, so display tests need not wait five seconds.
    static LIFETIME: Cell<Duration> = const { Cell::new(TOAST_LIFETIME) };
}

/// Overrides [`TOAST_LIFETIME`] for this test thread.
#[cfg(test)]
pub(crate) fn set_lifetime_for_test(lifetime: Duration) {
    LIFETIME.set(lifetime);
}

fn lifetime() -> Duration {
    #[cfg(test)]
    return LIFETIME.get();
    #[cfg(not(test))]
    TOAST_LIFETIME
}

/// One ellipsised line of untrusted text, never parsed as markup.
fn plain_label(text: &str, class: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.set_use_markup(false);
    label.set_use_underline(false);
    label.set_single_line_mode(true);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_max_width_chars(LINE_CHARS);
    label.set_xalign(0.0);
    label.add_css_class(class);
    label
}

/// Shifts a one-line toast's text so that the band from cap height to
/// baseline, not the line box, sits in the middle of the toast. Fonts with a
/// deep descent (Suisse Intl: 4.6 px under a 10.6 px cap at 11 pt) otherwise
/// leave visibly more room under the letters than above them.
///
/// The text box is centred, so a margin of twice the shift moves it by the
/// shift.
fn centre_cap_height(label: &gtk4::Label) {
    let Some(text) = label.parent() else {
        return;
    };
    let layout = label.layout();
    let probe = gtk4::pango::Layout::new(&label.pango_context());
    probe.set_text("H");
    let (cap, _) = probe.extents();
    let scale = f64::from(gtk4::pango::SCALE);
    let cap_height = f64::from(probe.baseline() - cap.y()) / scale;
    let cap_middle = f64::from(layout.baseline()) / scale - cap_height / 2.0;
    // GTK sizes the label to the line's whole-pixel extents and draws the
    // layout at its top.
    let (_, line) = layout.pixel_extents();
    let line_middle = f64::from(line.y()) + f64::from(line.height()) / 2.0;
    let shift = (line_middle - cap_middle).round() as i32;
    let margin = 2 * shift;
    text.set_margin_top(margin.max(0));
    text.set_margin_bottom((-margin).max(0));
}

/// What a screen reader says for `content`: the lines shown, in order.
fn spoken_text(content: &ToastContent<'_>) -> String {
    let first_body_line = content.body.lines().next().unwrap_or_default();
    [content.origin, content.title, first_body_line]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(": ")
}

/// Removes `revealer` from its stack, if it is still in one.
fn detach(revealer: &gtk4::Revealer) {
    if let Some(stack) = revealer.parent().and_downcast::<gtk4::Box>() {
        stack.remove(revealer);
    }
}

/// A one-shot toast hook, as [`ToastWidget::connect_finished`] takes.
type ToastHook = Box<dyn FnOnce(&ToastWidget)>;

/// One toast. Clones share it. Once dismissed it never comes back.
#[derive(Clone)]
pub(crate) struct ToastWidget(Rc<ToastInner>);

struct ToastInner {
    revealer: gtk4::Revealer,
    live: Cell<bool>,
    /// Counts toward [`MAX_TOASTS`]: false for a confirmation toast.
    capped: bool,
    /// Lifetime left when the countdown last stopped.
    remaining: Cell<Duration>,
    /// When the running countdown started.
    started: Cell<Instant>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Announced when the toast slides in.
    spoken: String,
    /// Run once, when the toast is dismissed.
    on_finished: RefCell<Option<ToastHook>>,
    /// Run once, when the toast has left its stack (after any slide). Its
    /// layer lets go of it then, so its colour rules go with it.
    on_removed: RefCell<Option<ToastHook>>,
    /// The toast's colours, kept as long as the toast.
    style: crate::scoped_css::ScopedStyle,
    colors: Cell<ToastColors>,
    /// The origin's context colour, fixed at show time like the dot widget.
    dot: Option<(u8, u8, u8)>,
}

impl ToastWidget {
    /// Builds a hidden toast; [`Self::reveal`] shows it and starts its clock.
    ///
    /// The main button covers everything but the close button, so a click
    /// anywhere else on the toast activates `app.focus-pane` when the toast
    /// has a target, and dismisses it when it has none.
    fn new(
        content: &ToastContent<'_>,
        transition: gtk4::RevealerTransitionType,
        lifetime: Duration,
        capped: bool,
    ) -> Self {
        let text = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        // A single line is shorter than the close button: centre it.
        text.set_valign(gtk4::Align::Center);
        if !content.origin.is_empty() {
            let origin = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            if content.dot.is_some() {
                let dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                dot.add_css_class("tililix-toast-dot");
                dot.set_valign(gtk4::Align::Center);
                origin.append(&dot);
            }
            let label = plain_label(content.origin, "tililix-toast-origin");
            label.add_css_class("dim-label");
            origin.append(&label);
            text.append(&origin);
        }
        let first_body_line = content.body.lines().next().unwrap_or_default();
        for (line, class) in [(content.title, "heading"), (first_body_line, "body")] {
            if !line.is_empty() {
                text.append(&plain_label(line, class));
            }
        }
        if text.first_child() == text.last_child() {
            if let Some(label) = text.first_child().and_downcast::<gtk4::Label>() {
                // Measured once the label wears its CSS font.
                label.connect_map(centre_cap_height);
            }
        }

        let main = gtk4::Button::new();
        main.set_child(Some(&text));
        main.set_hexpand(true);
        main.set_focus_on_click(false);
        main.add_css_class("flat");
        main.add_css_class("tililix-toast-main");
        if let Some(target) = content.target {
            main.set_action_name(Some("app.focus-pane"));
            main.set_action_target_value(Some(&target.to_variant()));
        }

        let close = gtk4::Button::from_icon_name("window-close-symbolic");
        close.set_valign(gtk4::Align::Center);
        close.set_focus_on_click(false);
        // Translators: [tooltip] Notification toast › Close button. Also the accessible name. Max 20 chars.
        let dismiss = gettext("Dismiss");
        close.set_tooltip_text(Some(&dismiss));
        close.update_property(&[gtk4::accessible::Property::Label(&dismiss)]);
        close.add_css_class("flat");
        close.add_css_class("circular");

        let alert = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .accessible_role(gtk4::AccessibleRole::Alert)
            .build();
        alert.add_css_class("tililix-toast");
        let style = crate::scoped_css::ScopedStyle::new("tililix-toast");
        style.set(toast_css(style.class(), &content.colors, content.dot));
        alert.add_css_class(style.class());
        let spoken = spoken_text(content);
        alert.update_property(&[gtk4::accessible::Property::Label(&spoken)]);
        alert.append(&main);
        alert.append(&close);

        let revealer = gtk4::Revealer::builder()
            .child(&alert)
            .transition_type(transition)
            .transition_duration(SLIDE_MS)
            .reveal_child(false)
            .build();
        let toast = Self(Rc::new(ToastInner {
            revealer,
            live: Cell::new(true),
            capped,
            remaining: Cell::new(lifetime),
            started: Cell::new(Instant::now()),
            timer: RefCell::new(None),
            spoken,
            on_finished: RefCell::new(None),
            on_removed: RefCell::new(None),
            style,
            colors: Cell::new(content.colors),
            dot: content.dot,
        }));

        // Removed once slid out (at once when there is no slide).
        let weak = Rc::downgrade(&toast.0);
        toast.0.revealer.connect_child_revealed_notify(move |r| {
            if r.reveals_child() || r.is_child_revealed() {
                return;
            }
            match weak.upgrade() {
                Some(inner) => Self(inner).remove(),
                None => detach(r),
            }
        });
        let weak = Rc::downgrade(&toast.0);
        close.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                Self(inner).dismiss();
            }
        });
        if content.target.is_none() {
            let weak = Rc::downgrade(&toast.0);
            main.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    Self(inner).dismiss();
                }
            });
        }
        let motion = gtk4::EventControllerMotion::new();
        let (enter, leave) = (Rc::downgrade(&toast.0), Rc::downgrade(&toast.0));
        motion.connect_enter(move |_, _, _| {
            if let Some(inner) = enter.upgrade() {
                Self(inner).pause();
            }
        });
        motion.connect_leave(move |_| {
            if let Some(inner) = leave.upgrade() {
                Self(inner).resume();
            }
        });
        alert.add_controller(motion);
        toast
    }

    fn widget(&self) -> &gtk4::Revealer {
        &self.0.revealer
    }

    /// Puts a flat `label` button between the text and the close button. A click dismisses
    /// the toast, then runs `on_click` once. `label` is plain text.
    pub(crate) fn add_action(&self, label: &str, on_click: impl FnOnce() + 'static) {
        let Some(alert) = self.0.revealer.child().and_downcast::<gtk4::Box>() else {
            return;
        };
        let action = gtk4::Button::with_label(label);
        action.set_valign(gtk4::Align::Center);
        action.set_focus_on_click(false);
        action.add_css_class("flat");
        action.add_css_class("tililix-toast-action");
        let on_click = RefCell::new(Some(on_click));
        let weak = Rc::downgrade(&self.0);
        action.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                Self(inner).dismiss();
            }
            if let Some(f) = on_click.take() {
                f();
            }
        });
        alert.insert_child_after(&action, alert.first_child().as_ref());
    }

    /// Repaints the toast in `colors`, keeping its origin dot. A no-op when
    /// they are unchanged.
    pub(crate) fn set_colors(&self, colors: ToastColors) {
        self.0.colors.set(colors);
        let css = toast_css(self.0.style.class(), &colors, self.0.dot);
        self.0.style.set(css);
    }

    #[cfg(test)]
    pub(crate) fn colors(&self) -> ToastColors {
        self.0.colors.get()
    }

    /// The window the toast is shown in; `None` once it left the screen.
    pub(crate) fn host_window(&self) -> Option<crate::window::Window> {
        self.0
            .revealer
            .root()?
            .upcast::<gtk4::Widget>()
            .downcast()
            .ok()
    }

    /// Slides the toast in, announces it and starts its countdown. The
    /// alert role alone is not read by every screen reader.
    fn reveal(&self) {
        self.0.revealer.set_reveal_child(true);
        if let Some(alert) = self.0.revealer.child() {
            alert.announce(&self.0.spoken, gtk4::AccessibleAnnouncementPriority::Medium);
        }
        self.resume();
    }

    /// Runs `f` once the toast is dismissed, however it goes. Replaces an
    /// earlier `f`.
    pub(crate) fn connect_finished(&self, f: impl FnOnce(&ToastWidget) + 'static) {
        *self.0.on_finished.borrow_mut() = Some(Box::new(f));
    }

    /// Whether `self` and `other` are the same toast.
    pub(crate) fn is(&self, other: &ToastWidget) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// Whether the toast is still up (not closed, timed out, pushed out or
    /// withdrawn).
    pub(crate) fn is_live(&self) -> bool {
        self.0.live.get()
    }

    /// Slides the toast out and removes it. Idempotent. The pane's marks
    /// are not touched.
    pub(crate) fn dismiss(&self) {
        if !self.0.live.replace(false) {
            return;
        }
        if let Some(id) = self.0.timer.take() {
            id.remove();
        }
        let revealer = &self.0.revealer;
        revealer.set_reveal_child(false);
        if !revealer.is_child_revealed() {
            self.remove();
        }
        let finished = self.0.on_finished.take();
        if let Some(f) = finished {
            f(self);
        }
    }

    /// Takes the toast out of its stack and tells its layer. Idempotent.
    fn remove(&self) {
        detach(&self.0.revealer);
        let removed = self.0.on_removed.take();
        if let Some(f) = removed {
            f(self);
        }
    }

    /// Restarts the countdown with what is left of the lifetime.
    fn resume(&self) {
        if !self.is_live() || self.0.timer.borrow().is_some() {
            return;
        }
        self.0.started.set(Instant::now());
        let weak = Rc::downgrade(&self.0);
        let id = glib::timeout_add_local_once(self.0.remaining.get(), move || {
            if let Some(inner) = weak.upgrade() {
                // Fired: forget the id so nothing removes a finished source.
                inner.timer.take();
                Self(inner).dismiss();
            }
        });
        *self.0.timer.borrow_mut() = Some(id);
    }

    /// Stops the countdown, keeping what is left.
    fn pause(&self) {
        let Some(id) = self.0.timer.take() else {
            return;
        };
        id.remove();
        let left = self
            .0
            .remaining
            .get()
            .saturating_sub(self.0.started.get().elapsed());
        self.0.remaining.set(left);
    }
}

#[cfg(test)]
impl ToastWidget {
    /// The alert box: the main button, then the close button.
    pub(crate) fn alert(&self) -> gtk4::Widget {
        self.0.revealer.child().expect("built with a child")
    }

    pub(crate) fn main_button(&self) -> gtk4::Button {
        self.alert()
            .first_child()
            .and_downcast()
            .expect("the main button")
    }

    pub(crate) fn close_button(&self) -> gtk4::Button {
        self.alert()
            .last_child()
            .and_downcast()
            .expect("the close button")
    }

    /// What the toast announces.
    pub(crate) fn spoken(&self) -> &str {
        &self.0.spoken
    }

    /// The lines shown, top to bottom.
    pub(crate) fn texts(&self) -> Vec<String> {
        fn collect(widget: &gtk4::Widget, out: &mut Vec<String>) {
            let mut child = widget.first_child();
            while let Some(c) = child {
                match c.downcast_ref::<gtk4::Label>() {
                    Some(label) => out.push(label.text().to_string()),
                    None => collect(&c, out),
                }
                child = c.next_sibling();
            }
        }
        let mut out = Vec::new();
        if let Some(text) = self.main_button().child() {
            collect(&text, &mut out);
        }
        out
    }

    /// The origin line's context dot, when it has one.
    pub(crate) fn has_dot(&self) -> bool {
        fn find(widget: &gtk4::Widget) -> bool {
            widget.has_css_class("tililix-toast-dot")
                || std::iter::successors(widget.first_child(), |c| c.next_sibling())
                    .any(|c| find(&c))
        }
        find(&self.alert())
    }

    /// The origin label, for its classes.
    pub(crate) fn origin_label(&self) -> Option<gtk4::Label> {
        fn find(widget: &gtk4::Widget) -> Option<gtk4::Label> {
            if widget.has_css_class("tililix-toast-origin") {
                return widget.clone().downcast().ok();
            }
            std::iter::successors(widget.first_child(), |c| c.next_sibling()).find_map(|c| find(&c))
        }
        find(&self.alert())
    }

    /// Moves the pointer onto (`true`) or off the toast.
    pub(crate) fn hover(&self, inside: bool) {
        let controllers = self.alert().observe_controllers();
        let motion = (0..controllers.n_items())
            .filter_map(|i| controllers.item(i))
            .find_map(|c| c.downcast::<gtk4::EventControllerMotion>().ok())
            .expect("a motion controller");
        if inside {
            motion.emit_by_name::<()>("enter", &[&1.0f64, &1.0f64]);
        } else {
            motion.emit_by_name::<()>("leave", &[]);
        }
    }
}

/// A window's toasts: one stack per position over the window's content.
#[derive(Clone)]
pub(crate) struct ToastLayer(Rc<LayerInner>);

struct LayerInner {
    overlay: gtk4::Overlay,
    /// Created on first use.
    stacks: RefCell<Vec<(ToastPosition, gtk4::Box)>>,
    /// Every toast shown here that has not left its stack yet, oldest
    /// first. One that slides out stays until it is gone, its colours too.
    toasts: RefCell<Vec<ToastWidget>>,
    /// Height of the header bar the top stacks stay below.
    top_inset: Cell<i32>,
}

impl ToastLayer {
    /// Lays toasts over `content`. Top stacks stay below `toolbar`'s top
    /// bars and follow their height.
    pub(crate) fn new(content: &impl IsA<gtk4::Widget>, toolbar: &adw::ToolbarView) -> Self {
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(content));
        let layer = Self(Rc::new(LayerInner {
            overlay,
            stacks: RefCell::default(),
            toasts: RefCell::default(),
            top_inset: Cell::new(toolbar.top_bar_height()),
        }));
        let weak = Rc::downgrade(&layer.0);
        toolbar.connect_top_bar_height_notify(move |t| {
            if let Some(inner) = weak.upgrade() {
                Self(inner).set_top_inset(t.top_bar_height());
            }
        });
        layer
    }

    /// The widget to install as the window's content.
    pub(crate) fn widget(&self) -> &gtk4::Overlay {
        &self.0.overlay
    }

    /// Shows a toast at `position`, newest nearest the edge. The oldest
    /// capped toasts in this window go first, so at most [`MAX_TOASTS`] of
    /// them stay up.
    pub(crate) fn show(&self, content: &ToastContent<'_>, position: ToastPosition) -> ToastWidget {
        let evicted: Vec<ToastWidget> = {
            let toasts = self.0.toasts.borrow();
            let live: Vec<&ToastWidget> = toasts
                .iter()
                .filter(|t| t.is_live() && t.0.capped)
                .collect();
            let excess = (live.len() + 1).saturating_sub(MAX_TOASTS);
            live[..excess].iter().map(|t| (*t).clone()).collect()
        };
        for old in &evicted {
            old.dismiss();
        }
        self.add(content, position, lifetime(), true)
    }

    /// Shows a confirmation toast at `position` for [`CONFIRMATION_LIFETIME`],
    /// outside [`MAX_TOASTS`]: it pushes nothing out and nothing pushes it
    /// out. Callers keep their own count of these (the copy toast is one per
    /// application), so a window shows at most one beyond the cap.
    pub(crate) fn show_confirmation(
        &self,
        content: &ToastContent<'_>,
        position: ToastPosition,
    ) -> ToastWidget {
        self.add(content, position, CONFIRMATION_LIFETIME, false)
    }

    /// Builds the toast, puts it in its stack and reveals it.
    fn add(
        &self,
        content: &ToastContent<'_>,
        position: ToastPosition,
        lifetime: Duration,
        capped: bool,
    ) -> ToastWidget {
        let toast = ToastWidget::new(
            content,
            transition(position, animations_enabled()),
            lifetime,
            capped,
        );
        let weak = Rc::downgrade(&self.0);
        *toast.0.on_removed.borrow_mut() = Some(Box::new(move |gone: &ToastWidget| {
            if let Some(inner) = weak.upgrade() {
                inner.toasts.borrow_mut().retain(|t| !t.is(gone));
            }
        }));
        let stack = self.stack(position);
        if position.at_top() {
            stack.prepend(toast.widget());
        } else {
            stack.append(toast.widget());
        }
        self.0.toasts.borrow_mut().push(toast.clone());
        toast.reveal();
        toast
    }

    /// The stack for `position`, created on first use.
    fn stack(&self, position: ToastPosition) -> gtk4::Box {
        if let Some((_, stack)) = self.0.stacks.borrow().iter().find(|(p, _)| *p == position) {
            return stack.clone();
        }
        let stack = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .halign(physical_halign(
                position.column(),
                gtk4::Widget::default_direction(),
            ))
            .valign(if position.at_top() {
                gtk4::Align::Start
            } else {
                gtk4::Align::End
            })
            .margin_start(EDGE_GAP)
            .margin_end(EDGE_GAP)
            .margin_bottom(EDGE_GAP)
            .margin_top(if position.at_top() {
                self.0.top_inset.get() + EDGE_GAP
            } else {
                EDGE_GAP
            })
            .build();
        self.0.overlay.add_overlay(&stack);
        self.0.stacks.borrow_mut().push((position, stack.clone()));
        stack
    }

    fn set_top_inset(&self, inset: i32) {
        self.0.top_inset.set(inset);
        let top: Vec<gtk4::Box> = self
            .0
            .stacks
            .borrow()
            .iter()
            .filter(|(p, _)| p.at_top())
            .map(|(_, s)| s.clone())
            .collect();
        for stack in top {
            stack.set_margin_top(inset + EDGE_GAP);
        }
    }
}

#[cfg(test)]
impl ToastLayer {
    pub(crate) fn stack_at(&self, position: ToastPosition) -> Option<gtk4::Box> {
        self.0
            .stacks
            .borrow()
            .iter()
            .find(|(p, _)| *p == position)
            .map(|(_, s)| s.clone())
    }

    pub(crate) fn live(&self) -> Vec<ToastWidget> {
        self.0
            .toasts
            .borrow()
            .iter()
            .filter(|t| t.is_live())
            .cloned()
            .collect()
    }
}

/// The stack's horizontal alignment for `column`, a screen side: GTK mirrors
/// Start/End in right-to-left layouts, so Left/Right swap there to stay put.
pub(crate) fn physical_halign(column: Column, direction: gtk4::TextDirection) -> gtk4::Align {
    let rtl = direction == gtk4::TextDirection::Rtl;
    match column {
        Column::Center => gtk4::Align::Center,
        Column::Left if rtl => gtk4::Align::End,
        Column::Left => gtk4::Align::Start,
        Column::Right if rtl => gtk4::Align::Start,
        Column::Right => gtk4::Align::End,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_columns_are_screen_sides_in_both_directions() {
        use gtk4::{Align, TextDirection};
        assert_eq!(
            physical_halign(Column::Left, TextDirection::Ltr),
            Align::Start
        );
        assert_eq!(
            physical_halign(Column::Right, TextDirection::Ltr),
            Align::End
        );
        assert_eq!(
            physical_halign(Column::Left, TextDirection::Rtl),
            Align::End
        );
        assert_eq!(
            physical_halign(Column::Right, TextDirection::Rtl),
            Align::Start
        );
        assert_eq!(
            physical_halign(Column::Center, TextDirection::Rtl),
            Align::Center
        );
        assert_eq!(
            physical_halign(Column::Left, TextDirection::None),
            Align::Start
        );
    }

    #[test]
    fn toasts_slide_from_their_edge_unless_animations_are_off() {
        use gtk4::RevealerTransitionType as T;
        for p in ToastPosition::ALL {
            let slide = if p.at_top() { T::SlideDown } else { T::SlideUp };
            assert_eq!(transition(p, true), slide, "{p:?}");
            assert_eq!(transition(p, false), T::None, "{p:?}");
        }
    }

    use crate::presenter::test_support::pump_until;

    /// Safety net for condition waits; only reached when a test fails.
    const WAIT: Duration = Duration::from_secs(10);

    /// A presented window whose whole content is a toast layer. Animations
    /// are off, so removal is immediate and the test is deterministic.
    fn shown_layer() -> (gtk4::Window, ToastLayer) {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        if let Some(settings) = gtk4::Settings::default() {
            settings.set_gtk_enable_animations(false);
        }
        let toolbar = adw::ToolbarView::new();
        let layer = ToastLayer::new(&toolbar, &toolbar);
        let window = gtk4::Window::new();
        window.set_child(Some(layer.widget()));
        window.present();
        assert!(pump_until(WAIT, || window.is_mapped()), "never mapped");
        (window, layer)
    }

    const COLORS: ToastColors = ToastColors {
        background: (20, 20, 30),
        foreground: (220, 220, 220),
        dark: true,
        accent: (0, 200, 0),
    };

    #[test]
    fn a_toast_wears_the_tab_tint_of_its_scheme() {
        let dark = toast_css("tililix-toast-9", &COLORS, Some((200, 0, 100)));
        assert!(dark.contains(".tililix-toast.tililix-toast-9 {"));
        assert!(dark.contains("background-color: color-mix(in srgb, rgb(20,20,30), white 4%)"));
        assert!(dark.contains("border: 1px solid color-mix(in srgb, rgb(20,20,30), white 25%)"));
        assert!(dark.contains("color: rgb(220,220,220)"));
        assert!(dark.contains("--accent-color: rgb(0,200,0)"));
        assert!(dark.contains(".tililix-toast.tililix-toast-9:hover"));
        assert!(
            dark.contains(".tililix-toast-9 .tililix-toast-dot { background-color: rgb(200,0,100)")
        );
        let light = toast_css(
            "tililix-toast-9",
            &ToastColors {
                dark: false,
                ..COLORS
            },
            None,
        );
        assert!(light.contains("black 4%"), "darker on a light scheme");
        assert!(!light.contains("tililix-toast-dot"));
    }

    #[test]
    fn hover_and_press_belong_to_the_whole_toast() {
        assert!(TOAST_CSS.contains("button.tililix-toast-main:hover"));
        let main_rule = &TOAST_CSS[TOAST_CSS.find(".tililix-toast > button").expect("rule")..];
        assert!(
            main_rule.contains("background: none"),
            "the button stays flat"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_toast_stylesheets_parse"]
    fn the_toast_stylesheets_parse() {
        crate::test_display::init_test_display();
        let errors = Rc::new(RefCell::new(Vec::new()));
        let provider = gtk4::CssProvider::new();
        let seen = Rc::clone(&errors);
        provider.connect_parsing_error(move |_, section, error| {
            seen.borrow_mut()
                .push(format!("{}: {error}", section.to_str()));
        });
        provider.load_from_string(&format!(
            "{TOAST_CSS}{}",
            toast_css("tililix-toast-1", &COLORS, Some((1, 2, 3)))
        ));
        assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
    }

    fn content(title: &str) -> ToastContent<'_> {
        ToastContent {
            origin: "build",
            dot: None,
            colors: COLORS,
            title,
            body: "",
            target: Some("nonce:pane"),
        }
    }

    fn children(stack: &gtk4::Box) -> usize {
        let mut n = 0;
        let mut child = stack.first_child();
        while let Some(c) = child {
            n += 1;
            child = c.next_sibling();
        }
        n
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh toasts_stack_newest_nearest_the_edge_and_drop_the_oldest"]
    fn toasts_stack_newest_nearest_the_edge_and_drop_the_oldest() {
        let (_window, layer) = shown_layer();
        let top: Vec<ToastWidget> = (1..=4)
            .map(|n| layer.show(&content(&format!("t{n}")), ToastPosition::TopRight))
            .collect();
        assert!(
            pump_until(WAIT, || !top[0].is_live()
                && layer
                    .stack_at(ToastPosition::TopRight)
                    .is_some_and(|s| children(&s) == MAX_TOASTS)),
            "the oldest toast was never pushed out"
        );
        assert!(!top[0].is_live(), "a fourth toast pushes out the oldest");
        assert_eq!(layer.live().len(), MAX_TOASTS);
        let stack = layer
            .stack_at(ToastPosition::TopRight)
            .expect("a top-right stack");
        assert_eq!(
            children(&stack),
            MAX_TOASTS,
            "the pushed-out one is removed"
        );
        let nearest = stack.first_child().expect("a toast");
        assert!(
            top[3].alert().is_ancestor(&nearest),
            "newest at the top edge"
        );

        let low: Vec<ToastWidget> = (1..=2)
            .map(|n| layer.show(&content(&format!("b{n}")), ToastPosition::BottomLeft))
            .collect();
        assert!(
            pump_until(WAIT, || !top[1].is_live() && !top[2].is_live()),
            "the cap never pushed out the older toasts"
        );
        let bottom = layer
            .stack_at(ToastPosition::BottomLeft)
            .expect("a bottom stack");
        assert_eq!(bottom.halign(), gtk4::Align::Start, "on the left");
        let nearest = bottom.last_child().expect("a toast");
        assert!(
            low[1].alert().is_ancestor(&nearest),
            "newest at the bottom edge"
        );
        assert_eq!(
            layer.live().len(),
            MAX_TOASTS,
            "the cap spans every position"
        );
        assert!(!top[1].is_live() && !top[2].is_live());
        assert!(top[3].is_live());
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_finished_toast_leaves_its_layer"]
    fn a_finished_toast_leaves_its_layer() {
        let (_window, layer) = shown_layer();
        let toast = layer.show(&content("t"), ToastPosition::TopRight);
        let inner = Rc::downgrade(&toast.0);
        toast.dismiss();
        drop(toast);
        assert!(
            pump_until(WAIT, || layer.0.toasts.borrow().is_empty()),
            "never pruned"
        );
        assert!(layer.0.toasts.borrow().is_empty(), "pruned when removed");
        assert!(
            inner.upgrade().is_none(),
            "nothing keeps the toast, nor its colour rules"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hovered_toast_stays_until_the_pointer_leaves"]
    fn a_hovered_toast_stays_until_the_pointer_leaves() {
        let (_window, layer) = shown_layer();
        set_lifetime_for_test(Duration::from_millis(300));
        let toast = layer.show(&content("t"), ToastPosition::TopCenter);
        assert!(toast.0.timer.borrow().is_some(), "the countdown runs");
        // Hover pauses the countdown by removing its timer: checked on the
        // timer itself, since no wait can show a timer that never fires.
        toast.hover(true);
        assert!(toast.0.timer.borrow().is_none(), "hovering stops the timer");
        assert!(toast.is_live(), "hovering pauses the countdown");
        toast.hover(false);
        assert!(toast.0.timer.borrow().is_some(), "leaving restarts it");
        assert!(
            pump_until(WAIT, || !toast.is_live()),
            "it never resumed after the pointer left"
        );
        assert!(!toast.is_live(), "it resumes when the pointer leaves");
        let unhovered = layer.show(&content("u"), ToastPosition::TopCenter);
        assert!(
            pump_until(WAIT, || !unhovered.is_live()),
            "an unhovered toast never left"
        );
        assert!(!unhovered.is_live(), "an unhovered toast leaves on its own");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_toast_is_plain_text_announced_as_an_alert"]
    fn a_toast_is_plain_text_announced_as_an_alert() {
        let (_window, layer) = shown_layer();
        let toast = layer.show(
            &ToastContent {
                origin: "<b>tab</b> · pane 2",
                dot: Some((200, 0, 100)),
                colors: COLORS,
                title: "&amp; <i>done</i>",
                body: "first\nsecond",
                target: Some("nonce:pane"),
            },
            ToastPosition::TopRight,
        );
        assert_eq!(
            toast.texts(),
            ["<b>tab</b> · pane 2", "&amp; <i>done</i>", "first"]
        );
        assert!(toast.has_dot(), "the context dot leads the origin");
        let origin = toast.origin_label().expect("an origin line");
        assert!(origin.has_css_class("dim-label"), "dimmer than the title");
        assert_eq!(toast.alert().accessible_role(), gtk4::AccessibleRole::Alert);
        assert_eq!(
            toast.spoken(),
            "<b>tab</b> · pane 2: &amp; <i>done</i>: first",
            "announced as the plain text shown"
        );
        let main = toast.main_button();
        assert_eq!(main.action_name().as_deref(), Some("app.focus-pane"));
        assert_eq!(
            main.action_target_value()
                .and_then(|v| v.str().map(str::to_owned))
                .as_deref(),
            Some("nonce:pane")
        );
        toast.close_button().emit_clicked();
        assert!(!toast.is_live());
        assert!(
            toast.alert().parent().and_then(|r| r.parent()).is_none(),
            "removed at once when animations are off"
        );
    }
}
