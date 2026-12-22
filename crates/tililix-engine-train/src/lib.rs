//! The engine life the trainer runs. A library so that the conformance suite can check the very
//! configuration that is profiled and timed against libghostty.
#![forbid(unsafe_code)]

use std::num::NonZeroU64;
use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig};
use tililix_engine::storage::Size;

/// Read size of the app's parse thread, near enough: chunk boundaries fall inside sequences.
const CHUNK: usize = 64 << 10;

/// One terminal's life: a fresh engine fed `bytes`, its replies drained as the app does. The engine is
/// returned for the test that compares what it keeps with libghostty.
///
/// # Errors
///
/// When the engine refuses its own configuration.
pub fn feed(bytes: &[u8]) -> Result<Engine, String> {
    let size = Size { rows: 24, cols: 80 };
    let config = EngineConfig::new(size, NonZeroU64::MIN);
    let mut engine = Engine::with_config(config).map_err(|e| format!("{e:?}"))?;
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for chunk in bytes.chunks(CHUNK) {
        engine.feed(chunk, &mut fx);
        fx.clear();
        let replied: usize = engine.replies().map(<[u8]>::len).sum();
        engine.consume_replies(replied);
    }
    Ok(engine)
}
