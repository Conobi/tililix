//! Image storage with ID/number indexing and placement tracking.
//!
//! Provides [`ImageStorage`], the in-memory store for decoded images. Images
//! are indexed by ID with FIFO insertion order preserved via [`IndexMap`] for
//! efficient eviction. Placements (instances of an image rendered into the
//! terminal grid) are tracked separately, keyed by a composite
//! [`PlacementKey`].

use indexmap::IndexMap;
use std::collections::HashMap;

use crate::command::{Compression, Display, ImageFormat};
use crate::image::LoadingImage;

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
    /// Cairo ARGB32 pixel data (pre-multiplied, 4 bytes per pixel, native byte order).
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
    /// The image this placement refers to.
    pub image_id: u32,
    /// The placement identifier within that image.
    pub placement_id: u32,
    /// Scrollback row where the placement starts (top-left corner).
    pub scrollback_row: i64,
    /// Column where the placement starts.
    pub col: u32,
    /// Number of terminal columns the placement spans.
    pub columns: u32,
    /// Number of terminal rows the placement spans.
    pub rows: u32,
    /// Optional source crop rectangle within the image.
    pub source_rect: Option<SourceRect>,
    /// Z-layer index; higher values render on top.
    pub z_index: i32,
    /// Sub-cell pixel x-offset for fine positioning.
    pub cell_x_offset: u32,
    /// Sub-cell pixel y-offset for fine positioning.
    pub cell_y_offset: u32,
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

/// State for an in-progress chunked image transfer.
///
/// Tracks the partially-received image along with display context needed
/// when the final chunk arrives and the image can be placed.
struct LoadingState {
    image_id: u32,
    loading: LoadingImage,
    and_display: bool,
    display: Option<Display>,
    placement_id: u32,
    scrollback_row: u64,
    col: usize,
}

impl std::fmt::Debug for LoadingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadingState")
            .field("image_id", &self.image_id)
            .field("accumulated_bytes", &self.loading.accumulated_bytes())
            .field("and_display", &self.and_display)
            .field("placement_id", &self.placement_id)
            .field("scrollback_row", &self.scrollback_row)
            .field("col", &self.col)
            .finish()
    }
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
    /// In-progress chunked image transfer, if any.
    loading: Option<LoadingState>,
}

impl ImageStorage {
    /// First auto-assigned image ID. Set to mid-range `u32` to avoid
    /// collisions with client-assigned IDs that typically start low.
    pub const FIRST_AUTO_ID: u32 = 2_147_483_647;

    /// Default storage limit: 320 MiB.
    pub const DEFAULT_STORAGE_LIMIT: usize = 320 * 1024 * 1024;

    /// Maximum number of placements before rejecting new ones.
    const MAX_PLACEMENTS: usize = 10_000;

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
            loading: None,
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

    /// Changes the storage byte limit.
    ///
    /// Does not immediately trigger eviction; call [`Self::evict_if_needed`]
    /// afterward if you want to enforce the new limit right away.
    pub fn set_limit(&mut self, limit: usize) {
        self.storage_limit = limit;
    }

    /// Inserts a placement into storage.
    ///
    /// The placement is keyed by its `(image_id, placement_id)` pair.
    /// Replaces any existing placement with the same key.
    pub fn add_placement(&mut self, placement: Placement) -> bool {
        if self.placements.len() >= Self::MAX_PLACEMENTS {
            log::warn!(
                "placement limit reached ({}), rejecting",
                Self::MAX_PLACEMENTS
            );
            return false;
        }
        let key = PlacementKey {
            image_id: placement.image_id,
            placement_id: placement.placement_id,
        };
        self.placements.insert(key, placement);
        self.dirty = true;
        true
    }

    /// Returns placements that overlap the given viewport range.
    ///
    /// A placement is visible if its top row is above the viewport bottom
    /// (`scrollback_row < viewport_top + visible_rows`) and its bottom row
    /// is below the viewport top (`scrollback_row + rows > viewport_top`).
    pub fn visible_placements(&self, viewport_top: u64, visible_rows: usize) -> Vec<&Placement> {
        let vp_top = viewport_top as i64;
        let vp_bottom = vp_top.saturating_add(visible_rows as i64);

        self.placements
            .values()
            .filter(|p| {
                let p_bottom = p.scrollback_row.saturating_add(p.rows as i64);
                p.scrollback_row < vp_bottom && p_bottom > vp_top
            })
            .collect()
    }

    /// Returns an iterator over all placements in storage.
    pub fn all_placements(&self) -> impl Iterator<Item = &Placement> {
        self.placements.values()
    }

    /// Evicts the oldest images (FIFO order) until total bytes is at or below
    /// the storage limit.
    ///
    /// Also removes all placements that reference evicted images.
    pub fn evict_if_needed(&mut self) {
        while self.total_bytes > self.storage_limit && !self.images.is_empty() {
            // Remove the oldest (first inserted) image.
            let (evicted_id, evicted_image) = self
                .images
                .shift_remove_index(0)
                .expect("images is non-empty");
            self.total_bytes -= evicted_image.byte_size();

            // Remove placements that reference the evicted image.
            self.placements.retain(|key, _| key.image_id != evicted_id);
        }
        self.dirty = true;
    }

    /// Returns whether a chunked image transfer is currently in progress.
    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Starts a new chunked image transfer.
    ///
    /// Initializes a `LoadingImage` and stores the display context needed
    /// for when the final chunk arrives. Any previously in-progress loading
    /// state is discarded.
    #[allow(clippy::too_many_arguments)]
    pub fn start_loading(
        &mut self,
        image_id: u32,
        format: ImageFormat,
        width: u32,
        height: u32,
        compression: Compression,
        and_display: bool,
        display: Option<Display>,
        placement_id: u32,
        scrollback_row: u64,
        col: usize,
    ) {
        self.loading = Some(LoadingState {
            image_id,
            loading: LoadingImage::new(format, width, height, compression),
            and_display,
            display,
            placement_id,
            scrollback_row,
            col,
        });
    }

    /// Appends a chunk of data to the in-progress chunked transfer.
    ///
    /// Does nothing if no loading is in progress.
    pub fn append_loading_chunk(&mut self, data: &[u8]) {
        if let Some(state) = &mut self.loading {
            state.loading.add_chunk(data);
        }
    }

    /// Finishes the in-progress chunked transfer and returns its state.
    ///
    /// Returns a tuple of `(image_id, loading_image, and_display, display,
    /// placement_id, scrollback_row, col)` for the executor to finalize.
    ///
    /// # Panics
    ///
    /// Panics if no loading is in progress.
    pub fn finish_loading(
        &mut self,
    ) -> (u32, LoadingImage, bool, Option<Display>, u32, u64, usize) {
        let state = self
            .loading
            .take()
            .expect("finish_loading called with no loading in progress");
        (
            state.image_id,
            state.loading,
            state.and_display,
            state.display,
            state.placement_id,
            state.scrollback_row,
            state.col,
        )
    }

    /// Removes all placements for the given image.
    ///
    /// If `free_data` is true, also removes the image itself from storage
    /// and subtracts its bytes from the total.
    pub fn delete_placements_by_image(&mut self, image_id: u32, free_data: bool) {
        self.placements.retain(|key, _| key.image_id != image_id);

        if free_data {
            if let Some(removed) = self.images.shift_remove(&image_id) {
                self.total_bytes -= removed.byte_size();
            }
        }
        self.dirty = true;
    }

    /// Removes a specific placement identified by image ID and placement ID.
    ///
    /// If `free_data` is true, also removes the image from storage and
    /// subtracts its bytes from the total.
    pub fn delete_placement(&mut self, image_id: u32, placement_id: u32, free_data: bool) {
        let key = PlacementKey {
            image_id,
            placement_id,
        };
        self.placements.remove(&key);

        if free_data {
            if let Some(removed) = self.images.shift_remove(&image_id) {
                self.total_bytes -= removed.byte_size();
            }
        }
        self.dirty = true;
    }

    /// Clears all placements.
    ///
    /// If `free_data` is true, also clears all images and resets the total
    /// byte count to zero.
    pub fn delete_all(&mut self, free_data: bool) {
        self.placements.clear();

        if free_data {
            self.images.clear();
            self.total_bytes = 0;
        }
        self.dirty = true;
    }

    /// Clears all placements but keeps image data intact.
    pub fn delete_all_visible(&mut self) {
        self.placements.clear();
        self.dirty = true;
    }

    /// Removes all placements at the given z-index.
    ///
    /// If `free_data` is true, also removes images that no longer have any
    /// placements referencing them.
    pub fn delete_by_z_index(&mut self, z_index: i32, free_data: bool) {
        self.placements.retain(|_, p| p.z_index != z_index);

        if free_data {
            self.free_unreferenced_images();
        }
        self.dirty = true;
    }

    /// Removes placements whose bottom edge is at or below the scrollback floor.
    ///
    /// A placement is pruned if `scrollback_row + rows <= scrollback_floor`.
    /// After pruning, any images with no remaining placements are freed.
    pub fn prune_scrollback(&mut self, scrollback_floor: u64) {
        let floor = scrollback_floor as i64;
        self.placements
            .retain(|_, p| p.scrollback_row.saturating_add(p.rows as i64) > floor);
        self.free_unreferenced_images();
        self.dirty = true;
    }

    /// Removes images that have no placements referencing them.
    fn free_unreferenced_images(&mut self) {
        let referenced_ids: std::collections::HashSet<u32> =
            self.placements.keys().map(|k| k.image_id).collect();

        let mut freed_bytes = 0usize;
        self.images.retain(|id, img| {
            if referenced_ids.contains(id) {
                true
            } else {
                freed_bytes += img.byte_size();
                false
            }
        });
        self.total_bytes -= freed_bytes;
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

    #[test]
    fn add_and_list_placements() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 2,
            height: 2,
            data: vec![0; 16],
        });
        storage.add_placement(Placement {
            image_id: 1,
            placement_id: 1,
            scrollback_row: 10,
            col: 5,
            columns: 4,
            rows: 3,
            source_rect: None,
            z_index: 0,
            cell_x_offset: 0,
            cell_y_offset: 0,
        });
        let placements = storage.visible_placements(8, 30);
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].scrollback_row, 10);
    }

    #[test]
    fn placement_outside_viewport_not_visible() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 2,
            height: 2,
            data: vec![0; 16],
        });
        storage.add_placement(Placement {
            image_id: 1,
            placement_id: 1,
            scrollback_row: 5,
            col: 0,
            columns: 4,
            rows: 3,
            source_rect: None,
            z_index: 0,
            cell_x_offset: 0,
            cell_y_offset: 0,
        });
        let placements = storage.visible_placements(100, 24);
        assert!(placements.is_empty());
    }

    #[test]
    fn eviction_removes_oldest_first() {
        let mut storage = ImageStorage::new();
        storage.set_limit(100);
        storage.store_image(StoredImage {
            id: 1,
            width: 1,
            height: 1,
            data: vec![0; 40],
        });
        storage.store_image(StoredImage {
            id: 2,
            width: 1,
            height: 1,
            data: vec![0; 40],
        });
        storage.store_image(StoredImage {
            id: 3,
            width: 1,
            height: 1,
            data: vec![0; 40],
        });
        storage.evict_if_needed();
        assert!(storage.get_image(1).is_none());
        assert!(storage.get_image(2).is_some());
        assert!(storage.get_image(3).is_some());
        assert!(storage.total_bytes() <= 100);
    }

    #[test]
    fn delete_by_id() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 2,
            height: 2,
            data: vec![0; 16],
        });
        storage.add_placement(Placement {
            image_id: 1,
            placement_id: 1,
            scrollback_row: 0,
            col: 0,
            columns: 2,
            rows: 2,
            source_rect: None,
            z_index: 0,
            cell_x_offset: 0,
            cell_y_offset: 0,
        });
        storage.delete_placements_by_image(1, false);
        assert!(storage.visible_placements(0, 100).is_empty());
        assert!(storage.get_image(1).is_some());
        storage.delete_placements_by_image(1, true);
        assert!(storage.get_image(1).is_none());
    }

    #[test]
    fn delete_all() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 1,
            height: 1,
            data: vec![0; 4],
        });
        storage.store_image(StoredImage {
            id: 2,
            width: 1,
            height: 1,
            data: vec![0; 4],
        });
        storage.add_placement(Placement {
            image_id: 1,
            placement_id: 1,
            scrollback_row: 0,
            col: 0,
            columns: 1,
            rows: 1,
            source_rect: None,
            z_index: 0,
            cell_x_offset: 0,
            cell_y_offset: 0,
        });
        storage.delete_all(true);
        assert_eq!(storage.total_bytes(), 0);
        assert!(storage.visible_placements(0, 100).is_empty());
    }

    #[test]
    fn prune_scrollback() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 1,
            height: 1,
            data: vec![0; 4],
        });
        storage.add_placement(Placement {
            image_id: 1,
            placement_id: 1,
            scrollback_row: 5,
            col: 0,
            columns: 1,
            rows: 1,
            source_rect: None,
            z_index: 0,
            cell_x_offset: 0,
            cell_y_offset: 0,
        });
        storage.prune_scrollback(10);
        assert!(storage.visible_placements(0, 100).is_empty());
        // Image freed since no placements reference it
        assert!(storage.get_image(1).is_none());
    }

    #[test]
    fn delete_by_z_index() {
        let mut storage = ImageStorage::new();
        storage.store_image(StoredImage {
            id: 1,
            width: 1,
            height: 1,
            data: vec![0; 4],
        });
        storage.add_placement(Placement {
            image_id: 1,
            placement_id: 1,
            scrollback_row: 0,
            col: 0,
            columns: 1,
            rows: 1,
            source_rect: None,
            z_index: -1,
            cell_x_offset: 0,
            cell_y_offset: 0,
        });
        storage.add_placement(Placement {
            image_id: 1,
            placement_id: 2,
            scrollback_row: 0,
            col: 5,
            columns: 1,
            rows: 1,
            source_rect: None,
            z_index: 0,
            cell_x_offset: 0,
            cell_y_offset: 0,
        });
        storage.delete_by_z_index(-1, false);
        let remaining = storage.visible_placements(0, 100);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].placement_id, 2);
    }
}
