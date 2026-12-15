//! A deliberately plain reference for the mouse encoder: `Vec` and `format!`, no shared code
//! with the engine, written from the spec's step list.

use tililix_engine::input::mouse::{
    MouseButton as B, MouseEvent, MouseFormat as F, MouseGeometry, MouseKind as K, MouseModes,
    MouseTracking as T,
};
use tililix_engine::input::Mods;

#[derive(Default)]
pub struct Model {
    held: Vec<B>,
    last: Option<(u64, u64)>,
}

fn reportable(b: B) -> bool {
    !matches!(b, B::Unknown | B::Ten | B::Eleven)
}

fn axis(v: f32, cell: u32, count: u32) -> u64 {
    let cells = (f64::from(v).max(0.0) / f64::from(cell)).floor();
    cells.min(f64::from(count - 1)) as u64
}

impl Model {
    pub fn reset(&mut self) {
        self.last = None;
    }

    pub fn forget(&mut self, b: B) {
        self.held.retain(|h| *h != b);
    }

    pub fn any_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// The bytes the spec's steps 0 to 6 give for `e`, updating the model's state.
    pub fn step(&mut self, e: &MouseEvent, m: MouseModes, g: MouseGeometry) -> Vec<u8> {
        if e.x.is_nan() || e.y.is_nan() {
            if let K::Release(b) = e.kind {
                self.forget(b);
            }
            return Vec::new();
        }
        match e.kind {
            K::Press(b) if reportable(b) && !self.held.contains(&b) => self.held.push(b),
            K::Release(b) => self.forget(b),
            _ => {}
        }
        let (button, release, motion) = match e.kind {
            K::Press(b) => (Some(b), false, false),
            K::Release(b) => (Some(b), true, false),
            K::Motion(b) => (b, false, true),
        };
        let reported = match m.tracking {
            T::None => false,
            T::X10 => !release && !motion && matches!(button, Some(B::Left | B::Middle | B::Right)),
            T::Normal => !motion,
            T::Button => button.is_some(),
            T::Any => true,
        };
        if !reported {
            return Vec::new();
        }
        let (sw, sh) = (g.screen_width, g.screen_height);
        let outside = e.x < 0.0 || e.y < 0.0 || e.x > sw as f32 || e.y > sh as f32;
        if outside
            && !release
            && (!matches!(m.tracking, T::Button | T::Any) || self.held.is_empty())
        {
            return Vec::new();
        }
        let (cw, ch) = (g.cell_width.get(), g.cell_height.get());
        let cell = (
            axis(e.x, cw, (sw / cw).max(1)),
            axis(e.y, ch, (sh / ch).max(1)),
        );
        if motion && m.format != F::SgrPixels && self.last == Some(cell) {
            return Vec::new();
        }
        self.last = Some(cell);
        let base: u32 = match button {
            None => 3,
            Some(_) if release && !matches!(m.format, F::Sgr | F::SgrPixels) => 3,
            Some(B::Left) => 0,
            Some(B::Middle) => 1,
            Some(B::Right) => 2,
            Some(B::Four) => 64,
            Some(B::Five) => 65,
            Some(B::Six) => 66,
            Some(B::Seven) => 67,
            Some(B::Eight) => 128,
            Some(B::Nine) => 129,
            Some(_) => return Vec::new(),
        };
        let mut code = base;
        if m.tracking != T::X10 {
            if e.mods.contains(Mods::SHIFT) {
                code += 4;
            }
            if e.mods.contains(Mods::ALT) {
                code += 8;
            }
            if e.mods.contains(Mods::CTRL) {
                code += 16;
            }
        }
        if motion {
            code += 32;
        }
        let fin = if release { 'm' } else { 'M' };
        let (x, y) = cell;
        match m.format {
            F::X10 => {
                if x > 222 || y > 222 {
                    return Vec::new();
                }
                vec![
                    0x1b,
                    b'[',
                    b'M',
                    (32 + code) as u8,
                    (32 + x + 1) as u8,
                    (32 + y + 1) as u8,
                ]
            }
            F::Utf8 => {
                let mut out = b"\x1b[M".to_vec();
                for cp in [u64::from(32 + code), x.min(2014) + 33, y.min(2014) + 33] {
                    let c = char::from_u32(cp as u32).expect("below the surrogates");
                    out.extend(c.to_string().into_bytes());
                }
                out
            }
            F::Sgr => format!("\x1b[<{code};{};{}{fin}", x + 1, y + 1).into_bytes(),
            F::Urxvt => format!("\x1b[{};{};{}M", 32 + code, x + 1, y + 1).into_bytes(),
            F::SgrPixels => {
                let px = |v: f32| f64::from(v).round() as i32;
                format!("\x1b[<{code};{};{}{fin}", px(e.x), px(e.y)).into_bytes()
            }
        }
    }
}
