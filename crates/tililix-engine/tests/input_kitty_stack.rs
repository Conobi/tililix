//! The Kitty keyboard flags and the per-screen flag stack.

use tililix_engine::input::{KittyFlags, KittySetMode, KittyStack};

fn flags(bits: u8) -> KittyFlags {
    KittyFlags::from_bits_truncate(bits)
}

#[test]
fn flag_bits_follow_the_protocol() {
    assert_eq!(KittyFlags::DISABLED.bits(), 0);
    assert_eq!(KittyFlags::DISAMBIGUATE.bits(), 1);
    assert_eq!(KittyFlags::REPORT_EVENTS.bits(), 2);
    assert_eq!(KittyFlags::REPORT_ALTERNATES.bits(), 4);
    assert_eq!(KittyFlags::REPORT_ALL.bits(), 8);
    assert_eq!(KittyFlags::REPORT_ASSOCIATED.bits(), 16);
}

#[test]
fn from_bits_truncate_keeps_the_low_five_bits_for_every_u8() {
    for bits in 0..=u8::MAX {
        let f = flags(bits);
        assert_eq!(f.bits(), bits & 31, "{bits:#04x}");
        assert!(f.bits() <= 31);
    }
}

#[test]
fn contains_and_is_empty() {
    let f = KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_ALL;
    assert_eq!(f.bits(), 9);
    assert!(f.contains(KittyFlags::REPORT_ALL));
    assert!(!f.contains(KittyFlags::REPORT_EVENTS));
    assert!(f.contains(KittyFlags::DISABLED));
    assert!(KittyFlags::DISABLED.is_empty());
    assert!(KittyFlags::default().is_empty());
    assert!(!f.is_empty());
}

fn bits(stack: &KittyStack) -> u8 {
    stack.current().bits()
}

#[test]
fn a_new_stack_is_disabled_and_depth_is_eight() {
    assert_eq!(KittyStack::DEPTH, 8);
    assert!(KittyStack::new().current().is_empty());
    assert_eq!(KittyStack::default(), KittyStack::new());
}

/// Ghostty `FlagStack: push pop`.
#[test]
fn push_then_pop_returns_to_disabled() {
    let mut stack = KittyStack::new();
    stack.push(KittyFlags::DISAMBIGUATE);
    assert_eq!(stack.current(), KittyFlags::DISAMBIGUATE);
    stack.pop(1);
    assert_eq!(stack.current(), KittyFlags::DISABLED);
}

/// Ghostty `FlagStack: pop big number`.
#[test]
fn pop_of_a_big_number_leaves_it_disabled() {
    let mut stack = KittyStack::new();
    stack.pop(100);
    assert_eq!(stack.current(), KittyFlags::DISABLED);
}

/// Ghostty `FlagStack: set`.
#[test]
fn set_or_and_not_edit_the_current_entry() {
    let mut stack = KittyStack::new();
    stack.set(KittySetMode::Set, KittyFlags::DISAMBIGUATE);
    assert_eq!(stack.current(), KittyFlags::DISAMBIGUATE);
    stack.set(KittySetMode::Or, KittyFlags::REPORT_EVENTS);
    assert_eq!(
        stack.current(),
        KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_EVENTS
    );
    stack.set(KittySetMode::Not, KittyFlags::REPORT_EVENTS);
    assert_eq!(stack.current(), KittyFlags::DISAMBIGUATE);
}

#[test]
fn set_not_with_every_bit_disables_whatever_was_set() {
    for start in 0..=31_u8 {
        let mut stack = KittyStack::new();
        stack.set(KittySetMode::Set, flags(start));
        stack.set(KittySetMode::Not, flags(31));
        assert!(stack.current().is_empty(), "{start}");
    }
}

#[test]
fn set_does_not_move_the_stack() {
    let mut stack = KittyStack::new();
    stack.push(flags(1));
    stack.push(flags(2));
    stack.set(KittySetMode::Set, flags(7));
    assert_eq!(bits(&stack), 7);
    stack.pop(1);
    assert_eq!(bits(&stack), 1, "the entry below is untouched");
}

#[test]
fn nine_pushes_keep_the_eight_most_recent_and_evict_the_oldest() {
    let mut stack = KittyStack::new();
    for n in 1..=9 {
        stack.push(flags(n));
    }
    let mut seen = vec![bits(&stack)];
    for _ in 0..8 {
        stack.pop(1);
        seen.push(bits(&stack));
    }
    assert_eq!(seen, [9, 8, 7, 6, 5, 4, 3, 2, 0]);
}

#[test]
fn eight_pushes_come_back_to_the_same_slot_without_panicking() {
    let mut stack = KittyStack::new();
    for round in 0..4_u8 {
        for n in 1..=8_u8 {
            stack.push(flags(n));
            assert_eq!(bits(&stack), n, "round {round}");
        }
    }
}

#[test]
fn pop_zero_changes_nothing() {
    let mut stack = KittyStack::new();
    stack.push(flags(5));
    let before = stack;
    stack.pop(0);
    assert_eq!(stack, before);
}

#[test]
fn pop_on_a_fresh_stack_stays_disabled_and_the_stack_keeps_working() {
    let mut stack = KittyStack::new();
    stack.pop(1);
    assert!(stack.current().is_empty());
    stack.push(flags(3));
    assert_eq!(bits(&stack), 3);
    stack.pop(1);
    assert!(stack.current().is_empty());
}

#[test]
fn kitty_stack_pop_flood_resets() {
    for n in [8, 9, 100, usize::MAX - 1, usize::MAX] {
        let mut stack = KittyStack::new();
        for value in 1..=5 {
            stack.push(flags(value));
        }
        stack.pop(n);
        assert_eq!(stack, KittyStack::new(), "pop({n})");
    }
}

#[test]
fn two_screens_hold_independent_stacks_and_reset_clears_only_one() {
    let mut screens = [KittyStack::new(), KittyStack::new()];
    screens[1].push(KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_ALL);
    screens[0].push(KittyFlags::REPORT_EVENTS);
    screens[0].reset();
    assert_eq!(screens[0], KittyStack::new());
    assert_eq!(bits(&screens[1]), 9, "the other screen keeps its stack");
}

#[test]
fn the_stack_is_a_small_copy_value() {
    fn is_copy<T: Copy + Eq>() {}
    is_copy::<KittyStack>();
    assert!(std::mem::size_of::<KittyStack>() <= 16);
}
