//! Instance buffers: one GL buffer object per instance type, uploaded whole each frame.

use std::convert::Infallible;
use std::marker::PhantomData;

use super::instances::{BgInstance, GlyphInstance, ImageInstance};
use super::Gl;
use crate::types::GlError;

mod sealed {
    /// Carries each instance type's vertex attribute table; implemented for the types of
    /// `gl::instances` only.
    pub trait Sealed {}
    impl Sealed for super::BgInstance {}
    impl Sealed for super::GlyphInstance {}
    impl Sealed for super::ImageInstance {}
}

/// An instance layout the shaders read; implemented by the `#[repr(C)]` types of
/// `gl::instances` only (sealed). Uploads copy their bytes as they are.
pub trait Instance: Copy + 'static + sealed::Sealed {}

/// A GL buffer of `T`s. Owner thread; freed only by `delete` with the context current.
/// Not implemented yet: no value of this type can exist.
pub struct InstanceBuffer<T: Instance> {
    never: Infallible,
    _items: PhantomData<T>,
    _not_send: PhantomData<*const ()>,
}

impl<T: Instance> InstanceBuffer<T> {
    /// An empty buffer object. Not implemented yet: returns `GlError::Other`.
    pub fn new(_gl: &Gl) -> Result<Self, GlError> {
        Err(GlError::Other("not implemented yet".into()))
    }

    /// Whole-buffer upload; returns bytes uploaded.
    pub fn upload(&mut self, _gl: &Gl, _items: &[T]) -> Result<u64, GlError> {
        match self.never {}
    }

    /// Instances of the last upload.
    pub fn len(&self) -> u32 {
        match self.never {}
    }

    /// The last upload held no instance.
    pub fn is_empty(&self) -> bool {
        match self.never {}
    }

    /// GPU bytes held.
    pub fn bytes(&self) -> u64 {
        match self.never {}
    }

    /// Frees the buffer object.
    pub fn delete(self, _gl: &Gl) {
        match self.never {}
    }
}
