//! The two engine types visible outside the crate (the frame seam): their paths, field names and
//! derives. Mutation: a field renamed, or the re-export removed, fails to compile.

use tililix_engine::engine::{Colours, CursorView};
use tililix_engine::parser::{CursorShape, Rgb};

#[test]
fn cursor_view_has_the_spec_fields_and_is_copy_and_comparable() {
    let v = CursorView {
        row: 1,
        col: 2,
        pending_wrap: true,
        shape: CursorShape::Bar,
        visible: true,
        blinking: false,
        colour: Some(Rgb::new(1, 2, 3)),
    };
    let w = v;
    assert_eq!(v, w);
    assert!(format!("{v:?}").contains("pending_wrap"));
}

#[test]
fn colours_fields_are_public_and_typed_as_the_spec_says() {
    #[allow(clippy::type_complexity)]
    fn read(c: &Colours) -> (usize, usize, Rgb, Rgb, Option<Rgb>, [bool; 3], u64) {
        (
            c.palette.len(),
            c.palette_set.len(),
            c.fg,
            c.bg,
            c.cursor,
            [c.fg_set, c.bg_set, c.cursor_set],
            c.colours_gen,
        )
    }
    let _ = read;
}

#[test]
fn the_facade_types_are_exported_from_the_engine_module() {
    use std::any::type_name;
    use tililix_engine::engine as e;
    let names = [
        type_name::<e::Engine>(),
        type_name::<e::EngineConfig>(),
        type_name::<e::HostConfig>(),
        type_name::<e::HostError>(),
        type_name::<e::HostInfo>(),
        type_name::<e::HostLive>(),
        type_name::<e::ScreenAnchorEvent>(),
        type_name::<e::ViewScroll>(),
        type_name::<e::WiringStats>(),
        type_name::<e::Mode>(),
        type_name::<e::ModeDefaults>(),
        type_name::<e::ModeError>(),
        type_name::<e::CursorDefault>(),
        type_name::<e::DefaultColours>(),
    ];
    assert!(names.iter().all(|n| n.starts_with("tililix_engine::")));
}
