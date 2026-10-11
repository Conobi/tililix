//! The `Globals` block as GL lays it out equals the measured std140 table and the bytes
//! `ShaderUniforms::to_std140` writes, under all four dialects.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use shaded::ChainStatus;
use shaded::{at_version, inline, settle, PASSTHROUGH};
use tililix_render::gl::{GlApi, GlCaps};
use tililix_render::shader::library::ShaderLibrary;
use tililix_render::shader::uniforms::{ShaderUniforms, STD140_SIZE};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

/// A value read back from the packed block.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    F(f32),
    I(i32),
}

/// Distinct values in every member, element 255 of the palette included.
fn uniforms() -> ShaderUniforms {
    let mut palette = [[0.0; 3]; 256];
    for (i, entry) in palette.iter_mut().enumerate() {
        *entry = [i as f32 + 0.25, 0.0, 0.0];
    }
    let mut channel_resolution = [[0.0; 3]; 4];
    channel_resolution[0] = [9.5, 1.0, 1.0];
    ShaderUniforms {
        resolution: [1.5, 2.5, 1.0],
        time: 3.5,
        time_delta: 4.5,
        frame_rate: 60.0,
        frame: 7,
        channel_time: [8.5, 0.0, 0.0, 0.0],
        channel_resolution,
        mouse: [10.5, 0.0, 0.0, 0.0],
        date: [11.5, 0.0, 0.0, 0.0],
        sample_rate: 12.5,
        current_cursor: [13.5, 0.0, 0.0, 0.0],
        previous_cursor: [14.5, 0.0, 0.0, 0.0],
        current_cursor_color: [15.5, 0.0, 0.0, 0.0],
        previous_cursor_color: [16.5, 0.0, 0.0, 0.0],
        current_cursor_style: 17,
        previous_cursor_style: 18,
        cursor_visible: 19,
        time_cursor_change: 20.5,
        time_focus: 21.5,
        focus: 22,
        palette,
        background_color: [23.5, 0.0, 0.0],
        foreground_color: [24.5, 0.0, 0.0],
        cursor_color: [25.5, 0.0, 0.0],
        cursor_text: [26.5, 0.0, 0.0],
        selection_foreground_color: [27.5, 0.0, 0.0],
        selection_background_color: [28.5, 0.0, 0.0],
    }
}

/// GL name, measured offset, first component as packed by `uniforms()`, array stride (0 for
/// plain members).
const MEMBERS: [(&str, i32, Value, i32); 27] = [
    ("iResolution", 0, Value::F(1.5), 0),
    ("iTime", 12, Value::F(3.5), 0),
    ("iTimeDelta", 16, Value::F(4.5), 0),
    ("iFrameRate", 20, Value::F(60.0), 0),
    ("iFrame", 24, Value::I(7), 0),
    ("iChannelTime[0]", 32, Value::F(8.5), 16),
    ("iChannelResolution[0]", 96, Value::F(9.5), 16),
    ("iMouse", 160, Value::F(10.5), 0),
    ("iDate", 176, Value::F(11.5), 0),
    ("iSampleRate", 192, Value::F(12.5), 0),
    ("iCurrentCursor", 208, Value::F(13.5), 0),
    ("iPreviousCursor", 224, Value::F(14.5), 0),
    ("iCurrentCursorColor", 240, Value::F(15.5), 0),
    ("iPreviousCursorColor", 256, Value::F(16.5), 0),
    ("iCurrentCursorStyle", 272, Value::I(17), 0),
    ("iPreviousCursorStyle", 276, Value::I(18), 0),
    ("iCursorVisible", 280, Value::I(19), 0),
    ("iTimeCursorChange", 284, Value::F(20.5), 0),
    ("iTimeFocus", 288, Value::F(21.5), 0),
    ("iFocus", 292, Value::I(22), 0),
    ("iPalette[0]", 304, Value::F(0.25), 16),
    ("iBackgroundColor", 4400, Value::F(23.5), 0),
    ("iForegroundColor", 4416, Value::F(24.5), 0),
    ("iCursorColor", 4432, Value::F(25.5), 0),
    ("iCursorText", 4448, Value::F(26.5), 0),
    ("iSelectionForegroundColor", 4464, Value::F(27.5), 0),
    ("iSelectionBackgroundColor", 4480, Value::F(28.5), 0),
];

/// The word at `offset` of `bytes`, read as `like`'s type.
fn read(bytes: &[u8], offset: usize, like: Value) -> Value {
    let word: [u8; 4] = bytes[offset..offset + 4].try_into().expect("4 bytes");
    match like {
        Value::F(_) => Value::F(f32::from_le_bytes(word)),
        Value::I(_) => Value::I(i32::from_le_bytes(word)),
    }
}

/// The context's own caps and the lower dialect forced on the same context.
fn dialect_caps(api: GlApi, caps: &GlCaps) -> [GlCaps; 2] {
    match api {
        GlApi::Gl33Core => [caps.clone(), at_version(caps, (3, 3))],
        GlApi::Gles30 => [caps.clone(), at_version(caps, (3, 0))],
    }
}

#[test]
fn the_block_matches_the_table_and_the_cpu_packing_under_every_dialect() {
    let bytes = uniforms().to_std140();
    let names: Vec<&str> = MEMBERS.iter().map(|m| m.0).collect();
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            let chain = shaded::request_chain(&mut lib, h.gl(), &[inline(PASSTHROUGH)]);
            assert_eq!(settle(&mut lib, h.gl(), &chain), ChainStatus::Ready);
            let (size, layout) = lib
                .block_layout(h.gl(), chain.shaders[0], "Globals", &names)
                .expect("an active Globals block");
            assert_eq!(size as usize, STD140_SIZE, "{api:?} {:?}", caps.version);
            for ((name, offset, value, stride), got) in MEMBERS.iter().zip(&layout) {
                let (gl_offset, gl_stride) =
                    got.unwrap_or_else(|| panic!("{api:?} {:?}: no {name}", caps.version));
                assert_eq!(gl_offset, *offset, "{api:?} {:?}: {name}", caps.version);
                if *stride > 0 {
                    assert_eq!(gl_stride, *stride, "{api:?}: {name} stride");
                }
                assert_eq!(read(&bytes, *offset as usize, *value), *value, "CPU {name}");
            }
            assert_eq!(
                read(&bytes, 304 + 255 * 16, Value::F(0.0)),
                Value::F(255.25)
            );
        }
    }
}
