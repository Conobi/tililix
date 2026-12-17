//! Host facts: what the host fixes at construction and what it may change between feeds.

use std::num::NonZeroU64;

use crate::clipboard::ClipboardPolicy;
use crate::effects::{Da1, HostText, Scheme};
use crate::engine::modes::{Mode, ModeDefaults};
use crate::engine::state::{CursorDefault, DefaultColours};
use crate::graphics::request::FileMediums;
use crate::graphics::store::GraphicsConfig;
use crate::storage::{HistoryBudget, HistoryMode, Size, TableBudgets};

/// Largest cell side the host may report, in device pixels.
pub const MAX_CELL_PX: u32 = 4096;

/// Why a host value was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostError {
    /// The grid exceeds the cell cap.
    SizeTooLarge,
    /// The history budget is invalid (the storage error text).
    HistoryBudget(&'static str),
    /// A text field is not printable ASCII or too long.
    TextInvalid(&'static str),
    /// The mode cannot have a configured default.
    ModeNotConfigurable(Mode),
    /// A number is outside its range.
    Absurd(&'static str),
}

/// What the host may change between feeds; changing it never replies.
#[derive(Clone, Copy, Debug)]
pub struct HostLive {
    /// Cell size in device pixels; `(0, 0)` while unknown.
    pub cell_px: (u32, u32),
    /// What programs may do with the clipboard.
    pub clipboard: ClipboardPolicy,
    /// Kitty `t=f`/`t=t` switch.
    pub file_mediums: FileMediums,
    /// The theme colours a reset returns to.
    pub colours: DefaultColours,
}

impl HostLive {
    /// `self` when every number is in range.
    ///
    /// # Errors
    ///
    /// [`HostError::Absurd`] for a cell side over [`MAX_CELL_PX`].
    pub fn validated(self) -> Result<HostLive, HostError> {
        if self.cell_px.0 > MAX_CELL_PX || self.cell_px.1 > MAX_CELL_PX {
            return Err(HostError::Absurd("cell_px"));
        }
        Ok(self)
    }
}

/// Everything fixed at construction, plus the first live values.
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// Rows and columns.
    pub size: Size,
    /// Whether and how much scrollback the primary screen keeps.
    pub history: HistoryMode,
    /// Style, cluster and link table budgets.
    pub tables: TableBudgets,
    /// Seed of the table hashes. [`HostConfig::product`] draws it from the OS; the engine itself never
    /// reads entropy or a clock.
    pub seed: NonZeroU64,
    /// The terminfo name XTGETTCAP reports.
    pub terminfo_name: HostText,
    /// The XTVERSION text.
    pub xtversion: HostText,
    /// The ENQ answer.
    pub answerback: HostText,
    /// The DA1 attributes; feature 52 (clipboard) is listed only while `live.clipboard` allows writes.
    pub da1: Da1,
    /// The DA2 firmware number.
    pub da2_firmware: u16,
    /// The DA3 unit id.
    pub da3_unit_id: u32,
    /// Mode defaults a reset returns to.
    pub mode_defaults: ModeDefaults,
    /// The cursor DECSCUSR 0 returns to.
    pub default_cursor: CursorDefault,
    /// Pull stored history back when the grid grows (false for a PTY that keeps its own screen).
    pub resize_pull_history: bool,
    /// The colour scheme the host starts in.
    pub scheme: Scheme,
    /// Whether the pane starts visible.
    pub visible: bool,
    /// Whether the pane starts focused.
    pub focused: bool,
    /// `None` turns Kitty graphics off.
    pub graphics: Option<GraphicsConfig>,
    /// The values the host may change later.
    pub live: HostLive,
}

/// A printable-ASCII literal as a `HostText`; the product literals are fixed and a test pins them.
#[allow(clippy::expect_used)]
fn literal(text: &str) -> HostText {
    HostText::new_or_empty(text).expect("the product texts are fixed printable ASCII")
}

impl HostConfig {
    /// The product defaults for `size`: history on, 2027 on, graphics off, clipboard denied.
    ///
    /// The seed is drawn from the OS here and nowhere else, so a program cannot aim at hash collisions.
    pub fn product(size: Size) -> HostConfig {
        HostConfig::product_seeded(size, super::seed::fresh())
    }

    /// As [`product`](Self::product) with a given seed: deterministic, for tests and differentials.
    pub fn product_seeded(size: Size, seed: NonZeroU64) -> HostConfig {
        HostConfig {
            size,
            history: HistoryMode::On(HistoryBudget::default()),
            tables: TableBudgets::default(),
            seed,
            terminfo_name: literal("xterm-tililix-256color"),
            xtversion: literal("tililix 1"),
            answerback: literal(""),
            da1: Da1::new(62, &[1, 6, 22, 52]),
            da2_firmware: 0,
            da3_unit_id: 0,
            mode_defaults: ModeDefaults::new()
                .with(Mode::GraphemeCluster, true)
                .unwrap_or_default(),
            default_cursor: CursorDefault::default(),
            resize_pull_history: true,
            scheme: Scheme::Dark,
            visible: true,
            focused: false,
            graphics: None,
            live: HostLive {
                cell_px: (0, 0),
                clipboard: ClipboardPolicy::DENY_ALL,
                file_mediums: FileMediums::Off,
                colours: DefaultColours::default(),
            },
        }
    }
}

/// A validated [`HostConfig`].
#[derive(Clone, Debug)]
pub struct HostInfo(pub(crate) HostConfig);

impl HostInfo {
    /// Validates the grid size and the live values. A side of 0 becomes 1: the grid is never empty.
    ///
    /// # Errors
    ///
    /// [`HostError::SizeTooLarge`] over the cell cap, [`HostError::Absurd`] for a cell side over
    /// [`MAX_CELL_PX`].
    pub fn new(config: HostConfig) -> Result<HostInfo, HostError> {
        let size = Size::checked(config.size.rows, config.size.cols)
            .map_err(|_| HostError::SizeTooLarge)?;
        let live = config.live.validated()?;
        Ok(HostInfo(HostConfig {
            size,
            live,
            ..config
        }))
    }

    /// The grid size.
    pub fn size(&self) -> Size {
        self.0.size
    }

    /// The configured default of `mode`.
    pub fn mode_default(&self, mode: Mode) -> bool {
        self.0.mode_defaults.set().get(mode)
    }
}
