//! The Kitty keyboard protocol's flag set and the per-screen flag stack.

use std::ops::BitOr;

/// Progressive-enhancement flags of the Kitty keyboard protocol.
///
/// Only the low five bits exist: [`KittyFlags::from_bits_truncate`] is the one constructor
/// from a number, so the `CSI ? flags u` reply, built from [`KittyFlags::bits`], can never
/// carry an out-of-range value.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct KittyFlags(u8);

impl KittyFlags {
    const ALL: u8 = 31;

    /// Protocol off.
    pub const DISABLED: KittyFlags = KittyFlags(0);
    /// Disambiguate escape codes.
    pub const DISAMBIGUATE: KittyFlags = KittyFlags(1);
    /// Report press, repeat and release events.
    pub const REPORT_EVENTS: KittyFlags = KittyFlags(2);
    /// Report alternate keys (shifted and base layout codes).
    pub const REPORT_ALTERNATES: KittyFlags = KittyFlags(4);
    /// Report every key as an escape code, text-producing keys included.
    pub const REPORT_ALL: KittyFlags = KittyFlags(8);
    /// Report the text a key produced with its escape code.
    pub const REPORT_ASSOCIATED: KittyFlags = KittyFlags(16);

    /// Builds a set from a number a program sent, keeping the low five bits.
    pub const fn from_bits_truncate(bits: u8) -> KittyFlags {
        KittyFlags(bits & Self::ALL)
    }

    /// The raw bits; always at most 31.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// True when no flag is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// True when every flag of `other` is set; the empty set is contained in every set.
    pub const fn contains(self, other: KittyFlags) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for KittyFlags {
    type Output = KittyFlags;

    fn bitor(self, rhs: KittyFlags) -> KittyFlags {
        KittyFlags(self.0 | rhs.0)
    }
}

/// How `CSI = flags ; mode u` combines the argument with the current flags.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum KittySetMode {
    /// Replace the current flags.
    Set,
    /// Union with the current flags.
    Or,
    /// Clear the given bits.
    Not,
}

/// One screen's stack of Kitty keyboard flags: eight entries in a ring, oldest evicted on
/// overflow (libghostty parity).
///
/// The terminal owns one per screen and the stack lives as long as its screen: leaving or
/// re-entering the alternate screen and DECSTR leave it alone, only RIS calls
/// [`KittyStack::reset`]. `idx` is always in `0..8`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KittyStack {
    flags: [KittyFlags; KittyStack::DEPTH],
    idx: u8,
}

impl KittyStack {
    /// Number of entries; a ninth push evicts the oldest.
    pub const DEPTH: usize = 8;

    const MASK: u8 = 7;

    /// An all-disabled stack.
    pub const fn new() -> Self {
        KittyStack {
            flags: [KittyFlags::DISABLED; KittyStack::DEPTH],
            idx: 0,
        }
    }

    /// Back to the state of [`KittyStack::new`]; the one call RIS makes.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// The flags in force for this screen.
    pub fn current(&self) -> KittyFlags {
        self.flags
            .get(usize::from(self.idx))
            .copied()
            .unwrap_or_default()
    }

    /// `CSI = flags ; mode u`: edits the current entry only.
    pub fn set(&mut self, mode: KittySetMode, flags: KittyFlags) {
        self.update(|current| match mode {
            KittySetMode::Set => flags,
            KittySetMode::Or => KittyFlags(current.0 | flags.0),
            KittySetMode::Not => KittyFlags(current.0 & !flags.0),
        });
    }

    /// `CSI > flags u`: a full stack wraps and overwrites its oldest entry.
    pub fn push(&mut self, flags: KittyFlags) {
        self.idx = self.idx.wrapping_add(1) & Self::MASK;
        self.update(|_| flags);
    }

    /// `CSI < n u`: clears and leaves `n` entries; popping an empty stack wraps and stays
    /// disabled. `n >= 8` resets everything in O(8), so a pop flood costs nothing.
    pub fn pop(&mut self, n: usize) {
        if n >= Self::DEPTH {
            self.reset();
            return;
        }
        for _ in 0..n {
            self.update(|_| KittyFlags::DISABLED);
            self.idx = self.idx.wrapping_sub(1) & Self::MASK;
        }
    }

    fn update(&mut self, change: impl FnOnce(KittyFlags) -> KittyFlags) {
        if let Some(slot) = self.flags.get_mut(usize::from(self.idx)) {
            *slot = change(*slot);
        }
    }
}

impl Default for KittyStack {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn any_flags() -> KittyFlags {
        KittyFlags::from_bits_truncate(kani::any())
    }

    /// Any four operations with any `n` and any flags keep `idx` in `0..8` and flags at most 31.
    #[kani::proof]
    #[kani::unwind(10)]
    fn kitty_stack_index_stays_in_range() {
        let mut stack = KittyStack::new();
        for _ in 0..4 {
            match kani::any::<u8>() % 3 {
                0 => stack.push(any_flags()),
                1 => stack.pop(kani::any::<usize>()),
                _ => stack.set(kani::any::<KittySetMode>(), any_flags()),
            }
            assert!(stack.idx < 8);
            assert!(stack.current().bits() <= 31);
        }
    }

    /// `pop(n)` for `n >= 8` gives the all-disabled stack from any state.
    #[kani::proof]
    #[kani::unwind(10)]
    fn kitty_stack_pop_flood_resets() {
        let mut stack = KittyStack::new();
        for _ in 0..3 {
            stack.push(any_flags());
        }
        let n: usize = kani::any();
        kani::assume(n >= 8);
        stack.pop(n);
        assert!(stack == KittyStack::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[derive(Clone, Copy, Debug)]
    enum Op {
        Push(u8),
        Pop(usize),
        Set(KittySetMode, u8),
    }

    /// A ring written differently from the stack: signed position, `rem_euclid` indexing.
    #[derive(Clone, Copy)]
    struct Model {
        slots: [u8; 8],
        pos: i64,
    }

    impl Model {
        fn new() -> Self {
            Model {
                slots: [0; 8],
                pos: 0,
            }
        }

        fn at(&self) -> usize {
            usize::try_from(self.pos.rem_euclid(8)).expect("0..8")
        }

        fn apply(&mut self, op: Op) {
            match op {
                Op::Push(f) => {
                    self.pos += 1;
                    let i = self.at();
                    self.slots[i] = f & 31;
                }
                Op::Pop(n) if n >= 8 => *self = Model::new(),
                Op::Pop(n) => {
                    for _ in 0..n {
                        let i = self.at();
                        self.slots[i] = 0;
                        self.pos -= 1;
                    }
                }
                Op::Set(mode, f) => {
                    let (i, f) = (self.at(), f & 31);
                    self.slots[i] = match mode {
                        KittySetMode::Set => f,
                        KittySetMode::Or => self.slots[i] | f,
                        KittySetMode::Not => self.slots[i] & !f,
                    };
                }
            }
        }
    }

    fn apply(stack: &mut KittyStack, op: Op) {
        match op {
            Op::Push(f) => stack.push(KittyFlags::from_bits_truncate(f)),
            Op::Pop(n) => stack.pop(n),
            Op::Set(mode, f) => stack.set(mode, KittyFlags::from_bits_truncate(f)),
        }
    }

    fn agree(stack: &KittyStack, model: &Model, trail: &[Op]) {
        assert!(stack.idx < 8, "{trail:?}");
        assert_eq!(usize::from(stack.idx), model.at(), "{trail:?}");
        for (i, (got, want)) in stack.flags.iter().zip(model.slots.iter()).enumerate() {
            assert_eq!(got.bits(), *want, "{trail:?} slot {i}");
        }
    }

    fn alphabet() -> Vec<Op> {
        let mut ops = Vec::new();
        for f in [0, 1, 16, 31] {
            ops.push(Op::Push(f));
        }
        for n in [0, 1, 2, 3, 7, 8, usize::MAX] {
            ops.push(Op::Pop(n));
        }
        for mode in [KittySetMode::Set, KittySetMode::Or, KittySetMode::Not] {
            for f in [1, 2, 31] {
                ops.push(Op::Set(mode, f));
            }
        }
        ops
    }

    fn walk(stack: KittyStack, model: Model, depth: usize, ops: &[Op], trail: &mut Vec<Op>) {
        if depth == 0 {
            return;
        }
        for &op in ops {
            let (mut s, mut m) = (stack, model);
            apply(&mut s, op);
            m.apply(op);
            trail.push(op);
            agree(&s, &m, trail);
            walk(s, m, depth - 1, ops, trail);
            trail.pop();
        }
    }

    #[test]
    fn kitty_stack_matches_the_model_to_depth_4() {
        walk(
            KittyStack::new(),
            Model::new(),
            4,
            &alphabet(),
            &mut Vec::new(),
        );
    }

    #[test]
    #[ignore = "long: about 64 million operations, run in release"]
    fn kitty_stack_matches_the_model_to_depth_6() {
        walk(
            KittyStack::new(),
            Model::new(),
            6,
            &alphabet(),
            &mut Vec::new(),
        );
    }

    // proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint list bans.
    #[allow(clippy::disallowed_types)]
    fn any_op() -> impl Strategy<Value = Op> {
        prop_oneof![
            any::<u8>().prop_map(Op::Push),
            prop_oneof![0_usize..20, Just(usize::MAX), Just(usize::MAX - 1)].prop_map(Op::Pop),
            (
                prop_oneof![
                    Just(KittySetMode::Set),
                    Just(KittySetMode::Or),
                    Just(KittySetMode::Not)
                ],
                any::<u8>()
            )
                .prop_map(|(mode, f)| Op::Set(mode, f)),
        ]
    }

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10_000)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn kitty_stack_index_stays_in_range(ops in proptest::collection::vec(any_op(), 0..64)) {
            let (mut stack, mut model) = (KittyStack::new(), Model::new());
            for op in ops {
                apply(&mut stack, op);
                model.apply(op);
                prop_assert!(stack.idx < 8);
                prop_assert!(stack.current().bits() <= 31);
            }
            agree(&stack, &model, &[]);
        }
    }
}
