//! `Mods`: libghostty's bit layout, truncation of bits 10 to 15, and the set operations.

use tililix_engine::input::Mods;

#[test]
fn the_bit_layout_is_libghosttys() {
    let want = [
        (Mods::SHIFT, 1_u16),
        (Mods::CTRL, 2),
        (Mods::ALT, 4),
        (Mods::SUPER, 8),
        (Mods::CAPS_LOCK, 16),
        (Mods::NUM_LOCK, 32),
        (Mods::SHIFT_SIDE, 64),
        (Mods::CTRL_SIDE, 128),
        (Mods::ALT_SIDE, 256),
        (Mods::SUPER_SIDE, 512),
    ];
    for (mods, bits) in want {
        assert_eq!(mods.bits(), bits);
    }
}

#[test]
fn bits_ten_to_fifteen_are_dropped_for_every_u16() {
    for bits in 0..=u16::MAX {
        let mods = Mods::from_bits_truncate(bits);
        assert_eq!(mods.bits(), bits & 0x03FF, "{bits:#06x}");
        assert_eq!(Mods::from_bits_truncate(mods.bits()), mods);
    }
}

#[test]
fn contains_requires_every_bit() {
    let both = Mods::SHIFT | Mods::CTRL;
    assert!(both.contains(Mods::SHIFT));
    assert!(both.contains(Mods::CTRL));
    assert!(both.contains(both));
    assert!(!Mods::SHIFT.contains(both));
    assert!(!both.contains(Mods::ALT));
    assert!(
        both.contains(Mods::default()),
        "the empty set is in every set"
    );
}

#[test]
fn without_clears_only_the_given_bits() {
    let all = Mods::SHIFT | Mods::CTRL | Mods::ALT | Mods::SHIFT_SIDE;
    assert_eq!(
        all.without(Mods::SHIFT),
        Mods::CTRL | Mods::ALT | Mods::SHIFT_SIDE
    );
    assert_eq!(all.without(all), Mods::default());
    assert_eq!(all.without(Mods::SUPER), all);
}

#[test]
fn or_assign_unions_and_default_is_empty() {
    let mut mods = Mods::default();
    assert!(mods.is_empty());
    mods |= Mods::ALT;
    mods |= Mods::ALT;
    assert_eq!(mods, Mods::ALT);
    assert!(!mods.is_empty());
}
