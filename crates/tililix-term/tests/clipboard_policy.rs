//! The core clipboard rules reach the engine as the dialog expects them.

use tililix_core::clipboard::{ClipboardConfig, ClipboardPolicy as CorePolicy};
use tililix_engine::clipboard::ReadPolicy;
use tililix_term::kitty_host::engine_policy;

#[test]
fn the_core_config_maps_to_the_engine_policy() {
    let cfg = ClipboardConfig::default();
    let p = engine_policy(&cfg);
    assert_eq!(p.write, !cfg.writes_denied());
    assert_eq!(
        p.read,
        if cfg.reads_denied() {
            ReadPolicy::Deny
        } else {
            ReadPolicy::Ask
        }
    );
}

#[test]
fn every_core_pair_maps_as_the_dialog_expects() {
    for write in CorePolicy::ALL {
        for read in CorePolicy::ALL {
            let p = engine_policy(&ClipboardConfig { write, read });
            assert_eq!(p.write, write != CorePolicy::Deny, "{write:?}");
            let want = if read == CorePolicy::Deny {
                ReadPolicy::Deny
            } else {
                ReadPolicy::Ask
            };
            assert_eq!(p.read, want, "{read:?}");
        }
    }
}
