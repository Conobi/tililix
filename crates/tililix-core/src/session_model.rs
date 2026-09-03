//! Binary tree model for tiling terminal session layouts.

use crate::types::{Direction, DragQuadrant, PaneId, SplitDirection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Leaf data for a terminal pane.
///
/// Wrapping in a struct avoids rippling the `profile` field through
/// every `PaneNode::Terminal` match arm — existing code destructures
/// `Terminal(leaf)` and accesses `leaf.id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TerminalLeaf {
    /// The pane's unique identifier.
    pub id: PaneId,
    /// Assigned profile name. None = use default_profile from config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl TerminalLeaf {
    /// Creates a new leaf with the given id and no profile override.
    pub fn new(id: PaneId) -> Self {
        Self { id, profile: None }
    }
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
    /// Returns this node's leaf pane IDs in depth-first left-to-right order.
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut result = Vec::new();
        collect_leaves(self, &mut result);
        result
    }

    /// Returns the number of terminal panes in this node.
    pub fn leaf_count(&self) -> usize {
        count_leaves(self)
    }

    /// Returns the first leaf ID in depth-first left-to-right order.
    pub fn first_leaf(&self) -> PaneId {
        first_leaf(self)
    }

    /// Compares two trees structurally, comparing ratios by bit pattern.
    ///
    /// [`PartialEq`] is derived over an `f64` ratio, so it is neither
    /// reflexive (`NaN != NaN`) nor bit identity (`0.0 == -0.0`). Neither
    /// property is acceptable in an assertion that means "this did not
    /// change", so tests use this instead.
    pub fn structurally_eq(&self, other: &PaneNode) -> bool {
        match (self, other) {
            (PaneNode::Terminal(a), PaneNode::Terminal(b)) => {
                a.id == b.id && a.profile == b.profile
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

/// Binary tree model for a tiling terminal session layout.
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
        let id = Uuid::new_v4();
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

    /// Creates a new model with a single terminal pane and an explicit profile.
    ///
    /// When `profile` is `Some`, the root leaf is tagged with that profile name
    /// so the reconciler spawns its shell under the named profile instead of the
    /// global default.
    pub fn with_root_and_profile(id: PaneId, profile: Option<String>) -> Self {
        Self {
            root: PaneNode::Terminal(TerminalLeaf { id, profile }),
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
        let new_id = Uuid::new_v4();
        if split_node(&mut self.root, target, direction, new_id, None) {
            self.focused = new_id;
            Some(new_id)
        } else {
            None
        }
    }

    /// Splits the target pane using a caller-supplied id for the new leaf.
    ///
    /// Identical to [`Self::split`] except the new pane's id is injected rather
    /// than minted internally, so a `Workspace` operation can route every pane
    /// id through its [`crate::ids::IdSource`]. The original terminal becomes
    /// the `first` child, the new one the `second`; ratio 0.5; focus moves to
    /// the new pane.
    ///
    /// When `profile` is `Some`, the new leaf is tagged with that profile name
    /// instead of inheriting the parent's profile. When `None`, the parent's
    /// profile is inherited as before.
    ///
    /// Returns the new id, or `None` if the target was not found.
    pub fn split_with_id(
        &mut self,
        target: PaneId,
        direction: SplitDirection,
        new_id: PaneId,
        profile: Option<String>,
    ) -> Option<PaneId> {
        if split_node(&mut self.root, target, direction, new_id, profile) {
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
    /// child), clamped to [0.1, 0.9]. Returns false if the target is not found
    /// or has no parent split.
    pub fn resize(&mut self, target: PaneId, ratio: f64) -> bool {
        resize_parent(&mut self.root, target, ratio)
    }

    /// Resizes toward the given direction by adjusting the nearest matching
    /// ancestor split's ratio by `delta`.
    ///
    /// Returns false if no matching ancestor split exists or if the ratio
    /// is already at the clamp boundary.
    pub fn resize_toward(&mut self, target: PaneId, dir: Direction, delta: f64) -> bool {
        resize_toward_in(&mut self.root, target, dir, delta)
    }

    /// Swaps two pane positions by exchanging their IDs in the tree.
    ///
    /// Returns false if either ID is not found. `swap(a, a)` is a no-op
    /// and returns true.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> bool {
        if a == b {
            return self.find(a).is_some();
        }
        if self.find(a).is_none() || self.find(b).is_none() {
            return false;
        }
        swap_ids(&mut self.root, a, b);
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

    /// Returns the leaf data for the given pane, if it exists.
    pub fn find_leaf(&self, id: PaneId) -> Option<&TerminalLeaf> {
        find_leaf_in(&self.root, id)
    }

    /// Sets (or clears) the profile override on the given pane.
    ///
    /// Returns `true` if the pane was found and updated, `false` otherwise.
    pub fn set_profile(&mut self, pane_id: PaneId, profile: Option<String>) -> bool {
        set_profile_in(&mut self.root, pane_id, profile)
    }

    /// Renames every leaf's profile reference from `old` to `new`.
    ///
    /// Used when a profile is renamed in the profile manager: every pane in
    /// this tree that overrides its profile to `old` is updated to point at
    /// `new` instead. Returns the number of leaves updated.
    pub fn rename_profile(&mut self, old: &str, new: &str) -> usize {
        rename_profile_in(&mut self.root, old, new)
    }

    /// Inserts an existing pane ID next to a target, creating a split.
    ///
    /// Unlike `split()` which generates a new UUID, this accepts an
    /// externally-owned pane ID. Used for cross-session pane transfer.
    /// The GTK layer decomposes DragQuadrant into direction + pane_first
    /// before calling.
    ///
    /// A thin wrapper over [`Self::insert_subtree`] with a single-terminal
    /// tree: the two agree on every observable, focus included.
    pub fn insert_pane(
        &mut self,
        pane_id: PaneId,
        target: PaneId,
        direction: SplitDirection,
        pane_first: bool,
    ) -> bool {
        self.insert_subtree(
            PaneNode::Terminal(TerminalLeaf::new(pane_id)),
            target,
            direction,
            pane_first,
        )
        .is_ok()
    }

    /// Returns whether [`Self::insert_subtree`] would accept this graft.
    ///
    /// Lets a caller check before performing the destructive work of emptying
    /// the source session, so a refusal costs nothing.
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
    /// Returns `Err(subtree)` — handing the tree back so the caller can put it
    /// somewhere rather than drop it — and leaves the model untouched when
    /// `target` is absent, when `subtree` shares a pane ID with this model,
    /// when `subtree` contains a duplicate ID of its own, or when any ratio
    /// inside it is not finite or falls outside `[0.1, 0.9]`.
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
    /// Detaches source from its current position (promoting its sibling),
    /// then inserts source adjacent to target in the direction specified
    /// by the quadrant. Focus follows the moved pane.
    ///
    /// Returns false if source == target, either ID is missing, or
    /// the model has fewer than 2 panes.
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

        // Step 1: Detach source (reuse close_node — promotes sibling).
        close_node(&mut self.root, source);

        // Step 2: Insert source next to target.
        let direction = quadrant.split_direction();
        let source_first = quadrant.is_first();
        insert_at_node(&mut self.root, target, direction, source, source_first);

        // Step 3: Focus follows the moved pane.
        self.focused = source;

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

/// Recursively renames every leaf's profile reference from `old` to `new`.
///
/// Returns the number of leaves updated.
fn rename_profile_in(node: &mut PaneNode, old: &str, new: &str) -> usize {
    match node {
        PaneNode::Terminal(leaf) => {
            if leaf.profile.as_deref() == Some(old) {
                leaf.profile = Some(new.to_string());
                1
            } else {
                0
            }
        }
        PaneNode::Split { first, second, .. } => {
            rename_profile_in(first, old, new) + rename_profile_in(second, old, new)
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

/// Recursively finds the target terminal and replaces it with a split.
fn split_node(
    node: &mut PaneNode,
    target: PaneId,
    direction: SplitDirection,
    new_id: PaneId,
    profile: Option<String>,
) -> bool {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == target => {
            // Use the explicit profile if provided, otherwise inherit from the
            // parent pane so a split inherits the focused pane's profile.
            let new_profile = profile.or_else(|| leaf.profile.clone());
            let old = std::mem::replace(node, PaneNode::Terminal(TerminalLeaf::new(Uuid::nil())));
            *node = PaneNode::Split {
                direction,
                ratio: 0.5,
                first: Box::new(old),
                second: Box::new(PaneNode::Terminal(TerminalLeaf {
                    id: new_id,
                    profile: new_profile,
                })),
            };
            true
        }
        PaneNode::Split { first, second, .. } => {
            split_node(first, target, direction, new_id, profile.clone())
                || split_node(second, target, direction, new_id, profile)
        }
        _ => false,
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
                *r = ratio.clamp(0.1, 0.9);
                true
            } else {
                resize_parent(first, target, ratio) || resize_parent(second, target, ratio)
            }
        }
    }
}

/// Recursively swaps all occurrences of `a` and `b` IDs in the tree.
fn swap_ids(node: &mut PaneNode, a: PaneId, b: PaneId) {
    match node {
        PaneNode::Terminal(leaf) => {
            if leaf.id == a {
                leaf.id = b;
            } else if leaf.id == b {
                leaf.id = a;
            }
        }
        PaneNode::Split { first, second, .. } => {
            swap_ids(first, a, b);
            swap_ids(second, a, b);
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
            let placeholder = PaneNode::Terminal(TerminalLeaf::new(Uuid::nil()));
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

/// Finds the target terminal and wraps it in a split with the inserted pane.
///
/// If `insert_first` is true, the inserted pane becomes the first child
/// and the target becomes the second child. Otherwise, reversed.
fn insert_at_node(
    node: &mut PaneNode,
    target: PaneId,
    direction: SplitDirection,
    insert_id: PaneId,
    insert_first: bool,
) -> bool {
    match node {
        PaneNode::Terminal(leaf) if leaf.id == target => {
            let target_node =
                std::mem::replace(node, PaneNode::Terminal(TerminalLeaf::new(Uuid::nil())));
            let insert_node = PaneNode::Terminal(TerminalLeaf::new(insert_id));
            let (first, second) = if insert_first {
                (insert_node, target_node)
            } else {
                (target_node, insert_node)
            };
            *node = PaneNode::Split {
                direction,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(second),
            };
            true
        }
        PaneNode::Split { first, second, .. } => {
            insert_at_node(first, target, direction, insert_id, insert_first)
                || insert_at_node(second, target, direction, insert_id, insert_first)
        }
        _ => false,
    }
}

/// Returns whether every split ratio in a tree is finite and inside the clamp.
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
                && *ratio >= 0.1
                && *ratio <= 0.9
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
                std::mem::replace(node, PaneNode::Terminal(TerminalLeaf::new(Uuid::nil())));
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

            let new_ratio = (*ratio + adjustment).clamp(0.1, 0.9);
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

    #[test]
    fn split_with_id_uses_the_given_id() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let b = Uuid::new_v4();
        let got = model
            .split_with_id(a, SplitDirection::Horizontal, b, None)
            .expect("split should succeed");
        assert_eq!(got, b, "returns exactly the id it was handed");
        assert_eq!(model.focused(), b, "focus moves to the new pane");
        assert_eq!(model.pane_count(), 2);
        assert!(model.leaves().contains(&b));
        assert!(model.leaves().contains(&a));
    }

    #[test]
    fn split_with_id_missing_target_returns_none_and_is_inert() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let before = model.leaves();
        assert!(model
            .split_with_id(
                Uuid::new_v4(),
                SplitDirection::Vertical,
                Uuid::new_v4(),
                None
            )
            .is_none());
        assert_eq!(model.leaves(), before, "a missed target changes nothing");
        assert_eq!(model.focused(), a);
    }

    #[test]
    fn paned_structurally_eq_detects_a_focus_move() {
        let a = Uuid::new_v4();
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
        let id = Uuid::new_v4();
        let model = PanedModel::with_root(id);
        assert_eq!(model.focused(), id);
        assert_eq!(model.leaves(), vec![id]);
    }

    #[test]
    fn rename_profile_updates_matching_leaves() {
        let mut model = PanedModel::with_root(Uuid::new_v4());
        let root_id = model.focused();
        model.set_profile(root_id, Some("old-name".to_string()));
        let new_pane = model.split(root_id, SplitDirection::Horizontal).unwrap();
        model.set_profile(new_pane, Some("old-name".to_string()));

        let count = model.rename_profile("old-name", "new-name");
        assert_eq!(count, 2);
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
        let mut model = PanedModel::with_root(Uuid::new_v4());
        let root_id = model.focused();
        model.set_profile(root_id, Some("other".to_string()));
        let count = model.rename_profile("old-name", "new-name");
        assert_eq!(count, 0);
        assert_eq!(
            model.find_leaf(root_id).unwrap().profile.as_deref(),
            Some("other")
        );
    }

    #[test]
    fn rename_profile_skips_none() {
        let mut model = PanedModel::with_root(Uuid::new_v4());
        let count = model.rename_profile("old-name", "new-name");
        assert_eq!(count, 0);
        assert!(model.find_leaf(model.focused()).unwrap().profile.is_none());
    }

    #[test]
    fn set_focus_validates() {
        let id = Uuid::new_v4();
        let mut model = PanedModel::with_root(id);

        let fake = Uuid::new_v4();
        assert!(!model.set_focus(fake));
        assert_eq!(model.focused(), id);

        assert!(model.set_focus(id));
        assert_eq!(model.focused(), id);
    }

    #[test]
    fn split_creates_two_panes() {
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let fake = Uuid::new_v4();

        assert!(model.split(fake, SplitDirection::Horizontal).is_none());
        assert_eq!(model.pane_count(), 1);
    }

    #[test]
    fn close_promotes_sibling() {
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert_eq!(model.focused(), id2);

        let result = model.close(id2);
        assert!(result.is_some());
        assert_eq!(model.focused(), id1);
    }

    #[test]
    fn close_last_pane_returns_none() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        assert!(model.close(id1).is_none());
        assert_eq!(model.pane_count(), 1);
        assert_eq!(model.focused(), id1);
    }

    #[test]
    fn close_deep_pane() {
        let id1 = Uuid::new_v4();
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
    fn swap_exchanges_positions() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        assert_eq!(model.leaves(), vec![id1, id2]);
        assert!(model.swap(id1, id2));
        assert_eq!(model.leaves(), vec![id2, id1]);
    }

    #[test]
    fn swap_nonexistent_returns_false() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let fake = Uuid::new_v4();

        assert!(!model.swap(id1, fake));
        assert_eq!(model.leaves(), vec![id1]);
    }

    #[test]
    fn swap_self_is_noop() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        let before = model.leaves();
        assert!(model.swap(id1, id1));
        assert_eq!(model.leaves(), before);
    }

    #[test]
    fn resize_clamps_ratio() {
        let id1 = Uuid::new_v4();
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
                assert!((ratio - 0.1).abs() < f64::EPSILON);
            }
            _ => panic!("expected split"),
        }

        assert!(model.resize(id1, 1.0));
        match model.root() {
            PaneNode::Split { ratio, .. } => {
                assert!((ratio - 0.9).abs() < f64::EPSILON);
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn resize_nonexistent_returns_false() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);

        assert!(!model.resize(id1, 0.5));

        let fake = Uuid::new_v4();
        assert!(!model.resize(fake, 0.5));
    }

    #[test]
    fn next_prev_wrap_around() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Horizontal).unwrap();
        let id3 = model.split(id2, SplitDirection::Vertical).unwrap();

        assert_eq!(model.next_pane(id1), Some(id2));
        assert_eq!(model.next_pane(id2), Some(id3));
        assert_eq!(model.next_pane(id3), Some(id1));

        assert_eq!(model.prev_pane(id1), Some(id3));
        assert_eq!(model.prev_pane(id3), Some(id2));
        assert_eq!(model.prev_pane(id2), Some(id1));

        let fake = Uuid::new_v4();
        assert_eq!(model.next_pane(fake), None);
        assert_eq!(model.prev_pane(fake), None);
    }

    #[test]
    fn serde_roundtrip() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        let json = serde_json::to_string(&model).expect("serialize should succeed");
        let restored: PanedModel = serde_json::from_str(&json).expect("deserialize should succeed");

        assert_eq!(model, restored);
    }

    #[test]
    fn serde_json_format() {
        let id1 = Uuid::new_v4();
        let model = PanedModel::with_root(id1);

        let json: serde_json::Value =
            serde_json::to_value(&model).expect("serialize should succeed");

        assert_eq!(json["root"]["type"], "terminal");
        assert_eq!(json["root"]["id"], id1.to_string());
        assert_eq!(json["focused"], id1.to_string());
    }

    #[test]
    fn last_leaf_returns_rightmost() {
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let id2 = model.split(id1, SplitDirection::Vertical).unwrap();

        assert_eq!(model.neighbor(id1, Direction::Down), Some(id2));
        assert_eq!(model.neighbor(id2, Direction::Up), Some(id1));
        assert_eq!(model.neighbor(id1, Direction::Up), None);
        assert_eq!(model.neighbor(id2, Direction::Down), None);
    }

    #[test]
    fn neighbor_nested_tree() {
        let id1 = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
        let model = PanedModel::with_root(id1);
        let fake = Uuid::new_v4();
        assert_eq!(model.neighbor(fake, Direction::Right), None);
    }

    #[test]
    fn neighbor_single_pane_returns_none() {
        let id1 = Uuid::new_v4();
        let model = PanedModel::with_root(id1);
        assert_eq!(model.neighbor(id1, Direction::Right), None);
        assert_eq!(model.neighbor(id1, Direction::Left), None);
        assert_eq!(model.neighbor(id1, Direction::Up), None);
        assert_eq!(model.neighbor(id1, Direction::Down), None);
    }

    #[test]
    fn complex_tree_operations() {
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        // Push ratio to maximum
        for _ in 0..20 {
            model.resize_toward(id1, Direction::Right, 0.05);
        }
        match model.root() {
            PaneNode::Split { ratio, .. } => assert!((ratio - 0.9).abs() < f64::EPSILON),
            _ => panic!("expected split"),
        }

        // Returns false when already at boundary
        assert!(!model.resize_toward(id1, Direction::Right, 0.05));
    }

    #[test]
    fn resize_toward_nested() {
        // H-split(V-split(A, B), C)
        let a = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        let _id2 = model.split(id1, SplitDirection::Horizontal).unwrap();

        // No vertical split exists
        assert!(!model.resize_toward(id1, Direction::Down, 0.05));
        assert!(!model.resize_toward(id1, Direction::Up, 0.05));
    }

    #[test]
    fn resize_toward_single_pane() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        assert!(!model.resize_toward(id1, Direction::Right, 0.05));
    }

    #[test]
    fn move_pane_basic_right() {
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let _b = model.split(a, SplitDirection::Horizontal).unwrap();

        let before = model.clone();
        assert!(!model.move_pane(a, a, DragQuadrant::Right));
        assert_eq!(model, before);
    }

    #[test]
    fn move_pane_single_pane_returns_false() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let fake = Uuid::new_v4();
        assert!(!model.move_pane(a, fake, DragQuadrant::Right));
    }

    #[test]
    fn move_pane_nonexistent_returns_false() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let _b = model.split(a, SplitDirection::Horizontal).unwrap();
        let fake = Uuid::new_v4();

        assert!(!model.move_pane(fake, a, DragQuadrant::Right));
        assert!(!model.move_pane(a, fake, DragQuadrant::Right));
    }

    #[test]
    fn move_pane_complex_tree() {
        let a = Uuid::new_v4();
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
            let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a2 = Uuid::new_v4();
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

    #[test]
    fn insert_pane_basic() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);

        let b = Uuid::new_v4();
        assert!(model.insert_pane(b, a, SplitDirection::Horizontal, false));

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
                    matches!(first.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == a)
                );
                assert!(
                    matches!(second.as_ref(), PaneNode::Terminal(TerminalLeaf { id, .. }) if *id == b)
                );
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn insert_pane_first() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);

        let b = Uuid::new_v4();
        assert!(model.insert_pane(b, a, SplitDirection::Vertical, true));

        assert_eq!(model.pane_count(), 2);
        assert_eq!(model.focused(), b);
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
    fn insert_pane_rejects_duplicate() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let b = Uuid::new_v4();
        model.insert_pane(b, a, SplitDirection::Horizontal, false);

        let before = model.clone();
        assert!(!model.insert_pane(a, b, SplitDirection::Horizontal, false));
        assert_eq!(model, before);
    }

    #[test]
    fn insert_pane_rejects_missing_target() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let b = Uuid::new_v4();
        let fake = Uuid::new_v4();

        let before = model.clone();
        assert!(!model.insert_pane(b, fake, SplitDirection::Horizontal, false));
        assert_eq!(model, before);
    }

    #[test]
    fn insert_pane_cross_model_transfer() {
        let a = Uuid::new_v4();
        let mut model_a = PanedModel::with_root(a);
        let b = model_a.split(a, SplitDirection::Horizontal).unwrap();
        let _c = model_a.split(b, SplitDirection::Vertical).unwrap();

        let x = Uuid::new_v4();
        let mut model_b = PanedModel::with_root(x);

        let all_before: std::collections::HashSet<_> = model_a
            .leaves()
            .into_iter()
            .chain(model_b.leaves())
            .collect();

        // Simulate cross-model transfer: detach b from A, insert into B.
        model_a.close(b);
        model_b.insert_pane(b, x, SplitDirection::Horizontal, false);

        let all_after: std::collections::HashSet<_> = model_a
            .leaves()
            .into_iter()
            .chain(model_b.leaves())
            .collect();

        assert_eq!(all_before, all_after, "no pane lost or duplicated");
        assert_eq!(model_a.pane_count(), 2);
        assert_eq!(model_b.pane_count(), 2);
        assert_eq!(model_b.focused(), b);
    }

    #[test]
    fn insert_pane_preserves_existing_leaves() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let b = model.split(a, SplitDirection::Horizontal).unwrap();
        let c = model.split(b, SplitDirection::Vertical).unwrap();

        let existing: std::collections::HashSet<_> = model.leaves().into_iter().collect();

        let d = Uuid::new_v4();
        model.insert_pane(d, c, SplitDirection::Horizontal, true);

        let after: std::collections::HashSet<_> = model.leaves().into_iter().collect();
        assert!(existing.is_subset(&after), "no existing leaf lost");
        assert!(after.contains(&d), "new pane present");
        assert_eq!(model.pane_count(), 4);
    }

    /// Simulates detach-to-new-window: close pane from source model,
    /// create a fresh model with `with_root(pane_id)` as the new session.
    #[test]
    fn detach_to_new_window_model_round_trip() {
        let a = Uuid::new_v4();
        let mut src = PanedModel::with_root(a);
        let b = src.split(a, SplitDirection::Horizontal).unwrap();

        // Detach b from source.
        src.close(b);
        assert_eq!(src.pane_count(), 1);
        assert!(!src.leaves().contains(&b));

        // Create new session with b as root.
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
        let a = Uuid::new_v4();
        let model = PanedModel::with_root(a);

        // Can't close the last pane via model — model always has a root.
        // The session layer checks terminals.borrow().is_empty() instead.
        assert_eq!(model.pane_count(), 1);
        assert!(model.find(a).is_some());
    }

    /// `pane_count()` cannot answer "does this session still hold panes?" —
    /// the model always has a root. Anything asking that must consult the
    /// GTK-layer terminal registry instead. This pins the trap.
    #[test]
    fn pane_count_still_reports_one_for_an_emptied_model() {
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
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
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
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
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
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
        let x = Uuid::new_v4();
        let y = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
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
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();
        let (subtree, _x, _y) = two_pane_subtree(0.5);

        let err = model
            .insert_subtree(subtree, Uuid::new_v4(), SplitDirection::Horizontal, false)
            .expect_err("missing target must be rejected");

        assert_eq!(err.leaf_count(), 2, "the subtree comes back intact");
        assert!(model.root().structurally_eq(before.root()));
    }

    #[test]
    fn insert_subtree_rejects_overlapping_ids() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let before = model.clone();

        let overlapping = PaneNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(PaneNode::Terminal(TerminalLeaf::new(a))),
            second: Box::new(PaneNode::Terminal(TerminalLeaf::new(Uuid::new_v4()))),
        };

        let err = model
            .insert_subtree(overlapping, a, SplitDirection::Horizontal, false)
            .expect_err("a shared pane ID must be rejected");

        assert_eq!(err.leaf_count(), 2);
        assert!(model.root().structurally_eq(before.root()));
    }

    #[test]
    fn insert_subtree_rejects_internal_duplicates() {
        let a = Uuid::new_v4();
        let dup = Uuid::new_v4();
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
        let a = Uuid::new_v4();
        for bad in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.0,
            1.0,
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
        let a = Uuid::new_v4();
        for ok in [0.1, 0.5, 0.9] {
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
        let a = Uuid::new_v4();
        let model = PanedModel::with_root(a);

        let (good, _x, _y) = two_pane_subtree(0.5);
        assert!(model.can_insert_subtree(&good, a));
        assert!(!model.can_insert_subtree(&good, Uuid::new_v4()));

        let (bad, _x, _y) = two_pane_subtree(f64::NAN);
        assert!(!model.can_insert_subtree(&bad, a));
    }

    /// `insert_pane` must be indistinguishable from `insert_subtree` with a
    /// single-terminal tree, for every quadrant and both orderings.
    #[test]
    fn insert_pane_agrees_with_insert_subtree() {
        for direction in [SplitDirection::Horizontal, SplitDirection::Vertical] {
            for first in [true, false] {
                let a = Uuid::new_v4();
                let newcomer = Uuid::new_v4();

                let mut via_pane = PanedModel::with_root(a);
                let ok = via_pane.insert_pane(newcomer, a, direction, first);
                assert!(ok);

                let mut via_subtree = PanedModel::with_root(a);
                via_subtree
                    .insert_subtree(
                        PaneNode::Terminal(TerminalLeaf::new(newcomer)),
                        a,
                        direction,
                        first,
                    )
                    .expect("subtree insert should succeed");

                assert!(
                    via_pane.root().structurally_eq(via_subtree.root()),
                    "trees must match for {direction:?}, first={first}"
                );
                assert_eq!(via_pane.focused(), via_subtree.focused());
            }
        }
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
                let a = Uuid::new_v4();
                let mut right = PanedModel::with_root(a);
                let b = right.split(a, outer).unwrap();
                let _c = right.split(b, inner).unwrap();
                out.push(right);

                // Left-leaning: outer(inner(A, B), C)
                let a = Uuid::new_v4();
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
                second: Box::new(PaneNode::Terminal(TerminalLeaf::new(Uuid::new_v4()))),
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
    /// conserve the union of both leaf sets — the cross-session invariant.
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
        let id1 = Uuid::new_v4();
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
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);

        model.set_profile(id1, Some("dev".to_string()));
        assert!(model.set_profile(id1, None));
        assert_eq!(model.find_leaf(id1).unwrap().profile, None);
    }

    #[test]
    fn set_profile_missing_target_returns_false() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);

        assert!(!model.set_profile(Uuid::new_v4(), Some("dev".to_string())));
    }

    #[test]
    fn find_leaf_returns_leaf_data() {
        let id1 = Uuid::new_v4();
        let mut model = PanedModel::with_root(id1);
        model.set_profile(id1, Some("server".to_string()));

        let leaf = model.find_leaf(id1).unwrap();
        assert_eq!(leaf.id, id1);
        assert_eq!(leaf.profile.as_deref(), Some("server"));
    }

    #[test]
    fn find_leaf_returns_none_for_missing_id() {
        let model = PanedModel::with_root(Uuid::new_v4());
        assert!(model.find_leaf(Uuid::new_v4()).is_none());
    }

    #[test]
    fn structurally_eq_detects_profile_only_difference() {
        let id = Uuid::new_v4();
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
        let a = Uuid::new_v4();
        let model = PanedModel::with_root(a);
        let edges = model.top_edge_panes();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].pane_id, a);
        assert!((edges[0].start - 0.0).abs() < f64::EPSILON);
        assert!((edges[0].end - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn top_edge_horizontal_split() {
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let b = model
            .split_with_id(a, SplitDirection::Horizontal, Uuid::new_v4(), None)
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
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let _b = model
            .split_with_id(a, SplitDirection::Vertical, Uuid::new_v4(), None)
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
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let c = Uuid::new_v4();
        model
            .split_with_id(a, SplitDirection::Horizontal, c, None)
            .unwrap();
        let b = Uuid::new_v4();
        // Split 'a' vertically — a becomes top, b becomes bottom
        model
            .split_with_id(a, SplitDirection::Vertical, b, None)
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
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let right = Uuid::new_v4();
        model
            .split_with_id(a, SplitDirection::Horizontal, right, None)
            .unwrap();
        // Resize root split to 0.6
        model.resize(a, 0.6);
        // Split 'a' horizontally -> a (left-left), b (left-right)
        let b = Uuid::new_v4();
        model
            .split_with_id(a, SplitDirection::Horizontal, b, None)
            .unwrap();
        // Split 'right' horizontally -> right (right-left=c), d (right-right)
        let d = Uuid::new_v4();
        model
            .split_with_id(right, SplitDirection::Horizontal, d, None)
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
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let b = Uuid::new_v4();
        model
            .split_with_id(a, SplitDirection::Horizontal, b, None)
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
        let a = Uuid::new_v4();
        let mut model = PanedModel::with_root(a);
        let c = Uuid::new_v4();
        model
            .split_with_id(a, SplitDirection::Vertical, c, None)
            .unwrap();
        let b = Uuid::new_v4();
        model
            .split_with_id(a, SplitDirection::Horizontal, b, None)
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
