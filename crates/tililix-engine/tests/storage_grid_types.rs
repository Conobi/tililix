//! Grid sizes and scroll regions.

use tililix_engine::storage::{Region, Size, SizeError, MAX_GRID_CELLS};

#[test]
fn size_checked_clamps_to_one_and_refuses_over_the_cell_cap() {
    assert_eq!(Size::checked(0, 0), Ok(Size { rows: 1, cols: 1 }));
    assert_eq!(Size::checked(24, 80), Ok(Size { rows: 24, cols: 80 }));
    assert_eq!(MAX_GRID_CELLS, 32 * 1024 * 1024);
    assert_eq!(
        Size::checked(4096, 8192).map(Size::cells),
        Ok(MAX_GRID_CELLS)
    );
    assert_eq!(Size::checked(4097, 8192), Err(SizeError::TooLarge));
    assert_eq!(Size::checked(u16::MAX, u16::MAX), Err(SizeError::TooLarge));
    assert!(Size::checked(u16::MAX, 1).is_ok());
    assert!(Size::checked(1, u16::MAX).is_ok());
}

#[test]
fn region_clamps_to_the_grid_and_rejects_the_empty() {
    let size = Size { rows: 24, cols: 80 };
    let region = Region {
        top: 2,
        bottom: 99,
        left: 0,
        right: 99,
    };
    assert_eq!(
        region.clamped(size),
        Some(Region {
            top: 2,
            bottom: 23,
            left: 0,
            right: 79
        })
    );
    assert_eq!(
        Region {
            top: 30,
            bottom: 40,
            left: 0,
            right: 9
        }
        .clamped(size),
        None
    );
    assert_eq!(
        Region {
            top: 5,
            bottom: 4,
            left: 0,
            right: 9
        }
        .clamped(size),
        None
    );
    assert_eq!(
        Region {
            top: 0,
            bottom: 3,
            left: 9,
            right: 8
        }
        .clamped(size),
        None
    );
    assert_eq!(
        Region {
            top: 0,
            bottom: 3,
            left: 90,
            right: 99
        }
        .clamped(size),
        None
    );
}

#[test]
fn region_height_and_width_rules() {
    let size = Size { rows: 24, cols: 80 };
    let full = Region::full(size);
    assert_eq!(
        full,
        Region {
            top: 0,
            bottom: 23,
            left: 0,
            right: 79
        }
    );
    assert_eq!(full.height(), 24);
    assert!(full.is_full_width(size));
    assert!(!Region { right: 78, ..full }.is_full_width(size));
    assert!(!Region { left: 1, ..full }.is_full_width(size));
    assert_eq!(
        Region {
            top: 7,
            bottom: 7,
            ..full
        }
        .height(),
        1
    );
}
