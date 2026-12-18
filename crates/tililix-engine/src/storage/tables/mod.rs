//! The style, cluster and link tables shared by both screens of a screen set.
//!
//! Entries live in chunks of 256 held as `Arc`s, so a snapshot copies the chunk lists and a write
//! to a shared chunk clones just that chunk. An intern never sweeps: a full table degrades the
//! request and asks for a sweep, which maintenance runs at an operation boundary, at most once
//! per `max_ids / 8` intern misses.

mod chunk;
mod degrade;
pub(crate) mod probe;
mod snapshot;

use std::collections::HashMap;

use super::budget::{
    cluster_fits, TableBudgets, MAX_CLUSTER_BYTES, MAX_LINK_ID_BYTES, MAX_URI_BYTES,
};
use super::cell::Cell;
use super::hash::{fold, splitmix, FoldBuild, SeededSip13Build, K3};
use super::kernels;
use super::style::{style_core, CoreKey, LinkId, Style, StyleId};
use crate::sync::Arc;
use chunk::{Payload, Pins, Slab};
use probe::{Probe, ProbeTable};
pub use snapshot::TableSnapshot;

type Index<K, V> = HashMap<K, V, SeededSip13Build>;

/// The index hash of a style: its core mixed with the link under a per-index salt.
fn index_hash(core: u64, link: LinkId, salt: u64) -> u64 {
    fold(core ^ u64::from(link.get()), (K3 ^ salt) | 1)
}

/// Takes a style id from the slab within the budgets; the caller records it in the index.
fn alloc_style(
    styles: &mut Slab<Style>,
    pins: &mut Pins,
    budgets: &TableBudgets,
    style: Style,
) -> Result<StyleId, Denied> {
    if styles.live_count() >= budgets.styles.max_ids {
        return Err(Denied::Full);
    }
    let raw = styles
        .alloc(style, pins, budgets.max_pinned_bytes)
        .map_err(|_| Denied::Pinned)?;
    Ok(StyleId::from_raw(
        u16::try_from(raw).map_err(|_| Denied::Full)?,
    ))
}

fn bytes(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// One interned hyperlink: an optional author-chosen id and the URI.
#[derive(Clone)]
pub(crate) struct LinkEntry {
    pub(crate) id: Option<Arc<str>>,
    pub(crate) uri: Arc<str>,
}

impl LinkEntry {
    fn none() -> LinkEntry {
        LinkEntry {
            id: None,
            uri: Arc::from(""),
        }
    }

    fn key(&self) -> Option<String> {
        self.id.as_deref().map(|id| link_key(id, &self.uri))
    }
}

impl Payload for Style {
    fn payload_bytes(&self) -> usize {
        0
    }
}

impl Payload for Arc<str> {
    fn payload_bytes(&self) -> usize {
        self.len()
    }
}

impl Payload for LinkEntry {
    fn payload_bytes(&self) -> usize {
        self.id
            .as_deref()
            .map_or(0, str::len)
            .saturating_add(self.uri.len())
    }
}

/// A stored hyperlink read back from the table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LinkRef<'a> {
    /// The author-chosen id, if the program gave one.
    pub id: Option<&'a str>,
    /// The target.
    pub uri: &'a str,
}

/// Index key of a link with an id; the length prefix keeps `("a", "bc")` and `("ab", "c")` apart.
fn link_key(id: &str, uri: &str) -> String {
    format!("{}:{id}{uri}", id.len())
}

fn entry_bytes(entry: &LinkEntry) -> u64 {
    bytes(
        entry
            .id
            .as_deref()
            .map_or(0, str::len)
            .saturating_add(entry.uri.len()),
    )
}

/// Why an allocation was refused.
enum Denied {
    Full,
    Pinned,
    /// The style index window is full: crafted colliding keys.
    Capped,
}

#[derive(Clone, Copy, Default)]
struct Counters {
    style_degraded: u64,
    cluster_degraded: u64,
    link_degraded: u64,
    sweeps: u64,
    misses_since_sweep: u64,
    cluster_bytes: u64,
    link_bytes: u64,
    snapshots: u64,
    stale_marks: u64,
}

/// Cumulative figures of one table set; cheap to read.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct TableUsage {
    /// Live styles, the default style included.
    pub style_entries: u32,
    /// Issued cluster entries.
    pub cluster_entries: u32,
    /// Bytes of live cluster text.
    pub cluster_bytes: u64,
    /// Issued link entries.
    pub link_entries: u32,
    /// Bytes of live link ids and URIs.
    pub link_bytes: u64,
    /// Heap bytes of the extension index, from its capacity (it keeps its capacity when cleared).
    pub extension_bytes: u64,
    /// Styles that degraded because the table was full or pinned.
    pub style_degraded: u64,
    /// Clusters refused for budget or because their probe window was full (the cell keeps its first scalar).
    pub cluster_degraded: u64,
    /// Links refused for budget (the text is written without a link).
    pub link_degraded: u64,
    /// Sweeps run.
    pub sweeps: u64,
    /// Intern misses since the last sweep, across the three tables.
    pub misses_since_sweep: u64,
    /// Chunks cloned because a snapshot shared them.
    pub chunks_cloned: u64,
    /// Snapshots taken.
    pub snapshots: u64,
    /// Sweeps refused because their marks predated a change.
    pub stale_marks: u64,
    /// Bytes of replaced chunks that live snapshots still hold.
    pub table_pinned_bytes: u64,
    /// Live styles and clusters no index build could place; found by id only until a sweep frees room.
    pub unindexed: u32,
}

/// Roots a sweep must keep: the ids reachable from the live grids and the pending rows.
///
/// Stamped with the epoch and version it was taken at: `Tables::sweep` refuses marks from before any
/// later intern, sweep or reset, because ids interned since were never marked and would be freed.
pub struct Marks {
    styles: Vec<bool>,
    clusters: Vec<bool>,
    epoch: u64,
    version: u64,
}

impl Marks {
    /// Keeps a style id. Ids that are not live are ignored.
    pub fn style(&mut self, id: StyleId) {
        if let Some(mark) = self.styles.get_mut(usize::from(id.get())) {
            *mark = true;
        }
    }

    /// Keeps a cluster index. Indices that are not live are ignored.
    pub fn cluster(&mut self, index: u32) {
        if let Some(mark) = usize::try_from(index)
            .ok()
            .and_then(|i| self.clusters.get_mut(i))
        {
            *mark = true;
        }
    }

    /// Keeps a cell's style and, if it has one, its cluster.
    pub fn cell(&mut self, cell: &Cell) {
        self.style(cell.style());
        if let Some(index) = cell.cluster_index() {
            self.cluster(index);
        }
    }
}

/// Why a sweep did not run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SkipReason {
    /// No table is full: there is nothing to reclaim for.
    NotRequested,
    /// Fewer than `max_ids / 8` intern misses since the last sweep.
    RateLimited,
    /// The marks predate an intern, sweep or reset; take them again (counted in `stale_marks`).
    StaleMarks,
}

/// What a sweep freed.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct SweepReport {
    /// Style ids freed.
    pub styles_freed: u32,
    /// Cluster indices freed.
    pub clusters_freed: u32,
    /// Link ids freed (those no surviving style names).
    pub links_freed: u32,
}

/// Result of [`Tables::sweep`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SweepOutcome {
    /// The sweep did not run.
    Skipped(SkipReason),
    /// The sweep ran.
    Swept(SweepReport),
}

fn masked(marks: &[bool], live: &[bool]) -> Vec<bool> {
    live.iter()
        .enumerate()
        .map(|(i, &is_live)| is_live && marks.get(i).copied().unwrap_or(false))
        .collect()
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The cell content an extension grows from: the lone scalar of a cell, or an issued cluster.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParentKey {
    /// A cell holding one scalar.
    Scalar(char),
    /// A cell holding a cluster of the pool.
    Cluster(u32),
}

/// A parent and a mark packed injectively into eight bytes: the parent id, then the mark shifted up one bit
/// over a tag bit (1 for a cluster parent).
///
/// Two `u32`s, not a `u64`, so an index entry with its `u32` child is 12 bytes, not 16: that is what keeps a
/// full index under 8 MiB. It hashes as the one word a `u64` would.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ExtKey {
    parent: u32,
    mark_and_tag: u32,
}

impl ExtKey {
    fn new(parent: ParentKey, mark: char) -> ExtKey {
        let (tag, parent) = match parent {
            ParentKey::Scalar(c) => (0u32, u32::from(c)),
            ParentKey::Cluster(i) => (1u32, i),
        };
        ExtKey {
            parent,
            mark_and_tag: u32::from(mark).wrapping_shl(1) | tag,
        }
    }
}

impl ExtKey {
    /// The key as the one word it hashes as.
    fn word(self) -> u64 {
        u64::from(self.mark_and_tag).wrapping_shl(32) | u64::from(self.parent)
    }
}

/// The shared style, cluster and link tables of one screen set. Styles, clusters and extensions are indexed
/// by seeded folded-multiply hashes with a probe cap; links by a seeded SipHash-1-3.
pub struct Tables {
    budgets: TableBudgets,
    styles: Slab<Style>,
    style_index: ProbeTable,
    /// Per style id, the seeded hash of the style but its link (index 0 is the default style's).
    cores: Vec<u64>,
    core_key: CoreKey,
    style_salt: u64,
    style_unindexed: u32,
    clusters: Slab<Arc<str>>,
    cluster_index: ProbeTable,
    cluster_build: FoldBuild,
    cluster_salt: u64,
    cluster_unindexed: u32,
    links: Slab<LinkEntry>,
    link_index: Index<String, LinkId>,
    pins: Pins,
    counters: Counters,
    epoch: u64,
    version: u64,
    /// `(parent, mark) -> child`: a cache of content interning, holding at most `clusters.max_entries` edges.
    /// The index holds positions in `ext_edges`.
    extensions: ProbeTable,
    ext_edges: Vec<(ExtKey, u32)>,
    ext_build: FoldBuild,
    ext_salt: u64,
    requested: bool,
    /// Set once any cluster was refused (too long or pool full); never cleared. Only then can a
    /// wide cell hold a narrow first scalar.
    clusters_refused: bool,
}

impl Tables {
    /// Empty tables. `seed` keys the hasher (the host draws it from OS entropy; tests fix it).
    /// Out-of-range budgets are clamped.
    pub fn new(budgets: TableBudgets, seed: u64) -> Tables {
        let build = SeededSip13Build::new(seed);
        let core_key = CoreKey::from_seed(seed);
        let (style_salt, cluster_salt, ext_salt) = (
            splitmix(seed ^ 0x57_u64),
            splitmix(seed ^ 0xC1_u64),
            splitmix(seed ^ 0xE7_u64),
        );
        Tables {
            budgets: budgets.clamped(),
            styles: Slab::with_reserved(Style::default()),
            style_index: ProbeTable::new(),
            cores: vec![style_core(&Style::default(), core_key)],
            core_key,
            style_salt,
            style_unindexed: 0,
            clusters: Slab::with_reserved(Arc::from("")),
            cluster_index: ProbeTable::new(),
            cluster_build: FoldBuild::new(cluster_salt),
            cluster_salt,
            cluster_unindexed: 0,
            extensions: ProbeTable::new(),
            ext_edges: Vec::new(),
            ext_build: FoldBuild::new(ext_salt),
            ext_salt,
            links: Slab::with_reserved(LinkEntry::none()),
            link_index: HashMap::with_hasher(build),
            pins: Pins::new(),
            counters: Counters::default(),
            epoch: 0,
            version: 0,
            requested: false,
            clusters_refused: false,
        }
    }

    /// Whether a cluster was ever refused: only then may a wide cell hold a narrow scalar.
    pub(crate) fn clusters_refused(&self) -> bool {
        self.clusters_refused
    }

    /// Live links, the most link entries a run of cells can add.
    pub(crate) fn live_links(&self) -> usize {
        usize::try_from(self.links.live_count().saturating_sub(1)).unwrap_or(usize::MAX)
    }

    /// Bumps when a sweep or a reset may have reused ids: a cached id is only valid for its epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Bumps on every change of content; equal versions mean equal tables.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Whether `sweep` would run now: a table asked for it and enough misses have passed.
    pub fn sweep_due(&self) -> bool {
        self.requested && self.counters.misses_since_sweep >= self.sweep_threshold()
    }

    /// Whether `id` names a live style.
    pub fn is_style_live(&self, id: StyleId) -> bool {
        self.styles.is_live(u32::from(id.get()))
    }

    /// The style of a live id; the default style for anything else.
    pub fn style(&self, id: StyleId) -> Style {
        self.styles
            .get_live(u32::from(id.get()))
            .copied()
            .unwrap_or_default()
    }

    /// The id of `style`, interning it if it is new.
    ///
    /// Never fails and never sweeps. A full table (or a write the pin cap forbids) returns the id of
    /// the nearest existing style instead, counts `style_degraded`, and asks for a sweep. A style
    /// naming a dead link loses the link.
    pub fn intern_style(&mut self, style: Style) -> StyleId {
        let style = self.without_dead_link(style);
        if style == Style::default() {
            return StyleId::DEFAULT;
        }
        let core = style_core(&style, self.core_key);
        let hash = index_hash(core, style.link, self.style_salt);
        let probe = {
            let styles = &self.styles;
            self.style_index
                .probe(hash, |id| styles.get_live(id) == Some(&style))
        };
        let denied = match probe {
            Probe::Found(id) => return StyleId::from_raw(u16::try_from(id).unwrap_or(0)),
            Probe::Vacant(slot) => {
                self.note_miss();
                match alloc_style(&mut self.styles, &mut self.pins, &self.budgets, style) {
                    Ok(id) => {
                        self.store_core(id, core);
                        self.style_index.fill(slot, hash, u32::from(id.get()));
                        self.bump();
                        if self.style_index.wants_growth() {
                            self.rebuild_style_index();
                        }
                        return id;
                    }
                    Err(denied) => denied,
                }
            }
            Probe::Capped => {
                self.note_miss();
                Denied::Capped
            }
        };
        self.counters.style_degraded = self.counters.style_degraded.saturating_add(1);
        if matches!(denied, Denied::Full | Denied::Capped) {
            self.requested = true;
        }
        let (index, styles) = (&self.style_index, &self.styles);
        let (key, salt) = (self.core_key, self.style_salt);
        degrade::degraded(style, |candidate| {
            let hash = index_hash(style_core(candidate, key), candidate.link, salt);
            index
                .find(hash, |id| styles.get_live(id) == Some(candidate))
                .and_then(|id| u16::try_from(id).ok())
                .map(StyleId::from_raw)
        })
    }

    /// Records the core of a newly issued style id.
    fn store_core(&mut self, id: StyleId, core: u64) {
        let at = usize::from(id.get());
        if self.cores.len() <= at {
            self.cores.resize(at.saturating_add(1), 0);
        }
        if let Some(slot) = self.cores.get_mut(at) {
            *slot = core;
        }
    }

    /// Indexes every live style afresh (growth or after a sweep); a style no build can place stays live and
    /// unindexed.
    fn rebuild_style_index(&mut self) {
        let ids: Vec<u32> = self.styles.live_ids().collect();
        let (styles, cores) = (&self.styles, &self.cores);
        let rebuilt = self
            .style_index
            .rebuild(&ids, self.style_salt, true, |id, salt| {
                let core = cores.get(id as usize).copied().unwrap_or(0);
                let link = styles.get(id).map_or(LinkId::NONE, |s| s.link);
                index_hash(core, link, salt)
            });
        self.style_salt = rebuilt.salt;
        self.style_unindexed = count(rebuilt.unindexed.len());
    }

    /// Indexes every live cluster afresh (growth or after a sweep).
    fn rebuild_cluster_index(&mut self) {
        let ids: Vec<u32> = self.clusters.live_ids().collect();
        let clusters = &self.clusters;
        let rebuilt = self
            .cluster_index
            .rebuild(&ids, self.cluster_salt, true, |id, salt| {
                let text = clusters.get(id).map_or("", |t| &**t);
                FoldBuild::new(salt).hash_bytes(text.as_bytes())
            });
        self.cluster_salt = rebuilt.salt;
        self.cluster_build = FoldBuild::new(rebuilt.salt);
        self.cluster_unindexed = count(rebuilt.unindexed.len());
    }

    /// The seeded key of the style core hash; the screen set hands it to the freeze palette.
    pub(crate) fn core_key(&self) -> CoreKey {
        self.core_key
    }

    /// The index hash of `style` as `intern_style` computes it (tests).
    #[cfg(any(test, feature = "work-counters"))]
    #[doc(hidden)]
    pub fn style_hash_for_test(&self, style: &Style) -> u64 {
        index_hash(
            style_core(style, self.core_key),
            style.link,
            self.style_salt,
        )
    }

    /// The index hash of a cluster text (tests).
    #[cfg(any(test, feature = "work-counters"))]
    #[doc(hidden)]
    pub fn cluster_hash_for_test(&self, text: &str) -> u64 {
        self.cluster_build.hash_bytes(text.as_bytes())
    }

    /// Whether a table asked for a sweep (tests).
    #[cfg(any(test, feature = "work-counters"))]
    #[doc(hidden)]
    pub fn sweep_requested(&self) -> bool {
        self.requested
    }

    fn without_dead_link(&self, mut style: Style) -> Style {
        if style.link != LinkId::NONE && !self.links.is_live(style.link.get()) {
            style.link = LinkId::NONE;
        }
        style
    }

    fn note_miss(&mut self) {
        self.counters.misses_since_sweep = self.counters.misses_since_sweep.saturating_add(1);
    }

    fn bump(&mut self) {
        self.version = self.version.saturating_add(1);
    }

    /// `max(1, max_ids / 8)`: 8,192 at the default budget.
    fn sweep_threshold(&self) -> u64 {
        u64::from(self.budgets.styles.max_ids.wrapping_shr(3).max(1))
    }

    /// The pool index of `text`, interning it if it is new.
    ///
    /// `None` for empty text and for text over 65 scalars or 260 bytes (the mark is dropped), and when
    /// the entry or byte budget is full (counts `cluster_degraded` and asks for a sweep; the writer
    /// keeps the cell's first scalar). Indices start at 1.
    pub fn intern_cluster(&mut self, text: &str) -> Option<u32> {
        if text.is_empty() {
            return None;
        }
        if text.len() > MAX_CLUSTER_BYTES || !cluster_fits(text.chars().count(), text.len()) {
            self.clusters_refused = true;
            return None;
        }
        let hash = self.cluster_build.hash_bytes(text.as_bytes());
        let probe = {
            let clusters = &self.clusters;
            self.cluster_index.probe(hash, |id| {
                clusters
                    .get_live(id)
                    .is_some_and(|stored| &**stored == text)
            })
        };
        let slot = match probe {
            Probe::Found(index) => return Some(index),
            Probe::Vacant(slot) => slot,
            Probe::Capped => {
                // Decided before any allocation: a refused text leaves no pool entry behind.
                self.note_miss();
                self.counters.cluster_degraded = self.counters.cluster_degraded.saturating_add(1);
                self.clusters_refused = true;
                self.requested = true;
                return None;
            }
        };
        self.note_miss();
        let next_bytes = self
            .counters
            .cluster_bytes
            .saturating_add(bytes(text.len()));
        let issued = self.clusters.live_count().saturating_sub(1);
        if issued >= self.budgets.clusters.max_entries
            || next_bytes > u64::from(self.budgets.clusters.max_bytes)
        {
            self.counters.cluster_degraded = self.counters.cluster_degraded.saturating_add(1);
            self.clusters_refused = true;
            self.requested = true;
            return None;
        }
        let entry: Arc<str> = Arc::from(text);
        let Ok(index) = self
            .clusters
            .alloc(entry, &mut self.pins, self.budgets.max_pinned_bytes)
        else {
            self.counters.cluster_degraded = self.counters.cluster_degraded.saturating_add(1);
            self.clusters_refused = true;
            return None;
        };
        self.cluster_index.fill(slot, hash, index);
        self.counters.cluster_bytes = next_bytes;
        self.bump();
        if self.cluster_index.wants_growth() {
            self.rebuild_cluster_index();
        }
        Some(index)
    }

    /// The pool index of `parent`'s text plus `mark`, interning it if it is new.
    ///
    /// A hit hashes eight bytes and reads no text. A miss builds the text (at most 260 bytes), interns it with
    /// the usual caps, budgets and counters, and records the edge only when the intern succeeded. `None` for a
    /// parent with no live text, and wherever `intern_cluster` refuses. The index is a cache of content
    /// interning, cleared wherever cluster ids are freed (`sweep_now`, `reset`) and never bumps the version.
    pub fn extend_cluster(&mut self, parent: ParentKey, mark: char) -> Option<u32> {
        self.extend_cluster_with(parent, mark, &mut String::new())
    }

    /// [`Tables::extend_cluster`] building a miss's text in the caller's buffer, so a caller that keeps one
    /// allocates nothing per mark.
    pub fn extend_cluster_with(
        &mut self,
        parent: ParentKey,
        mark: char,
        text: &mut String,
    ) -> Option<u32> {
        if let Some(child) = self.known_extension(parent, mark) {
            return Some(child);
        }
        text.clear();
        match parent {
            ParentKey::Scalar(c) => text.push(c),
            ParentKey::Cluster(i) => text.push_str(self.cluster(i)),
        }
        if text.is_empty() {
            return None;
        }
        text.push(mark);
        self.intern_extension(parent, mark, text)
    }

    /// The child recorded for `parent` plus `mark`, if any.
    pub(crate) fn known_extension(&self, parent: ParentKey, mark: char) -> Option<u32> {
        let key = ExtKey::new(parent, mark);
        let edges = &self.ext_edges;
        let at = self
            .extensions
            .find(self.ext_build.hash_words(&[key.word()]), |i| {
                edges.get(i as usize).is_some_and(|edge| edge.0 == key)
            })?;
        self.ext_edges.get(at as usize).map(|edge| edge.1)
    }

    /// Interns `text` and records the edge when that succeeded and the index holds fewer than
    /// `clusters.max_entries` edges (a refused edge only costs a later miss).
    ///
    /// `text` must be the text of `parent` plus `mark`: the edge is trusted, so only `extend_cluster_with`
    /// calls this.
    pub(crate) fn intern_extension(
        &mut self,
        parent: ParentKey,
        mark: char,
        text: &str,
    ) -> Option<u32> {
        let child = self.intern_cluster(text)?;
        let room = usize::try_from(self.budgets.clusters.max_entries)
            .map_or(true, |cap| self.ext_edges.len() < cap);
        if room {
            self.record_edge(ExtKey::new(parent, mark), child);
        }
        Some(child)
    }

    /// Records an edge unless its probe window is full (a refused edge only costs a later miss).
    fn record_edge(&mut self, key: ExtKey, child: u32) {
        let hash = self.ext_build.hash_words(&[key.word()]);
        let probe = {
            let edges = &self.ext_edges;
            self.extensions.probe(hash, |i| {
                edges.get(i as usize).is_some_and(|edge| edge.0 == key)
            })
        };
        let Probe::Vacant(slot) = probe else {
            return;
        };
        let Ok(at) = u32::try_from(self.ext_edges.len()) else {
            return;
        };
        self.ext_edges.push((key, child));
        self.extensions.fill(slot, hash, at);
        if self.extensions.wants_growth() {
            let ids: Vec<u32> = (0..at.saturating_add(1)).collect();
            let edges = &self.ext_edges;
            let rebuilt = self
                .extensions
                .rebuild(&ids, self.ext_salt, true, |i, salt| {
                    let word = edges.get(i as usize).map_or(0, |edge| edge.0.word());
                    FoldBuild::new(salt).hash_words(&[word])
                });
            self.ext_salt = rebuilt.salt;
            self.ext_build = FoldBuild::new(rebuilt.salt);
        }
    }

    /// Edges in the extension index: at most `clusters.max_entries`.
    pub fn cluster_extensions(&self) -> usize {
        self.ext_edges.len()
    }

    /// The text of a live cluster index; empty for anything else, index 0 included.
    pub fn cluster(&self, index: u32) -> &str {
        self.clusters.get_live(index).map_or("", |text| &**text)
    }

    /// The pooled text of a live cluster index, shared: holding it keeps the allocation (and so the
    /// pointer) unique to this text.
    pub fn cluster_arc(&self, index: u32) -> Option<Arc<str>> {
        self.clusters.get_live(index).map(Arc::clone)
    }

    /// Whether the cell's style is live and its cluster index (if any) is an issued, live one.
    pub fn cell_is_valid(&self, cell: &Cell) -> bool {
        self.styles.is_live(u32::from(cell.style().get()))
            && cell
                .cluster_index()
                .is_none_or(|index| index != 0 && self.clusters.is_live(index))
    }

    /// The id of a hyperlink, interning it if it is new.
    ///
    /// A link with an id is shared by `(id, uri)`; one without is fresh every time; an empty id is no
    /// id. `None` (the text is written without a link) for an empty URI, a URI over 2,083 bytes or an
    /// id over 256, and for a full table (counts `link_degraded` and asks for a sweep).
    pub fn intern_link(&mut self, id: Option<&str>, uri: &str) -> Option<LinkId> {
        let id = id.filter(|text| !text.is_empty());
        if uri.is_empty()
            || uri.len() > MAX_URI_BYTES
            || id.is_some_and(|text| text.len() > MAX_LINK_ID_BYTES)
        {
            return None;
        }
        let key = id.map(|text| link_key(text, uri));
        if let Some(&found) = key.as_deref().and_then(|k| self.link_index.get(k)) {
            return Some(found);
        }
        self.note_miss();
        let entry_len = bytes(uri.len().saturating_add(id.map_or(0, str::len)));
        let next_bytes = self.counters.link_bytes.saturating_add(entry_len);
        let issued = self.links.live_count().saturating_sub(1);
        if issued >= self.budgets.links.max_entries
            || next_bytes > u64::from(self.budgets.links.max_bytes)
        {
            self.counters.link_degraded = self.counters.link_degraded.saturating_add(1);
            self.requested = true;
            return None;
        }
        let entry = LinkEntry {
            id: id.map(Arc::from),
            uri: Arc::from(uri),
        };
        let Ok(raw) = self
            .links
            .alloc(entry, &mut self.pins, self.budgets.max_pinned_bytes)
        else {
            self.counters.link_degraded = self.counters.link_degraded.saturating_add(1);
            return None;
        };
        let link = LinkId::from_raw(raw);
        if let Some(key) = key {
            self.link_index.insert(key, link);
        }
        self.counters.link_bytes = next_bytes;
        self.bump();
        Some(link)
    }

    /// The hyperlink of a live id; `None` for `LinkId::NONE` and for anything not live.
    pub fn link(&self, id: LinkId) -> Option<LinkRef<'_>> {
        if id == LinkId::NONE {
            return None;
        }
        self.links.get_live(id.get()).map(|entry| LinkRef {
            id: entry.id.as_deref(),
            uri: &entry.uri,
        })
    }

    /// An empty mark set sized for the tables as they are now; mark the roots, then call `sweep`.
    pub fn marks(&self) -> Marks {
        Marks {
            styles: vec![false; self.styles.live_flags().len()],
            clusters: vec![false; self.clusters.live_flags().len()],
            epoch: self.epoch,
            version: self.version,
        }
    }

    /// Frees every id `marks` does not keep, if a table asked for it and the rate limit allows.
    ///
    /// Run only at an operation boundary (maintenance, resize, the host's settle), never inside an
    /// intern: callers may hold ids until then. Drains nothing: the marks must include the pending rows.
    pub fn sweep(&mut self, marks: &Marks) -> SweepOutcome {
        if !self.requested {
            return SweepOutcome::Skipped(SkipReason::NotRequested);
        }
        if self.counters.misses_since_sweep < self.sweep_threshold() {
            return SweepOutcome::Skipped(SkipReason::RateLimited);
        }
        if marks.epoch != self.epoch || marks.version != self.version {
            self.counters.stale_marks = self.counters.stale_marks.saturating_add(1);
            return SweepOutcome::Skipped(SkipReason::StaleMarks);
        }
        SweepOutcome::Swept(self.sweep_now(marks))
    }

    fn sweep_now(&mut self, marks: &Marks) -> SweepReport {
        let plan = kernels::sweep_plan(
            &masked(&marks.styles, self.styles.live_flags()),
            self.styles.free_list(),
        );
        let styles_freed = count(plan.freed_ids.len());
        self.styles.apply_sweep(plan);

        // Links are reachable only through the styles that survived.
        let mut link_marks = vec![false; self.links.live_flags().len()];
        for style in self.styles.live_entries() {
            if let Some(mark) = link_marks.get_mut(style.link.get() as usize) {
                *mark = true;
            }
        }
        let plan = kernels::sweep_plan(
            &masked(&link_marks, self.links.live_flags()),
            self.links.free_list(),
        );
        for &id in &plan.freed_ids {
            if let Some(entry) = self.links.get(id) {
                self.counters.link_bytes =
                    self.counters.link_bytes.saturating_sub(entry_bytes(entry));
                if let Some(key) = entry.key() {
                    self.link_index.remove(key.as_str());
                }
            }
        }
        let links_freed = count(plan.freed_ids.len());
        self.links.apply_sweep(plan);

        let plan = kernels::sweep_plan(
            &masked(&marks.clusters, self.clusters.live_flags()),
            self.clusters.free_list(),
        );
        for &id in &plan.freed_ids {
            if let Some(text) = self.clusters.get(id) {
                self.counters.cluster_bytes = self
                    .counters
                    .cluster_bytes
                    .saturating_sub(bytes(text.len()));
            }
        }
        let clusters_freed = count(plan.freed_ids.len());
        self.clusters.apply_sweep(plan);
        // Ids may be reused from here on: no edge may name a freed one.
        self.extensions.clear();
        self.ext_edges.clear();
        // The indexes are rebuilt over the survivors: a rebuild is bounded, and an entry a crafted
        // collision kept out is indexed again once its neighbours are gone.
        self.rebuild_style_index();
        self.rebuild_cluster_index();

        self.epoch = self.epoch.saturating_add(1);
        self.bump();
        self.counters.sweeps = self.counters.sweeps.saturating_add(1);
        self.counters.misses_since_sweep = 0;
        self.requested = false;
        SweepReport {
            styles_freed,
            clusters_freed,
            links_freed,
        }
    }

    /// RIS: frees every entry at once. It is not a sweep and lifts nothing: the miss count, the
    /// degrade counters and the pin account carry on; the epoch moves so pens re-intern.
    pub fn reset(&mut self) {
        self.styles = Slab::with_reserved(Style::default());
        self.clusters = Slab::with_reserved(Arc::from(""));
        self.links = Slab::with_reserved(LinkEntry::none());
        self.style_index.clear();
        self.cores.truncate(1);
        self.style_unindexed = 0;
        self.cluster_index.clear();
        self.cluster_unindexed = 0;
        self.extensions.clear();
        self.ext_edges.clear();
        self.link_index.clear();
        self.counters.cluster_bytes = 0;
        self.counters.link_bytes = 0;
        self.requested = false;
        self.epoch = self.epoch.saturating_add(1);
        self.bump();
    }

    /// Forgets pin entries whose chunk no snapshot holds any more (maintenance calls this).
    pub fn prune_pinned(&mut self) {
        self.pins.prune();
    }

    /// A view that shares the current chunks: O(chunks), no entry copies, not cached.
    ///
    /// Drop it promptly: while it lives, a write to a chunk it holds clones that chunk, within
    /// `max_pinned_bytes`.
    pub fn snapshot(&mut self) -> Arc<TableSnapshot> {
        self.counters.snapshots = self.counters.snapshots.saturating_add(1);
        Arc::new(TableSnapshot {
            styles: self.styles.chunk_list(),
            clusters: self.clusters.chunk_list(),
            links: self.links.chunk_list(),
            epoch: self.epoch,
            version: self.version,
        })
    }

    /// Heap bytes the extension index holds: its slots (8 bytes each) and its edges (12), from capacities.
    fn extension_bytes(&self) -> u64 {
        let slots = self.extensions.slots_len().saturating_mul(8);
        let edges = self
            .ext_edges
            .capacity()
            .saturating_mul(std::mem::size_of::<(ExtKey, u32)>());
        bytes(slots.saturating_add(edges))
    }

    /// Cumulative figures; the pinned total is exact.
    pub fn usage(&self) -> TableUsage {
        TableUsage {
            style_entries: self.styles.live_count(),
            cluster_entries: self.clusters.live_count().saturating_sub(1),
            cluster_bytes: self.counters.cluster_bytes,
            link_entries: self.links.live_count().saturating_sub(1),
            link_bytes: self.counters.link_bytes,
            extension_bytes: self.extension_bytes(),
            style_degraded: self.counters.style_degraded,
            cluster_degraded: self.counters.cluster_degraded,
            link_degraded: self.counters.link_degraded,
            sweeps: self.counters.sweeps,
            misses_since_sweep: self.counters.misses_since_sweep,
            chunks_cloned: self.pins.cloned,
            snapshots: self.counters.snapshots,
            stale_marks: self.counters.stale_marks,
            table_pinned_bytes: self.pins.live_bytes(),
            unindexed: self.style_unindexed.saturating_add(self.cluster_unindexed),
        }
    }
}

#[cfg(test)]
mod extension_tests;

#[cfg(test)]
mod hostile_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn every_path_that_frees_cluster_ids_clears_the_extension_index() {
        let body = include_str!("mod.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("source");
        let frees = body.matches("self.clusters.apply_sweep(").count()
            + body.matches("self.clusters = Slab::").count();
        let clears = body.matches("self.extensions.clear()").count();
        assert_eq!(
            frees, 2,
            "a new path frees cluster ids: clear the extension index there too"
        );
        assert_eq!(clears, frees);
    }

    use super::*;
    use crate::storage::style::Color;
    use crate::storage::work;

    fn rgb(n: u8) -> Style {
        Style {
            fg: Color::Rgb(n, 1, 2),
            ..Style::default()
        }
    }

    #[test]
    fn a_new_style_and_a_known_style_are_each_hashed_once() {
        // Key mutation: the miss path looks the key up with `get` and then inserts it (two hashes).
        let mut t = Tables::new(TableBudgets::default(), 5);
        // An empty map skips the lookup hash, so the miss under test needs a first entry.
        t.intern_style(rgb(9));
        // The core takes two folds and the index hash one.
        work::reset();
        let id = t.intern_style(rgb(1));
        assert_eq!(work::take().fold_calls, 3, "a miss hashes the key once");
        work::reset();
        assert_eq!(t.intern_style(rgb(1)), id);
        assert_eq!(work::take().fold_calls, 3, "a hit hashes the key once");
        work::reset();
        assert_eq!(t.intern_style(Style::default()), StyleId::DEFAULT);
        assert_eq!(
            work::take().fold_calls,
            0,
            "the default style is never hashed"
        );
    }

    #[test]
    fn a_refused_style_degrades_exactly_as_before() {
        let mut t = Tables::new(
            TableBudgets {
                styles: crate::storage::budget::StyleBudget { max_ids: 3 },
                ..TableBudgets::default()
            },
            5,
        );
        let a = t.intern_style(rgb(1));
        let b = t.intern_style(rgb(2));
        assert_ne!(a, b);
        let before = t.usage();
        let version = t.version();
        let degraded = t.intern_style(rgb(3));
        assert!(t.is_style_live(degraded));
        let after = t.usage();
        assert_eq!(after.style_degraded, before.style_degraded + 1);
        assert_eq!(after.misses_since_sweep, before.misses_since_sweep + 1);
        assert!(t.sweep_due());
        assert_eq!(t.version(), version, "a refused intern changes nothing");
    }

    #[test]
    fn a_refused_style_changes_no_version() {
        let mut t = Tables::new(TableBudgets::default(), 6);
        let v = t.version();
        let id = t.intern_style(rgb(7));
        assert_eq!(t.version(), v + 1);
        assert_eq!(t.intern_style(rgb(7)), id, "a hit changes nothing either");
        assert_eq!(t.version(), v + 1);
    }
}
