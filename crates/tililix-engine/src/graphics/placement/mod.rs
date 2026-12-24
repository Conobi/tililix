//! Placements: ids, keys, where a placement sits, its geometry and the store's index of them.

use std::num::NonZeroU32;

use crate::graphics::budget::Lease;
use crate::graphics::command::Display;
use crate::graphics::store::port::Anchor;

pub mod index;

pub use index::{ChainFault, PlacementIndex};

/// A non-zero image id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImageId(NonZeroU32);

impl ImageId {
    /// The smallest id.
    pub const MIN: ImageId = ImageId(NonZeroU32::MIN);
    /// The largest id.
    pub const MAX: ImageId = ImageId(NonZeroU32::MAX);

    /// `None` for 0, which means "no id".
    pub const fn new(n: u32) -> Option<ImageId> {
        match NonZeroU32::new(n) {
            Some(v) => Some(ImageId(v)),
            None => None,
        }
    }

    /// The number.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// A placement id within an image; `p=0` placements live in their own namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs)] // external is the program's `p`, internal an engine-made id
pub enum PlacementSlot {
    External(u32),
    Internal(u32),
}

/// Image and slot. Keys sort by image, external ids before internal ones, then by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlacementKey {
    /// The image.
    pub image: ImageId,
    /// The slot in the image.
    pub slot: PlacementSlot,
}

impl PlacementKey {
    /// The smallest key of `image`.
    pub const fn first(image: ImageId) -> PlacementKey {
        PlacementKey {
            image,
            slot: PlacementSlot::External(0),
        }
    }

    /// The largest key of `image`.
    pub const fn last(image: ImageId) -> PlacementKey {
        PlacementKey {
            image,
            slot: PlacementSlot::Internal(u32::MAX),
        }
    }

    /// Below every key.
    pub const MIN: PlacementKey = PlacementKey::first(ImageId::MIN);
    /// Above every key.
    pub const MAX: PlacementKey = PlacementKey::last(ImageId::MAX);
}

/// Where a placement sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // `dh` and `dv` are the `H` and `V` offsets in cells
pub enum Anchored {
    Fixed {
        anchor: Anchor,
    },
    Virtual,
    Relative {
        parent: PlacementKey,
        dh: i32,
        dv: i32,
    },
}

/// The display keys a placement keeps (source rectangle, offsets, size in cells, layer), and the
/// cell size in effect when it was placed.
///
/// A placement sized by its source pixels (no `c`, no `r`) is drawn scaled by how much the cell
/// size changed since `cell`, so it zooms with the text around it instead of keeping its pixels
/// and covering the prompt (see `display::geometry::native_scale`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)] // the field names follow the keys
pub struct Geometry {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub x_offset: u32,
    pub y_offset: u32,
    pub columns: u32,
    pub rows: u32,
    pub z: i32,
    /// Device pixels per cell when placed; `(0, 0)` while that was unknown (never scaled).
    pub cell: (u32, u32),
}

impl Geometry {
    /// The geometry of `d`; offsets are clamped inside the first cell when the cell size is known.
    pub fn from_display(d: &Display, cell: (u32, u32)) -> Geometry {
        let clamp = |off: u32, size: u32| {
            if size == 0 {
                off
            } else {
                off.min(size.saturating_sub(1))
            }
        };
        Geometry {
            x: d.x,
            y: d.y,
            width: d.width,
            height: d.height,
            x_offset: clamp(d.x_offset, cell.0),
            y_offset: clamp(d.y_offset, cell.1),
            columns: d.columns,
            rows: d.rows,
            z: d.z,
            cell,
        }
    }

    /// Cells covered (columns, rows) by an `image_w` x `image_h` image at `cell` pixels per
    /// cell, as the fork computes it (see `display::geometry::grid_size`). `None` while the cell
    /// size is unknown or the source rectangle is empty. Pixel sizes saturate at `u32`.
    pub fn extent(&self, image_w: u32, image_h: u32, cell: (u32, u32)) -> Option<(u32, u32)> {
        let (cols, rows) =
            crate::graphics::display::geometry::grid_size(self, image_w, image_h, cell);
        (cols > 0 && rows > 0).then_some((cols, rows))
    }
}

/// One placement: where it sits, its geometry, its creation stamp and the lease that pays for it.
#[derive(Debug)]
pub struct Placement {
    /// Its key.
    pub key: PlacementKey,
    /// Where it sits.
    pub anchored: Anchored,
    /// Its display keys.
    pub geometry: Geometry,
    /// Creation stamp; renewed by a replacement.
    pub created: u64,
    height: u8,
    charge: Lease,
}

impl Placement {
    /// A placement paid for by `charge`; `height` is its subtree bound (0 for a new leaf).
    pub fn new(
        key: PlacementKey,
        anchored: Anchored,
        geometry: Geometry,
        created: u64,
        height: u8,
        charge: Lease,
    ) -> Placement {
        Placement {
            key,
            anchored,
            geometry,
            created,
            height,
            charge,
        }
    }

    /// An upper bound of the height of the subtree below it (0 = no children).
    pub fn height(&self) -> u8 {
        self.height
    }

    pub(crate) fn set_height(&mut self, height: u8) {
        self.height = height;
    }

    /// Bytes the placement's lease holds.
    pub fn charge_bytes(&self) -> u64 {
        self.charge.bytes()
    }
}
