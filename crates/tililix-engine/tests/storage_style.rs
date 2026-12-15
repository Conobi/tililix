//! Colours, attributes, the style value and the palette quantiser.

use tililix_engine::storage::{nearest_palette, Attrs, Color, LinkId, Style, StyleId, Underline};

#[test]
fn the_default_style_is_the_all_zero_value() {
    let style = Style::default();
    assert_eq!(style.fg, Color::Default);
    assert_eq!(style.bg, Color::Default);
    assert_eq!(style.underline_color, Color::Default);
    assert_eq!(style.attrs, Attrs::default());
    assert_eq!(style.link, LinkId::NONE);
    assert_eq!(StyleId::DEFAULT.get(), 0);
    assert_eq!(LinkId::NONE.get(), 0);
    assert!(std::mem::size_of::<Style>() <= 24);
}

#[test]
fn every_attribute_flag_sets_and_clears_independently() {
    type With = fn(Attrs, bool) -> Attrs;
    type Get = fn(Attrs) -> bool;
    let flags: [(With, Get); 8] = [
        (Attrs::with_bold, Attrs::bold),
        (Attrs::with_faint, Attrs::faint),
        (Attrs::with_italic, Attrs::italic),
        (Attrs::with_blink, Attrs::blink),
        (Attrs::with_inverse, Attrs::inverse),
        (Attrs::with_invisible, Attrs::invisible),
        (Attrs::with_strike, Attrs::strike),
        (Attrs::with_overline, Attrs::overline),
    ];
    for (i, (with, get)) in flags.iter().enumerate() {
        let on = with(Attrs::default(), true);
        assert!(get(on), "flag {i} did not set");
        for (j, (_, other)) in flags.iter().enumerate() {
            if i != j {
                assert!(!other(on), "flag {i} also set flag {j}");
            }
        }
        assert_eq!(with(on, false), Attrs::default(), "flag {i} did not clear");
    }
}

#[test]
fn every_underline_kind_round_trips_without_touching_the_flags() {
    let kinds = [
        Underline::None,
        Underline::Single,
        Underline::Double,
        Underline::Curly,
        Underline::Dotted,
        Underline::Dashed,
    ];
    for kind in kinds {
        let attrs = Attrs::default()
            .with_bold(true)
            .with_underline(kind)
            .with_strike(true);
        assert_eq!(attrs.underline(), kind);
        assert!(attrs.bold() && attrs.strike());
        assert_eq!(
            attrs.with_underline(Underline::None).underline(),
            Underline::None
        );
    }
}

#[test]
fn quantising_maps_rgb_to_the_nearest_xterm_entry() {
    assert_eq!(nearest_palette(0, 0, 0), 16);
    assert_eq!(nearest_palette(255, 255, 255), 231);
    assert_eq!(nearest_palette(95, 0, 0), 52);
    assert_eq!(nearest_palette(128, 128, 128), 244);
    assert_eq!(nearest_palette(8, 8, 8), 232);
}

#[test]
fn only_rgb_colours_are_quantised() {
    assert_eq!(Color::Default.quantised(), Color::Default);
    assert_eq!(Color::Palette(9).quantised(), Color::Palette(9));
    assert_eq!(Color::Rgb(0, 0, 0).quantised(), Color::Palette(16));
}

#[test]
fn quantising_never_picks_one_of_the_sixteen_theme_colours() {
    for r in (0..=255_u8).step_by(15) {
        for g in (0..=255_u8).step_by(15) {
            for b in (0..=255_u8).step_by(15) {
                assert!(nearest_palette(r, g, b) >= 16);
            }
        }
    }
}
