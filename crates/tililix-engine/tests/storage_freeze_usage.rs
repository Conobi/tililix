use tililix_engine::storage::{
    CellAttrs, Fill, FreezeLimits, Region, ScreenKey, ScreenSet, Size, StyleId, TableBudgets,
};

/// Catches: counters read from the wrong source (raw versus packed bytes mixed up), and
/// `lines` counting the unfinished line.
#[test]
fn usage_reports_blocks_lines_and_bytes() {
    let mut set = ScreenSet::new(Size { rows: 3, cols: 16 }, TableBudgets::default(), 1).unwrap();
    {
        let s = set.get_mut(ScreenKey::Primary);
        s.frozen_mut().set_limits(FreezeLimits {
            seal_lines: 16,
            compress_at_seal: false,
            ..FreezeLimits::default()
        });
    }
    for i in 0..40 {
        let (s, t) = set.split_active();
        let text = format!("row {i}");
        s.grid_mut()
            .put_ascii(0, 0, text.as_bytes(), StyleId::DEFAULT, CellAttrs::NONE);
        let full = Region::full(s.size());
        s.scroll_up(&*t, full, 1, Fill::BLANK);
    }
    set.freeze_pending();
    set.settle();
    let u = set.usage();
    assert_eq!(u.lines, 40);
    assert_eq!(u.sealed_blocks, 2);
    assert_eq!(u.raw_blocks, 2);
    assert!(u.raw_bytes > 0 && u.stored_bytes >= u.raw_bytes);
    assert_eq!(
        u.raw_text_bytes,
        (0..40)
            .map(|i| format!("row {i}").len() as u64)
            .sum::<u64>()
    );
    assert!(u.open_tail_bytes > 0, "eight lines wait in the tail");
    assert_eq!(
        u.first_line,
        set.get(ScreenKey::Primary).frozen().first_line().get()
    );
    assert_eq!(u.pending_rows, 0);
}

/// Catches: counting a packed block as raw (the raw figures feed the memory budget).
#[test]
fn packed_blocks_are_not_counted_as_raw() {
    let mut set = ScreenSet::new(Size { rows: 3, cols: 64 }, TableBudgets::default(), 1).unwrap();
    let limits = |compress| FreezeLimits {
        seal_lines: 16,
        compress_at_seal: compress,
        ..FreezeLimits::default()
    };
    set.get_mut(ScreenKey::Primary)
        .frozen_mut()
        .set_limits(limits(false));
    for i in 0..48 {
        let (s, t) = set.split_active();
        if i == 32 {
            s.settle(&*t);
            s.frozen_mut().set_limits(limits(true));
        }
        s.grid_mut()
            .put_ascii(0, 0, &[b'x'; 60], StyleId::DEFAULT, CellAttrs::NONE);
        let full = Region::full(s.size());
        s.scroll_up(&*t, full, 1, Fill::BLANK);
    }
    set.freeze_pending();
    set.settle();
    let f = set.get(ScreenKey::Primary).frozen();
    let packed = f.blocks().filter(|b| b.is_packed()).count();
    assert_eq!(packed, 1, "the last block packs (precondition)");
    let raw_bytes: usize = f
        .blocks()
        .filter(|b| !b.is_packed())
        .map(|b| b.stored_len())
        .sum();
    let u = set.usage();
    assert_eq!(u.sealed_blocks, 3);
    assert_eq!(u.raw_blocks, 2);
    assert_eq!(u.raw_bytes, raw_bytes as u64);
}
