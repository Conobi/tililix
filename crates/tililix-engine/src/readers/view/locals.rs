//! The id namespace of frozen rows: styles, clusters and links numbered for one fill.

use crate::sync::Arc;
use std::collections::BTreeMap;

use crate::storage::block::LinkOwned;
use crate::storage::{Color, LinkId, LinkRef, Style, StyleId};

/// Cluster texts one fill may intern, in bytes; past it a cluster cell keeps its first scalar.
pub const LOCAL_CLUSTER_BYTES_MAX: usize = 8 << 20;

/// Links one fill may intern.
pub const LOCAL_LINKS_MAX: usize = 65_535;

/// Id and URI bytes of the links one fill may intern; past it a link cell loses its link.
pub const LOCAL_LINK_BYTES_MAX: usize = 4 << 20;

/// A link held once: the lookup key and the table entry share the strings.
#[derive(Debug)]
struct HeldLink {
    id: Option<Arc<str>>,
    uri: Arc<str>,
}

type LinkKey = (Option<Arc<str>>, Arc<str>);

/// Styles a fill may number: the 16-bit id space minus the default.
const STYLES_MAX: usize = 65_535;

type StyleKey = (u32, u32, u32, u32, u16);

fn color_key(c: Color) -> u32 {
    match c {
        Color::Default => 0,
        Color::Palette(n) => 0x0100_0000 | u32::from(n),
        Color::Rgb(r, g, b) => 0x0200_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b),
    }
}

fn key_of(s: &Style) -> StyleKey {
    (
        color_key(s.fg),
        color_key(s.bg),
        color_key(s.underline_color),
        s.link.get(),
        s.attrs.bits(),
    )
}

/// Frame-local styles, clusters and links of the frozen rows of one fill. Ids are dense from 1
/// (style 0 is the default, link 0 none); a fill that needs more than the 16-bit style space
/// degrades the overflow to the default style and counts it.
#[derive(Default, Debug)]
pub struct FrameLocals {
    styles: Vec<Style>,
    style_ids: BTreeMap<StyleKey, StyleId>,
    style_cap: Option<usize>,
    clusters: Vec<Box<str>>,
    cluster_ids: BTreeMap<Box<str>, u32>,
    cluster_bytes: usize,
    links: Vec<HeldLink>,
    /// Links with an explicit id only: one without an id is a link of its own every time.
    link_ids: BTreeMap<LinkKey, LinkId>,
    link_bytes: usize,
    degraded_styles: u32,
    degraded_clusters: u32,
    degraded_links: u32,
}

impl FrameLocals {
    /// The local id of `style`; the default style is id 0. Past the style space a new style
    /// degrades to the default and is counted.
    pub fn style(&mut self, style: &Style) -> StyleId {
        if *style == Style::default() {
            return StyleId::DEFAULT;
        }
        let key = key_of(style);
        if let Some(id) = self.style_ids.get(&key) {
            return *id;
        }
        let cap = self.style_cap.unwrap_or(STYLES_MAX).min(STYLES_MAX);
        if self.styles.len() >= cap || self.styles.try_reserve(1).is_err() {
            self.degraded_styles = self.degraded_styles.saturating_add(1);
            return StyleId::DEFAULT;
        }
        self.styles.push(*style);
        let raw = u16::try_from(self.styles.len()).unwrap_or(u16::MAX);
        let id = StyleId::from_raw(raw);
        self.style_ids.insert(key, id);
        id
    }

    /// The local id of a hyperlink. Links with the same explicit id and URI share one id; a link
    /// without an id is always a new one, as in the live table. `LinkId::NONE` (counted) once the
    /// link count or byte cap is reached.
    pub fn link(&mut self, link: &LinkOwned) -> LinkId {
        let key: Option<LinkKey> = link
            .id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(|id| (Some(id.into()), link.uri.as_str().into()));
        if let Some(id) = key.as_ref().and_then(|k| self.link_ids.get(k)) {
            return *id;
        }
        let bytes = link
            .uri
            .len()
            .saturating_add(link.id.as_ref().map_or(0, String::len));
        let total = self.link_bytes.saturating_add(bytes);
        if self.links.len() >= LOCAL_LINKS_MAX
            || total > LOCAL_LINK_BYTES_MAX
            || self.links.try_reserve(1).is_err()
        {
            self.degraded_links = self.degraded_links.saturating_add(1);
            return LinkId::NONE;
        }
        let (id, uri) = match key {
            Some((id, uri)) => (id, uri),
            None => (None, link.uri.as_str().into()),
        };
        self.links.push(HeldLink {
            id: id.clone(),
            uri: Arc::clone(&uri),
        });
        self.link_bytes = total;
        let local = LinkId::from_raw(u32::try_from(self.links.len()).unwrap_or(u32::MAX));
        if id.is_some() {
            self.link_ids.insert((id, uri), local);
        }
        local
    }

    /// The local index of a cluster text; `u32::MAX` (no cluster) once the byte cap is reached.
    pub fn cluster(&mut self, text: &str) -> u32 {
        if let Some(i) = self.cluster_ids.get(text) {
            return *i;
        }
        let bytes = self.cluster_bytes.saturating_add(text.len());
        if bytes > LOCAL_CLUSTER_BYTES_MAX || self.clusters.try_reserve(1).is_err() {
            self.degraded_clusters = self.degraded_clusters.saturating_add(1);
            return u32::MAX;
        }
        let index = u32::try_from(self.clusters.len()).unwrap_or(u32::MAX);
        let boxed: Box<str> = text.into();
        self.clusters.push(boxed.clone());
        self.cluster_ids.insert(boxed, index);
        self.cluster_bytes = bytes;
        index
    }

    /// The style behind a local id; the default style for 0 or an unknown id.
    pub fn resolve_style(&self, id: StyleId) -> Style {
        usize::from(id.get())
            .checked_sub(1)
            .and_then(|i| self.styles.get(i))
            .copied()
            .unwrap_or_default()
    }

    /// The cluster text behind a local index; empty for an unknown one.
    pub fn resolve_cluster(&self, index: u32) -> &str {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.clusters.get(i))
            .map_or("", |b| b)
    }

    /// The hyperlink behind a local id; `None` for `LinkId::NONE` or an unknown id.
    pub fn resolve_link(&self, id: LinkId) -> Option<LinkRef<'_>> {
        let i = usize::try_from(id.get()).ok()?.checked_sub(1)?;
        let l = self.links.get(i)?;
        Some(LinkRef {
            id: l.id.as_deref(),
            uri: &l.uri,
        })
    }

    /// Styles that fell back to the default since the last `clear`.
    pub fn degraded_styles(&self) -> u32 {
        self.degraded_styles
    }

    /// Clusters that were not interned since the last `clear`.
    pub fn degraded_clusters(&self) -> u32 {
        self.degraded_clusters
    }

    /// Links that lost their link to the count or byte cap since the last `clear`.
    pub fn degraded_links(&self) -> u32 {
        self.degraded_links
    }

    /// Empties every table and counter, keeping the allocations' capacity where the maps allow.
    pub fn clear(&mut self) {
        self.styles.clear();
        self.style_ids.clear();
        self.clusters.clear();
        self.cluster_ids.clear();
        self.cluster_bytes = 0;
        self.links.clear();
        self.link_ids.clear();
        self.link_bytes = 0;
        self.degraded_styles = 0;
        self.degraded_clusters = 0;
        self.degraded_links = 0;
    }

    /// Lowers the style cap for tests of the degrade path.
    pub(crate) fn set_style_cap(&mut self, cap: usize) {
        self.style_cap = Some(cap);
    }

    /// Bytes the tables hold, by capacity (the maps by a node estimate).
    pub fn bytes(&self) -> usize {
        let node = 48_usize;
        self.styles
            .capacity()
            .saturating_mul(std::mem::size_of::<Style>())
            .saturating_add(self.style_ids.len().saturating_mul(node))
            .saturating_add(self.cluster_bytes.saturating_mul(2))
            .saturating_add(self.clusters.capacity().saturating_mul(16))
            .saturating_add(self.cluster_ids.len().saturating_mul(node))
            .saturating_add(self.link_bytes)
            .saturating_add(
                self.links
                    .capacity()
                    .saturating_mul(std::mem::size_of::<HeldLink>()),
            )
            .saturating_add(self.link_ids.len().saturating_mul(node))
    }
}
