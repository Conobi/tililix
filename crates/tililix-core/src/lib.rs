//! Core types, configuration model, and pane tree for Tililix.
//!
//! This crate contains shared types and logic used across the application:
//! config parsing, profile management, color schemes, the PanedModel binary
//! tree, action constants, and common type definitions. No GTK dependency.

pub mod child_env;
pub mod cli;
pub mod color_scheme;
pub mod config;
pub mod context;
pub mod ids;
pub mod key_repeat;
pub mod keybinds;
pub mod logfmt;
#[allow(dead_code)]
pub mod palette;
pub mod pane_numbers;
pub mod profile;
pub mod session;
pub mod session_model;
pub mod types;
pub mod window;
pub mod workspace;

pub use color_scheme::{featured_scheme_names, ColorScheme, DEFAULT_SCHEME};
pub use config::{
    AppearanceConfig, ColorConfig, Config, ConfigChange, ConfigWarning, CursorStyle, HexColor,
    DEFAULT_CONTEXT_TINT, DEFAULT_MAX_SCROLLBACK,
};
pub use context::{
    ContextColorSpec, ContextSeed, ContextTag, ResolvedContext, SchemeColorProfile,
    SessionContextView, CONTEXT_SEEDS,
};
pub use ids::{IdSource, SessionId, WindowId};
pub use key_repeat::{KeyRepeatState, RepeatAction};
pub use keybinds::{
    action_registry, canonical_mode, ActionMeta, ActionSection, BoundAction, ConsumptionMode, Key,
    KeyCombo, KeyModifiers, KeybindTable, NamedKey,
};
pub use pane_numbers::PaneNumbers;
pub use profile::{
    resolve_color_scheme, resolve_profile, AutoSwitchRules, CompiledAutoSwitchRules, Profile,
};
pub use session::{Session, SessionMetadata};
pub use session_model::{PaneNode, PanedModel, RemoveLeafError, Shape, TerminalLeaf, TopEdgePane};
pub use types::{
    hit_test_panes, Direction, DragQuadrant, HeaderMode, PaneDropOutcome, PaneId, PaneRect,
    SplitDirection,
};
pub use window::Window;
pub use workspace::{ChangeSummary, OpError, Workspace};
