//! The moved cursor in the uniform blocks: layers and Ghostty-style inputs see this frame's
//! moved cursor, buffers last frame's, and `iPreviousCursor` moves only on a real cursor
//! change, never on a shift alone. Without letter moves the values are the real cursor.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/moves.rs"]
mod moves;

use fixture::{px, refresh, Fixture};
use moves::stack;
use tililix_render::frame::FrameRenderer;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::CursorStyle;
use tililix_vt::snapshot::Snapshot;

const ROWS: usize = 3;
const COLS: usize = 10;
/// Cell (5, 0) moves right by STEP × (1 + ⌊iTime⌋) device px (the probe's `8.0`).
const STEP: f32 = 8.0;

/// Left half: red = the buffer saw `BUFn` in both `iCurrentCursor` and `tililixCursorMoved`,
/// green = `iCurrentCursor` is `CURn`, blue = `tililixCursorMoved` is `CURn`. Right half:
/// red = `iPreviousCursor` is `PREVn`. n = `iFrame` − 1.
const PROBE: &str = r#"#pragma tililix
#pragma tililix buffer A size 1x1
float near4(vec4 a, vec4 b) { return all(lessThan(abs(a - b), vec4(0.5))) ? 1.0 : 0.0; }
vec4 pick(vec4 a, vec4 b, vec4 c) { return iFrame <= 1 ? a : (iFrame == 2 ? b : c); }
vec2 moveLetter(ivec2 cell) {
    return cell == ivec2(5, 0) ? vec2(8.0 * (1.0 + floor(iTime)), 0.0) : vec2(0.0);
}
vec4 bufferA(vec2 fragCoord) {
    vec4 want = pick(BUF0, BUF1, BUF2);
    return vec4(near4(iCurrentCursor, want), near4(tililixCursorMoved, want), 0.0, 1.0);
}
vec4 front(vec2 fragCoord, vec4 picture) {
    if (fragCoord.x < iResolution.x * 0.5) {
        vec4 seen = texelFetch(BufferA, ivec2(0), 0);
        vec4 cur = pick(CUR0, CUR1, CUR2);
        return vec4(seen.r * seen.g, near4(iCurrentCursor, cur), near4(tililixCursorMoved, cur), 1.0);
    }
    return vec4(near4(iPreviousCursor, pick(PREV0, PREV1, PREV2)), 0.0, 0.0, 1.0);
}
"#;

/// Without letter moves: white where both cursor inputs are `REAL`.
const STILL: &str = r#"#pragma tililix
float near4(vec4 a, vec4 b) { return all(lessThan(abs(a - b), vec4(0.5))) ? 1.0 : 0.0; }
vec4 front(vec2 fragCoord, vec4 picture) {
    return vec4(near4(iCurrentCursor, REAL), near4(tililixCursorMoved, REAL), 1.0, 1.0);
}
"#;

/// Ghostty's vector of a block cursor at (row, col): left, y up from the cell area's bottom,
/// width, height.
fn real(fx: &Fixture, row: u32, col: u32) -> [f32; 4] {
    let m = fx.metrics;
    let height = ROWS as u32 * m.height;
    [
        (col * m.width) as f32,
        (height - row * m.height) as f32,
        m.width as f32,
        m.height as f32,
    ]
}

fn right(v: [f32; 4], dx: f32) -> [f32; 4] {
    [v[0] + dx, v[1], v[2], v[3]]
}

fn glsl(v: [f32; 4]) -> String {
    format!("vec4({:.1}, {:.1}, {:.1}, {:.1})", v[0], v[1], v[2], v[3])
}

/// Draws `text` over frames of (pane time ms, bytes fed first); returns each frame's
/// (left-half, right-half) probe pixels.
fn run(
    api: GlApi,
    text: impl Fn(&Fixture) -> String,
    frames: &[(u64, &[u8])],
) -> Vec<([u8; 4], [u8; 4])> {
    let mut fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.terminal(ROWS, COLS);
    let mut snap = Snapshot::new();
    let stack = stack(&fx, &[text(&fx)]);
    let mut out = Vec::new();
    for (seq, &(ms, bytes)) in frames.iter().enumerate() {
        refresh(&mut term, &mut snap, bytes);
        let mut p = fx.params(&snap);
        p.cursor_visible = true;
        p.cursor_style = CursorStyle::Block;
        p.shader = stack.at(seq as u64 + 1, ms);
        let (_, img) = fx.draw_shaded(&snap, &p, &stack.steps);
        out.push((px(&img, (2, 2)), px(&img, (img.width - 3, 2))));
    }
    out
}

/// Cursor on the moving cell (5, 0) at 0 s and 1 s, then on the still cell (2, 1) at 2 s.
fn track(api: GlApi) -> Vec<([u8; 4], [u8; 4])> {
    let text = |fx: &Fixture| {
        let (r0, r1) = (real(fx, 0, 5), real(fx, 1, 2));
        let (s1, s2) = (right(r0, STEP), right(r0, 2.0 * STEP));
        let zero = [0.0; 4];
        [
            ("BUF0", r0),
            ("BUF1", s1),
            ("BUF2", s2),
            ("CUR0", s1),
            ("CUR1", s2),
            ("CUR2", r1),
            ("PREV0", zero),
            ("PREV1", zero),
            ("PREV2", s2),
        ]
        .iter()
        .fold(PROBE.to_owned(), |t, (name, v)| t.replace(name, &glsl(*v)))
    };
    run(
        api,
        text,
        &[
            (0, &b"\x1b[1;6H"[..]),
            (1000, &b""[..]),
            (2000, &b"\x1b[2;3H"[..]),
        ],
    )
}

#[test]
fn tililix_cursor_track_layers_see_this_frame_and_buffers_the_last() {
    for api in apis_under_test() {
        for (i, (left, _)) in track(api).into_iter().enumerate() {
            assert_eq!(
                left,
                [255, 255, 255, 255],
                "{api:?} frame {}: red = buffers saw last frame's moved cursor, green = \
                 iCurrentCursor, blue = tililixCursorMoved",
                i + 1
            );
        }
    }
}

#[test]
fn tililix_cursor_track_previous_moves_only_on_a_real_change() {
    for api in apis_under_test() {
        for (i, (_, right)) in track(api).into_iter().enumerate() {
            assert_eq!(
                right,
                [255, 0, 0, 255],
                "{api:?} frame {}: iPreviousCursor",
                i + 1
            );
        }
    }
}

#[test]
fn tililix_cursor_track_without_letter_moves_is_the_real_cursor() {
    for api in apis_under_test() {
        let text = |fx: &Fixture| STILL.replace("REAL", &glsl(real(fx, 0, 5)));
        let frames = run(api, text, &[(0, &b"\x1b[1;6H"[..]), (1000, &b""[..])]);
        for (i, (left, _)) in frames.into_iter().enumerate() {
            assert_eq!(left, [255, 255, 255, 255], "{api:?} frame {}", i + 1);
        }
    }
}

/// A Ghostty pass copying its input.
const GHOSTTY_COPY: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = texture(iChannel0, fragCoord / iResolution.xy);
}
";

/// Letter moves and a warp: every move target is in use.
const MOVES_AND_WARP: &str = "#pragma tililix
vec2 moveLetter(ivec2 cell) { return vec2(1.0, 0.0); }
vec2 warp(vec2 fragCoord) { return fragCoord; }
";

#[test]
fn tililix_cursor_track_leaving_the_tililix_path_frees_the_move_targets() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(ROWS, COLS);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"ab");
        let moving = stack(&fx, &[MOVES_AND_WARP]);
        let ghostty = stack(&fx, &[GHOSTTY_COPY]);
        let mut p = fx.params(&snap);
        fx.draw(&snap, &p);
        let unshaded = fx.renderer.memory().textures;
        p.shader = ghostty.at(1, 0);
        fx.draw_shaded(&snap, &p, &ghostty.steps);
        let ghostty_only = fx.renderer.memory().textures;
        p.shader = moving.at(2, 0);
        fx.draw_shaded(&snap, &p, &moving.steps);
        assert!(
            fx.renderer.memory().textures > ghostty_only,
            "{api:?}: the moves frame holds its targets"
        );
        p.shader = ghostty.at(3, 0);
        fx.draw_shaded(&snap, &p, &ghostty.steps);
        assert_eq!(
            fx.renderer.memory().textures,
            ghostty_only,
            "{api:?}: a Ghostty-only frame frees the move targets"
        );
        p.shader = moving.at(4, 0);
        fx.draw_shaded(&snap, &p, &moving.steps);
        p.shader = None;
        fx.draw(&snap, &p);
        assert_eq!(
            fx.renderer.memory().textures,
            unshaded,
            "{api:?}: an unshaded frame frees the move targets"
        );
    }
}

/// Red = `iPreviousCursor` is `PREV`, green = the buffer saw `iCurrentCursor` = `BUF`, on
/// the frame after an unshaded pause.
const RESUME: &str = r#"#pragma tililix
#pragma tililix buffer A size 1x1
float near4(vec4 a, vec4 b) { return all(lessThan(abs(a - b), vec4(0.5))) ? 1.0 : 0.0; }
vec2 moveLetter(ivec2 cell) {
    return cell == ivec2(5, 0) ? vec2(8.0, 0.0) : vec2(0.0);
}
vec4 bufferA(vec2 fragCoord) {
    return vec4(near4(iCurrentCursor, BUF), 0.0, 0.0, 1.0);
}
vec4 front(vec2 fragCoord, vec4 picture) {
    return vec4(near4(iPreviousCursor, PREV), texelFetch(BufferA, ivec2(0), 0).r, 0.0, 1.0);
}
"#;

#[test]
fn tililix_cursor_track_a_pause_leaves_no_stale_moved_cursor() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(ROWS, COLS);
        let mut snap = Snapshot::new();
        let (r0, r1) = (real(&fx, 0, 5), real(&fx, 1, 2));
        let text = RESUME.replace("PREV", &glsl(r0)).replace("BUF", &glsl(r1));
        let moving = stack(&fx, &[text]);
        refresh(&mut term, &mut snap, b"\x1b[1;6H");
        let mut p = fx.params(&snap);
        p.cursor_visible = true;
        p.shader = moving.at(1, 0);
        fx.draw_shaded(&snap, &p, &moving.steps);
        p.shader = None;
        fx.draw(&snap, &p);
        refresh(&mut term, &mut snap, b"\x1b[2;3H");
        let mut p = fx.params(&snap);
        p.cursor_visible = true;
        p.shader = moving.at(2, 1000);
        let (_, img) = fx.draw_shaded(&snap, &p, &moving.steps);
        assert_eq!(
            px(&img, (2, 2)),
            [255, 255, 0, 255],
            "{api:?}: red = iPreviousCursor is the real previous cursor, green = buffers \
             saw the real current one, not last moved values from before the pause"
        );
    }
}

/// Every cell moves half a pixel up. Red = the cursor picture covers the row just under
/// `iCurrentCursor`'s top edge, green = it leaves the row just above it empty.
const HALF_UP: &str = r#"#pragma tililix
vec2 moveLetter(ivec2 cell) { return vec2(0.0, 0.5); }
vec4 front(vec2 fragCoord, vec4 picture) {
    ivec2 top = ivec2(iCurrentCursor.xy) + ivec2(1, 0);
    float inside = texelFetch(tililixCursor, top - ivec2(0, 1), 0).a;
    float above = texelFetch(tililixCursor, top, 0).a;
    return vec4(step(0.5, inside), 1.0 - step(0.5, above), 0.0, 1.0);
}
"#;

#[test]
fn tililix_cursor_track_rounds_a_half_pixel_like_the_glyphs() {
    for api in apis_under_test() {
        let frames = run(api, |_| HALF_UP.to_owned(), &[(0, &b"\x1b[2;3H"[..])]);
        assert_eq!(
            frames[0].0,
            [255, 255, 0, 255],
            "{api:?}: the moved cursor quad and the drawn cursor agree"
        );
    }
}

/// Cell (5, 0) gets an infinite x shift and a NaN y shift. Red = `iCurrentCursor` is still
/// `REAL`, green = the cursor is drawn on its own cell.
const NOT_FINITE: &str = r#"#pragma tililix
float near4(vec4 a, vec4 b) { return all(lessThan(abs(a - b), vec4(0.5))) ? 1.0 : 0.0; }
vec2 moveLetter(ivec2 cell) {
    float inf = 1.0 / (iTime * 0.0);
    return cell == ivec2(5, 0) ? vec2(inf, inf - inf) : vec2(0.0);
}
vec4 front(vec2 fragCoord, vec4 picture) {
    vec4 real = REAL;
    float drawn = texelFetch(tililixCursor, ivec2(real.xy) + ivec2(1, -1), 0).a;
    return vec4(near4(iCurrentCursor, real), step(0.5, drawn), 0.0, 1.0);
}
"#;

#[test]
fn tililix_cursor_track_a_non_finite_shift_moves_nothing() {
    for api in apis_under_test() {
        let text = |fx: &Fixture| NOT_FINITE.replace("REAL", &glsl(real(fx, 0, 5)));
        let frames = run(api, text, &[(0, &b"\x1b[1;6H"[..])]);
        assert_eq!(
            frames[0].0,
            [255, 255, 0, 255],
            "{api:?}: red = the moved cursor stays real, green = the cursor stays drawn"
        );
    }
}

/// Cell (5, 0) moves 8 px down. Red = `iCurrentCursor`, green = `tililixCursorMoved` are
/// `MOVED`, blue = the cursor picture is drawn at that quad's top-left.
const DOWN: &str = r#"#pragma tililix
float near4(vec4 a, vec4 b) { return all(lessThan(abs(a - b), vec4(0.5))) ? 1.0 : 0.0; }
vec2 moveLetter(ivec2 cell) { return cell == ivec2(5, 0) ? vec2(0.0, -8.0) : vec2(0.0); }
vec4 front(vec2 fragCoord, vec4 picture) {
    vec4 moved = MOVED;
    float drawn = texelFetch(tililixCursor, ivec2(moved.xy) + ivec2(1, -1), 0).a;
    return vec4(near4(iCurrentCursor, moved), near4(tililixCursorMoved, moved), step(0.5, drawn), 1.0);
}
"#;

#[test]
fn tililix_cursor_track_follows_a_vertical_shift() {
    for api in apis_under_test() {
        let text = |fx: &Fixture| {
            let r = real(fx, 0, 5);
            DOWN.replace("MOVED", &glsl([r[0], r[1] - 8.0, r[2], r[3]]))
        };
        let frames = run(api, text, &[(0, &b"\x1b[1;6H"[..])]);
        assert_eq!(frames[0].0, [255, 255, 255, 255], "{api:?}");
    }
}
