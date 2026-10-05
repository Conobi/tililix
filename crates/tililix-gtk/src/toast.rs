//! In-window notification toasts.
//!
//! Each window owns a [`ToastLayer`]: one stack per [`ToastPosition`], laid
//! over the window's whole content, the tab overview included. A toast shows
//! plain text only, activates `app.focus-pane` when clicked, and leaves on
//! its own after [`TOAST_LIFETIME`] unless the pointer rests on it. Which
//! toasts exist (one per pane across the application) is decided in
//! `crate::notifications`; this module only shows and removes them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use libadwaita as adw;
use tililix_core::notify::{Column, ToastPosition};

/// How long a toast stays while the pointer is not on it.
pub(crate) const TOAST_LIFETIME: Duration = Duration::from_secs(5);
/// Toasts one window shows at once, every position together. A newer one
/// pushes out the oldest.
pub(crate) const MAX_TOASTS: usize = 3;
/// Space between a stack and the window edges, below the header bar at the top.
const EDGE_GAP: i32 = 12;
/// Duration of the slide in and out.
const SLIDE_MS: u32 = 200;
/// Characters after which a toast line is ellipsised.
const LINE_CHARS: i32 = 48;

/// Toast styling. The stacks themselves draw nothing.
pub(crate) const TOAST_CSS: &str = "\
.tililix-toast { \
    background-color: var(--popover-bg-color); \
    color: var(--popover-fg-color); \
    border-radius: 12px; \
    padding: 3px; \
    margin: 6px; \
    box-shadow: 0 1px 3px 1px alpha(black, 0.12), 0 2px 10px 2px alpha(black, 0.18); \
} \
.tililix-toast > button.tililix-toast-main { \
    padding: 6px 10px; \
    border-radius: 9px; \
    min-width: 260px; \
}";

/// What one toast shows. Every string is already sanitised plain text.
pub(crate) struct ToastContent<'a> {
    pub label: &'a str,
    pub title: &'a str,
    /// Only its first line is shown.
    pub body: &'a str,
    /// The `app.focus-pane` parameter.
    pub target: &'a str,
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

/// What a screen reader says for `content`: the lines shown, in order.
fn spoken_text(content: &ToastContent<'_>) -> String {
    let first_body_line = content.body.lines().next().unwrap_or_default();
    [content.label, content.title, first_body_line]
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

/// See [`ToastWidget::connect_finished`].
type OnFinished = Box<dyn FnOnce(&ToastWidget)>;

/// One toast. Clones share it. Once dismissed it never comes back.
#[derive(Clone)]
pub(crate) struct ToastWidget(Rc<ToastInner>);

struct ToastInner {
    revealer: gtk4::Revealer,
    live: Cell<bool>,
    /// Lifetime left when the countdown last stopped.
    remaining: Cell<Duration>,
    /// When the running countdown started.
    started: Cell<Instant>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Announced when the toast slides in.
    spoken: String,
    /// Run once, when the toast is dismissed.
    on_finished: RefCell<Option<OnFinished>>,
}

impl ToastWidget {
    /// Builds a hidden toast; [`Self::reveal`] shows it and starts its clock.
    ///
    /// The main button covers everything but the close button, so a click
    /// anywhere else on the toast activates `app.focus-pane`.
    fn new(content: &ToastContent<'_>, transition: gtk4::RevealerTransitionType) -> Self {
        let text = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        let first_body_line = content.body.lines().next().unwrap_or_default();
        for (line, class) in [
            (content.label, "dim-label"),
            (content.title, "heading"),
            (first_body_line, "body"),
        ] {
            if !line.is_empty() {
                text.append(&plain_label(line, class));
            }
        }

        let main = gtk4::Button::new();
        main.set_child(Some(&text));
        main.set_hexpand(true);
        main.set_focus_on_click(false);
        main.add_css_class("flat");
        main.add_css_class("tililix-toast-main");
        main.set_action_name(Some("app.focus-pane"));
        main.set_action_target_value(Some(&content.target.to_variant()));

        let close = gtk4::Button::from_icon_name("window-close-symbolic");
        close.set_valign(gtk4::Align::Center);
        close.set_focus_on_click(false);
        close.set_tooltip_text(Some("Dismiss"));
        close.update_property(&[gtk4::accessible::Property::Label("Dismiss")]);
        close.add_css_class("flat");
        close.add_css_class("circular");

        let alert = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .accessible_role(gtk4::AccessibleRole::Alert)
            .build();
        alert.add_css_class("tililix-toast");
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
        // Removed once slid out (at once when there is no slide).
        revealer.connect_child_revealed_notify(|r| {
            if !r.reveals_child() && !r.is_child_revealed() {
                detach(r);
            }
        });

        let toast = Self(Rc::new(ToastInner {
            revealer,
            live: Cell::new(true),
            remaining: Cell::new(lifetime()),
            started: Cell::new(Instant::now()),
            timer: RefCell::new(None),
            spoken,
            on_finished: RefCell::new(None),
        }));

        let weak = Rc::downgrade(&toast.0);
        close.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                Self(inner).dismiss();
            }
        });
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
            detach(revealer);
        }
        let finished = self.0.on_finished.take();
        if let Some(f) = finished {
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
        let mut out = Vec::new();
        let mut child = self.main_button().child().and_then(|b| b.first_child());
        while let Some(widget) = child {
            if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
                out.push(label.text().to_string());
            }
            child = widget.next_sibling();
        }
        out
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
    /// Every toast shown here that may still be live, oldest first.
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
    /// toasts in this window go first, so at most [`MAX_TOASTS`] stay up.
    pub(crate) fn show(&self, content: &ToastContent<'_>, position: ToastPosition) -> ToastWidget {
        let evicted: Vec<ToastWidget> = {
            let mut toasts = self.0.toasts.borrow_mut();
            toasts.retain(ToastWidget::is_live);
            let excess = (toasts.len() + 1).saturating_sub(MAX_TOASTS);
            toasts.drain(..excess).collect()
        };
        for old in &evicted {
            old.dismiss();
        }
        let toast = ToastWidget::new(content, transition(position, animations_enabled()));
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
            .halign(match position.column() {
                Column::Left => gtk4::Align::Start,
                Column::Center => gtk4::Align::Center,
                Column::Right => gtk4::Align::End,
            })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_slide_from_their_edge_unless_animations_are_off() {
        use gtk4::RevealerTransitionType as T;
        assert_eq!(transition(ToastPosition::TopRight, true), T::SlideDown);
        assert_eq!(transition(ToastPosition::TopCenter, true), T::SlideDown);
        assert_eq!(transition(ToastPosition::BottomCenter, true), T::SlideUp);
        for p in ToastPosition::ALL {
            assert_eq!(transition(p, false), T::None, "{p:?}");
        }
    }

    /// Runs the default main context for about `ms` milliseconds.
    fn pump(ms: u64) {
        let ctx = glib::MainContext::default();
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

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
        pump(100);
        (window, layer)
    }

    fn content(title: &str) -> ToastContent<'_> {
        ToastContent {
            label: "build",
            title,
            body: "",
            target: "nonce:pane",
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
        pump(50);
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
            .map(|n| layer.show(&content(&format!("b{n}")), ToastPosition::BottomCenter))
            .collect();
        pump(50);
        let bottom = layer
            .stack_at(ToastPosition::BottomCenter)
            .expect("a bottom stack");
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
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_hovered_toast_stays_until_the_pointer_leaves"]
    fn a_hovered_toast_stays_until_the_pointer_leaves() {
        let (_window, layer) = shown_layer();
        set_lifetime_for_test(Duration::from_millis(300));
        let toast = layer.show(&content("t"), ToastPosition::TopCenter);
        pump(100);
        toast.hover(true);
        pump(600);
        assert!(toast.is_live(), "hovering pauses the countdown");
        toast.hover(false);
        pump(600);
        assert!(!toast.is_live(), "it resumes when the pointer leaves");
        let unhovered = layer.show(&content("u"), ToastPosition::TopCenter);
        pump(600);
        assert!(!unhovered.is_live(), "an unhovered toast leaves on its own");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_toast_is_plain_text_announced_as_an_alert"]
    fn a_toast_is_plain_text_announced_as_an_alert() {
        let (_window, layer) = shown_layer();
        let toast = layer.show(
            &ToastContent {
                label: "<b>tab</b>",
                title: "&amp; <i>done</i>",
                body: "first\nsecond",
                target: "nonce:pane",
            },
            ToastPosition::TopRight,
        );
        assert_eq!(toast.texts(), ["<b>tab</b>", "&amp; <i>done</i>", "first"]);
        assert_eq!(toast.alert().accessible_role(), gtk4::AccessibleRole::Alert);
        assert_eq!(
            toast.spoken(),
            "<b>tab</b>: &amp; <i>done</i>: first",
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
