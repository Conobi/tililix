//! Immutable views of the tables that share their chunks with the live tables.

use super::chunk::split;
use super::{LinkEntry, LinkRef};
use crate::storage::style::{LinkId, Style, StyleId};
use crate::sync::Arc;

/// The tables as they were when taken: the three chunk lists, no entry copies.
///
/// Ids keep their meaning here even after the live tables sweep and reuse them.
pub struct TableSnapshot {
    pub(super) styles: Vec<Arc<Vec<Style>>>,
    pub(super) clusters: Vec<Arc<Vec<Arc<str>>>>,
    pub(super) links: Vec<Arc<Vec<LinkEntry>>>,
    pub(super) epoch: u64,
    pub(super) version: u64,
}

fn entry<T>(chunks: &[Arc<Vec<T>>], id: u32) -> Option<&T> {
    let (chunk, offset) = split(id);
    chunks.get(chunk)?.get(offset)
}

impl TableSnapshot {
    /// The style of an id as of the snapshot; the default style for an unknown id.
    pub fn style(&self, id: StyleId) -> Style {
        entry(&self.styles, u32::from(id.get()))
            .copied()
            .unwrap_or_default()
    }

    /// The text of a cluster index; empty for an unknown one.
    pub fn cluster(&self, index: u32) -> &str {
        entry(&self.clusters, index).map_or("", |text| &**text)
    }

    /// The hyperlink of an id; `None` for `LinkId::NONE` and unknown ids.
    pub fn link(&self, id: LinkId) -> Option<LinkRef<'_>> {
        if id == LinkId::NONE {
            return None;
        }
        entry(&self.links, id.get()).map(|link| LinkRef {
            id: link.id.as_deref(),
            uri: &link.uri,
        })
    }

    /// The table epoch when the snapshot was taken.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The table version when the snapshot was taken.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Chunks held across the three tables.
    pub fn chunk_count(&self) -> usize {
        self.styles
            .len()
            .saturating_add(self.clusters.len())
            .saturating_add(self.links.len())
    }
}
