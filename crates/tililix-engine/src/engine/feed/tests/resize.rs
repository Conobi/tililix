use crate::effects::{DrainBudget, Effect, Effects};
use crate::engine::facade::Stub;
use crate::engine::{Engine, EngineConfig};
use crate::storage::Size;

#[test]
fn sync_mode_tracked_by_resize() {
    // Catches: a resize that leaves a synchronized-output hold on.
    let mut e = Engine::with_config(EngineConfig::new(Size { rows: 4, cols: 10 })).expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[?2026h", &mut fx);
    fx.clear();
    e.m.on_resize(&mut Stub, &mut fx);
    assert!(!e.sync_output());
    assert!(matches!(
        fx.drain().collect::<Vec<_>>()[..],
        [Effect::SyncModeChanged]
    ));
}
