//! Checks of crate-private pieces of frame capture.

use super::capture::{check_window, reserve};
use super::*;

#[test]
fn a_zero_dimension_is_a_zero_window() {
    assert_eq!(check_window(5, 0, 5, 100), Err(CaptureError::ZeroWindow));
    assert_eq!(check_window(0, 5, 5, 100), Err(CaptureError::ZeroWindow));
    assert_eq!(check_window(5, 5, 0, 100), Err(CaptureError::ZeroWindow));
}

#[test]
fn the_cell_cap_is_inclusive_and_overflow_is_too_large() {
    assert_eq!(check_window(10, 10, 10, 100), Ok(()));
    assert_eq!(
        check_window(10, 11, 10, 100),
        Err(CaptureError::TooLarge { rows: 10, cols: 11 })
    );
    assert_eq!(
        check_window(usize::MAX, 2, 1, usize::MAX),
        Err(CaptureError::TooLarge {
            rows: u16::MAX,
            cols: 2
        })
    );
}

#[test]
fn a_cap_above_the_hard_cap_is_lowered_to_it() {
    let frame = Frame::with_cell_cap(usize::MAX);
    assert_eq!(frame.cap, FRAME_MAX_CELLS);
}

#[test]
fn a_refused_reserve_is_no_memory_and_keeps_the_vector() {
    let mut values = vec![1_u64, 2];
    assert_eq!(
        reserve(&mut values, usize::MAX),
        Err(CaptureError::NoMemory)
    );
    assert_eq!(values, [1, 2]);
    assert_eq!(reserve(&mut values, 8), Ok(()));
    assert!(values.capacity() >= 8);
}
