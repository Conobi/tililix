//! User data (profile, tab, file, font, application names, URLs) made safe to
//! insert into translated sentences: cleaned, then bidi-isolated in a
//! right-to-left UI. The value is cleaned, never the sentence: translations
//! keep the ZWJ/ZWNJ and LRM/RLM/ALM their scripts need. English and
//! left-to-right output carry no isolation, so AT-SPI names do not change.

use tililix_i18n::{isolate, Lang};
use tililix_render::text::display_safe;

/// `value` without control or format characters other than joiners
/// ([`display_safe`]), between FSI and PDI when the UI is right-to-left. Show
/// the sentence it fills as plain text, never markup.
pub(crate) fn user_text(value: &str) -> String {
    user_text_in(Lang::Ui, value)
}

/// As [`user_text`] for a message rendered in `lang`: `Lang::English` is
/// cleaned but never isolated, so `message(Lang::English)` stays independent
/// of GTK state. Before GTK is initialised (unit tests, CLI) the direction is
/// taken as LTR.
pub(crate) fn user_text_in(lang: Lang, value: &str) -> String {
    let clean = display_safe(value);
    let rtl = lang == Lang::Ui
        && gtk4::is_initialized_main_thread()
        && gtk4::Widget::default_direction() == gtk4::TextDirection::Rtl;
    if rtl {
        isolate(&clean)
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adversary: an override, an embedded PDI, an escape sequence, C0 and C1
    /// controls and a zero-width space.
    const HOSTILE: &str = "a\u{202E}b\u{2069}c\u{1b}[31md\u{7}e\u{9b}f\u{200B}g";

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
    fn hostile_values_lose_their_controls_in_every_language() {
        assert_eq!(user_text(HOSTILE), "abc[31mdefg");
        assert_eq!(user_text_in(Lang::English, HOSTILE), "abc[31mdefg");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh right_to_left_ui_isolates_user_data"]
    fn right_to_left_ui_isolates_user_data() {
        crate::test_display::init_test_display();
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Rtl);
        assert_eq!(user_text("work"), "\u{2068}work\u{2069}");
        assert_eq!(user_text_in(Lang::English, "work"), "work");
        assert_eq!(
            user_text(HOSTILE),
            "\u{2068}abc[31mdefg\u{2069}",
            "an embedded PDI cannot close the isolation early"
        );
        gtk4::Widget::set_default_direction(gtk4::TextDirection::Ltr);
    }
}
