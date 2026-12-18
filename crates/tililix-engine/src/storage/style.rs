//! Colours, attributes and the interned `Style`, plus the pen that holds one across sweeps.

use std::num::NonZeroU64;

use super::hash::{fold, splitmix, K1, K2, K3, STEP};
use super::tables::Tables;

/// A foreground, background or underline colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub enum Color {
    /// The theme's own colour for the role.
    #[default]
    Default,
    /// An entry of the 256-colour palette.
    Palette(u8),
    /// A 24-bit colour.
    Rgb(u8, u8, u8),
}

impl Color {
    /// `Rgb` mapped to the nearest `Palette` entry of `16..=255`; every other colour unchanged.
    #[must_use]
    pub fn quantised(self) -> Color {
        match self {
            Color::Rgb(r, g, b) => Color::Palette(nearest_palette(r, g, b)),
            other => other,
        }
    }
}

/// The nearest xterm entry in `16..=255` (6x6x6 cube, then 24 greys) by squared RGB distance.
///
/// The 16 theme colours are skipped because their RGB values belong to the theme. Ties go to
/// the cube, then to the lower index.
#[allow(clippy::arithmetic_side_effects)]
// Reviewed island: every operand is at most 255, indices stay in 16..=255 and a squared
// distance is at most 3 * 255 * 255 = 195,075, so nothing overflows `u8` or `u32`.
pub fn nearest_palette(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    // Each channel's nearest cube level is independent (the distance is a sum over channels); a tie between
    // two levels goes to the lower, which is also the first the exhaustive scan in index order would take.
    // The midpoints of the levels are 47.5, 115, 155, 195 and 235: a value at or above these starts the next.
    const STARTS: [u8; 5] = [48, 116, 156, 196, 236];
    let level = |v: u8| STARTS.iter().filter(|&&s| v >= s).count();
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let d = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
    let at = |i: usize| LEVELS.get(i).copied().unwrap_or(255);
    let cube = d(r, at(ri)) + d(g, at(gi)) + d(b, at(bi));
    let mut best = (cube, 16 + (ri * 36 + gi * 6 + bi) as u8);
    // The grey ramp 8, 18, ..., 238: the squared distance to a grey is convex in its level, so the best step
    // is next to the channels' mean.
    let sum = i32::from(r) + i32::from(g) + i32::from(b);
    let low = (sum - 24).div_euclid(30).clamp(0, 23);
    for step in [low, (low + 1).min(23)] {
        let level = u8::try_from(8 + 10 * step).unwrap_or(238);
        let score = d(r, level) + d(g, level) + d(b, level);
        if score < best.0 {
            best = (score, 232 + u8::try_from(step).unwrap_or(0));
        }
    }
    best.1
}

/// The shape of an underline.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Underline {
    /// No underline.
    None,
    /// One line.
    Single,
    /// Two lines.
    Double,
    /// A wavy line.
    Curly,
    /// A dotted line.
    Dotted,
    /// A dashed line.
    Dashed,
}

const BOLD: u16 = 0x0001;
const FAINT: u16 = 0x0002;
const ITALIC: u16 = 0x0004;
const UNDERLINE_MASK: u16 = 0x0038;
const UNDERLINE_SHIFT: u32 = 3;
const BLINK: u16 = 0x0040;
const INVERSE: u16 = 0x0080;
const INVISIBLE: u16 = 0x0100;
const STRIKE: u16 = 0x0200;
const OVERLINE: u16 = 0x0400;

macro_rules! attr_flags {
    ($($get:ident, $with:ident, $bit:expr, $what:literal;)*) => {$(
        #[doc = concat!("Whether the ", $what, " flag is set.")]
        pub const fn $get(self) -> bool {
            self.0 & $bit != 0
        }

        #[doc = concat!("The attributes with the ", $what, " flag set or cleared.")]
        #[must_use]
        pub const fn $with(self, on: bool) -> Attrs {
            Attrs(if on { self.0 | $bit } else { self.0 & !$bit })
        }
    )*};
}

/// Text attributes: eight flags and an underline kind packed in 16 bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Attrs(u16);

impl Attrs {
    attr_flags! {
        bold, with_bold, BOLD, "bold";
        faint, with_faint, FAINT, "faint";
        italic, with_italic, ITALIC, "italic";
        blink, with_blink, BLINK, "blink";
        inverse, with_inverse, INVERSE, "inverse";
        invisible, with_invisible, INVISIBLE, "invisible";
        strike, with_strike, STRIKE, "strike";
        overline, with_overline, OVERLINE, "overline";
    }

    /// The underline kind.
    pub fn underline(self) -> Underline {
        match (self.0 & UNDERLINE_MASK).wrapping_shr(UNDERLINE_SHIFT) {
            1 => Underline::Single,
            2 => Underline::Double,
            3 => Underline::Curly,
            4 => Underline::Dotted,
            5 => Underline::Dashed,
            _ => Underline::None,
        }
    }

    /// The attributes with the underline kind replaced.
    #[must_use]
    pub fn with_underline(self, kind: Underline) -> Attrs {
        Attrs((self.0 & !UNDERLINE_MASK) | (kind as u16).wrapping_shl(UNDERLINE_SHIFT))
    }

    /// The raw 16 bits (flags and underline kind), for the frozen block format.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Rebuilds attributes from [`Attrs::bits`]; `None` for a reserved bit or an underline kind above 5.
    pub fn from_bits(bits: u16) -> Option<Attrs> {
        const KNOWN: u16 = BOLD
            | FAINT
            | ITALIC
            | UNDERLINE_MASK
            | BLINK
            | INVERSE
            | INVISIBLE
            | STRIKE
            | OVERLINE;
        let kind = (bits & UNDERLINE_MASK).wrapping_shr(UNDERLINE_SHIFT);
        (bits & !KNOWN == 0 && kind <= 5).then_some(Attrs(bits))
    }
}

/// A hyperlink handle owned by the link table; 0 means none.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct LinkId(u32);

impl LinkId {
    /// No link.
    pub const NONE: LinkId = LinkId(0);

    /// The raw number.
    pub const fn get(self) -> u32 {
        self.0
    }

    pub(crate) const fn from_raw(raw: u32) -> LinkId {
        LinkId(raw)
    }
}

/// Everything that colours a cell. The link is part of the style so a cell stays 8 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    /// Foreground colour.
    pub fg: Color,
    /// Background colour.
    pub bg: Color,
    /// Underline colour.
    pub underline_color: Color,
    /// Attribute flags and underline kind.
    pub attrs: Attrs,
    /// The hyperlink the cell belongs to.
    pub link: LinkId,
}

impl Color {
    /// The colour in 32 bits, injectively: tag in the top byte, payload below.
    const fn packed(self) -> u32 {
        match self {
            Color::Default => 0,
            Color::Palette(n) => 0x0100_0000 | n as u32,
            Color::Rgb(r, g, b) => 0x0200_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32,
        }
    }
}

impl Style {
    /// The style as three words, injectively: colours, underline colour and attributes, then the link.
    pub(crate) fn words(&self) -> [u64; 3] {
        [
            u64::from(self.fg.packed()) << 32 | u64::from(self.bg.packed()),
            u64::from(self.underline_color.packed()) << 32 | u64::from(self.attrs.bits()),
            u64::from(self.link.get()),
        ]
    }
}

/// Hashes the three words instead of the derive's field-by-field writes.
impl std::hash::Hash for Style {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for word in self.words() {
            state.write_u64(word);
        }
    }
}

/// The secret that keys [`style_core`]; derived from the host seed, never zero.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct CoreKey(NonZeroU64);

impl CoreKey {
    /// The key of `seed`; every seed gives a usable key.
    pub(crate) fn from_seed(seed: u64) -> CoreKey {
        CoreKey(NonZeroU64::new(splitmix(seed ^ K3) | 1).unwrap_or(NonZeroU64::MIN))
    }
}

/// The seeded hash of everything in `style` but its link: shared by the live style index and the freeze
/// palette, so one style is hashed once per interning.
pub(crate) fn style_core(style: &Style, key: CoreKey) -> u64 {
    let [w0, w1, _link] = style.words();
    fold(fold(key.0.get() ^ w0, K1).wrapping_add(STEP) ^ w1, K2)
}

/// A style-table index. 0 is the default style and is always valid; other ids are issued by `Tables`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct StyleId(u16);

impl StyleId {
    /// The default style.
    pub const DEFAULT: StyleId = StyleId(0);

    /// The raw number.
    pub const fn get(self) -> u16 {
        self.0
    }

    pub(crate) const fn from_raw(raw: u16) -> StyleId {
        StyleId(raw)
    }
}

/// The text of a hyperlink the pen opened, kept so it can be interned again after a sweep.
#[derive(Clone, Debug)]
struct LinkPayload {
    id: Option<Box<str>>,
    uri: Box<str>,
}

/// Holds a `Style` value across sweeps and hands out its id.
///
/// Ids are only valid for one table epoch, so external holders (the cursor pen, saved cursors) keep
/// the style and let the pen intern it again after a sweep or a reset. A hyperlink is held as its
/// text, never as a bare `LinkId`: a sweep may free the id and another link may reuse it, so after
/// an epoch change the pen interns the link again from its text, and drops it if the table refuses.
#[derive(Clone, Debug)]
pub struct StylePen {
    style: Style,
    link: Option<LinkPayload>,
    link_epoch: u64,
    /// The interned id, its epoch, and whether it names exactly `style` (not a degrade).
    cache: Option<(StyleId, u64, bool)>,
    /// The last few exact ids this pen issued, valid while `memo_epoch` is the tables' epoch: a pen going back to
    /// a style it just had (SGR 0 after each word) skips the interning.
    memo: [Option<(Style, StyleId)>; MEMO_SLOTS],
    memo_epoch: u64,
}

/// How many styles a pen remembers ids for: a direct-mapped table, one compare per lookup, a power of two.
const MEMO_SLOTS: usize = 8;

/// The memo slot of a style: a multiplicative mix of its colours and attributes. Collisions only evict.
// Inlined: it runs once per style change, and a call costs as much as its few instructions.
#[inline(always)]
fn memo_slot(style: &Style) -> usize {
    let mix = style.fg.packed()
        ^ style.bg.packed().rotate_left(13)
        ^ u32::from(style.attrs.bits()).rotate_left(5);
    // The top bits of the product are the well-mixed ones; `MEMO_SLOTS` is a power of two.
    mix.wrapping_mul(0x9E37_79B1)
        .wrapping_shr(32u32.saturating_sub(MEMO_SLOTS.trailing_zeros())) as usize
        % MEMO_SLOTS
}

impl StylePen {
    /// A pen holding `style`; any link in it is ignored (use [`StylePen::set_link`]).
    pub fn new(mut style: Style) -> StylePen {
        style.link = LinkId::NONE;
        StylePen {
            style,
            link: None,
            link_epoch: 0,
            cache: None,
            memo: [None; MEMO_SLOTS],
            memo_epoch: 0,
        }
    }

    /// The held style.
    pub fn style(&self) -> Style {
        self.style
    }

    /// Edits the held style; an exact cached id survives an edit that changes nothing. Edits to `link`
    /// are discarded: the pen's link only changes through [`StylePen::set_link`] and
    /// [`StylePen::clear_link`].
    // Inlined into every SGR arm: left out of line it costs the SGR rows about 3%.
    #[inline(always)]
    pub fn set(&mut self, edit: impl FnOnce(&mut Style)) {
        let link = self.style.link;
        let before = self.style;
        edit(&mut self.style);
        self.style.link = link;
        // A repeated SGR keeps an exact id. A degraded one is forgotten: pins free without moving the
        // epoch, so the next `id` must try the exact style again.
        if self.style != before || matches!(self.cache, Some((_, _, false))) {
            self.cache = None;
        }
    }

    /// Opens a hyperlink: interns it now and keeps its text. If the table refuses, the pen has no link.
    pub fn set_link(&mut self, tables: &mut Tables, id: Option<&str>, uri: &str) {
        let before = self.style.link;
        match tables.intern_link(id, uri) {
            Some(link) => {
                self.style.link = link;
                self.link = Some(LinkPayload {
                    id: id.filter(|text| !text.is_empty()).map(Box::from),
                    uri: Box::from(uri),
                });
                self.link_epoch = tables.epoch();
            }
            None => self.clear_link(),
        }
        if self.style.link != before || matches!(self.cache, Some((_, _, false))) {
            self.cache = None;
        }
    }

    /// Closes the hyperlink.
    pub fn clear_link(&mut self) {
        self.style.link = LinkId::NONE;
        self.link = None;
        self.cache = None;
    }

    /// The id of the held style in `tables`, interned again if the epoch moved since the last call.
    ///
    /// A degrade (full table, or a write the pin cap refused) is cached until the next edit or the
    /// epoch move, whichever comes first; an edit, even a redundant one, interns the style again.
    pub fn id(&mut self, tables: &mut Tables) -> StyleId {
        let epoch = tables.epoch();
        if let Some((id, cached, _)) = self.cache {
            if cached == epoch {
                return id;
            }
        }
        if self.link_epoch != epoch {
            self.link_epoch = epoch;
            let renewed = self
                .link
                .as_ref()
                .and_then(|text| tables.intern_link(text.id.as_deref(), &text.uri));
            self.style.link = renewed.unwrap_or(LinkId::NONE);
            if renewed.is_none() {
                self.link = None;
            }
        }
        if self.style == Style::default() {
            self.cache = Some((StyleId::DEFAULT, epoch, true));
            return StyleId::DEFAULT;
        }
        let slot = memo_slot(&self.style);
        if self.memo_epoch == epoch {
            if let Some(Some((style, id))) = self.memo.get(slot) {
                if *style == self.style {
                    self.cache = Some((*id, epoch, true));
                    return *id;
                }
            }
        }
        let id = tables.intern_style(self.style);
        let exact = tables.style(id) == self.style;
        self.cache = Some((id, tables.epoch(), exact));
        if exact {
            self.remember(epoch, slot, id);
        }
        id
    }

    /// Records an exact id in the memo, forgetting every entry of an older epoch first.
    fn remember(&mut self, epoch: u64, slot: usize, id: StyleId) {
        if self.memo_epoch != epoch {
            self.memo = [None; MEMO_SLOTS];
            self.memo_epoch = epoch;
        }
        if let Some(entry) = self.memo.get_mut(slot) {
            *entry = Some((self.style, id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::tables::Tables;
    use crate::storage::TableBudgets;

    /// Folds this thread has run: a style is hashed once per interning, so this counts hashes.
    fn built() -> u64 {
        crate::storage::work::take().fold_calls
    }

    fn pen_with_bold(tables: &mut Tables) -> (StylePen, StyleId) {
        let mut pen = StylePen::new(Style::default());
        pen.set(|s| s.attrs = s.attrs.with_bold(true));
        let id = pen.id(tables);
        (pen, id)
    }

    #[test]
    fn a_redundant_edit_keeps_the_cached_id_without_hashing() {
        let mut tables = Tables::new(TableBudgets::default(), 3);
        let (mut pen, id) = pen_with_bold(&mut tables);
        let before = built();
        pen.set(|s| s.attrs = s.attrs.with_bold(true));
        assert_eq!(pen.id(&mut tables), id);
        assert_eq!(
            built() - before,
            0,
            "no re-intern for an SGR that changes nothing"
        );
    }

    #[test]
    fn a_real_edit_forgets_the_cached_id() {
        // Key mutation: `set` keeps the cache when the style changed.
        let mut tables = Tables::new(TableBudgets::default(), 3);
        let (mut pen, id) = pen_with_bold(&mut tables);
        pen.set(|s| s.attrs = s.attrs.with_italic(true));
        let next = pen.id(&mut tables);
        assert_ne!(next, id);
        assert_eq!(
            tables.style(next).attrs,
            Attrs::default().with_bold(true).with_italic(true)
        );
    }

    #[test]
    fn reopening_the_same_link_keeps_the_cache_and_a_new_link_drops_it() {
        let mut tables = Tables::new(TableBudgets::default(), 3);
        let mut pen = StylePen::new(Style::default());
        pen.set_link(&mut tables, Some("a"), "https://a.example/");
        let id = pen.id(&mut tables);
        pen.set_link(&mut tables, Some("a"), "https://a.example/");
        let before = built();
        assert_eq!(pen.id(&mut tables), id);
        assert_eq!(built() - before, 0);
        pen.set_link(&mut tables, Some("b"), "https://b.example/");
        assert_ne!(pen.id(&mut tables), id);
        pen.clear_link();
        assert_eq!(pen.id(&mut tables), StyleId::DEFAULT);
    }

    #[test]
    fn a_degraded_id_is_not_kept_across_a_redundant_edit_once_the_pins_are_gone() {
        // Key mutation: the cache keeps a degraded id through a redundant edit.
        let budgets = TableBudgets {
            max_pinned_bytes: 0,
            ..TableBudgets::default()
        };
        let mut tables = Tables::new(budgets, 3);
        let mut pen = StylePen::new(Style::default());
        pen.set(|s| s.attrs = s.attrs.with_bold(true));
        let _ = pen.id(&mut tables);
        let snapshot = tables.snapshot();
        pen.set(|s| s.attrs = s.attrs.with_italic(true));
        let wanted = pen.style();
        let degraded = pen.id(&mut tables);
        assert_ne!(tables.style(degraded), wanted, "the pin cap refused it");
        drop(snapshot);
        tables.prune_pinned();
        pen.set(|s| s.attrs = s.attrs.with_italic(true));
        let exact = pen.id(&mut tables);
        assert_eq!(tables.style(exact), wanted);
    }

    fn with_fg(pen: &mut StylePen, n: u8) {
        pen.set(|s| s.fg = Color::Palette(n));
    }

    #[test]
    fn going_back_to_a_recent_style_interns_nothing() {
        // Key mutation: the memo is never read, or is read for a style that is not equal.
        let mut tables = Tables::new(TableBudgets::default(), 3);
        let mut pen = StylePen::new(Style::default());
        let mut ids = Vec::new();
        for n in 1..=3u8 {
            with_fg(&mut pen, n);
            ids.push(pen.id(&mut tables));
            pen.set(|s| *s = Style::default());
            assert_eq!(pen.id(&mut tables), StyleId::DEFAULT);
        }
        let before = built();
        for (n, want) in (1..=3u8).zip(&ids) {
            with_fg(&mut pen, n);
            assert_eq!(pen.id(&mut tables), *want);
            assert_eq!(tables.style(*want), pen.style());
        }
        assert_eq!(built() - before, 0, "three revisits, no interning");
    }

    #[test]
    fn a_style_pushed_out_of_the_memo_is_interned_again_to_the_same_id() {
        let mut tables = Tables::new(TableBudgets::default(), 3);
        let mut pen = StylePen::new(Style::default());
        let mut ids = Vec::new();
        for n in 1..=(MEMO_SLOTS as u8 * 3) {
            with_fg(&mut pen, n);
            let id = pen.id(&mut tables);
            assert_eq!(tables.style(id), pen.style(), "colour {n}");
            ids.push(id);
        }
        for (n, want) in (1..).zip(&ids) {
            with_fg(&mut pen, n);
            assert_eq!(pen.id(&mut tables), *want);
        }
    }

    #[test]
    fn a_memoised_id_does_not_survive_an_epoch_move() {
        // Key mutation: the memo is kept across `reset`, naming an id of the old tables.
        let mut tables = Tables::new(TableBudgets::default(), 3);
        let mut pen = StylePen::new(Style::default());
        with_fg(&mut pen, 7);
        let _ = pen.id(&mut tables);
        with_fg(&mut pen, 8);
        let _ = pen.id(&mut tables);
        tables.reset();
        // Take another style first, so the old id of colour 7 would now name something else.
        let mut other = StylePen::new(Style::default());
        with_fg(&mut other, 9);
        let reused = other.id(&mut tables);
        with_fg(&mut pen, 7);
        let id = pen.id(&mut tables);
        assert_eq!(tables.style(id), pen.style());
        assert_ne!(id, reused);
    }

    #[test]
    fn a_degraded_id_is_never_memoised() {
        let budgets = TableBudgets {
            max_pinned_bytes: 0,
            ..TableBudgets::default()
        };
        let mut tables = Tables::new(budgets, 3);
        let mut pen = StylePen::new(Style::default());
        with_fg(&mut pen, 1);
        let _ = pen.id(&mut tables);
        let snapshot = tables.snapshot();
        with_fg(&mut pen, 2);
        let wanted = pen.style();
        let degraded = pen.id(&mut tables);
        assert_ne!(tables.style(degraded), wanted);
        with_fg(&mut pen, 3);
        let _ = pen.id(&mut tables);
        drop(snapshot);
        tables.prune_pinned();
        with_fg(&mut pen, 2);
        let id = pen.id(&mut tables);
        assert_eq!(tables.style(id), wanted);
    }
}
