//! Scrolls against a plain row-vector model of full-width and margin scrolls.

mod batch_support;
use batch_support::*;
use proptest::prelude::*;
use tililix_engine::storage::{Fill, Grid, Region};

#[derive(Clone, Debug)]
enum Op {
    Fill {
        row: u16,
        letter: u8,
    },
    Up {
        top: u16,
        bottom: u16,
        n: u16,
    },
    Down {
        top: u16,
        bottom: u16,
        n: u16,
    },
    Il {
        at: u16,
        n: u16,
    },
    Dl {
        at: u16,
        n: u16,
    },
    Band {
        top: u16,
        bottom: u16,
        left: u16,
        right: u16,
        n: u16,
        up: bool,
    },
    Erase {
        row: u16,
    },
}

#[allow(clippy::disallowed_types)]
fn op(rows: u16, cols: u16) -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0..rows, b'a'..=b'z').prop_map(|(row, letter)| Op::Fill { row, letter }),
        4 => (0..rows, 0..rows, 1..=rows).prop_map(|(a, b, n)| Op::Up { top: a.min(b), bottom: a.max(b), n }),
        2 => (0..rows, 0..rows, 1..=rows).prop_map(|(a, b, n)| Op::Down { top: a.min(b), bottom: a.max(b), n }),
        1 => (0..rows, 1..=rows).prop_map(|(at, n)| Op::Il { at, n }),
        1 => (0..rows, 1..=rows).prop_map(|(at, n)| Op::Dl { at, n }),
        1 => (0..rows, 0..rows, 0..cols, 0..cols, 1..=rows, any::<bool>()).prop_map(|(a, b, c, d, n, up)|
            Op::Band { top: a.min(b), bottom: a.max(b), left: c.min(d), right: c.max(d), n, up }),
        1 => (0..rows).prop_map(|row| Op::Erase { row }),
    ]
}

/// Rotates `rows[top..=bottom]` by `n` and blanks the vacated rows; returns the rows that left (up only).
fn model_rotate(m: &mut [Vec<u8>], top: usize, bottom: usize, n: usize, up: bool) -> Vec<Vec<u8>> {
    let n = n.min(bottom - top + 1);
    let cols = m[0].len();
    let mut left = Vec::new();
    if up {
        for _ in 0..n {
            left.push(m[top].clone());
            m[top..=bottom].rotate_left(1);
            m[bottom] = vec![b' '; cols];
        }
    } else {
        for _ in 0..n {
            m[top..=bottom].rotate_right(1);
            m[top] = vec![b' '; cols];
        }
    }
    left
}

fn text(g: &Grid, row: u16) -> Vec<u8> {
    g.row_cells(row)
        .iter()
        .map(|c| {
            c.scalar()
                .map_or(b' ', |ch| u8::try_from(u32::from(ch)).unwrap_or(b'?'))
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Axes varied: 2..=7 rows by 3..=6 columns, up to 80 operations over full and partial regions, scrolls up
    /// and down, IL, DL, margin bands, erases, history on and off. Axes fixed: ASCII letters, default fill.
    /// Catches: a ring head that is not folded before a partial rotation, a wrong wrap at `rows`, a scroll
    /// down moving the head the wrong way, `departed` slots read after the head moved, a pending row that
    /// is not the row that left.
    #[test]
    fn the_ring_equals_the_row_vector_model(
        rows in 2_u16..=7, cols in 3_u16..=6, history in any::<bool>(),
        ops in prop::collection::vec(op(7, 6), 0..80),
    ) {
        let (mut s, t) = world(rows, cols);
        s.set_history(history);
        let mut m = vec![vec![b' '; usize::from(cols)]; usize::from(rows)];
        let mut gone: Vec<Vec<u8>> = Vec::new();
        for o in ops {
            match o {
                Op::Fill { row, letter } => {
                    let row = row % rows;
                    s.grid_mut().put_ascii(row, 0, &vec![letter; usize::from(cols)], D, NONE);
                    m[usize::from(row)] = vec![letter; usize::from(cols)];
                }
                Op::Up { top, bottom, n } => {
                    let (top, bottom) = (top % rows, bottom % rows);
                    let (top, bottom) = (top.min(bottom), top.max(bottom));
                    let slots_before: Vec<u16> = (0..rows).filter_map(|r| s.grid().slot_of_row(r)).collect();
                    let r = s.scroll_up(&t, Region { top, bottom, left: 0, right: cols - 1 }, n, Fill::BLANK);
                    let left = model_rotate(&mut m, top.into(), bottom.into(), n.into(), true);
                    // Every full-width region that starts at row 0 sends the rows that leave to history.
                    if history && top == 0 {
                        prop_assert_eq!(usize::from(r.into_history), left.len().min(usize::from(rows)));
                        gone.extend(left);
                        let expect: Vec<u16> = slots_before.iter().copied().take(usize::from(r.into_history)).collect();
                        prop_assert_eq!(s.departed(), &expect[..]);
                    }
                }
                Op::Down { top, bottom, n } => {
                    let (top, bottom) = (top % rows, bottom % rows);
                    let (top, bottom) = (top.min(bottom), top.max(bottom));
                    s.scroll_down(Region { top, bottom, left: 0, right: cols - 1 }, n, Fill::BLANK);
                    model_rotate(&mut m, top.into(), bottom.into(), n.into(), false);
                }
                Op::Il { at, n } => {
                    let at = at % rows;
                    s.insert_lines(at, n, Region::full(s.size()), Fill::BLANK);
                    model_rotate(&mut m, at.into(), usize::from(rows) - 1, n.into(), false);
                }
                Op::Dl { at, n } => {
                    let at = at % rows;
                    s.delete_lines(at, n, Region::full(s.size()), Fill::BLANK);
                    model_rotate(&mut m, at.into(), usize::from(rows) - 1, n.into(), true);
                }
                Op::Band { top, bottom, left, right, n, up } => {
                    let (top, bottom, left, right) = (top % rows, bottom % rows, left % cols, right % cols);
                    let (top, bottom) = (top.min(bottom), top.max(bottom));
                    let (left, right) = (left.min(right), left.max(right));
                    if left == 0 && right == cols - 1 { continue; }
                    let reg = Region { top, bottom, left, right };
                    if up { s.scroll_up(&t, reg, n, Fill::BLANK); } else { s.scroll_down(reg, n, Fill::BLANK); }
                    let n = usize::from(n).min(usize::from(bottom - top) + 1);
                    let (l, r) = (usize::from(left), usize::from(right));
                    for _ in 0..n {
                        if up {
                            for y in usize::from(top)..usize::from(bottom) { let src = m[y + 1][l..=r].to_vec(); m[y][l..=r].copy_from_slice(&src); }
                            m[usize::from(bottom)][l..=r].fill(b' ');
                        } else {
                            for y in (usize::from(top) + 1..=usize::from(bottom)).rev() { let src = m[y - 1][l..=r].to_vec(); m[y][l..=r].copy_from_slice(&src); }
                            m[usize::from(top)][l..=r].fill(b' ');
                        }
                    }
                }
                Op::Erase { row } => {
                    let row = row % rows;
                    s.grid_mut().erase_rows(row..row + 1, Fill::BLANK);
                    m[usize::from(row)] = vec![b' '; usize::from(cols)];
                }
            }
            for r in 0..rows {
                prop_assert_eq!(&text(s.grid(), r), &m[usize::from(r)], "row {}", r);
            }
            prop_assert!(s.grid().validate(&t).is_ok(), "{:?}", s.grid().validate(&t));
            let mut uids: Vec<_> = (0..rows).filter_map(|r| s.grid().live_row(r)).map(|l| l.uid).collect();
            uids.sort_by_key(|u| format!("{u:?}"));
            uids.dedup();
            prop_assert_eq!(uids.len(), usize::from(rows));
        }
        s.settle(&t);
        if history {
            let seen: Vec<Vec<u8>> = batch_support::lines(&s).iter().map(|l| l.text.as_bytes().to_vec()).collect();
            let want: Vec<Vec<u8>> = gone.iter().map(|g| { let mut v = g.clone(); while v.last() == Some(&b' ') { v.pop(); } v }).collect();
            prop_assert_eq!(seen, want);
        }
    }
}

/// A fixed case: three full scrolls then a partial rotation then a scroll down (a mutation caught only by the
/// random test would not be proof enough).
#[test]
fn a_full_scroll_a_partial_rotation_and_a_scroll_down_agree_with_the_model() {
    let (mut s, t) = world(5, 4);
    for r in 0..5 {
        s.grid_mut().put_ascii(r, 0, &[b'a' + r as u8; 4], D, NONE);
    }
    for _ in 0..7 {
        scroll(&mut s, &t, 1);
    }
    s.grid_mut().put_ascii(0, 0, b"zzzz", D, NONE);
    s.scroll_up(
        &t,
        Region {
            top: 1,
            bottom: 3,
            left: 0,
            right: 3,
        },
        1,
        Fill::BLANK,
    );
    s.scroll_down(Region::full(s.size()), 2, Fill::BLANK);
    assert_eq!(text(s.grid(), 0), b"    ");
    assert_eq!(text(s.grid(), 2), b"zzzz");
}

#[test]
fn a_full_scroll_stamps_each_new_row_once_and_copies_no_cell() {
    let (mut s, t) = world(24, 80);
    s.set_history(false);
    for _ in 0..100 {
        scroll(&mut s, &t, 1);
    }
    let st = s.stats();
    assert_eq!(
        (st.rows_stamped, st.cells_copied, st.rows_frozen_inline),
        (100, 0, 0)
    );
}

#[test]
fn stats_match_the_generic_path_for_n_rows() {
    let (mut s, t) = world(24, 80);
    s.set_history(false);
    scroll(&mut s, &t, 3);
    assert_eq!(s.stats().rows_stamped, 3);
    s.scroll_down(Region::full(s.size()), 3, Fill::BLANK);
    assert_eq!(
        s.stats().rows_stamped,
        6,
        "the generic path stamps the same per row"
    );
}
