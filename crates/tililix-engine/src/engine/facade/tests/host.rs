use super::*;
use crate::engine::modes::Mode;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

fn info() -> HostInfo {
    HostInfo::new(HostConfig::product_seeded(Size { rows: 4, cols: 10 }, SEED)).unwrap()
}

#[test]
fn new_and_with_config_build_the_same_terminal() {
    let a = Engine::new(info(), ValidatedLimits::DEFAULT);
    let b = Engine::with_config(EngineConfig::new(Size { rows: 4, cols: 10 }, SEED)).unwrap();
    assert_eq!(a.size(), b.size());
    assert_eq!(
        a.m.term.modes.current().bits(),
        b.m.term.modes.current().bits()
    );
    assert!(
        a.m.term.modes.get(Mode::GraphemeCluster),
        "the product config turns 2027 on, for both constructors"
    );
}

#[test]
fn the_host_facts_reach_the_replies() {
    let mut e = Engine::new(info(), ValidatedLimits::DEFAULT);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[c", &mut fx);
    assert_eq!(reply_bytes(&e), DA1);
}

#[test]
fn the_product_texts_are_valid_host_text() {
    let c = HostConfig::product_seeded(Size { rows: 1, cols: 1 }, SEED);
    assert_eq!(c.terminfo_name.as_str(), "xterm-tililix-256color");
    assert_eq!(c.xtversion.as_str(), "tililix 1");
    assert!(c.answerback.is_empty());
}

#[test]
fn a_zero_side_becomes_one_in_both_constructors() {
    for (rows, cols) in [(0u16, 0u16), (0, 5), (3, 0)] {
        let size = Size { rows, cols };
        let want = Size {
            rows: rows.max(1),
            cols: cols.max(1),
        };
        let mut cfg = HostConfig::product_seeded(size, SEED);
        cfg.size = size;
        let info = HostInfo::new(cfg).expect("host");
        assert_eq!(info.size(), want, "HostInfo {rows}x{cols}");
        let mut e = Engine::new(info, ValidatedLimits::DEFAULT);
        assert_eq!(e.m.term.size, want, "Engine::new {rows}x{cols}");
        assert_eq!(e.m.screens.get(ScreenKey::Primary).grid().size(), want);
        let e2 = Engine::with_config(EngineConfig::new(size, SEED)).expect("engine");
        assert_eq!(e2.m.term.size, want, "with_config {rows}x{cols}");
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        e.feed(b"ab\r\ncd\x1b[2J\x1b[?1049h\x1b[5;5Hx", &mut fx);
        assert_eq!(e.m.term.invariants(&e.m.screens), Ok(()));
    }
}
