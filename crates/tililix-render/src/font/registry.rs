//! Font registry: one entry per (font spec, device size, scale, render options), shared by the
//! panes using it through refcounted handles; at most one idle entry is kept warm. Owner thread only.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::types::{CellMetrics, FaceStyle, FontRenderOptions, FontSpec, GridId};

/// Process-wide id source, so entries of different `FontSystem`s never share an id.
static NEXT_GRID: AtomicU32 = AtomicU32::new(1);

/// A pane's reference to one registry entry (font spec at its size/scale, its two atlases,
/// shaper, features, one epoch clock). Refcounted; at most one unreferenced entry stays warm.
/// !Send.
#[derive(Clone)]
pub struct GridHandle {
    id: GridId,
    metrics: CellMetrics,
    /// Held only for its count: `Registry::sweep` treats an entry as referenced while one lives.
    _token: Rc<()>,
}

impl GridHandle {
    /// Process-unique; keys the entry's shared GL atlas textures.
    pub fn id(&self) -> GridId {
        self.id
    }

    /// The entry's cell metrics, measured once when the entry was created.
    pub(crate) fn metrics(&self) -> CellMetrics {
        self.metrics
    }
}

/// Everything that changes a glyph image; font features are not part of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct RegistryKey {
    family: String,
    styles: [FaceStyle; 4],
    size_bits: u64,
    scale_bits: u64,
    options: FontRenderOptions,
}

impl RegistryKey {
    /// Floats compared by bit pattern: equal specs give equal keys.
    pub(crate) fn new(spec: &FontSpec) -> Self {
        RegistryKey {
            family: spec.family.clone(),
            styles: spec.styles,
            size_bits: spec.size_px.to_bits(),
            scale_bits: spec.scale.to_bits(),
            options: spec.options,
        }
    }
}

/// One entry: its key (for removal), metrics, the token whose count tells live handles, the
/// sweep tick it was last referenced at, and the owner's value.
struct Slot<T> {
    key: RegistryKey,
    metrics: CellMetrics,
    token: Rc<()>,
    last_referenced: u64,
    value: T,
}

impl<T> Slot<T> {
    /// A new handle to this entry under `id`, raising the token count by one.
    fn handle(&self, id: GridId) -> GridHandle {
        GridHandle {
            id,
            metrics: self.metrics,
            _token: Rc::clone(&self.token),
        }
    }
}

/// Entries by id and by key. An entry is referenced while a `GridHandle` to it lives; `sweep`
/// keeps the most recently referenced idle entry and drops the other idle ones.
pub(crate) struct Registry<T> {
    slots: HashMap<GridId, Slot<T>>,
    by_key: HashMap<RegistryKey, GridId>,
    tick: u64,
    dropped: Vec<GridId>,
}

impl<T> Registry<T> {
    /// An empty registry; ids come from a process-wide counter shared with every other one.
    pub(crate) fn new() -> Self {
        Registry {
            slots: HashMap::new(),
            by_key: HashMap::new(),
            tick: 0,
            dropped: Vec::new(),
        }
    }

    /// A new handle to the live or warm entry of `key`.
    pub(crate) fn find(&self, key: &RegistryKey) -> Option<GridHandle> {
        let id = *self.by_key.get(key)?;
        self.slots.get(&id).map(|slot| slot.handle(id))
    }

    /// Adds an entry under a fresh process-unique id and returns its first handle.
    pub(crate) fn insert(
        &mut self,
        key: RegistryKey,
        metrics: CellMetrics,
        value: T,
    ) -> GridHandle {
        let id = GridId(NEXT_GRID.fetch_add(1, Ordering::Relaxed));
        let slot = Slot {
            key: key.clone(),
            metrics,
            token: Rc::new(()),
            last_referenced: self.tick,
            value,
        };
        let handle = slot.handle(id);
        self.by_key.insert(key, id);
        self.slots.insert(id, slot);
        handle
    }

    /// The entry's value; None once it was dropped or for another registry's id.
    pub(crate) fn get(&self, id: GridId) -> Option<&T> {
        self.slots.get(&id).map(|slot| &slot.value)
    }

    /// Mutable form of `get`.
    pub(crate) fn get_mut(&mut self, id: GridId) -> Option<&mut T> {
        self.slots.get_mut(&id).map(|slot| &mut slot.value)
    }

    /// Every entry, live or warm.
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.slots.values_mut().map(|slot| &mut slot.value)
    }

    /// Records which entries are referenced now and drops every idle entry but the most
    /// recently referenced one (ties: the newest id stays).
    pub(crate) fn sweep(&mut self) {
        self.tick += 1;
        let tick = self.tick;
        let mut idle = Vec::new();
        for (id, slot) in &mut self.slots {
            if Rc::strong_count(&slot.token) > 1 {
                slot.last_referenced = tick;
            } else {
                idle.push((slot.last_referenced, id.0));
            }
        }
        idle.sort_unstable_by(|a, b| b.cmp(a));
        for (_, raw) in idle.into_iter().skip(1) {
            let id = GridId(raw);
            if let Some(slot) = self.slots.remove(&id) {
                self.by_key.remove(&slot.key);
                self.dropped.push(id);
            }
        }
    }

    /// Drops every entry, referenced or not: ids go to `take_dropped`, and every handle issued
    /// so far reaches no entry any more.
    pub(crate) fn clear(&mut self) {
        self.by_key.clear();
        self.dropped.extend(self.slots.drain().map(|(id, _)| id));
    }

    /// Ids dropped by sweeps since the last call.
    pub(crate) fn take_dropped(&mut self) -> Vec<GridId> {
        std::mem::take(&mut self.dropped)
    }

    /// Entries held, live or warm.
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> CellMetrics {
        CellMetrics {
            width: 8,
            height: 16,
            baseline: 12,
            underline_position: 13,
            underline_thickness: 1,
            strikethrough_position: 8,
            strikethrough_thickness: 1,
        }
    }

    fn key(points: f64) -> RegistryKey {
        RegistryKey::new(&FontSpec::new(
            "Fira Mono",
            points,
            96.0,
            1.0,
            FontRenderOptions::default(),
        ))
    }

    #[test]
    fn a_key_finds_its_entry() {
        let mut reg = Registry::new();
        let a = reg.insert(key(11.0), metrics(), 1_u32);
        assert_eq!(reg.find(&key(11.0)).expect("present").id(), a.id());
        assert!(reg.find(&key(12.0)).is_none());
        assert_eq!(reg.get(a.id()), Some(&1));
        assert_eq!(a.metrics(), metrics());
    }

    #[test]
    fn one_unreferenced_entry_stays_warm() {
        let mut reg = Registry::new();
        let a = reg.insert(key(10.0), metrics(), 'a');
        reg.sweep();
        let a_id = a.id();
        drop(a);
        let b = reg.insert(key(11.0), metrics(), 'b');
        reg.sweep();
        assert!(reg.take_dropped().is_empty(), "a is the warm entry");
        let b_id = b.id();
        drop(b);
        let c = reg.insert(key(12.0), metrics(), 'c');
        reg.sweep();
        assert_eq!(
            reg.take_dropped(),
            vec![a_id],
            "b was released last and stays warm"
        );
        assert!(reg.get(a_id).is_none() && reg.find(&key(10.0)).is_none());
        assert_eq!(reg.get(b_id), Some(&'b'));
        assert!(reg.take_dropped().is_empty(), "drained");
        drop(c);
    }

    #[test]
    fn a_clone_keeps_its_entry_referenced() {
        let mut reg = Registry::new();
        let a = reg.insert(key(10.0), metrics(), 0);
        let keep = a.clone();
        drop(a);
        let b = reg.insert(key(11.0), metrics(), 1);
        let b_id = b.id();
        drop(b);
        reg.sweep();
        drop(reg.insert(key(12.0), metrics(), 2));
        reg.sweep();
        assert_eq!(reg.take_dropped(), vec![b_id]);
        assert!(reg.get(keep.id()).is_some());
    }

    #[test]
    fn ids_are_unique_across_registries() {
        let mut one = Registry::new();
        let mut two = Registry::new();
        assert_ne!(
            one.insert(key(11.0), metrics(), ()).id(),
            two.insert(key(11.0), metrics(), ()).id()
        );
    }

    #[test]
    fn clear_drops_referenced_and_warm_entries() {
        let mut reg = Registry::new();
        let live = reg.insert(key(10.0), metrics(), 'a');
        let warm = reg.insert(key(11.0), metrics(), 'b').id();
        reg.sweep();
        assert!(
            reg.take_dropped().is_empty(),
            "precondition: one live, one warm"
        );
        reg.clear();
        let mut dropped = reg.take_dropped();
        dropped.sort_unstable_by_key(|id| id.0);
        assert_eq!(dropped, vec![live.id(), warm]);
        assert!(
            reg.get(live.id()).is_none(),
            "a live handle no longer reaches an entry"
        );
        assert!(reg.find(&key(10.0)).is_none() && reg.find(&key(11.0)).is_none());
        reg.sweep();
        assert!(
            reg.take_dropped().is_empty(),
            "a cleared entry is reported once, even while a handle to it lives"
        );
    }
}
