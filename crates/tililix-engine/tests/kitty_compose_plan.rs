//! `plan_compose` against a brute-force cell model on a small image, plus wrap cases.
use tililix_engine::graphics::command::{Compose, Composition};
use tililix_engine::graphics::compose::plan_compose;
use tililix_engine::graphics::response::{InvalWhat, KittyMessage};

fn c(x: u32, y: u32, w: u32, h: u32, left: u32, top: u32) -> Compose {
    Compose {
        image_id: 1,
        image_number: 0,
        placement_id: 0,
        dest_frame: 2,
        source_frame: 1,
        x,
        y,
        width: w,
        height: h,
        left,
        top,
        composition: Composition::AlphaBlend,
    }
}

/// The model: a rectangle is valid iff every cell lies inside the image, spelled out cell by cell.
fn model(iw: u32, ih: u32, same: bool, cap: u64, k: &Compose) -> Result<(), InvalWhat> {
    let (w, h) = (
        if k.width == 0 { iw } else { k.width },
        if k.height == 0 { ih } else { k.height },
    );
    let inside = |ox: u32, oy: u32| {
        (0..h).all(|j| {
            (0..w).all(|i| {
                u64::from(ox) + u64::from(i) < u64::from(iw)
                    && u64::from(oy) + u64::from(j) < u64::from(ih)
            })
        })
    };
    if !inside(k.x, k.y) {
        return Err(InvalWhat::DestinationRect);
    }
    if !inside(k.left, k.top) {
        return Err(InvalWhat::SourceRect);
    }
    if same {
        let cells = |ox: u32, oy: u32| -> std::collections::BTreeSet<(u64, u64)> {
            (0..h)
                .flat_map(|j| {
                    (0..w)
                        .map(move |i| (u64::from(ox) + u64::from(i), u64::from(oy) + u64::from(j)))
                })
                .collect()
        };
        if !cells(k.x, k.y).is_disjoint(&cells(k.left, k.top)) {
            return Err(InvalWhat::RectOverlap);
        }
    }
    if u64::from(w) * u64::from(h) > cap {
        return Err(InvalWhat::RectTooLarge);
    }
    Ok(())
}

// Catches: rectangle bounds summed in u32, which wraps.
#[test]
fn plan_matches_the_cell_model() {
    let (iw, ih) = (4u32, 3u32);
    let vals = [0u32, 1, 2, 3, 4, 5];
    for same in [false, true] {
        for &x in &vals {
            for &y in &vals {
                for &left in &vals {
                    for &top in &vals {
                        for &w in &vals {
                            for &h in &vals {
                                let k = c(x, y, w, h, left, top);
                                let got =
                                    plan_compose(&k, iw, ih, same, 8).map(|_| ()).map_err(|m| {
                                        match m {
                                            KittyMessage::Inval(w) => w,
                                            other => panic!("unexpected {other:?}"),
                                        }
                                    });
                                assert_eq!(got, model(iw, ih, same, 8, &k), "{k:?} same={same}");
                            }
                        }
                    }
                }
            }
        }
    }
}

// Catches: rectangle bounds summed in u32, which wraps.
#[test]
fn compose_offset_wrap_is_refused() {
    let k = c(u32::MAX, 0, 2, 2, 0, 0);
    assert_eq!(
        plan_compose(&k, 4, 4, false, 16).unwrap_err(),
        KittyMessage::Inval(InvalWhat::DestinationRect)
    );
    let k = c(0, 0, 2, 2, 1, u32::MAX);
    assert_eq!(
        plan_compose(&k, 4, 4, false, 16).unwrap_err(),
        KittyMessage::Inval(InvalWhat::SourceRect)
    );
}

#[test]
fn zero_size_means_the_whole_image() {
    let p = plan_compose(&c(0, 0, 0, 0, 0, 0), 4, 3, false, 12).unwrap();
    assert_eq!(p.size, (4, 3));
}
