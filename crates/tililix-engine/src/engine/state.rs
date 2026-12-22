//! Terminal state: the cursor and pen of each screen, the modes, margins, tab stops, colours,
//! cursor style and the stacks a reset must clear. Rules live in the sibling modules.

use super::charset::CharsetState;
#[cfg(any(test, feature = "harness"))]
use super::coord::limit_of;
use super::modes::{Mode, ModeDefaults, Modes};
use super::tabs::TabStops;
use crate::input::KittyStack;
use crate::parser::{CursorShape, Redraw, Rgb, StatusDisplay};
#[cfg(any(test, feature = "harness"))]
use crate::storage::GridFault;
#[cfg(any(test, feature = "harness"))]
use crate::storage::ScreenSet;
use crate::storage::{Region, ScreenKey, Semantic, Size, Style, StylePen};
use crate::unicode::ClusterScan;

/// Cursor position and the pending-wrap flag; the flag is meaningful only at the right limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) row: u16,
    pub(crate) col: u16,
    pub(crate) pending_wrap: bool,
}

/// What the next printed cell is drawn with.
#[derive(Clone, Debug)]
pub(crate) struct Pen {
    pub(crate) style: StylePen,
    pub(crate) protected: bool,
    pub(crate) semantic: Semantic,
    /// OSC 133 `cl=`/`k=` asked for the mark to end at the next line feed.
    pub(crate) semantic_clear_eol: bool,
}

impl Pen {
    /// Default style, unprotected, semantic output.
    pub(crate) fn new() -> Self {
        Pen {
            style: StylePen::new(Style::default()),
            protected: false,
            semantic: Semantic::Output,
            semantic_clear_eol: false,
        }
    }
}

/// What DECSC remembers (a hyperlink is never part of it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SavedCursor {
    pub(crate) cursor: Cursor,
    pub(crate) style: Style,
    pub(crate) protected: bool,
    pub(crate) origin: bool,
    pub(crate) charsets: CharsetState,
}

/// Which protection family the program last selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ProtectedMode {
    /// Never selected, or reset by DECSTR/RIS.
    #[default]
    Off,
    /// ISO protection (SPA, EPA).
    Iso,
    /// DEC protection (DECSCA).
    Dec,
}

/// Everything per screen: the primary and the alternate each own one.
#[derive(Clone, Debug)]
pub(crate) struct ScreenState {
    pub(crate) cursor: Cursor,
    pub(crate) pen: Pen,
    pub(crate) saved: Option<SavedCursor>,
    pub(crate) charsets: CharsetState,
    pub(crate) kitty: KittyStack,
    /// The last protection selection: ISO (SPA/EPA) or DEC (DECSCA). ED and EL read it, and libghostty
    /// keeps `Iso` after SEPA turns protection off, so a bool would lose a rule.
    pub(crate) protected_mode: ProtectedMode,
    /// An OSC 133 mark was seen on this screen.
    pub(crate) prompt_seen: bool,
}

impl ScreenState {
    /// Cursor at the origin, default pen, nothing saved.
    pub(crate) fn new() -> Self {
        ScreenState {
            cursor: Cursor::default(),
            pen: Pen::new(),
            saved: None,
            charsets: CharsetState::default(),
            kitty: KittyStack::new(),
            protected_mode: ProtectedMode::Off,
            prompt_seen: false,
        }
    }
}

/// The host's cursor defaults (DECSCUSR 0 returns to them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorDefault {
    /// Shape DECSCUSR 0 returns to.
    pub shape: CursorShape,
    /// `Some`: the host decides blinking, DEC mode 12 from a program is ignored.
    pub blink: Option<bool>,
}

impl Default for CursorDefault {
    fn default() -> Self {
        CursorDefault {
            shape: CursorShape::Block,
            blink: None,
        }
    }
}

/// The cursor shape in force; the blink bit is mode 12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CursorStyleState {
    pub(crate) shape: CursorShape,
    /// DECSCUSR 0 or never set: the host default applies.
    pub(crate) is_default: bool,
    pub(crate) default: CursorDefault,
}

/// The theme colours the host starts with (the host configuration fills them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultColours {
    /// The 16 theme colours.
    pub ansi: [Rgb; 16],
    /// Default foreground.
    pub foreground: Rgb,
    /// Default background.
    pub background: Rgb,
    /// Default cursor colour; `None` draws it in the text colour.
    pub cursor: Option<Rgb>,
}

impl Default for DefaultColours {
    fn default() -> Self {
        const fn c(r: u8, g: u8, b: u8) -> Rgb {
            Rgb { r, g, b }
        }
        DefaultColours {
            ansi: [
                c(0, 0, 0),
                c(205, 0, 0),
                c(0, 205, 0),
                c(205, 205, 0),
                c(0, 0, 238),
                c(205, 0, 205),
                c(0, 205, 205),
                c(229, 229, 229),
                c(127, 127, 127),
                c(255, 0, 0),
                c(0, 255, 0),
                c(255, 255, 0),
                c(92, 92, 255),
                c(255, 0, 255),
                c(0, 255, 255),
                c(255, 255, 255),
            ],
            foreground: c(229, 229, 229),
            background: c(0, 0, 0),
            cursor: None,
        }
    }
}

/// The 256-colour palette: the 16 theme colours, the 6x6x6 cube (levels 0, 95, 135, 175, 215, 255)
/// and the 24-step grey ramp `8 + 10 * n`.
#[allow(clippy::arithmetic_side_effects)]
// Reviewed island: `i` is below 256, so `i - 16`, `i - 232` and `8 + 10 * n` (n below 24, at
// most 238) cannot overflow `usize` or `u8`; the cube digits are below 6 by `/ 36`, `% 6`.
pub(crate) fn default_palette(ansi: &[Rgb; 16]) -> [Rgb; 256] {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    core::array::from_fn(|i| match i {
        0..=15 => ansi.get(i).copied().unwrap_or(Rgb { r: 0, g: 0, b: 0 }),
        16..=231 => {
            let n = i - 16;
            let level = |d: usize| LEVELS.get(d).copied().unwrap_or(255);
            Rgb {
                r: level(n / 36),
                g: level(n / 6 % 6),
                b: level(n % 6),
            }
        }
        _ => {
            let v = u8::try_from(8 + 10 * (i - 232)).unwrap_or(238);
            Rgb { r: v, g: v, b: v }
        }
    })
}

/// The terminal's colours as the renderer and the queries read them. `pub` because the frame capture
/// and the facade getter hand it out; the fields are the contract (a program changes them through
/// the OSC colour handlers, which bump `colours_gen`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colours {
    /// The 256-colour palette: the host theme until a program changes an entry.
    pub palette: [Rgb; 256],
    /// Bit `n` set: a program changed palette entry `n`.
    pub palette_set: [u64; 4],
    /// Foreground in force: the host default until a program sets one.
    pub fg: Rgb,
    /// Background in force.
    pub bg: Rgb,
    /// Cursor colour in force; `None` when neither the host nor a program set one.
    pub cursor: Option<Rgb>,
    /// A program set the foreground.
    pub fg_set: bool,
    /// A program set the background.
    pub bg_set: bool,
    /// A program set the cursor colour.
    pub cursor_set: bool,
    /// Moves on every palette or dynamic-colour change (and on a reset that undoes one).
    pub colours_gen: u64,
    /// What a reset returns to.
    pub(crate) defaults: DefaultColours,
}

impl Default for Colours {
    fn default() -> Self {
        Colours::new(DefaultColours::default())
    }
}

#[allow(dead_code)] // read by tests and the harness rig only
impl Colours {
    /// Defaults only, generation 0.
    pub(crate) fn new(defaults: DefaultColours) -> Self {
        Colours {
            palette: default_palette(&defaults.ansi),
            palette_set: [0; 4],
            fg: defaults.foreground,
            bg: defaults.background,
            cursor: defaults.cursor,
            fg_set: false,
            bg_set: false,
            cursor_set: false,
            colours_gen: 0,
            defaults,
        }
    }

    /// Palette entry (a program's value or the default).
    #[must_use]
    pub(crate) fn palette_entry(&self, index: u8) -> Rgb {
        self.palette
            .get(usize::from(index))
            .copied()
            .unwrap_or(Rgb { r: 0, g: 0, b: 0 })
    }

    /// OSC 4.
    pub(crate) fn set_palette(&mut self, index: u8, rgb: Rgb) {
        if let (Some(slot), Some(word)) = (
            self.palette.get_mut(usize::from(index)),
            self.palette_set.get_mut(usize::from(index) / 64),
        ) {
            *slot = rgb;
            *word |= 1u64.wrapping_shl(u32::from(index % 64));
            self.colours_gen = self.colours_gen.saturating_add(1);
        }
    }

    /// OSC 10; `None` returns to the host default.
    pub(crate) fn set_foreground(&mut self, rgb: Option<Rgb>) {
        self.fg = rgb.unwrap_or(self.defaults.foreground);
        self.fg_set = rgb.is_some();
        self.colours_gen = self.colours_gen.saturating_add(1);
    }

    /// OSC 11; `None` returns to the host default.
    pub(crate) fn set_background(&mut self, rgb: Option<Rgb>) {
        self.bg = rgb.unwrap_or(self.defaults.background);
        self.bg_set = rgb.is_some();
        self.colours_gen = self.colours_gen.saturating_add(1);
    }

    /// OSC 12; `None` returns to the host default (which may be no colour).
    pub(crate) fn set_cursor(&mut self, rgb: Option<Rgb>) {
        self.cursor = rgb.or(self.defaults.cursor);
        self.cursor_set = rgb.is_some();
        self.colours_gen = self.colours_gen.saturating_add(1);
    }

    /// Whether a program changed anything.
    #[must_use]
    pub(crate) fn any_set(&self) -> bool {
        self.palette_set.iter().any(|w| *w != 0) || self.fg_set || self.bg_set || self.cursor_set
    }

    /// Back to `defaults`; the generation moves only when something changed (a program set a
    /// colour, or the host's defaults differ from the ones in force).
    pub(crate) fn reset_to(&mut self, defaults: DefaultColours) {
        let changed = self.any_set() || self.defaults != defaults;
        let generation = self.colours_gen.saturating_add(u64::from(changed));
        *self = Colours::new(defaults);
        self.colours_gen = generation;
    }

    /// New host defaults without touching what a program set: entries and dynamic colours whose
    /// "set" mark is clear follow `d`, the generation moves only if something visible changed.
    pub(crate) fn set_defaults(&mut self, d: DefaultColours) {
        let old = self.defaults;
        if old == d {
            return;
        }
        let theme = default_palette(&d.ansi);
        let mut changed = false;
        for (i, (slot, new)) in self.palette.iter_mut().zip(theme.iter()).enumerate() {
            let set = self
                .palette_set
                .get(i / 64)
                .is_some_and(|w| w & 1u64.wrapping_shl(u32::try_from(i % 64).unwrap_or(0)) != 0);
            if !set && *slot != *new {
                *slot = *new;
                changed = true;
            }
        }
        if !self.fg_set && self.fg != d.foreground {
            self.fg = d.foreground;
            changed = true;
        }
        if !self.bg_set && self.bg != d.background {
            self.bg = d.background;
            changed = true;
        }
        if !self.cursor_set && self.cursor != d.cursor {
            self.cursor = d.cursor;
            changed = true;
        }
        self.defaults = d;
        if changed {
            self.colours_gen = self.colours_gen.saturating_add(1);
        }
    }

    /// Back to the host defaults already held.
    pub(crate) fn reset_all(&mut self) {
        self.reset_to(self.defaults);
    }

    /// OSC 104 with an index: the entry returns to the theme, and the generation moves only if a program had set it.
    pub(crate) fn reset_entry(&mut self, index: u8) {
        let bit = 1u64.wrapping_shl(u32::from(index % 64));
        let Some(word) = self.palette_set.get_mut(usize::from(index) / 64) else {
            return;
        };
        if *word & bit == 0 {
            return;
        }
        *word &= !bit;
        let theme = default_palette(&self.defaults.ansi);
        if let (Some(slot), Some(rgb)) = (
            self.palette.get_mut(usize::from(index)),
            theme.get(usize::from(index)),
        ) {
            *slot = *rgb;
        }
        self.colours_gen = self.colours_gen.saturating_add(1);
    }

    /// DECSTR: only the palette returns to the theme, and only when a program changed an entry;
    /// the dynamic colours stay (xterm's soft reset).
    pub(crate) fn reset_palette(&mut self) {
        if self.palette_set.iter().all(|w| *w == 0) {
            return;
        }
        self.palette = default_palette(&self.defaults.ansi);
        self.palette_set = [0; 4];
        self.colours_gen = self.colours_gen.saturating_add(1);
    }
}

/// The cursor as the renderer draws it. `pub`: the frame capture and the facade getter return it;
/// `cursor::view` is the one place it is assembled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorView {
    /// Screen row.
    pub row: u16,
    /// Screen column.
    pub col: u16,
    /// A wrap is pending after the last column.
    pub pending_wrap: bool,
    /// Block, underline or bar (DECSCUSR, or the host default).
    pub shape: CursorShape,
    /// Shown (DECTCEM, mode 25).
    pub visible: bool,
    /// Blinks (mode 12, set by DECSCUSR or the program).
    pub blinking: bool,
    /// Cursor colour in force (`Colours::cursor`); `None` draws it in the text colour.
    pub colour: Option<Rgb>,
}

/// Position of a bounded ring of title slots; integers only so a proof can cover it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RingState {
    top: u8,
    len: u8,
}

impl RingState {
    /// Entries held.
    #[must_use]
    pub(crate) const fn len(self) -> u8 {
        self.len
    }

    /// Slot to write; the oldest entry is dropped once `cap` is reached. `cap` is 1 or more.
    pub(crate) fn push(&mut self, cap: u8) -> u8 {
        let cap = cap.max(1);
        let slot = if self.top >= cap { 0 } else { self.top };
        let next = slot.saturating_add(1);
        self.top = if next >= cap { 0 } else { next };
        self.len = self.len.saturating_add(1).min(cap);
        slot
    }

    /// Slot of the newest entry, removed.
    pub(crate) fn pop(&mut self, cap: u8) -> Option<u8> {
        let cap = cap.max(1);
        if self.len == 0 {
            return None;
        }
        self.top = if self.top == 0 || self.top > cap {
            cap.saturating_sub(1)
        } else {
            self.top.saturating_sub(1)
        };
        self.len = self.len.saturating_sub(1);
        Some(self.top)
    }
}

/// The title stack's depth: ten entries, the oldest dropped on overflow; also the most it may be configured to.
pub(crate) const MAX_TITLE_STACK: u8 = 10;

/// Longest title the decoder lets through (parser limit), re-checked by the invariants.
pub(crate) const MAX_TITLE_BYTES: usize = 1024;

/// Longest raw working-directory report kept.
pub(crate) const MAX_PWD_BYTES: usize = 4096;

/// XTWINOPS 22/23 title stack: the newest `cap` titles.
#[derive(Clone, Debug)]
pub(crate) struct TitleStack {
    ring: RingState,
    cap: u8,
    slots: Vec<Option<String>>,
}

#[allow(dead_code)] // read by tests and the harness rig only
impl TitleStack {
    /// Empty stack of depth `cap`, limited to `MAX_TITLE_STACK`; the allocation is `cap` slots, at most ten.
    #[must_use]
    pub(crate) fn new(cap: u8) -> Self {
        let cap = cap.clamp(1, MAX_TITLE_STACK);
        TitleStack {
            ring: RingState::default(),
            cap,
            slots: vec![None; usize::from(cap)],
        }
    }

    /// Entries held.
    #[must_use]
    pub(crate) fn depth(&self) -> u8 {
        self.ring.len()
    }

    /// Pushes a copy; the caller bounded the length (OSC budget).
    pub(crate) fn push(&mut self, title: &str) {
        let slot = self.ring.push(self.cap);
        if let Some(s) = self.slots.get_mut(usize::from(slot)) {
            *s = Some(title.to_owned());
        }
    }

    /// Removes and returns the newest title.
    pub(crate) fn pop(&mut self) -> Option<String> {
        let slot = self.ring.pop(self.cap)?;
        self.slots.get_mut(usize::from(slot)).and_then(Option::take)
    }

    /// Forgets every entry.
    pub(crate) fn clear(&mut self) {
        *self = TitleStack::new(self.cap);
    }
}

/// Scratch the scroll and print code reuse between calls.
#[derive(Clone, Debug, Default)]
pub(crate) struct ScrollScratch {
    /// The scan state of the last cluster a mark joined, so the next mark need not replay it.
    pub(crate) cluster_scan: Option<ClusterMemo>,
}

/// A cluster's scan state keyed by its pool index and the table epoch it was computed in. Cluster ids are freed
/// only where the epoch moves (a sweep or a reset), so within one epoch an index names one text and the memo needs
/// no clone of the pooled string.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClusterMemo {
    pub(crate) index: u32,
    pub(crate) epoch: u64,
    pub(crate) scan: ClusterScan,
}

/// What builds a `Term` (the host configuration fills it).
#[derive(Clone, Copy, Debug)]
pub(crate) struct TermConfig {
    pub(crate) size: Size,
    pub(crate) mode_defaults: ModeDefaults,
    pub(crate) cursor: CursorDefault,
    pub(crate) colours: DefaultColours,
}

impl TermConfig {
    /// Table defaults for `size`.
    #[cfg(any(test, feature = "harness"))]
    #[must_use]
    pub(crate) fn new(size: Size) -> Self {
        TermConfig {
            size,
            mode_defaults: ModeDefaults::new(),
            cursor: CursorDefault::default(),
            colours: DefaultColours::default(),
        }
    }
}

/// The terminal state. Fields are `pub(crate)`: rules in sibling modules edit them directly and
/// `invariants` is what keeps them honest.
#[derive(Clone, Debug)]
pub(crate) struct Term {
    pub(crate) size: Size,
    /// The screen the cursor is on; the facade flips it together with `ScreenSet::switch_to`.
    pub(crate) active: ScreenKey,
    pub(crate) primary: ScreenState,
    pub(crate) alternate: ScreenState,
    pub(crate) modes: Modes,
    /// Scroll margins (top/bottom and left/right), shared by both screens.
    pub(crate) region: Region,
    pub(crate) tabs: TabStops,
    pub(crate) cursor_style: CursorStyleState,
    pub(crate) colours: Colours,
    pub(crate) title: String,
    pub(crate) title_stack: TitleStack,
    pub(crate) pwd: Vec<u8>,
    pub(crate) status_display: StatusDisplay,
    /// OSC 133 `redraw=` (the OSC 133 handler sets it); `True` after RIS.
    pub(crate) shell_redraws_prompt: Redraw,
    pub(crate) modify_other_keys_2: bool,
    /// The last printed scalar, for REP.
    pub(crate) previous_char: Option<char>,
    /// A progress bar was set and not removed since: RIS then tells the host to hide it.
    pub(crate) progress_shown: bool,
    pub(crate) scratch: ScrollScratch,
}

impl Term {
    /// A terminal as after RIS, sized and defaulted from `cfg`.
    pub(crate) fn new(cfg: &TermConfig) -> Self {
        let mut term = Term {
            size: cfg.size,
            active: ScreenKey::Primary,
            primary: ScreenState::new(),
            alternate: ScreenState::new(),
            modes: Modes::new(cfg.mode_defaults),
            region: Region::full(cfg.size),
            tabs: TabStops::new(cfg.size.cols),
            cursor_style: CursorStyleState {
                shape: cfg.cursor.shape,
                is_default: true,
                default: cfg.cursor,
            },
            colours: Colours::new(cfg.colours),
            title: String::new(),
            title_stack: TitleStack::new(MAX_TITLE_STACK),
            shell_redraws_prompt: Redraw::True,
            pwd: Vec::new(),
            status_display: StatusDisplay::Main,
            modify_other_keys_2: false,
            previous_char: None,
            progress_shown: false,
            scratch: ScrollScratch::default(),
        };
        term.reset_cursor_style();
        term
    }

    /// DECSCUSR 0: the host's shape, blink from the host or on.
    pub(crate) fn reset_cursor_style(&mut self) {
        let d = self.cursor_style.default;
        self.cursor_style.shape = d.shape;
        self.cursor_style.is_default = true;
        self.modes
            .set(Mode::CursorBlinking, d.blink.unwrap_or(true));
    }

    /// Replaces the host's cursor default. The live shape and blink follow it only while no program set
    /// its own style (`is_default`), as DECSCUSR 0 would; a fixed blink replaces the mode-12 value.
    pub(crate) fn set_default_cursor(&mut self, default: CursorDefault) {
        let previous = core::mem::replace(&mut self.cursor_style.default, default);
        if !self.cursor_style.is_default {
            return;
        }
        self.cursor_style.shape = default.shape;
        match (default.blink, previous.blink) {
            (Some(blink), _) => {
                self.modes.set(Mode::CursorBlinking, blink);
            }
            (None, Some(_)) => {
                self.modes.set(Mode::CursorBlinking, true);
            }
            (None, None) => {}
        }
    }

    /// The active screen's state.
    #[must_use]
    pub(crate) fn screen_state(&self) -> &ScreenState {
        self.state(self.active)
    }

    /// The active screen's state, mutable.
    pub(crate) fn screen_state_mut(&mut self) -> &mut ScreenState {
        let key = self.active;
        self.state_mut(key)
    }

    /// One screen's state.
    #[must_use]
    pub(crate) fn state(&self, key: ScreenKey) -> &ScreenState {
        match key {
            ScreenKey::Primary => &self.primary,
            ScreenKey::Alternate => &self.alternate,
        }
    }

    /// One screen's state, mutable.
    pub(crate) fn state_mut(&mut self, key: ScreenKey) -> &mut ScreenState {
        match key {
            ScreenKey::Primary => &mut self.primary,
            ScreenKey::Alternate => &mut self.alternate,
        }
    }
}

/// A broken invariant, named by its arm.
#[cfg(any(test, feature = "harness"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Violation {
    ActiveKey,
    SizeMismatch,
    CursorOutside(ScreenKey),
    PendingWrapOffLimit(ScreenKey),
    RegionOutside,
    MarginsWithoutMode69,
    TabsSize,
    TitleStack,
    TitleTooLong,
    PwdTooLong,
    Grid(ScreenKey, GridFault),
}

#[cfg(any(test, feature = "harness"))]
impl Term {
    /// Checks every state invariant against the storage objects; the first broken one is returned.
    ///
    /// It also checks that margins stay full width without mode 69, the title, title stack and pwd
    /// limits, and runs each grid's own validation, which needs the style and cluster tables.
    pub(crate) fn invariants(&self, screens: &ScreenSet) -> Result<(), Violation> {
        if screens.active_key() != self.active {
            return Err(Violation::ActiveKey);
        }
        if screens.get(self.active).size() != self.size {
            return Err(Violation::SizeMismatch);
        }
        let Size { rows, cols } = self.size;
        let r = self.region;
        if r.top > r.bottom || r.bottom >= rows || r.left > r.right || r.right >= cols {
            return Err(Violation::RegionOutside);
        }
        if !self.modes.get(Mode::LeftRightMargins)
            && (r.left != 0 || r.right != cols.saturating_sub(1))
        {
            return Err(Violation::MarginsWithoutMode69);
        }
        for key in [ScreenKey::Primary, ScreenKey::Alternate] {
            let c = self.state(key).cursor;
            if c.row >= rows || c.col >= cols {
                return Err(Violation::CursorOutside(key));
            }
            if c.pending_wrap && c.col != limit_of(c.col, r.right, cols) {
                return Err(Violation::PendingWrapOffLimit(key));
            }
            screens
                .get(key)
                .grid()
                .validate(screens.tables())
                .map_err(|f| Violation::Grid(key, f))?;
        }
        if self.tabs.cols() != cols {
            return Err(Violation::TabsSize);
        }
        if self.title_stack.depth() > MAX_TITLE_STACK {
            return Err(Violation::TitleStack);
        }
        if self.title.len() > MAX_TITLE_BYTES {
            return Err(Violation::TitleTooLong);
        }
        if self.pwd.len() > MAX_PWD_BYTES {
            return Err(Violation::PwdTooLong);
        }
        Ok(())
    }
}
