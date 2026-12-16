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

/// The definition: the first minimum of the squared distance over the cube in index order, then the greys.
fn nearest_palette_by_scan(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let distance = |pr: u8, pg: u8, pb: u8| -> u32 {
        let d = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
        d(r, pr) + d(g, pg) + d(b, pb)
    };
    let mut best = (u32::MAX, 16_u8);
    for (ri, &pr) in LEVELS.iter().enumerate() {
        for (gi, &pg) in LEVELS.iter().enumerate() {
            for (bi, &pb) in LEVELS.iter().enumerate() {
                let score = distance(pr, pg, pb);
                if score < best.0 {
                    best = (score, 16 + (ri * 36 + gi * 6 + bi) as u8);
                }
            }
        }
    }
    for step in 0..24_u8 {
        let level = 8 + 10 * step;
        let score = distance(level, level, level);
        if score < best.0 {
            best = (score, 232 + step);
        }
    }
    best.1
}

#[test]
fn the_direct_nearest_palette_equals_the_scan_on_every_boundary_and_a_random_sample() {
    // Every level, midpoint and grey step with its neighbours, in all three channels.
    let mut values: Vec<u8> = Vec::new();
    for base in [0u8, 47, 95, 115, 135, 155, 175, 195, 215, 235, 255] {
        for delta in -2i16..=2 {
            if let Ok(v) = u8::try_from(i16::from(base) + delta) {
                values.push(v);
            }
        }
    }
    for step in 0..24u8 {
        let level = 8 + 10 * step;
        values.extend([
            level.saturating_sub(5),
            level.saturating_sub(4),
            level,
            level.saturating_add(5),
        ]);
    }
    values.sort_unstable();
    values.dedup();
    for &r in &values {
        for &g in &values {
            for &b in &values {
                assert_eq!(
                    nearest_palette(r, g, b),
                    nearest_palette_by_scan(r, g, b),
                    "{r} {g} {b}"
                );
            }
        }
    }
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    for _ in 0..100_000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let [r, g, b, ..] = state.to_le_bytes();
        assert_eq!(
            nearest_palette(r, g, b),
            nearest_palette_by_scan(r, g, b),
            "{r} {g} {b}"
        );
    }
}
