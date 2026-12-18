//! In-crate tests of the facade and shared helpers for the feed tests.

mod apply;
mod calls;
mod cold;
mod credit;
mod getters;
mod history;
mod hook;
mod host;
mod hot_csi;
mod loading;
mod port;
mod properties;
mod refusals;
mod streams;

use crate::clipboard::ClipboardPolicy;
use crate::effects::{DrainBudget, Effect, Effects, Request, RequestId};
use crate::engine::facade::{Engine, HostConfig, HostInfo};
use crate::engine::EngineConfig;
use crate::graphics::budget::GraphicsPool;
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::request::FileMediums;
use crate::graphics::response::{KittyMessage, KittyResponse};
use crate::graphics::store::GraphicsConfig;
use crate::parser::ValidatedLimits;
use crate::storage::{ScreenKey, Size};

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

/// The product engine, graphics off.
pub(crate) fn engine(rows: u16, cols: u16) -> Engine {
    Engine::with_config(EngineConfig::new(Size { rows, cols }, SEED)).expect("engine")
}

/// An engine with the given clipboard policy.
pub(crate) fn engine_with_clipboard(policy: ClipboardPolicy) -> Engine {
    let mut cfg = EngineConfig::new(Size { rows: 4, cols: 10 }, SEED);
    cfg.clipboard = policy;
    Engine::with_config(cfg).expect("engine")
}

/// An engine with Kitty graphics and file mediums on.
pub(crate) fn graphics_engine(rows: u16, cols: u16) -> Engine {
    graphics_engine_with_limits(rows, cols, GraphicsLimits::default())
}

/// As [`graphics_engine`] with a pool of `pool_bytes`.
pub(crate) fn graphics_engine_with_pool(rows: u16, cols: u16, pool_bytes: u64) -> Engine {
    let limits = GraphicsLimits::default()
        .with_pool_bytes(pool_bytes)
        .with_screen_bytes(pool_bytes)
        .with_in_flight_bytes(pool_bytes)
        .with_loading_bytes(pool_bytes);
    graphics_engine_with_limits(rows, cols, limits)
}

pub(crate) fn graphics_engine_with_limits(rows: u16, cols: u16, limits: GraphicsLimits) -> Engine {
    let limits = limits.validated().expect("valid limits");
    let mut cfg = HostConfig::product_seeded(Size { rows, cols }, SEED);
    cfg.graphics = Some(
        GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
            .expect("valid limits"),
    );
    cfg.live.file_mediums = FileMediums::On;
    // A known cell size: a placement spans whole cells, as a host with a real font reports.
    cfg.live.cell_px = (10, 20);
    Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT)
}

/// Every reply byte queued, in order.
pub(crate) fn reply_bytes(e: &Engine) -> Vec<u8> {
    e.replies().flat_map(|s| s.iter().copied()).collect()
}

/// Feeds `bytes`, returns the replies (consumed) and the effects.
pub(crate) fn drained(e: &mut Engine, bytes: &[u8]) -> (Vec<u8>, Vec<Effect>) {
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(bytes, &mut fx);
    let r = reply_bytes(e);
    e.consume_replies(r.len());
    (r, fx.drain().collect())
}

/// Row texts of the active screen, right-trimmed.
pub(crate) fn text(e: &Engine) -> Vec<String> {
    text_on(e, e.m.term.active)
}

/// Row texts of one screen, right-trimmed.
pub(crate) fn text_on(e: &Engine, key: ScreenKey) -> Vec<String> {
    let screen = e.m.screens.get(key);
    (0..e.m.term.size.rows)
        .map(|row| {
            let mut out = String::new();
            for cell in screen.grid().row_cells(row) {
                if let Some(t) = crate::engine::rig::cell_text(cell, e.m.screens.tables()) {
                    out.push_str(&t);
                }
            }
            out.trim_end().to_string()
        })
        .collect()
}

/// A Kitty file read of `/tmp/x` (`t=f`), image 1.
pub(crate) const READ: &[u8] = b"\x1b_Ga=t,t=f,f=32,s=1,v=1,i=1;L3RtcC94\x1b\\";

/// The wire bytes of a Kitty response for image 1.
pub(crate) fn kitty_reply(message: KittyMessage) -> Vec<u8> {
    let mut out = Vec::new();
    KittyResponse::new(1, 0, 0, 0, message).encode(&mut out);
    out
}

/// The wire bytes of an OK response for image `id`.
pub(crate) fn ok_reply(id: u32) -> Vec<u8> {
    let mut out = Vec::new();
    KittyResponse::new(id, 0, 0, 0, KittyMessage::Ok).encode(&mut out);
    out
}

/// DA1 as the product config answers it while clipboard writes are denied (the default).
pub(crate) const DA1: &[u8] = b"\x1b[?62;1;6;22c";

/// DA1 while clipboard writes are allowed: feature 52 is listed.
pub(crate) const DA1_52: &[u8] = b"\x1b[?62;1;6;22;52c";

/// The first request in `fx` with its id.
pub(crate) fn take_request(fx: &mut Effects) -> Option<(RequestId, Request)> {
    fx.drain().find_map(|f| match f {
        Effect::Request(id, r) => Some((id, r)),
        _ => None,
    })
}

/// Placements in the state of screen slot `slot` (0 primary, 1 alternate).
pub(crate) fn placements_on(e: &Engine, slot: usize) -> usize {
    e.m.graphics
        .states
        .get(slot)
        .and_then(Option::as_ref)
        .map_or(0, |s| s.store().placement_count())
}

/// Bytes one transmitted 1x1 image holds in the pool (measured on a throwaway engine).
pub(crate) fn one_pixel_image_charge() -> u64 {
    let limits = GraphicsLimits::default().validated().expect("limits");
    let pool = GraphicsPool::new(limits.pool_bytes());
    let mut cfg = HostConfig::product_seeded(Size { rows: 4, cols: 10 }, SEED);
    cfg.graphics = Some(GraphicsConfig::try_new(pool.clone(), limits).expect("valid limits"));
    let mut e = Engine::new(HostInfo::new(cfg).expect("host"), ValidatedLimits::DEFAULT);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=1,q=2;AAAAAA==\x1b\\", &mut fx);
    pool.used()
}
