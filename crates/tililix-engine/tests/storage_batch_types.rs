//! Maintain types and the new freeze limits.

use tililix_engine::storage::batch::{MaintainBudget, MaintainReport, WorkRemaining};
use tililix_engine::storage::block::{INLINE_COMPRESS_BYTES, SEAL_PAYLOAD_BYTES};
use tililix_engine::storage::FreezeLimits;

#[test]
fn work_remaining_is_a_bit_set() {
    let w = WorkRemaining::NONE
        .with(WorkRemaining::COMPRESS)
        .with(WorkRemaining::STAGE);
    assert!(w.contains(WorkRemaining::COMPRESS) && w.contains(WorkRemaining::STAGE));
    assert!(!w.contains(WorkRemaining::WIDTHS) && !w.is_empty());
    assert!(WorkRemaining::NONE.is_empty());
}

#[test]
fn the_effective_budget_never_passes_the_ceiling() {
    let b = MaintainBudget {
        fed_bytes: 0,
        compress_bytes: u32::MAX,
        width_scan_bytes: u32::MAX,
    };
    assert_eq!(b.effective_compress(), INLINE_COMPRESS_BYTES);
    assert_eq!(b.effective_width_scan(), 64 << 10);
    assert_eq!(MaintainBudget::IDLE.fed_bytes, 0);
}

#[test]
fn limits_are_clamped_into_what_the_format_decodes() {
    let l = FreezeLimits {
        max_staged_bytes: usize::MAX,
        max_raw_sealed_bytes: usize::MAX,
        ..FreezeLimits::default()
    }
    .clamped();
    assert!(l.max_staged_bytes <= 64 << 20);
    assert!(l.max_raw_sealed_bytes <= 64 << 20);
    assert!(l.seal_payload <= SEAL_PAYLOAD_BYTES);
    let d = FreezeLimits::default();
    assert!(
        d.use_simple_flag && d.max_staged_bytes == 8 << 20 && d.max_raw_sealed_bytes == 4 << 20
    );
}

#[test]
fn a_report_starts_clear() {
    assert!(MaintainReport::default().work_remaining.is_empty());
}
