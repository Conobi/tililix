use tililix_engine::graphics::display::geometry::{
    cell_offset, clip_bottom, clip_top, grid_size, layer_of, pixel_size, scale_dimension,
    source_rect, Layer, Src,
};
use tililix_engine::graphics::placement::Geometry;

fn geo(columns: u32, rows: u32) -> Geometry {
    Geometry {
        columns,
        rows,
        ..Geometry::default()
    }
}

// Catches: scale_dimension adding 0 instead of half the divisor.
#[test]
fn scale_dimension_rounds_half_up_and_saturates() {
    assert_eq!(scale_dimension(5, 1, 2), 3);
    assert_eq!(scale_dimension(4, 1, 2), 2);
    assert_eq!(scale_dimension(u32::MAX, u32::MAX, 1), u32::MAX);
    assert_eq!(scale_dimension(7, 3, 0), 0);
}

#[test]
fn both_columns_and_rows_set_return_exactly_those_without_a_cell_size() {
    assert_eq!(grid_size(&geo(7, 9), 100, 50, (0, 0)), (7, 9));
}

#[test]
fn an_x_offset_is_taken_off_the_requested_width() {
    let g = Geometry {
        columns: 1,
        x_offset: 5,
        ..Geometry::default()
    };
    // width 10 - 5 = 5 px, height round(5 * 50 / 100) = 3 px, offsets added back: 1 x 1 cells.
    assert_eq!(grid_size(&g, 100, 50, (10, 20)), (1, 1));
    assert_eq!(pixel_size(&g, source_rect(&g, 100, 50), (10, 20)), (5, 3));
}

#[test]
fn the_native_size_and_the_aspect_ratio_cases() {
    let cell = (10, 20);
    assert_eq!(grid_size(&geo(0, 0), 100, 50, cell), (10, 3));
    assert_eq!(grid_size(&geo(4, 0), 100, 50, cell), (4, 1));
    assert_eq!(grid_size(&geo(0, 2), 100, 50, cell), (8, 2));
    let source = Geometry {
        x: 10,
        width: 30,
        height: 20,
        ..Geometry::default()
    };
    assert_eq!(grid_size(&source, 100, 50, cell), (3, 1));
    let past = Geometry {
        x: 200,
        ..Geometry::default()
    };
    assert_eq!(
        grid_size(&past, 100, 50, cell),
        (0, 3),
        "a source past the image: zero wide, the height rounds up"
    );
    assert_eq!(
        Geometry {
            x: 200,
            ..Geometry::default()
        }
        .extent(100, 50, cell),
        None,
        "extent calls that empty"
    );
    assert_eq!(
        grid_size(&geo(0, 0), 100, 50, (0, 0)),
        (0, 0),
        "no cell size"
    );
}

#[test]
fn the_source_rectangle_is_cut_to_the_image() {
    let g = Geometry {
        x: 500,
        y: 500,
        width: 5,
        height: 5,
        ..Geometry::default()
    };
    assert_eq!(
        source_rect(&g, 100, 50),
        Src {
            x: 100,
            y: 50,
            w: 0,
            h: 0
        }
    );
    assert_eq!(
        source_rect(&Geometry::default(), 100, 50),
        Src {
            x: 0,
            y: 0,
            w: 100,
            h: 50
        }
    );
}

#[test]
fn the_cell_offset_is_clamped_inside_the_first_cell() {
    let g = Geometry {
        x_offset: 99,
        y_offset: 99,
        ..Geometry::default()
    };
    assert_eq!(cell_offset(&g, (10, 20)), (9, 19));
    assert_eq!(cell_offset(&g, (0, 0)), (0, 0));
}

#[test]
fn layers_split_at_the_documented_boundaries() {
    assert_eq!(layer_of(i32::MIN), Layer::BelowBackground);
    assert_eq!(layer_of(i32::MIN / 2 - 1), Layer::BelowBackground);
    assert_eq!(layer_of(i32::MIN / 2), Layer::BelowText);
    assert_eq!(layer_of(-1), Layer::BelowText);
    assert_eq!(layer_of(0), Layer::AboveText);
    assert_eq!(layer_of(i32::MAX), Layer::AboveText);
}

#[test]
fn clip_top_keeps_the_source_offset_of_a_scaled_placement() {
    // 100 x 80 image shown on 4 rows: each row shows 20 source pixels.
    let g = geo(0, 4);
    let one = clip_top(&g, 100, 80, (10, 20), 1, 4).expect("one row off the top");
    assert_eq!(
        one,
        Geometry {
            x: 0,
            y: 20,
            width: 100,
            height: 60,
            rows: 3,
            ..Geometry::default()
        }
    );
    let three = clip_top(&g, 100, 80, (10, 20), 3, 4).expect("three rows off the top");
    assert_eq!(
        three,
        Geometry {
            x: 0,
            y: 60,
            width: 100,
            height: 20,
            rows: 1,
            ..Geometry::default()
        }
    );
}

#[test]
fn clip_top_of_a_native_size_placement_uses_the_cell_height() {
    let g = Geometry::default();
    let one = clip_top(&g, 100, 50, (10, 20), 1, 4).expect("20 px off the top");
    assert_eq!((one.y, one.height, one.rows), (20, 30, 0));
    assert_eq!(
        clip_top(&g, 100, 50, (10, 20), 3, 4),
        None,
        "60 px is more than the image"
    );
}

#[test]
fn clip_bottom_shrinks_the_source_height() {
    let one = clip_bottom(&geo(0, 4), 100, 80, (10, 20), 1, 4).expect("one row off the bottom");
    assert_eq!(
        one,
        Geometry {
            x: 0,
            y: 0,
            width: 100,
            height: 60,
            rows: 3,
            ..Geometry::default()
        }
    );
    let native = clip_bottom(&Geometry::default(), 100, 100, (10, 20), 1, 4).expect("native");
    assert_eq!((native.y, native.height, native.rows), (0, 60, 0));
    let shifted = Geometry {
        y_offset: 5,
        ..Geometry::default()
    };
    let native = clip_bottom(&shifted, 100, 100, (10, 20), 1, 4).expect("native with an offset");
    assert_eq!(native.height, 55, "the first cell loses its y offset");
}

#[test]
fn clip_bottom_refuses_an_empty_source_and_an_unknown_cell() {
    let empty = Geometry {
        y: 200,
        ..Geometry::default()
    };
    assert_eq!(clip_bottom(&empty, 100, 50, (10, 20), 1, 4), None);
    assert_eq!(
        clip_bottom(&Geometry::default(), 100, 50, (0, 0), 1, 4),
        None
    );
}

#[test]
fn kernels_never_panic_on_extreme_inputs() {
    let values = [0, 1, 2, 9_999, 10_000, u32::MAX];
    for &a in &values {
        for &b in &values {
            for &c in &values {
                let g = Geometry {
                    columns: a,
                    rows: b,
                    x_offset: c,
                    y_offset: c,
                    x: c,
                    y: a,
                    width: b,
                    height: a,
                    ..Geometry::default()
                };
                let _ = scale_dimension(a, b, c);
                let _ = grid_size(&g, a, b, (c, a));
                let _ = pixel_size(&g, source_rect(&g, a, b), (c, a));
                let _ = clip_top(&g, a, b, (c, a), 1, 2);
                let _ = clip_bottom(&g, a, b, (c, a), 1, 2);
            }
        }
    }
}
use tililix_engine::graphics::display::virt::{render_placement, VirtRect, VirtRun};

fn dog(run: VirtRun, target: (u32, u32)) -> Option<VirtRect> {
    render_placement(&run, target, (500, 306), (36, 80))
}

/// Offsets, source rectangle and destination size of a rendered run.
type Parts = ((u32, u32), (u32, u32, u32, u32), (u32, u32));

fn rect(r: &VirtRect) -> Parts {
    (
        (r.offset_x, r.offset_y),
        (r.src.x, r.src.y, r.src.w, r.src.h),
        (r.dest_w, r.dest_h),
    )
}

#[test]
fn a_wide_image_on_a_four_by_two_grid_is_centred_row_by_row() {
    let row0 = dog(
        VirtRun {
            row: 0,
            col: 0,
            width: 4,
            height: 1,
        },
        (4, 2),
    )
    .expect("row 0");
    assert_eq!(rect(&row0), ((0, 36), (0, 0, 500, 153), (144, 44)));
    let row1 = dog(
        VirtRun {
            row: 1,
            col: 0,
            width: 4,
            height: 1,
        },
        (4, 2),
    )
    .expect("row 1");
    assert_eq!(rect(&row1), ((0, 0), (0, 153, 500, 153), (144, 44)));
}

#[test]
fn smaller_grids_centre_the_image_in_the_cell_block() {
    let two = dog(
        VirtRun {
            row: 0,
            col: 0,
            width: 2,
            height: 1,
        },
        (2, 2),
    )
    .expect("2x2");
    assert_eq!((two.offset_y, two.dest_w, two.dest_h), (58, 72, 22));
    let one = dog(
        VirtRun {
            row: 0,
            col: 0,
            width: 1,
            height: 1,
        },
        (1, 1),
    )
    .expect("1x1");
    assert_eq!(rect(&one), ((0, 29), (0, 0, 500, 306), (36, 22)));
}

#[test]
fn an_unset_grid_is_the_image_size_in_cells_and_unknown_cells_give_nothing() {
    let run = VirtRun {
        row: 0,
        col: 0,
        width: 1,
        height: 1,
    };
    assert!(render_placement(&run, (0, 0), (500, 306), (36, 80)).is_some());
    assert!(render_placement(&run, (1, 1), (500, 306), (0, 80)).is_none());
    assert!(
        render_placement(&run, (70_000, 1), (500, 306), (36, 80)).is_none(),
        "wider than u16 cells"
    );
    assert!(
        render_placement(&run, (1, 1), (0, 0), (36, 80)).is_none(),
        "an empty image"
    );
}

// Catches: a sliver of half a pixel rounding down to an empty source rectangle that is listed anyway.
#[test]
fn a_run_whose_source_rounds_to_nothing_is_not_drawn() {
    let run = VirtRun {
        row: 6,
        col: 0,
        width: 1,
        height: 1,
    };
    assert_eq!(render_placement(&run, (16, 7), (3402, 136), (63, 8)), None);
}

proptest::proptest! {
    #[test]
    fn rendered_sizes_stay_inside_the_run(
        cols in 1_u32..40, rows in 1_u32..40, cw in 1_u32..64, ch in 1_u32..64,
        iw in 1_u32..4_000, ih in 1_u32..4_000, rr in 0_u32..40, cc in 0_u32..40, w in 1_u32..40,
    ) {
        let run = VirtRun { row: rr % rows, col: cc % cols, width: w.min(cols - cc % cols), height: 1 };
        if let Some(r) = render_placement(&run, (cols, rows), (iw, ih), (cw, ch)) {
            proptest::prop_assert!(r.dest_w <= run.width * cw + 1);
            proptest::prop_assert!(r.dest_h <= ch + 1);
            proptest::prop_assert!(r.src.w > 0 && r.src.h > 0);
            proptest::prop_assert!(r.src.x <= iw && r.src.y <= ih);
        }
    }
}
