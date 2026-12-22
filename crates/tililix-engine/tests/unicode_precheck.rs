//! `breaks_after_scalar` is the start-state table read: it must equal what a scan of one scalar answers.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "test code: indices and counts come from the generated input and are bounded by it"
)]

use tililix_engine::unicode::{
    breaks_after_scalar, narrow_lone, print_width, props, ClusterLimits, ClusterScan, Gb, ScanStep,
};

fn scalars_above_latin_one() -> impl Iterator<Item = u32> {
    (0x100..=0x10_FFFFu32).filter(|c| !(0xD800..0xE000).contains(c))
}

/// One scalar per break class (the first above U+00FF), plus ASCII, space, e-acute and the soft hyphen.
fn representatives() -> Vec<u32> {
    let mut by_class: Vec<Option<u32>> = vec![None; Gb::COUNT];
    for cp in scalars_above_latin_one() {
        let slot = &mut by_class[props(cp).gb() as usize];
        if slot.is_none() {
            *slot = Some(cp);
        }
    }
    let mut reps: Vec<u32> = by_class.into_iter().flatten().collect();
    reps.extend([0x41, 0x20, 0xE9, 0xAD]);
    reps
}

fn pushed(prev: u32, next: u32) -> ScanStep {
    let mut scan = ClusterScan::start(prev, ClusterLimits::UNBOUNDED);
    scan.push(next)
}

#[test]
fn the_pre_check_equals_a_one_scalar_scan_for_every_class_pair() {
    // Key mutations: the pre-check lets LV through after L; it ignores the previous scalar's class (Prepend).
    let reps = representatives();
    assert!(reps.len() >= Gb::COUNT, "every class has a representative");
    for &prev in &reps {
        for &next in reps.iter().filter(|&&n| n > 0xFF) {
            assert_eq!(
                breaks_after_scalar(props(prev), props(next)),
                pushed(prev, next) == ScanStep::Break,
                "{prev:#x} then {next:#x}"
            );
        }
    }
}

#[test]
fn the_pre_check_equals_a_one_scalar_scan_for_every_scalar_after_every_class() {
    let reps = representatives();
    for next in scalars_above_latin_one() {
        for &prev in &reps {
            assert_eq!(
                breaks_after_scalar(props(prev), props(next)),
                pushed(prev, next) == ScanStep::Break,
                "{prev:#x} then {next:#x}"
            );
        }
    }
}

#[test]
fn only_a_prepend_lets_an_ordinary_scalar_join_and_the_known_joiners_exist() {
    let other = 0x4E00u32; // CJK: class Other
    for &prev in &representatives() {
        let joins = !breaks_after_scalar(props(prev), props(other));
        assert_eq!(joins, props(prev).gb() == Gb::Prepend, "{prev:#x}");
    }
    let (l, lv, lvt, t) = (0x1100, 0xAC00, 0xAC01, 0x11A8);
    assert!(!breaks_after_scalar(props(l), props(lv)), "L then LV joins");
    assert!(breaks_after_scalar(props(t), props(lv)), "T then LV breaks");
    assert!(
        !breaks_after_scalar(props(lv), props(t)) && !breaks_after_scalar(props(l), props(lvt))
    );
    assert!(
        breaks_after_scalar(props(0x200D), props(0x1F469)),
        "a lone ZWJ starts no emoji sequence"
    );
}

/// Every scalar [`narrow_lone`] takes, checked to be decoded as itself with its whole length.
fn narrow_set() -> Vec<u32> {
    (0..=0x10_FFFFu32)
        .filter_map(char::from_u32)
        .filter(|&c| {
            let mut buf = [0u8; 4];
            let bytes = c.encode_utf8(&mut buf).as_bytes();
            narrow_lone(bytes)
                .map(|got| assert_eq!(got, (c, bytes.len()), "{c:?}"))
                .is_some()
        })
        .map(u32::from)
        .collect()
}

#[test]
fn every_narrow_lone_scalar_is_one_cell_and_breaks_after_every_other_one() {
    // Key mutation: a range widened over a wide or joining scalar.
    let set = narrow_set();
    assert!(set.len() > 700);
    assert!([0x20, 0xA0, 0x2FF, 0x380, 0x47F, 0x2500, 0x25FC]
        .iter()
        .all(|c| set.contains(c)));
    assert!([0x1F, 0x7F, 0x80, 0x300, 0x37F, 0x483, 0x200D, 0x25FD]
        .iter()
        .all(|c| !set.contains(c)));
    for &b in &set {
        assert_eq!(print_width(b), 1, "{b:#x}");
        for &a in &set {
            assert!(
                b <= 0xFF || breaks_after_scalar(props(a), props(b)),
                "{a:#x} {b:#x}"
            );
        }
    }
}

#[test]
fn a_cut_or_empty_scalar_is_not_narrow_lone() {
    for bytes in [
        &[][..],
        &[0xC3],
        &[0xE2, 0x94],
        &[0xC2, 0x9F],
        &[0x94, 0x80],
    ] {
        assert_eq!(narrow_lone(bytes), None, "{bytes:x?}");
    }
}
