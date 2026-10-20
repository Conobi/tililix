//! Helpers of the letter-move and warp tests: Tililix stacks compiled on a fixture's context,
//! the shader half of a frame running them, GLSL generators and goldens. Included next to
//! `fixture`; includers declare `font_common` and `golden_common` at their root.

#![allow(dead_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_render::shader::inputs::PaneInputs;
use tililix_render::shader::library::{ShaderLibrary, ShaderStatus};
use tililix_render::shader::source::validate;
use tililix_render::types::{AgeInputs, CellMetrics, ShaderFrame, SlotId, StackEntry, StackStep};

use crate::fixture::Fixture;
use crate::golden_common::{self, Image};

/// A ready stack: the library holding its programs, one slot per shader in list order.
pub struct Stack {
    pub lib: ShaderLibrary,
    pub entries: Vec<StackEntry>,
    pub steps: Vec<StackStep>,
}

/// Compiles `texts` on `fx`'s context; fails the test on a failed shader or after 20 s.
pub fn stack<S: AsRef<str>>(fx: &Fixture, texts: &[S]) -> Stack {
    let gl = fx.gl();
    let mut lib = ShaderLibrary::new(gl.caps());
    let (mut entries, mut steps) = (Vec::new(), Vec::new());
    for (i, text) in texts.iter().enumerate() {
        let bytes = text.as_ref().as_bytes().to_vec();
        let source = Arc::new(validate(bytes).unwrap_or_else(|e| panic!("shader {i}: {e}")));
        let shader = lib.request(gl, &source);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            lib.poll(gl);
            if lib.status(shader) != ShaderStatus::Compiling {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "shader {i} still compiling after 20 s"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        let program = lib
            .program(shader)
            .unwrap_or_else(|| panic!("shader {i}: {:?}", lib.status(shader)));
        let slot = SlotId(i as u64 + 1);
        entries.push(StackEntry { slot, shader });
        steps.push(StackStep { slot, program });
    }
    Stack {
        lib,
        entries,
        steps,
    }
}

impl Stack {
    /// The shader half of a frame at animation step `seq`, pane time `ms` milliseconds.
    pub fn at(&self, seq: u64, ms: u64) -> Option<ShaderFrame> {
        Some(ShaderFrame {
            stack: self.entries.clone(),
            anim_seq: seq,
            frame_time: Duration::from_millis(ms),
            now_us: i64::try_from(ms).expect("test times are small") * 1000,
            inputs: PaneInputs::default(),
            age: AgeInputs::default(),
        })
    }
}

/// A cell `(col, row)` and how far it moves, `(cols, rows)` whole cells, rows counted downwards.
pub type Move = ((i32, i32), (i32, i32));

/// A Tililix shader whose `moveLetter` moves each listed cell; every other cell stays.
pub fn letters(m: &CellMetrics, moves: &[Move]) -> String {
    let (w, h) = (m.width as f32, m.height as f32);
    let body: String = moves
        .iter()
        .map(|&((col, row), (dc, dr))| {
            format!(
                "    if (cell == ivec2({col}, {row})) return vec2({:.1}, {:.1});\n",
                dc as f32 * w,
                -(dr as f32) * h
            )
        })
        .collect();
    format!("#pragma tililix\nvec2 moveLetter(ivec2 cell) {{\n{body}    return vec2(0.0);\n}}\n")
}

/// A Tililix shader moving every cell one row down.
pub fn all_down(m: &CellMetrics) -> String {
    format!(
        "#pragma tililix\nvec2 moveLetter(ivec2 cell) {{\n    return vec2(0.0, {:.1});\n}}\n",
        -(m.height as f32)
    )
}

/// A Tililix shader whose `warp` takes ink `cols` cells to the right: the text slides left.
pub fn slide_left(m: &CellMetrics, cols: u32) -> String {
    format!(
        "#pragma tililix\nvec2 warp(vec2 fragCoord) {{\n    return fragCoord + vec2({:.1}, 0.0);\n}}\n",
        (cols * m.width) as f32
    )
}

/// Compares with `goldens/tililix_moves/<name>.png`, one golden for both APIs.
pub fn assert_moves_golden(name: &str, img: &Image) {
    golden_common::assert_golden("tililix_moves", name, img, golden_common::GL);
}
