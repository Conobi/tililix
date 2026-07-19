//! Binary tree model for tiling terminal session layouts.

use crate::types::{PaneId, SplitDirection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A node in the binary tree representing the pane layout.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PaneNode {
    /// A terminal pane (leaf node).
    Terminal { id: PaneId },
    /// A split containing two children (branch node).
    Split {
        direction: SplitDirection,
        ratio: f64,
        first: Box<PaneNode>,
        second: Box<PaneNode>,
    },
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
            root: PaneNode::Terminal { id },
            focused: id,
        }
    }

    /// Creates a new model with a single terminal pane using the given ID.
    pub fn with_root(id: PaneId) -> Self {
        Self {
            root: PaneNode::Terminal { id },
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

    /// Splits the target pane, creating a new terminal in the given direction.
    ///
    /// The original terminal becomes the `first` child, the new terminal becomes
    /// the `second` child. Ratio defaults to 0.5. Focus moves to the new pane.
    /// Returns the new pane's ID, or None if the target was not found.
    pub fn split(&mut self, target: PaneId, direction: SplitDirection) -> Option<PaneId> {
        let new_id = Uuid::new_v4();
        if split_node(&mut self.root, target, direction, new_id) {
            self.focused = new_id;
            Some(new_id)
        } else {
            None
        }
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
        PaneNode::Terminal { id: nid } if *nid == id => Some(node),
        PaneNode::Split { first, second, .. } => {
            find_in(first, id).or_else(|| find_in(second, id))
        }
        _ => None,
    }
}

/// Collects all leaf pane IDs in depth-first left-to-right order.
fn collect_leaves(node: &PaneNode, result: &mut Vec<PaneId>) {
    match node {
        PaneNode::Terminal { id } => result.push(*id),
        PaneNode::Split { first, second, .. } => {
            collect_leaves(first, result);
            collect_leaves(second, result);
        }
    }
}

/// Counts the number of leaf (terminal) nodes in the tree.
fn count_leaves(node: &PaneNode) -> usize {
    match node {
        PaneNode::Terminal { .. } => 1,
        PaneNode::Split { first, second, .. } => count_leaves(first) + count_leaves(second),
    }
}

/// Returns the first leaf ID in depth-first left-to-right order.
fn first_leaf(node: &PaneNode) -> PaneId {
    match node {
        PaneNode::Terminal { id } => *id,
        PaneNode::Split { first, .. } => first_leaf(first),
    }
}

/// Recursively finds the target terminal and replaces it with a split.
fn split_node(
    node: &mut PaneNode,
    target: PaneId,
    direction: SplitDirection,
    new_id: PaneId,
) -> bool {
    match node {
        PaneNode::Terminal { id } if *id == target => {
            let old = std::mem::replace(node, PaneNode::Terminal { id: Uuid::nil() });
            *node = PaneNode::Split {
                direction,
                ratio: 0.5,
                first: Box::new(old),
                second: Box::new(PaneNode::Terminal { id: new_id }),
            };
            true
        }
        PaneNode::Split { first, second, .. } => {
            split_node(first, target, direction, new_id)
                || split_node(second, target, direction, new_id)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                assert!(matches!(first.as_ref(), PaneNode::Terminal { id } if *id == id1));
                assert!(matches!(second.as_ref(), PaneNode::Terminal { id } if *id == id2));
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
}
