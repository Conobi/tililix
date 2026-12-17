//! Child process of the printer speed comparison: feeds the engine a recorded shape and exits.
//!
//! It uses nothing of the conformance library, so libghostty-vt is not on its link line. Linking it would bring
//! Zig's `memset` and `memcpy` into the engine's own calls and charge it about three instructions per byte that
//! the product, which links libc's, never pays.
//!
//! Usage: `speed-engine-child <mode> <input file>`, with mode `none` (read the file only: the baseline),
//! `feed` (a `maintain` call after each 64 KiB chunk, as a host makes during a flood), `no-maintenance`, `drain` (`feed`, then idle `maintain` calls until no work remains),
//! or `facade` (the product `Engine::feed`, which maintains once per call itself).

use std::process::ExitCode;
use tililix_engine::engine::rig::Rig;
use tililix_engine::storage::batch::MaintainBudget;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let [_, mode, path] = args.as_slice() else {
        eprintln!("usage: speed-engine-child <none|feed|no-maintenance|drain|facade> <input file>");
        return ExitCode::FAILURE;
    };
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("cannot read {path}");
        return ExitCode::FAILURE;
    };
    if !matches!(
        mode.as_str(),
        "none" | "feed" | "no-maintenance" | "drain" | "facade"
    ) {
        eprintln!("unknown mode {mode}");
        return ExitCode::FAILURE;
    }
    if mode == "none" {
        return ExitCode::SUCCESS;
    }
    if mode == "facade" {
        use tililix_engine::effects::{DrainBudget, Effects};
        use tililix_engine::engine::{Engine, EngineConfig};
        let size = tililix_engine::storage::Size { rows: 24, cols: 80 };
        let mut engine = Engine::with_config(EngineConfig::new(size, SEED)).expect("engine");
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        for chunk in bytes.chunks(64 << 10) {
            engine.feed(chunk, &mut fx);
            fx.clear();
            let n: usize = engine.replies().map(<[u8]>::len).sum();
            engine.consume_replies(n);
        }
        return ExitCode::SUCCESS;
    }
    let mut rig = Rig::new(24, 80);
    for chunk in bytes.chunks(64 << 10) {
        rig.feed(chunk);
        if mode != "no-maintenance" {
            // Bytes were just fed, so this call is busy and runs no idle compression. The width scan is the
            // readers' work and is not charged here.
            let busy = MaintainBudget {
                fed_bytes: u32::try_from(chunk.len()).unwrap_or(u32::MAX),
                width_scan_bytes: 0,
                ..MaintainBudget::IDLE
            };
            rig.screens_mut().maintain(busy);
        }
    }
    if mode == "drain" {
        let idle = MaintainBudget {
            width_scan_bytes: 0,
            ..MaintainBudget::IDLE
        };
        // Bounded: every call that reports work waiting has frozen or compressed something.
        for _ in 0..1_000_000 {
            if rig.screens_mut().maintain(idle).work_remaining.is_empty() {
                break;
            }
        }
    }
    ExitCode::SUCCESS
}
