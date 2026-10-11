//! Per-pane instance buffers: one GL array buffer per instance type, re-uploaded whole each
//! frame. The sealed `Instance` trait carries each type's vertex-attribute table.

use std::marker::PhantomData;
use std::mem::size_of;

use crate::ffi::epoxy_gl::RawGl;
use crate::types::GlError;

use super::instances::{BgInstance, GlyphInstance, ImageInstance};
use super::Gl;

/// Attribute layout of the instance types; crate-visible so `ffi` can point GL at it.
pub(crate) mod sealed {
    /// How one attribute reaches the vertex shader.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum AttribKind {
        /// `glVertexAttribIPointer`: an integer in the shader.
        Int,
        /// `glVertexAttribPointer`: a float in the shader, 0..1 when `normalized`.
        Float { normalized: bool },
    }

    /// One shader input of an instance: location, component count, GL type, byte offset.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Attrib {
        pub location: u32,
        pub size: i32,
        pub ty: u32,
        pub kind: AttribKind,
        pub offset: i32,
    }

    /// Implemented only for the `repr(C)` types of `gl/instances.rs`, whose padding is spelled
    /// out as `_pad` fields: every byte is initialised, so uploading instances as bytes is sound.
    pub trait Sealed {
        /// The vertex inputs, in shader-location order.
        const ATTRIBS: &'static [Attrib];
    }
}

use sealed::{Attrib, AttribKind};

/// Sealed: implemented for the instance types of gl/instances.rs only.
pub trait Instance: Copy + 'static + sealed::Sealed {}

// The `impl Instance for …` lines live in `gl/instances.rs`, next to the types.

impl sealed::Sealed for BgInstance {
    const ATTRIBS: &'static [Attrib] = &[
        Attrib {
            location: 0,
            size: 4,
            ty: glow::UNSIGNED_SHORT,
            kind: AttribKind::Int,
            offset: 0,
        },
        Attrib {
            location: 1,
            size: 4,
            ty: glow::UNSIGNED_BYTE,
            kind: AttribKind::Float { normalized: true },
            offset: 8,
        },
    ];
}

impl sealed::Sealed for GlyphInstance {
    const ATTRIBS: &'static [Attrib] = &[
        Attrib {
            location: 0,
            size: 2,
            ty: glow::SHORT,
            kind: AttribKind::Int,
            offset: 0,
        },
        Attrib {
            location: 1,
            size: 4,
            ty: glow::UNSIGNED_SHORT,
            kind: AttribKind::Int,
            offset: 4,
        },
        Attrib {
            location: 2,
            size: 4,
            ty: glow::UNSIGNED_BYTE,
            kind: AttribKind::Float { normalized: true },
            offset: 12,
        },
        Attrib {
            location: 3,
            size: 1,
            ty: glow::UNSIGNED_BYTE,
            kind: AttribKind::Int,
            offset: 20,
        },
        Attrib {
            location: 4,
            size: 4,
            ty: glow::UNSIGNED_BYTE,
            kind: AttribKind::Float { normalized: true },
            offset: 16,
        },
        Attrib {
            location: 5,
            size: 2,
            ty: glow::UNSIGNED_SHORT,
            kind: AttribKind::Int,
            offset: 24,
        },
    ];
}

impl sealed::Sealed for ImageInstance {
    const ATTRIBS: &'static [Attrib] = &[
        Attrib {
            location: 0,
            size: 4,
            ty: glow::FLOAT,
            kind: AttribKind::Float { normalized: false },
            offset: 0,
        },
        Attrib {
            location: 1,
            size: 4,
            ty: glow::FLOAT,
            kind: AttribKind::Float { normalized: false },
            offset: 16,
        },
    ];
}

/// Attribute offsets are GLint, so one buffer never holds more than `i32::MAX` bytes.
const MAX_BUFFER_BYTES: usize = i32::MAX as usize;

/// A GL array buffer of `T` instances. Owner thread; `delete` frees it (dropping leaks it).
pub struct InstanceBuffer<T: Instance> {
    buffer: glow::NativeBuffer,
    len: u32,
    _marker: PhantomData<(T, *const ())>,
}

impl<T: Instance> InstanceBuffer<T> {
    /// An empty buffer; the context must be current.
    pub fn new(gl: &Gl) -> Result<Self, GlError> {
        Ok(Self {
            buffer: gl.raw().buffer_new()?,
            len: 0,
            _marker: PhantomData,
        })
    }

    /// Replaces the whole buffer with `items` (the old store is orphaned); returns bytes uploaded.
    pub fn upload(&mut self, gl: &Gl, items: &[T]) -> Result<u64, GlError> {
        let bytes = std::mem::size_of_val(items);
        if bytes > MAX_BUFFER_BYTES {
            return Err(GlError::Other(format!(
                "{} instances ({bytes} bytes) exceed one GL buffer",
                items.len()
            )));
        }
        let len = u32::try_from(items.len())
            .map_err(|_| GlError::Other(format!("{} instances exceed u32", items.len())))?;
        let uploaded = gl.raw().buffer_upload(self.buffer, items);
        self.len = len;
        Ok(uploaded)
    }

    /// Instances of the last upload.
    pub fn len(&self) -> u32 {
        self.len
    }

    /// No instance since the last upload (or never uploaded).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Bytes of the last upload: what the buffer holds on the GPU.
    pub fn bytes(&self) -> u64 {
        u64::from(self.len) * size_of::<T>() as u64
    }

    /// Frees the GL buffer; the context must be current.
    pub fn delete(self, gl: &Gl) {
        gl.raw().buffer_delete(self.buffer);
    }

    /// Points the bound vertex array's inputs at this buffer from instance `first` on;
    /// `first` must not exceed `len()`.
    pub(crate) fn bind_attribs(&self, raw: &RawGl, first: u32) {
        let stride = i32::try_from(size_of::<T>()).expect("instance types are a few dozen bytes");
        raw.instance_attribs(self.buffer, T::ATTRIBS, stride, first);
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::sealed::Sealed;
    use crate::gl::instances::{BgInstance, GlyphInstance, ImageInstance};

    fn offsets<T: Sealed>() -> Vec<usize> {
        T::ATTRIBS.iter().map(|a| a.offset as usize).collect()
    }

    #[test]
    fn instances_have_no_implicit_padding() {
        assert_eq!(size_of::<BgInstance>(), 2 * 4 + 4);
        assert_eq!(size_of::<GlyphInstance>(), 2 * 6 + 4 + 4 + 1 + 3 + 2 * 2);
        assert_eq!(size_of::<ImageInstance>(), 4 * 8);
    }

    #[test]
    fn bg_attribs_match_the_layout() {
        assert_eq!(
            offsets::<BgInstance>(),
            [offset_of!(BgInstance, col), offset_of!(BgInstance, color)]
        );
        assert_eq!(
            offset_of!(BgInstance, span),
            offset_of!(BgInstance, col) + 4
        );
    }

    #[test]
    fn glyph_attribs_match_the_layout() {
        assert_eq!(
            offsets::<GlyphInstance>(),
            [
                offset_of!(GlyphInstance, x),
                offset_of!(GlyphInstance, w),
                offset_of!(GlyphInstance, color),
                offset_of!(GlyphInstance, flags),
                offset_of!(GlyphInstance, bg),
                offset_of!(GlyphInstance, cell),
            ]
        );
        assert_eq!(
            offset_of!(GlyphInstance, bg),
            offset_of!(GlyphInstance, color) + 4
        );
        assert_eq!(
            offset_of!(GlyphInstance, y),
            offset_of!(GlyphInstance, x) + 2
        );
        assert_eq!(
            offset_of!(GlyphInstance, atlas_y),
            offset_of!(GlyphInstance, w) + 6
        );
    }

    #[test]
    fn image_attribs_match_the_layout() {
        assert_eq!(
            offsets::<ImageInstance>(),
            [
                offset_of!(ImageInstance, dest),
                offset_of!(ImageInstance, src)
            ]
        );
    }
}
