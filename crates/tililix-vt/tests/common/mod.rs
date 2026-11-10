//! Helpers shared by the Kitty integration tests.
#![allow(dead_code)]

use tililix_vt::snapshot::{KittyFrame, RenderHandle, Snapshot};
use tililix_vt::{enable_kitty_graphics, Terminal};

/// Cell size in px given to every test terminal.
pub const CELL: (u32, u32) = (10, 20);

/// A terminal, its render state and a persistent snapshot, refreshed like a draw does.
pub struct Rig {
    pub term: Terminal,
    render: RenderHandle,
    pub snap: Snapshot,
}

impl Rig {
    pub fn new(rows: usize, cols: usize) -> Self {
        let mut term = Terminal::new(rows, cols, 1_000).expect("terminal");
        enable_kitty_graphics(&mut term, 64 << 20).expect("kitty graphics");
        term.set_cell_size(CELL.0, CELL.1);
        let render = term.render_handle();
        Self {
            term,
            render,
            snap: Snapshot::new(),
        }
    }

    /// Feeds `bytes`, refreshes the snapshot, returns its Kitty frame.
    pub fn feed(&mut self, bytes: &[u8]) -> &KittyFrame {
        self.term.feed(bytes);
        self.refresh()
    }

    /// Refreshes the snapshot without feeding.
    pub fn refresh(&mut self) -> &KittyFrame {
        let mut guard = self.render.lock();
        self.term.begin_snapshot(&mut guard, &mut self.snap);
        guard.finish_snapshot(&mut self.snap);
        drop(guard);
        self.snap.kitty()
    }
}

pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(ALPHABET[(n >> (18 - 6 * i) & 0x3F) as usize])
            } else {
                '='
            });
        }
    }
    out
}

/// A Kitty transmission of `w`×`h` pixels (`bpp` bytes each, 3 or 4) with `keys`
/// (`a=T,i=…,q=2`, …), split in the protocol's 4096-byte base64 chunks.
pub fn transmit(keys: &str, w: u32, h: u32, bpp: usize, pixels: &[u8]) -> Vec<u8> {
    let b64 = base64(pixels);
    let chunks: Vec<&str> = b64
        .as_bytes()
        .chunks(4096)
        .map(|c| std::str::from_utf8(c).expect("base64 is ASCII"))
        .collect();
    let mut out = String::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        if i == 0 {
            out.push_str(&format!(
                "\x1b_G{keys},s={w},v={h},f={},m={more};{chunk}\x1b\\",
                bpp * 8
            ));
        } else {
            out.push_str(&format!("\x1b_Gm={more};{chunk}\x1b\\"));
        }
    }
    out.into_bytes()
}

/// `w`×`h` RGBA in three horizontal bands: red, green, blue (top to bottom).
pub fn bands(w: u32, h: u32) -> Vec<u8> {
    let third = (h / 3).max(1);
    (0..h)
        .flat_map(|y| {
            let colour: [u8; 4] = match y / third {
                0 => [255, 0, 0, 255],
                1 => [0, 255, 0, 255],
                _ => [0, 0, 255, 255],
            };
            std::iter::repeat_n(colour, w as usize).flatten()
        })
        .collect()
}
