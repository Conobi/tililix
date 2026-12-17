use crate::effects::{DrainBudget, Effect, Effects};
use crate::engine::facade::tests::engine;

#[test]
fn sync_mode_tracked_by_resize() {
    // Catches: a resize that leaves a synchronized-output hold on.
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[?2026h", &mut fx);
    fx.clear();
    e.m.on_resize(&mut fx);
    assert!(!e.sync_output());
    assert!(matches!(
        fx.drain().collect::<Vec<_>>()[..],
        [Effect::SyncModeChanged]
    ));
    assert_eq!(e.wiring_stats().spurious_stops, 0);
}
