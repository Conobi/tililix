//! Render targets: the linear scene target and the presentation textures handed to GDK.

use std::convert::Infallible;
use std::marker::PhantomData;

use super::Gl;
use crate::types::{GlError, TargetId};

/// Linear-light SRGB8_ALPHA8 scene target + FBO; holds premultiplied linear colour.
/// Not implemented yet: no value of this type can exist.
pub struct SceneTarget {
    never: Infallible,
    _not_send: PhantomData<*const ()>,
}

impl SceneTarget {
    /// Allocates texture and framebuffer at `size_px` device px.
    /// Not implemented yet: returns `GlError::Other`.
    pub fn new(_gl: &Gl, _size_px: (u32, u32)) -> Result<Self, GlError> {
        Err(GlError::Other("not implemented yet".into()))
    }

    /// Device px.
    pub fn size_px(&self) -> (u32, u32) {
        match self.never {}
    }

    /// GPU bytes held.
    pub fn bytes(&self) -> u64 {
        match self.never {}
    }

    /// Frees texture and framebuffer.
    pub fn delete(self, _gl: &Gl) {
        match self.never {}
    }
}

/// RGBA8 premultiplied sRGB presentation texture + FBO, handed to GDK.
/// Not implemented yet: no value of this type can exist.
pub struct PresentTexture {
    never: Infallible,
    _not_send: PhantomData<*const ()>,
}

impl PresentTexture {
    /// Allocates texture and framebuffer for pool slot `slot`.
    /// Not implemented yet: returns `GlError::Other`.
    pub fn new(_gl: &Gl, _size_px: (u32, u32), _slot: u8) -> Result<Self, GlError> {
        Err(GlError::Other("not implemented yet".into()))
    }

    /// GL name and pool slot.
    pub fn id(&self) -> TargetId {
        match self.never {}
    }

    /// Device px.
    pub fn size_px(&self) -> (u32, u32) {
        match self.never {}
    }

    /// GPU bytes held.
    pub fn bytes(&self) -> u64 {
        match self.never {}
    }

    /// Frees texture and framebuffer; never while GDK still holds the texture.
    pub fn delete(self, _gl: &Gl) {
        match self.never {}
    }
}
