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
