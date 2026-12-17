//! Fuzz targets for the engine's mouse encoder and alternate scroll: no panic, bounded
//! output, a leading CSI and no other control byte, NaN dropped.

use tililix_engine::input::mouse::{
    alternate_scroll, encode_mouse, AltScrollModes, MouseButton as B, MouseEvent, MouseFormat as F,
    MouseGeometry, MouseKind, MouseModes, MouseState, MouseTracking as T, MOUSE_OUT_MAX,
};
use tililix_engine::input::Mods;

/// Reads fixed-width fields off the fuzz bytes, zero past the end.
struct Take<'a>(&'a [u8]);

impl Take<'_> {
    fn byte(&mut self) -> u8 {
        let (first, rest) = self.0.split_first().map_or((0, &[][..]), |(f, r)| (*f, r));
        self.0 = rest;
        first
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }
}

const BUTTONS: [B; 12] = [
    B::Unknown,
    B::Left,
    B::Middle,
    B::Right,
    B::Four,
    B::Five,
    B::Six,
    B::Seven,
    B::Eight,
    B::Nine,
    B::Ten,
    B::Eleven,
];

#[test]
fn encode_mouse_is_total_for_arbitrary_bytes() {
    bolero::check!().with_type::<Vec<u8>>().for_each(|data| {
        let mut take = Take(data);
        let tracking =
            [T::None, T::X10, T::Normal, T::Button, T::Any][usize::from(take.byte() % 5)];
        let format =
            [F::X10, F::Utf8, F::Sgr, F::Urxvt, F::SgrPixels][usize::from(take.byte() % 5)];
        let Some(geometry) = MouseGeometry::new(take.u32(), take.u32(), take.u32(), take.u32())
        else {
            return;
        };
        let mut state = MouseState::default();
        for _ in 0..8 {
            let b = BUTTONS[usize::from(take.byte() % 12)];
            let kind = match take.byte() % 4 {
                0 => MouseKind::Press(b),
                1 => MouseKind::Release(b),
                2 => MouseKind::Motion(Some(b)),
                _ => MouseKind::Motion(None),
            };
            let event = MouseEvent {
                kind,
                mods: Mods::from_bits_truncate(u16::from(take.byte())),
                x: f32::from_bits(take.u32()),
                y: f32::from_bits(take.u32()),
            };
            let before = state;
            let out = encode_mouse(
                &event,
                MouseModes { tracking, format },
                geometry,
                &mut state,
            );
            assert!(out.len() <= MOUSE_OUT_MAX);
            if event.x.is_nan() || event.y.is_nan() {
                assert!(out.is_empty());
                if !matches!(kind, MouseKind::Release(_)) {
                    assert_eq!(state, before);
                }
            }
            if let Some((first, rest)) = out.as_slice().split_first() {
                assert_eq!(*first, 0x1b);
                assert_eq!(rest.first(), Some(&b'['));
                assert!(rest.iter().all(|c| *c >= 0x20), "{:?}", out.as_slice());
            }
        }
    });
}

#[test]
fn alternate_scroll_is_total_and_bounded() {
    bolero::check!()
        .with_type::<(i32, u8)>()
        .for_each(|(lines, flags)| {
            let modes = AltScrollModes {
                alternate_screen: flags & 1 != 0,
                mouse_tracking: flags & 2 != 0,
                alternate_scroll: flags & 4 != 0,
                cursor_keys_application: flags & 8 != 0,
            };
            if let Some(out) = alternate_scroll(*lines, modes) {
                assert!(out.as_slice().len() <= 192);
                assert_eq!(out.as_slice().len() % 3, 0);
            }
        });
}
