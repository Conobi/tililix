//! Fuzz target for animation: random frame, control, compose, delete, visibility and clock
//! commands against a pane on a small pool. After every step the store's invariants hold and
//! the pool's books balance; after the last the pool is back at zero.

use tililix_engine::graphics::animation::AnimStats;
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::ImageId;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::response::KittyResponse;
use tililix_engine::graphics::rig::fakes::{b64, FakeRequests};
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::graphics::store::{GraphicsConfig, GraphicsState};
use tililix_engine::graphics::streams::{ApcCx, KittyStreams};
use tililix_engine::parser::{StreamEvent, StreamKind, Terminator};
use tililix_engine::storage::ScreenKey;

/// One APC `G` fed as the parser delivers it: `Begin`, one `Data`, `End`.
fn feed(
    state: &mut GraphicsState,
    scr: &mut FakeScreen,
    streams: &mut KittyStreams,
    requests: &mut FakeRequests,
    bytes: &[u8],
) {
    let mut host = state.host(scr, None, FileMediums::Off);
    let mut sink = |_: KittyResponse| {};
    let mut cx = ApcCx {
        host: &mut host,
        requests,
        reply: &mut sink,
    };
    streams.apc_event(StreamEvent::Begin(StreamKind::ApcKitty), &mut cx);
    streams.apc_event(StreamEvent::Data(bytes), &mut cx);
    streams.apc_event(StreamEvent::End(Terminator::St), &mut cx);
}

/// Base64 of a solid `w` x `h` RGBA payload of byte `v`.
fn payload(w: u32, h: u32, v: u8) -> String {
    String::from_utf8(b64(&vec![v; (w * h * 4) as usize])).expect("ascii")
}

/// Small enough to collide on purpose, extreme enough to wrap.
const EDGE: [u32; 6] = [0, 1, 2, 3, u32::MAX, u32::MAX - 1];
const GAPS: [i32; 7] = [0, 1, 40, -1, 100_000, i32::MIN, i32::MAX];

/// The command a fuzz step stands for (`kind` 0 to 7; the others are not commands).
fn command(kind: u8, a: u8, b: u8, c: u8) -> String {
    let id = 1 + u32::from(a) % 3;
    let pick = |n: u8| EDGE[usize::from(n) % EDGE.len()];
    // Half the time a key is left at 0 (whole image, newest frame, no base), so the common
    // shapes (whole-frame uploads, whole-image composes) are reached as often as the extremes.
    let some = |n: u8| if n & 1 == 0 { 0 } else { pick(n >> 1) };
    let (w, h) = (1 + u32::from(b) % 3, 1 + u32::from(b >> 4) % 2);
    let gap = GAPS[usize::from(c) % GAPS.len()];
    match kind % 8 {
        0 => format!("a=t,f=32,s=3,v=2,i={id},q=2;{}", payload(3, 2, a)),
        1 => format!("a=p,i={id},p=1,C=1,q=2"),
        2 => format!(
            "a=f,f=32,s={w},v={h},i={id},r={},c={},x={},y={},X={},z={gap},q=2;{}",
            some(a),
            some(b),
            some(c),
            some(a >> 4),
            c & 1,
            payload(w, h, c)
        ),
        3 => format!(
            "a=a,i={id},s={},v={},c={},r={},z={gap},q=2",
            a % 4,
            pick(b),
            pick(c),
            pick(a >> 3)
        ),
        4 => format!(
            "a=c,i={id},r={},c={},x={},y={},w={},h={},X={},Y={},C={},q=2",
            some(a),
            some(b),
            some(c),
            some(a >> 1),
            some(b >> 1),
            some(c >> 1),
            some(a >> 2),
            some(b >> 2),
            a & 1
        ),
        5 => format!("a=d,d=f,i={id},r={},q=2", pick(b)),
        6 => format!("a=d,d=F,i={id},r={},q=2", pick(b)),
        _ => format!("a=d,d=i,i={id},q=2"),
    }
}

/// Runs `steps` against a fresh pane on a small pool and returns what the animation code did.
fn run(steps: &[(u8, u8, u8, u8, u8)]) -> AnimStats {
    let limits = GraphicsLimits::default()
        .with_images(4)
        .with_placements(6)
        .with_pool_bytes(8 * 1024)
        .with_screen_bytes(1024)
        .with_in_flight_bytes(2 * 1024)
        .with_loading_bytes(512)
        .with_frames(6)
        // A whole 3 x 2 image (6 pixels) fits, so copy-on-write and frame copies are reachable.
        .with_compose_pixels(16)
        .with_work_burst(2_000)
        .with_work_cap(8_000)
        .validated()
        .expect("valid limits");
    let pool = GraphicsPool::new(limits.pool_bytes());
    let cfg = GraphicsConfig::try_new(pool.clone(), limits).expect("valid limits");
    let mut state = GraphicsState::new(&cfg, ScreenKey::Primary);
    let mut scr = FakeScreen::new(24, 80, (10, 20));
    let mut streams = KittyStreams::new(&cfg.limits);
    let mut requests = FakeRequests::default();
    let mut now: u64 = 0;
    let mut seen = AnimStats::default();
    for &(kind, a, b, c, row) in steps.iter().take(96) {
        match kind % 11 {
            8 => {
                let ids: Vec<ImageId> = (1..=3_u32)
                    .filter(|n| (a >> (n - 1)) & 1 == 1)
                    .filter_map(ImageId::new)
                    .collect();
                state.note_visible(&ids, now);
            }
            9 => {
                let out = state.tick(now);
                assert!(
                    out.next_ms.is_none_or(|next| next > now),
                    "a due tick was scheduled"
                );
            }
            10 => {
                now = match b % 4 {
                    0 => now.saturating_add(u64::from(c)),
                    1 => now.saturating_sub(u64::from(c)),
                    2 => u64::MAX - u64::from(c),
                    _ => 0,
                };
            }
            k => {
                scr.set_cursor(u16::from(row % 24), u16::from(c % 80));
                feed(
                    &mut state,
                    &mut scr,
                    &mut streams,
                    &mut requests,
                    command(k, a, b, c).as_bytes(),
                );
            }
        }
        state.store().check_invariants().expect("store invariants");
        assert_eq!(pool.accounting_errors(), 0);
        let s = state.store().anim_stats();
        seen.frame_copies = seen.frame_copies.max(s.frame_copies);
        seen.frame_moves = seen.frame_moves.max(s.frame_moves);
        seen.tick_steps = seen.tick_steps.max(s.tick_steps);
        seen.catch_ups = seen.catch_ups.max(s.catch_ups);
    }
    drop((state, streams));
    assert_eq!(pool.used(), 0);
    seen
}

#[test]
fn random_animation_commands_keep_the_store_consistent_and_the_pool_balanced() {
    bolero::check!()
        .with_type::<Vec<(u8, u8, u8, u8, u8)>>()
        .for_each(|steps| {
            run(steps);
        });
}

#[test]
fn the_generator_reaches_uploads_copies_ticks_and_catch_ups() {
    // A fixed pseudo-random walk (xorshift), so the counters below do not depend on the fuzzer.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 24) as u8
    };
    let mut total = AnimStats::default();
    for _ in 0..300 {
        let steps: Vec<_> = (0..96)
            .map(|_| (next(), next(), next(), next(), next()))
            .collect();
        let s = run(&steps);
        total.frame_copies += s.frame_copies;
        total.frame_moves += s.frame_moves;
        total.tick_steps += s.tick_steps;
        total.catch_ups += s.catch_ups;
    }
    assert!(total.frame_moves > 0, "no frame adopted: {total:?}");
    assert!(total.frame_copies > 0, "no copy-on-write: {total:?}");
    assert!(total.tick_steps > 0, "no tick step: {total:?}");
    assert!(total.catch_ups > 0, "no catch-up: {total:?}");
}
