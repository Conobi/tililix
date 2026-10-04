//! The X11 urgency hint, so that the taskbar marks a window that posted a
//! desktop notification until it is activated. GTK4 has no portable
//! equivalent; on Wayland this does nothing.

use gtk4::prelude::*;

/// Sets the hint on `window` unless it is already active.
pub(crate) fn mark(window: &crate::window::Window) {
    if !window.is_active() {
        set(window, true);
    }
}

/// Clears the hint. Runs every time a window becomes active.
pub(crate) fn clear(window: &crate::window::Window) {
    set(window, false);
}

#[cfg(feature = "x11")]
fn set(window: &crate::window::Window, urgent: bool) {
    let Some(surface) = window.upcast_ref::<gtk4::Window>().surface() else {
        return;
    };
    if let Some(x11) = surface.downcast_ref::<gdk4_x11::X11Surface>() {
        // Deprecated with the whole X11 backend since GTK 4.18, and still the
        // only way to set the hint.
        #[allow(deprecated)]
        x11.set_urgency_hint(urgent);
    }
}

#[cfg(not(feature = "x11"))]
fn set(_window: &crate::window::Window, _urgent: bool) {}

#[cfg(all(test, feature = "x11"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh x11_windows_take_the_urgency_hint"]
    fn x11_windows_take_the_urgency_hint() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let app = crate::application::Application::default();
        let window = crate::window::Window::new_empty(&app);
        window.present();
        let ctx = glib::MainContext::default();
        for _ in 0..100 {
            ctx.iteration(false);
        }
        let surface = window
            .upcast_ref::<gtk4::Window>()
            .surface()
            .expect("a presented window has a surface");
        assert!(
            surface.downcast_ref::<gdk4_x11::X11Surface>().is_some(),
            "gtk-test.sh runs GDK on X11"
        );
        mark(&window);
        clear(&window);
    }
}
