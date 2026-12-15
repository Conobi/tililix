//! Kani proofs of the reply queue accounting (run: `cargo kani -p tililix-engine`).

use super::{account, drain_reset};

#[kani::proof]
fn account_never_exceeds_the_cap_and_a_refusal_starts_dropping() {
    let cap: usize = kani::any();
    let bytes: usize = kani::any();
    let cost: usize = kani::any();
    let dropping: bool = kani::any();
    kani::assume(bytes <= cap);
    let a = account(bytes, cap, cost, dropping);
    assert!(a.bytes <= cap);
    if dropping {
        assert!(!a.accepted && a.dropping && a.bytes == bytes);
    }
    if !a.accepted {
        assert!(a.dropping && a.bytes == bytes);
    }
    if a.accepted {
        assert!(!dropping && !a.dropping);
        assert!(bytes.checked_add(cost) == Some(a.bytes));
    }
}

#[kani::proof]
fn dropping_clears_only_when_bytes_and_slots_are_zero() {
    let bytes: usize = kani::any();
    let slots: usize = kani::any();
    let dropping: bool = kani::any();
    let after = drain_reset(bytes, slots, dropping);
    if dropping && (bytes != 0 || slots != 0) {
        assert!(after);
    }
    if after {
        assert!(dropping);
    }
    if !after && dropping {
        assert!(bytes == 0 && slots == 0);
    }
}
