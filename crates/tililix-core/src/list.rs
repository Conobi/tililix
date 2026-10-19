//! Edits on ordered lists shared by the editors that let the user reorder
//! rows (the shader chain, the profile order).

/// Moves the entry at `from` to position `to` (clamped to the last one),
/// shifting the entries between them by one. False when nothing moved (an
/// empty list, `from` out of range, or the entry already there), so a no-op
/// never counts as an edit.
pub fn move_entry<T>(list: &mut [T], from: usize, to: usize) -> bool {
    let Some(last) = list.len().checked_sub(1) else {
        return false;
    };
    let to = to.min(last);
    if from > last || from == to {
        return false;
    }
    if from < to {
        list[from..=to].rotate_left(1);
    } else {
        list[to..=from].rotate_right(1);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_an_entry_forward_and_back() {
        let mut list = [1, 2, 3, 4];
        assert!(move_entry(&mut list, 0, 2));
        assert_eq!(list, [2, 3, 1, 4]);
        assert!(move_entry(&mut list, 3, 0));
        assert_eq!(list, [4, 2, 3, 1]);
    }

    #[test]
    fn clamps_the_target_and_reports_no_ops() {
        let mut list = [1, 2, 3];
        assert!(move_entry(&mut list, 0, 9), "past the end: to the end");
        assert_eq!(list, [2, 3, 1]);
        assert!(!move_entry(&mut list, 2, 9), "already last");
        assert!(!move_entry(&mut list, 1, 1), "same place");
        assert!(!move_entry(&mut list, 3, 0), "no such entry");
        assert_eq!(list, [2, 3, 1], "a no-op changes nothing");
        assert!(!move_entry::<u8>(&mut [], 0, 0), "empty list");
    }
}
