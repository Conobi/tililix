//! Frame images: each scene under GLES 3.0 and GL 3.3 core on llvmpipe, probed for its
//! defining pixels, then compared with one golden per scene.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{
    assert_frame_golden, highlight, luma, near, opaque, premul, px, refresh, Fixture, BACKGROUND,
    FOREGROUND, KITTY_LAYERS, MATCH_BG, SELECTED_BG,
};
use golden_common::Image;
use tililix_render::compat::Snapshot;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{
    CursorStyle, FrameParams, PreeditOverlay, PreeditOverlayCell, SrgbAlpha, UnfocusedEffects,
};

/// Large enough to show ligature shapes, small enough for tiny PNGs.
const POINTS: f64 = 14.0;
/// A context-tinted pane background.
const TINT: [u8; 3] = [0x2a, 0x1e, 0x40];

struct Scene<'a> {
    name: &'a str,
    family: &'a str,
    rows: usize,
    cols: usize,
    bytes: &'a [u8],
    kitty: bool,
}

/// Renders `scene` under each API, lets `tweak` adjust snapshot and params, runs `probe`,
/// then compares with the golden.
fn run(
    scene: Scene<'_>,
    tweak: impl Fn(&mut Snapshot, &mut FrameParams),
    probe: impl Fn(&Fixture, &FrameParams, &Image),
) {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, scene.family, POINTS);
        let mut term = if scene.kitty {
            fx.kitty_terminal(scene.rows, scene.cols)
        } else {
            fx.terminal(scene.rows, scene.cols)
        };
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, scene.bytes);
        let mut params = fx.params(&snap);
        tweak(&mut snap, &mut params);
        let (_, img) = fx.draw(&snap, &params);
        probe(&fx, &params, &img);
        assert_frame_golden(scene.name, &img);
    }
}

fn no_tweak(_: &mut Snapshot, _: &mut FrameParams) {}

/// `run` for a probe that needs the snapshot (to read the image list).
fn run_with_snapshot(scene: Scene<'_>, probe: impl Fn(&Fixture, &FrameParams, &Image, &Snapshot)) {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, scene.family, POINTS);
        let mut term = fx.kitty_terminal(scene.rows, scene.cols);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, scene.bytes);
        let params = fx.params(&snap);
        let (_, img) = fx.draw(&snap, &params);
        probe(&fx, &params, &img, &snap);
        assert_frame_golden(scene.name, &img);
    }
}

/// Brightest luma in cell (0, col).
fn max_luma(fx: &Fixture, img: &Image, col: u32) -> u32 {
    let m = fx.metrics;
    (col * m.width..(col + 1) * m.width)
        .flat_map(|x| (0..m.height).map(move |y| (x, y)))
        .map(|xy| luma(px(img, xy)))
        .max()
        .unwrap_or(0)
}

/// Bold ANSI 0-7 text draws with the bright entry; no golden, only the ink colour is probed.
#[test]
fn bold_ansi_text_draws_with_the_bright_entry() {
    use tililix_render::compat::testing::ANSI;
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", POINTS);
        let mut term = fx.terminal(1, 4);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"\x1b[1;31mM\x1b[0m\x1b[31mM");
        let p = fx.params(&snap);
        let (_, img) = fx.draw(&snap, &p);
        let ink = |col, rgb: [u8; 3]| fx.in_cell(&p, &img, 0, col, |c| near(c, opaque(rgb), 2));
        assert!(
            ink(0, ANSI[9]) > 0,
            "{api:?}: bold red takes the bright entry"
        );
        assert_eq!(ink(0, ANSI[1]), 0, "{api:?}: not the plain entry");
        assert!(ink(1, ANSI[1]) > 0, "{api:?}: plain red keeps its entry");
        assert_eq!(ink(1, ANSI[9]), 0, "{api:?}: and not the bright one");
    }
}

#[test]
fn mixed_colours() {
    let scene = Scene {
        name: "mixed_colours",
        family: "Fira Code",
        rows: 1,
        cols: 26,
        bytes: b"\x1b[38;2;230;60;60mred \x1b[38;2;80;220;80mgreen \x1b[1;38;2;90;140;250mbold\x1b[0m \x1b[3mitalic\x1b[0m",
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        assert!(
            fx.in_cell(p, img, 0, 0, |c| c[0] > 150 && c[1] < 120) > 0,
            "red ink in 'r'"
        );
        assert!(
            fx.in_cell(p, img, 0, 4, |c| c[1] > 150 && c[0] < 150) > 0,
            "green ink in 'g'"
        );
    });
}

#[test]
fn decorations_and_url() {
    let scene = Scene {
        name: "decorations_url",
        family: "Fira Code",
        rows: 1,
        cols: 20,
        bytes: b"\x1b[4mul\x1b[0m \x1b[9mst\x1b[0m \x1b[2mdim\x1b[0m http://a.b",
        kitty: false,
    };
    run(
        scene,
        |_, p| p.hovered_url = vec![(0, 10, 20)],
        |fx, _, img| {
            let m = fx.metrics;
            let lit = |x0: u32| {
                (x0..x0 + m.width)
                    .filter(|&x| luma(px(img, (x, m.underline_position))) > 120)
                    .count() as u32
            };
            assert!(lit(0) >= m.width / 2, "underline under 'u'");
            assert!(
                lit(15 * m.width) >= m.width / 2,
                "URL underline under the URL"
            );
            assert!(
                max_luma(fx, img, 6) + 40 < max_luma(fx, img, 3),
                "dim 'd' is darker than 's'"
            );
        },
    );
}

/// Each SGR 4 style over a four-cell run (two letters with descenders, two blanks), then a
/// curly underline in an SGR 58 colour; a second row shows what reaches below the cell.
#[test]
fn underline_styles() {
    let scene = Scene {
        name: "underline_styles",
        family: "Fira Code",
        rows: 2,
        cols: 29,
        bytes: b"\x1b[4:1mgy  \x1b[0m \x1b[4:2mgy  \x1b[0m \x1b[4:3mgy  \x1b[0m \
                 \x1b[4:4mgy  \x1b[0m \x1b[4:5mgy  \x1b[0m \x1b[4:3;58:2::230:60:60mgy  \x1b[0m",
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        let m = fx.metrics;
        let lit = |x: u32, y: u32| luma(px(img, (x, y))) > 120;
        // Double: one line a thickness above and one below the single underline's band.
        let (t, x) = (m.underline_thickness, 7 * m.width + m.width / 2);
        let y = m.underline_position.min(m.height + m.height / 4 - 2 * t);
        assert!(
            lit(x, y - t) && lit(x, y + t) && !lit(x, y),
            "double: two lines around an empty band"
        );
        // Dotted: dots and gaps along the dot centres.
        let row = m.underline_position + t / 2;
        let dots: Vec<bool> = (17 * m.width..18 * m.width).map(|x| lit(x, row)).collect();
        assert!(
            dots.contains(&true) && dots.contains(&false),
            "dotted: dots with gaps {dots:?}"
        );
        assert!(
            fx.in_cell(p, img, 0, 27, |c| c[0] > 150 && c[1] < 120) > 0,
            "coloured curly underline in its SGR 58 red"
        );
    });
}

#[test]
fn cursor_block_inside_arrow() {
    let scene = Scene {
        name: "cursor_block_arrow",
        family: "Fira Code",
        rows: 1,
        cols: 6,
        bytes: b"a->b\x1b[1;3H",
        kitty: false,
    };
    run(
        scene,
        |_, p| p.cursor_visible = true,
        |fx, p, img| {
            assert!(
                near(px(img, fx.corner(p, 0, 2)), opaque(FOREGROUND), 2),
                "block in the default fg"
            );
            assert!(
                near(px(img, fx.corner(p, 0, 1)), opaque(BACKGROUND), 2),
                "'-' cell untouched"
            );
            assert!(
                fx.in_cell(p, img, 0, 2, |c| near(c, opaque(BACKGROUND), 40)) > 0,
                "'>' redrawn in the background"
            );
        },
    );
}

#[test]
fn cursor_bar_inside_arrow() {
    let scene = Scene {
        name: "cursor_bar_arrow",
        family: "Fira Code",
        rows: 1,
        cols: 6,
        bytes: b"a->b\x1b[1;3H",
        kitty: false,
    };
    run(
        scene,
        |_, p| {
            p.cursor_visible = true;
            p.cursor_style = CursorStyle::Bar;
        },
        |fx, _, img| {
            let m = fx.metrics;
            assert!(
                near(px(img, (2 * m.width, m.height / 2)), opaque(FOREGROUND), 2),
                "bar at the cell's left edge"
            );
            assert!(
                near(px(img, (3 * m.width - 1, 1)), opaque(BACKGROUND), 2),
                "rest of the cell clear"
            );
        },
    );
}

#[test]
fn fira_ligature_spills_left_over_a_coloured_cell() {
    let scene = Scene {
        name: "ligature_left_bleed",
        family: "Fira Code",
        rows: 1,
        cols: 4,
        bytes: b"\x1b[48;2;40;90;160m=\x1b[49m=>",
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        assert!(
            fx.in_cell(p, img, 0, 0, |c| near(c, [40, 90, 160, 255], 2)) > 0,
            "blue background drawn"
        );
        assert!(
            fx.in_cell(p, img, 0, 0, |c| luma(c) > 150) > 0,
            "ligature ink above it"
        );
    });
}

#[test]
fn cascadia_ligature_spills_right_over_a_coloured_cell() {
    let scene = Scene {
        name: "ligature_right_bleed",
        family: "Cascadia Code",
        rows: 1,
        cols: 3,
        bytes: b"-\x1b[48;2;160;40;40m>\x1b[49m",
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        assert!(
            fx.in_cell(p, img, 0, 1, |c| near(c, [160, 40, 40, 255], 2)) > 0,
            "red background drawn"
        );
        assert!(
            fx.in_cell(p, img, 0, 1, |c| luma(c) > 150) > 0,
            "ligature ink above it"
        );
    });
}

#[test]
fn selection_edge_inside_a_ligature() {
    let scene = Scene {
        name: "selection_in_ligature",
        family: "Fira Code",
        rows: 1,
        cols: 6,
        bytes: b"a==>b",
        kitty: false,
    };
    run(
        scene,
        |s, _| s.set_selection(Some(((0, 2), (0, 4)))),
        |fx, p, img| {
            assert!(
                near(px(img, fx.corner(p, 0, 1)), opaque(BACKGROUND), 2),
                "unselected cell"
            );
            assert!(
                px(img, fx.corner(p, 0, 4))[2] > BACKGROUND[2] + 20,
                "selection tint on 'b'"
            );
        },
    );
}

#[test]
fn box_drawing_and_braille_join() {
    let scene = Scene {
        name: "box_braille",
        family: "Fira Code",
        rows: 3,
        cols: 5,
        bytes: "┌─┬─┐\r\n│⣿│⠁│\r\n└─┴─┘".as_bytes(),
        kitty: false,
    };
    run(scene, no_tweak, |fx, _, img| {
        let m = fx.metrics;
        let mid = m.height / 2;
        for x in m.width / 2 + 3..3 * m.width {
            assert!(
                (mid - 3..=mid + 3).any(|y| luma(px(img, (x, y))) > 150),
                "gap in the top line at x={x}"
            );
        }
    });
}

#[test]
fn colour_emoji() {
    let scene = Scene {
        name: "emoji",
        family: "Fira Code",
        rows: 1,
        cols: 4,
        bytes: "😀 a".as_bytes(),
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        let saturated = |c: [u8; 4]| {
            c.iter().take(3).max().unwrap_or(&0) - c.iter().take(3).min().unwrap_or(&0) > 80
        };
        assert!(
            fx.in_cell(p, img, 0, 0, saturated) + fx.in_cell(p, img, 0, 1, saturated) > 20,
            "colour glyph"
        );
    });
}

/// Writing a new frame into an image's texture shows the new pixels, not the old ones.
#[test]
fn kitty_new_frame_shows_the_new_pixels() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", POINTS);
        let mut term = fx.kitty_terminal(1, 4);
        let mut snap = Snapshot::new();
        refresh(
            &mut term,
            &mut snap,
            b"\x1b[1;1H\x1b_Ga=T,f=32,s=1,v=1,c=2,r=1,i=1,C=1,q=2;/wAA/w==\x1b\\",
        );
        let p = fx.params(&snap);
        let (_, first) = fx.draw(&snap, &p);
        assert!(
            near(px(&first, fx.center(&p, 0, 0)), [255, 0, 0, 255], 2),
            "{api:?}: red"
        );
        refresh(
            &mut term,
            &mut snap,
            b"\x1b[1;1H\x1b_Ga=T,f=32,s=1,v=1,c=2,r=1,i=1,C=1,q=2;AAD//w==\x1b\\",
        );
        let (_, second) = fx.draw(&snap, &p);
        assert!(
            near(px(&second, fx.center(&p, 0, 0)), [0, 0, 255, 255], 2),
            "{api:?}: blue"
        );
    }
}

#[test]
fn kitty_images_in_three_layers() {
    let mut bytes = b"\x1b[1;2H\x1b[48;2;40;90;160m \x1b[0m\x1b[1;4HX\x1b[1;7HY".to_vec();
    KITTY_LAYERS.iter().for_each(|l| bytes.extend_from_slice(l));
    let scene = Scene {
        name: "kitty_layers",
        family: "Fira Code",
        rows: 1,
        cols: 8,
        bytes: &bytes,
        kitty: true,
    };
    run(scene, no_tweak, |fx, p, img| {
        assert!(
            near(px(img, fx.corner(p, 0, 0)), [255, 0, 0, 255], 2),
            "below-bg image on a default cell"
        );
        assert!(
            near(px(img, fx.corner(p, 0, 1)), [40, 90, 160, 255], 2),
            "cell background covers it"
        );
        assert!(
            near(px(img, fx.corner(p, 0, 3)), [0, 255, 0, 255], 2),
            "below-text image"
        );
        assert!(
            fx.in_cell(p, img, 0, 3, |c| luma(c) > 180) > 0,
            "'X' drawn above it"
        );
        assert_eq!(
            fx.in_cell(p, img, 0, 6, |c| !near(c, [0, 0, 255, 255], 2)),
            0,
            "above-text image hides 'Y'"
        );
    });
}

/// Base64 of a 16x16 RGBA image: red, green / blue, white, in four solid 8x8 blocks.
fn quadrants() -> String {
    const COLOURS: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255; 4],
    ];
    let raw: Vec<u8> = (0..16usize)
        .flat_map(|y| (0..16usize).map(move |x| (y / 8) * 2 + x / 8))
        .flat_map(|q| COLOURS[q])
        .collect();
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    raw.chunks(3)
        .flat_map(|c| {
            let n = c
                .iter()
                .enumerate()
                .fold(0u32, |a, (i, b)| a | u32::from(*b) << (16 - 8 * i));
            (0..4).map(move |i| {
                if i <= c.len() {
                    table[(n >> (18 - 6 * i) & 63) as usize] as char
                } else {
                    '='
                }
            })
        })
        .collect()
}

/// A 16x16 quadrant image shown through 2x2 placeholder cells: all four colours at the places the
/// entry's own geometry gives, and no glyph box or line over any cell.
#[test]
fn kitty_placeholder_image() {
    let mut bytes = format!(
        "\x1b_Ga=T,U=1,f=32,s=16,v=16,i=3,p=1,c=2,r=2,q=2;{}\x1b\\\x1b[2;2H\x1b[38;5;3;58;5;1;4m",
        quadrants()
    )
    .into_bytes();
    bytes.extend_from_slice("\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}".as_bytes());
    bytes.extend_from_slice("\x1b[3;2H".as_bytes());
    bytes.extend_from_slice("\u{10EEEE}\u{30D}\u{305}\u{10EEEE}\u{30D}\u{30D}\x1b[0m".as_bytes());
    let scene = Scene {
        name: "kitty_placeholder",
        family: "Fira Code",
        rows: 4,
        cols: 6,
        bytes: &bytes,
        kitty: true,
    };
    run_with_snapshot(scene, |fx, p, img, snap| {
        let wanted = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 255, 255],
        ];
        let entries = &snap.kitty().placements;
        assert_eq!(
            entries.len(),
            2,
            "one entry per placeholder row: {entries:?}"
        );
        let (x0, y0) = (0, p.top_inset_px);
        let m = fx.metrics;
        let first = &entries[0];
        let top = (y0 as i32 + first.view_row * m.height as i32 + first.offset_y as i32) as u32;
        let x = (x0 + first.view_col * m.width as i32 + 3) as u32;
        assert!(
            near(px(img, (x, top)), wanted[0], 2),
            "image starts on its entry's top row"
        );
        assert!(
            !near(px(img, (x, top - 1)), wanted[0], 40),
            "and not one row above it"
        );
        for (row, e) in entries.iter().enumerate() {
            for (half, expect) in [wanted[2 * row], wanted[2 * row + 1]]
                .into_iter()
                .enumerate()
            {
                let cx = f64::from(x0)
                    + f64::from(e.view_col) * f64::from(m.width)
                    + f64::from(e.offset_x)
                    + (half as f64 + 0.5) * f64::from(e.dest_w) / 2.0;
                let cy = f64::from(y0)
                    + f64::from(e.view_row) * f64::from(m.height)
                    + f64::from(e.offset_y)
                    + 0.5 * f64::from(e.dest_h);
                let got = px(img, (cx as u32, cy as u32));
                assert!(near(got, expect, 2), "row {row}, half {half}: {got:?}");
            }
        }
    });
}

/// A fixed red image and a green image placed relative to it (3 cells right, 1 down).
#[test]
fn kitty_relative_placement() {
    let bytes = [
        &b"\x1b[2;2H\x1b_Ga=T,f=32,s=1,v=1,c=2,r=1,i=1,p=1,C=1,q=2;/wAA/w==\x1b\\"[..],
        b"\x1b_Ga=t,f=32,s=1,v=1,i=2,q=2;AP8A/w==\x1b\\",
        b"\x1b_Ga=p,i=2,p=2,P=1,Q=1,H=3,V=1,c=1,r=2,C=1,q=2\x1b\\",
    ]
    .concat();
    let scene = Scene {
        name: "kitty_relative",
        family: "Fira Code",
        rows: 5,
        cols: 10,
        bytes: &bytes,
        kitty: true,
    };
    run(scene, no_tweak, |fx, p, img| {
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        assert!(
            near(px(img, fx.center(p, 1, 1)), red, 2),
            "parent, first cell"
        );
        assert!(
            near(px(img, fx.center(p, 1, 2)), red, 2),
            "parent, second cell"
        );
        assert!(
            near(px(img, fx.center(p, 2, 4)), green, 2),
            "child, top cell"
        );
        assert!(
            near(px(img, fx.center(p, 3, 4)), green, 2),
            "child, bottom cell"
        );
        assert!(
            !near(px(img, fx.center(p, 2, 3)), green, 2),
            "nothing left of the child"
        );
    });
}

#[test]
fn unfocused_desaturation_and_transparency() {
    let scene = Scene {
        name: "unfocused_effects",
        family: "Fira Code",
        rows: 1,
        cols: 6,
        bytes: b"\x1b[38;2;230;60;60mRED\x1b[0m \x1b[48;2;40;200;60m  \x1b[0m",
        kitty: false,
    };
    run(
        scene,
        |_, p| {
            p.focused = false;
            p.unfocused = UnfocusedEffects {
                transparency: 0.4,
                desaturation: 1.0,
            };
        },
        |fx, p, img| {
            let c = px(img, fx.center(p, 0, 4));
            assert!(
                c[1].abs_diff(c[0]) <= 3,
                "green background desaturated: {c:?}"
            );
            assert_eq!(
                fx.in_cell(p, img, 0, 0, |c| c[0] > c[1] + 40),
                0,
                "red text desaturated"
            );
        },
    );
}

#[test]
fn unfocused_redaction() {
    let scene = Scene {
        name: "unfocused_redacted",
        family: "Fira Code",
        rows: 1,
        cols: 4,
        bytes: b"abc",
        kitty: false,
    };
    run(
        scene,
        |_, p| {
            p.focused = false;
            p.unfocused = UnfocusedEffects {
                transparency: 0.9,
                desaturation: 0.0,
            };
        },
        |fx, p, img| {
            let (corner, center) = (px(img, fx.corner(p, 0, 0)), px(img, fx.center(p, 0, 0)));
            assert_eq!(corner, center, "a uniform block, not a glyph");
            assert!(!near(corner, opaque(BACKGROUND), 2), "block visible");
        },
    );
}

#[test]
fn background_opacity() {
    let scene = Scene {
        name: "opacity_092",
        family: "Fira Code",
        rows: 1,
        cols: 3,
        bytes: b"\x1b[48;2;200;30;40m \x1b[0mx",
        kitty: false,
    };
    run(
        scene,
        |_, p| p.background.alpha = 0.92,
        |fx, p, img| {
            assert!(
                near(px(img, fx.corner(p, 0, 2)), premul(BACKGROUND, 0.92), 2),
                "default bg at 0.92"
            );
            assert!(
                near(px(img, fx.center(p, 0, 0)), [200, 30, 40, 255], 1),
                "explicit bg opaque"
            );
        },
    );
}

#[test]
fn tinted_pane_with_inset_and_slivers() {
    let scene = Scene {
        name: "tinted_inset_slivers",
        family: "Fira Code",
        rows: 2,
        cols: 4,
        bytes: b"\x1b[48;2;200;30;40m \x1b[0m",
        kitty: false,
    };
    run(
        scene,
        |_, p| {
            p.background = SrgbAlpha {
                rgb: TINT,
                alpha: 1.0,
            };
            p.top_inset_px = 34;
            p.size_px = (p.size_px.0 + 5, p.size_px.1 + 34 + 7);
        },
        |_, p, img| {
            let (w, h) = p.size_px;
            for xy in [(1, 1), (w - 1, h / 2), (w / 2, h - 1), (1, 33)] {
                assert!(
                    near(px(img, xy), opaque(TINT), 2),
                    "{xy:?} is the tinted background"
                );
            }
            assert!(
                near(px(img, (1, 35)), [200, 30, 40, 255], 2),
                "grid starts below the inset"
            );
        },
    );
}

fn tinted(_: &mut Snapshot, p: &mut FrameParams) {
    p.background = SrgbAlpha {
        rgb: TINT,
        alpha: 1.0,
    };
}

#[test]
fn inverse_default_cell_on_a_tinted_pane() {
    let scene = Scene {
        name: "inverse_tinted",
        family: "Fira Code",
        rows: 1,
        cols: 3,
        bytes: b"\x1b[7mX\x1b[0m\x1b[7m \x1b[0m",
        kitty: false,
    };
    run(scene, tinted, |fx, p, img| {
        assert!(
            near(px(img, fx.center(p, 0, 1)), opaque(FOREGROUND), 2),
            "inverted blank: default fg"
        );
        assert!(
            near(px(img, fx.corner(p, 0, 0)), opaque(FOREGROUND), 2),
            "inverted 'X' background"
        );
        assert!(
            fx.in_cell(p, img, 0, 0, |c| near(c, opaque(TINT), 40)) > 0,
            "'X' in the tinted background"
        );
        assert!(
            near(px(img, fx.corner(p, 0, 2)), opaque(TINT), 2),
            "plain cell"
        );
    });
}

#[test]
fn decscnm_on_a_tinted_pane() {
    let scene = Scene {
        name: "decscnm_tinted",
        family: "Fira Code",
        rows: 1,
        cols: 5,
        bytes: b"\x1b[?5hab \x1b[48;2;200;30;40mc\x1b[0m",
        kitty: false,
    };
    run(scene, tinted, |fx, p, img| {
        assert!(
            near(px(img, fx.corner(p, 0, 4)), opaque(FOREGROUND), 2),
            "clear takes the default fg"
        );
        assert!(
            near(px(img, fx.corner(p, 0, 3)), [200, 30, 40, 255], 2),
            "explicit colour untouched"
        );
        assert!(
            fx.in_cell(p, img, 0, 0, |c| near(c, opaque(TINT), 40)) > 0,
            "text in the tinted background"
        );
    });
}

#[test]
fn dark_text_on_light_keeps_its_weight() {
    let scene = Scene {
        name: "linear_dark_on_light",
        family: "Fira Code",
        rows: 1,
        cols: 4,
        bytes: b"\x1b[38;2;20;20;20;48;2;240;240;240mMMMM\x1b[0m",
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        assert!(
            fx.in_cell(p, img, 0, 0, |c| luma(c) < 90) > 0,
            "dark strokes reach dark pixels"
        );
    });
}

#[test]
fn light_text_on_dark() {
    let scene = Scene {
        name: "linear_light_on_dark",
        family: "Fira Code",
        rows: 1,
        cols: 4,
        bytes: b"\x1b[38;2;240;240;240;48;2;20;20;20mMMMM\x1b[0m",
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        assert!(
            fx.in_cell(p, img, 0, 0, |c| luma(c) > 180) > 0,
            "light strokes reach light pixels"
        );
    });
}

/// Horizontal ink centroid (luma-weighted) of cell (0, `col`) over rows `ys`.
fn ink_centroid(fx: &Fixture, img: &Image, col: u32, ys: std::ops::Range<u32>) -> f64 {
    let m = fx.metrics;
    let (mut sum, mut total) = (0.0, 0.0);
    for y in ys {
        for x in col * m.width..(col + 1) * m.width {
            let w = f64::from(luma(px(img, (x, y))).saturating_sub(luma(opaque(BACKGROUND))));
            sum += w * f64::from(x);
            total += w;
        }
    }
    sum / total.max(1.0)
}

/// A synthetic italic (the bundle has no italic face) leans right; the upright bar does not.
#[test]
fn italic_text_leans_right() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", POINTS);
        let mut term = fx.terminal(1, 2);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"|\x1b[3m|\x1b[0m");
        let p = fx.params(&snap);
        let (_, img) = fx.draw(&snap, &p);
        let h = fx.metrics.height;
        let lean =
            |col| ink_centroid(&fx, &img, col, 0..h / 2) - ink_centroid(&fx, &img, col, h / 2..h);
        assert!(
            lean(0).abs() < 1.0,
            "{api:?}: upright bar leans {}",
            lean(0)
        );
        assert!(lean(1) > 1.0, "{api:?}: italic bar leans {}", lean(1));
    }
}

/// A red-over-green image scrolled one row above the grid shows only its green half, and
/// nothing of it reaches the 34 px header strip; a blue image hanging past the last column
/// and row leaves the slivers to the background.
#[test]
fn kitty_images_cropped_to_the_grid() {
    let bytes = [
        &b"\x1b[1;1H\x1b_Ga=T,f=32,s=1,v=2,c=2,r=2,i=1,C=1,q=2;/wAA/wD/AP8=\x1b\\"[..],
        b"\x1b[3;1H\n",
        b"\x1b[3;5H\x1b_Ga=T,f=32,s=1,v=1,c=3,r=2,i=2,C=1,q=2;AAD//w==\x1b\\",
    ]
    .concat();
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", POINTS);
        // The scrolled image's top row needs history to live in.
        let mut term = fx.kitty_terminal(3, 6);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, &bytes);
        let mut p = fx.params(&snap);
        p.background = SrgbAlpha {
            rgb: TINT,
            alpha: 1.0,
        };
        p.top_inset_px = 34;
        p.size_px = (p.size_px.0 + 5, p.size_px.1 + 34 + 7);
        let (_, img) = fx.draw(&snap, &p);

        let (w, h) = p.size_px;
        let m = fx.metrics;
        for y in 0..34 {
            for x in 0..w {
                assert!(
                    near(px(&img, (x, y)), opaque(TINT), 2),
                    "{api:?}: ({x}, {y}) in the header strip is {:?}",
                    px(&img, (x, y))
                );
            }
        }
        assert!(
            near(px(&img, fx.center(&p, 0, 0)), [0, 255, 0, 255], 2),
            "{api:?}: row 0 shows the image's lower half, not {:?}",
            px(&img, fx.center(&p, 0, 0))
        );
        assert!(
            near(px(&img, fx.center(&p, 2, 5)), [0, 0, 255, 255], 2),
            "{api:?}: the overflowing image keeps its visible part"
        );
        for xy in [(w - 2, 34 + 2 * m.height + 2), (4 * m.width + 2, h - 2)] {
            assert!(
                near(px(&img, xy), opaque(TINT), 2),
                "{api:?}: {xy:?} in a sliver is {:?}",
                px(&img, xy)
            );
        }
        assert_frame_golden("kitty_cropped", &img);
    }
}

/// Concealed cells keep their background but show no letter and no underline; a block cursor
/// on one shows no letter either.
#[test]
fn concealed_text() {
    let scene = Scene {
        name: "concealed_text",
        family: "Fira Code",
        rows: 1,
        cols: 6,
        bytes: b"A\x1b[8;4;48;2;200;40;40mBC\x1b[0mD\x1b[8mE\x1b[0m\x1b[1;5H",
        kitty: false,
    };
    run(
        scene,
        |_, p| p.cursor_visible = true,
        |fx, p, img| {
            let ink = |col: u32| fx.in_cell(p, img, 0, col, |c| near(c, opaque(FOREGROUND), 60));
            assert!(ink(0) > 0, "plain 'A' is drawn");
            assert!(ink(3) > 0, "plain 'D' is drawn");
            for col in [1, 2] {
                assert!(
                    near(px(img, fx.corner(p, 0, col)), opaque([200, 40, 40]), 2),
                    "concealed cell {col} keeps its background"
                );
                assert_eq!(
                    ink(col),
                    0,
                    "no letter or underline in concealed cell {col}"
                );
            }
            assert!(
                near(px(img, fx.corner(p, 0, 4)), opaque(FOREGROUND), 2),
                "block cursor on the concealed 'E'"
            );
            assert_eq!(
                fx.in_cell(p, img, 0, 4, |c| near(c, opaque(BACKGROUND), 40)),
                0,
                "no letter redrawn under the cursor"
            );
        },
    );
}

/// An IME composition replaces the cursor: its glyphs are drawn underlined from the cursor
/// cell and the block cursor is not. Same snapshot as a frame that drew the cursor: the
/// params alone move the frame. Probe-only, no golden.
#[test]
fn a_preedit_draws_underlined_glyphs_and_hides_the_cursor() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", POINTS);
        let mut term = fx.terminal(1, 8);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"\x1b[1;3H");
        let mut p = fx.params(&snap);
        p.cursor_visible = true;
        let (_, before) = fx.draw(&snap, &p);
        assert!(
            near(px(&before, fx.corner(&p, 0, 2)), opaque(FOREGROUND), 2),
            "{api:?}: block cursor before the preedit"
        );
        p.preedit = Some(PreeditOverlay {
            row: 0,
            cells: vec![
                PreeditOverlayCell {
                    col: 2,
                    width: 1,
                    text: "a".to_owned(),
                    active: false,
                },
                PreeditOverlayCell {
                    col: 3,
                    width: 1,
                    text: "b".to_owned(),
                    active: false,
                },
            ],
            caret_col: None,
        });
        let (_, img) = fx.draw(&snap, &p);
        let m = fx.metrics;
        let underline = |col: u32| {
            (col * m.width..(col + 1) * m.width)
                .filter(|&x| luma(px(&img, (x, m.underline_position))) > 120)
                .count()
        };
        assert!(
            underline(2) >= (m.width / 2) as usize && underline(3) >= (m.width / 2) as usize,
            "{api:?}: underline under the preedit"
        );
        assert!(
            fx.in_cell(&p, &img, 0, 2, |c| luma(c) > 120) > underline(2),
            "{api:?}: 'a' inked above its underline"
        );
        assert!(
            near(px(&img, fx.corner(&p, 0, 2)), opaque(BACKGROUND), 2),
            "{api:?}: no block cursor under the preedit"
        );
    }
}

/// A soft-wrapped link is underlined on every row it covers, and only under
/// its own cells.
#[test]
fn a_two_row_link_is_underlined_on_both_rows() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", POINTS);
        let mut term = fx.terminal(2, 8);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"abcdefghij");
        let mut params = fx.params(&snap);
        params.hovered_url = vec![(0, 5, 8), (1, 0, 2)];
        let (_, img) = fx.draw(&snap, &params);
        let m = fx.metrics;
        let lit = |row: u32, col: u32| {
            let y = row * m.height + m.underline_position;
            (col * m.width..(col + 1) * m.width)
                .filter(|&x| luma(px(&img, (x, y))) > 120)
                .count() as u32
        };
        for (row, col) in [(0, 5), (0, 7), (1, 0), (1, 1)] {
            assert!(
                lit(row, col) >= m.width / 2,
                "{api:?}: no underline under ({row}, {col})"
            );
        }
        for (row, col) in [(0, 4), (1, 2)] {
            assert!(
                lit(row, col) < m.width / 2,
                "{api:?}: underline under ({row}, {col})"
            );
        }
    }
}

/// Two matches of "foo", the second the current one: black on soft yellow, black on peach.
#[test]
fn search_matches_and_selected_match_colours() {
    let scene = Scene {
        name: "search_matches_and_selected_match_colours",
        family: "Fira Code",
        rows: 1,
        cols: 12,
        bytes: b"foo bar foo",
        kitty: false,
    };
    run(
        scene,
        |s, _| {
            highlight(
                s,
                &[((0, 0), (0, 2)), ((0, 8), (0, 10))],
                Some(((0, 8), (0, 10))),
            )
        },
        |fx, p, img| {
            assert!(
                near(px(img, fx.corner(p, 0, 0)), opaque(MATCH_BG), 2),
                "match box"
            );
            assert!(
                near(px(img, fx.corner(p, 0, 8)), opaque(SELECTED_BG), 2),
                "current match box"
            );
            assert!(
                near(px(img, fx.corner(p, 0, 4)), opaque(BACKGROUND), 2),
                "'bar' has no box"
            );
            assert!(
                fx.in_cell(p, img, 0, 0, |c| luma(c) < 60) > 0,
                "black 'f' on the match"
            );
            assert!(
                fx.in_cell(p, img, 0, 8, |c| luma(c) < 60) > 0,
                "black 'f' on the current match"
            );
        },
    );
}

/// The user's selection draws over both kinds of box.
#[test]
fn search_match_under_user_selection() {
    let scene = Scene {
        name: "search_match_under_user_selection",
        family: "Fira Code",
        rows: 1,
        cols: 12,
        bytes: b"foo bar foo",
        kitty: false,
    };
    run(
        scene,
        |s, _| {
            highlight(
                s,
                &[((0, 0), (0, 2)), ((0, 8), (0, 10))],
                Some(((0, 8), (0, 10))),
            );
            s.set_selection(Some(((0, 1), (0, 9))));
        },
        |fx, p, img| {
            assert!(
                near(px(img, fx.corner(p, 0, 0)), opaque(MATCH_BG), 2),
                "unselected part of the match"
            );
            assert!(
                px(img, fx.corner(p, 0, 1))[2] > MATCH_BG[2] + 20,
                "selection tint over the match box"
            );
            assert!(
                px(img, fx.corner(p, 0, 9))[2] > SELECTED_BG[2] + 20,
                "selection tint over the current match box"
            );
            assert!(
                near(px(img, fx.corner(p, 0, 10)), opaque(SELECTED_BG), 2),
                "unselected part of the current match"
            );
        },
    );
}

/// A match across a soft wrap is boxed on both rows it covers.
#[test]
fn search_match_across_a_soft_wrap() {
    let scene = Scene {
        name: "search_match_across_a_soft_wrap",
        family: "Fira Code",
        rows: 2,
        cols: 6,
        bytes: b"abcdefghij",
        kitty: false,
    };
    run(
        scene,
        |s, _| highlight(s, &[((0, 4), (1, 1))], Some(((0, 4), (1, 1)))),
        |fx, p, img| {
            for (row, col) in [(0, 4), (0, 5), (1, 0), (1, 1)] {
                assert!(
                    near(px(img, fx.corner(p, row, col)), opaque(SELECTED_BG), 2),
                    "box on ({row}, {col})"
                );
            }
            for (row, col) in [(0, 3), (1, 2)] {
                assert!(
                    near(px(img, fx.corner(p, row, col)), opaque(BACKGROUND), 2),
                    "no box on ({row}, {col})"
                );
            }
        },
    );
}

/// A match ending on an emoji's first half covers its spacer; a current match on an emoji
/// keeps the emoji's colours.
#[test]
fn search_match_on_wide_char_and_emoji() {
    let scene = Scene {
        name: "search_match_on_wide_char_and_emoji",
        family: "Fira Code",
        rows: 1,
        cols: 6,
        bytes: "😀😀 a".as_bytes(),
        kitty: false,
    };
    run(
        scene,
        |s, _| {
            highlight(
                s,
                &[((0, 0), (0, 0)), ((0, 2), (0, 3))],
                Some(((0, 2), (0, 3))),
            )
        },
        |fx, p, img| {
            assert!(
                fx.in_cell(p, img, 0, 1, |c| near(c, opaque(MATCH_BG), 2)) > 0,
                "the box covers the spacer half"
            );
            assert!(
                fx.in_cell(p, img, 0, 3, |c| near(c, opaque(SELECTED_BG), 2)) > 0,
                "current match box on the second emoji"
            );
            assert!(
                near(px(img, fx.corner(p, 0, 4)), opaque(BACKGROUND), 2),
                "the blank after has no box"
            );
            let emoji_ink = |c: [u8; 4]| {
                let (hi, lo) = (
                    c.iter().take(3).max().copied().unwrap_or(0),
                    c.iter().take(3).min().copied().unwrap_or(0),
                );
                hi - lo > 80 && !near(c, opaque(MATCH_BG), 30)
            };
            assert!(
                fx.in_cell(p, img, 0, 0, emoji_ink) + fx.in_cell(p, img, 0, 1, emoji_ink) > 20,
                "the emoji keeps its colours"
            );
        },
    );
}

/// A match whose edge falls inside a ligature: the box covers only the match's cells, and the
/// ligature, anchored inside the match, is drawn in the match fg.
#[test]
fn search_match_edge_inside_a_ligature() {
    let scene = Scene {
        name: "search_match_edge_inside_a_ligature",
        family: "Fira Code",
        rows: 1,
        cols: 6,
        bytes: b"a==>b",
        kitty: false,
    };
    run(
        scene,
        |s, _| highlight(s, &[((0, 2), (0, 4))], None),
        |fx, p, img| {
            assert!(
                near(px(img, fx.corner(p, 0, 1)), opaque(BACKGROUND), 2),
                "no box before the match"
            );
            assert!(
                near(px(img, fx.corner(p, 0, 4)), opaque(MATCH_BG), 2),
                "box on 'b'"
            );
            assert!(
                fx.in_cell(p, img, 0, 2, |c| luma(c) < 60) > 0,
                "black ligature ink over the box"
            );
        },
    );
}

/// The font picker's sample: Nerd icons from the bundled symbols font, Powerline separators
/// at full cell height, the box-drawing frame unbroken.
#[cfg(feature = "bundled-nerd-symbols")]
#[test]
fn font_preview_sample() {
    use tililix_render::preview::{FONT_PREVIEW_COLS, FONT_PREVIEW_ROWS, FONT_PREVIEW_SAMPLE};
    let scene = Scene {
        name: "font_preview_sample",
        family: "Fira Code",
        rows: FONT_PREVIEW_ROWS,
        cols: FONT_PREVIEW_COLS,
        bytes: FONT_PREVIEW_SAMPLE,
        kitty: false,
    };
    run(scene, no_tweak, |fx, p, img| {
        let m = fx.metrics;
        // Row 0: the separator at col 13 meets the top and bottom of its cell in the colour
        // of the segment it closes (col 12's background).
        let segment = px(img, fx.center(p, 0, 12));
        for y in [1, m.height - 2] {
            assert!(
                near(px(img, (13 * m.width, y)), segment, 8),
                "separator edge at y={y}"
            );
        }
        // Icons have ink: folder and Rust on row 1, the branch on row 0's green segment.
        let background = opaque(BACKGROUND);
        for col in [0, 7] {
            assert!(
                fx.in_cell(p, img, 1, col, |c| !near(c, background, 40)) > 4,
                "icon at row 1, col {col}"
            );
        }
        let green = px(img, fx.center(p, 0, 14));
        assert!(
            fx.in_cell(p, img, 0, 15, |c| !near(c, green, 40)) > 4,
            "branch icon"
        );
        // Row 4: the frame's top line runs unbroken from the corner to col 41.
        let mid = 4 * m.height + m.height / 2;
        for x in m.width / 2 + 3..41 * m.width {
            assert!(
                (mid - 3..=mid + 3).any(|y| luma(px(img, (x, y))) > 150),
                "gap in the frame at x={x}"
            );
        }
    });
}
