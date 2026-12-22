//! Core types, configuration model, and pane tree for Tililix.
//!
//! This crate contains shared types and logic used across the application:
//! config parsing, profile management, color schemes, the PanedModel binary
//! tree, action constants, and common type definitions. No GTK dependency.

#![forbid(unsafe_code)]

/// Expands to the application id literal, `bi.cono.tililix.Tililix`.
///
/// A macro rather than only a `const` so that other names can be built from it
/// with `concat!` at compile time, e.g. `concat!(tililix_core::app_id!(), ".Cli1")`.
#[macro_export]
macro_rules! app_id {
    () => {
        "bi.cono.tililix.Tililix"
    };
}

/// The canonical application id. The app icon and desktop entry are named
/// after it, and keep this name even when `TILILIX_APP_ID` overrides the
/// D-Bus id.
pub const APP_ID: &str = app_id!();

pub mod accent;
pub mod bench;
pub mod child_env;
pub mod cli;
pub mod clipboard;
pub mod color;
pub mod color_scheme;
pub mod config;
pub mod context;
pub mod default_terminal;
pub mod font_zoom;
pub mod ids;
pub mod keybinds;
pub mod link;
pub mod list;
pub mod log_text;
pub mod logfmt;
pub mod notify;
pub mod osc7;
pub mod pane_indicators;
pub mod pane_numbers;
pub mod paned_model;
pub mod paste_risk;
pub mod pointer_gate;
pub mod preedit;
pub mod profile;
#[cfg(test)]
mod release_version;
pub mod search;
pub mod selection;
pub mod shader_chain;
pub mod shader_inputs;
pub mod shader_loads;
pub mod shipped;
pub mod size_hint;
pub mod spawn_dir;
pub mod split_room;
pub mod tab;
pub mod text;
pub mod theme_library;
pub mod types;
pub mod ui_text;
pub mod version;
pub mod window;
pub mod workspace;

pub use color_scheme::{
    built_in_scheme, default_scheme, default_scheme_for, featured_scheme_names, is_built_in,
    resolve_color_scheme, ColorScheme, DEFAULT_LIGHT_SCHEME, DEFAULT_SCHEME,
};
pub use config::{
    AppearanceConfig, BehaviorConfig, ColorConfig, Config, ConfigChange, ConfigWarning,
    ConfigWriteError, CursorStyle, HexColor, RenameProfileError, DEFAULT_CONTEXT_TINT,
    DEFAULT_MAX_SCROLLBACK,
};
pub use context::{
    effective_opacity, pane_background, ContextColorSpec, ContextSeed, ContextTag, PaneBackground,
    ResolvedContext, SchemeColorProfile, TabContextView, CONTEXT_SEEDS,
};
pub use font_zoom::FontZoom;
pub use ids::{IdSource, TabId, WindowId};
pub use keybinds::{
    action_registry, canonical_mode, ActionMeta, ActionSection, BoundAction, ConsumptionMode,
    DisplayPart, Key, KeyCombo, KeyModifiers, KeybindTable, NamedKey,
};
pub use pane_indicators::{
    header_exists, pane_indicators, PaneIndicator, ProgressBadge, ProgressGlyph,
};
pub use pane_numbers::PaneNumbers;
pub use paned_model::{
    PaneNode, PanedModel, RemoveLeafError, Shape, TerminalLeaf, TopEdgePane, MAX_RATIO, MIN_RATIO,
    RATIO_NOISE,
};
pub use pointer_gate::PointerGate;
pub use profile::{
    resolve_profile, FeatureTag, Profile, ShaderAnimation, ShaderPath, DEFAULT_BOLD_WEIGHT,
    DEFAULT_FONT_WEIGHT, MAX_FONT_SIZE, MAX_FONT_WEIGHT, MIN_FONT_SIZE, MIN_FONT_WEIGHT,
};
pub use shader_loads::{LoadTicket, ShaderLoads};
pub use size_hint::{size_hint_text, SizeHintTracker};
pub use split_room::{
    grid_meets_minimum, leaf_size, split_fits, zoom_allowed, MIN_PANE_COLS, MIN_PANE_ROWS,
};
pub use tab::{check_title, Tab, TabMetadata, TitleError, MAX_TITLE_CHARS};
pub use theme_library::ThemeLibrary;
pub use types::{
    hit_test_panes, Direction, DragQuadrant, HeaderMode, PaneDropOutcome, PaneId, PaneRect,
    SplitDirection,
};
pub use window::Window;
pub use workspace::{ChangeSummary, OpError, Workspace};
