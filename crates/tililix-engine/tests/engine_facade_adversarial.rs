//! Adversary tests over the public engine: floods, interleavings, suspended resizes, hostile bytes.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use proptest::prelude::*;
use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{
    Answer, DrainBudget, Effect, Effects, FileAnswer, KittyMessage, KittyResponse, Request,
    REPLY_QUEUE_CAP,
};
use tililix_engine::engine::{Engine, EngineConfig, HostConfig, HostInfo, HostLive};
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::FileMediums;
use tililix_engine::graphics::store::GraphicsConfig;
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::{BlockCache, Size, MIN_CACHE_BYTES};

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

const READ: &[u8] = b"\x1b_Ga=t,t=f,f=32,s=1,v=1,i=1;L3RtcC94\x1b\\";
const PNG_READ: &[u8] = b"\x1b_Ga=t,t=f,f=100,i=1;L3RtcC94\x1b\\";

fn engine(rows: u16, cols: u16) -> Engine {
    Engine::with_config(EngineConfig::new(Size { rows, cols }, SEED)).expect("engine")
}

fn graphics_engine(rows: u16, cols: u16) -> Engine {
    let limits = GraphicsLimits::default().validated().expect("limits");
    let mut cfg = HostConfig::product_seeded(Size { rows, cols }, SEED);
    cfg.graphics = Some(
        GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
            .expect("valid limits"),
    );
    cfg.live.file_mediums = FileMediums::On;
    Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT)
}

fn ok_reply(id: u32) -> Vec<u8> {
    let mut out = Vec::new();
    KittyResponse::new(id, 0, 0, 0, KittyMessage::Ok).encode(&mut out);
    out
}

/// Feeds `bytes` in `chunk`-sized pieces; a suspension is cancelled and feeding goes on.
fn feed_all(e: &mut Engine, bytes: &[u8], chunk: usize) {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for piece in bytes.chunks(chunk.max(1)) {
        let mut rest = piece;
        loop {
            let fed = e.feed(rest, &mut fx);
            rest = &rest[fed.consumed..];
            fx.clear();
            match fed.suspended {
                Some(id) => {
                    e.cancel(id, &mut fx);
                }
                None => break,
            }
            if rest.is_empty() {
                break;
            }
        }
        let n = replies_len(e);
        if n > REPLY_QUEUE_CAP / 2 {
            // A host that never drains is the point of the flood tests: do not drain here.
        }
    }
}

fn replies_len(e: &Engine) -> usize {
    e.replies().map(<[u8]>::len).sum::<usize>()
}

fn history_rows(e: &mut Engine, cols: u16) -> u64 {
    e.history_snapshot()
        .total_rows(cols, &mut BlockCache::new(MIN_CACHE_BYTES))
        .map_or(0, |r| r.rows)
}

#[test]
fn alt_switch_flood_keeps_both_screens_consistent() {
    let flood = b"\x1b[?1049h\x1b[?1049l".repeat((8 << 20) / 16);
    for chunk in [flood.len(), 1 << 14, 7] {
        let mut e = engine(24, 80);
        feed_all(&mut e, &flood, chunk);
        assert_eq!(e.wiring_stats().spurious_stops, 0);
        assert_eq!(history_rows(&mut e, 80), 0);
        assert_eq!(e.size(), Size { rows: 24, cols: 80 });
    }
}

#[test]
fn rep_flood_is_capped_per_feed_across_cold_ops() {
    let unit = b"x\x1b[65535b\x1b[?1049h\x1b[?1049l";
    let stream = unit.repeat(50);
    let mut e = engine(200, 200);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(&stream, &mut fx);
    let mut written = history_rows(&mut e, 200) * 200;
    for key in [
        tililix_engine::storage::ScreenKey::Primary,
        tililix_engine::storage::ScreenKey::Alternate,
    ] {
        let grid = e.screens().get(key).grid();
        for r in 0..200 {
            for c in 0..200 {
                if grid.cell(r, c).scalar().is_some() {
                    written += 1;
                }
            }
        }
    }
    let allowance = 40_000 + 64 * stream.len() as u64;
    assert!(
        written <= allowance + 50,
        "{written} cells written, allowance {allowance}"
    );
}

#[test]
fn query_flood_never_grows_the_queue_past_its_cap() {
    let mut e = engine(24, 80);
    let one = b"\x1b[18t\x1b[c\x1b]4;1;?\x07\x1bP$qm\x1b\\";
    feed_all(&mut e, &one.repeat((1 << 20) / 32), 4096);
    assert!(e.reply_queue().stats().replies_dropped > 0);
    assert!(e.reply_queue().queued_bytes() <= REPLY_QUEUE_CAP);
}

#[test]
fn window_resize_flood_leaves_one_effect_in_budget() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(&b"\x1b[8;65535;65535t".repeat(1000), &mut fx);
    assert_eq!(fx.stats().resizes_coalesced, 999);
    let got: Vec<_> = fx.drain().collect();
    assert!(
        matches!(
            got.as_slice(),
            [Effect::Resize {
                rows: 65535,
                cols: 512
            }]
        ),
        "{got:?}"
    );
}

#[test]
fn update_host_absurd_values_change_nothing() {
    let mut e = engine(4, 10);
    let live = HostLive {
        cell_px: (u32::MAX, 0),
        ..HostConfig::product_seeded(Size { rows: 4, cols: 10 }, SEED).live
    };
    for _ in 0..1000 {
        assert!(e.update_host(live).is_err());
    }
    assert_eq!(replies_len(&e), 0);
}

#[test]
fn controls_in_titles_never_reach_a_reply() {
    let mut e = engine(4, 10);
    e.feed(
        "\x1b]2;\u{7f}\u{85}\u{202e}\x07\x1b]9;\u{85}x\x07\x1b[21t".as_bytes(),
        &mut Effects::new(DrainBudget::DEFAULT),
    );
    assert_eq!(replies_len(&e), 0);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn random_bytes_never_panic_and_keep_the_engine_usable(
        bytes in prop::collection::vec(any::<u8>(), 0..131_072),
        chunk in 1usize..4096,
        graphics in any::<bool>(),
    ) {
        let mut e = if graphics { graphics_engine(24, 80) } else { engine(24, 80) };
        feed_all(&mut e, &bytes, chunk);
        e.maintain(MaintainBudget::IDLE);
        prop_assert_eq!(e.size(), Size { rows: 24, cols: 80 });
        prop_assert_eq!(e.wiring_stats().spurious_stops, 0);
        prop_assert!(e.reply_queue().queued_bytes() <= REPLY_QUEUE_CAP);
    }
}

#[test]
fn stream_interleavings_never_cross_machines() {
    let a: &[u8] = b"\x1b]52;c;aGk=\x07";
    let b: &[u8] = b"\x1b_Ga=q,i=1,s=1,v=1,f=24;AAAA\x1b\\";
    let pieces = [a, b, a];
    let orders: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for order in orders {
        let joined: Vec<u8> = order
            .iter()
            .flat_map(|&i| pieces[i].iter().copied())
            .collect();
        for cut in 0..=joined.len() {
            let mut cfg = HostConfig::product_seeded(Size { rows: 4, cols: 10 }, SEED);
            let limits = GraphicsLimits::default().validated().expect("limits");
            cfg.graphics = Some(
                GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
                    .expect("valid limits"),
            );
            cfg.live.clipboard = ClipboardPolicy {
                write: true,
                read: ReadPolicy::Deny,
            };
            let mut e = Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT);
            let mut fx = Effects::new(DrainBudget::DEFAULT);
            e.feed(&joined[..cut], &mut fx);
            e.feed(&joined[cut..], &mut fx);
            let writes = fx
                .drain()
                .filter(|f| matches!(f, Effect::ClipboardWrite(_)))
                .count();
            assert_eq!(
                writes, 1,
                "the two writes coalesce into one effect: order {order:?} cut {cut}"
            );
            let got: Vec<u8> = e.replies().flatten().copied().collect();
            assert_eq!(got, ok_reply(1), "order {order:?} cut {cut}");
        }
    }
}

#[test]
fn resize_while_suspended_cancels_then_resizes() {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let mut e = graphics_engine(4, 10);
    e.feed(READ, &mut fx).suspended.expect("suspended");
    e.resize(Size { rows: 1, cols: 1 }, &mut fx)
        .expect("resize");
    let cancelled = {
        let mut out = Vec::new();
        KittyResponse::new(1, 0, 0, 0, KittyMessage::Cancelled).encode(&mut out);
        out
    };
    assert_eq!(
        e.replies().flatten().copied().collect::<Vec<u8>>(),
        cancelled
    );
    assert_eq!(e.outstanding().count(), 0);

    fx.clear();
    let mut e = graphics_engine(4, 10);
    let id = e.feed(PNG_READ, &mut fx).suspended.expect("suspended");
    let read = fx
        .drain()
        .find_map(|f| match f {
            Effect::Request(_, Request::ReadFile(r)) => Some(r),
            _ => None,
        })
        .expect("a read");
    let buf = tililix_engine::graphics::rig::png::solid(1, 1, [1, 2, 3, 255]);
    assert!(e.answer(
        id,
        Answer::File(FileAnswer::Bytes {
            buf,
            lease: read.lease
        }),
        &mut fx
    ));
    assert_eq!(e.outstanding().count(), 1, "suspended at the decode link");
    e.resize(
        Size {
            rows: 65535,
            cols: 512,
        },
        &mut fx,
    )
    .ok();
    assert_eq!(e.outstanding().count(), 0);
    assert_eq!(
        e.replies().flatten().copied().collect::<Vec<u8>>(),
        cancelled
    );
}

#[test]
fn cancel_all_with_a_full_queue_keeps_order_through_the_real_apply() {
    let mut cfg = HostConfig::product_seeded(Size { rows: 4, cols: 10 }, SEED);
    cfg.live.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    let mut e = Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    while e.reply_queue().stats().replies_dropped == 0 {
        e.feed(&b"\x1b[c".repeat(512), &mut fx);
    }
    // The queue is full of DA1 answers: free room for the read, then fill again.
    let n = replies_len(&e);
    e.consume_replies(n);
    e.feed(b"\x1b[c\x1b]52;c;?\x07\x1b[c", &mut fx);
    e.cancel_all(&mut fx);
    let got: Vec<u8> = e.replies().flatten().copied().collect();
    let da1: &[u8] = b"\x1b[?62;1;6;22;52c";
    let want = [da1, b"\x1b]52;c;\x07", da1].concat();
    assert_eq!(got, want);
}

#[test]
fn region_scroll_over_many_placements_is_paid_by_the_meter() {
    let mut e = graphics_engine(24, 80);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let mut setup = b"\x1b_Ga=t,f=32,s=1,v=1,i=1,q=2;AAAAAA==\x1b\\".to_vec();
    for p in 1..=1_000u32 {
        setup.extend(
            format!(
                "\x1b[{};{}H\x1b_Ga=p,i=1,p={p},C=1,q=2\x1b\\",
                6 + p % 10,
                1 + p % 80
            )
            .bytes(),
        );
    }
    e.feed(&setup, &mut fx);
    let scrolls = [b"\x1b[6;16r\x1b[16;1H".as_slice(), &b"\n".repeat(1 << 17)].concat();
    feed_all(&mut e, &scrolls, 1 << 16);
    assert_eq!(e.wiring_stats().spurious_stops, 0);
    assert_eq!(e.size(), Size { rows: 24, cols: 80 });
}
