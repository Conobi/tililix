//! Tililix shaders: a marked file's layout (its functions, its buffers, whether it reads the
//! cell grid) and the GLSL program of each function: a prelude (uniform blocks, samplers, cell
//! helpers) and a wrapper `main()` around the author's function.

/// One function a Tililix shader may define, by its GLSL name (`bufferA` … `front`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TililixFunction {
    BufferA,
    BufferB,
    BufferC,
    BufferD,
    MoveLetter,
    Warp,
    Background,
    Cursor,
    Front,
}

impl TililixFunction {
    /// Every function, in run order within one shader.
    pub(crate) const ALL: [Self; 9] = [
        Self::BufferA,
        Self::BufferB,
        Self::BufferC,
        Self::BufferD,
        Self::MoveLetter,
        Self::Warp,
        Self::Background,
        Self::Cursor,
        Self::Front,
    ];

    fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// A set of `TililixFunction`s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TililixFunctions(u16);

impl TililixFunctions {
    /// Whether the file defines `function`.
    pub fn has(self, function: TililixFunction) -> bool {
        self.0 & function.bit() != 0
    }

    /// The functions present, in run order (`TililixFunction`'s declaration order).
    pub fn iter(self) -> impl Iterator<Item = TililixFunction> {
        TililixFunction::ALL
            .into_iter()
            .filter(move |function| self.has(*function))
    }
}

/// A buffer's texture size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferSize {
    /// The cell area in device px; cleared when that pixel size changes.
    Pane,
    /// Fixed texels, each side 1..=`MAX_BUFFER_SIDE`.
    Fixed { width: u32, height: u32 },
}

/// A buffer's float format: `Half` is RGBA16F, `Full` RGBA32F.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferPrecision {
    Half,
    Full,
}

/// One buffer's `#pragma tililix buffer` options; a buffer without a pragma is pane-sized and
/// 16-bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BufferSpec {
    pub size: BufferSize,
    pub precision: BufferPrecision,
}

/// What `validate` found in a file with the marker. Invariants: `buffers[i]` is `Some`
/// exactly when `functions` has buffer i (A = 0), and `functions` holds at least one of
/// `moveLetter`, `warp`, `background`, `cursor`, `front`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TililixLayout {
    pub functions: TililixFunctions,
    pub buffers: [Option<BufferSpec>; 4],
    pub uses_grid: bool,
}

/// Largest side of a fixed-size buffer, texels.
pub const MAX_BUFFER_SIDE: u32 = 512;
/// `glUniformBlockBinding` index of `TililixPane` (Ghostty's `Globals` is 1).
pub const TILILIX_PANE_BINDING: u32 = 2;
/// `glUniformBlockBinding` index of `TililixShader`.
pub const TILILIX_SHADER_BINDING: u32 = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tililix_functions_iterate_in_run_order() {
        assert_eq!(TililixFunctions::default().iter().count(), 0);
        let set = TililixFunctions(0b1_0010_0010);
        assert!(set.has(TililixFunction::Warp) && !set.has(TililixFunction::BufferA));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            [
                TililixFunction::BufferB,
                TililixFunction::Warp,
                TililixFunction::Front
            ]
        );
        assert_eq!(
            TililixFunctions(0x1ff).iter().collect::<Vec<_>>(),
            TililixFunction::ALL
        );
    }
}
