//! The style, cluster and link tables shared by both screens of a screen set.
//!
//! Entries live in chunks of 256 held as `Arc`s, so a snapshot copies the chunk lists and a write
//! to a shared chunk clones just that chunk. An intern never sweeps: a full table degrades the
//! request and asks for a sweep, which maintenance runs at an operation boundary, at most once
//! per `max_ids / 8` intern misses.

mod chunk;
mod degrade;
mod snapshot;

use std::collections::hash_map::Entry;
use std::collections::HashMap;

use super::budget::{
    cluster_fits, TableBudgets, MAX_CLUSTER_BYTES, MAX_LINK_ID_BYTES, MAX_URI_BYTES,
};
use super::cell::Cell;
use super::hash::SeededSip13Build;
use super::kernels;
use super::style::{LinkId, Style, StyleId};
use crate::sync::Arc;
use chunk::{Payload, Pins, Slab};
pub use snapshot::TableSnapshot;

type Index<K, V> = HashMap<K, V, SeededSip13Build>;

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
    /// Clusters refused for budget (the cell keeps its first scalar).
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
#[derive(Clone, Copy, PartialEq, Eq)]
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

impl std::hash::Hash for ExtKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(u64::from(self.mark_and_tag).wrapping_shl(32) | u64::from(self.parent));
    }
}

/// The shared style, cluster and link tables of one screen set, keyed with a seeded SipHash-1-3.
pub struct Tables {
    budgets: TableBudgets,
    styles: Slab<Style>,
    style_index: Index<Style, StyleId>,
    clusters: Slab<Arc<str>>,
    cluster_index: Index<Arc<str>, u32>,
    links: Slab<LinkEntry>,
    link_index: Index<String, LinkId>,
    pins: Pins,
    counters: Counters,
    epoch: u64,
    version: u64,
    /// `(parent, mark) -> child`: a cache of content interning, holding at most `clusters.max_entries` edges.
    extensions: Index<ExtKey, u32>,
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
        Tables {
            budgets: budgets.clamped(),
            styles: Slab::with_reserved(Style::default()),
            style_index: HashMap::with_hasher(build),
            clusters: Slab::with_reserved(Arc::from("")),
            cluster_index: HashMap::with_hasher(build),
            extensions: HashMap::with_hasher(build),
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
        // One hash per call: `entry` serves the hit and, in its vacant arm, the insert of a new id.
        let denied = match self.style_index.entry(style) {
            Entry::Occupied(found) => return *found.get(),
            Entry::Vacant(slot) => {
                self.counters.misses_since_sweep =
                    self.counters.misses_since_sweep.saturating_add(1);
                match alloc_style(&mut self.styles, &mut self.pins, &self.budgets, style) {
                    Ok(id) => {
                        slot.insert(id);
                        self.version = self.version.saturating_add(1);
                        return id;
                    }
                    Err(denied) => denied,
                }
            }
        };
        self.counters.style_degraded = self.counters.style_degraded.saturating_add(1);
        if matches!(denied, Denied::Full) {
            self.requested = true;
        }
        let index = &self.style_index;
        degrade::degraded(style, |candidate| index.get(candidate).copied())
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
        if let Some(&index) = self.cluster_index.get(text) {
            return Some(index);
        }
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
        let Ok(index) = self.clusters.alloc(
            Arc::clone(&entry),
            &mut self.pins,
            self.budgets.max_pinned_bytes,
        ) else {
            self.counters.cluster_degraded = self.counters.cluster_degraded.saturating_add(1);
            self.clusters_refused = true;
            return None;
        };
        self.cluster_index.insert(entry, index);
        self.counters.cluster_bytes = next_bytes;
        self.bump();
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
        self.extensions.get(&ExtKey::new(parent, mark)).copied()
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
            .map_or(true, |cap| self.extensions.len() < cap);
        if room {
            self.extensions.insert(ExtKey::new(parent, mark), child);
        }
        Some(child)
    }

    /// Edges in the extension index: at most `clusters.max_entries`.
    pub fn cluster_extensions(&self) -> usize {
        self.extensions.len()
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
        for &id in &plan.freed_ids {
            if let Some(style) = self.styles.get(id) {
                self.style_index.remove(style);
            }
        }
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
                self.cluster_index.remove(&**text);
            }
        }
        let clusters_freed = count(plan.freed_ids.len());
        self.clusters.apply_sweep(plan);
        // Ids may be reused from here on: no edge may name a freed one.
        self.extensions.clear();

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
        self.cluster_index.clear();
        self.extensions.clear();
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

    /// Heap bytes the index holds: its buckets (as hashbrown sizes them from the capacity) at one entry and
    /// one control byte each, plus the trailing control group.
    fn extension_bytes(&self) -> u64 {
        const GROUP: usize = 16;
        let capacity = self.extensions.capacity();
        if capacity == 0 {
            return 0;
        }
        let buckets = if capacity < 8 {
            capacity.saturating_add(1)
        } else {
            (capacity / 7).saturating_mul(8)
        };
        let per_bucket = std::mem::size_of::<(ExtKey, u32)>().saturating_add(1);
        bytes(buckets.saturating_mul(per_bucket).saturating_add(GROUP))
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
        }
    }
}

#[cfg(test)]
mod extension_tests;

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
    use crate::storage::hash::BUILT;
    use crate::storage::style::Color;

    fn built() -> u64 {
        BUILT.with(std::cell::Cell::get)
    }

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
        let before = built();
        let id = t.intern_style(rgb(1));
        assert_eq!(built() - before, 1, "a miss hashes the key once");
        let before = built();
        assert_eq!(t.intern_style(rgb(1)), id);
        assert_eq!(built() - before, 1, "a hit hashes the key once");
        let before = built();
        assert_eq!(t.intern_style(Style::default()), StyleId::DEFAULT);
        assert_eq!(built() - before, 0, "the default style is never hashed");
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
}
