//! Kitty image textures, one per (image id, fingerprint).

use std::convert::Infallible;
use std::marker::PhantomData;

use tililix_vt::snapshot::ImagePixels;

use super::Gl;
use crate::types::GlError;

/// One Kitty image (straight RGBA8; premultiplied in the shader after linearisation).
/// Not implemented yet: no value of this type can exist.
pub struct ImageTexture {
    never: Infallible,
    _not_send: PhantomData<*const ()>,
}

impl ImageTexture {
    /// Uploads the pixels once. Not implemented yet: returns `GlError::Other`.
    pub fn upload(_gl: &Gl, _pixels: &ImagePixels) -> Result<Self, GlError> {
        Err(GlError::Other("not implemented yet".into()))
    }

    /// GPU bytes held.
    pub fn bytes(&self) -> u64 {
        match self.never {}
    }

    /// Frees the texture.
    pub fn delete(self, _gl: &Gl) {
        match self.never {}
    }
}
