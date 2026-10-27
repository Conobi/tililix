//! CPU glyph atlases of one registry entry: R8 coverage (text, sprites) and premultiplied RGBA8
//! (colour glyphs). They grow in place up to a cap and reset with a new epoch at the cap.
//! Owner thread only.

use etagere::{size2, BucketedAtlasAllocator};

use crate::types::{AtlasFormat, AtlasRect, AtlasView, GlyphBitmap, GlyphEntry};

/// Side of a new atlas, both formats, px (Ghostty's start size).
pub const ATLAS_START_SIDE: u32 = 512;
/// Largest R8 atlas side; also capped by `FontSystem::set_max_texture_size`.
pub const R8_CAP: u32 = 4096;
/// Largest RGBA atlas side; also capped by `FontSystem::set_max_texture_size`.
pub const RGBA_CAP: u32 = 2048;
/// Dirty rects logged before the log collapses into one whole-atlas rect.
pub(crate) const MAX_DIRTY_RECTS: usize = 1024;
/// Transparent gutter right of and below every entry, px: sampling never reads a neighbour.
const GUTTER: u32 = 1;
/// Largest side whatever cap is asked for: `AtlasRect` is u16 and etagere needs < u16::MAX.
const MAX_SIDE: u32 = 32_768;

/// What `AtlasPair::insert` did with a bitmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Insert {
    /// Written; the rect stays valid until the epoch of its atlas changes.
    Placed(GlyphEntry),
    /// Can never be placed (empty, over the cap, malformed, bearings beyond i16): cache the miss.
    Rejected,
    /// No room and this frame's reset is spent: draw nothing now, retry next frame.
    Skipped,
}

/// Bytes held now and the most ever held at once.
#[derive(Debug, Clone, Copy, Default)]
struct Meter {
    current: u64,
    peak: u64,
}

impl Meter {
    /// Counts a new buffer of `bytes`; the peak keeps the highest total ever held.
    fn alloc(&mut self, bytes: usize) {
        self.current += bytes as u64;
        self.peak = self.peak.max(self.current);
    }

    /// Uncounts a released buffer; never below zero.
    fn free(&mut self, bytes: usize) {
        self.current = self.current.saturating_sub(bytes as u64);
    }
}

/// One texture's pixels and packer. Rects never move until a reset.
struct Atlas {
    format: AtlasFormat,
    side: u32,
    cap: u32,
    /// The cap the atlas was built with; a texture limit never raises `cap` above it.
    base_cap: u32,
    allocator: BucketedAtlasAllocator,
    pixels: Vec<u8>,
    dirty: Vec<AtlasRect>,
    epoch: u32,
    modified: u64,
    /// Skipped glyphs this frame: the next `begin_frame` resets it.
    pending_reset: bool,
}

impl Atlas {
    /// An empty atlas at `start` px; the cap is clamped to 1..=32768 and the start to the cap.
    fn new(format: AtlasFormat, start: u32, cap: u32) -> Self {
        let cap = cap.clamp(1, MAX_SIDE);
        let side = start.clamp(1, cap);
        Atlas {
            format,
            side,
            cap,
            base_cap: cap,
            allocator: allocator(side),
            pixels: vec![0; area(side, format)],
            dirty: Vec::new(),
            epoch: 0,
            modified: 0,
            pending_reset: false,
        }
    }

    /// Packs and writes `bitmap` (gutter included in the packed size); None when full.
    fn try_place(&mut self, bitmap: &GlyphBitmap) -> Option<AtlasRect> {
        let size = size2(
            i32::try_from(bitmap.width + GUTTER).ok()?,
            i32::try_from(bitmap.height + GUTTER).ok()?,
        );
        let at = self.allocator.allocate(size)?.rectangle.min;
        let rect = AtlasRect {
            x: u16::try_from(at.x).ok()?,
            y: u16::try_from(at.y).ok()?,
            w: u16::try_from(bitmap.width).ok()?,
            h: u16::try_from(bitmap.height).ok()?,
        };
        self.write(rect, &bitmap.pixels);
        Some(rect)
    }

    /// Copies `src` (tightly packed rows of `rect.w` pixels) into `rect`, logs it dirty and
    /// bumps `modified`. `rect` must lie inside the atlas; rows outside are dropped.
    fn write(&mut self, rect: AtlasRect, src: &[u8]) {
        let bpp = self.format.bytes_per_pixel();
        let row_len = usize::from(rect.w) * bpp;
        let side = self.side as usize;
        for (row, line) in src.chunks_exact(row_len).enumerate() {
            let start = ((usize::from(rect.y) + row) * side + usize::from(rect.x)) * bpp;
            if let Some(dst) = self.pixels.get_mut(start..start + row_len) {
                dst.copy_from_slice(line);
            }
        }
        self.log_dirty(rect);
        self.modified += 1;
    }

    /// Doubles the side (up to the cap) in place: the packer keeps every rect and the pixels are
    /// copied at the same coordinates, so no instance data goes stale. The log is cleared: the
    /// GL side sees the new side and uploads everything.
    fn grow(&mut self, meter: &mut Meter) {
        let bpp = self.format.bytes_per_pixel();
        let new_side = (self.side * 2).min(self.cap);
        let mut pixels = vec![0; area(new_side, self.format)];
        meter.alloc(pixels.len());
        let (old_row, new_row) = (self.side as usize * bpp, new_side as usize * bpp);
        for (y, row) in self.pixels.chunks_exact(old_row).enumerate() {
            if let Some(dst) = pixels.get_mut(y * new_row..y * new_row + old_row) {
                dst.copy_from_slice(row);
            }
        }
        self.allocator.grow(size2(new_side as i32, new_side as i32));
        let old = std::mem::replace(&mut self.pixels, pixels);
        meter.free(old.len());
        self.side = new_side;
        self.dirty.clear();
        self.modified += 1;
    }

    /// Empties the atlas at its current side and takes `epoch`: every rect handed out is stale.
    fn reset(&mut self, epoch: u32) {
        self.allocator.clear();
        self.pixels.fill(0);
        self.dirty.clear();
        self.epoch = epoch;
        self.modified += 1;
        self.pending_reset = false;
    }

    /// Sets the cap to min(the build cap, `px`); true when the current side no longer fits.
    fn limit(&mut self, px: u32) -> bool {
        self.cap = self.base_cap.min(px.clamp(1, MAX_SIDE));
        self.side > self.cap
    }

    /// Logs `rect`; past `MAX_DIRTY_RECTS` the log becomes the whole atlas (one upload).
    fn log_dirty(&mut self, rect: AtlasRect) {
        let side = u16::try_from(self.side).unwrap_or(u16::MAX);
        let whole = AtlasRect {
            x: 0,
            y: 0,
            w: side,
            h: side,
        };
        if self.dirty.first() == Some(&whole) {
            return;
        }
        if self.dirty.len() >= MAX_DIRTY_RECTS {
            self.dirty.clear();
            self.dirty.push(whole);
        } else {
            self.dirty.push(rect);
        }
    }

    /// Borrowed view for upload; valid until the next mutation.
    fn view(&self) -> AtlasView<'_> {
        AtlasView {
            format: self.format,
            side: self.side,
            pixels: &self.pixels,
            dirty: &self.dirty,
            epoch: self.epoch,
            modified: self.modified,
        }
    }
}

/// An empty packer for a `side × side` atlas; `side` ≤ 32768, so the cast cannot wrap.
fn allocator(side: u32) -> BucketedAtlasAllocator {
    let side = side as i32;
    BucketedAtlasAllocator::new(size2(side, side))
}

/// Bytes of a `side × side` atlas of `format`.
fn area(side: u32, format: AtlasFormat) -> usize {
    side as usize * side as usize * format.bytes_per_pixel()
}

/// The bitmap's (left, top) as stored in a `GlyphEntry`; None when either exceeds i16.
fn bearings(bitmap: &GlyphBitmap) -> Option<(i16, i16)> {
    Some((
        i16::try_from(bitmap.left).ok()?,
        i16::try_from(bitmap.top).ok()?,
    ))
}

/// The two atlases of one registry entry. They share an epoch clock (any reset changes
/// `epoch()`), a memory meter and the one reset a frame may spend. Owner thread only.
pub(crate) struct AtlasPair {
    r8: Atlas,
    rgba: Atlas,
    clock: u32,
    meter: Meter,
    reset_allowed: bool,
    overflow_logged: bool,
    growths: u32,
    resets: u32,
}

impl Default for AtlasPair {
    fn default() -> Self {
        Self::new()
    }
}

impl AtlasPair {
    /// Both atlases at `ATLAS_START_SIDE`, capped at `R8_CAP` and `RGBA_CAP`.
    pub(crate) fn new() -> Self {
        Self::with_sides(ATLAS_START_SIDE, R8_CAP, RGBA_CAP)
    }

    /// Start side and caps in px (the start is clamped to each cap); small sides keep tests fast.
    pub(crate) fn with_sides(start: u32, r8_cap: u32, rgba_cap: u32) -> Self {
        let r8 = Atlas::new(AtlasFormat::R8, start, r8_cap);
        let rgba = Atlas::new(AtlasFormat::Rgba8, start, rgba_cap);
        let mut meter = Meter::default();
        meter.alloc(r8.pixels.len());
        meter.alloc(rgba.pixels.len());
        AtlasPair {
            r8,
            rgba,
            clock: 0,
            meter,
            reset_allowed: true,
            overflow_logged: false,
            growths: 0,
            resets: 0,
        }
    }

    /// Starts a frame: re-arms the one reset a frame may spend, then resets every atlas that
    /// skipped glyphs last frame (spending it), so this frame starts from an empty atlas.
    pub(crate) fn begin_frame(&mut self) {
        self.reset_allowed = true;
        self.overflow_logged = false;
        for format in [AtlasFormat::R8, AtlasFormat::Rgba8] {
            if self.atlas(format).pending_reset {
                self.reset(format);
                self.reset_allowed = false;
            }
        }
    }

    /// Places `bitmap` in the atlas of its format: grows it when full, resets it at the cap
    /// once per frame, then skips. Ends: growth stops at the cap and a frame resets at most once.
    pub(crate) fn insert(&mut self, bitmap: &GlyphBitmap) -> Insert {
        let Some((left, top)) = self.admissible(bitmap) else {
            return Insert::Rejected;
        };
        let format = bitmap.format;
        loop {
            let (atlas, meter) = self.parts(format);
            if let Some(rect) = atlas.try_place(bitmap) {
                return Insert::Placed(GlyphEntry {
                    rect,
                    left,
                    top,
                    format,
                });
            }
            if atlas.side < atlas.cap {
                atlas.grow(meter);
                self.growths += 1;
                continue;
            }
            if self.reset_allowed {
                self.reset_allowed = false;
                self.reset(format);
                continue;
            }
            self.atlas_mut(format).pending_reset = true;
            if !self.overflow_logged {
                self.overflow_logged = true;
                log::warn!(
                    "{format:?} glyph atlas is full again after this frame's reset; \
                     skipping glyphs until the next frame"
                );
            }
            return Insert::Skipped;
        }
    }

    /// Bearings of a bitmap that can ever be placed: non-empty, pixel count matching size and
    /// format, size plus gutter within the cap, bearings within i16.
    fn admissible(&self, bitmap: &GlyphBitmap) -> Option<(i16, i16)> {
        let cap = self.atlas(bitmap.format).cap;
        let fits = |v: u32| v > 0 && v.checked_add(GUTTER).is_some_and(|v| v <= cap);
        let len = (bitmap.width as usize)
            .checked_mul(bitmap.height as usize)?
            .checked_mul(bitmap.format.bytes_per_pixel())?;
        (fits(bitmap.width) && fits(bitmap.height) && bitmap.pixels.len() == len).then_some(())?;
        bearings(bitmap)
    }

    /// Caps both atlases at min(their build cap, `px`), the GL side's largest texture. An atlas
    /// already larger is emptied at the new cap with a new epoch: its texture cannot exist.
    pub(crate) fn limit_side(&mut self, px: u32) {
        for format in [AtlasFormat::R8, AtlasFormat::Rgba8] {
            if self.atlas_mut(format).limit(px) {
                self.shrink(format);
            }
        }
    }

    /// Replaces an oversized atlas by an empty one at its cap, with the next epoch.
    fn shrink(&mut self, format: AtlasFormat) {
        self.clock = self.clock.wrapping_add(1);
        let epoch = self.clock;
        let (atlas, meter) = self.parts(format);
        let side = atlas.cap;
        let pixels = vec![0; area(side, atlas.format)];
        meter.alloc(pixels.len());
        let old = std::mem::replace(&mut atlas.pixels, pixels);
        meter.free(old.len());
        atlas.side = side;
        atlas.allocator = allocator(side);
        atlas.reset(epoch);
        self.resets += 1;
    }

    /// Resets one atlas with the next tick of the shared clock.
    fn reset(&mut self, format: AtlasFormat) {
        self.clock = self.clock.wrapping_add(1);
        let epoch = self.clock;
        self.atlas_mut(format).reset(epoch);
        self.resets += 1;
    }

    /// Max of both atlases' epochs; one clock feeds both, so any reset changes it.
    pub(crate) fn epoch(&self) -> u32 {
        self.r8.epoch.max(self.rgba.epoch)
    }

    /// The CPU atlas as the GL side uploads it.
    pub(crate) fn view(&self, format: AtlasFormat) -> AtlasView<'_> {
        self.atlas(format).view()
    }

    /// Clears the dirty log once the GL side uploaded it.
    pub(crate) fn mark_synced(&mut self, format: AtlasFormat) {
        self.atlas_mut(format).dirty.clear();
    }

    /// (current, peak) bytes of both pixel buffers; a growth counts its old and new buffer.
    pub(crate) fn memory(&self) -> (u64, u64) {
        (self.meter.current, self.meter.peak)
    }

    /// (growths, resets) since the last call.
    pub(crate) fn take_counts(&mut self) -> (u32, u32) {
        (
            std::mem::take(&mut self.growths),
            std::mem::take(&mut self.resets),
        )
    }

    /// The atlas of `format` overflowed after this frame's reset: every insert into it skips
    /// until `begin_frame`, so callers need not rasterise for it.
    pub(crate) fn skipping(&self, format: AtlasFormat) -> bool {
        self.atlas(format).pending_reset
    }

    /// Largest side of the atlas holding `format`, px.
    pub(crate) fn cap(&self, format: AtlasFormat) -> u32 {
        self.atlas(format).cap
    }

    /// The atlas of `format` and the shared meter, borrowed together for a growth or shrink.
    fn parts(&mut self, format: AtlasFormat) -> (&mut Atlas, &mut Meter) {
        match format {
            AtlasFormat::R8 => (&mut self.r8, &mut self.meter),
            AtlasFormat::Rgba8 => (&mut self.rgba, &mut self.meter),
        }
    }

    /// The atlas holding bitmaps of `format`.
    fn atlas(&self, format: AtlasFormat) -> &Atlas {
        match format {
            AtlasFormat::R8 => &self.r8,
            AtlasFormat::Rgba8 => &self.rgba,
        }
    }

    /// Mutable form of `atlas`.
    fn atlas_mut(&mut self, format: AtlasFormat) -> &mut Atlas {
        match format {
            AtlasFormat::R8 => &mut self.r8,
            AtlasFormat::Rgba8 => &mut self.rgba,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::font::fonts::{font_common, FaceSet};
    use crate::font::raster::rasterize;
    use crate::types::{
        CellMetrics, FontId, FontRenderOptions, FontSpec, FontStyle, GlyphFlags, GlyphKey,
        HintStyle,
    };

    /// An R8 bitmap of `w × h` filled with `value`.
    fn r8(w: u32, h: u32, value: u8) -> GlyphBitmap {
        GlyphBitmap {
            format: AtlasFormat::R8,
            width: w,
            height: h,
            left: 0,
            top: -(h as i32),
            pixels: vec![value; (w * h) as usize],
        }
    }

    /// An opaque white RGBA bitmap of `w × h`.
    fn rgba(w: u32, h: u32) -> GlyphBitmap {
        GlyphBitmap {
            format: AtlasFormat::Rgba8,
            width: w,
            height: h,
            left: 0,
            top: -(h as i32),
            pixels: vec![255; (w * h * 4) as usize],
        }
    }

    fn placed(outcome: Insert) -> GlyphEntry {
        match outcome {
            Insert::Placed(entry) => entry,
            other => panic!("expected Placed, got {other:?}"),
        }
    }

    /// Pixel (x, y) of the R8 atlas.
    fn texel(pair: &AtlasPair, x: u16, y: u16) -> u8 {
        let view = pair.view(AtlasFormat::R8);
        view.pixels[usize::from(y) * view.side as usize + usize::from(x)]
    }

    /// The rect grown by the 1 px gutter right and below.
    fn with_gutter(r: AtlasRect) -> (u32, u32, u32, u32) {
        (
            u32::from(r.x),
            u32::from(r.y),
            u32::from(r.x) + u32::from(r.w) + 1,
            u32::from(r.y) + u32::from(r.h) + 1,
        )
    }

    #[test]
    fn writes_are_logged_as_dirty_rects() {
        let mut pair = AtlasPair::new();
        let a = placed(pair.insert(&r8(10, 12, 7)));
        let b = placed(pair.insert(&r8(5, 5, 9)));
        let view = pair.view(AtlasFormat::R8);
        assert_eq!(view.side, ATLAS_START_SIDE);
        assert_eq!(view.dirty.to_vec(), vec![a.rect, b.rect]);
        assert_eq!(view.modified, 2);
        assert_eq!(view.epoch, 0);
        assert_eq!((a.rect.w, a.rect.h), (10, 12));
        assert_eq!(texel(&pair, a.rect.x, a.rect.y), 7);
        assert_eq!(texel(&pair, a.rect.x + 9, a.rect.y + 11), 7);
        pair.mark_synced(AtlasFormat::R8);
        assert!(pair.view(AtlasFormat::R8).dirty.is_empty());
        let c = placed(pair.insert(&r8(3, 3, 1)));
        assert_eq!(pair.view(AtlasFormat::R8).dirty.to_vec(), vec![c.rect]);
        assert!(
            pair.view(AtlasFormat::Rgba8).dirty.is_empty(),
            "the other atlas is untouched"
        );
    }

    #[test]
    fn entries_carry_bearings_and_format() {
        let mut pair = AtlasPair::new();
        let mut bitmap = rgba(4, 6);
        bitmap.left = -3;
        bitmap.top = -11;
        let entry = placed(pair.insert(&bitmap));
        assert_eq!(
            (entry.left, entry.top, entry.format),
            (-3, -11, AtlasFormat::Rgba8)
        );
        let view = pair.view(AtlasFormat::Rgba8);
        let at = (usize::from(entry.rect.y) * view.side as usize + usize::from(entry.rect.x)) * 4;
        assert_eq!(&view.pixels[at..at + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn entries_keep_a_transparent_gutter() {
        let mut pair = AtlasPair::new();
        let rects: Vec<AtlasRect> = (0..30)
            .map(|_| placed(pair.insert(&r8(7, 9, 255))).rect)
            .collect();
        for (i, a) in rects.iter().enumerate() {
            let (ax0, ay0, ax1, ay1) = with_gutter(*a);
            for b in &rects[i + 1..] {
                let (bx0, by0, bx1, by1) = with_gutter(*b);
                assert!(
                    ax1 <= bx0 || bx1 <= ax0 || ay1 <= by0 || by1 <= ay0,
                    "{a:?} touches {b:?}"
                );
            }
            assert_eq!(texel(&pair, a.x + a.w, a.y), 0, "gutter right of {a:?}");
        }
    }

    #[test]
    fn a_fresh_pair_reports_its_buffers() {
        let pair = AtlasPair::with_sides(64, 256, 256);
        let bytes = 64 * 64 + 64 * 64 * 4;
        assert_eq!(pair.memory(), (bytes, bytes));
        assert_eq!(pair.epoch(), 0);
    }

    #[test]
    fn growth_keeps_every_rect_in_place() {
        let mut pair = AtlasPair::with_sides(64, 256, 256);
        let mut entries = Vec::new();
        for _ in 0..100 {
            entries.push(placed(pair.insert(&r8(20, 20, 200))));
            if pair.view(AtlasFormat::R8).side > 64 {
                break;
            }
        }
        let view = pair.view(AtlasFormat::R8);
        assert_eq!(view.side, 128);
        assert_eq!(view.pixels.len(), 128 * 128);
        assert_eq!(view.epoch, 0, "a growth is not a reset");
        assert_eq!(
            view.dirty.to_vec(),
            vec![entries.last().expect("placed").rect],
            "a growth clears the log (full upload); the glyph placed after it is logged"
        );
        for e in &entries {
            for dy in 0..20 {
                for dx in 0..20 {
                    assert_eq!(texel(&pair, e.rect.x + dx, e.rect.y + dy), 200, "{e:?}");
                }
            }
        }
        assert_eq!(
            pair.memory(),
            (128 * 128 + 64 * 64 * 4, 64 * 64 + 128 * 128 + 64 * 64 * 4)
        );
        assert_eq!(pair.take_counts(), (1, 0));
        assert_eq!(pair.take_counts(), (0, 0), "drained");
    }

    fn disjoint(a: AtlasRect, b: AtlasRect) -> bool {
        let (ax0, ay0, ax1, ay1) = with_gutter(a);
        let (bx0, by0, bx1, by1) = with_gutter(b);
        ax1 <= bx0 || bx1 <= ax0 || ay1 <= by0 || by1 <= ay0
    }

    #[test]
    fn a_reset_at_the_cap_clears_the_atlas_and_bumps_the_epoch() {
        let mut pair = AtlasPair::with_sides(64, 64, 64);
        pair.begin_frame();
        let mut before = Vec::new();
        let mut after = None;
        for _ in 0..10 {
            let entry = placed(pair.insert(&r8(30, 30, 50)));
            if pair.epoch() > 0 {
                after = Some(entry);
                break;
            }
            before.push(entry);
        }
        let after = after.expect("the atlas filled up and reset");
        let view = pair.view(AtlasFormat::R8);
        assert_eq!((view.side, view.epoch, pair.epoch()), (64, 1, 1));
        assert_eq!(
            view.dirty.to_vec(),
            vec![after.rect],
            "only the write after the reset is logged"
        );
        for old in before.iter().filter(|old| disjoint(old.rect, after.rect)) {
            assert_eq!(
                texel(&pair, old.rect.x, old.rect.y),
                0,
                "{old:?} was cleared"
            );
        }
        assert_eq!(
            pair.view(AtlasFormat::Rgba8).epoch,
            0,
            "the RGBA atlas did not reset"
        );
        assert_eq!(pair.take_counts(), (0, 1));
    }

    #[test]
    fn a_second_overflow_in_a_frame_skips_without_looping() {
        let mut pair = AtlasPair::with_sides(64, 64, 64);
        pair.begin_frame();
        let outcomes: Vec<Insert> = (0..20).map(|i| pair.insert(&r8(30, 30, i + 1))).collect();
        let first_skip = outcomes
            .iter()
            .position(|o| *o == Insert::Skipped)
            .expect("twenty 31 px glyphs overflow a 64 px atlas twice");
        assert!(outcomes[..first_skip]
            .iter()
            .all(|o| matches!(o, Insert::Placed(_))));
        assert!(
            outcomes[first_skip..].iter().all(|o| *o == Insert::Skipped),
            "skips until the frame ends"
        );
        assert_eq!(pair.epoch(), 1, "one reset this frame");
        assert_eq!(pair.take_counts(), (0, 1));

        pair.begin_frame();
        assert_eq!(
            pair.epoch(),
            2,
            "the frame after a skip starts from an empty atlas"
        );
        assert_eq!(pair.take_counts(), (0, 1));
        let mut second = Vec::new();
        for _ in 0..20 {
            second.push(pair.insert(&r8(30, 30, 1)));
        }
        assert!(matches!(second[0], Insert::Placed(_)));
        assert!(
            second.contains(&Insert::Skipped),
            "begin_frame spent this frame's reset"
        );
        assert_eq!(pair.epoch(), 2);
    }

    #[test]
    fn a_reset_of_either_atlas_changes_the_pair_epoch() {
        let mut pair = AtlasPair::with_sides(64, 64, 64);
        pair.begin_frame();
        while pair.view(AtlasFormat::R8).epoch == 0 {
            placed(pair.insert(&r8(30, 30, 1)));
        }
        pair.begin_frame();
        while pair.view(AtlasFormat::Rgba8).epoch == 0 {
            placed(pair.insert(&rgba(30, 30)));
        }
        assert_eq!(pair.view(AtlasFormat::R8).epoch, 1);
        assert_eq!(pair.view(AtlasFormat::Rgba8).epoch, 2);
        assert_eq!(pair.epoch(), 2);
    }

    #[test]
    fn bitmaps_that_can_never_fit_are_rejected() {
        let mut pair = AtlasPair::with_sides(64, 128, 64);
        assert_eq!(
            pair.insert(&r8(128, 4, 1)),
            Insert::Rejected,
            "no room for the gutter"
        );
        assert!(matches!(pair.insert(&r8(127, 4, 1)), Insert::Placed(_)));
        assert_eq!(pair.insert(&rgba(64, 4)), Insert::Rejected);
        assert_eq!(pair.insert(&r8(0, 4, 1)), Insert::Rejected);
        let mut short = r8(4, 4, 1);
        short.pixels.pop();
        assert_eq!(
            pair.insert(&short),
            Insert::Rejected,
            "pixel count must match the size"
        );
        let mut far = r8(4, 4, 1);
        far.left = i32::from(i16::MAX) + 1;
        assert_eq!(pair.insert(&far), Insert::Rejected, "bearings must fit i16");
        assert_eq!(
            pair.take_counts(),
            (1, 0),
            "only the 127 px glyph grew the atlas; nothing reset"
        );
    }

    #[test]
    fn a_long_dirty_log_collapses_to_the_whole_atlas() {
        let mut pair = AtlasPair::new();
        for _ in 0..=MAX_DIRTY_RECTS {
            placed(pair.insert(&r8(2, 2, 1)));
        }
        let side = pair.view(AtlasFormat::R8).side as u16;
        let whole = vec![AtlasRect {
            x: 0,
            y: 0,
            w: side,
            h: side,
        }];
        assert_eq!(pair.view(AtlasFormat::R8).dirty.to_vec(), whole);
        placed(pair.insert(&r8(2, 2, 1)));
        assert_eq!(pair.view(AtlasFormat::R8).dirty.to_vec(), whole);
    }

    /// Pango's unknown-glyph flag: the glyph id of a codepoint no face covers (drawn as a hex box).
    const PANGO_GLYPH_UNKNOWN_FLAG: u32 = 0x1000_0000;

    /// Worst-case screen at 72 pt, scale 2: no CJK face is bundled, so every ideograph is a distinct
    /// hex box with real ink; two-cell colour glyphs are synthetic bitmaps of an emoji's footprint
    /// (the bundled emoji subset is too small to fill an atlas). Both atlases reach their cap and
    /// reset; CPU memory stays within 32 MiB steady and 36 MiB at the peak of a growth.
    #[test]
    fn atlas_caps() {
        const MIB: u64 = 1024 * 1024;
        const SCREENS: usize = 6;
        const TOFU_PER_SCREEN: usize = 200;
        const EMOJI_PER_SCREEN: usize = 30;
        font_common::init();
        let ctx = font_common::context(2.0);
        let spec = FontSpec::new(
            "Fira Mono",
            72.0,
            96.0,
            2.0,
            FontRenderOptions {
                hint_style: HintStyle::Slight,
            },
        );
        let metrics = CellMetrics::measure(&ctx, &spec).expect("bundled font measures");
        let font = ctx
            .load_font(FaceSet::new(&spec).description(FontStyle::Regular))
            .expect("bundled font loads");
        let emoji = rgba(2 * metrics.width, metrics.height);
        let mut codepoints = 0x4E00_u32..;
        let mut pair = AtlasPair::new();
        for _ in 0..SCREENS {
            pair.begin_frame();
            for _ in 0..TOFU_PER_SCREEN {
                let cp = codepoints.next().expect("endless range");
                let key = GlyphKey {
                    font: FontId(0),
                    glyph: PANGO_GLYPH_UNKNOWN_FLAG | cp,
                    flags: GlyphFlags::empty(),
                    constraint: 0,
                };
                let bitmap =
                    rasterize(&font, key, &metrics, R8_CAP - 1).expect("a hex box has ink");
                let _ = pair.insert(&bitmap);
                assert!(
                    pair.memory().0 <= 32 * MIB,
                    "steady memory {}",
                    pair.memory().0
                );
            }
            for _ in 0..EMOJI_PER_SCREEN {
                let _ = pair.insert(&emoji);
                assert!(
                    pair.memory().0 <= 32 * MIB,
                    "steady memory {}",
                    pair.memory().0
                );
            }
        }
        let (r8, rgba_view) = (pair.view(AtlasFormat::R8), pair.view(AtlasFormat::Rgba8));
        assert_eq!((r8.side, rgba_view.side), (R8_CAP, RGBA_CAP));
        assert!(
            r8.epoch > 0 && rgba_view.epoch > 0,
            "both atlases reset at their cap"
        );
        let (current, peak) = pair.memory();
        assert_eq!(
            current,
            u64::from(R8_CAP).pow(2) + u64::from(RGBA_CAP).pow(2) * 4
        );
        assert!(peak <= 36 * MIB, "peak {peak}");
    }

    #[test]
    fn a_texture_limit_caps_growth_and_empties_larger_atlases() {
        let mut pair = AtlasPair::with_sides(64, 256, 256);
        for _ in 0..100 {
            placed(pair.insert(&r8(20, 20, 1)));
            if pair.view(AtlasFormat::R8).side == 256 {
                break;
            }
        }
        assert_eq!(pair.view(AtlasFormat::R8).side, 256);
        pair.limit_side(128);
        assert_eq!(
            (pair.cap(AtlasFormat::R8), pair.cap(AtlasFormat::Rgba8)),
            (128, 128)
        );
        let view = pair.view(AtlasFormat::R8);
        assert_eq!(
            (view.side, view.epoch),
            (128, 1),
            "emptied at the new cap with a new epoch"
        );
        assert!(view.pixels.iter().all(|&p| p == 0) && view.dirty.is_empty());
        let rgba_view = pair.view(AtlasFormat::Rgba8);
        assert_eq!(
            (rgba_view.side, rgba_view.epoch),
            (64, 0),
            "an atlas within the limit is untouched"
        );
        assert_eq!(pair.memory().0, 128 * 128 + 64 * 64 * 4);
        pair.limit_side(10_000);
        assert_eq!(
            (pair.cap(AtlasFormat::R8), pair.cap(AtlasFormat::Rgba8)),
            (256, 256),
            "never above the caps the pair was built with"
        );
    }
}
