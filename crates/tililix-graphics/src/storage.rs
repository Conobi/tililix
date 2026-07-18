//! Image storage with ID/number indexing and placement tracking.
//!
//! Provides [`ImageStorage`], the in-memory store for decoded images. Images
//! are indexed by ID with FIFO insertion order preserved via [`IndexMap`] for
//! efficient eviction. Placements (instances of an image rendered into the
//! terminal grid) are tracked separately, keyed by a composite
//! [`PlacementKey`].

use indexmap::IndexMap;
use std::collections::HashMap;

/// A decoded image held in storage.
///
/// Contains the raw pixel data (RGBA, 4 bytes per pixel) along with
/// dimensions and the assigned image ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredImage {
    /// Unique image identifier (assigned by [`ImageStorage::assign_id`]).
    pub id: u32,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Raw RGBA pixel data (4 bytes per pixel, row-major).
    pub data: Vec<u8>,
}

impl StoredImage {
    /// Returns the size of the pixel data in bytes.
    pub fn byte_size(&self) -> usize {
        self.data.len()
    }
}

/// Composite key for a placed image instance.
///
/// A single image may have multiple placements; this key uniquely
/// identifies each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlacementKey {
    /// The image this placement refers to.
    pub image_id: u32,
    /// The placement identifier within that image.
    pub placement_id: u32,
}

/// A placed instance of an image within the terminal grid.
///
/// Records where and how a particular image is rendered in the
/// scrollback buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    /// Scrollback row where the placement starts (top-left corner).
    pub scrollback_row: i64,
    /// Column where the placement starts.
    pub col: u32,
    /// Number of terminal columns the placement spans.
    pub columns: u32,
    /// Number of terminal rows the placement spans.
    pub rows: u32,
    /// Z-layer index; higher values render on top.
    pub z_index: i32,
    /// Optional source crop rectangle within the image.
    pub source_rect: Option<SourceRect>,
}

/// Source crop rectangle for a placement.
///
/// Specifies a sub-region of the stored image to display, enabling
/// partial image rendering (e.g., sprite sheets or scrolling views).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceRect {
    /// Pixel x-offset into the source image.
    pub x: u32,
    /// Pixel y-offset into the source image.
    pub y: u32,
    /// Width of the crop region in pixels.
    pub width: u32,
    /// Height of the crop region in pixels.
    pub height: u32,
}

/// In-memory store for decoded images and their placements.
///
/// Uses [`IndexMap`] for images to preserve insertion order (enabling FIFO
/// eviction when the storage limit is reached). Placements and number-to-ID
/// mappings use standard [`HashMap`]s.
///
/// # ID Assignment
///
/// Image IDs can be:
/// - Explicitly provided by the client (id > 0)
/// - Mapped from an image number (number > 0, looked up or auto-assigned)
/// - Auto-assigned starting from [`Self::FIRST_AUTO_ID`]
///
/// The auto-ID range starts at mid-`u32` to minimize collisions with
/// client-assigned IDs which typically start from low values.
#[derive(Debug)]
pub struct ImageStorage {
    /// Images indexed by ID, preserving insertion order for FIFO eviction.
    images: IndexMap<u32, StoredImage>,
    /// Placements keyed by (image_id, placement_id).
    placements: HashMap<PlacementKey, Placement>,
    /// Mapping from image number to image ID.
    number_to_id: HashMap<u32, u32>,
    /// Next auto-assigned image ID.
    next_auto_id: u32,
    /// Next auto-assigned placement ID.
    next_auto_placement_id: u32,
    /// Total bytes of pixel data currently stored.
    total_bytes: usize,
    /// Maximum allowed storage in bytes.
    storage_limit: usize,
    /// Whether the storage has been modified since the last render.
    dirty: bool,
}

impl ImageStorage {
    /// First auto-assigned image ID. Set to mid-range `u32` to avoid
    /// collisions with client-assigned IDs that typically start low.
    pub const FIRST_AUTO_ID: u32 = 2_147_483_647;

    /// Default storage limit: 320 MiB.
    pub const DEFAULT_STORAGE_LIMIT: usize = 320 * 1024 * 1024;

    /// Creates a new empty image storage with the default storage limit.
    pub fn new() -> Self {
        Self {
            images: IndexMap::new(),
            placements: HashMap::new(),
            number_to_id: HashMap::new(),
            next_auto_id: Self::FIRST_AUTO_ID,
            next_auto_placement_id: 1,
            total_bytes: 0,
            storage_limit: Self::DEFAULT_STORAGE_LIMIT,
            dirty: false,
        }
    }

    /// Creates a new image storage with a custom storage limit in bytes.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            storage_limit: limit,
            ..Self::new()
        }
    }

    /// Assigns an image ID based on the provided `image_id` and `image_number`.
    ///
    /// Resolution order:
    /// 1. If `image_id > 0`, use it directly.
    /// 2. If `image_number > 0`, look up the number in the number-to-ID map;
    ///    if not found, auto-assign a new ID and record the mapping.
    /// 3. Otherwise, auto-assign the next available ID.
    pub fn assign_id(&mut self, image_id: u32, image_number: u32) -> u32 {
        if image_id > 0 {
            return image_id;
        }

        if image_number > 0 {
            return *self.number_to_id.entry(image_number).or_insert_with(|| {
                let id = self.next_auto_id;
                self.next_auto_id = self.next_auto_id.wrapping_add(1);
                id
            });
        }

        let id = self.next_auto_id;
        self.next_auto_id = self.next_auto_id.wrapping_add(1);
        id
    }

    /// Assigns a placement ID.
    ///
    /// If `requested > 0`, uses it directly. Otherwise auto-assigns the
    /// next available placement ID.
    pub fn assign_placement_id(&mut self, requested: u32) -> u32 {
        if requested > 0 {
            return requested;
        }

        let id = self.next_auto_placement_id;
        self.next_auto_placement_id = self.next_auto_placement_id.wrapping_add(1);
        id
    }

    /// Stores an image, replacing any existing image with the same ID.
    ///
    /// Updates the total byte count and marks the storage as dirty.
    /// If an image with the same ID already exists, its byte count is
    /// subtracted before the new image is inserted.
    pub fn store_image(&mut self, image: StoredImage) {
        let new_bytes = image.byte_size();

        if let Some(existing) = self.images.get(&image.id) {
            self.total_bytes -= existing.byte_size();
        }

        self.total_bytes += new_bytes;
        self.images.insert(image.id, image);
        self.dirty = true;
    }

    /// Retrieves a reference to a stored image by ID, or `None` if not found.
    pub fn get_image(&self, id: u32) -> Option<&StoredImage> {
        self.images.get(&id)
    }

    /// Returns the total bytes of pixel data currently stored.
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Returns the configured storage limit in bytes.
    pub fn storage_limit(&self) -> usize {
        self.storage_limit
    }

    /// Returns whether the storage has been modified since the last
    /// call to [`Self::clear_dirty`].
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Clears the dirty flag.
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    /// Returns the number of images currently stored.
    pub fn image_count(&self) -> usize {
        self.images.len()
    }
}

impl Default for ImageStorage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_and_retrieve_image() {
        let mut storage = ImageStorage::new();
        let image = StoredImage {
            id: 1,
            width: 2,
            height: 2,
            data: vec![0u8; 16],
        };
        storage.store_image(image);
        assert!(storage.get_image(1).is_some());
        assert_eq!(storage.get_image(1).unwrap().width, 2);
        assert_eq!(storage.total_bytes(), 16);
    }

    #[test]
    fn auto_assign_id() {
        let mut storage = ImageStorage::new();
        let id = storage.assign_id(0, 0);
        assert_eq!(id, ImageStorage::FIRST_AUTO_ID);
        let id2 = storage.assign_id(0, 0);
        assert_eq!(id2, ImageStorage::FIRST_AUTO_ID + 1);
    }

    #[test]
    fn number_to_id_mapping() {
        let mut storage = ImageStorage::new();
        let id = storage.assign_id(0, 7);
        let id2 = storage.assign_id(0, 7);
        assert_eq!(id, id2);
    }

    #[test]
    fn explicit_id_used_directly() {
        let mut storage = ImageStorage::new();
        let id = storage.assign_id(42, 0);
        assert_eq!(id, 42);
    }

    #[test]
    fn replace_image_same_id() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 10,
            height: 10,
            data: vec![0u8; 400],
        });
        assert_eq!(storage.total_bytes(), 400);
        storage.store_image(StoredImage {
            id: 1,
            width: 2,
            height: 2,
            data: vec![0u8; 16],
        });
        assert_eq!(storage.total_bytes(), 16);
        assert_eq!(storage.get_image(1).unwrap().width, 2);
    }

    #[test]
    fn get_nonexistent_returns_none() {
        let storage = ImageStorage::new();
        assert!(storage.get_image(999).is_none());
    }
}
