//! Font registry entries (one per font spec at a size and scale), refcounted by panes.

use std::convert::Infallible;
use std::marker::PhantomData;

use crate::types::GridId;

/// A pane's reference to one registry entry (font spec at its size/scale, its two atlases,
/// shaper, features, one epoch clock). Refcounted; at most one unreferenced entry stays
/// warm. !Send. Not implemented yet: no value of this type can exist.
#[derive(Clone)]
pub struct GridHandle {
    never: Infallible,
    _not_send: PhantomData<*const ()>,
}

impl GridHandle {
    /// Key of the entry's shared atlas textures.
    pub fn id(&self) -> GridId {
        match self.never {}
    }
}
