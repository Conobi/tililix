use super::*;
use crate::engine::modes::Mode;

fn info() -> HostInfo {
    HostInfo::new(HostConfig::product(Size { rows: 4, cols: 10 })).unwrap()
}

#[test]
fn new_and_with_config_build_the_same_terminal() {
    let a = Engine::new(info(), ValidatedLimits::DEFAULT);
    let b = Engine::with_config(EngineConfig::new(Size { rows: 4, cols: 10 })).unwrap();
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
    let c = HostConfig::product(Size { rows: 1, cols: 1 });
    assert_eq!(c.terminfo_name.as_str(), "xterm-tililix-256color");
    assert_eq!(c.xtversion.as_str(), "tililix 1");
    assert!(c.answerback.is_empty());
}
