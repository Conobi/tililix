//! GObject state of the terminal widget. Each child module owns one concern
//! and keeps its state in a struct of its own, grouped here as one field.

mod age_inputs;
mod animation;
mod clipboard;
mod compression;
mod controllers;
mod draw;
mod focus;
mod ime;
mod keys;
mod links;
mod paste;
mod pointer;
mod pty_io;
mod scroll;
mod search;
mod search_cells;
mod selection;
mod visibility;

#[cfg(test)]
pub(super) use links::WALK_CAP;
pub(crate) use search::SearchUi;

use animation::AnimationState;
use compression::CompressionState;
use draw::FrameState;
use focus::FocusState;
use pty_io::PaneIo;
use selection::SelectionState;
use visibility::VisibilityState;

use std::cell::RefCell as StdRefCell;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::OnceLock;

use glib::subclass::prelude::*;
use glib::subclass::Signal;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use tililix_vt::{enable_kitty_graphics, install_png_decoder, Terminal};

use crate::input::GhosttyInput;
use std::time::Duration;
use tililix_core::bench::LockSite;
use tililix_core::CursorStyle;
use tililix_term::shared::{TerminalShared, TryLock};

thread_local! {
    /// What the next terminal's child runs and the pane number exported to
    /// it, consumed by `constructed()`. Set by `TabWidget::create_terminal`.
    pub(crate) static PENDING_LAUNCH: StdRefCell<Option<(tililix_pty::Launch, Option<u32>)>> = const { StdRefCell::new(None) };
    /// Profile font family, consumed by `constructed()`.
    pub(crate) static PROFILE_FONT_FAMILY: StdRefCell<Option<String>> = const { StdRefCell::new(None) };
    /// Profile font size, consumed by `constructed()`.
    pub(crate) static PROFILE_FONT_SIZE: StdRefCell<Option<f64>> = const { StdRefCell::new(None) };
    /// Profile cursor style, consumed by `constructed()`.
    pub(crate) static PROFILE_CURSOR_STYLE: StdRefCell<Option<CursorStyle>> = const { StdRefCell::new(None) };
    /// Profile scrollback lines, consumed by `constructed()`.
    pub(crate) static PROFILE_SCROLLBACK: StdRefCell<Option<usize>> = const { StdRefCell::new(None) };
}

/// Initial terminal rows.
const INITIAL_ROWS: usize = 24;
/// Initial terminal columns.
const INITIAL_COLS: usize = 80;

/// Kitty image storage per screen, in bytes: Ghostty's default
/// `image-storage-limit`.
const KITTY_IMAGE_STORAGE_BYTES: u64 = 320 * 1000 * 1000;

/// Selection overlay RGBA in `0..=1` until the pane's accent is resynced.
const DEFAULT_SELECTION_COLOR: (f64, f64, f64, f64) = (0.4, 0.6, 1.0, 0.3);

/// Inner implementation for [`super::TerminalWidget`].
pub struct TerminalWidget {
    /// The GL surface covering the whole pane wrapper, header strip included.
    /// Created during `constructed` and unparented during `dispose`.
    pub(super) surface: RefCell<Option<crate::pane_surface::PaneSurface>>,
    /// The terminal behind its lock; GTK code reaches it only through
    /// [`Self::with_terminal`].
    shared: RefCell<Option<Arc<TerminalShared>>>,
    /// The child process, its parse thread and the PTY writer.
    pub(super) io: PaneIo,
    /// Renderer and what it reuses between frames.
    pub(super) frame: FrameState,
    /// Selection, its auto-scroll and the hovered URL.
    pub(super) sel: SelectionState,
    /// Keyboard focus and cursor blink.
    pub(super) focus: FocusState,
    /// Whether the pane can be seen.
    pub(super) vis: VisibilityState,
    /// The Kitty animation timer and the clock it ticks on.
    pub(super) anim: AnimationState,
    /// The idle scrollback compression timer and its gate.
    pub(super) comp: CompressionState,
    /// The input method, its preedit and the text it commits.
    pub(super) ime: ime::ImState,
    /// Programs' clipboard requests: the terminal's switches and the dialogs.
    pub(super) clip: clipboard::ClipboardState,
    /// Cell-age inputs: the last typed key, the paste window, viewport moves.
    pub(super) age: age_inputs::AgeInputState,
    /// The find card's state and the pane's search maintainer handle.
    pub(super) search: search::SearchState,
    /// Input encoder for translating GDK key/mouse events to VT sequences.
    input: RefCell<Option<GhosttyInput>>,
    /// Set by a primary press that only moved the focus here, so its
    /// release is swallowed too and the program never sees half a click.
    suppress_primary_release: Cell<bool>,
    /// Buttons (bit = GDK button number) whose tracked press over the inset
    /// strip was swallowed; that button's next release is swallowed too.
    swallowed_presses: Cell<u32>,
    /// Selection overlay RGBA in `0..=1`: the pane's accent, set by resync.
    pub(super) selection_color: Cell<(f64, f64, f64, f64)>,
    /// The most recent OSC title, if any.
    pub(super) current_title: RefCell<String>,
    /// Title read from the pane's process when no program sent one; see
    /// [`super::TerminalWidget::display_title`].
    pub(super) derived_title: RefCell<String>,
    /// Pending single-shot refresh of `derived_title`; see `arm_title_refresh`.
    pub(super) title_refresh: RefCell<Option<glib::SourceId>>,
    /// True once the shell has sent an OSC 7 / OSC 9;9 report; from then on it alone names
    /// the shaders' directory (see `TerminalWidget::directory_path`).
    pub(super) osc7_seen: Cell<bool>,
    /// Last known mouse position in pixel coordinates.
    ///
    /// Updated by the motion controller on every mouse move, read by the
    /// scroll handler when mouse tracking is active (the encoder needs
    /// the pointer position to report cell coordinates).
    last_mouse_pos: Cell<(f64, f64)>,
    /// The font the pane's profile asks for; applied at the surface's scale.
    pub(super) font_request: RefCell<crate::font_request::FontRequest>,
    /// This pane's zoom over the profile's size; every pane starts at 100%.
    pub(super) font_zoom: Cell<tililix_core::FontZoom>,
    /// Which grid changes and zooms show the size hint.
    pub(super) size_hint: RefCell<tililix_core::SizeHintTracker>,
    /// Set by `set_zoom` while it re-applies the font: a grid change then
    /// shows the zoom with the size, and clears it.
    pub(super) zoom_hint_pending: Cell<bool>,
    /// The profile cursor style last fed as DECSCUSR (at construction or by
    /// `apply_cursor_config`); a program's own DECSCUSR is not tracked.
    pub(super) applied_cursor_style: Cell<Option<CursorStyle>>,
    /// The font the profile last asked for, refused or not: what a font configuration
    /// change retries. None until a profile font was applied.
    pub(super) wanted_font: RefCell<Option<crate::font_request::FontRequest>>,
    /// Cached unfocused text transparency from appearance config.
    pub(super) config_unfocused_text_transparency: Cell<f64>,
    /// Cached unfocused text desaturation from appearance config.
    pub(super) config_unfocused_text_desaturation: Cell<f64>,
    /// GtkAdjustment driving the scrollbar, synced from terminal.scrollbar_state().
    pub(super) scroll_adjustment: gtk4::Adjustment,
    /// True while programmatically updating the adjustment (suppresses value-changed handler).
    is_programmatic_scroll: Cell<bool>,
    /// True while the user is dragging the scrollbar thumb (suppresses programmatic sync).
    pub(super) is_user_dragging: Cell<bool>,
    /// Weak reference to the scrollbar widget for visibility toggling.
    pub(super) scrollbar_widget: RefCell<Option<glib::WeakRef<gtk4::Scrollbar>>>,
    /// Cached color profile for context color harmonization.
    pub(super) scheme_color_profile: RefCell<Option<tililix_core::context::SchemeColorProfile>>,
    /// The colours this pane's scheme asks for, before any context tint.
    /// Kept so the tint can be recomputed, or removed, without the caller
    /// having to re-resolve the profile.
    pub(super) base_colors: RefCell<Option<tililix_core::ColorConfig>>,
    /// The terminal's default background as last read: the scheme's, or the
    /// one a program set (OSC 11). The pane background is mixed from it.
    pub(super) terminal_background: Cell<Option<tililix_core::HexColor>>,
    /// The pane's default background as its tab last pushed it (scheme
    /// background, context tint, global opacity); `None` until the first push.
    pub(super) pane_background: Cell<Option<tililix_core::PaneBackground>>,
    /// The pane's public (CLI / `TILILIX_PANE`) number, fixed at
    /// construction; `None` outside an application.
    pub(super) pane_number: Cell<Option<u32>>,
    /// This pane's key in its window's pacer; never changes.
    pub(super) pane_key: super::PaneKey,
    /// Bench scanners and frame bookkeeping.
    #[cfg(feature = "bench")]
    pub(super) bench: RefCell<crate::bench::PaneBench>,
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self {
            surface: RefCell::new(None),
            shared: RefCell::new(None),
            io: PaneIo::default(),
            frame: FrameState::default(),
            sel: SelectionState::default(),
            focus: FocusState::default(),
            vis: VisibilityState::default(),
            anim: AnimationState::default(),
            comp: CompressionState::default(),
            ime: ime::ImState::default(),
            clip: clipboard::ClipboardState::default(),
            age: age_inputs::AgeInputState::default(),
            search: search::SearchState::default(),
            input: RefCell::new(None),
            suppress_primary_release: Cell::new(false),
            swallowed_presses: Cell::new(0),
            selection_color: Cell::new(DEFAULT_SELECTION_COLOR),
            current_title: RefCell::new(String::new()),
            derived_title: RefCell::new(String::new()),
            title_refresh: RefCell::new(None),
            osc7_seen: Cell::new(false),
            last_mouse_pos: Cell::new((0.0, 0.0)),
            font_request: RefCell::new(crate::font_request::FontRequest::default()),
            font_zoom: Cell::new(tililix_core::FontZoom::DEFAULT),
            size_hint: RefCell::new(tililix_core::SizeHintTracker::default()),
            zoom_hint_pending: Cell::new(false),
            applied_cursor_style: Cell::new(None),
            wanted_font: RefCell::new(None),
            config_unfocused_text_transparency: Cell::new(0.2),
            config_unfocused_text_desaturation: Cell::new(0.1),
            scroll_adjustment: gtk4::Adjustment::new(0.0, 0.0, 0.0, 1.0, 0.0, 0.0),
            is_programmatic_scroll: Cell::new(false),
            is_user_dragging: Cell::new(false),
            scrollbar_widget: RefCell::new(None),
            scheme_color_profile: RefCell::new(None),
            base_colors: RefCell::new(None),
            terminal_background: Cell::new(None),
            pane_background: Cell::new(None),
            pane_number: Cell::new(None),
            pane_key: super::PaneKey::mint(),
            #[cfg(feature = "bench")]
            bench: RefCell::default(),
        }
    }
}

#[glib::object_subclass]
impl ObjectSubclass for TerminalWidget {
    const NAME: &'static str = "TililixTerminalWidget";
    type Type = super::TerminalWidget;
    type ParentType = gtk4::Widget;

    fn class_init(klass: &mut Self::Class) {
        klass.set_layout_manager_type::<gtk4::BinLayout>();
        klass.set_accessible_role(gtk4::AccessibleRole::Group);
    }
}

impl ObjectImpl for TerminalWidget {
    fn signals() -> &'static [Signal] {
        static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
        SIGNALS.get_or_init(|| {
            vec![
                Signal::builder("shell-exited").build(),
                Signal::builder("title-changed")
                    .param_types([String::static_type()])
                    .build(),
                Signal::builder("context-menu-requested")
                    .param_types([f64::static_type(), f64::static_type()])
                    .build(),
                Signal::builder("bell").build(),
                Signal::builder("desktop-notification")
                    .param_types([String::static_type(), String::static_type()])
                    .build(),
                Signal::builder("progress")
                    .param_types([u8::static_type(), i32::static_type()])
                    .build(),
                // The text of the size hint to show: the grid changed or the
                // pane zoomed (see `SizeHintTracker`).
                Signal::builder("size-hint")
                    .param_types([String::static_type()])
                    .build(),
                // Text was put on the clipboard: a user copy, or a program's
                // write the clipboard settings let through.
                Signal::builder("copied").build(),
                // The OSC 8 link under the pointer changed or moved: its
                // target (empty when none is hovered), the pointer's x and
                // the top and bottom edges of its rows in widget px, and
                // whether its pill shows now (Ctrl is held) or after the
                // hover delay.
                Signal::builder("hovered-link")
                    .param_types([
                        String::static_type(),
                        f64::static_type(),
                        f64::static_type(),
                        f64::static_type(),
                        bool::static_type(),
                    ])
                    .build(),
            ]
        })
    }

    fn constructed(&self) {
        self.parent_constructed();

        let widget = self.obj();

        // --- Install the PNG decoder (process-global, once) ---
        use std::sync::Once;
        static PNG_DECODER_INIT: Once = Once::new();
        PNG_DECODER_INIT.call_once(|| {
            install_png_decoder();
        });

        // Read per-profile overrides seeded by create_terminal().
        let defaults = tililix_core::Profile::default();
        // Seeded by `create_terminal`, which then applies the whole profile
        // (features and ligatures too): the font is applied once, there.
        let seeded_family = PROFILE_FONT_FAMILY.with(|s| s.borrow_mut().take());
        let profile_follows = seeded_family.is_some();
        let font_family = seeded_family.unwrap_or(defaults.font_family.clone());
        let font_size = PROFILE_FONT_SIZE
            .with(|s| s.borrow_mut().take())
            .unwrap_or(defaults.font_size);
        let cursor_style = PROFILE_CURSOR_STYLE
            .with(|s| s.borrow_mut().take())
            .unwrap_or(defaults.cursor_style);
        let scrollback = PROFILE_SCROLLBACK
            .with(|s| s.borrow_mut().take())
            .unwrap_or(defaults.scrollback_lines);

        // The profile's family and size; its weights, feature and
        // ligature switches arrive with `apply_font_config`, called by
        // `create_terminal`.
        *self.font_request.borrow_mut() = crate::font_request::FontRequest {
            family: font_family,
            points: font_size,
            ..crate::font_request::FontRequest::default()
        };

        // --- Create the VT terminal ---
        let mut terminal = Terminal::new(INITIAL_ROWS, INITIAL_COLS, scrollback)
            .expect("libghostty-vt terminal creation should succeed");
        self.attach_clipboard(terminal.clipboard_shared());

        // Enable Kitty graphics: all transmission mediums.
        if let Err(e) = enable_kitty_graphics(&mut terminal, KITTY_IMAGE_STORAGE_BYTES) {
            log::warn!("Kitty graphics left disabled: {e}");
        }

        // The profile's cursor, also the one DECSCUSR 0 restores.
        super::appearance::write_profile_cursor(&mut terminal, cursor_style);
        self.applied_cursor_style.set(Some(cursor_style));

        // VT color overrides are set by apply_profile_scheme in
        // create_terminal, which always runs before the first frame.

        // --- Create the input encoder ---
        let input = GhosttyInput::new();

        // Focus edges before this point found no terminal to tell.
        terminal.set_focused(self.is_focused_pane());

        // The terminal is shared first: the PTY side's parse thread holds it.
        *self.shared.borrow_mut() = Some(TerminalShared::new(terminal));
        self.spawn_maintainer();
        self.start_pty_io();
        self.install_surface();
        if !profile_follows {
            self.apply_font();
        }

        *self.input.borrow_mut() = Some(input);
        // Make this widget focusable so it can receive keyboard events.
        widget.set_focusable(true);
        widget.set_hexpand(true);
        widget.set_vexpand(true);

        self.setup_event_controllers();
        self.install_visibility_tracking();

        // Start cursor blink timer (default cursor is blinking bar).
        self.start_cursor_blink();

        // The label carries the pane's public number, the one the CLI
        // lists and the shell sees as `TILILIX_PANE`. A pane keeps that
        // number for life (moves between tabs keep the widget), so the
        // label is set once here and never re-indexed.
        let label = super::accessible_label(self.pane_number.get());
        widget.update_property(&[gtk4::accessible::Property::Label(&label)]);
    }

    fn dispose(&self) {
        // A closing pane's dialogs go with it, before anything they could act on.
        self.close_clipboard_dialogs();
        self.stop_animation_timer();
        self.stop_compression_timer();
        self.stop_title_refresh();
        self.stop_cursor_blink();
        self.forget_shader();

        // The maintainer reads the terminal under its lock, so it stops (and
        // is joined) while the terminal is still there, and outside any borrow.
        if let Some(maintainer) = self.maintainer_for_dispose() {
            maintainer.stop();
        }
        self.stop_pty_io();

        // Drop VT state.
        self.input.borrow_mut().take();
        self.shared.borrow_mut().take();

        // Unparent the surface; dropping it drops the presenter and its GL objects.
        if let Some(surface) = self.surface.borrow_mut().take() {
            surface.unparent();
        }
    }
}

impl WidgetImpl for TerminalWidget {
    fn measure(&self, orientation: gtk4::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
        let min = 80;
        let nat = match orientation {
            gtk4::Orientation::Horizontal => 800,
            gtk4::Orientation::Vertical => 600,
            _ => 400,
        };
        (min, nat, -1, -1)
    }

    fn realize(&self) {
        self.parent_realize();
        self.ime_attach();
    }

    fn unrealize(&self) {
        self.ime_detach();
        self.parent_unrealize();
    }
}

impl TerminalWidget {
    /// The only way GTK code reaches the terminal: runs `f` under the
    /// terminal lock and returns what `f` returns. `None` once the terminal
    /// is gone, or when the lock is refused (nested on this thread: a debug
    /// build panics instead).
    ///
    /// The `Arc` is cloned out of `shared` first, so no `RefCell` borrow is
    /// held while `f` runs. `f` returns plain data and does no GTK work (no
    /// signal, no widget call, no `queue_draw`). `site` tags the bench
    /// lock-wait histogram.
    pub(super) fn with_terminal<T>(
        &self,
        site: LockSite,
        f: impl FnOnce(&mut Terminal) -> T,
    ) -> Option<T> {
        let shared = self.shared.borrow().clone()?;
        shared.with_terminal(site, f)
    }

    /// The pane's shared terminal, for tests that hold its lock from another thread.
    #[cfg(test)]
    pub(in crate::terminal_widget) fn shared_for_test(&self) -> Option<Arc<TerminalShared>> {
        self.shared.borrow().clone()
    }

    /// Drops the pane's terminal as closing the pane does: `with_terminal` returns `None` from now.
    #[cfg(test)]
    pub(in crate::terminal_widget) fn drop_terminal_for_test(&self) {
        self.shared.borrow_mut().take();
    }

    /// [`Self::with_terminal`] that gives up after `budget` (`TimedOut`);
    /// `Refused` once the terminal is gone or when nested. Same rules for `f`.
    pub(super) fn try_with_terminal_for<T>(
        &self,
        site: LockSite,
        budget: Duration,
        f: impl FnOnce(&mut Terminal) -> T,
    ) -> TryLock<T> {
        let Some(shared) = self.shared.borrow().clone() else {
            return TryLock::Refused;
        };
        shared.try_with_terminal_for(site, budget, f)
    }
}

#[cfg(test)]
mod tests {
    use super::KITTY_IMAGE_STORAGE_BYTES;

    // The only path that builds the terminal is display-gated, so the
    // contract is pinned on the constant.
    #[test]
    fn kitty_storage_matches_ghosttys_default() {
        assert_eq!(KITTY_IMAGE_STORAGE_BYTES, 320_000_000);
    }
}
