//! Colour specifications: libghostty's `RGB.parse` table, its refusals and the documented differences.

use crate::parser::osc::spec::{parse, scale};
use crate::parser::protocol::Rgb;

fn rgb(text: &str) -> Option<Rgb> {
    parse(text.as_bytes())
}

#[test]
fn ghostty_accepts() {
    let cases: &[(&str, [u8; 3])] = &[
        ("rgbi:1.0/0/0", [255, 0, 0]),
        ("rgb:7f/a0a0/0", [127, 160, 0]),
        ("rgb:f/ff/fff", [255, 255, 255]),
        ("#ffffff", [255, 255, 255]),
        ("#fff", [255, 255, 255]),
        ("#fffffffff", [255, 255, 255]),
        ("#ffffffffffff", [255, 255, 255]),
        ("#ff0010", [255, 0, 16]),
        ("0A0B0C", [10, 11, 12]),
        ("FFFFFF", [255, 255, 255]),
        ("FFF", [255, 255, 255]),
        ("#345", [51, 68, 85]),
        (" #AABBCC   ", [170, 187, 204]),
        ("black", [0, 0, 0]),
        ("red", [255, 0, 0]),
        ("green", [0, 255, 0]),
        ("blue", [0, 0, 255]),
        ("white", [255, 255, 255]),
        ("LawnGreen", [124, 252, 0]),
        ("medium spring green", [0, 250, 154]),
        (" Forest Green ", [34, 139, 34]),
        ("\tForestGreen\t", [34, 139, 34]),
    ];
    for (text, [r, g, b]) in cases {
        assert_eq!(rgb(text), Some(Rgb::new(*r, *g, *b)), "{text:?}");
    }
}

#[test]
fn ghostty_refuses() {
    let cases = [
        "",
        "  ",
        "rgb;",
        "rgb:",
        ":a/a/a",
        "a/a/a",
        "rgb:a/a/a/",
        "rgb:00000///",
        "rgb:000/",
        "rgbi:a/a/a",
        "rgb:0.5/0.0/1.0",
        "rgb:not/hex/zz",
        "#",
        "#ff",
        "#ffff",
        "#fffff",
        "#gggggg",
        "#12345",
        "12345",
        "nosuchcolor",
        "rgb:f_f/0/0",
        "#f_f000000",
        "RGB:f/f/f",
        "rgb:f/f",
        "rgb:1/2/3/4",
        "rgb:fffff/0/0",
        "rgb:/0/0",
    ];
    for text in cases {
        assert_eq!(rgb(text), None, "{text:?}");
    }
}

#[test]
fn hex_scaling_hits_both_ends() {
    // value * 255 / (16^n - 1), truncated: the midpoint of each width.
    assert_eq!(rgb("#000"), Some(Rgb::new(0, 0, 0)));
    assert_eq!(rgb("#888"), Some(Rgb::new(136, 136, 136)));
    assert_eq!(rgb("#808080"), Some(Rgb::new(128, 128, 128)));
    assert_eq!(rgb("#800800800"), Some(Rgb::new(127, 127, 127)));
    assert_eq!(rgb("#800080008000"), Some(Rgb::new(127, 127, 127)));
    assert_eq!(rgb("rgb:ffff/ffff/ffff"), Some(Rgb::new(255, 255, 255)));
}

#[test]
fn scale_refuses_values_past_the_width() {
    assert_eq!(scale(0xF, 1), Some(255));
    assert_eq!(scale(0x10, 1), None);
    assert_eq!(scale(0xFFF, 3), Some(255));
    assert_eq!(scale(0x1000, 3), None); // 4096 * 255 / 4095 would round to 255: the range check matters
    assert_eq!(scale(0x10000, 4), None);
    assert_eq!(scale(0, 0), None);
    assert_eq!(scale(0, 5), None);
}

#[test]
fn signs_in_hex_digits_are_refused() {
    // libghostty's `parseInt` accepts a leading `+`; this engine does not (a deliberate difference).
    for text in ["rgb:+f/0/0", "#+f0000", "+ff000", "rgb:-1/0/0"] {
        assert_eq!(rgb(text), None, "{text:?}");
    }
}

#[test]
fn rgbi_forms() {
    let cases: &[(&str, [u8; 3])] = &[
        ("rgbi:0.5/0.5/0.5", [127, 127, 127]),
        ("rgbi:.5/0.2/1", [127, 51, 255]),
        ("rgbi:+1/-0/0", [255, 0, 0]),
        ("rgbi:0.2/0.4/0.6", [51, 102, 153]),
        (
            "rgbi:0/0.999999999999999/1.0000000000000000001",
            [0, 254, 255],
        ),
    ];
    for (text, [r, g, b]) in cases {
        assert_eq!(rgb(text), Some(Rgb::new(*r, *g, *b)), "{text:?}");
    }
    for text in [
        "rgbi:1.5/0/0",
        "rgbi:-0.1/0/0",
        "rgbi:./0/0",
        "rgbi:5./0/0",
        "rgbi:1.0.0/0/0",
        "rgbi:1e0/0/0",
        "rgbi:0x1/0/0",
        "rgbi:/0/0",
        "rgbi:-1/0/0",
        "rgbi:2/0/0",
    ] {
        assert_eq!(rgb(text), None, "{text:?}");
    }
}

#[test]
fn rgbi_matches_the_float_formula() {
    // libghostty: `@intFromFloat(fraction * 255)` with `fraction = frac / scale` in f64.
    for k in 0..=1000u32 {
        let text = format!("rgbi:{}.{:03}/0/0", k / 1000, k % 1000);
        let want = ((f64::from(k) / 1000.0) * 255.0) as u8;
        assert_eq!(rgb(&text).map(|c| c.r), Some(want), "{text}");
    }
}

#[test]
fn x11_names_win_over_bare_hex() {
    // "bad" is not a name, so it is hex; "red" is a name of three letters, so it is not hex.
    assert_eq!(rgb("bad"), Some(Rgb::new(187, 170, 221)));
    assert_eq!(rgb("red"), Some(Rgb::new(255, 0, 0)));
}
