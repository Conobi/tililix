//! The find card's busy indicator: an `AdwSpinner` that owns its tooltip and
//! accessible label. It gives the share of the history searched in words, not
//! as a drawing: the spinner itself never fills.

use gtk4::prelude::*;
use tililix_i18n::{gettext, gettext_f};

/// Width and height of the spinner, logical px.
pub(crate) const SIZE: i32 = 16;

/// A [`SIZE`] px `AdwSpinner` named for assistive technology; derefs to it.
#[derive(Clone)]
pub(crate) struct SearchSpinner {
    spinner: libadwaita::Spinner,
}

impl std::ops::Deref for SearchSpinner {
    type Target = libadwaita::Spinner;

    fn deref(&self) -> &libadwaita::Spinner {
        &self.spinner
    }
}

impl SearchSpinner {
    /// A spinner reading "Searching the history…" until it is told a share.
    pub(crate) fn new() -> Self {
        let spinner = libadwaita::Spinner::new();
        spinner.set_size_request(SIZE, SIZE);
        spinner.set_halign(gtk4::Align::Center);
        spinner.set_valign(gtk4::Align::Center);
        let this = Self { spinner };
        this.describe(None);
        this
    }

    /// Words the tooltip and accessible label: the whole percent of the
    /// history searched, or "Searching the history…" without numbers.
    pub(crate) fn describe(&self, percent: Option<u32>) {
        let text = match percent {
            Some(percent) => gettext_f(
                // Translators: [a11y-name] Find card › Busy spinner. Read by screen readers and shown as its tooltip while the search copy is still being built. {percent}: whole percent done, e.g. `40`. Max 50 chars.
                "Searching, {percent} % of the history",
                &[("percent", &percent)],
            ),
            // Translators: [a11y-name] Find card › Busy spinner. Read by screen readers and shown as its tooltip before the first progress numbers arrive. Max 40 chars.
            None => gettext("Searching the history…"),
        };
        self.spinner
            .upcast_ref::<gtk4::Widget>()
            .update_property(&[gtk4::accessible::Property::Label(&text)]);
        self.spinner.set_tooltip_text(Some(&text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh search_spinner"]
    fn the_tooltip_and_label_carry_the_percent_or_the_plain_words() {
        crate::test_display::init_test_display();
        let spinner = SearchSpinner::new();
        assert_eq!(
            spinner.tooltip_text().as_deref(),
            Some("Searching the history…")
        );
        spinner.describe(Some(40));
        assert_eq!(
            spinner.tooltip_text().as_deref(),
            Some("Searching, 40 % of the history")
        );
        assert!(gtk4::test_accessible_has_property(
            spinner.upcast_ref::<gtk4::Widget>(),
            gtk4::AccessibleProperty::Label
        ));
        spinner.describe(None);
        assert_eq!(
            spinner.tooltip_text().as_deref(),
            Some("Searching the history…")
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh search_spinner"]
    fn the_spinner_is_sized_mapped_and_keeps_drawing_frames() {
        crate::test_display::init_test_display();
        let spinner = SearchSpinner::new();
        assert_eq!(spinner.size_request(), (SIZE, SIZE));
        let window = gtk4::Window::new();
        window.set_child(Some(&*spinner));
        window.present();
        let ctx = glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let frames = || spinner.frame_clock().map_or(0, |c| c.frame_counter());
        while !spinner.is_mapped() {
            assert!(std::time::Instant::now() < deadline, "never mapped");
            ctx.iteration(true);
        }
        // Nothing else changes: only the spinner's own animation asks for frames.
        let from = frames();
        while frames() < from + 5 {
            assert!(
                std::time::Instant::now() < deadline,
                "the spinner stopped animating"
            );
            ctx.iteration(true);
        }
        window.destroy();
    }
}
