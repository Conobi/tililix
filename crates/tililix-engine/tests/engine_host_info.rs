//! Host values are validated once, at construction.

use tililix_engine::clipboard::ClipboardPolicy;
use tililix_engine::engine::{HostConfig, HostError, HostInfo, HostLive, Mode, ModeDefaults};
use tililix_engine::storage::Size;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

fn cfg() -> HostConfig {
    HostConfig::product_seeded(Size { rows: 24, cols: 80 }, SEED)
}

#[test]
fn the_product_config_validates() {
    assert!(HostInfo::new(cfg()).is_ok());
}

#[test]
fn a_grid_over_the_cell_cap_is_refused() {
    let mut c = cfg();
    c.size = Size {
        rows: u16::MAX,
        cols: u16::MAX,
    };
    assert_eq!(HostInfo::new(c).unwrap_err(), HostError::SizeTooLarge);
}

#[test]
fn a_mode_that_is_not_configurable_is_refused() {
    assert!(ModeDefaults::new().with(Mode::Origin, true).is_err());
    let mut c = cfg();
    c.mode_defaults = ModeDefaults::new().with(Mode::Wraparound, false).unwrap();
    assert!(HostInfo::new(c).is_ok());
}

#[test]
fn mode_2027_is_on_by_default_in_the_product_config() {
    assert!(HostInfo::new(cfg())
        .unwrap()
        .mode_default(Mode::GraphemeCluster));
}

#[test]
fn an_absurd_cell_size_is_refused_in_the_config_and_in_a_live_update() {
    let mut c = cfg();
    c.live.cell_px = (4097, 10);
    assert!(matches!(HostInfo::new(c), Err(HostError::Absurd(_))));
    let live = HostLive {
        cell_px: (10, u32::MAX),
        ..cfg().live
    };
    assert!(matches!(live.validated(), Err(HostError::Absurd(_))));
    assert!(
        HostLive {
            cell_px: (0, 0),
            ..cfg().live
        }
        .validated()
        .is_ok(),
        "(0, 0) means unknown"
    );
    assert!(
        HostLive {
            cell_px: (4096, 4096),
            ..cfg().live
        }
        .validated()
        .is_ok(),
        "the cap itself is allowed"
    );
}

#[test]
fn host_info_is_clone_send_and_sync() {
    fn assert_traits<T: Clone + Send + Sync>() {}
    assert_traits::<HostInfo>();
    let _ = ClipboardPolicy::DENY_ALL;
}
