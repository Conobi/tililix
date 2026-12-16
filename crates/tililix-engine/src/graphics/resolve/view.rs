//! The per-screen state `resolve` keeps between frames.

use crate::graphics::placement::ImageId;
use crate::graphics::resolve::virt::ScanRun;
use crate::graphics::resolve::ResolvedPlacement;
use crate::graphics::scanner::PlaceholderCell;
use crate::graphics::store::ImageData;
use crate::sync::Arc;

/// What a rebuilt view depended on; equal keys mean the same list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolveKey {
    pub mutations: u64,
    pub epoch: u64,
    pub cell: (u32, u32),
    pub rows: u16,
    pub cols: u16,
}

/// Cached key, scratch buffers reused between rebuilds, the count of changed frames and the
/// clock the animation code reads.
#[derive(Debug, Default)]
pub struct ViewState {
    pub(crate) key: Option<ResolveKey>,
    pub(crate) frames: u64,
    pub(crate) now_ms: u64,
    pub(crate) chain_errors: u64,
    pub(crate) scratch: Vec<ResolvedPlacement>,
    pub(crate) images: Vec<Arc<ImageData>>,
    pub(crate) runs: Vec<ScanRun>,
    pub(crate) cells: Vec<PlaceholderCell>,
    /// Ids handed to `note_visible`, reused between rebuilds (at most `MAX_VISIBLE_IDS`).
    pub(crate) visible: Vec<ImageId>,
}
