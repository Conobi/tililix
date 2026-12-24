//! An animation sent the way `kitten icat` sends a GIF (one `a=T` image, then one blended `a=f`
//! frame per further frame, each a zlib-compressed rectangle over the previous frame) plays every
//! frame at the gap the program asked for.

use std::num::NonZeroU64;

use miniz_oxide::deflate::compress_to_vec_zlib;
use tililix_engine::effects::{Answer, DrainBudget, Effect, Effects, Request};
use tililix_engine::engine::{Engine, HostConfig, HostInfo};
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::decode;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::FileAnswer;
use tililix_engine::graphics::rig::fakes::b64;
use tililix_engine::graphics::store::GraphicsConfig;
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::readers::frame::{Frame, ViewRequest};
use tililix_engine::storage::Size;

const ROWS: u16 = 40;
const COLS: u16 = 120;
const CELL: (u32, u32) = (10, 20);
/// The image of a 1200 x 768 GIF.
const SIDE: (u32, u32) = (1200, 768);
const FRAMES: u32 = 12;
const GAP_MS: u64 = 70;
/// Noise sprites per frame, tuned so a frame is about 28 KB on the wire, as in a 1200 x 768 nyan-cat GIF.
const SPRITES: u32 = 1000;

/// Deterministic noise: sprites on a flat background compress to tens of kilobytes, as a GIF
/// frame does.
fn rgb_frame(w: u32, h: u32, colour: [u8; 3], seed: u32) -> Vec<u8> {
    let mut px = colour.repeat((w * h) as usize);
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    for _ in 0..SPRITES {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let (sx, sy) = (
            state % w.saturating_sub(8),
            (state >> 12) % h.saturating_sub(8),
        );
        for y in sy..sy + 8 {
            for x in sx..sx + 8 {
                let i = ((y * w + x) * 3) as usize;
                px[i] = px[i].wrapping_add((state >> 3) as u8);
            }
        }
    }
    px
}

fn payload(w: u32, h: u32, colour: [u8; 3], seed: u32) -> String {
    let zipped = compress_to_vec_zlib(&rgb_frame(w, h, colour, seed), 6);
    String::from_utf8(b64(&zipped)).expect("ascii")
}

/// The colour frame `k` paints, distinct for every frame.
fn colour(k: u32) -> [u8; 3] {
    [20 * k as u8 + 10, 255 - 20 * k as u8, 90]
}

/// What `kitten icat` writes for a GIF of `FRAMES` frames of `GAP_MS`.
fn kitten_stream() -> Vec<u8> {
    let mut out = String::new();
    let apc = |out: &mut String, keys: &str, data: &str| {
        out.push_str("\x1b_G");
        out.push_str(keys);
        if !data.is_empty() {
            out.push(';');
            out.push_str(data);
        }
        out.push_str("\x1b\\");
    };
    let (iw, ih) = SIDE;
    apc(
        &mut out,
        &format!("a=T,q=2,f=24,o=z,s={iw},v={ih},I=7"),
        &payload(iw, ih, colour(0), 0),
    );
    apc(&mut out, &format!("a=a,v=1,r=1,I=7,z={GAP_MS}"), "");
    for k in 1..FRAMES {
        // A rectangle a little smaller than the image, shrinking with the frame as in a real GIF.
        let (w, h, x, y) = (iw - 40 - 4 * k, ih - 30 - 2 * k, 2 * k, 20);
        apc(
            &mut out,
            &format!("a=f,q=2,f=24,o=z,s={w},v={h},x={x},y={y},c={k},I=7,z={GAP_MS}"),
            &payload(w, h, colour(k), k),
        );
        if k == 1 {
            apc(&mut out, &format!("a=a,s=2,v=1,r=1,I=7,z={GAP_MS}"), "");
        }
    }
    apc(&mut out, &format!("a=a,s=3,v=1,r=1,I=7,z={GAP_MS}"), "");
    out.into_bytes()
}

fn engine() -> Engine {
    engine_with(GraphicsLimits::default())
}

fn engine_with(limits: GraphicsLimits) -> Engine {
    let size = Size {
        rows: ROWS,
        cols: COLS,
    };
    let mut host = HostConfig::product_seeded(size, NonZeroU64::MIN);
    let limits = limits.validated().expect("limits");
    host.graphics = Some(
        GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits).expect("config"),
    );
    let mut live = host.live;
    live.cell_px = CELL;
    let mut e = Engine::new(HostInfo::new(host).expect("host"), ValidatedLimits::DEFAULT);
    e.update_host(live).expect("host");
    e
}

/// Feeds `bytes`, decoding images in place as the widget's runtime does.
fn feed(e: &mut Engine, bytes: &[u8]) {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let mut rest = bytes;
    loop {
        let fed = e.feed(rest, &mut fx);
        rest = &rest[fed.consumed..];
        let Some(id) = fed.suspended else { return };
        let request = fx.drain().find_map(|x| match x {
            Effect::Request(i, r) if i == id => Some(r),
            _ => None,
        });
        let answer = match request {
            Some(Request::Decode(job)) => Answer::Decode(decode::run(job)),
            _ => Answer::File(FileAnswer::Failed),
        };
        e.answer(id, answer, &mut fx);
    }
}

#[test]
fn a_kitten_gif_plays_every_frame_at_its_own_gap() {
    let mut e = engine();
    let stream = kitten_stream();
    assert!(
        (250_000..400_000).contains(&stream.len()),
        "frames of this size on the wire are the case that failed: {} bytes",
        stream.len()
    );
    feed(&mut e, &stream);

    // Two laps on the clock the widget keeps: tick, capture, note when the shown picture changes.
    let mut frame = Frame::new();
    let (mut last, mut changes) = (None, Vec::new());
    for t in 0..=2 * u64::from(FRAMES) * GAP_MS {
        e.kitty_tick(t);
        frame
            .begin(e.frame_inputs(t), ViewRequest::follow(ROWS))
            .expect("capture")
            .complete();
        let shown = frame.kitty().images.first().map(|i| {
            let at = ((SIDE.1 / 2) * SIDE.0 + SIDE.0 / 2) as usize * 4;
            i.rgba.bytes[at + 1] // green: the noise only touches red
        });
        if shown != last {
            changes.push((t, shown.expect("the image is shown")));
            last = shown;
        }
    }
    let colours: Vec<u8> = changes.iter().map(|c| c.1).collect();
    let expected: Vec<u8> = (0..2 * FRAMES).map(|k| colour(k % FRAMES)[1]).collect();
    assert_eq!(
        colours[..expected.len().min(colours.len())],
        expected[..expected.len().min(colours.len())],
        "the frames shown, in order: every one of the {FRAMES}, then the loop again"
    );
    for pair in changes.windows(2) {
        assert_eq!(pair[1].0 - pair[0].0, GAP_MS, "gap between {pair:?}");
    }
}

/// The replies the engine queued since the last call, as text.
fn replies(e: &mut Engine) -> String {
    let text: Vec<u8> = e.replies().flatten().copied().collect();
    let n = e.replies().count();
    e.consume_replies(n);
    String::from_utf8_lossy(&text).into_owned()
}

#[test]
fn repeated_blends_from_small_compressed_payloads_are_refused() {
    // The main meter is made roomy so that only the per-pixel frame-work pool can refuse.
    let mut e = engine_with(
        GraphicsLimits::default()
            .with_work_burst(1 << 40)
            .with_work_cap(1 << 40),
    );
    let (iw, ih) = SIDE;
    // A flat full-size image and a second frame, then the same full-size rectangle again and
    // again over that frame: each payload is a few kilobytes of zlib but blends 920,000 pixels.
    let flat = |k: u8| {
        let zipped = compress_to_vec_zlib(&vec![k; (iw * ih * 3) as usize], 6);
        String::from_utf8(b64(&zipped)).expect("ascii")
    };
    let mut setup = format!("\x1b_Ga=T,q=2,f=24,o=z,s={iw},v={ih},i=9;{}\x1b\\", flat(1));
    setup += &format!(
        "\x1b_Ga=f,q=2,f=24,o=z,s={iw},v={ih},c=1,i=9,z=40;{}\x1b\\",
        flat(2)
    );
    feed(&mut e, setup.as_bytes());
    let edit = format!(
        "\x1b_Ga=f,q=0,f=24,o=z,s={iw},v={ih},r=2,i=9;{}\x1b\\",
        flat(3)
    );
    let mut first_busy = None;
    for n in 0..200 {
        feed(&mut e, edit.as_bytes());
        if replies(&mut e).contains("EBUSY") {
            first_busy = Some(n);
            break;
        }
    }
    let n = first_busy.expect("a flood of full-size blends is cut by the meter");
    assert!(n >= 1, "the first edit is within the burst");
}

const CW: u32 = 96;
const CH: u32 = 64;

/// Canvas `k` of a small animation: a flat background with a 20 x 12 sprite that moves and
/// changes colour every frame, and a 3 x 3 star that appears in odd frames.
fn canvas(k: u32) -> Vec<u8> {
    let mut px = [0, 48, 100].repeat((CW * CH) as usize);
    let mut paint = |x0: u32, y0: u32, w: u32, h: u32, c: [u8; 3]| {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let i = ((y * CW + x) * 3) as usize;
                px[i..i + 3].copy_from_slice(&c);
            }
        }
    };
    paint(5 * k, 20 + (k % 3) * 4, 20, 12, [200, (20 * k) as u8, 40]);
    if k % 2 == 1 {
        paint(70, 6 + k, 3, 3, [255, 255, 255]);
    }
    px
}

/// The stream `kitten icat` writes for canvases 0..12: `a=T` for the first, then for each next
/// one a rectangle (the bounding box of what changed) over the previous, `c=` naming it, as
/// `f=24` or, on odd frames, as `f=32` (kitten leaves `f` out for those).
fn diff_stream() -> Vec<u8> {
    let mut out = String::new();
    let apc = |out: &mut String, keys: &str, data: &str| {
        out.push_str(&format!("\x1b_G{keys};{data}\x1b\\"));
    };
    let z = |bytes: &[u8]| String::from_utf8(b64(&compress_to_vec_zlib(bytes, 6))).expect("ascii");
    apc(
        &mut out,
        &format!("a=T,q=2,f=24,o=z,s={CW},v={CH},I=7"),
        &z(&canvas(0)),
    );
    out.push_str(&format!("\x1b_Ga=a,v=1,r=1,I=7,z={GAP_MS}\x1b\\"));
    for k in 1..FRAMES {
        let (prev, next) = (canvas(k - 1), canvas(k));
        let changed: Vec<(u32, u32)> = (0..CW * CH)
            .filter(|&i| {
                prev[(i * 3) as usize..(i * 3 + 3) as usize]
                    != next[(i * 3) as usize..(i * 3 + 3) as usize]
            })
            .map(|i| (i % CW, i / CW))
            .collect();
        let (x0, x1) = changed
            .iter()
            .fold((CW, 0), |(a, b), p| (a.min(p.0), b.max(p.0)));
        let (y0, y1) = changed
            .iter()
            .fold((CH, 0), |(a, b), p| (a.min(p.1), b.max(p.1)));
        let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
        let mut rect = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = ((y * CW + x) * 3) as usize;
                rect.extend_from_slice(&next[i..i + 3]);
                if k % 2 == 1 {
                    rect.push(255);
                }
            }
        }
        let format = if k % 2 == 1 { "" } else { "f=24," };
        let place = format!(
            "{}{}",
            if x0 > 0 {
                format!("x={x0},")
            } else {
                String::new()
            },
            if y0 > 0 {
                format!("y={y0},")
            } else {
                String::new()
            }
        );
        apc(
            &mut out,
            &format!("a=f,q=2,{format}o=z,s={w},v={h},{place}c={k},I=7,z={GAP_MS}"),
            &z(&rect),
        );
        if k == 1 {
            out.push_str(&format!("\x1b_Ga=a,s=2,v=1,r=1,I=7,z={GAP_MS}\x1b\\"));
        }
    }
    out.push_str(&format!("\x1b_Ga=a,s=3,v=1,r=1,I=7,z={GAP_MS}\x1b\\"));
    out.into_bytes()
}

#[test]
fn every_composed_frame_equals_the_canvas_the_frames_were_cut_from() {
    let mut e = engine();
    feed(&mut e, &diff_stream());
    let mut frame = Frame::new();
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for t in 0..u64::from(FRAMES) * GAP_MS {
        e.kitty_tick(t);
        frame
            .begin(e.frame_inputs(t), ViewRequest::follow(ROWS))
            .expect("capture")
            .complete();
        let image = frame.kitty().images.first().expect("the image is shown");
        if seen.last().is_none_or(|last| *last != image.rgba.bytes[..]) {
            seen.push(image.rgba.bytes.to_vec());
        }
    }
    assert_eq!(seen.len(), FRAMES as usize, "every frame is shown once");
    for (k, shown) in seen.iter().enumerate() {
        let expected: Vec<u8> = canvas(k as u32)
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        let wrong = shown
            .chunks(4)
            .zip(expected.chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            wrong, 0,
            "frame {k}: pixels that differ from the source canvas"
        );
    }
}
