//! Terminal drawing surface widget.
//!
//! A custom [`gtk4::Widget`] subclass that uses a [`gtk4::DrawingArea`] as its
//! inner rendering surface. Currently a stub that paints a Catppuccin Mocha
//! base colour (`#1e1e2e`) and installs event controllers for keyboard, scroll,
//! click, and mouse-motion input.

mod imp {
    use std::cell::RefCell;

    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    /// Inner implementation for [`super::TerminalWidget`].
    #[derive(Default)]
    pub struct TerminalWidget {
        /// The inner drawing surface. Created during `constructed` and
        /// unparented during `dispose`.
        drawing_area: RefCell<Option<gtk4::DrawingArea>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TerminalWidget {
        const NAME: &'static str = "TililixTerminalWidget";
        type Type = super::TerminalWidget;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for TerminalWidget {
        fn constructed(&self) {
            self.parent_constructed();

            let widget = self.obj();

            // Create the inner DrawingArea that fills this widget.
            let da = gtk4::DrawingArea::new();
            da.set_hexpand(true);
            da.set_vexpand(true);
            da.set_parent(&*widget);

            // Draw function: fill with Catppuccin Mocha base (#1e1e2e).
            da.set_draw_func(|_da, cr, width, height| {
                // #1e1e2e -> RGB (30, 30, 46) -> normalised
                cr.set_source_rgb(30.0 / 255.0, 30.0 / 255.0, 46.0 / 255.0);
                cr.rectangle(0.0, 0.0, f64::from(width), f64::from(height));
                // fill() can only fail if the cairo surface is in an error state,
                // which should not happen under normal GTK rendering.
                if let Err(e) = cr.fill() {
                    log::warn!("cairo fill failed: {e}");
                }
            });

            *self.drawing_area.borrow_mut() = Some(da);

            // Make this widget focusable so it can receive keyboard events.
            widget.set_focusable(true);
            widget.set_hexpand(true);
            widget.set_vexpand(true);

            self.setup_event_controllers();
        }

        fn dispose(&self) {
            if let Some(da) = self.drawing_area.borrow_mut().take() {
                da.unparent();
            }
        }
    }

    impl WidgetImpl for TerminalWidget {}

    impl TerminalWidget {
        /// Attaches event controllers for keyboard, scroll, click, and motion.
        fn setup_event_controllers(&self) {
            let widget = self.obj();

            // --- Keyboard input ---
            let key_controller = gtk4::EventControllerKey::new();
            key_controller.connect_key_pressed(|_ctrl, _keyval, _keycode, _state| {
                log::trace!("key pressed");
                glib::Propagation::Proceed
            });
            widget.add_controller(key_controller);

            // --- Scroll (vertical only) ---
            let scroll_controller =
                gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
            scroll_controller.connect_scroll(|_ctrl, _dx, _dy| {
                log::trace!("scroll event");
                glib::Propagation::Proceed
            });
            widget.add_controller(scroll_controller);

            // --- Mouse click (grab focus on press) ---
            let click_gesture = gtk4::GestureClick::new();
            let widget_ref = widget.clone();
            click_gesture.connect_pressed(move |_gesture, _n_press, _x, _y| {
                log::trace!("click event — grabbing focus");
                widget_ref.grab_focus();
            });
            widget.add_controller(click_gesture);

            // --- Mouse motion (hover tracking) ---
            let motion_controller = gtk4::EventControllerMotion::new();
            motion_controller.connect_motion(|_ctrl, _x, _y| {
                log::trace!("motion event");
            });
            widget.add_controller(motion_controller);
        }
    }
}

use glib::Object;

glib::wrapper! {
    /// Terminal drawing surface widget.
    ///
    /// A focusable custom widget backed by a [`gtk4::DrawingArea`].
    /// Installs event controllers for keyboard, scroll, click, and
    /// mouse-motion input. Currently renders a solid dark background
    /// as a placeholder for the full terminal renderer.
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk4::Widget;
}

impl TerminalWidget {
    /// Creates a new terminal widget with a DrawingArea surface.
    pub fn new() -> Self {
        Object::builder().build()
    }
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self::new()
    }
}
