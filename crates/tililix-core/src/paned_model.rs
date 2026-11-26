//! Binary tree model for tiling terminal tab layouts.

use crate::context::ContextTag;
use crate::types::{Direction, DragQuadrant, PaneId, SplitDirection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Lowest split ratio the model stores: a sanity bound against garbage. The
/// real floor is the pane minimum in pixels, which `GtkPaned` enforces.
pub const MIN_RATIO: f64 = 0.01;

/// Highest split ratio the model stores; see [`MIN_RATIO`].
pub const MAX_RATIO: f64 = 0.99;

/// Two ratios closer than this are the same divider position: the view writes
/// back whatever `GtkPaned` allocated, and the model ignores that noise.
pub const RATIO_NOISE: f64 = 0.001;

/// Leaf data for a terminal pane.
///
/// Wrapping in a struct avoids rippling the attribute fields through every
/// `PaneNode::Terminal` match arm — existing code destructures `Terminal(leaf)`
/// and accesses `leaf.id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TerminalLeaf {
    /// The pane's unique identifier.
    pub id: PaneId,
    /// Profile name override. `None` = config `default_profile`. Stored
    /// trimmed, never blank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Pane-level context. `None` = fall through to the tab context at
    /// resolution. Declared last so an all-`None` leaf serializes exactly as
    /// before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextTag>,
}

impl TerminalLeaf {
    /// Creates a new leaf with the given id, no profile and no context.
    pub fn new(id: PaneId) -> Self {
        Self {
            id,
            profile: None,
            context: None,
        }
    }

    /// Creates a leaf with a normalized profile: trimmed (`str::trim`,
    /// Unicode whitespace); blank → `None`. Context is `None`.
    pub fn with_profile(id: PaneId, profile: Option<String>) -> Self {
        Self {
            id,
            profile: normalize_profile(profile),
            context: None,
        }
    }
}

/// Trims a profile name and maps a blank result to `None`. The single
/// normalization rule every `PanedModel` and `Workspace` boundary applies.
pub(crate) fn normalize_profile(profile: Option<String>) -> Option<String> {
    profile.and_then(|p| {
        let trimmed = p.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

/// Why `PanedModel::remove_leaf` refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveLeafError {
    /// `id` is not a leaf of this model.
    Absent,
    /// `id` is the only leaf; a tree is never empty.
    SoleLeaf,
}

/// The split structure of a tree — which node is a split, its direction, the
/// left/right nesting, and the leaf ids in tree order — ignoring `focused`,
/// every `ratio`, and every leaf attribute. The projection the maximize gate's
/// "layout-frozen" statement is made in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// A leaf, identified by its pane id.
    Leaf(PaneId),
    /// A split and its two children.
    Split {
        /// The split orientation.
        direction: SplitDirection,
        /// The first (left/top) child.
        first: Box<Shape>,
        /// The second (right/bottom) child.
        second: Box<Shape>,
    },
}

/// A terminal pane that occupies a horizontal span of the layout's top edge.
///
/// Used to build the header bar gradient: each top-edge pane contributes one
/// color stop positioned within `[start, end]` (normalized to `[0.0, 1.0]`).
#[derive(Debug, Clone, PartialEq)]
pub struct TopEdgePane {
    /// The pane's unique identifier.
    pub pane_id: PaneId,
    /// Left edge of this pane's horizontal fraction (0.0..=1.0).
    pub start: f64,
    /// Right edge of this pane's horizontal fraction (0.0..=1.0).
    pub end: f64,
}

/// A node in the binary tree representing the pane layout.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PaneNode {
    /// A terminal pane (leaf node).
    Terminal(TerminalLeaf),
    /// A split containing two children (branch node).
    Split {
        direction: SplitDirection,
        ratio: f64,
        first: Box<PaneNode>,
        second: Box<PaneNode>,
    },
}

impl PaneNode {
    /// Projects this subtree onto its `Shape`.
    pub fn shape(&self) -> Shape {
        match self {
            PaneNode::Terminal(leaf) => Shape::Leaf(leaf.id),
            PaneNode::Split {
                direction,
                first,
                second,
                ..
            } => Shape::Split {
                direction: *direction,
                first: Box::new(first.shape()),
                second: Box::new(second.shape()),
            },
        }
    }

    /// Returns this node's leaf pane IDs in depth-first left-to-right order.
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut result = Vec::new();
        collect_leaves(self, &mut result);
        result
    }

    /// Returns the number of terminal panes in this node.
    #[cfg(test)]
    pub fn leaf_count(&self) -> usize {
        count_leaves(self)
    }

    /// Returns the first leaf ID in depth-first left-to-right order.
    pub fn first_leaf(&self) -> PaneId {
        first_leaf(self)
    }

    /// Compares two trees structurally: compares `id`, `profile` and
    /// `context` on leaves, and direction plus bit-pattern ratio on splits.
    ///
    /// [`PartialEq`] is derived over an `f64` ratio, so it is neither
    /// reflexive (`NaN != NaN`) nor bit identity (`0.0 == -0.0`). Neither
    /// property is acceptable in an assertion that means "this did not
    /// change", so tests use this instead.
    pub fn structurally_eq(&self, other: &PaneNode) -> bool {
        match (self, other) {
            (PaneNode::Terminal(a), PaneNode::Terminal(b)) => {
                a.id == b.id && a.profile == b.profile && a.context == b.context
            }
            (
                PaneNode::Split {
                    direction: da,
                    ratio: ra,
                    first: fa,
                    second: sa,
                },
                PaneNode::Split {
                    direction: db,
                    ratio: rb,
                    first: fb,
                    second: sb,
                },
            ) => {
                da == db
                    && ra.to_bits() == rb.to_bits()
                    && fa.structurally_eq(fb)
                    && sa.structurally_eq(sb)
            }
            _ => false,
        }
    }

    /// Returns the terminal panes forming the top edge of this subtree.
    ///
    /// Each result carries its horizontal span within `[range_start, range_end]`.
    /// - `Terminal` -> spans the full range
    /// - `Split { Horizontal, .. }` -> both children contribute, scaled by ratio
    /// - `Split { Vertical, .. }` -> only `first` (the top child) contributes
    pub fn top_edge_panes(&self, range_start: f64, range_end: f64) -> Vec<TopEdgePane> {
        match self {
            PaneNode::Terminal(leaf) => vec![TopEdgePane {
                pane_id: leaf.id,
                start: range_start,
                end: range_end,
            }],
            PaneNode::Split {
                direction: SplitDirection::Horizontal,
                ratio,
                first,
                second,
            } => {
                let mid = range_start + ratio * (range_end - range_start);
                let mut result = first.top_edge_panes(range_start, mid);
                result.extend(second.top_edge_panes(mid, range_end));
                result
            }
            PaneNode::Split {
                direction: SplitDirection::Vertical,
                first,
                ..
            } => first.top_edge_panes(range_start, range_end),
        }
    }
}

/// Binary tree model for a tiling terminal tab layout.
///
/// Manages the tree of splits and terminal panes, tracks focus, and provides
/// operations for splitting, closing, swapping, resizing, and navigating panes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PanedModel {
    root: PaneNode,
    focused: PaneId,
}

impl PanedModel {
    /// Creates a new model with a single terminal pane (auto-generated UUID).
    pub fn new() -> Self {
        let id = PaneId(Uuid::new_v4());
        Self {
            root: PaneNode::Terminal(TerminalLeaf::new(id)),
            focused: id,
        }
    }

    /// Creates a new model with a single terminal pane using the given ID.
    pub fn with_root(id: PaneId) -> Self {
        Self {
            root: PaneNode::Terminal(TerminalLeaf::new(id)),
            focused: id,
        }
    }

    /// Creates a model whose root is the given leaf, normalizing its profile
    /// (trim; blank → `None`) before storing it. Focus is the leaf.
    pub fn with_root_leaf(leaf: TerminalLeaf) -> Self {
        let id = leaf.id;
        let leaf = TerminalLeaf {
            profile: normalize_profile(leaf.profile),
            ..leaf
        };
        Self {
            root: PaneNode::Terminal(leaf),
            focused: id,
        }
    }

    /// Returns the currently focused pane ID.
    pub fn focused(&self) -> PaneId {
        self.focused
    }

    /// Sets focus to the given pane. Returns false if the pane doesn't exist.
    pub fn set_focus(&mut self, id: PaneId) -> bool {
        if self.find(id).is_some() {
            self.focused = id;
            true
        } else {
            false
        }
    }

    /// Finds a node by pane ID.
    pub fn find(&self, id: PaneId) -> Option<&PaneNode> {
        find_in(&self.root, id)
    }

    /// Returns all leaf (terminal) pane IDs in depth-first left-to-right order.
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut result = Vec::new();
        collect_leaves(&self.root, &mut result);
        result
    }

    /// Returns the number of terminal panes.
    pub fn pane_count(&self) -> usize {
        count_leaves(&self.root)
    }

    /// Borrows the tree root (read-only).
    pub fn root(&self) -> &PaneNode {
        &self.root
    }

    /// Returns the terminal panes forming the top edge of the full layout.
    ///
    /// Each pane's horizontal span is normalized to `[0.0, 1.0]`.
    pub fn top_edge_panes(&self) -> Vec<TopEdgePane> {
        self.root.top_edge_panes(0.0, 1.0)
    }

    /// Projects the tree onto its `Shape` (structure and leaf ids only).
    pub fn shape(&self) -> Shape {
        self.root.shape()
    }

    /// Whether two models have the same `Shape` — the coarser comparator used
    /// by the maximize gate: focus, ratios and leaf attributes are ignored.
    pub fn shape_eq(&self, other: &PanedModel) -> bool {
        self.shape() == other.shape()
    }

    /// Structural equality: the tree shapes match by `PaneNode::structurally_eq`
    /// (shape + ratio bits) **and** the focused leaf is the same. Used as the
    /// "did not change" test that `PartialEq` over `f64` ratios cannot express,
    /// and that also catches a focus move a buggy op could make without
    /// reshaping.
    pub fn structurally_eq(&self, other: &PanedModel) -> bool {
        self.root.structurally_eq(&other.root) && self.focused == other.focused
    }

    /// Splits the target pane, creating a new terminal in the given direction.
    ///
    /// The original terminal becomes the `first` child, the new terminal becomes
    /// the `second` child. Ratio defaults to 0.5. Focus moves to the new pane.
    /// Returns the new pane's ID, or None if the target was not found.
    pub fn split(&mut self, target: PaneId, direction: SplitDirection) -> Option<PaneId> {
        let new_id = PaneId(Uuid::new_v4());
        if split_node(&mut self.root, target, direction, new_id, None, false) {
            self.focused = new_id;
            Some(new_id)
        } else {
            None
        }
    }

    /// Splits the target pane using a caller-supplied id for the new leaf.
    ///
    /// Like [`Self::split`] except the new pane's id is injected rather than
    /// minted internally, so a `Workspace` operation can route every pane id
    /// through its [`crate::ids::IdSource`], and the new pane becomes the
    /// `first` child when `new_first` (the original then the `second`); ratio
    /// 0.5; focus moves to the new pane.
    ///
    /// When `profile` is `Some` and non-blank after trimming, the new leaf is
    /// tagged with the trimmed name; otherwise it inherits the parent's
    /// profile. The new leaf's context is always `None`.
    ///
    /// Returns the new id, or `None` if the target was not found.
    pub fn split_with_id(
        &mut self,
        target: PaneId,
        direction: SplitDirection,
        new_id: PaneId,
        profile: Option<String>,
        new_first: bool,
    ) -> Option<PaneId> {
        if split_node(
            &mut self.root,
            target,
            direction,
            new_id,
            profile,
            new_first,
        ) {
            self.focused = new_id;
            Some(new_id)
        } else {
            None
        }
    }

    /// Returns the next pane in tree order (wraps from last to first).
    pub fn next_pane(&self, from: PaneId) -> Option<PaneId> {
        let leaves = self.leaves();
        let idx = leaves.iter().position(|&id| id == from)?;
        Some(leaves[(idx + 1) % leaves.len()])
    }

    /// Finds the nearest pane in the given spatial direction.
    ///
    /// Uses the tree structure: walks up from the target until finding a split
    /// whose orientation matches the direction, then enters the sibling subtree
    /// from the appropriate edge. Returns None if the pane is at the edge.
    pub fn neighbor(&self, from: PaneId, dir: Direction) -> Option<PaneId> {
        neighbor_in(&self.root, from, dir)
    }

    /// Returns the previous pane in tree order (wraps from first to last).
    pub fn prev_pane(&self, from: PaneId) -> Option<PaneId> {
        let leaves = self.leaves();
        let idx = leaves.iter().position(|&id| id == from)?;
        Some(leaves[(idx + leaves.len() - 1) % leaves.len()])
    }

    /// Adjusts the ratio of the immediate parent split containing the target pane.
    ///
    /// The ratio is always relative to `first` (proportion allocated to the first
    /// child), clamped to [`MIN_RATIO`, `MAX_RATIO`]. Returns false if the target is not found
    /// or has no parent split.
    pub fn resize(&mut self, target: PaneId, ratio: f64) -> bool {
        resize_parent(&mut self.root, target, ratio)
    }

    /// The ratio of the split that *separates* `a` from `b`: the one node
    /// whose `first` subtree holds `a` and whose `second` subtree holds `b`.
    ///
    /// This is the identity a divider has: a `GtkPaned` renders one split, and
    /// which split that is does not depend on either side happening to be a
    /// single pane. The pair is unique — `a` and `b` diverge at exactly one
    /// node — so `(subtree.first_leaf(), subtree.first_leaf())` taken from the
    /// two children of a split names that split and no other.
    ///
    /// `None` when no such split exists (either id is absent, they are the
    /// same leaf, or they diverge the other way round).
    pub fn ratio_between(&self, a: PaneId, b: PaneId) -> Option<f64> {
        ratio_between_in(&self.root, a, b)
    }

    /// Sets the ratio of the split that separates `a` from `b` (clamped to
    /// [`MIN_RATIO`, `MAX_RATIO`]), returning whether such a split was found.
    ///
    /// The write side of [`ratio_between`](Self::ratio_between); see it for
    /// how the pair names a split.
    pub fn resize_between(&mut self, a: PaneId, b: PaneId, ratio: f64) -> bool {
        resize_between_in(&mut self.root, a, b, ratio)
    }

    /// Resizes toward the given direction by adjusting the nearest matching
    /// ancestor split's ratio by `delta`.
    ///
    /// Returns false if no matching ancestor split exists or if the ratio
    /// is already at the clamp boundary.
    #[cfg(test)]
    pub fn resize_toward(&mut self, target: PaneId, dir: Direction, delta: f64) -> bool {
        resize_toward_in(&mut self.root, target, dir, delta)
    }

    /// Exchanges the two *leaves* (positions swap; every leaf keeps its own
    /// attributes). Returns false if either id is not found. `swap(a, a)` is
    /// a no-op and returns true. Retained as a tree primitive; it has no
    /// `Workspace` caller.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> bool {
        if a == b {
            return self.find(a).is_some();
        }
        let (Some(la), Some(lb)) = (self.find_leaf(a).cloned(), self.find_leaf(b).cloned()) else {
            return false;
        };
        swap_leaves_in(&mut self.root, a, b, &lb, &la);
        true
    }

    /// Closes the target pane, promoting its sibling to replace the parent split.
    ///
    /// If the target was focused, focus moves to the first leaf of the promoted
    /// sibling. Returns the focused PaneId after the operation, or None if the
    /// target is the last pane or was not found.
    pub fn close(&mut self, target: PaneId) -> Option<PaneId> {
        if matches!(self.root, PaneNode::Terminal(_)) {
            return None;
        }

        if let Some(promoted_first_leaf) = close_node(&mut self.root, target) {
            if self.focused == target {
                self.focused = promoted_first_leaf;
            }
            Some(self.focused)
        } else {
            None
        }
    }

    /// Removes `id` and promotes its sibling, returning the whole leaf
    /// (attributes intact). `Absent` if `id` is not a leaf; `SoleLeaf` if it
    /// is the only one (a tree is never empty). Focus moves to the promoted
    /// sibling's first leaf only if the removed leaf was focused (as `close`).
    pub fn remove_leaf(&mut self, id: PaneId) -> Result<TerminalLeaf, RemoveLeafError> {
        if self.find(id).is_none() {
            return Err(RemoveLeafError::Absent);
        }
        if matches!(self.root, PaneNode::Terminal(_)) {
            return Err(RemoveLeafError::SoleLeaf);
        }
        let (leaf, promoted_first) =
            remove_leaf_node(&mut self.root, id).expect("presence checked above");
        if self.focused == id {
            self.focused = promoted_first;
        }
        Ok(leaf)
    }

    /// Consumes a single-leaf tree, yielding its leaf. `Err(self)` hands the
    /// model back untouched when it holds more than one leaf. Used only by the
    /// dissolving case of `Workspace::move_pane_to_tab`.
    pub fn into_sole_leaf(self) -> Result<TerminalLeaf, PanedModel> {
        match self.root {
            PaneNode::Terminal(leaf) => Ok(leaf),
            PaneNode::Split { .. } => Err(self),
        }
    }

    /// Returns the leaf data for the given pane, if it exists.
    pub fn find_leaf(&self, id: PaneId) -> Option<&TerminalLeaf> {
        find_leaf_in(&self.root, id)
    }

    /// Borrows every leaf in depth-first (tree) order, attributes included.
    pub fn leaf_refs(&self) -> Vec<&TerminalLeaf> {
        let mut out = Vec::new();
        collect_leaf_refs(&self.root, &mut out);
        out
    }

    /// Sets (or clears) the profile override on the given pane, storing the
    /// trimmed name; blank → `None`.
    ///
    /// Returns `true` if the pane was found and updated, `false` otherwise.
    pub fn set_profile(&mut self, pane_id: PaneId, profile: Option<String>) -> bool {
        set_profile_in(&mut self.root, pane_id, normalize_profile(profile))
    }

    /// Clears the context of every leaf. Returns how many leaves had one.
    pub fn clear_all_contexts(&mut self) -> usize {
        clear_contexts_in(&mut self.root)
    }

    /// Gives every leaf whose context is `None` the given tag. Returns the
    /// ids touched, in tree order.
    pub fn fill_missing_contexts(&mut self, tag: &ContextTag) -> Vec<PaneId> {
        let mut touched = Vec::new();
        fill_contexts_in(&mut self.root, tag, &mut touched);
        touched
    }

    /// Sets (or clears) the pane-level context on the given pane.
    ///
    /// Returns `false` if `id` is not a leaf.
    pub fn set_context(&mut self, id: PaneId, context: Option<ContextTag>) -> bool {
        set_context_in(&mut self.root, id, context)
    }

    /// Renames every leaf's profile reference from `old` to `new`, both
    /// trimmed first; comparison is byte-wise on the trimmed strings (no case
    /// folding, no Unicode normalization). A blank `old` matches nothing and
    /// a blank `new` renames nothing (a stored profile is never blank), so
    /// either returns an empty Vec with every leaf unchanged.
    /// Returns the ids touched, in tree order.
    pub fn rename_profile(&mut self, old: &str, new: &str) -> Vec<PaneId> {
        let (old, new) = (old.trim(), new.trim());
        let mut touched = Vec::new();
        if old.is_empty() || new.is_empty() {
            return touched;
        }
        rename_profile_in(&mut self.root, old, new, &mut touched);
        touched
    }

    /// Inserts an externally-owned leaf next to `target`. On success the
    /// leaf's profile is normalized (trim; blank → `None`) as it is grafted;
    /// on refusal — absent target, duplicate id, or `leaf.id.is_nil()` —
    /// `Err(leaf)` hands the caller's leaf back byte-identical, untouched.
    /// Focus moves to the leaf. Attributes (profile, context) arrive intact.
    pub fn insert_leaf(
        &mut self,
        leaf: TerminalLeaf,
        target: PaneId,
        direction: SplitDirection,
        leaf_first: bool,
    ) -> Result<(), TerminalLeaf> {
        self.insert_subtree(PaneNode::Terminal(leaf), target, direction, leaf_first)
            .map_err(|node| match node {
                PaneNode::Terminal(leaf) => leaf,
                PaneNode::Split { .. } => unreachable!("a single-leaf tree comes back as a leaf"),
            })
    }

    /// Returns whether [`Self::insert_subtree`] would accept this graft.
    ///
    /// Lets a caller check before performing the destructive work of emptying
    /// the source tab, so a refusal costs nothing. Refuses on the same
    /// grounds as `insert_subtree`, including a `PaneId::nil()` leaf.
    pub fn can_insert_subtree(&self, subtree: &PaneNode, target: PaneId) -> bool {
        self.validate_subtree(subtree, target)
    }

    /// Grafts an externally-owned pane tree next to a target pane.
    ///
    /// The target is replaced by a split holding `subtree` and the target
    /// itself, ordered by `subtree_first`. The new split's ratio is 0.5, the
    /// same as every other insertion; every ratio inside `subtree` is
    /// preserved. Focus moves to the subtree's first leaf.
    ///
    /// Every leaf profile of the incoming tree is normalized (trim; blank →
    /// `None`) before grafting.
    ///
    /// Returns `Err(subtree)` — handing the tree back so the caller can put it
    /// somewhere rather than drop it — and leaves the model untouched when
    /// `target` is absent, when `subtree` shares a pane ID with this model,
    /// when `subtree` contains a duplicate ID of its own or a `PaneId::nil()`
    /// leaf, or when any ratio inside it is not finite or falls outside
    /// [`MIN_RATIO`, `MAX_RATIO`].
    pub fn insert_subtree(
        &mut self,
        subtree: PaneNode,
        target: PaneId,
        direction: SplitDirection,
        subtree_first: bool,
    ) -> Result<(), PaneNode> {
        if !self.validate_subtree(&subtree, target) {
            return Err(subtree);
        }
        let mut subtree = subtree;
        normalize_profiles_in(&mut subtree);

        let focus = subtree.first_leaf();
        if graft_at_node(&mut self.root, target, direction, subtree, subtree_first).is_some() {
            unreachable!("target was validated as present");
        }
        self.focused = focus;
        Ok(())
    }

    /// Checks every precondition of a graft without mutating anything.
    fn validate_subtree(&self, subtree: &PaneNode, target: PaneId) -> bool {
        if self.find(target).is_none() {
            return false;
        }
        if !ratios_are_usable(subtree) {
            return false;
        }
        let incoming = subtree.leaves();
        let mut seen = std::collections::HashSet::with_capacity(incoming.len());
        for id in &incoming {
            if id.is_nil() {
                return false;
            }
            if !seen.insert(*id) {
                return false;
            }
            if self.find(*id).is_some() {
                return false;
            }
        }
        true
    }

    /// Moves a pane from one position to another in the tree.
    ///
    /// Checks **every** precondition first (`source != target`, both present,
    /// at least two leaves) and returns `false` with the tree unchanged if any
    /// fails; only then detaches the leaf with `remove_leaf` and re-inserts
    /// the same leaf next to `target` with `insert_leaf` (which cannot fail
    /// once the checks pass: the target is present and distinct, the id is
    /// unique). Focus follows the leaf. Attributes are conserved.
    pub fn move_pane(&mut self, source: PaneId, target: PaneId, quadrant: DragQuadrant) -> bool {
        if source == target {
            return false;
        }
        if self.find(source).is_none() || self.find(target).is_none() {
            return false;
        }
        if self.pane_count() < 2 {
            return false;
        }
        let Ok(leaf) = self.remove_leaf(source) else {
            return false;
        };
        self.insert_leaf(
            leaf,
            target,
            quadrant.split_direction(),
            quadrant.is_first(),
        )
        .expect("target is present and distinct; the removed id is unique");
        true
    }
}

impl Default for PanedModel {
    fn default() -> Self {
        Self::new()
    }
}

/// Recursively searches for a terminal node with the given ID.
fn find_in(node: &PaneNode, id: PaneId) -> Option<&PaneNode> {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == id => Some(node),
        PaneNode::Split { first, second, .. } => find_in(first, id).or_else(|| find_in(second, id)),
        _ => None,
    }
}

/// Recursively searches for a terminal leaf with the given ID.
fn find_leaf_in(node: &PaneNode, id: PaneId) -> Option<&TerminalLeaf> {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == id => Some(leaf),
        PaneNode::Split { first, second, .. } => {
            find_leaf_in(first, id).or_else(|| find_leaf_in(second, id))
        }
        _ => None,
    }
}

/// Recursively sets the profile on the matching terminal leaf.
fn set_profile_in(node: &mut PaneNode, pane_id: PaneId, profile: Option<String>) -> bool {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == pane_id => {
            leaf.profile = profile;
            true
        }
        PaneNode::Split { first, second, .. } => {
            set_profile_in(first, pane_id, profile.clone())
                || set_profile_in(second, pane_id, profile)
        }
        _ => false,
    }
}

/// Recursively sets the context on the matching terminal leaf.
fn set_context_in(node: &mut PaneNode, id: PaneId, context: Option<ContextTag>) -> bool {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == id => {
            leaf.context = context;
            true
        }
        PaneNode::Split { first, second, .. } => {
            set_context_in(first, id, context.clone()) || set_context_in(second, id, context)
        }
        _ => false,
    }
}

/// Normalizes every leaf profile in a subtree (trim; blank → `None`).
fn normalize_profiles_in(node: &mut PaneNode) {
    match node {
        PaneNode::Terminal(leaf) => leaf.profile = normalize_profile(leaf.profile.take()),
        PaneNode::Split { first, second, .. } => {
            normalize_profiles_in(first);
            normalize_profiles_in(second);
        }
    }
}

/// Recursively renames matching leaf profiles, recording the ids touched.
fn rename_profile_in(node: &mut PaneNode, old: &str, new: &str, touched: &mut Vec<PaneId>) {
    match node {
        PaneNode::Terminal(leaf) => {
            if leaf.profile.as_deref() == Some(old) {
                leaf.profile = Some(new.to_string());
                touched.push(leaf.id);
            }
        }
        PaneNode::Split { first, second, .. } => {
            rename_profile_in(first, old, new, touched);
            rename_profile_in(second, old, new, touched);
        }
    }
}

/// Collects references to every leaf in depth-first left-to-right order.
fn collect_leaf_refs<'a>(node: &'a PaneNode, out: &mut Vec<&'a TerminalLeaf>) {
    match node {
        PaneNode::Terminal(leaf) => out.push(leaf),
        PaneNode::Split { first, second, .. } => {
            collect_leaf_refs(first, out);
            collect_leaf_refs(second, out);
        }
    }
}

/// Clears every leaf context; returns the number that were `Some`.
fn clear_contexts_in(node: &mut PaneNode) -> usize {
    match node {
        PaneNode::Terminal(leaf) => usize::from(leaf.context.take().is_some()),
        PaneNode::Split { first, second, .. } => {
            clear_contexts_in(first) + clear_contexts_in(second)
        }
    }
}

/// Writes `tag` into every leaf whose context is `None`, recording its id.
fn fill_contexts_in(node: &mut PaneNode, tag: &ContextTag, touched: &mut Vec<PaneId>) {
    match node {
        PaneNode::Terminal(leaf) => {
            if leaf.context.is_none() {
                leaf.context = Some(tag.clone());
                touched.push(leaf.id);
            }
        }
        PaneNode::Split { first, second, .. } => {
            fill_contexts_in(first, tag, touched);
            fill_contexts_in(second, tag, touched);
        }
    }
}

/// Collects all leaf pane IDs in depth-first left-to-right order.
fn collect_leaves(node: &PaneNode, result: &mut Vec<PaneId>) {
    match node {
        PaneNode::Terminal(leaf) => result.push(leaf.id),
        PaneNode::Split { first, second, .. } => {
            collect_leaves(first, result);
            collect_leaves(second, result);
        }
    }
}

/// Counts the number of leaf (terminal) nodes in the tree.
fn count_leaves(node: &PaneNode) -> usize {
    match node {
        PaneNode::Terminal(_) => 1,
        PaneNode::Split { first, second, .. } => count_leaves(first) + count_leaves(second),
    }
}

/// Returns the first leaf ID in depth-first left-to-right order.
fn first_leaf(node: &PaneNode) -> PaneId {
    match node {
        PaneNode::Terminal(leaf) => leaf.id,
        PaneNode::Split { first, .. } => first_leaf(first),
    }
}

/// Returns the last leaf ID in depth-first right-to-left order.
fn last_leaf(node: &PaneNode) -> PaneId {
    match node {
        PaneNode::Terminal(leaf) => leaf.id,
        PaneNode::Split { second, .. } => last_leaf(second),
    }
}

/// Recursively finds the target terminal and replaces it with a split, the
/// new leaf first when `new_first`.
fn split_node(
    node: &mut PaneNode,
    target: PaneId,
    direction: SplitDirection,
    new_id: PaneId,
    profile: Option<String>,
    new_first: bool,
) -> bool {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == target => {
            // Use the explicit profile if provided, otherwise inherit from the
            // parent pane so a split inherits the focused pane's profile.
            let new_profile = normalize_profile(profile).or_else(|| leaf.profile.clone());
            let old = std::mem::replace(node, PaneNode::Terminal(TerminalLeaf::new(PaneId::nil())));
            let new = PaneNode::Terminal(TerminalLeaf {
                id: new_id,
                profile: new_profile,
                context: None,
            });
            let (first, second) = if new_first { (new, old) } else { (old, new) };
            *node = PaneNode::Split {
                direction,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(second),
            };
            true
        }
        PaneNode::Split { first, second, .. } => {
            split_node(first, target, direction, new_id, profile.clone(), new_first)
                || split_node(second, target, direction, new_id, profile, new_first)
        }
        _ => false,
    }
}

/// Whether `id` is a leaf anywhere in this subtree.
fn subtree_holds(node: &PaneNode, id: PaneId) -> bool {
    match node {
        PaneNode::Terminal(leaf) => leaf.id == id,
        PaneNode::Split { first, second, .. } => {
            subtree_holds(first, id) || subtree_holds(second, id)
        }
    }
}

/// Reads the ratio of the split with `a` somewhere in `first` and `b`
/// somewhere in `second`.
///
/// At most one node can match: below the match neither child holds both, and
/// above it `a` and `b` sit in the same subtree.
fn ratio_between_in(node: &PaneNode, a: PaneId, b: PaneId) -> Option<f64> {
    match node {
        PaneNode::Terminal(_) => None,
        PaneNode::Split {
            first,
            second,
            ratio,
            ..
        } => {
            if subtree_holds(first, a) && subtree_holds(second, b) {
                Some(*ratio)
            } else {
                ratio_between_in(first, a, b).or_else(|| ratio_between_in(second, a, b))
            }
        }
    }
}

/// Writes the ratio of the split [`ratio_between_in`] reads.
fn resize_between_in(node: &mut PaneNode, a: PaneId, b: PaneId, ratio: f64) -> bool {
    match node {
        PaneNode::Terminal(_) => false,
        PaneNode::Split {
            first,
            second,
            ratio: slot,
            ..
        } => {
            if subtree_holds(first, a) && subtree_holds(second, b) {
                *slot = ratio.clamp(MIN_RATIO, MAX_RATIO);
                true
            } else {
                resize_between_in(first, a, b, ratio) || resize_between_in(second, a, b, ratio)
            }
        }
    }
}

/// Finds the parent split of the target pane and sets its ratio (clamped).
fn resize_parent(node: &mut PaneNode, target: PaneId, ratio: f64) -> bool {
    match node {
        PaneNode::Terminal(_) => false,
        PaneNode::Split {
            first,
            second,
            ratio: r,
            ..
        } => {
            let first_match =
                matches!(first.as_ref(), PaneNode::Terminal(leaf) if leaf.id == target);
            let second_match =
                matches!(second.as_ref(), PaneNode::Terminal(leaf) if leaf.id == target);
            if first_match || second_match {
                *r = ratio.clamp(MIN_RATIO, MAX_RATIO);
                true
            } else {
                resize_parent(first, target, ratio) || resize_parent(second, target, ratio)
            }
        }
    }
}

/// Writes `for_a` over the leaf whose id is `a` and `for_b` over the leaf
/// whose id is `b`, in one traversal. Each slot is matched on the id it holds
/// *before* any write, so the two writes can never shadow each other (a
/// two-pass replace would re-find `a`'s slot once it carries id `b`).
fn swap_leaves_in(
    node: &mut PaneNode,
    a: PaneId,
    b: PaneId,
    for_a: &TerminalLeaf,
    for_b: &TerminalLeaf,
) {
    match node {
        PaneNode::Terminal(leaf) => {
            if leaf.id == a {
                *leaf = for_a.clone();
            } else if leaf.id == b {
                *leaf = for_b.clone();
            }
        }
        PaneNode::Split { first, second, .. } => {
            swap_leaves_in(first, a, b, for_a, for_b);
            swap_leaves_in(second, a, b, for_a, for_b);
        }
    }
}

/// Recursively finds and removes the target terminal, promoting its sibling.
///
/// Returns the first leaf ID of the promoted sibling on success.
fn close_node(node: &mut PaneNode, target: PaneId) -> Option<PaneId> {
    let child_match = match node {
        PaneNode::Terminal(_) => return None,
        PaneNode::Split { first, second, .. } => {
            let first_is = matches!(first.as_ref(), PaneNode::Terminal(leaf) if leaf.id == target);
            let second_is =
                matches!(second.as_ref(), PaneNode::Terminal(leaf) if leaf.id == target);
            if first_is {
                Some(true)
            } else if second_is {
                Some(false)
            } else {
                None
            }
        }
    };

    match child_match {
        Some(first_is_target) => {
            let placeholder = PaneNode::Terminal(TerminalLeaf::new(PaneId::nil()));
            let old = std::mem::replace(node, placeholder);
            if let PaneNode::Split { first, second, .. } = old {
                let promoted = if first_is_target { *second } else { *first };
                let focus_id = first_leaf(&promoted);
                *node = promoted;
                Some(focus_id)
            } else {
                unreachable!("node was verified as Split")
            }
        }
        None => {
            if let PaneNode::Split { first, second, .. } = node {
                close_node(first, target).or_else(|| close_node(second, target))
            } else {
                None
            }
        }
    }
}

/// Finds the split whose direct child is the target leaf, detaches that leaf
/// and promotes the sibling. Returns the detached leaf and the promoted
/// sibling's first leaf id, or `None` if the target is not a direct child of
/// any split in this subtree.
fn remove_leaf_node(node: &mut PaneNode, target: PaneId) -> Option<(TerminalLeaf, PaneId)> {
    let first_is_target = match node {
        PaneNode::Terminal(_) => return None,
        PaneNode::Split { first, second, .. } => {
            if matches!(first.as_ref(), PaneNode::Terminal(l) if l.id == target) {
                Some(true)
            } else if matches!(second.as_ref(), PaneNode::Terminal(l) if l.id == target) {
                Some(false)
            } else {
                None
            }
        }
    };
    match first_is_target {
        Some(first_is_target) => {
            let placeholder = PaneNode::Terminal(TerminalLeaf::new(PaneId::nil()));
            let old = std::mem::replace(node, placeholder);
            let PaneNode::Split { first, second, .. } = old else {
                unreachable!("node was verified as Split")
            };
            let (removed, promoted) = if first_is_target {
                (*first, *second)
            } else {
                (*second, *first)
            };
            let PaneNode::Terminal(leaf) = removed else {
                unreachable!("child was verified as the target leaf")
            };
            let focus_id = first_leaf(&promoted);
            *node = promoted;
            Some((leaf, focus_id))
        }
        None => {
            let PaneNode::Split { first, second, .. } = node else {
                return None;
            };
            remove_leaf_node(first, target).or_else(|| remove_leaf_node(second, target))
        }
    }
}

/// Returns whether every split ratio in a tree is finite and inside [`MIN_RATIO`, `MAX_RATIO`].
///
/// A ratio measured from an unallocated widget can be `NaN` or infinite, and
/// Rust's saturating float-to-int cast would turn those into a collapsed pane
/// or `i32::MAX`. Garbage stops here rather than entering the model.
fn ratios_are_usable(node: &PaneNode) -> bool {
    match node {
        PaneNode::Terminal(_) => true,
        PaneNode::Split {
            ratio,
            first,
            second,
            ..
        } => {
            ratio.is_finite()
                && (MIN_RATIO..=MAX_RATIO).contains(ratio)
                && ratios_are_usable(first)
                && ratios_are_usable(second)
        }
    }
}

/// Finds the target terminal and wraps it in a split with the inserted tree.
///
/// Returns `Some(insert)` — the tree, unconsumed — when the target is not in
/// this subtree, so the caller can go on searching its sibling.
fn graft_at_node(
    node: &mut PaneNode,
    target: PaneId,
    direction: SplitDirection,
    insert: PaneNode,
    insert_first: bool,
) -> Option<PaneNode> {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == target => {
            let target_node =
                std::mem::replace(node, PaneNode::Terminal(TerminalLeaf::new(PaneId::nil())));
            let (first, second) = if insert_first {
                (insert, target_node)
            } else {
                (target_node, insert)
            };
            *node = PaneNode::Split {
                direction,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(second),
            };
            None
        }
        PaneNode::Split { first, second, .. } => {
            match graft_at_node(first, target, direction, insert, insert_first) {
                None => None,
                Some(insert) => graft_at_node(second, target, direction, insert, insert_first),
            }
        }
        _ => Some(insert),
    }
}

/// Recursively finds the spatial neighbor of a pane in the given direction.
fn neighbor_in(node: &PaneNode, target: PaneId, dir: Direction) -> Option<PaneId> {
    match node {
        PaneNode::Terminal(_) => None,
        PaneNode::Split {
            direction,
            first,
            second,
            ..
        } => {
            let in_first = find_in(first, target).is_some();
            let in_second = !in_first && find_in(second, target).is_some();

            if !in_first && !in_second {
                return None;
            }

            if in_first {
                if let Some(result) = neighbor_in(first, target, dir) {
                    return Some(result);
                }
                match dir {
                    Direction::Right if *direction == SplitDirection::Horizontal => {
                        Some(first_leaf(second))
                    }
                    Direction::Down if *direction == SplitDirection::Vertical => {
                        Some(first_leaf(second))
                    }
                    _ => None,
                }
            } else {
                if let Some(result) = neighbor_in(second, target, dir) {
                    return Some(result);
                }
                match dir {
                    Direction::Left if *direction == SplitDirection::Horizontal => {
                        Some(last_leaf(first))
                    }
                    Direction::Up if *direction == SplitDirection::Vertical => {
                        Some(last_leaf(first))
                    }
                    _ => None,
                }
            }
        }
    }
}

/// Recursively finds the deepest ancestor split matching the resize direction
/// and adjusts its ratio.
#[cfg(test)]
fn resize_toward_in(node: &mut PaneNode, target: PaneId, dir: Direction, delta: f64) -> bool {
    match node {
        PaneNode::Terminal(_) => false,
        PaneNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let in_first = find_in(first, target).is_some();
            let in_second = !in_first && find_in(second, target).is_some();

            if !in_first && !in_second {
                return false;
            }

            // Try deeper splits first
            if in_first {
                if resize_toward_in(first, target, dir, delta) {
                    return true;
                }
            } else if resize_toward_in(second, target, dir, delta) {
                return true;
            }

            // Check if this split matches the direction
            let matches = match dir {
                Direction::Right | Direction::Left => *direction == SplitDirection::Horizontal,
                Direction::Down | Direction::Up => *direction == SplitDirection::Vertical,
            };

            if !matches {
                return false;
            }

            // Calculate the new ratio
            let adjustment = match (in_first, dir) {
                (true, Direction::Right | Direction::Down) => delta,
                (true, Direction::Left | Direction::Up) => -delta,
                (false, Direction::Right | Direction::Down) => -delta,
                (false, Direction::Left | Direction::Up) => delta,
            };

            let new_ratio = (*ratio + adjustment).clamp(MIN_RATIO, MAX_RATIO);
            if (new_ratio - *ratio).abs() < f64::EPSILON {
                return false; // already at boundary
            }
            *ratio = new_ratio;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{ContextColorSpec, ContextTag};

    /// A fresh random pane id for tests.
    fn pid() -> PaneId {
        PaneId(Uuid::new_v4())
    }

    /// A harmonized context tag with the given hue and the default chroma.
    fn tag(hue: f32) -> ContextTag {
        ContextTag {
            color: ContextColorSpec::Harmonized { hue, chroma: 48.0 },
        }
    }

    #[test]
    fn terminal_leaf_with_profile_trims_and_blanks_to_none() {
        let id = pid();
        assert_eq!(
            TerminalLeaf::with_profile(id, Some("  dev\u{2003}".to_string())).profile,
            Some("dev".to_string()),
            "Unicode whitespace is trimmed at both ends"
        );
        assert_eq!(
            TerminalLeaf::with_profile(id, Some("   ".to_string())).profile,
            None
        );
        assert_eq!(
            TerminalLeaf::with_profile(id, Some(String::new())).profile,
            None
        );
        assert_eq!(TerminalLeaf::with_profile(id, None).profile, None);
        assert_eq!(TerminalLeaf::with_profile(id, None).context, None);
        assert_eq!(TerminalLeaf::new(id).context, None);
    }

    #[test]
    fn leaf_with_no_profile_and_no_context_serializes_as_before() {
        let id = pid();
        let json = serde_json::to_value(TerminalLeaf::new(id)).unwrap();
        assert_eq!(json, serde_json::json!({ "id": id.to_string() }));
        let old_format = format!("{{\"id\":\"{id}\"}}");
        let back: TerminalLeaf = serde_json::from_str(&old_format).unwrap();
        assert_eq!(
            back.context, None,
            "old files load with context defaulting to None"
        );
    }

    #[test]
    fn structurally_eq_detects_context_only_difference() {
        let id = pid();
        let mut a = PanedModel::with_root(id);
        let mut b = PanedModel::with_root(id);
        assert!(a.root().structurally_eq(b.root()));
        assert!(b.set_context(id, Some(tag(25.0))));
        assert!(
            !a.root().structurally_eq(b.root()),
            "context difference must be detected"
        );
        assert!(a.set_context(id, Some(tag(25.0))));
        assert!(
            a.root().structurally_eq(b.root()),
            "same context must be equal"
        );
        assert!(b.set_context(id, Some(tag(145.0))));
        assert!(
            !a.root().structurally_eq(b.root()),
            "different colour detected"
        );
    }

    #[test]
    fn with_root_leaf_keeps_attributes_and_normalizes_profile() {
        let id = pid();
        let mut leaf = TerminalLeaf::new(id);
        leaf.profile = Some("  ops ".to_string());
        leaf.context = Some(tag(25.0));
        let model = PanedModel::with_root_leaf(leaf);
        assert_eq!(model.focused(), id);
        let stored = model.find_leaf(id).unwrap();
        assert_eq!(
            stored.profile.as_deref(),
            Some("ops"),
            "profile trimmed on entry"
        );
        assert_eq!(stored.context, Some(tag(25.0)), "context carried intact");
    }

    #[test]
    fn with_root_leaf_normalizes_blank_profile_to_none() {
        let id = pid();
        let model =
            PanedModel::with_root_leaf(TerminalLeaf::with_profile(id, Some("  ".to_string())));
        assert_eq!(model.find_leaf(id).unwrap().profile, None);
    }

    #[test]
    fn set_profile_trims_and_blanks_to_none() {
        let id = pid();
        let mut model = PanedModel::with_root(id);
        assert!(model.set_profile(id, Some(" dev ".to_string())));
        assert_eq!(model.find_leaf(id).unwrap().profile.as_deref(), Some("dev"));
        assert!(model.set_profile(id, Some("\t".to_string())));
        assert_eq!(model.find_leaf(id).unwrap().profile, None);
    }

    #[test]
    fn leaf_refs_walk_tree_order_with_attributes() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let c = model.split(b, SplitDirection::Vertical).unwrap();
        model.set_profile(b, Some("dev".to_string()));
        model.set_context(c, Some(tag(25.0)));
        let refs = model.leaf_refs();
        assert_eq!(refs.iter().map(|l| l.id).collect::<Vec<_>>(), vec![a, b, c]);
        assert_eq!(refs[1].profile.as_deref(), Some("dev"));
        assert_eq!(refs[2].context, Some(tag(25.0)));
    }

    #[test]
    fn set_context_targets_one_leaf_and_reports_absent() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        assert!(model.set_context(b, Some(tag(25.0))));
        assert_eq!(
            model.find_leaf(a).unwrap().context,
            None,
            "sibling untouched"
        );
        assert_eq!(model.find_leaf(b).unwrap().context, Some(tag(25.0)));
        assert!(!model.set_context(pid(), Some(tag(25.0))));
        assert!(model.set_context(b, None));
        assert_eq!(model.find_leaf(b).unwrap().context, None);
    }

    #[test]
    fn clear_all_contexts_counts_the_leaves_that_had_one() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let _c = model.split(b, SplitDirection::Vertical).unwrap();
        model.set_context(a, Some(tag(25.0)));
        model.set_context(b, Some(tag(145.0)));
        assert_eq!(model.clear_all_contexts(), 2);
        assert!(model.leaf_refs().iter().all(|l| l.context.is_none()));
        assert_eq!(model.clear_all_contexts(), 0, "second call finds nothing");
    }

    #[test]
    fn fill_missing_contexts_only_touches_unset_leaves() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let c = model.split(b, SplitDirection::Vertical).unwrap();
        model.set_context(b, Some(tag(145.0)));
        let touched = model.fill_missing_contexts(&tag(25.0));
        assert_eq!(touched, vec![a, c], "ids touched, in tree order");
        assert_eq!(model.find_leaf(a).unwrap().context, Some(tag(25.0)));
        assert_eq!(
            model.find_leaf(b).unwrap().context,
            Some(tag(145.0)),
            "own context kept"
        );
        assert_eq!(model.find_leaf(c).unwrap().context, Some(tag(25.0)));
        assert!(model.fill_missing_contexts(&tag(25.0)).is_empty());
    }

    #[test]
    fn split_with_id_blank_profile_inherits_parent_and_trims_explicit() {
        let a = pid();
        let mut model =
            PanedModel::with_root_leaf(TerminalLeaf::with_profile(a, Some("parent".to_string())));
        let b = pid();
        model
            .split_with_id(
                a,
                SplitDirection::Horizontal,
                b,
                Some("   ".to_string()),
                false,
            )
            .unwrap();
        assert_eq!(
            model.find_leaf(b).unwrap().profile.as_deref(),
            Some("parent"),
            "blank explicit profile inherits the parent's"
        );
        let c = pid();
        model
            .split_with_id(
                b,
                SplitDirection::Vertical,
                c,
                Some(" child ".to_string()),
                false,
            )
            .unwrap();
        assert_eq!(
            model.find_leaf(c).unwrap().profile.as_deref(),
            Some("child")
        );
    }

    #[test]
    fn split_with_id_new_leaf_has_no_context_even_if_parent_has_one() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        model.set_context(a, Some(tag(25.0)));
        let b = pid();
        model
            .split_with_id(a, SplitDirection::Horizontal, b, None, false)
            .unwrap();
        assert_eq!(model.find_leaf(b).unwrap().context, None);
        assert_eq!(
            model.find_leaf(a).unwrap().context,
            Some(tag(25.0)),
            "parent keeps its own"
        );
    }

    #[test]
    fn split_with_id_uses_the_given_id() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = pid();
        let got = model
            .split_with_id(a, SplitDirection::Horizontal, b, None, false)
            .expect("split should succeed");
        assert_eq!(got, b, "returns exactly the id it was handed");
        assert_eq!(model.focused(), b, "focus moves to the new pane");
        assert_eq!(model.pane_count(), 2);
        assert!(model.leaves().contains(&b));
        assert!(model.leaves().contains(&a));
    }

    #[test]
    fn split_with_id_puts_the_new_pane_first_or_second_in_tree_order() {
        let a = pid();
        let (before, after) = (pid(), pid());
        let mut model = PanedModel::with_root(a);
        model
            .split_with_id(a, SplitDirection::Horizontal, after, None, false)
            .expect("split after");
        model
            .split_with_id(a, SplitDirection::Horizontal, before, None, true)
            .expect("split before");
        assert_eq!(model.leaves(), vec![before, a, after]);
        assert_eq!(model.focused(), before, "focus moves to the new pane");
    }

    #[test]
    fn split_with_id_missing_target_returns_none_and_is_inert() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let before = model.leaves();
        assert!(model
            .split_with_id(pid(), SplitDirection::Vertical, pid(), None, false)
            .is_none());
        assert_eq!(model.leaves(), before, "a missed target changes nothing");
        assert_eq!(model.focused(), a);
    }

    #[test]
    fn paned_structurally_eq_detects_a_focus_move() {
        let a = pid();
        let mut m1 = PanedModel::with_root(a);
        let _b = m1.split(a, SplitDirection::Horizontal).unwrap();
        let mut m2 = m1.clone();
        assert!(m1.structurally_eq(&m2), "identical models compare equal");
        m2.set_focus(a);
        assert!(
            !m1.structurally_eq(&m2),
            "a focus-only difference must be detected"
        );
    }

    #[test]
    fn new_creates_single_pane() {
        let model = PanedModel::new();
        assert_eq!(model.pane_count(), 1);
        let leaves = model.leaves();
        assert_eq!(leaves.len(), 1);
        assert_eq!(model.focused(), leaves[0]);
        assert!(model.find(leaves[0]).is_some());
    }

    #[test]
    fn with_root_uses_given_id() {
        let id = pid();
        let model = PanedModel::with_root(id);
        assert_eq!(model.focused(), id);
        assert_eq!(model.leaves(), vec![id]);
    }

    #[test]
    fn rename_profile_updates_matching_leaves() {
        let mut model = PanedModel::with_root(pid());
        let root_id = model.focused();
        model.set_profile(root_id, Some("old-name".to_string()));
        let new_pane = model.split(root_id, SplitDirection::Horizontal).unwrap();
        model.set_profile(new_pane, Some("old-name".to_string()));

        let touched = model.rename_profile("old-name", "new-name");
        assert_eq!(touched, vec![root_id, new_pane], "ids touched, tree order");
        assert_eq!(
            model.find_leaf(root_id).unwrap().profile.as_deref(),
            Some("new-name")
        );
        assert_eq!(
            model.find_leaf(new_pane).unwrap().profile.as_deref(),
            Some("new-name")
        );
    }

    #[test]
    fn rename_profile_skips_non_matching() {
        let mut model = PanedModel::with_root(pid());
        let root_id = model.focused();
        model.set_profile(root_id, Some("other".to_string()));
        assert!(model.rename_profile("old-name", "new-name").is_empty());
        assert_eq!(
            model.find_leaf(root_id).unwrap().profile.as_deref(),
            Some("other")
        );
    }

    #[test]
    fn rename_profile_skips_none() {
        let mut model = PanedModel::with_root(pid());
        assert!(model.rename_profile("old-name", "new-name").is_empty());
        assert!(model.find_leaf(model.focused()).unwrap().profile.is_none());
    }

    #[test]
    fn rename_profile_trims_both_arguments_and_matches_bytewise() {
        let mut model = PanedModel::with_root(pid());
        let id = model.focused();
        model.set_profile(id, Some("dev".to_string()));
        assert_eq!(model.rename_profile("  dev ", " ops\u{2003}"), vec![id]);
        assert_eq!(model.find_leaf(id).unwrap().profile.as_deref(), Some("ops"));
        assert!(
            model.rename_profile("Ops", "x").is_empty(),
            "no case folding"
        );
        assert!(
            model.rename_profile("  ", "x").is_empty(),
            "blank old matches nothing"
        );
    }

    #[test]
    fn rename_profile_blank_new_touches_nothing() {
        let mut model = PanedModel::with_root(pid());
        let a = model.focused();
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        model.set_profile(a, Some("dev".to_string()));
        model.set_profile(b, Some("dev".to_string()));
        let before = model.clone();
        assert!(
            model.rename_profile("dev", "   ").is_empty(),
            "a blank new name is not a rename"
        );
        assert_eq!(model, before, "every leaf keeps its profile");
        assert_eq!(model.find_leaf(a).unwrap().profile.as_deref(), Some("dev"));
        assert_eq!(model.find_leaf(b).unwrap().profile.as_deref(), Some("dev"));
    }

    #[test]
    fn remove_leaf_returns_the_leaf_with_attributes_and_promotes_sibling() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let c = model.split(b, SplitDirection::Vertical).unwrap();
        model.set_profile(b, Some("dev".to_string()));
        model.set_context(b, Some(tag(25.0)));
        model.set_focus(a);

        let leaf = model.remove_leaf(b).expect("b is a non-sole leaf");
        assert_eq!(leaf.id, b);
        assert_eq!(leaf.profile.as_deref(), Some("dev"));
        assert_eq!(leaf.context, Some(tag(25.0)));
        assert_eq!(model.leaves(), vec![a, c]);
        assert_eq!(
            model.focused(),
            a,
            "focus stays when the removed leaf was not focused"
        );
    }

    #[test]
    fn remove_leaf_moves_focus_only_if_the_removed_leaf_was_focused() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let c = model.split(b, SplitDirection::Vertical).unwrap();
        model.set_focus(c);
        model.remove_leaf(c).unwrap();
        assert_eq!(
            model.focused(),
            b,
            "promoted sibling's first leaf, as close()"
        );
    }

    #[test]
    fn remove_leaf_refuses_absent_and_sole_leaf_without_mutation() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();
        assert_eq!(model.remove_leaf(a), Err(RemoveLeafError::SoleLeaf));
        assert_eq!(model.remove_leaf(pid()), Err(RemoveLeafError::Absent));
        assert!(model.structurally_eq(&before));
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let before = model.clone();
        assert_eq!(model.remove_leaf(pid()), Err(RemoveLeafError::Absent));
        assert!(model.structurally_eq(&before));
        assert!(model.remove_leaf(b).is_ok());
    }

    #[test]
    fn into_sole_leaf_consumes_a_single_leaf_tree() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        model.set_profile(a, Some("dev".to_string()));
        model.set_context(a, Some(tag(25.0)));
        let leaf = model.into_sole_leaf().expect("single leaf");
        assert_eq!(leaf.id, a);
        assert_eq!(leaf.profile.as_deref(), Some("dev"));
        assert_eq!(leaf.context, Some(tag(25.0)));
    }

    #[test]
    fn into_sole_leaf_hands_a_multi_leaf_tree_back_untouched() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let _b = model.split(a, SplitDirection::Horizontal).unwrap();
        let before = model.clone();
        let back = model.into_sole_leaf().expect_err("two leaves");
        assert!(back.structurally_eq(&before));
    }

    #[test]
    fn shape_ignores_focus_ratio_and_leaf_attributes() {
        let a = pid();
        let mut m1 = PanedModel::with_root(a);
        let b = m1.split(a, SplitDirection::Horizontal).unwrap();
        let mut m2 = m1.clone();
        m2.set_focus(a);
        m2.resize(a, 0.7);
        m2.set_profile(b, Some("dev".to_string()));
        m2.set_context(a, Some(tag(25.0)));
        assert!(!m1.structurally_eq(&m2));
        assert!(
            m1.shape_eq(&m2),
            "focus, ratio and attributes are not shape"
        );
        assert_eq!(m1.shape(), m2.shape());
    }

    #[test]
    fn shape_detects_direction_nesting_and_leaf_order() {
        let a = pid();
        let mut h = PanedModel::with_root(a);
        let b = h.split(a, SplitDirection::Horizontal).unwrap();
        let mut v = PanedModel::with_root(a);
        v.split_with_id(a, SplitDirection::Vertical, b, None, false)
            .unwrap();
        assert!(!h.shape_eq(&v), "direction is shape");
        let mut swapped = h.clone();
        swapped.swap(a, b);
        assert!(!h.shape_eq(&swapped), "leaf order is shape");
        let mut deeper = h.clone();
        deeper.split(b, SplitDirection::Horizontal).unwrap();
        assert!(!h.shape_eq(&deeper), "nesting is shape");
        assert_eq!(
            h.shape(),
            Shape::Split {
                direction: SplitDirection::Horizontal,
                first: Box::new(Shape::Leaf(a)),
                second: Box::new(Shape::Leaf(b)),
            }
        );
    }

    #[test]
    fn shape_after_remove_leaf_is_the_promoted_sibling() {
        let a = pid();
        let mut m = PanedModel::with_root(a);
        let b = m.split(a, SplitDirection::Horizontal).unwrap();
        let c = m.split(b, SplitDirection::Vertical).unwrap();
        let mut minus_c = m.clone();
        minus_c.remove_leaf(c).unwrap();
        let mut closed_c = m.clone();
        closed_c.close(c);
        assert_eq!(
            minus_c.shape(),
            closed_c.shape(),
            "remove_leaf and close agree on shape"
        );
        assert_eq!(
            minus_c.shape(),
            Shape::Split {
                direction: SplitDirection::Horizontal,
                first: Box::new(Shape::Leaf(a)),
                second: Box::new(Shape::Leaf(b)),
            }
        );
    }

    #[test]
    fn set_focus_validates() {
        let id = pid();
        let mut model = PanedModel::with_root(id);

        let fake = pid();
        assert!(!model.set_focus(fake));
        assert_eq!(model.focused(), id);

        assert!(model.set_focus(id));
        assert_eq!(model.focused(), id);
    }

    #[test]
    fn split_creates_two_panes() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);

        let id2 = model
            .split(id1, SplitDirection::Horizontal)
            .expect("split should succeed");

        assert_eq!(model.pane_count(), 2);
        assert_eq!(model.focused(), id2);

        match model.root() {
            PaneNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                assert_eq!(*direction, SplitDirection::Horizontal);
                assert!((ratio - 0.5).abs() < f64::EPSILON);
                assert!(
                    matches!(first.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == id1)
                );
                assert!(
                    matches!(second.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == id2)
                );
            }
            _ => panic!("root should be a Split after split()"),
        }
    }

    #[test]
    fn split_nonexistent_returns_none() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let fake = pid();

        assert!(model.split(fake, SplitDirection::Horizontal).is_none());
        assert_eq!(model.pane_count(), 1);
    }

    #[test]
    fn close_promotes_sibling() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert_eq!(model.focused(), id2);

        let result = model.close(id1);
        assert!(result.is_some());
        assert_eq!(model.pane_count(), 1);
        assert!(model.find(id2).is_some());
        assert!(model.find(id1).is_none());
        assert_eq!(model.focused(), id2);
    }

    #[test]
    fn close_auto_focuses_sibling() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert_eq!(model.focused(), id2);

        let result = model.close(id2);
        assert!(result.is_some());
        assert_eq!(model.focused(), id1);
    }

    #[test]
    fn close_last_pane_returns_none() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        assert!(model.close(id1).is_none());
        assert_eq!(model.pane_count(), 1);
        assert_eq!(model.focused(), id1);
    }

    #[test]
    fn close_deep_pane() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();
        let id3 = model.split(id2, SplitDirection::Vertical).unwrap();

        assert_eq!(model.pane_count(), 3);

        model.set_focus(id2);
        let result = model.close(id2);
        assert!(result.is_some());
        assert_eq!(model.pane_count(), 2);

        assert_eq!(model.focused(), id3);

        let leaves = model.leaves();
        assert!(leaves.contains(&id1));
        assert!(leaves.contains(&id3));
        assert!(!leaves.contains(&id2));
    }

    #[test]
    fn swap_exchanges_leaves_so_each_keeps_its_attributes() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        model.set_profile(a, Some("alpha".to_string()));
        model.set_context(b, Some(tag(25.0)));
        assert!(model.swap(a, b));
        assert_eq!(model.leaves(), vec![b, a], "positions exchanged");
        assert_eq!(
            model.find_leaf(a).unwrap().profile.as_deref(),
            Some("alpha")
        );
        assert_eq!(model.find_leaf(a).unwrap().context, None);
        assert_eq!(model.find_leaf(b).unwrap().profile, None);
        assert_eq!(model.find_leaf(b).unwrap().context, Some(tag(25.0)));
    }

    #[test]
    fn swap_exchanges_positions() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert_eq!(model.leaves(), vec![id1, id2]);
        assert!(model.swap(id1, id2));
        assert_eq!(model.leaves(), vec![id2, id1]);
    }

    #[test]
    fn swap_nonexistent_returns_false() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let fake = pid();

        assert!(!model.swap(id1, fake));
        assert_eq!(model.leaves(), vec![id1]);
    }

    #[test]
    fn swap_self_is_noop() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        let before = model.leaves();
        assert!(model.swap(id1, id1));
        assert_eq!(model.leaves(), before);
    }

    /// A divider is named by one leaf from each side, which is the only naming
    /// that survives either side becoming a split.
    #[test]
    fn ratio_between_names_a_split_by_one_leaf_per_side() {
        let mut model = PanedModel::new();
        let a = model.focused();
        let b = model.split(a, SplitDirection::Horizontal).expect("split");
        // (a / c) | (b / d)
        let c = model.split(a, SplitDirection::Vertical).expect("split a");
        let d = model.split(b, SplitDirection::Vertical).expect("split b");

        assert_eq!(model.ratio_between(a, b), Some(0.5), "the root divider");
        assert_eq!(model.ratio_between(a, c), Some(0.5), "the left divider");
        assert_eq!(model.ratio_between(b, d), Some(0.5), "the right divider");

        assert!(model.resize_between(a, b, 0.72), "the root is resizable");
        assert_eq!(model.ratio_between(a, b), Some(0.72));
        assert_eq!(model.ratio_between(a, c), Some(0.5), "only one split moved");
        assert_eq!(model.ratio_between(b, d), Some(0.5), "only one split moved");

        // Every leaf on the far side names the same divider.
        assert_eq!(model.ratio_between(c, d), Some(0.72), "still the root");
    }

    /// The pair is ordered and must exist: nothing else names a split.
    #[test]
    fn ratio_between_refuses_a_reversed_absent_or_degenerate_pair() {
        let mut model = PanedModel::new();
        let a = model.focused();
        assert_eq!(model.ratio_between(a, a), None, "a sole leaf, no divider");
        let b = model.split(a, SplitDirection::Horizontal).expect("split");
        let ghost = PaneId(uuid::Uuid::from_u128(77));

        assert_eq!(model.ratio_between(b, a), None, "reversed");
        assert_eq!(model.ratio_between(a, ghost), None, "absent");
        assert_eq!(model.ratio_between(ghost, b), None, "absent");
        assert_eq!(model.ratio_between(a, a), None, "same leaf both sides");

        assert!(!model.resize_between(b, a, 0.8), "reversed writes nothing");
        assert_eq!(model.ratio_between(a, b), Some(0.5));
    }

    #[test]
    fn resize_between_clamps_to_the_model_range() {
        let mut model = PanedModel::new();
        let a = model.focused();
        let b = model.split(a, SplitDirection::Horizontal).expect("split");

        assert!(model.resize_between(a, b, -1.0));
        assert_eq!(model.ratio_between(a, b), Some(MIN_RATIO));
        assert!(model.resize_between(a, b, 9.0));
        assert_eq!(model.ratio_between(a, b), Some(MAX_RATIO));
    }

    #[test]
    fn the_ratio_bound_is_a_sanity_bound_not_a_size_floor() {
        assert_eq!((MIN_RATIO, MAX_RATIO), (0.01, 0.99));
        let mut model = PanedModel::new();
        let a = model.focused();
        let b = model.split(a, SplitDirection::Horizontal).expect("split");
        assert!(model.resize_between(a, b, 0.02));
        assert_eq!(model.ratio_between(a, b), Some(0.02), "0.02 is kept as is");
        assert!(model.resize_between(a, b, 0.98));
        assert_eq!(model.ratio_between(a, b), Some(0.98));
    }

    #[test]
    fn resize_clamps_ratio() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert!(model.resize(id1, 0.7));
        match model.root() {
            PaneNode::Split { ratio, .. } => {
                assert!((ratio - 0.7).abs() < f64::EPSILON);
            }
            _ => panic!("expected split"),
        }

        assert!(model.resize(id1, 0.0));
        match model.root() {
            PaneNode::Split { ratio, .. } => {
                assert!((ratio - MIN_RATIO).abs() < f64::EPSILON);
            }
            _ => panic!("expected split"),
        }

        assert!(model.resize(id1, 1.0));
        match model.root() {
            PaneNode::Split { ratio, .. } => {
                assert!((ratio - MAX_RATIO).abs() < f64::EPSILON);
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn resize_nonexistent_returns_false() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);

        assert!(!model.resize(id1, 0.5));

        let fake = pid();
        assert!(!model.resize(fake, 0.5));
    }

    #[test]
    fn next_prev_wrap_around() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();
        let id3 = model.split(id2, SplitDirection::Vertical).unwrap();

        assert_eq!(model.next_pane(id1), Some(id2));
        assert_eq!(model.next_pane(id2), Some(id3));
        assert_eq!(model.next_pane(id3), Some(id1));

        assert_eq!(model.prev_pane(id1), Some(id3));
        assert_eq!(model.prev_pane(id3), Some(id2));
        assert_eq!(model.prev_pane(id2), Some(id1));

        let fake = pid();
        assert_eq!(model.next_pane(fake), None);
        assert_eq!(model.prev_pane(fake), None);
    }

    #[test]
    fn serde_roundtrip() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        let json = serde_json::to_string(&model).expect("serialize should succeed");
        let restored: PanedModel = serde_json::from_str(&json).expect("deserialize should succeed");

        assert_eq!(model, restored);
    }

    #[test]
    fn serde_json_format() {
        let id1 = pid();
        let model = PanedModel::with_root(id1);

        let json: serde_json::Value =
            serde_json::to_value(&model).expect("serialize should succeed");

        assert_eq!(json["root"]["type"], "terminal");
        assert_eq!(json["root"]["id"], id1.to_string());
        assert_eq!(json["focused"], id1.to_string());
    }

    #[test]
    fn last_leaf_returns_rightmost() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();
        let id3 = model.split(id2, SplitDirection::Vertical).unwrap();

        // Tree: H-split(id1, V-split(id2, id3))
        // first_leaf = id1, last_leaf = id3
        let leaves = model.leaves();
        assert_eq!(*leaves.first().unwrap(), id1);
        assert_eq!(*leaves.last().unwrap(), id3);
    }

    #[test]
    fn neighbor_simple_horizontal() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert_eq!(model.neighbor(id1, Direction::Right), Some(id2));
        assert_eq!(model.neighbor(id2, Direction::Left), Some(id1));
        assert_eq!(model.neighbor(id1, Direction::Left), None);
        assert_eq!(model.neighbor(id2, Direction::Right), None);
        assert_eq!(model.neighbor(id1, Direction::Up), None);
        assert_eq!(model.neighbor(id1, Direction::Down), None);
    }

    #[test]
    fn neighbor_simple_vertical() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Vertical).unwrap();

        assert_eq!(model.neighbor(id1, Direction::Down), Some(id2));
        assert_eq!(model.neighbor(id2, Direction::Up), Some(id1));
        assert_eq!(model.neighbor(id1, Direction::Up), None);
        assert_eq!(model.neighbor(id2, Direction::Down), None);
    }

    #[test]
    fn neighbor_nested_tree() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();
        let id3 = model.split(id2, SplitDirection::Vertical).unwrap();

        // Tree: H-split(id1, V-split(id2, id3))
        assert_eq!(model.neighbor(id1, Direction::Right), Some(id2));
        assert_eq!(model.neighbor(id2, Direction::Left), Some(id1));
        assert_eq!(model.neighbor(id3, Direction::Left), Some(id1));
        assert_eq!(model.neighbor(id2, Direction::Down), Some(id3));
        assert_eq!(model.neighbor(id3, Direction::Up), Some(id2));
    }

    #[test]
    fn neighbor_complex_grid() {
        // Build a 2x2 grid:
        //   H-split
        //   ├── V-split(A, B)
        //   └── V-split(C, D)
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let c = model.split(a, SplitDirection::Horizontal).unwrap();
        let b = model.split(a, SplitDirection::Vertical).unwrap();
        let d = model.split(c, SplitDirection::Vertical).unwrap();

        assert_eq!(model.neighbor(a, Direction::Right), Some(c));
        assert_eq!(model.neighbor(b, Direction::Right), Some(c));
        assert_eq!(model.neighbor(c, Direction::Left), Some(b));
        assert_eq!(model.neighbor(a, Direction::Down), Some(b));
        assert_eq!(model.neighbor(d, Direction::Up), Some(c));
    }

    #[test]
    fn neighbor_nonexistent_returns_none() {
        let id1 = pid();
        let model = PanedModel::with_root(id1);
        let fake = pid();
        assert_eq!(model.neighbor(fake, Direction::Right), None);
    }

    #[test]
    fn neighbor_single_pane_returns_none() {
        let id1 = pid();
        let model = PanedModel::with_root(id1);
        assert_eq!(model.neighbor(id1, Direction::Right), None);
        assert_eq!(model.neighbor(id1, Direction::Left), None);
        assert_eq!(model.neighbor(id1, Direction::Up), None);
        assert_eq!(model.neighbor(id1, Direction::Down), None);
    }

    #[test]
    fn complex_tree_operations() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();
        let id3 = model.split(id1, SplitDirection::Vertical).unwrap();
        let id4 = model.split(id2, SplitDirection::Vertical).unwrap();

        assert_eq!(model.pane_count(), 4);

        model.set_focus(id3);
        model.close(id3).expect("close should succeed");

        assert_eq!(model.pane_count(), 3);
        assert_eq!(model.focused(), id1);

        let leaves = model.leaves();
        assert!(leaves.contains(&id1));
        assert!(leaves.contains(&id2));
        assert!(leaves.contains(&id4));
        assert!(!leaves.contains(&id3));

        let json = serde_json::to_string(&model).unwrap();
        let restored: PanedModel = serde_json::from_str(&json).unwrap();
        assert_eq!(model, restored);
    }

    #[test]
    fn resize_toward_horizontal() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        // Right on first child increases ratio
        assert!(model.resize_toward(id1, Direction::Right, 0.05));
        match model.root() {
            PaneNode::Split { ratio, .. } => assert!((ratio - 0.55).abs() < f64::EPSILON),
            _ => panic!("expected split"),
        }

        // Left on first child decreases ratio
        assert!(model.resize_toward(id1, Direction::Left, 0.05));
        match model.root() {
            PaneNode::Split { ratio, .. } => assert!((ratio - 0.50).abs() < f64::EPSILON),
            _ => panic!("expected split"),
        }

        // Right on second child decreases ratio (gives second more space)
        assert!(model.resize_toward(id2, Direction::Right, 0.05));
        match model.root() {
            PaneNode::Split { ratio, .. } => assert!((ratio - 0.45).abs() < f64::EPSILON),
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn resize_toward_vertical() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Vertical).unwrap();

        assert!(model.resize_toward(id1, Direction::Down, 0.05));
        match model.root() {
            PaneNode::Split { ratio, .. } => assert!((ratio - 0.55).abs() < f64::EPSILON),
            _ => panic!("expected split"),
        }

        assert!(model.resize_toward(id2, Direction::Up, 0.05));
        match model.root() {
            PaneNode::Split { ratio, .. } => assert!((ratio - 0.60).abs() < f64::EPSILON),
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn resize_toward_clamps() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        // Push ratio to maximum
        for _ in 0..20 {
            model.resize_toward(id1, Direction::Right, 0.05);
        }
        match model.root() {
            PaneNode::Split { ratio, .. } => assert!((ratio - MAX_RATIO).abs() < f64::EPSILON),
            _ => panic!("expected split"),
        }

        // Returns false when already at boundary
        assert!(!model.resize_toward(id1, Direction::Right, 0.05));
    }

    #[test]
    fn resize_toward_nested() {
        // H-split(V-split(A, B), C)
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let _c = model.split(a, SplitDirection::Horizontal).unwrap();
        let _b = model.split(a, SplitDirection::Vertical).unwrap();

        // Resize A toward Right — should find the H-split (not the V-split parent)
        assert!(model.resize_toward(a, Direction::Right, 0.1));

        // The H-split ratio should have increased
        match model.root() {
            PaneNode::Split {
                ratio, direction, ..
            } => {
                assert_eq!(*direction, SplitDirection::Horizontal);
                assert!((ratio - 0.6).abs() < f64::EPSILON);
            }
            _ => panic!("expected split"),
        }

        // Resize A toward Down — should find the V-split (inner)
        assert!(model.resize_toward(a, Direction::Down, 0.1));
    }

    #[test]
    fn resize_toward_no_match() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        // No vertical split exists
        assert!(!model.resize_toward(id1, Direction::Down, 0.05));
        assert!(!model.resize_toward(id1, Direction::Up, 0.05));
    }

    #[test]
    fn resize_toward_single_pane() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        assert!(!model.resize_toward(id1, Direction::Right, 0.05));
    }

    #[test]
    fn move_pane_conserves_the_moved_leaf_attributes() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let _c = model.split(b, SplitDirection::Vertical).unwrap();
        model.set_profile(a, Some("dev".to_string()));
        model.set_context(a, Some(tag(25.0)));
        assert!(model.move_pane(a, b, DragQuadrant::Bottom));
        let moved = model.find_leaf(a).unwrap();
        assert_eq!(
            moved.profile.as_deref(),
            Some("dev"),
            "profile travels with the leaf"
        );
        assert_eq!(
            moved.context,
            Some(tag(25.0)),
            "context travels with the leaf"
        );
        assert_eq!(model.focused(), a);
    }

    #[test]
    fn move_pane_refusal_is_non_mutating() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        model.set_profile(b, Some("dev".to_string()));
        model.set_focus(a);
        let before = model.clone();
        assert!(
            !model.move_pane(a, a, DragQuadrant::Right),
            "self move refused"
        );
        assert!(model.structurally_eq(&before));
        assert!(
            !model.move_pane(pid(), a, DragQuadrant::Right),
            "absent source refused"
        );
        assert!(model.structurally_eq(&before));
        assert!(
            !model.move_pane(a, pid(), DragQuadrant::Right),
            "absent target refused"
        );
        assert!(model.structurally_eq(&before));
        let mut sole = PanedModel::with_root(a);
        let sole_before = sole.clone();
        assert!(
            !sole.move_pane(a, pid(), DragQuadrant::Right),
            "single leaf refused"
        );
        assert!(sole.structurally_eq(&sole_before));
    }

    #[test]
    fn move_pane_basic_right() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();

        assert!(model.move_pane(a, b, DragQuadrant::Right));
        assert_eq!(model.pane_count(), 2);
        assert_eq!(model.focused(), a);
        match model.root() {
            PaneNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                assert_eq!(*direction, SplitDirection::Horizontal);
                assert!(
                    matches!(first.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == b)
                );
                assert!(
                    matches!(second.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == a)
                );
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn move_pane_basic_left() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();

        assert!(model.move_pane(b, a, DragQuadrant::Left));
        assert_eq!(model.pane_count(), 2);
        assert_eq!(model.focused(), b);
        match model.root() {
            PaneNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                assert_eq!(*direction, SplitDirection::Horizontal);
                assert!(
                    matches!(first.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == b)
                );
                assert!(
                    matches!(second.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == a)
                );
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn move_pane_changes_direction() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();

        assert!(model.move_pane(a, b, DragQuadrant::Bottom));
        match model.root() {
            PaneNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                assert_eq!(*direction, SplitDirection::Vertical);
                assert!(
                    matches!(first.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == b)
                );
                assert!(
                    matches!(second.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == a)
                );
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn move_pane_self_returns_false() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let _b = model.split(a, SplitDirection::Horizontal).unwrap();

        let before = model.clone();
        assert!(!model.move_pane(a, a, DragQuadrant::Right));
        assert_eq!(model, before);
    }

    #[test]
    fn move_pane_single_pane_returns_false() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let fake = pid();
        assert!(!model.move_pane(a, fake, DragQuadrant::Right));
    }

    #[test]
    fn move_pane_nonexistent_returns_false() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let _b = model.split(a, SplitDirection::Horizontal).unwrap();
        let fake = pid();

        assert!(!model.move_pane(fake, a, DragQuadrant::Right));
        assert!(!model.move_pane(a, fake, DragQuadrant::Right));
    }

    #[test]
    fn move_pane_complex_tree() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let _c = model.split(b, SplitDirection::Vertical).unwrap();

        let leaves_before: std::collections::HashSet<_> = model.leaves().into_iter().collect();

        assert!(model.move_pane(b, a, DragQuadrant::Left));

        let leaves_after: std::collections::HashSet<_> = model.leaves().into_iter().collect();
        assert_eq!(leaves_before, leaves_after);
        assert_eq!(model.pane_count(), 3);
        assert_eq!(model.focused(), b);
    }

    #[test]
    fn move_pane_leaf_preservation_all_quadrants() {
        for quadrant in [
            DragQuadrant::Left,
            DragQuadrant::Right,
            DragQuadrant::Top,
            DragQuadrant::Bottom,
        ] {
            let a = pid();
            let mut model = PanedModel::with_root(a);
            let b = model.split(a, SplitDirection::Horizontal).unwrap();
            let c = model.split(b, SplitDirection::Vertical).unwrap();
            let d = model.split(a, SplitDirection::Vertical).unwrap();

            let leaves_before: std::collections::HashSet<_> = model.leaves().into_iter().collect();

            assert!(model.move_pane(d, c, quadrant));

            let leaves_after: std::collections::HashSet<_> = model.leaves().into_iter().collect();
            assert_eq!(
                leaves_before, leaves_after,
                "leaf preservation failed for {quadrant:?}"
            );
            assert_eq!(model.pane_count(), 4);
            assert_eq!(
                model.focused(),
                d,
                "focus should follow source for {quadrant:?}"
            );
        }
    }

    /// Builds various tree shapes, moves every pair in every quadrant,
    /// and asserts structural invariants hold for each.
    #[test]
    fn move_pane_exhaustive_invariants() {
        let quadrants = [
            DragQuadrant::Left,
            DragQuadrant::Right,
            DragQuadrant::Top,
            DragQuadrant::Bottom,
        ];

        // Shape 1: linear chain — H(A, H(B, H(C, D)))
        let a = pid();
        let mut base = PanedModel::with_root(a);
        let b = base.split(a, SplitDirection::Horizontal).unwrap();
        let c = base.split(b, SplitDirection::Horizontal).unwrap();
        let _d = base.split(c, SplitDirection::Horizontal).unwrap();

        let base_leaves: std::collections::HashSet<_> = base.leaves().into_iter().collect();
        let all_ids: Vec<PaneId> = base.leaves();

        for &src in &all_ids {
            for &tgt in &all_ids {
                if src == tgt {
                    continue;
                }
                for &q in &quadrants {
                    let mut model = base.clone();
                    assert!(
                        model.move_pane(src, tgt, q),
                        "move({src},{tgt},{q:?}) failed"
                    );

                    let after: std::collections::HashSet<_> = model.leaves().into_iter().collect();
                    assert_eq!(
                        base_leaves, after,
                        "leaf preservation failed for move({src},{tgt},{q:?})"
                    );
                    assert_eq!(model.pane_count(), 4);
                    assert_eq!(
                        model.focused(),
                        src,
                        "focus should follow source for move({src},{tgt},{q:?})"
                    );
                }
            }
        }

        // Shape 2: 2x2 grid — H(V(A,B), V(C,D))
        let a2 = pid();
        let mut grid = PanedModel::with_root(a2);
        let c2 = grid.split(a2, SplitDirection::Horizontal).unwrap();
        let _b2 = grid.split(a2, SplitDirection::Vertical).unwrap();
        let _d2 = grid.split(c2, SplitDirection::Vertical).unwrap();

        let grid_leaves: std::collections::HashSet<_> = grid.leaves().into_iter().collect();
        let grid_ids: Vec<PaneId> = grid.leaves();

        for &src in &grid_ids {
            for &tgt in &grid_ids {
                if src == tgt {
                    continue;
                }
                for &q in &quadrants {
                    let mut model = grid.clone();
                    assert!(model.move_pane(src, tgt, q));

                    let after: std::collections::HashSet<_> = model.leaves().into_iter().collect();
                    assert_eq!(grid_leaves, after);
                    assert_eq!(model.pane_count(), 4);
                    assert_eq!(model.focused(), src);
                }
            }
        }
    }

    fn leaf_with(id: PaneId, profile: &str, hue: f32) -> TerminalLeaf {
        TerminalLeaf {
            id,
            profile: Some(profile.to_string()),
            context: Some(tag(hue)),
        }
    }

    #[test]
    fn insert_leaf_preserves_attributes_normalizes_profile_and_focuses() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = pid();
        model
            .insert_leaf(
                leaf_with(b, "  dev ", 25.0),
                a,
                SplitDirection::Horizontal,
                false,
            )
            .expect("insert");
        assert_eq!(model.pane_count(), 2);
        assert_eq!(model.focused(), b, "focus moves to the inserted leaf");
        let stored = model.find_leaf(b).unwrap();
        assert_eq!(stored.profile.as_deref(), Some("dev"), "trimmed on entry");
        assert_eq!(stored.context, Some(tag(25.0)));
        match model.root() {
            PaneNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                assert_eq!(*direction, SplitDirection::Horizontal);
                assert!(matches!(first.as_ref(), PaneNode::Terminal(l) if l.id == a));
                assert!(matches!(second.as_ref(), PaneNode::Terminal(l) if l.id == b));
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn insert_leaf_first_places_the_leaf_before_the_target() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = pid();
        model
            .insert_leaf(TerminalLeaf::new(b), a, SplitDirection::Vertical, true)
            .expect("insert");
        match model.root() {
            PaneNode::Split { first, second, .. } => {
                assert!(matches!(first.as_ref(), PaneNode::Terminal(l) if l.id == b));
                assert!(matches!(second.as_ref(), PaneNode::Terminal(l) if l.id == a));
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn insert_leaf_refuses_nil_duplicate_and_absent_target_handing_the_leaf_back() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();

        let nil = TerminalLeaf::new(PaneId::nil());
        let back = model
            .insert_leaf(nil, a, SplitDirection::Horizontal, false)
            .expect_err("nil id refused");
        assert!(back.id.is_nil(), "the leaf comes back");
        assert!(model.structurally_eq(&before));

        let dup = leaf_with(a, "  dev  ", 25.0);
        let back = model
            .insert_leaf(dup.clone(), a, SplitDirection::Horizontal, false)
            .expect_err("duplicate id refused");
        assert_eq!(
            back, dup,
            "the leaf comes back byte-identical: no normalization on refusal"
        );
        assert!(model.structurally_eq(&before));

        let fresh = TerminalLeaf::new(pid());
        let back = model
            .insert_leaf(fresh.clone(), pid(), SplitDirection::Horizontal, false)
            .expect_err("absent target refused");
        assert_eq!(back, fresh);
        assert!(model.structurally_eq(&before));
    }

    #[test]
    fn insert_leaf_agrees_with_insert_subtree() {
        for direction in [SplitDirection::Horizontal, SplitDirection::Vertical] {
            for first in [true, false] {
                let a = pid();
                let newcomer = pid();
                let mut via_leaf = PanedModel::with_root(a);
                via_leaf
                    .insert_leaf(TerminalLeaf::new(newcomer), a, direction, first)
                    .expect("leaf insert");
                let mut via_subtree = PanedModel::with_root(a);
                via_subtree
                    .insert_subtree(
                        PaneNode::Terminal(TerminalLeaf::new(newcomer)),
                        a,
                        direction,
                        first,
                    )
                    .expect("subtree insert");
                assert!(
                    via_leaf.structurally_eq(&via_subtree),
                    "{direction:?} first={first}"
                );
            }
        }
    }

    #[test]
    fn insert_subtree_normalizes_every_incoming_profile() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let (x, y) = (pid(), pid());
        let subtree = PaneNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(PaneNode::Terminal(leaf_with(x, "  padded ", 25.0))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::with_profile(y, None))),
        };
        let mut blank = subtree.clone();
        if let PaneNode::Split { second, .. } = &mut blank {
            if let PaneNode::Terminal(l) = second.as_mut() {
                l.profile = Some("   ".to_string());
            }
        }
        model
            .insert_subtree(blank, a, SplitDirection::Horizontal, false)
            .expect("graft");
        assert_eq!(
            model.find_leaf(x).unwrap().profile.as_deref(),
            Some("padded")
        );
        assert_eq!(
            model.find_leaf(x).unwrap().context,
            Some(tag(25.0)),
            "context untouched"
        );
        assert_eq!(model.find_leaf(y).unwrap().profile, None, "blank → None");
    }

    #[test]
    fn can_insert_subtree_rejects_a_nil_pane_id() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();
        let subtree = PaneNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(PaneId::nil()))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(pid()))),
        };
        assert!(!model.can_insert_subtree(&subtree, a));
        assert!(model
            .insert_subtree(subtree, a, SplitDirection::Horizontal, false)
            .is_err());
        assert!(model.structurally_eq(&before));
    }

    /// Simulates detach-to-new-window: close pane from source model,
    /// create a fresh model with `with_root(pane_id)` as the new tab.
    #[test]
    fn detach_to_new_window_model_round_trip() {
        let a = pid();
        let mut src = PanedModel::with_root(a);
        let b = src.split(a, SplitDirection::Horizontal).unwrap();

        // Detach b from source.
        src.close(b);
        assert_eq!(src.pane_count(), 1);
        assert!(!src.leaves().contains(&b));

        // Create new tab with b as root.
        let dst = PanedModel::with_root(b);
        assert_eq!(dst.pane_count(), 1);
        assert_eq!(dst.focused(), b);
        assert!(dst.leaves().contains(&b));
    }

    /// Simulates detach-to-new-window for the last pane: the source model
    /// retains its root (model always has a root), but the widget registry
    /// becomes empty.
    #[test]
    fn detach_last_pane_model_still_has_root() {
        let a = pid();
        let model = PanedModel::with_root(a);

        // Can't close the last pane via model — model always has a root.
        // The tab layer checks terminals.borrow().is_empty() instead.
        assert_eq!(model.pane_count(), 1);
        assert!(model.find(a).is_some());
    }

    /// `pane_count()` cannot answer "does this tab still hold panes?" —
    /// the model always has a root. Anything asking that must consult the
    /// GTK-layer terminal registry instead. This pins the trap.
    #[test]
    fn pane_count_still_reports_one_for_an_emptied_model() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();

        model.close(b);
        assert_eq!(model.pane_count(), 1);

        // Closing the last one is refused, so the count can never reach zero.
        assert!(model.close(a).is_none());
        assert_eq!(
            model.pane_count(),
            1,
            "pane_count never reaches 0; emptiness lives in the registry"
        );
    }

    #[test]
    fn move_pane_adjacency_correctness() {
        // After moving source to target's Left, source must be the first child
        // and target the second child of a horizontal split.
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let c = model.split(b, SplitDirection::Vertical).unwrap();

        model.move_pane(a, c, DragQuadrant::Left);

        // Find the split that contains both a and c.
        fn find_pair(
            node: &PaneNode,
            x: PaneId,
            y: PaneId,
        ) -> Option<(SplitDirection, PaneId, PaneId)> {
            match node {
                PaneNode::Split {
                    direction,
                    first,
                    second,
                    ..
                } => {
                    if let (PaneNode::Terminal(lf), PaneNode::Terminal(ls)) =
                        (first.as_ref(), second.as_ref())
                    {
                        if (lf.id == x && ls.id == y) || (lf.id == y && ls.id == x) {
                            return Some((*direction, lf.id, ls.id));
                        }
                    }
                    find_pair(first, x, y).or_else(|| find_pair(second, x, y))
                }
                _ => None,
            }
        }

        let (dir, first_id, _second_id) =
            find_pair(model.root(), a, c).expect("a and c should be siblings after move");
        assert_eq!(dir, SplitDirection::Horizontal);
        assert_eq!(
            first_id, a,
            "source (a) should be first child for Left quadrant"
        );
    }

    #[test]
    fn pane_node_accessors_walk_left_to_right() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let c = model.split(b, SplitDirection::Vertical).unwrap();

        let root = model.root();
        assert_eq!(root.leaves(), vec![a, b, c]);
        assert_eq!(root.leaf_count(), 3);
        assert_eq!(root.first_leaf(), a);
    }

    #[test]
    fn pane_node_accessors_on_a_lone_terminal() {
        let a = pid();
        let node = PaneNode::Terminal(TerminalLeaf::new(a));
        assert_eq!(node.leaves(), vec![a]);
        assert_eq!(node.leaf_count(), 1);
        assert_eq!(node.first_leaf(), a);
    }

    /// `PartialEq` over an `f64` ratio is neither reflexive (`NaN != NaN`) nor
    /// bit identity (`0.0 == -0.0`), so it cannot express "unchanged" in an
    /// assertion. `structurally_eq` compares ratios by bit pattern.
    #[test]
    fn structurally_eq_is_reflexive_even_for_nan_ratios() {
        let a = pid();
        let b = pid();
        let nan_tree = PaneNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: f64::NAN,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(a))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(b))),
        };

        assert!(nan_tree != nan_tree, "PartialEq is not reflexive here");
        assert!(
            nan_tree.structurally_eq(&nan_tree),
            "structurally_eq must be reflexive"
        );
    }

    #[test]
    fn structurally_eq_separates_negative_zero() {
        let a = pid();
        let b = pid();
        let mk = |ratio| PaneNode::Split {
            direction: SplitDirection::Vertical,
            ratio,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(a))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(b))),
        };

        assert_eq!(mk(0.0), mk(-0.0), "PartialEq conflates the zeroes");
        assert!(
            !mk(0.0).structurally_eq(&mk(-0.0)),
            "structurally_eq must not"
        );
    }

    #[test]
    fn structurally_eq_detects_shape_and_direction_changes() {
        let a = pid();
        let b = pid();
        let mk = |direction| PaneNode::Split {
            direction,
            ratio: 0.5,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(a))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(b))),
        };

        assert!(mk(SplitDirection::Horizontal).structurally_eq(&mk(SplitDirection::Horizontal)));
        assert!(!mk(SplitDirection::Horizontal).structurally_eq(&mk(SplitDirection::Vertical)));
        assert!(!mk(SplitDirection::Horizontal)
            .structurally_eq(&PaneNode::Terminal(TerminalLeaf::new(a))));
    }

    /// Builds `V(x, y)` at the given ratio — a two-pane subtree to graft.
    fn two_pane_subtree(ratio: f64) -> (PaneNode, PaneId, PaneId) {
        let x = pid();
        let y = pid();
        let node = PaneNode::Split {
            direction: SplitDirection::Vertical,
            ratio,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(x))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(y))),
        };
        (node, x, y)
    }

    #[test]
    fn insert_subtree_grafts_and_preserves_inner_ratio() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let (subtree, x, _y) = two_pane_subtree(0.3);
        let expected = subtree.clone();

        assert!(model
            .insert_subtree(subtree, b, SplitDirection::Horizontal, false)
            .is_ok());

        assert_eq!(model.pane_count(), 4);
        assert_eq!(
            model.focused(),
            x,
            "focus lands on the subtree's first leaf"
        );

        // The subtree must appear verbatim as the second child of a new split.
        fn find_graft(node: &PaneNode, needle: &PaneNode) -> bool {
            match node {
                PaneNode::Split {
                    first,
                    second,
                    ratio,
                    ..
                } => {
                    if second.structurally_eq(needle) {
                        assert!((ratio - 0.5).abs() < f64::EPSILON, "new split is 0.5");
                        return true;
                    }
                    find_graft(first, needle) || find_graft(second, needle)
                }
                _ => false,
            }
        }
        assert!(
            find_graft(model.root(), &expected),
            "subtree grafted verbatim"
        );
    }

    #[test]
    fn insert_subtree_honours_subtree_first() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let (subtree, x, _y) = two_pane_subtree(0.5);

        assert!(model
            .insert_subtree(subtree, a, SplitDirection::Vertical, true)
            .is_ok());

        match model.root() {
            PaneNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                assert_eq!(*direction, SplitDirection::Vertical);
                assert_eq!(first.first_leaf(), x, "subtree is the first child");
                assert!(
                    matches!(second.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == a)
                );
            }
            _ => panic!("expected a split at the root"),
        }
    }

    #[test]
    fn insert_subtree_rejects_missing_target() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();
        let (subtree, _x, _y) = two_pane_subtree(0.5);

        let err = model
            .insert_subtree(subtree, pid(), SplitDirection::Horizontal, false)
            .expect_err("missing target must be rejected");

        assert_eq!(err.leaf_count(), 2, "the subtree comes back intact");
        assert!(model.root().structurally_eq(before.root()));
    }

    #[test]
    fn insert_subtree_rejects_overlapping_ids() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();

        let overlapping = PaneNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(a))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(pid()))),
        };

        let err = model
            .insert_subtree(overlapping, a, SplitDirection::Horizontal, false)
            .expect_err("a shared pane ID must be rejected");

        assert_eq!(err.leaf_count(), 2);
        assert!(model.root().structurally_eq(before.root()));
    }

    #[test]
    fn insert_subtree_rejects_internal_duplicates() {
        let a = pid();
        let dup = pid();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();

        let doubled = PaneNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(dup))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(dup))),
        };

        assert!(model
            .insert_subtree(doubled, a, SplitDirection::Horizontal, false)
            .is_err());
        assert!(model.root().structurally_eq(before.root()));
    }

    #[test]
    fn insert_subtree_rejects_unusable_ratios() {
        let a = pid();
        for bad in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.0,
            1.0,
            0.005,
            0.995,
            -0.5,
            1.5,
        ] {
            let mut model = PanedModel::with_root(a);
            let before = model.clone();
            let (subtree, _x, _y) = two_pane_subtree(bad);

            assert!(
                model
                    .insert_subtree(subtree, a, SplitDirection::Horizontal, false)
                    .is_err(),
                "ratio {bad} must be refused at the boundary"
            );
            assert!(model.root().structurally_eq(before.root()));
        }
    }

    #[test]
    fn insert_subtree_accepts_clamp_boundaries() {
        let a = pid();
        for ok in [MIN_RATIO, 0.5, MAX_RATIO] {
            let mut model = PanedModel::with_root(a);
            let (subtree, _x, _y) = two_pane_subtree(ok);
            assert!(
                model
                    .insert_subtree(subtree, a, SplitDirection::Horizontal, false)
                    .is_ok(),
                "ratio {ok} is inside the clamp and must be accepted"
            );
        }
    }

    #[test]
    fn can_insert_subtree_agrees_with_insert_subtree() {
        let a = pid();
        let model = PanedModel::with_root(a);

        let (good, _x, _y) = two_pane_subtree(0.5);
        assert!(model.can_insert_subtree(&good, a));
        assert!(!model.can_insert_subtree(&good, pid()));

        let (bad, _x, _y) = two_pane_subtree(f64::NAN);
        assert!(!model.can_insert_subtree(&bad, a));
    }

    /// Builds every distinct 3-leaf tree shape, in both split directions.
    ///
    /// Three leaves give two shapes — left- and right-leaning — which is
    /// enough to exercise grafting at a root, at an interior position, and
    /// into both children. Crossed with two directions on each of two splits
    /// this yields 8 trees per side.
    fn shape_family() -> Vec<PanedModel> {
        let mut out = Vec::new();
        for outer in [SplitDirection::Horizontal, SplitDirection::Vertical] {
            for inner in [SplitDirection::Horizontal, SplitDirection::Vertical] {
                // Right-leaning: outer(A, inner(B, C))
                let a = pid();
                let mut right = PanedModel::with_root(a);
                let b = right.split(a, outer).unwrap();
                let _c = right.split(b, inner).unwrap();
                out.push(right);

                // Left-leaning: outer(inner(A, B), C)
                let a = pid();
                let mut left = PanedModel::with_root(a);
                let _c = left.split(a, outer).unwrap();
                let _b = left.split(a, inner).unwrap();
                out.push(left);
            }
        }
        out
    }

    #[test]
    fn graft_conserves_leaves_across_the_shape_family() {
        let quadrants = [
            DragQuadrant::Left,
            DragQuadrant::Right,
            DragQuadrant::Top,
            DragQuadrant::Bottom,
        ];

        for donor in shape_family() {
            for base in shape_family() {
                let subtree = donor.root().clone();
                let incoming: std::collections::HashSet<_> = subtree.leaves().into_iter().collect();

                for target in base.leaves() {
                    for q in quadrants {
                        let mut model = base.clone();
                        let existing: std::collections::HashSet<_> =
                            model.leaves().into_iter().collect();

                        model
                            .insert_subtree(
                                subtree.clone(),
                                target,
                                q.split_direction(),
                                q.is_first(),
                            )
                            .expect("disjoint graft must succeed");

                        let after: std::collections::HashSet<_> =
                            model.leaves().into_iter().collect();

                        assert_eq!(
                            after,
                            existing.union(&incoming).copied().collect(),
                            "leaf set must be exactly the union for {q:?}"
                        );
                        assert_eq!(
                            model.leaves().len(),
                            after.len(),
                            "no duplicate leaves for {q:?}"
                        );
                        assert_eq!(model.pane_count(), 6);
                    }
                }
            }
        }
    }

    #[test]
    fn graft_preserves_subtree_shape_across_the_shape_family() {
        for donor in shape_family() {
            let subtree = donor.root().clone();
            for base in shape_family() {
                for target in base.leaves() {
                    let mut model = base.clone();
                    model
                        .insert_subtree(subtree.clone(), target, SplitDirection::Horizontal, false)
                        .expect("graft must succeed");

                    fn contains(node: &PaneNode, needle: &PaneNode) -> bool {
                        if node.structurally_eq(needle) {
                            return true;
                        }
                        match node {
                            PaneNode::Split { first, second, .. } => {
                                contains(first, needle) || contains(second, needle)
                            }
                            _ => false,
                        }
                    }
                    assert!(
                        contains(model.root(), &subtree),
                        "the grafted subtree must survive verbatim"
                    );
                }
            }
        }
    }

    #[test]
    fn graft_never_nests_the_target_inside_the_subtree() {
        for donor in shape_family() {
            let subtree = donor.root().clone();
            for base in shape_family() {
                for target in base.leaves() {
                    let mut model = base.clone();
                    model
                        .insert_subtree(subtree.clone(), target, SplitDirection::Vertical, true)
                        .expect("graft must succeed");

                    let occurrences = model.leaves().iter().filter(|&&id| id == target).count();
                    assert_eq!(occurrences, 1, "the target appears exactly once");
                    assert!(
                        !subtree.leaves().contains(&target),
                        "disjointness makes self-nesting impossible"
                    );
                }
            }
        }
    }

    #[test]
    fn graft_rejection_leaves_the_model_structurally_identical() {
        for base in shape_family() {
            let leaves = base.leaves();
            // Reuse one of the model's own IDs to force a disjointness failure.
            let colliding = PaneNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(PaneNode::Terminal(TerminalLeaf::new(leaves[0]))),
                second: Box::new(PaneNode::Terminal(TerminalLeaf::new(pid()))),
            };

            let mut model = base.clone();
            let returned = model
                .insert_subtree(colliding, leaves[1], SplitDirection::Horizontal, false)
                .expect_err("a colliding graft must be refused");

            assert_eq!(returned.leaf_count(), 2, "the subtree comes back intact");
            assert!(
                model.root().structurally_eq(base.root()),
                "a refused graft must change nothing"
            );
            assert_eq!(model.focused(), base.focused());
        }
    }

    /// Detaching every pane of one model and grafting into another must
    /// conserve the union of both leaf sets — the cross-tab invariant.
    #[test]
    fn detach_then_graft_round_trip_conserves_every_pane() {
        for donor in shape_family() {
            for base in shape_family() {
                let before: std::collections::HashSet<_> =
                    donor.leaves().into_iter().chain(base.leaves()).collect();

                let subtree = donor.root().clone();
                let target = base.leaves()[0];
                let mut model = base.clone();
                model
                    .insert_subtree(subtree, target, SplitDirection::Horizontal, false)
                    .expect("graft must succeed");

                let after: std::collections::HashSet<_> = model.leaves().into_iter().collect();
                assert_eq!(before, after, "no pane lost or duplicated");
            }
        }
    }

    #[test]
    fn set_profile_updates_the_matching_leaf() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert!(model.set_profile(id1, Some("server".to_string())));
        assert_eq!(
            model.find_leaf(id1).unwrap().profile.as_deref(),
            Some("server")
        );
        assert_eq!(model.find_leaf(id2).unwrap().profile, None);
    }

    #[test]
    fn set_profile_clears_with_none() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);

        model.set_profile(id1, Some("dev".to_string()));
        assert!(model.set_profile(id1, None));
        assert_eq!(model.find_leaf(id1).unwrap().profile, None);
    }

    #[test]
    fn set_profile_missing_target_returns_false() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);

        assert!(!model.set_profile(pid(), Some("dev".to_string())));
    }

    #[test]
    fn find_leaf_returns_leaf_data() {
        let id1 = pid();
        let mut model = PanedModel::with_root(id1);
        model.set_profile(id1, Some("server".to_string()));

        let leaf = model.find_leaf(id1).unwrap();
        assert_eq!(leaf.id, id1);
        assert_eq!(leaf.profile.as_deref(), Some("server"));
    }

    #[test]
    fn find_leaf_returns_none_for_missing_id() {
        let model = PanedModel::with_root(pid());
        assert!(model.find_leaf(pid()).is_none());
    }

    #[test]
    fn structurally_eq_detects_profile_only_difference() {
        let id = pid();
        let mut a = PanedModel::with_root(id);
        let mut b = PanedModel::with_root(id);

        assert!(a.root().structurally_eq(b.root()));

        b.set_profile(id, Some("server".to_string()));
        assert!(
            !a.root().structurally_eq(b.root()),
            "profile difference must be detected"
        );

        a.set_profile(id, Some("server".to_string()));
        assert!(
            a.root().structurally_eq(b.root()),
            "same profile must be equal"
        );
    }

    #[test]
    fn top_edge_single_terminal() {
        let a = pid();
        let model = PanedModel::with_root(a);
        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].pane_id, a);
        assert!((edges[0].start - 0.0).abs() < f64::EPSILON);
        assert!((edges[0].end - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn top_edge_horizontal_split() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = model
            .split_with_id(a, SplitDirection::Horizontal, pid(), None, false)
            .unwrap();
        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].pane_id, a);
        assert!((edges[0].start - 0.0).abs() < f64::EPSILON);
        assert!((edges[0].end - 0.5).abs() < f64::EPSILON);
        assert_eq!(edges[1].pane_id, b);
        assert!((edges[1].start - 0.5).abs() < f64::EPSILON);
        assert!((edges[1].end - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn top_edge_vertical_split_only_first() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let _b = model
            .split_with_id(a, SplitDirection::Vertical, pid(), None, false)
            .unwrap();
        // Vertical split: a is the top child, b is the bottom.
        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].pane_id, a);
        assert!((edges[0].start - 0.0).abs() < f64::EPSILON);
        assert!((edges[0].end - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn top_edge_h_of_v_and_terminal() {
        // H(V(a, b), c) at default ratio 0.5
        // Top edge = [a at 0.0..0.5, c at 0.5..1.0]
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let c = pid();
        model
            .split_with_id(a, SplitDirection::Horizontal, c, None, false)
            .unwrap();
        let b = pid();
        // Split 'a' vertically — a becomes top, b becomes bottom
        model
            .split_with_id(a, SplitDirection::Vertical, b, None, false)
            .unwrap();
        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].pane_id, a);
        assert!((edges[0].start - 0.0).abs() < f64::EPSILON);
        assert!((edges[0].end - 0.5).abs() < f64::EPSILON);
        assert_eq!(edges[1].pane_id, c);
        assert!((edges[1].start - 0.5).abs() < f64::EPSILON);
        assert!((edges[1].end - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn top_edge_deep_nested_h_h() {
        // H(H(a, b), H(c, d)) at ratios 0.6 / 0.5 / 0.5
        // left spans [0.0, 0.6], right spans [0.6, 1.0]
        // left-H at 0.5: a=[0.0, 0.3], b=[0.3, 0.6]
        // right-H at 0.5: c=[0.6, 0.8], d=[0.8, 1.0]
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let right = pid();
        model
            .split_with_id(a, SplitDirection::Horizontal, right, None, false)
            .unwrap();
        // Resize root split to 0.6
        model.resize(a, 0.6);
        // Split 'a' horizontally -> a (left-left), b (left-right)
        let b = pid();
        model
            .split_with_id(a, SplitDirection::Horizontal, b, None, false)
            .unwrap();
        // Split 'right' horizontally -> right (right-left=c), d (right-right)
        let d = pid();
        model
            .split_with_id(right, SplitDirection::Horizontal, d, None, false)
            .unwrap();

        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 4);

        assert_eq!(edges[0].pane_id, a);
        assert!((edges[0].start - 0.0).abs() < 1e-10);
        assert!((edges[0].end - 0.3).abs() < 1e-10);

        assert_eq!(edges[1].pane_id, b);
        assert!((edges[1].start - 0.3).abs() < 1e-10);
        assert!((edges[1].end - 0.6).abs() < 1e-10);

        assert_eq!(edges[2].pane_id, right);
        assert!((edges[2].start - 0.6).abs() < 1e-10);
        assert!((edges[2].end - 0.8).abs() < 1e-10);

        assert_eq!(edges[3].pane_id, d);
        assert!((edges[3].start - 0.8).abs() < 1e-10);
        assert!((edges[3].end - 1.0).abs() < 1e-10);
    }

    #[test]
    fn top_edge_extreme_ratios() {
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let b = pid();
        model
            .split_with_id(a, SplitDirection::Horizontal, b, None, false)
            .unwrap();
        model.resize(a, 0.1);
        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 2);
        assert!((edges[0].end - 0.1).abs() < f64::EPSILON);
        assert!((edges[1].start - 0.1).abs() < f64::EPSILON);
    }

    #[test]
    fn top_edge_v_of_h_and_terminal() {
        // V(H(a, b), c) — vertical root split, top child is a horizontal split.
        // Top edge = [a at 0.0..0.5, b at 0.5..1.0] (c is below, invisible).
        let a = pid();
        let mut model = PanedModel::with_root(a);
        let c = pid();
        model
            .split_with_id(a, SplitDirection::Vertical, c, None, false)
            .unwrap();
        let b = pid();
        model
            .split_with_id(a, SplitDirection::Horizontal, b, None, false)
            .unwrap();
        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].pane_id, a);
        assert!((edges[0].start - 0.0).abs() < f64::EPSILON);
        assert!((edges[0].end - 0.5).abs() < f64::EPSILON);
        assert_eq!(edges[1].pane_id, b);
        assert!((edges[1].start - 0.5).abs() < f64::EPSILON);
        assert!((edges[1].end - 1.0).abs() < f64::EPSILON);
    }
}
