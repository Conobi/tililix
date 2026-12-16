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

/// The display keys a placement keeps (source rectangle, offsets, size in cells, layer).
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
}

fn saturate(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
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
        }
    }

    /// Cells covered (columns, rows) by an `image_w` x `image_h` image at `cell` pixels per
    /// cell: the source rectangle cut to the image, scaled by `c`/`r` (one set keeps the aspect
    /// ratio), plus the offsets, rounded up. `None` while the cell size is unknown or the
    /// source rectangle is empty. All arithmetic is `u64` with saturating conversion.
    pub fn extent(&self, image_w: u32, image_h: u32, cell: (u32, u32)) -> Option<(u32, u32)> {
        let (cw, ch) = (u64::from(cell.0), u64::from(cell.1));
        if cw == 0 || ch == 0 {
            return None;
        }
        let cut = |avail: u32, want: u32| {
            let avail = u64::from(avail);
            if want == 0 {
                avail
            } else {
                avail.min(u64::from(want))
            }
        };
        let sw = cut(image_w.saturating_sub(self.x), self.width);
        let sh = cut(image_h.saturating_sub(self.y), self.height);
        if sw == 0 || sh == 0 {
            return None;
        }
        let (cols, rows) = (u64::from(self.columns), u64::from(self.rows));
        let (pw, ph) = match (cols, rows) {
            (0, 0) => (sw, sh),
            (c, 0) => {
                let pw = c.saturating_mul(cw);
                (pw, sh.saturating_mul(pw).checked_div(sw).unwrap_or(0))
            }
            (0, r) => {
                let ph = r.saturating_mul(ch);
                (sw.saturating_mul(ph).checked_div(sh).unwrap_or(0), ph)
            }
            (c, r) => (c.saturating_mul(cw), r.saturating_mul(ch)),
        };
        let across = u64::from(self.x_offset).saturating_add(pw).div_ceil(cw);
        let down = u64::from(self.y_offset).saturating_add(ph).div_ceil(ch);
        Some((saturate(across.max(1)), saturate(down.max(1))))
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
