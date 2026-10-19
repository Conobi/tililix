//! Bidi isolation of user data (profile, tab, file, application names, URLs)
//! inside translated sentences. Only a right-to-left UI needs it; English and
//! left-to-right output stay byte-identical, so AT-SPI names do not change.

use tililix_i18n::{isolate, Lang};

/// `value` between FSI and PDI when the UI is right-to-left, as is otherwise.
pub(crate) fn user_text(value: &str) -> String {
    user_text_in(Lang::Ui, value)
}

/// As [`user_text`] for a message rendered in `lang`: `Lang::English` never
/// isolates, so `message(Lang::English)` stays independent of GTK state.
/// Before GTK is initialised (unit tests, CLI) the direction is taken as LTR.
pub(crate) fn user_text_in(lang: Lang, value: &str) -> String {
    let rtl = lang == Lang::Ui
        && gtk4::is_initialized_main_thread()
        && gtk4::Widget::default_direction() == gtk4::TextDirection::Rtl;
    if rtl {
        isolate(value)
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_never_isolated() {
        assert_eq!(user_text_in(Lang::English, "work"), "work");
    }

    #[test]
    fn without_gtk_the_direction_is_left_to_right() {
        // Plain `cargo test` never initialises GTK: no isolation, no panic.
        assert_eq!(user_text("work"), "work");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh right_to_left_ui_isolates_user_data"]
    fn right_to_left_ui_isolates_user_data() {
        crate::test_display::init_test_display();
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Rtl);
        assert_eq!(user_text("work"), "\u{2068}work\u{2069}");
        assert_eq!(user_text_in(Lang::English, "work"), "work");
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Ltr);
    }
}
