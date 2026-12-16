//! History modes and the validation of budgets.

use tililix_engine::storage::{BudgetError, HistoryBudget, HistoryMode, Screen, ScreenKey, Size};

const MIB: u64 = 1 << 20;

#[test]
fn budget_validation_rejects_out_of_range() {
    assert_eq!(
        HistoryBudget::new(Some(0), 1 << 30, 1 << 20),
        Err(BudgetError::LinesZero)
    );
    assert_eq!(
        HistoryBudget::new(None, 2 * MIB - 1, 1 << 20),
        Err(BudgetError::StoredBytesTooSmall)
    );
    assert_eq!(
        HistoryBudget::new(None, 2 * MIB, 519),
        Err(BudgetError::LineBytesOutOfRange)
    );
    assert_eq!(
        HistoryBudget::new(None, 2 * MIB, (1 << 20) + 1),
        Err(BudgetError::LineBytesOutOfRange)
    );
    assert_eq!(
        HistoryBudget::new(None, 2 * MIB, 0),
        Err(BudgetError::LineBytesOutOfRange)
    );
}

#[test]
fn both_ends_of_every_range_are_accepted() {
    assert!(HistoryBudget::new(Some(1), 2 * MIB, 520).is_ok());
    assert!(HistoryBudget::new(Some(u64::MAX), u64::MAX, 1 << 20).is_ok());
    assert!(HistoryBudget::new(None, 2 * MIB, 520).is_ok());
}

#[test]
fn the_default_budget_is_unlimited_lines_one_gib_and_one_mib_lines() {
    let b = HistoryBudget::default();
    assert_eq!(
        (b.max_lines(), b.max_stored_bytes(), b.max_line_bytes()),
        (None, 1 << 30, 1 << 20)
    );
}

#[test]
fn the_alternate_screen_never_keeps_history() {
    let mut alt = Screen::new(ScreenKey::Alternate, Size { rows: 4, cols: 8 }).unwrap();
    assert_eq!(alt.history_mode(), HistoryMode::Off);
    alt.set_history_mode(HistoryMode::On(HistoryBudget::default()));
    assert_eq!(alt.history_mode(), HistoryMode::Off);
    assert!(!alt.history_enabled());
}

#[test]
fn a_budget_reaches_the_freezers_line_cap() {
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 4, cols: 8 }).unwrap();
    let b = HistoryBudget::new(Some(100), 4 * MIB, 600).unwrap();
    s.set_history_mode(HistoryMode::On(b));
    assert_eq!(s.history_mode(), HistoryMode::On(b));
    assert_eq!(s.frozen().limits().max_line_bytes, 600);
    assert!(s.history_enabled());
}

#[test]
fn set_history_still_toggles_history() {
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 4, cols: 8 }).unwrap();
    s.set_history(false);
    assert!(!s.history_enabled());
    s.set_history(true);
    assert!(matches!(s.history_mode(), HistoryMode::On(_)));
}
