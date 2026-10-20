//! GL's offsets of `TililixPane` and `TililixShader` in a Tililix program equal the member
//! tables the CPU packing follows, under every dialect; the data sizes fit the buffers the
//! renderer allocates.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use shaded::{dialect_caps, inline, settle_shader};
use tililix_render::shader::inputs::{
    TILILIX_PANE_MEMBERS, TILILIX_PANE_SIZE, TILILIX_SHADER_MEMBERS, TILILIX_SHADER_SIZE,
};
use tililix_render::shader::library::{ShaderLibrary, ShaderStatus};
use tililix_render::testing::{apis_under_test, Driver, EglHarness};

/// Reads one member of each block so both blocks are active.
const PROBE: &str = "#pragma tililix
vec4 background(vec2 fragCoord, vec4 picture) {
    return picture + vec4(tililixPaneRect.x + tililixLoadTime) * 0.0;
}
";

#[test]
fn the_tililix_blocks_match_their_tables_under_every_dialect() {
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            let id = lib.request(h.gl(), &inline(PROBE));
            assert_eq!(
                settle_shader(&mut lib, h.gl(), id),
                ShaderStatus::Ready,
                "{api:?} {:?}",
                caps.version
            );
            for (block, members, allocated) in [
                ("TililixPane", &TILILIX_PANE_MEMBERS[..], TILILIX_PANE_SIZE),
                (
                    "TililixShader",
                    &TILILIX_SHADER_MEMBERS[..],
                    TILILIX_SHADER_SIZE,
                ),
            ] {
                let names: Vec<&str> = members.iter().map(|m| m.0).collect();
                let (size, layout) = lib
                    .block_layout(h.gl(), id, block, &names)
                    .unwrap_or_else(|| panic!("{api:?}: {block} inactive"));
                let end = members.last().map_or(0, |m| m.1 + 4);
                let size = usize::try_from(size).expect("a block size");
                assert!(
                    (end..=allocated).contains(&size),
                    "{api:?} {:?}: {block} reports {size} bytes",
                    caps.version
                );
                for ((name, offset), got) in members.iter().zip(&layout) {
                    let (gl_offset, _) = got
                        .unwrap_or_else(|| panic!("{api:?} {:?}: no {block}.{name}", caps.version));
                    assert_eq!(
                        usize::try_from(gl_offset).ok(),
                        Some(*offset),
                        "{api:?} {:?}: {block}.{name}",
                        caps.version
                    );
                }
            }
            lib.release(h.gl(), id);
        }
    }
}

/// Reads the age members, so GL reports them where a shader reads them.
const AGE_PROBE: &str = "#pragma tililix
vec4 background(vec2 fragCoord, vec4 picture) {
    return picture + vec4(float(tililixNowMs) + float(tililixTypedCount)
        + float(tililixTypedCells[3].z)) * 0.0;
}
";

#[test]
fn the_pane_block_has_the_age_members_at_their_offsets() {
    let wanted = [
        ("tililixNowMs", 272),
        ("tililixTypedCount", 276),
        ("tililixTypedCells", 288),
    ];
    for member in wanted {
        assert!(TILILIX_PANE_MEMBERS.contains(&member), "{member:?}");
    }
    assert_eq!(TILILIX_PANE_SIZE, 544);
    for api in apis_under_test() {
        let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
        for caps in dialect_caps(api, h.gl().caps()) {
            let mut lib = ShaderLibrary::new(&caps);
            let id = lib.request(h.gl(), &inline(AGE_PROBE));
            assert_eq!(
                settle_shader(&mut lib, h.gl(), id),
                ShaderStatus::Ready,
                "{api:?} {:?}",
                caps.version
            );
            let names: Vec<&str> = wanted.iter().map(|m| m.0).collect();
            let (size, layout) = lib
                .block_layout(h.gl(), id, "TililixPane", &names)
                .unwrap_or_else(|| panic!("{api:?}: TililixPane inactive"));
            assert_eq!(size, 544, "{api:?} {:?}: block size", caps.version);
            for ((name, offset), got) in wanted.iter().zip(&layout) {
                let (gl_offset, _) =
                    got.unwrap_or_else(|| panic!("{api:?} {:?}: no {name}", caps.version));
                assert_eq!(
                    usize::try_from(gl_offset).ok(),
                    Some(*offset),
                    "{api:?} {:?}: {name}",
                    caps.version
                );
            }
            lib.release(h.gl(), id);
        }
    }
}
