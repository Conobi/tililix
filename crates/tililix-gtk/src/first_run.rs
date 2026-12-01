//! First-run setup: on the first launch without `config.toml`, a dialog over the first window
//! creates the first profile (name, theme, font and size, shaders), then shows a page of tips.
//!
//! Page 1 edits a draft profile kept only in the in-memory config. The draft is applied
//! through [`Application::replace_config`], the path a reload takes, so the panes and the
//! light/dark chrome follow it live. Config writes are held meanwhile: closing the window or
//! quitting writes nothing, and the setup shows again at the next launch. Done writes the
//! profile and Skip writes [`SKIP_TOML`]. Both create `config.toml` exclusively: when another
//! instance's file appears first (before or at Done), that file is loaded instead and a toast
//! says so.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::Path;
use std::rc::Rc;

use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::cli::SpawnOpts;
use tililix_core::config::{first_run_toml, FirstRunLook, SKIP_TOML};
use tililix_core::profile::library_entry_text;
use tililix_core::{ColorScheme, Profile, ShaderPath, ThemeLibrary, DEFAULT_SCHEME};

use crate::application::Application;
use crate::bidi::user_text;
use crate::preferences::FontChoice;
use crate::window::Window;
use tililix_i18n::{gettext, gettext_noop, pgettext, Lang};

/// The dialog's CSS class; tests find the dialog by it.
const CSS_CLASS: &str = "first-run";
/// The dialog's content width, logical px. Its height follows the step shown ([`Session::fit`]).
const DIALOG_WIDTH: i32 = 480;
/// Each step's side margin, logical px: every step's content sits on one column this far
/// from both sides of the dialog.
const SIDE_MARGIN: i32 = 30;
/// Inner side padding of a Ready tile, logical px: libadwaita's own row padding, so the
/// tiles, the default terminal row and the footnote share one inner left edge.
const READY_PADDING: i32 = 12;
/// Inner top and bottom padding of a Ready tile, logical px.
const READY_TILE_VPAD: i32 = 6;
/// Gap between a tile's icon and its name, logical px.
const READY_ICON_GAP: i32 = 6;
/// Gaps between the Ready step's blocks, logical px, all multiples of 6 (GNOME HIG).
/// Tile grid to footnote.
const READY_GAP_NOTE: i32 = 12;
/// Footnote to the default terminal row, that row (or the footnote) to Start, and Start to the
/// carousel's dots.
const READY_GAP_BLOCK: i32 = 18;
/// Margin above the carousel's dots, logical px.
const DOTS_MARGIN_TOP: i32 = 6;
/// Space libadwaita keeps above the selected dot inside the indicator
/// (`DOTS_MARGIN` in `adw-carousel-indicator-dots.c`).
const DOTS_INNER_TOP: i32 = 6;
/// Width of a theme card's preview, logical px: three cards and their padding fit the column.
const PREVIEW_WIDTH: i32 = 108;
/// Width of a theme card, so the 3×3 grid's columns line up on the step's column.
const CARD_WIDTH: i32 = 132;
/// Navigation tag of the steps, the root page.
const STEPS_TAG: &str = "steps";
/// The one profile the setup creates; it can be renamed in Preferences. A config key, so
/// English whatever the UI language, like every profile name.
// i18n-ignore: profile names are config keys and stay English
const PROFILE_NAME: &str = "Default";
/// CSS class of the header's Next button; tests find it by it.
const FORWARD_CLASS: &str = "first-run-forward";
/// CSS class of a theme card, styled by [`SETUP_CSS`].
const CARD_CLASS: &str = "first-run-card";
/// CSS class of a card's rounded preview (sample and palette strip).
const PREVIEW_CLASS: &str = "first-run-preview";
/// Height of a card's three-line sample, logical px.
const SAMPLE_HEIGHT: i32 = 34;
/// CSS class of a card's palette strip; tests count its swatches.
const PALETTE_CLASS: &str = "first-run-palette";
/// The Light side's themes, in order; those the library holds show.
const LIGHT_THEMES: [&str; 9] = [
    "tililix-light",
    "catppuccin-latte",
    "github-light",
    "solarized-light",
    "gruvbox-light",
    "one-light",
    "rose-pine-dawn",
    "tokyo-night-day",
    "ayu-light",
];
/// Most theme cards on one side of the Theme step: a 3×3 grid.
const THEME_CARDS: usize = 9;
/// Navigation tag of the More themes… page.
const MORE_THEMES_TAG: &str = "more-themes";
/// The setup's icons, all bundled (`resources/`): an icon theme may lack any other name.
const BACK_ICON: &str = "tililix-back-symbolic";
const GO_NEXT_ICON: &str = "tililix-go-next-symbolic";
const SHADER_ICON: &str = "tililix-shader-symbolic";
const CHECK_ICON: &str = "tililix-circle-check-symbolic";
const EXTERNAL_LINK_ICON: &str = "tililix-external-link-symbolic";
const SPLIT_RIGHT_ICON: &str = "tililix-dock-to-left-symbolic";
const SPLIT_DOWN_ICON: &str = "tililix-dock-to-bottom-symbolic";
const NEW_TAB_ICON: &str = "tililix-new-window-symbolic";
const SWITCH_PANES_ICON: &str = "tililix-switch-panes-symbolic";
const SEARCH_ICON: &str = "tililix-search-symbolic";
const CLOSE_PANE_ICON: &str = "tililix-close-symbolic";
/// Height of the Font step's typeface list, logical px (about six rows); it scrolls inside.
const FONT_LIST_HEIGHT: i32 = 120;
/// Height of the Font step's preview, logical px.
const FONT_PREVIEW_HEIGHT: i32 = 64;
/// CSS class of the two lists that scroll inside their own box: the typefaces and a long
/// shader list. Nothing else in the steps scrolls.
const INNER_LIST_CLASS: &str = "first-run-inner-list";
/// The scroller around each step in the carousel.
const STEP_SCROLLER_CLASS: &str = "first-run-step";
/// Height past which the Shaders step's list scrolls inside its box (about six rows).
const SHADER_LIST_HEIGHT: i32 = 300;
/// Space above and below every step's title and subtitle, logical px.
const TITLE_SPACE: i32 = 8;
/// The file the setup creates in the config folder.
const CONFIG_FILE: &str = "config.toml";
/// Response ids of the "Skip setup?" alert.
const CONTINUE: &str = "continue";
const SKIP: &str = "skip";

/// How the launch that opens the first window was asked for; only `Plain` shows the setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LaunchKind {
    /// Bare `tililix` or a desktop launcher; `--cwd` and `--title` keep it plain.
    #[default]
    Plain,
    /// `-e`/`--`: the user asked for a command.
    Command,
    /// `--profile`: the user named a profile.
    Profile,
    /// A remote-control call (`OpenWindow`) opened the first window.
    Remote,
}

impl LaunchKind {
    /// The kind of bare `tililix` with `opts`; `-e` wins over `--profile`.
    pub(crate) fn of(opts: &SpawnOpts) -> Self {
        if opts.argv.is_some() {
            Self::Command
        } else if opts.profile.is_some() {
            Self::Profile
        } else {
            Self::Plain
        }
    }
}

/// Whether the first window shows the setup. The launch must be `Plain`, and the config
/// file missing (see [`is_missing`]); any other read error is not a first run.
pub(crate) fn should_show(config_read: &io::Result<String>, launch: &LaunchKind) -> bool {
    *launch == LaunchKind::Plain && is_missing(config_read, &crate::config_watcher::config_path())
}

/// The read of `path` gave `NotFound` and not even a link sits there. A dangling symlink
/// counts as a file: the user put it there, so the setup must not replace it.
fn is_missing(read: &io::Result<String>, path: &Path) -> bool {
    matches!(read, Err(e) if e.kind() == io::ErrorKind::NotFound)
        && std::fs::symlink_metadata(path).is_err()
}

/// Called after `activate` or `OpenWindow` opens a window. The first call takes what
/// `startup` read; when [`should_show`] agrees, it shows the setup over the first window.
/// Every later call finds nothing to take.
pub(crate) fn on_first_window(app: &Application, launch: LaunchKind) {
    let Some(read) = app.take_first_run_read() else {
        return;
    };
    if !should_show(&read, &launch) {
        return;
    }
    if let Some(window) = app.known_windows().into_iter().next() {
        present(app, &window);
    }
}

/// The reload path just read a `config.toml`. While page 1 is open, it came from another
/// instance (the setup writes only after page 1), so the setup ends and that file is kept.
pub(crate) fn config_file_loaded() {
    let open = OPEN.with(|open| open.borrow().clone());
    if let Some(session) = open {
        if session.stage.get() == Stage::Editing {
            session.kept_elsewhere(false);
        }
    }
}

/// Where an open setup is; only `Editing` takes edits and reacts to a `config.toml`
/// appearing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Page 1 is open; the draft is live in memory and writes are held.
    Editing,
    /// Done or Skip is writing `config.toml`.
    Writing,
    /// The dialog closed or its window went away.
    Closed,
}

/// The setup's steps, in order. `Effects` is left out under `--no-shaders` or with no shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Welcome,
    Theme,
    Font,
    Look,
    Effects,
    Ready,
}

impl Step {
    /// The steps that edit the draft show Skip setup in the header.
    fn skippable(self) -> bool {
        matches!(self, Self::Theme | Self::Font | Self::Look | Self::Effects)
    }
}

/// This setup's steps; `Effects` only when `effects`.
fn step_list(effects: bool) -> Vec<Step> {
    [
        Step::Welcome,
        Step::Theme,
        Step::Font,
        Step::Look,
        Step::Effects,
        Step::Ready,
    ]
    .into_iter()
    .filter(|step| effects || *step != Step::Effects)
    .collect()
}

/// One open setup: its dialog and the draft profile page 1 edits.
struct Session {
    app: Application,
    window: glib::WeakRef<Window>,
    dialog: adw::Dialog,
    nav: adw::NavigationView,
    draft: RefCell<Profile>,
    stage: Cell<Stage>,
    /// The Font step's built-in picker; kept here, as its handlers hold it weakly.
    font_browser: RefCell<Option<crate::preferences::font_picker::FontBrowser>>,
    /// The "Skip setup?" alert while it is open; closed with the dialog.
    alert: RefCell<Option<adw::AlertDialog>>,
    /// The steps, one carousel page each; never swiped, moved by [`Session::show`].
    carousel: adw::Carousel,
    steps: Vec<Step>,
    /// Index in `steps` of the step on screen (the carousel's target).
    at: Cell<usize>,
    /// The header's ‹ back arrow, on the editing steps.
    back: gtk4::Button,
    /// The header's Next, on the editing steps: its label, then a forward arrow.
    forward: gtk4::Button,
    /// The header's Skip, on the editing steps; it asks first.
    header_skip: gtk4::Button,
    /// Drawn in the body's colour, no title; its ✕ shows on Ready only.
    header: adw::HeaderBar,
    /// Welcome's Customize quickly, the default widget there.
    get_started: gtk4::Button,
    /// Ready's Start Using Tililix, which closes; the default widget there.
    start: gtk4::Button,
    /// The Theme step's cards by theme slug, both sides; [`Session::sync_theme_cards`] ticks
    /// the draft's.
    theme_cards: RefCell<Vec<(String, gtk4::ToggleButton)>>,
    /// The global look the Look step edits, applied with the draft profile.
    look: Cell<FirstRunLook>,
    /// The Look step's accent chips, redrawn when the draft's theme changes.
    accent: RefCell<Option<crate::preferences::AccentChips>>,
    /// What the Ready page's default terminal checkbox reads and what Start writes; built
    /// once per setup.
    default_terminal: Rc<crate::default_terminal::Env>,
    /// Ready's "Make Tililix my default terminal": hidden until the system has been read.
    default_offer: crate::default_terminal::Offer,
}

thread_local! {
    /// The open setup, for [`config_file_loaded`], which the reload path calls.
    static OPEN: RefCell<Option<Rc<Session>>> = const { RefCell::new(None) };
}

impl Session {
    /// Puts `profile` in the in-memory config as the default profile and applies it like a
    /// reload; nothing is written.
    fn apply(&self, profile: &Profile) {
        let mut config = self.app.config();
        config
            .profiles
            .insert(config.default_profile.clone(), profile.clone());
        let look = self.look.get();
        config.appearance.background_opacity = look.background_opacity;
        config.notifications.accent_color = look.accent_color;
        self.app.replace_config(config);
        if let Some(accent) = self.accent.borrow().as_ref() {
            accent.redraw();
        }
    }

    /// Changes the global look with `change` and applies it with the draft; ignored once the
    /// editing steps are left.
    fn edit_look(&self, change: impl FnOnce(&mut FirstRunLook)) {
        if self.stage.get() != Stage::Editing {
            return;
        }
        let mut look = self.look.get();
        change(&mut look);
        self.look.set(look);
        let draft = self.draft.borrow().clone();
        self.apply(&draft);
    }

    /// Changes the draft with `change` and applies it; ignored once page 1 is left.
    fn edit(&self, change: impl FnOnce(&mut Profile)) {
        if self.stage.get() != Stage::Editing {
            return;
        }
        let draft = {
            let mut draft = self.draft.borrow_mut();
            change(&mut draft);
            draft.clone()
        };
        self.apply(&draft);
    }

    /// Another instance's `config.toml` won: the setup ends without writing, and a save noted
    /// while writes were held is dropped, so that file is never rewritten. With `load`, this
    /// reads that file through the reload path; the reload path itself passes false, because
    /// it loads the file next.
    fn kept_elsewhere(self: &Rc<Self>, load: bool) {
        self.stage.set(Stage::Closed);
        self.detach();
        // A save noted while held (another window's Preferences) would rewrite that file.
        self.app.discard_held_config_write();
        self.app.hold_config_writes(false);
        if load {
            self.app.reload_config();
        }
        if let Some(alert) = self.alert.take() {
            alert.force_close();
        }
        self.dialog.force_close();
        if let Some(window) = self.window.upgrade() {
            show_toast(
                &self.app,
                &window,
                // Translators: [toast] Terminal window › Notification after the First-run setup. Another Tililix window saved its settings first, so this setup's choices were dropped. Max 60 chars.
                &gettext("Settings from another Tililix window were kept"),
                "",
            );
        }
    }

    /// Done (Start Using Tililix, or ✕ or Escape on the last step): writes `config.toml` for
    /// the draft as the `Default` profile, makes it the live default profile and closes. The
    /// only write the setup makes besides Skip; moving between steps writes nothing. A file
    /// another instance wrote first is kept instead.
    fn done(self: &Rc<Self>) {
        if self.stage.get() != Stage::Editing {
            return;
        }
        self.stage.set(Stage::Writing);
        let profile = self.draft.borrow().clone();
        match write_config(&first_run_toml(PROFILE_NAME, &profile, &self.look.get())) {
            Ok(()) => {}
            Err(WriteError::Taken) => return self.kept_elsewhere(true),
            Err(WriteError::Failed(e)) => return self.failed(e),
        }
        let mut config = self.app.config();
        let previous = std::mem::replace(&mut config.default_profile, PROFILE_NAME.to_owned());
        config.profiles.remove(&previous);
        config.profiles.insert(PROFILE_NAME.to_owned(), profile);
        config.profile_order = vec![PROFILE_NAME.to_owned()];
        self.app.replace_config(config);
        self.app.hold_config_writes(false);
        self.stage.set(Stage::Closed);
        self.detach();
        let make_default = self.default_offer.check.is_active();
        self.dialog.force_close();
        if make_default {
            make_default_terminal(
                self.app.clone(),
                self.window.clone(),
                Rc::clone(&self.default_terminal),
            );
        }
    }

    /// Scrolls to step `index` and sets the header for it: on the editing steps the back
    /// arrow, Skip and Next; on Welcome nothing; on the last step the back arrow and ✕.
    fn show(&self, index: usize) {
        let Some(&step) = self.steps.get(index) else {
            return;
        };
        // The taller of both while the pages slide; `page-changed` settles on the new one.
        self.fit(&[self.at.replace(index), index]);
        let page = self
            .carousel
            .nth_page(u32::try_from(index).unwrap_or(u32::MAX));
        self.carousel.scroll_to(&page, true);
        let editing = step.skippable();
        self.back.set_visible(step != Step::Welcome);
        self.header_skip.set_visible(editing);
        self.forward.set_visible(editing);
        self.header.set_show_end_title_buttons(step == Step::Ready);
        let default = match step {
            Step::Welcome => &self.get_started,
            Step::Ready => &self.start,
            _ => &self.forward,
        };
        self.dialog.set_default_widget(Some(default));
    }

    /// Sets the dialog's height to the header, the tallest of `steps` and the dots, so the step
    /// shown fills the dialog with no space reserved for another step or a hidden row.
    fn fit(&self, steps: &[usize]) {
        let Some(toolbar) = self.carousel.ancestor(adw::ToolbarView::static_type()) else {
            return;
        };
        let natural =
            |widget: &gtk4::Widget| widget.measure(gtk4::Orientation::Vertical, DIALOG_WIDTH).1;
        let tallest = steps
            .iter()
            .filter_map(|&index| u32::try_from(index).ok())
            .filter(|&index| index < self.carousel.n_pages())
            .map(|index| natural(&self.carousel.nth_page(index)))
            .max()
            .unwrap_or(0);
        // Once laid out, the header and dots take what they were given; before, what they ask.
        let chrome = if self.carousel.height() > 0 {
            toolbar.height() - self.carousel.height()
        } else {
            natural(&toolbar) - natural(self.carousel.upcast_ref())
        };
        self.dialog.set_content_height(chrome + tallest);
    }

    /// Ticks the card of the draft's theme, or none when that theme has no card.
    fn sync_theme_cards(&self) {
        let current = self.draft.borrow().color_scheme.clone();
        for (slug, card) in self.theme_cards.borrow().iter() {
            card.set_active(*slug == current);
        }
    }

    /// Next: the next step; nothing is written until the last step is left.
    fn forward(&self) {
        let next = self.at.get() + 1;
        if next < self.steps.len() {
            self.show(next);
        }
    }

    /// A close attempt (✕, Escape): on the last step it does Done; anywhere else it asks
    /// "Skip setup?".
    fn close_attempted(self: &Rc<Self>) {
        if self.steps.get(self.at.get()) == Some(&Step::Ready) {
            self.done();
        } else {
            self.ask_to_skip();
        }
    }

    /// The back arrow: the step before.
    fn back(&self) {
        if let Some(previous) = self.at.get().checked_sub(1) {
            self.show(previous);
        }
    }

    /// Done or Skip could not create `config.toml`, and no file of another instance is there
    /// to load instead. The failure is logged and shown as the usual save-failure toast, the
    /// draft goes back to the default profile, writes resume and the dialog closes; with no
    /// file, the setup shows again at the next launch.
    fn failed(self: &Rc<Self>, error: io::Error) {
        self.stage.set(Stage::Closed);
        self.detach();
        self.restore_default();
        if let Some(alert) = self.alert.take() {
            alert.force_close();
        }
        self.dialog.force_close();
        let failure = crate::config_save::SaveFailure::Write(error);
        log::warn!(
            "not saving settings to {}: {failure}",
            crate::config_watcher::config_path().display()
        );
        if let Some(window) = self.window.upgrade() {
            show_toast(
                &self.app,
                &window,
                &gettext(crate::config_save::HEADLINE),
                &failure.reason(),
            );
        }
    }

    /// Skip: writes [`SKIP_TOML`], puts the default profile back and closes, without asking.
    /// A file another instance wrote first is kept instead.
    fn skip(self: &Rc<Self>) {
        if self.stage.get() != Stage::Editing {
            return;
        }
        self.stage.set(Stage::Writing);
        match write_config(SKIP_TOML) {
            Ok(()) => {}
            Err(WriteError::Taken) => return self.kept_elsewhere(true),
            Err(WriteError::Failed(e)) => return self.failed(e),
        }
        self.restore_default();
        self.stage.set(Stage::Closed);
        self.dialog.force_close();
    }

    /// Puts the default profile back in the draft and the live config, and resumes writes.
    fn restore_default(&self) {
        let fresh = crate::application::new_profile();
        *self.draft.borrow_mut() = fresh.clone();
        self.look.set(FirstRunLook::default());
        self.apply(&fresh);
        self.app.hold_config_writes(false);
    }

    /// Skip setup (the header button or Welcome's link) and a close attempt on steps 1–4 (✕,
    /// Escape, dismissing the bottom sheet) ask first.
    /// "Continue Setup" (the default, also Escape) keeps the dialog; "Skip" acts as the Skip
    /// button.
    fn ask_to_skip(self: &Rc<Self>) {
        if self.stage.get() != Stage::Editing || self.alert.borrow().is_some() {
            return;
        }
        let alert = adw::AlertDialog::new(
            // Translators: [dialog-heading] First-run setup › Skip question. Asked before leaving the setup without choosing a theme or font. Max 40 chars.
            Some(&gettext("Skip setup?")),
            Some(&gettext(
                // Translators: [dialog-body] First-run setup › Skip question. Says what skipping keeps.
                "Tililix will use the default profile. You can change it later in Preferences.",
            )),
        );
        // Translators: [dialog-response, mnemonic] First-run setup › Skip question. Goes back to the setup; keep exactly one underscore before the access key. Max 25 chars.
        alert.add_response(CONTINUE, &gettext("_Continue Setup"));
        // Translators: [dialog-response, mnemonic] First-run setup › Skip question. Leaves the setup with the default profile; keep exactly one underscore before the access key. Max 20 chars.
        alert.add_response(SKIP, &gettext("_Skip"));
        alert.set_default_response(Some(CONTINUE));
        alert.set_close_response(CONTINUE);
        let weak = Rc::downgrade(self);
        alert.connect_response(None, move |_, response| {
            let Some(session) = weak.upgrade() else {
                return;
            };
            session.alert.take();
            if response == SKIP {
                session.skip();
            }
        });
        *self.alert.borrow_mut() = Some(alert.clone());
        alert.present(Some(&self.dialog));
    }

    /// Page 1 went away without Done or Skip. Nothing is written, so the setup shows again at
    /// the next launch. `destroyed` is the setup's window when it is being destroyed (closed
    /// for good, or the app quitting); `None` when only the dialog closed. Writes stay held
    /// when no window remains or the app is quitting (the other windows are going too, and a
    /// release would let the shutdown flush write the defaults); otherwise the windows left
    /// get the default profile back and saves resume.
    fn abandon(self: &Rc<Self>, destroyed: Option<&Window>) {
        if self.stage.get() != Stage::Editing {
            return;
        }
        self.stage.set(Stage::Closed);
        let survivors = match destroyed {
            None => true,
            Some(_) if self.app.is_shutting_down() => false,
            Some(gone) => self.app.known_windows().iter().any(|w| w != gone),
        };
        if survivors {
            self.restore_default();
        }
        self.detach();
    }

    /// Forgets this setup, so [`config_file_loaded`] no longer finds it.
    fn detach(self: &Rc<Self>) {
        OPEN.with(|open| {
            let mut open = open.borrow_mut();
            if open.as_ref().is_some_and(|s| Rc::ptr_eq(s, self)) {
                *open = None;
            }
        });
    }

    /// The dialog closed: the setup is over for this process. If something outside closed it
    /// during page 1, the setup is abandoned.
    fn closed(self: &Rc<Self>) {
        self.abandon(None);
        self.stage.set(Stage::Closed);
        self.detach();
    }
}

/// Shows the setup over `window`, reading the system's default terminal from the process
/// environment.
pub(crate) fn present(app: &Application, window: &Window) {
    present_with(
        app,
        window,
        Rc::new(crate::default_terminal::Env::from_process()),
    );
}

/// [`present`] with an explicit default-terminal environment; tests point it at a temp dir.
fn present_with(app: &Application, window: &Window, env: Rc<crate::default_terminal::Env>) {
    let config = app.config();
    let mut draft = tililix_core::resolve_profile(None, &config.default_profile, &config.profiles)
        .0
        .clone();
    // An untouched theme follows the desktop, as a new profile does; a chosen one stays.
    let mut moved_to_desktop = false;
    if draft.color_scheme == DEFAULT_SCHEME {
        draft.color_scheme = crate::application::new_profile().color_scheme;
        moved_to_desktop = draft.color_scheme != DEFAULT_SCHEME;
    }
    // Translators: [window-title] First-run setup dialog. Read by screen readers as the dialog's name; the steps show their own titles. Max 30 chars.
    let welcome = gettext("Welcome");
    let dialog = adw::Dialog::new();
    dialog.set_title(&welcome);
    dialog.set_content_width(DIALOG_WIDTH);
    dialog.set_can_close(false);
    dialog.add_css_class(CSS_CLASS);
    let nav = adw::NavigationView::new();
    dialog.set_child(Some(&nav));
    let carousel = adw::Carousel::builder()
        .interactive(false)
        .allow_scroll_wheel(false)
        .vexpand(true)
        .build();
    let back = gtk4::Button::builder()
        .icon_name(BACK_ICON)
        // Translators: [tooltip] First-run setup › Back button. Returns to the previous step. Max 40 chars.
        .tooltip_text(gettext("Back"))
        .build();
    // Translators: [button] First-run setup › Header bar. Goes to the next step. Max 15 chars.
    let forward_label = gtk4::Label::new(Some(&gettext("Next")));
    let forward_content = gtk4::Box::builder().spacing(6).build();
    forward_content.append(&forward_label);
    forward_content.append(&gtk4::Image::from_icon_name(GO_NEXT_ICON));
    let forward = gtk4::Button::builder()
        .child(&forward_content)
        .css_classes(["suggested-action", FORWARD_CLASS])
        .build();
    let header = adw::HeaderBar::builder()
        .show_title(false)
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.add_css_class("flat");
    let header_skip = gtk4::Button::builder()
        // Translators: [button] First-run setup › Header bar. Asks whether to leave the setup with the default profile. Max 15 chars.
        .label(gettext("Skip"))
        .build();
    header_skip.add_css_class("flat");
    let get_started = gtk4::Button::builder()
        // Translators: [button] First-run setup › Welcome step. Starts the steps that pick a theme, a font and shaders. Max 30 chars.
        .label(gettext("Customize quickly"))
        .halign(gtk4::Align::Center)
        .build();
    let start = gtk4::Button::builder()
        // Translators: [button] First-run setup › Last step. Saves the choices and closes the setup. Max 30 chars.
        .label(gettext("Start Using Tililix"))
        .halign(gtk4::Align::Center)
        .build();
    for button in [&get_started, &start] {
        button.add_css_class("suggested-action");
        button.add_css_class("pill");
    }
    let effects = effect_names();
    let session = Rc::new(Session {
        app: app.clone(),
        window: window.downgrade(),
        dialog: dialog.clone(),
        nav: nav.clone(),
        draft: RefCell::new(draft),
        stage: Cell::new(Stage::Editing),
        font_browser: RefCell::default(),
        alert: RefCell::new(None),
        carousel: carousel.clone(),
        steps: step_list(effects.is_some()),
        at: Cell::new(0),
        back: back.clone(),
        forward: forward.clone(),
        header_skip: header_skip.clone(),
        header: header.clone(),
        get_started: get_started.clone(),
        start: start.clone(),
        theme_cards: RefCell::default(),
        look: Cell::new(FirstRunLook::default()),
        accent: RefCell::default(),
        default_terminal: env,
        default_offer: crate::default_terminal::Offer::new(),
    });
    if moved_to_desktop {
        // Before the steps are built: the Theme step opens on the side the chrome shows.
        let draft = session.draft.borrow().clone();
        session.apply(&draft);
    }
    install_css(&dialog);
    for step in &session.steps {
        let page = match step {
            Step::Welcome => welcome_step(&session),
            Step::Theme => theme_step(&session),
            Step::Font => font_step(&session),
            Step::Look => look_step(&session),
            Step::Effects => effects_step(&session, effects.clone().unwrap_or_default()),
            Step::Ready => ready_step(&session),
        };
        // A scroller per step, so one step's minimum height never sizes the dialog on
        // another (the carousel's minimum is its tallest page's). It only scrolls on a screen
        // too short for the step.
        carousel.append(
            &gtk4::ScrolledWindow::builder()
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .propagate_natural_height(true)
                .hexpand(true)
                .css_classes([STEP_SCROLLER_CLASS])
                .child(&page)
                .build(),
        );
    }
    let weak = Rc::downgrade(&session);
    back.connect_clicked(move |_| {
        if let Some(session) = weak.upgrade() {
            session.back();
        }
    });
    let weak = Rc::downgrade(&session);
    forward.connect_clicked(move |_| {
        if let Some(session) = weak.upgrade() {
            session.forward();
        }
    });
    let weak = Rc::downgrade(&session);
    header_skip.connect_clicked(move |_| {
        if let Some(session) = weak.upgrade() {
            session.ask_to_skip();
        }
    });
    let weak = Rc::downgrade(&session);
    start.connect_clicked(move |_| {
        if let Some(session) = weak.upgrade() {
            session.done();
        }
    });
    header.pack_start(&back);
    header.pack_end(&forward);
    header.pack_end(&header_skip);
    let dots = adw::CarouselIndicatorDots::builder()
        .carousel(&carousel)
        .margin_top(DOTS_MARGIN_TOP)
        .margin_bottom(12)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&carousel));
    toolbar.add_bottom_bar(&dots);
    nav.add(&adw::NavigationPage::with_tag(
        &toolbar, &welcome, STEPS_TAG,
    ));
    session.show(0);
    // Refit once styled (the first fit ran before the dialog had a root), when a slide ends,
    // and when the default-terminal offer shows or hides.
    let weak = Rc::downgrade(&session);
    dialog.connect_map(move |_| {
        if let Some(session) = weak.upgrade() {
            session.fit(&[session.at.get()]);
        }
    });
    let weak = Rc::downgrade(&session);
    carousel.connect_page_changed(move |_, index| {
        if let Some(session) = weak.upgrade() {
            session.fit(&[index as usize]);
        }
    });
    let weak = Rc::downgrade(&session);
    session.default_offer.list.connect_visible_notify(move |_| {
        if let Some(session) = weak.upgrade() {
            session.fit(&[session.at.get()]);
        }
    });
    let weak = Rc::downgrade(&session);
    dialog.connect_closed(move |_| {
        if let Some(session) = weak.upgrade() {
            session.closed();
        }
    });
    let weak = Rc::downgrade(&session);
    dialog.connect_close_attempt(move |_| {
        if let Some(session) = weak.upgrade() {
            session.close_attempted();
        }
    });
    // A close request reaches the dialog first (libadwaita turns it into a close attempt), so
    // the window goes only when it is destroyed, as quitting does. `destroy` is emitted only
    // once the last reference drops, but destroying a window always unrealizes it.
    let weak = Rc::downgrade(&session);
    window.connect_unrealize(move |leaving| {
        if let Some(session) = weak.upgrade() {
            session.abandon(Some(leaving));
        }
    });
    app.hold_config_writes(true);
    OPEN.with(|open| *open.borrow_mut() = Some(Rc::clone(&session)));
    dialog.present(Some(window));
    // The read is off the main thread; the checkbox appears in place when it says it applies.
    let env = Rc::clone(&session.default_terminal);
    let row = session.default_offer.row.downgrade();
    glib::spawn_future_local(async move {
        crate::default_terminal::reveal(&env, row).await;
    });
}

/// After Start with the checkbox ticked and the dialog gone: makes Tililix the default
/// terminal and tells the main window. Success is a toast with Undo, failure a toast with the
/// reason. Holds `env` and a weak `window`, so it outlives the dialog and never keeps the
/// window alive.
fn make_default_terminal(
    app: Application,
    window: glib::WeakRef<Window>,
    env: Rc<crate::default_terminal::Env>,
) {
    glib::spawn_future_local(async move {
        let outcome = crate::default_terminal::make_default(&env).await;
        let Some(main) = window.upgrade() else {
            return;
        };
        match outcome {
            Ok(()) => {
                let toast = show_toast(
                    &app,
                    &main,
                    // Translators: [toast] Terminal window › Notification after the First-run setup. Tililix was just made the default terminal; an Undo button follows. Max 40 chars.
                    &gettext("Tililix is now your default terminal"),
                    "",
                );
                if let Some(toast) = toast {
                    toast.add_action(
                        // Translators: [button] Terminal window › Notification after the First-run setup. Puts the previous default terminal back. Max 15 chars.
                        &gettext("Undo"),
                        move || undo_default_terminal(app, window, env),
                    );
                }
            }
            Err(error) => {
                log::warn!("default terminal: {error:?}");
                show_toast(&app, &main, &error.message(), "");
            }
        }
    });
}

/// Undo on the success toast: puts the previous default back; a failure is a toast with the
/// reason.
fn undo_default_terminal(
    app: Application,
    window: glib::WeakRef<Window>,
    env: Rc<crate::default_terminal::Env>,
) {
    glib::spawn_future_local(async move {
        if let Err(error) = crate::default_terminal::restore(&env).await {
            log::warn!("default terminal: {error:?}");
            if let Some(main) = window.upgrade() {
                show_toast(&app, &main, &error.message(), "");
            }
        }
    });
}

/// Shows `title` (and `body` when not empty) as a toast over `window`, placed like every
/// window toast; no pane sent it, so a click only dismisses it.
fn show_toast(
    app: &Application,
    window: &Window,
    title: &str,
    body: &str,
) -> Option<crate::toast::ToastWidget> {
    let content = crate::toast::ToastContent {
        origin: "",
        dot: None,
        colors: crate::notifications::window_toast_colors(app, window),
        title,
        body,
        target: None,
    };
    window.show_toast(&content, app.notifications_global().toast_position)
}

/// Why the setup could not create `config.toml`.
#[derive(Debug)]
enum WriteError {
    /// A readable `config.toml` is there: another instance finished first.
    Taken,
    /// Nothing loadable is there: the folder could not be made (a file or a dangling link at
    /// its path), the name is taken by something unreadable (a dangling symlink), or the
    /// write failed.
    Failed(io::Error),
}

/// Creates `config.toml` holding `text` in the config folder (created if missing). It never
/// replaces anything at that path. Only a name taken by a file that reads is another
/// instance's config; any other `AlreadyExists` is a failure, since nothing could be loaded.
fn write_config(text: &str) -> Result<(), WriteError> {
    let dir = crate::config_watcher::config_dir();
    crate::shader_library::ensure_dir(&dir).map_err(WriteError::Failed)?;
    match crate::atomic_file::create_new(&dir, CONFIG_FILE, text.as_bytes()) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            match std::fs::read_to_string(dir.join(CONFIG_FILE)) {
                Ok(_) => Err(WriteError::Taken),
                Err(unreadable) => Err(WriteError::Failed(unreadable)),
            }
        }
        written => written.map_err(WriteError::Failed),
    }
}

/// `action`'s current binding as keycaps, or a dim "No shortcut" while it has none.
fn shortcut_widget(action: &str) -> gtk4::Widget {
    match crate::keybinds::display_combo(action) {
        Some(combo) => crate::kbd::Kbd::tight(&combo).upcast(),
        None => {
            // Translators: [label] First-run setup › Last step › Shortcut tile. Shown instead of keys when the action has no shortcut. Max 20 chars.
            let label = gtk4::Label::new(Some(&gettext("No shortcut")));
            label.add_css_class("dim-label");
            label.upcast()
        }
    }
}

/// The setup's own style: a theme card's highlight keeps the same padding on every side.
const SETUP_CSS: &str = "button.first-run-card { padding: 4px; } \
                         .first-run-preview { border-radius: 6px; } \
                         list.first-run-inset > row { padding: 0; } \
                         list.first-run-inset > row > box.header { min-height: 0; } \
                         list.first-run-inset > row > box.header > box.title { \
                         margin-top: 12px; margin-bottom: 12px; } \
                         list.first-run-inset checkbutton { padding: 0; } \
                         list.first-run-inset-dark { background-color: \
                         color-mix(in srgb, var(--dialog-bg-color, var(--window-bg-color)) 80%, black); } \
                         button.first-run-link { padding: 0; min-height: 0; min-width: 0; }";

/// Loads [`SETUP_CSS`] on `dialog`'s display, once per process.
fn install_css(dialog: &adw::Dialog) {
    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
    }
    if INSTALLED.with(|installed| installed.replace(true)) {
        return;
    }
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(SETUP_CSS);
    gtk4::style_context_add_provider_for_display(
        &dialog.display(),
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// A step's frame: one column [`SIDE_MARGIN`] in from both sides, opening on a centred
/// `title` and one-line `subtitle` with the same space above and below on every step; the
/// content is appended under them.
fn step_page(title: &str, subtitle: &str) -> gtk4::Box {
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .hexpand(true)
        .margin_start(SIDE_MARGIN)
        .margin_end(SIDE_MARGIN)
        .build();
    let heading = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .margin_top(TITLE_SPACE)
        .margin_bottom(TITLE_SPACE)
        .build();
    heading.append(
        &gtk4::Label::builder()
            .label(title)
            .use_markup(false)
            .justify(gtk4::Justification::Center)
            .css_classes(["title-2"])
            .build(),
    );
    heading.append(
        &gtk4::Label::builder()
            .label(subtitle)
            .use_markup(false)
            .wrap(true)
            .justify(gtk4::Justification::Center)
            .css_classes(["dim-label"])
            .build(),
    );
    page.append(&heading);
    page
}

/// Whether `scheme`'s background reads as dark.
fn is_dark(scheme: &ColorScheme) -> bool {
    let (r, g, b) = scheme.background.to_f64();
    tililix_core::color::is_dark_background(r, g, b)
}

/// The Dark side's cards: the default theme first (the library's file, else the compiled-in
/// one, as `listed()` does), then the dark featured themes the library holds, in their
/// curated order; at most [`THEME_CARDS`].
fn dark_themes(themes: &ThemeLibrary) -> Vec<&ColorScheme> {
    let default = themes
        .get(DEFAULT_SCHEME)
        .unwrap_or_else(|| tililix_core::color_scheme::default_scheme());
    std::iter::once(default)
        .chain(
            themes
                .featured()
                .into_iter()
                .filter(|s| s.name != DEFAULT_SCHEME && is_dark(s)),
        )
        .take(THEME_CARDS)
        .collect()
}

/// The Light side's cards: [`LIGHT_THEMES`] the library holds (or compiled in), in that order.
fn light_themes(themes: &ThemeLibrary) -> Vec<&ColorScheme> {
    LIGHT_THEMES
        .iter()
        .filter_map(|slug| {
            themes
                .get(slug)
                .or_else(|| tililix_core::color_scheme::built_in_scheme(slug))
        })
        .take(THEME_CARDS)
        .collect()
}

/// Step 2: a Dark | Light switch, opening on the app's own light or dark (the draft's
/// theme sets it, which starts from the desktop's), over that side's 3×3 grid of theme cards, then
/// a More themes row. Ticking a card puts its theme in the draft, so the panes and the chrome
/// follow at once.
fn theme_step(session: &Rc<Session>) -> gtk4::Box {
    let page = step_page(
        // Translators: [label] First-run setup › Theme step › Title. Heads the step that picks the colour theme. Max 30 chars.
        &gettext("Choose a Theme"),
        // Translators: [label] First-run setup › Theme step › Subtitle. Says what the theme colours. Max 50 chars.
        &gettext("Colours for your terminal and tabs."),
    );
    // Translators: [button] First-run setup › Theme step › Dark | Light switch. Shows the dark themes. Max 12 chars.
    let dark = gtk4::ToggleButton::with_label(&pgettext("theme-style", "Dark"));
    // Translators: [button] First-run setup › Theme step › Dark | Light switch. Shows the light themes. Max 12 chars.
    let light = gtk4::ToggleButton::with_label(&pgettext("theme-style", "Light"));
    light.set_group(Some(&dark));
    let sides = gtk4::Box::builder().halign(gtk4::Align::Center).build();
    sides.add_css_class("linked");
    sides.append(&dark);
    sides.append(&light);
    page.append(&sides);

    let themes = session.app.themes();
    let grids = gtk4::Stack::new();
    let mut leader: Option<gtk4::ToggleButton> = None;
    for (side, schemes) in [
        ("dark", dark_themes(&themes)),
        ("light", light_themes(&themes)),
    ] {
        let grid = gtk4::Grid::builder()
            .row_spacing(6)
            .column_spacing(6)
            .column_homogeneous(true)
            .halign(gtk4::Align::Center)
            .build();
        for (index, scheme) in (0..).zip(schemes) {
            let card = theme_card(scheme);
            card.set_group(leader.as_ref());
            if leader.is_none() {
                leader = Some(card.clone());
            }
            let slug = scheme.name.clone();
            let weak = Rc::downgrade(session);
            card.connect_toggled(move |card| {
                if let (true, Some(session)) = (card.is_active(), weak.upgrade()) {
                    session.edit(|p| p.color_scheme = slug.clone());
                }
            });
            grid.attach(&card, index % 3, index / 3, 1, 1);
            session
                .theme_cards
                .borrow_mut()
                .push((scheme.name.clone(), card));
        }
        grids.add_named(&grid, Some(side));
    }
    for (button, side) in [(&dark, "dark"), (&light, "light")] {
        let grids = grids.downgrade();
        button.connect_toggled(move |button| {
            if let (true, Some(grids)) = (button.is_active(), grids.upgrade()) {
                grids.set_visible_child_name(side);
            }
        });
    }
    if adw::StyleManager::default().is_dark() {
        dark.set_active(true);
    } else {
        light.set_active(true);
    }
    session.sync_theme_cards();
    page.append(&grids);

    let more = adw::ActionRow::builder()
        // Translators: [row-title] First-run setup › Theme step. Opens the list of every theme. Max 30 chars.
        .title(gettext("More themes"))
        .use_markup(false)
        .activatable(true)
        .build();
    more.add_suffix(&gtk4::Image::from_icon_name(GO_NEXT_ICON));
    let weak = Rc::downgrade(session);
    more.connect_activated(move |_| {
        if let Some(session) = weak.upgrade() {
            session.nav.push(&more_themes_page(&session));
        }
    });
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .build();
    list.add_css_class("boxed-list");
    list.append(&more);
    page.append(&list);
    page
}

/// A card for `scheme`: a three-line sample in its colours (red and blue among them) and a
/// strip of its 8 normal palette colours, together in a preview rounded like the card, then
/// its name (plain text) on up to two centred lines. The highlight keeps equal padding.
fn theme_card(scheme: &ColorScheme) -> gtk4::ToggleButton {
    let preview = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .overflow(gtk4::Overflow::Hidden)
        .build();
    preview.add_css_class(PREVIEW_CLASS);
    preview.append(&theme_sample(scheme));
    preview.append(&palette_strip(scheme));
    let column = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .build();
    column.append(&preview);
    let name = gtk4::Label::builder()
        .label(scheme.display_name.as_str())
        .use_markup(false)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .lines(2)
        .ellipsize(pango::EllipsizeMode::End)
        .justify(gtk4::Justification::Center)
        .max_width_chars(12)
        .valign(gtk4::Align::Start)
        .build();
    name.add_css_class("caption-heading");
    // Two lines' room on every card, so a one-line name keeps the grid's rows aligned.
    let metrics = name.pango_context().metrics(None, None);
    let line = (metrics.ascent() + metrics.descent()) / pango::SCALE;
    name.set_height_request(2 * line);
    column.append(&name);
    let card = gtk4::ToggleButton::builder()
        .width_request(CARD_WIDTH)
        .child(&column)
        .build();
    card.add_css_class("flat");
    card.add_css_class(CARD_CLASS);
    card
}

/// `$ make`, a red error line and a blue `ls`-style listing in `scheme`'s colours.
fn theme_sample(scheme: &ColorScheme) -> gtk4::DrawingArea {
    let area = gtk4::DrawingArea::builder()
        .content_width(PREVIEW_WIDTH)
        .content_height(SAMPLE_HEIGHT)
        .build();
    let background = scheme.background.to_f64();
    let (fg, red, green, yellow, blue) = (
        scheme.foreground.to_f64(),
        scheme.palette[1].to_f64(),
        scheme.palette[2].to_f64(),
        scheme.palette[3].to_f64(),
        scheme.palette[4].to_f64(),
    );
    let lines = [
        [("$ ", green), ("make", fg)],
        [("error", red), (": 2 warnings", yellow)],
        [("src  ", blue), ("docs", blue)],
    ];
    area.set_draw_func(move |area, cr, width, height| {
        cr.set_source_rgb(background.0, background.1, background.2);
        cr.rectangle(0.0, 0.0, f64::from(width), f64::from(height));
        let _ = cr.fill();
        let layout = area.create_pango_layout(None);
        // i18n-ignore: Pango font description
        layout.set_font_description(Some(&pango::FontDescription::from_string("Monospace 6.5")));
        // A fixed step, tighter than the font's line height, fits three lines in the sample.
        let step = f64::from(SAMPLE_HEIGHT - 4) / 3.0;
        for (row, line) in lines.iter().enumerate() {
            let mut x = 6.0;
            let y = 1.0 + step * row as f64;
            for (text, (r, g, b)) in line {
                layout.set_text(text);
                cr.set_source_rgb(*r, *g, *b);
                cr.move_to(x, y);
                pangocairo::functions::show_layout(cr, &layout);
                x += f64::from(layout.pixel_size().0);
            }
        }
    });
    area
}

/// A strip of `scheme`'s 8 normal palette colours, drawn like every theme swatch's strip
/// ([`crate::theme_swatch::draw_palette_strip`]).
fn palette_strip(scheme: &ColorScheme) -> gtk4::DrawingArea {
    let strip = gtk4::DrawingArea::builder()
        .content_width(PREVIEW_WIDTH)
        .content_height(6)
        .build();
    strip.add_css_class(PALETTE_CLASS);
    let scheme = scheme.clone();
    strip.set_draw_func(move |_, cr, width, height| {
        crate::theme_swatch::draw_palette_strip(
            cr,
            &scheme,
            (0.0, 0.0, f64::from(width), f64::from(height)),
        );
    });
    strip
}

/// More themes…: every theme, listed as Preferences lists them
/// ([`crate::preferences::theme_list_factory`]: display name by locale collation, then slug,
/// each with its swatch), scrollable. Picking one puts it in the draft and goes back.
fn more_themes_page(session: &Rc<Session>) -> adw::NavigationPage {
    let themes = session.app.themes();
    let choices = Rc::new(crate::preferences::scheme_choices(&themes));
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    let selection = gtk4::SingleSelection::builder()
        .model(&gtk4::StringList::new(&labels))
        .autoselect(false)
        .can_unselect(true)
        .build();
    let current = session.draft.borrow().color_scheme.clone();
    selection.set_selected(
        choices
            .iter()
            .position(|(slug, _)| *slug == current)
            .and_then(|i| u32::try_from(i).ok())
            .unwrap_or(gtk4::INVALID_LIST_POSITION),
    );
    let list = gtk4::ListView::new(
        Some(selection.clone()),
        Some(crate::preferences::theme_list_factory(
            Rc::clone(&choices),
            Rc::clone(&themes),
        )),
    );
    list.add_css_class("navigation-sidebar");
    list.set_single_click_activate(true);
    let weak = Rc::downgrade(session);
    list.connect_activate(move |_, position| {
        let (Some(session), Some((slug, _))) = (weak.upgrade(), choices.get(position as usize))
        else {
            return;
        };
        let slug = slug.clone();
        session.edit(|p| p.color_scheme = slug);
        session.sync_theme_cards();
        session.nav.pop();
    });
    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&scrolled));
    adw::NavigationPage::with_tag(
        &toolbar,
        // Translators: [window-title] First-run setup › More themes page. Heads the list of every theme. Max 30 chars.
        &gettext("All Themes"),
        MORE_THEMES_TAG,
    )
}

/// Step 1: the app icon, a welcome, what the steps pick, Customize quickly and a Skip setup
/// link, which asks first.
fn welcome_step(session: &Rc<Session>) -> gtk4::Box {
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .valign(gtk4::Align::Center)
        .hexpand(true)
        .build();
    page.append(
        &gtk4::Image::builder()
            .icon_name(tililix_core::APP_ID)
            .pixel_size(128)
            .build(),
    );
    page.append(
        &gtk4::Label::builder()
            // Translators: [label] First-run setup › Welcome step › Title. Greets a new user on Tililix's first launch. Max 30 chars.
            .label(gettext("Welcome to Tililix"))
            .use_markup(false)
            .css_classes(["title-1"])
            .build(),
    );
    // Under --no-shaders there is no Add Shaders step to announce.
    let next = if session.steps.contains(&Step::Effects) {
        // Translators: [label] First-run setup › Welcome step. Says what the steps pick; shaders are animated effects. Keep the line break, with up to 45 characters on each line. Max 90 chars.
        gettext("Pick a theme, a font and a few shaders.\nIt only takes a minute.")
    } else {
        // Translators: [label] First-run setup › Welcome step. Says what the steps pick, when shaders are turned off. Keep the line break, with up to 45 characters on each line. Max 90 chars.
        gettext("Pick a theme and a font.\nIt only takes a minute.")
    };
    page.append(
        &gtk4::Label::builder()
            .label(next)
            .use_markup(false)
            .wrap(true)
            .justify(gtk4::Justification::Center)
            .css_classes(["dim-label"])
            .build(),
    );
    let weak = Rc::downgrade(session);
    session.get_started.connect_clicked(move |_| {
        if let Some(session) = weak.upgrade() {
            session.show(1);
        }
    });
    // 36 px from the description with the page's spacing, as AdwStatusPage sets off its child.
    session.get_started.set_margin_top(24);
    page.append(&session.get_started);
    let skip = gtk4::Button::builder()
        // Translators: [button] First-run setup › Welcome step. A link that asks whether to leave the setup with the default profile. Max 30 chars.
        .label(gettext("Skip setup"))
        .css_classes(["flat"])
        .halign(gtk4::Align::Center)
        .build();
    let weak = Rc::downgrade(session);
    skip.connect_clicked(move |_| {
        if let Some(session) = weak.upgrade() {
            session.ask_to_skip();
        }
    });
    page.append(&skip);
    page
}

/// The Ready step's tiles: icon, action (a msgid: translate at use), and the action whose
/// current binding shows as keycaps. Move focus shows the pane.focus-* family
/// ([`switch_panes_keys`]).
const READY_TILES: [(&str, &str, &str); 6] = [
    (
        SPLIT_RIGHT_ICON,
        // Translators: [label, physical] First-run setup › Last step › Shortcut tile. Splits the pane and puts the new one on its right, also in right-to-left languages. Max 25 chars.
        gettext_noop("Split right"),
        "pane.split-right",
    ),
    (
        SPLIT_DOWN_ICON,
        // Translators: [label] First-run setup › Last step › Shortcut tile. Splits the pane and puts the new one below it. Max 25 chars.
        gettext_noop("Split down"),
        "pane.split-down",
    ),
    (
        NEW_TAB_ICON,
        // Translators: [label] First-run setup › Last step › Shortcut tile. Opens a new tab. Max 25 chars.
        gettext_noop("New tab"),
        "win.new-tab",
    ),
    (
        SWITCH_PANES_ICON,
        // Translators: [label] First-run setup › Last step › Shortcut tile. Moves the focus to the pane beside, with the arrow keys. Max 25 chars.
        gettext_noop("Move focus"),
        "pane.focus-left",
    ),
    (
        SEARCH_ICON,
        // Translators: [label] First-run setup › Last step › Shortcut tile. Opens the find bar to search a pane's text. Max 25 chars.
        gettext_noop("Search"),
        "terminal.find",
    ),
    (
        CLOSE_PANE_ICON,
        // Translators: [label] First-run setup › Last step › Shortcut tile. Closes the focused pane and ends its program. Max 25 chars.
        gettext_noop("Close pane"),
        "terminal.close",
    ),
];

/// The tiles Ready shows: [`READY_TILES`] less Close pane when it has no binding.
fn ready_tiles() -> Vec<(&'static str, &'static str, &'static str)> {
    READY_TILES
        .into_iter()
        .filter(|(_, _, action)| {
            *action != "terminal.close" || crate::keybinds::display_combo(action).is_some()
        })
        .collect()
}

/// Move focus' keycaps: the modifiers the four pane.focus-* actions share, then the four arrow glyphs.
/// When they do not share them (a rebind), Focus Left's own keycaps.
fn switch_panes_keys() -> gtk4::Widget {
    let combos: Vec<_> = ["left", "right", "up", "down"]
        .into_iter()
        .filter_map(|side| crate::keybinds::display_combo(&format!("pane.focus-{side}")))
        .collect();
    let Some(left) = combos.first() else {
        return shortcut_widget("pane.focus-left");
    };
    let kbd = crate::kbd::Kbd::tight(left);
    if combos.len() == 4 && combos.iter().all(|c| c.mods == left.mods) {
        // Glyphs, not a word: the same on every language and as narrow as a letter key.
        kbd.set_key_text("\u{2190}\u{2192}\u{2191}\u{2193}");
    }
    kbd.upcast()
}

/// `path` with a leading `home` folder written `~`: `~` itself, `~/rest` below it, the path
/// unchanged elsewhere (and when `home` is missing or the root, where `~` would say nothing).
fn abbreviate_home(path: &Path, home: Option<&Path>) -> String {
    let home = home.filter(|home| home.has_root() && home.parent().is_some());
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The folder of settings, themes and shaders as the Ready page shows it: home-abbreviated,
/// cleaned for display. The full path is the label's tooltip.
fn storage_path(dir: &Path) -> String {
    user_text(&abbreviate_home(dir, dirs::home_dir().as_deref()))
}

/// Last step: a large check over "You're all set", the shortcut tiles in two columns, one line
/// on where settings, themes and shaders are stored with an Open Folder link, the default terminal checkbox
/// when Tililix can become the default, and Start Using Tililix, centred, which closes the
/// dialog.
fn ready_step(session: &Rc<Session>) -> gtk4::Box {
    let page = step_page(
        // Translators: [label] First-run setup › Last step › Title. The setup is done. Max 30 chars.
        &gettext("You're all set"),
        // Translators: [label] First-run setup › Last step › Subtitle. Introduces the shortcut tiles below. Max 50 chars.
        &gettext("A few shortcuts to get around."),
    );
    let check = gtk4::Image::builder()
        .icon_name(CHECK_ICON)
        .pixel_size(32)
        .build();
    check.add_css_class("accent");
    page.prepend(&check);
    // Gaps are margins (the page's own spacing is 0), each the space above its block.
    page.set_spacing(0);
    // Anchored to the dots: while a taller step slides away, the space stays above the check.
    page.set_valign(gtk4::Align::End);
    if let Some(heading) = check.next_sibling() {
        heading.set_margin_top(READY_GAP_NOTE);
        heading.set_margin_bottom(READY_GAP_NOTE);
        if let Some(heading) = heading.downcast_ref::<gtk4::Box>() {
            heading.set_spacing(6);
        }
    }
    let tiles = gtk4::Grid::builder()
        .row_spacing(6)
        .column_spacing(6)
        .column_homogeneous(true)
        .build();
    for (index, (icon, label, action)) in (0..).zip(ready_tiles()) {
        let keys = if icon == SWITCH_PANES_ICON {
            switch_panes_keys()
        } else {
            shortcut_widget(action)
        };
        let text = gtk4::Box::builder().spacing(6).build();
        text.append(
            &gtk4::Label::builder()
                .label(gettext(label))
                // A longer translation may be cut: the tooltip keeps the whole name.
                .tooltip_text(gettext(label))
                .use_markup(false)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .build(),
        );
        keys.set_halign(gtk4::Align::End);
        text.append(&keys);
        let tile = gtk4::Box::builder()
            .spacing(READY_ICON_GAP)
            .css_classes(["card"])
            .build();
        let image = gtk4::Image::from_icon_name(icon);
        image.set_margin_start(READY_PADDING);
        tile.append(&image);
        text.set_margin_top(READY_TILE_VPAD);
        text.set_margin_bottom(READY_TILE_VPAD);
        text.set_margin_end(READY_PADDING);
        text.set_hexpand(true);
        tile.append(&text);
        tiles.attach(&tile, index % 2, index / 2, 1, 1);
    }
    page.append(&tiles);
    // Quiet footnote: two dim caption lines on the column's left edge; the link is the only
    // element that is not dim.
    let folder = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .margin_top(READY_GAP_NOTE)
        .margin_start(READY_PADDING)
        .margin_end(READY_PADDING)
        .build();
    folder.append(
        &gtk4::Label::builder()
            // Translators: [label] First-run setup › Last step. Says what lives in the folder whose path is shown on the next line, so it ends without punctuation. Max 50 chars.
            .label(gettext("Settings, themes and shaders are in"))
            .use_markup(false)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let place = gtk4::Box::builder().build();
    let config_dir = crate::config_watcher::config_dir();
    place.append(
        &gtk4::Label::builder()
            .label(storage_path(&config_dir))
            .tooltip_text(user_text(&config_dir.display().to_string()))
            .use_markup(false)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::Middle)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    place.append(
        &gtk4::Label::builder()
            .label(" \u{b7} ")
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let open_content = gtk4::Box::builder().spacing(4).build();
    open_content.append(&gtk4::Label::new(Some(
        // Translators: [button] First-run setup › Last step. A link that opens the folder of settings, themes and shaders in the file manager. Max 20 chars.
        &gettext("Open Folder"),
    )));
    open_content.append(&gtk4::Image::from_icon_name(EXTERNAL_LINK_ICON));
    let open = gtk4::Button::builder()
        .child(&open_content)
        .css_classes(["link", "flat", "caption", "first-run-link"])
        .valign(gtk4::Align::Center)
        .build();
    let weak = Rc::downgrade(session);
    open.connect_clicked(move |_| {
        let dir = crate::config_watcher::config_dir();
        let opened =
            crate::preferences::open_files_folder(&dir, &crate::preferences::open_with_xdg);
        if let (Err(reason), Some(session)) = (opened, weak.upgrade()) {
            log::warn!("could not open {}: {reason}", dir.display());
            if let Some(window) = session.window.upgrade() {
                let reason = reason.message(Lang::Ui);
                // Translators: [toast] Terminal window › Notification from the First-run setup. The folder of themes and shaders could not be opened; the reason shows below. Max 40 chars.
                let title = gettext("Could not open the folder");
                show_toast(&session.app, &window, &title, &reason);
            }
        }
    });
    place.append(&open);
    folder.append(&place);
    page.append(&folder);
    let offer = &session.default_offer;
    offer.list.set_margin_top(READY_GAP_BLOCK);
    page.append(&offer.list);
    session.start.set_margin_top(READY_GAP_BLOCK);
    // The visible gap to the dots counts the space above them and above their selected dot.
    session
        .start
        .set_margin_bottom(READY_GAP_BLOCK - DOTS_MARGIN_TOP - DOTS_INNER_TOP);
    page.append(&session.start);
    page
}

/// Step 3: the font picker's search field and typeface list built into the page (the list
/// scrolling inside [`FONT_LIST_HEIGHT`]), then the font settings Preferences shows, in one
/// boxed list: the picker's Weight row and Preferences' own Size row
/// ([`crate::preferences::font_size_row`]). Each change goes into the draft at once, so the
/// panes behind preview it.
fn font_step(session: &Rc<Session>) -> gtk4::Box {
    let page = step_page(
        // Translators: [label] First-run setup › Font step › Title. Heads the step that picks the terminal font. Max 30 chars.
        &gettext("Choose a Font"),
        // Translators: [label] First-run setup › Font step › Subtitle. Says where the font is used. Max 50 chars.
        &gettext("Used in every pane of the default profile."),
    );
    let profile = session.draft.borrow().clone();
    let weak = Rc::downgrade(session);
    let scheme = {
        let themes = session.app.themes();
        tililix_core::resolve_color_scheme(&profile.color_scheme, &themes)
            .0
            .clone()
    };
    let browser = crate::preferences::font_picker::browser(
        &profile,
        &scheme,
        (FONT_LIST_HEIGHT, FONT_PREVIEW_HEIGHT),
        Box::new(move |choice: FontChoice| {
            if let Some(session) = weak.upgrade() {
                session.edit(|p| {
                    p.font_family = choice.family.clone();
                    p.font_weight = choice.weight;
                    p.font_bold_weight = choice.bold_weight;
                });
            }
        }),
    );
    browser.widget().add_css_class(INNER_LIST_CLASS);
    page.append(browser.widget());
    let size = crate::preferences::font_size_row(profile.font_size);
    let weak = Rc::downgrade(session);
    size.connect_value_notify(move |row| {
        if let Some(session) = weak.upgrade() {
            let points = row.value();
            session.edit(|p| p.font_size = points);
            if let Some(browser) = session.font_browser.borrow().as_ref() {
                browser.set_size(points);
            }
        }
    });
    let settings = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .build();
    settings.add_css_class("boxed-list");
    settings.append(browser.weight_row());
    settings.append(&size);
    page.append(&settings);
    *session.font_browser.borrow_mut() = Some(browser);
    page
}

/// The shaders whose switch is on, in the library order whatever order they were
/// switched on in; a name the entry rules refuse is left out.
fn shader_entries(names: &[String], on: &[bool]) -> Vec<ShaderPath> {
    names
        .iter()
        .zip(on)
        .filter(|(_, on)| **on)
        .filter_map(|(name, _)| ShaderPath::parse(&library_entry_text(name)).ok())
        .collect()
}

/// Step 4: one list, no scrolling, of the look and the sounds. Background opacity and the
/// accent colour are global; the bell sound, the bell's flash and the notification sound are
/// the profile's. The opacity, flash and sound rows are Preferences' own; the accent is
/// offered as chips of the draft theme's colours. Every change is live through the draft.
fn look_step(session: &Rc<Session>) -> gtk4::Box {
    use tililix_core::notify::SoundUse;
    let page = step_page(
        // Translators: [label] First-run setup › Look step › Title. Heads the step that sets the window look and the sounds. Max 30 chars.
        &gettext("Look & Notifications"),
        // Translators: [label] First-run setup › Look step › Subtitle. Says what the step sets: window transparency, accent colour and sounds. Max 50 chars.
        &gettext("Transparency, accent and sounds."),
    );
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .build();
    list.add_css_class("boxed-list");

    use crate::preferences::percent_scale::{connect_user_change, FrameCoalescer};
    let (opacity, scale) =
        crate::preferences::background_opacity_row(session.look.get().background_opacity);
    scale.set_width_request(150);
    let weak = Rc::downgrade(session);
    let live = FrameCoalescer::attach(&scale, move |value| {
        if let Some(session) = weak.upgrade() {
            session.edit_look(|look| look.background_opacity = value);
        }
    });
    connect_user_change(&scale, move |scale, value| live.push(scale, value));
    list.append(&opacity);
    let accent = accent_chips(session);
    list.append(accent.row());
    *session.accent.borrow_mut() = Some(accent);

    let profile = session.draft.borrow().clone();
    let themes = crate::sound_picker::ThemeList::live();
    let weak = Rc::downgrade(session);
    let bell = crate::sound_picker::SoundPicker::new(
        // Translators: [row-title] First-run setup › Look step. The sound the terminal bell plays. Max 30 chars.
        &gettext("Bell Sound"),
        SoundUse::Bell,
        &profile.notifications.bell.sound,
        &themes,
        move |sound| {
            if let Some(session) = weak.upgrade() {
                session.edit(|p| p.notifications.bell.sound = sound.clone());
            }
        },
    );
    list.append(bell.row());
    let flash = crate::preferences::bell_flash_row(profile.notifications.bell.flash);
    let weak = Rc::downgrade(session);
    flash.connect_active_notify(move |row| {
        if let Some(session) = weak.upgrade() {
            let on = row.is_active();
            session.edit(|p| p.notifications.bell.flash = on);
        }
    });
    list.append(&flash);
    let weak = Rc::downgrade(session);
    let notification = crate::sound_picker::SoundPicker::new(
        // Translators: [row-title] First-run setup › Look step. The sound a notification plays. Max 30 chars.
        &gettext("Notification Sound"),
        SoundUse::Notification,
        &profile.notifications.sound,
        &themes,
        move |sound| {
            if let Some(session) = weak.upgrade() {
                session.edit(|p| p.notifications.sound = sound.clone());
            }
        },
    );
    list.append(notification.row());
    page.append(&list);
    page
}

/// The shared Accent Colour row, its colours read from the draft's theme.
fn accent_chips(session: &Rc<Session>) -> crate::preferences::AccentChips {
    let weak = Rc::downgrade(session);
    let scheme = Rc::new(move || {
        let session = weak.upgrade()?;
        let themes = session.app.themes();
        let slug = session.draft.borrow().color_scheme.clone();
        Some(tililix_core::resolve_color_scheme(&slug, &themes).0.clone())
    });
    let weak = Rc::downgrade(session);
    crate::preferences::AccentChips::new(session.look.get().accent_color, scheme, move |accent| {
        if let Some(session) = weak.upgrade() {
            session.edit_look(|look| look.accent_color = accent);
        }
    })
}

/// The shader files the Effects step offers, in the library order. `None` under
/// `--no-shaders` or when the folder holds none, and then the step is left out.
fn effect_names() -> Option<Vec<String>> {
    if crate::shaders::registry().disabled() {
        return None;
    }
    let listing = crate::shader_library::list(&crate::shader_library::library_dir());
    if let Some(warning) = &listing.warning {
        log::warn!("{warning}");
    }
    (!listing.names.is_empty()).then_some(listing.names)
}

/// Most words a shader's sentence may name it with before its `: ` ([`shader_title`]).
const MAX_TITLE_WORDS: usize = 4;

/// A shader row's title and description, from its file `name` and its header's first
/// `sentence`. A sentence that opens with "<words>: " (a few words, no punctuation) names
/// the shader, so those words are
/// the title and the rest, its first letter capitalised, the description; otherwise the
/// title is the file name and the description the whole sentence.
fn shader_title(name: &str, sentence: &str) -> (String, String) {
    match sentence.split_once(": ") {
        Some((words, rest))
            if !rest.is_empty()
                && (1..=MAX_TITLE_WORDS).contains(&words.split_whitespace().count())
                && !words.contains(['.', ',', ';', '!', '?']) =>
        {
            let mut chars = rest.chars();
            let capitalised = chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default();
            (words.to_owned(), capitalised)
        }
        _ => (name.to_owned(), sentence.to_owned()),
    }
}

/// Step 4: one row per shader file, in the library order, each with an icon, its title and the
/// first sentence of its header (read off the main thread, plain text, wrapped, never cut;
/// see [`shader_title`])
/// and a switch, all off. The list scrolls inside its box only once it outgrows
/// [`SHADER_LIST_HEIGHT`] (about six rows). Switched-on shaders go into the draft in
/// the library order.
fn effects_step(session: &Rc<Session>, names: Vec<String>) -> gtk4::Box {
    let page = step_page(
        // Translators: [label] First-run setup › Shaders step › Title. Shaders are animated effects. Max 30 chars.
        &gettext("Add Shaders"),
        // Translators: [label] First-run setup › Shaders step › Subtitle. Says what a shader is. Max 50 chars.
        &gettext("Animated effects drawn behind and over your text."),
    );
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let names = Rc::new(names);
    let switches: Rc<RefCell<Vec<gtk4::Switch>>> = Rc::default();
    let mut rows = Vec::new();
    for name in names.iter() {
        let switch = gtk4::Switch::builder().valign(gtk4::Align::Center).build();
        let row = adw::ActionRow::builder()
            .title(name.as_str())
            .use_markup(false)
            .subtitle_lines(0)
            .activatable_widget(&switch)
            .build();
        row.add_prefix(&gtk4::Image::from_icon_name(SHADER_ICON));
        row.add_suffix(&switch);
        let (weak, names, all) = (
            Rc::downgrade(session),
            Rc::clone(&names),
            Rc::clone(&switches),
        );
        switch.connect_active_notify(move |_| {
            let Some(session) = weak.upgrade() else {
                return;
            };
            let on: Vec<bool> = all.borrow().iter().map(gtk4::Switch::is_active).collect();
            let entries = shader_entries(&names, &on);
            session.edit(|p| p.custom_shaders = entries);
        });
        switches.borrow_mut().push(switch);
        rows.push((name.clone(), row.clone()));
        list.append(&row);
    }
    let scroller = gtk4::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(SHADER_LIST_HEIGHT)
        .css_classes([INNER_LIST_CLASS])
        .build();
    page.append(&scroller);
    let dir = crate::shader_library::library_dir();
    let paths: Vec<std::path::PathBuf> = names
        .iter()
        .map(|name| dir.join(format!("{name}.glsl")))
        .collect();
    glib::spawn_future_local(async move {
        if let Ok(found) =
            gio::spawn_blocking(move || crate::shader_library::describe_sentences(&paths)).await
        {
            for ((name, row), sentence) in rows.iter().zip(found) {
                if let Some(sentence) = sentence {
                    let (named, said) = shader_title(name, &sentence);
                    row.set_title(&named);
                    row.set_subtitle(&said);
                }
            }
        }
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_core::notify::AccentColor;

    use std::os::unix::fs::MetadataExt;
    use std::time::{Duration, Instant};

    fn missing() -> io::Result<String> {
        Err(io::ErrorKind::NotFound.into())
    }

    /// Runs what is already pending on the main context, then returns (bounded).
    fn settle() {
        let ctx = glib::MainContext::default();
        for _ in 0..500 {
            if !ctx.iteration(false) {
                return;
            }
        }
    }

    /// Longest a test waits for a condition; only reached when it fails.
    const WAIT_MS: u64 = 10_000;

    /// Runs the main loop until `done` holds, failing after [`WAIT_MS`].
    fn wait_for(what: &str, done: impl Fn() -> bool) {
        assert!(pump_until(WAIT_MS, done), "timed out waiting for {what}");
    }

    /// Waits out the config write's 500 ms delay, to show that none was scheduled.
    fn wait_no_write() {
        crate::presenter::test_support::pump_for(Duration::from_millis(600));
    }

    /// An `Env` with no program on its `PATH`: no backend is available, so the Ready row stays
    /// hidden and nothing on the machine is probed.
    fn no_backend_env() -> Rc<crate::default_terminal::Env> {
        // The sandbox's tree is removed on drop; its `PATH` entry then names nothing, which is
        // exactly "no program on PATH".
        let sandbox =
            crate::default_terminal::test_support::Sandbox::new("first-run-none", "GNOME");
        Rc::new(sandbox.env.clone())
    }

    /// [`open_setup`] with `env` as the setup's default-terminal environment.
    fn open_setup_with(app: &Application, window: &Window, env: Rc<crate::default_terminal::Env>) {
        present_with(app, window, env);
        wait_for("the setup to show", || {
            setup_dialog(window).is_some_and(|d| d.is_mapped() && stepper(&d).height() > 0)
        });
        settle();
    }

    /// Presents the setup with no default-terminal backend and waits until it is on screen
    /// and laid out.
    fn open_setup(app: &Application, window: &Window) {
        open_setup_with(app, window, no_backend_env());
    }

    use crate::default_terminal::test_support::{Sandbox, TEST_ID as FAKE_APP_ID};

    /// How the fake `xdg-terminal-exec` answers `--print-id`.
    #[derive(Clone, Copy)]
    enum FakeXdg {
        /// First effective line of the config home's `xdg-terminals.list`, else nothing
        /// (`Sandbox::install_list_reader`).
        Honest,
        /// Always `other.desktop`, so a write never verifies (`Sandbox::install_fixed`).
        Stubborn,
        /// No program on `PATH`: the desktop is unsupported.
        Missing,
    }

    /// A default-terminal [`Sandbox`] standing in for the user's config, state and `PATH`.
    struct FakeDesktop {
        /// Kept alive: dropping it removes the tree.
        _sandbox: Sandbox,
        _line: crate::default_terminal::test_support::ForcedShortcutLine,
        env: Rc<crate::default_terminal::Env>,
        list: std::path::PathBuf,
        state_file: std::path::PathBuf,
    }

    /// Builds a [`FakeDesktop`] named `tag` (desktop `GNOME`); `seed` is the initial content of
    /// its terminal list.
    fn fake_desktop(tag: &str, kind: FakeXdg, seed: Option<&str>) -> FakeDesktop {
        let sandbox = Sandbox::new(&format!("first-run-{tag}"), "GNOME");
        if let Some(seed) = seed {
            sandbox.write_config("xdg-terminals.list", seed.as_bytes());
        }
        match kind {
            FakeXdg::Missing => {}
            FakeXdg::Stubborn => sandbox.install_fixed("other.desktop"),
            FakeXdg::Honest => sandbox.install_list_reader(),
        }
        FakeDesktop {
            // The Ctrl+Alt+T line is part of the row's height, so every fit measure carries it.
            _line: crate::default_terminal::test_support::ForcedShortcutLine::new(),
            env: Rc::new(sandbox.env.clone()),
            list: sandbox.config("xdg-terminals.list"),
            state_file: sandbox.root.join("state/tililix/default-terminal"),
            _sandbox: sandbox,
        }
    }

    const CHECK_LABEL: &str = "Make Tililix my default terminal";
    const DONE_TOAST: &str = "Tililix is now your default terminal";

    /// The default terminal checkbox on the Ready page.
    fn default_checkbox(dialog: &adw::Dialog) -> gtk4::CheckButton {
        descendants::<gtk4::CheckButton>(dialog.upcast_ref())
            .into_iter()
            .find(|check| check.widget_name() == crate::default_terminal::CHECK_NAME)
            .expect("the default terminal checkbox")
    }

    /// The boxed list that holds `check`'s row.
    fn offer_list(check: &gtk4::CheckButton) -> gtk4::ListBox {
        check
            .ancestor(gtk4::ListBox::static_type())
            .and_downcast::<gtk4::ListBox>()
            .expect("the offer's boxed list")
    }

    /// Lets the status read finish, then asserts the checkbox stayed hidden.
    fn assert_checkbox_stays_hidden(dialog: &adw::Dialog, why: &str) {
        crate::presenter::test_support::pump_for(Duration::from_millis(500));
        let check = default_checkbox(dialog);
        assert!(!check.is_visible(), "{why}: no checkbox");
        assert!(
            !offer_list(&check).is_visible(),
            "{why}: no empty list either"
        );
    }

    /// Ticks the visible checkbox, walks to Start and presses it; the dialog is gone after.
    fn start_with_default_ticked(dialog: &adw::Dialog) -> gtk4::CheckButton {
        let check = default_checkbox(dialog);
        wait_for("the checkbox to appear", || check.is_visible());
        check.set_active(true);
        finish(dialog);
        check
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_default_terminal_checkbox_is_hidden_without_a_backend"]
    fn first_run_default_terminal_checkbox_is_hidden_without_a_backend() {
        let (app, window, _) = open_app("dt-unsupported");
        let fake = fake_desktop("unsupported", FakeXdg::Missing, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        assert_checkbox_stays_hidden(&dialog, "unsupported");
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_default_terminal_checkbox_is_hidden_when_already_default"]
    fn first_run_default_terminal_checkbox_is_hidden_when_already_default() {
        let (app, window, _) = open_app("dt-already");
        let seed = format!("{FAKE_APP_ID}.desktop\n");
        let fake = fake_desktop("already", FakeXdg::Honest, Some(&seed));
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        assert_checkbox_stays_hidden(&dialog, "already default");
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_default_terminal_checkbox_shows_unticked_above_start"]
    fn first_run_default_terminal_checkbox_shows_unticked_above_start() {
        let (app, window, _) = open_app("dt-offer");
        let fake = fake_desktop("offer", FakeXdg::Honest, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        let check = default_checkbox(&dialog);
        wait_for("the checkbox to appear", || check.is_visible());
        assert!(!check.is_active(), "never pre-ticked");
        assert_eq!(check.tooltip_text(), None, "no tooltip");
        let list = offer_list(&check);
        assert!(list.has_css_class("boxed-list"), "a boxed list");
        assert!(shows_text(&list, CHECK_LABEL), "the first line");
        assert!(
            shows_text(
                &list,
                "Another terminal is currently the default\nCtrl+Alt+T will open Tililix too"
            ),
            "the second line names the current default"
        );
        let line = descendants::<gtk4::Label>(list.upcast_ref())
            .into_iter()
            .find(|l| l.label().contains("currently the default"))
            .expect("the second line");
        assert!(line.has_css_class("subtitle"), "the row's dim subtitle");
        assert_eq!(
            line.label(),
            "Another terminal is currently the default\nCtrl+Alt+T will open Tililix too",
            "the shortcut line follows the default's name"
        );
        let row = check
            .ancestor(adw::ActionRow::static_type())
            .and_downcast::<adw::ActionRow>()
            .expect("an action row");
        assert_eq!(
            row.subtitle_lines(),
            0,
            "no line limit: the shortcut line always shows"
        );
        assert_eq!(row.activatable_widget().as_ref(), Some(check.upcast_ref()));
        adw::prelude::ActionRowExt::activate(&row);
        assert!(check.is_active(), "the whole row toggles the check");
        adw::prelude::ActionRowExt::activate(&row);
        assert!(!check.is_active(), "and back");
        let start = button_labelled(&dialog, "Start Using Tililix");
        assert_eq!(
            list.next_sibling().as_ref(),
            Some(start.upcast_ref()),
            "directly above Start"
        );
        let ready = list.parent().expect("the Ready page");
        let tiles = descendants::<gtk4::Grid>(&ready)
            .into_iter()
            .next()
            .expect("the tile grid");
        let bounds = |w: &gtk4::Widget| w.compute_bounds(&ready).expect("laid out");
        assert_eq!(
            (
                bounds(list.upcast_ref()).x(),
                bounds(list.upcast_ref()).width()
            ),
            (
                bounds(tiles.upcast_ref()).x(),
                bounds(tiles.upcast_ref()).width()
            ),
            "the list is as wide as the tile grid"
        );
        check.set_active(true);
        settle();
        assert!(!fake.list.exists(), "ticking writes nothing");
        assert!(!fake.state_file.exists(), "ticking writes no state");
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_start_unticked_writes_no_default_terminal"]
    fn first_run_start_unticked_writes_no_default_terminal() {
        let (app, window, _) = open_app("dt-no-write");
        let fake = fake_desktop("no-write", FakeXdg::Honest, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        let check = default_checkbox(&dialog);
        wait_for("the checkbox to appear", || check.is_visible());
        finish(&dialog);
        wait_no_write();
        assert!(!fake.list.exists(), "no terminal list written");
        assert!(!fake.state_file.exists(), "no state file written");
        assert!(!shows_text(&window, DONE_TOAST), "no toast");
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_skip_with_the_box_ticked_writes_no_default_terminal"]
    fn first_run_skip_with_the_box_ticked_writes_no_default_terminal() {
        let (app, window, _) = open_app("dt-skip");
        let fake = fake_desktop("skip", FakeXdg::Honest, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        let check = default_checkbox(&dialog);
        wait_for("the checkbox to appear", || check.is_visible());
        check.set_active(true);
        button_labelled(&dialog, "Customize quickly").emit_clicked();
        wait_step(&stepper(&dialog), 1);
        skip_setup(&window, &dialog);
        wait_no_write();
        assert!(!fake.list.exists(), "no terminal list written");
        assert!(!fake.state_file.exists(), "no state file written");
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_start_ticked_makes_the_default_and_undo_restores"]
    fn first_run_start_ticked_makes_the_default_and_undo_restores() {
        let (app, window, _) = open_app("dt-use");
        let fake = fake_desktop("use", FakeXdg::Honest, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        start_with_default_ticked(&dialog);
        wait_for("the success toast", || shows_text(&window, DONE_TOAST));
        let written = std::fs::read_to_string(&fake.list).expect("the list");
        assert!(
            written.starts_with(&format!("{FAKE_APP_ID}.desktop")),
            "Tililix first: {written:?}"
        );
        button_labelled(&window, "Undo").emit_clicked();
        wait_for("the list to go", || !fake.list.exists());
        assert!(!fake.state_file.exists(), "the state is spent");
        wait_for("Undo to dismiss its toast", || {
            !descendants::<gtk4::Button>(window.upcast_ref())
                .iter()
                .any(|b| b.label().as_deref() == Some("Undo"))
        });
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_failed_default_terminal_toasts_the_reason"]
    fn first_run_failed_default_terminal_toasts_the_reason() {
        let (app, window, _) = open_app("dt-fail");
        let seed = "# mine\nother.desktop\n";
        let fake = fake_desktop("fail", FakeXdg::Stubborn, Some(seed));
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        start_with_default_ticked(&dialog);
        let message =
            crate::default_terminal::Error::Verify(crate::default_terminal::Backend::Xdg).message();
        wait_for("the failure toast", || shows_text(&window, &message));
        assert!(!shows_text(&window, DONE_TOAST), "not a success");
        assert_eq!(
            std::fs::read_to_string(&fake.list).expect("the list"),
            seed,
            "rolled back to the original bytes"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_failed_undo_toasts_the_reason"]
    fn first_run_failed_undo_toasts_the_reason() {
        let (app, window, _) = open_app("dt-undo-fail");
        let fake = fake_desktop("undo-fail", FakeXdg::Honest, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        start_with_default_ticked(&dialog);
        wait_for("the success toast", || shows_text(&window, DONE_TOAST));
        // Another program turns the list into a symbolic link before Undo.
        let elsewhere = fake.list.with_file_name("elsewhere.list");
        std::fs::rename(&fake.list, &elsewhere).expect("move the list");
        std::os::unix::fs::symlink(&elsewhere, &fake.list).expect("link the list");
        button_labelled(&window, "Undo").emit_clicked();
        let message = crate::default_terminal::Error::Symlinked.message();
        wait_for("the failure toast", || shows_text(&window, &message));
    }

    /// Runs `f` with `$HOME` set to `home`, so the storage line writes paths below it as `~`.
    fn with_home<T>(home: &Path, f: impl FnOnce() -> T) -> T {
        let previous = std::env::var_os("HOME");
        std::env::set_var("HOME", home);
        let result = f();
        match previous {
            Some(previous) => std::env::set_var("HOME", previous),
            None => std::env::remove_var("HOME"),
        }
        result
    }

    /// The Ready page's Open Folder link: a button whose content is that label and an icon.
    fn open_folder_button(ready: &impl IsA<gtk4::Widget>) -> Option<gtk4::Button> {
        descendants::<gtk4::Button>(ready.upcast_ref())
            .into_iter()
            .find(|b| shows_text(b, "Open Folder"))
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_ready_names_the_folder_with_home_abbreviated"]
    fn first_run_ready_names_the_folder_with_home_abbreviated() {
        let (app, window, config_dir) = open_app("storage");
        // The test config home sits in the temp dir: make that the home.
        let home = std::env::temp_dir();
        with_home(&home, || open_setup(&app, &window));
        let dialog = setup_dialog(&window).expect("the setup");
        let carousel = stepper(&dialog);
        let ready = step(&carousel, carousel.n_pages() - 1);
        let relative = config_dir.strip_prefix(&home).expect("under the temp dir");
        let path = format!("~/{}", relative.display());
        let sentence = descendants::<gtk4::Label>(ready.upcast_ref())
            .into_iter()
            .find(|l| l.label() == "Settings, themes and shaders are in")
            .expect("the storage sentence, without the path");
        let label = descendants::<gtk4::Label>(ready.upcast_ref())
            .into_iter()
            .find(|l| l.label() == path)
            .expect("the path on its own line");
        assert!(!label.wraps() && !label.uses_markup());
        assert_eq!(
            label.ellipsize(),
            gtk4::pango::EllipsizeMode::Middle,
            "a long path is cut in the middle"
        );
        assert_eq!(
            label.tooltip_text().as_deref(),
            Some(config_dir.to_str().expect("a UTF-8 path")),
            "the full path as the tooltip"
        );
        let open = open_folder_button(&ready).expect("the Open Folder link");
        let top = |w: &gtk4::Widget| w.compute_bounds(&ready).expect("laid out").y();
        assert!(
            top(sentence.upcast_ref()) < top(label.upcast_ref()),
            "the sentence is above the path"
        );
        assert_eq!(
            label.parent(),
            open.parent(),
            "the path and the link share one row"
        );
        for line in [&sentence, &label] {
            assert!(
                line.has_css_class("caption") && line.has_css_class("dim-label"),
                "the footnote is a dim caption"
            );
            assert_eq!(line.xalign(), 0.0, "left-aligned");
        }
        assert!(open.has_css_class("caption"), "the link is caption-sized");
        assert!(!open.has_css_class("dim-label"), "the link is not dim");
        let tiles = descendants::<gtk4::Grid>(ready.upcast_ref())
            .into_iter()
            .next()
            .expect("the tile grid");
        let left = |w: &gtk4::Widget| w.compute_bounds(&ready).expect("laid out").x();
        assert_eq!(
            left(sentence.upcast_ref()),
            left(tiles.upcast_ref()) + READY_PADDING as f32,
            "the footnote starts on the tiles' inner left edge"
        );
        assert!(open.has_css_class("link"));
        let icon = descendants::<gtk4::Image>(open.upcast_ref())
            .into_iter()
            .next()
            .expect("the link's icon");
        assert_eq!(
            icon.icon_name().as_deref(),
            Some(EXTERNAL_LINK_ICON),
            "the external-link icon"
        );
        let x = |w: &gtk4::Widget| w.compute_bounds(&ready).expect("laid out").x();
        let text = descendants::<gtk4::Label>(open.upcast_ref())
            .into_iter()
            .next()
            .expect("the link's label");
        assert!(
            x(text.upcast_ref()) < x(icon.upcast_ref()),
            "the icon is to the right"
        );
    }

    #[test]
    fn home_is_written_as_a_tilde_only_when_the_path_is_below_it() {
        let home = Some(Path::new("/export/ana"));
        let shown = |path: &str, home| abbreviate_home(Path::new(path), home);
        assert_eq!(
            shown("/export/ana/.config/tililix", home),
            "~/.config/tililix"
        );
        assert_eq!(shown("/export/ana", home), "~");
        assert_eq!(shown("/export/ana/", home), "~");
        assert_eq!(
            shown("/export/anabel/.config", home),
            "/export/anabel/.config"
        );
        assert_eq!(shown("/srv/conf/tililix", home), "/srv/conf/tililix");
        assert_eq!(shown("/etc/tililix", None), "/etc/tililix");
        assert_eq!(shown("/etc/tililix", Some(Path::new("/"))), "/etc/tililix");
        assert_eq!(shown("/etc/tililix", Some(Path::new(""))), "/etc/tililix");
        assert_eq!(shown("/export/ana/../etc", home), "~/../etc");
    }

    #[test]
    fn a_hostile_folder_name_is_text_in_the_storage_path() {
        let line = storage_path(Path::new("/srv/<b>x</b>\u{1b}[31m\u{202E}"));
        assert!(line.contains("<b>x</b>"), "kept as plain text: {line:?}");
        assert!(!line.contains(['\u{1b}', '\u{202E}']), "{line:?}");
    }

    /// Waits until the carousel's height is the natural height of the page it rests on: the
    /// step fills the dialog, with no empty band and nothing cut.
    fn wait_fitted(carousel: &adw::Carousel, index: u32) {
        let page = step(carousel, index);
        let seen = Cell::new((0, 0));
        let fitted = pump_until(5000, || {
            let (_, natural, _, _) = page.measure(gtk4::Orientation::Vertical, carousel.width());
            seen.set((carousel.height(), natural));
            carousel.height() == natural
        });
        assert!(
            fitted,
            "step {index}: carousel {} px, page natural {} px",
            seen.get().0,
            seen.get().1
        );
    }

    /// Every step in a dialog with the checkbox shown: the dialog fits each step exactly and
    /// no page needs more than the carousel gives it. `config_home` is where the config folder
    /// sits: a long one must not make the Ready page taller.
    fn assert_every_page_fits(tag: &str, long_config_home: Option<&str>) {
        let (app, window, mut config_dir) = open_app(tag);
        if let Some(long) = long_config_home {
            let long = std::env::temp_dir().join(long);
            std::env::set_var("XDG_CONFIG_HOME", &long);
            config_dir = long.join("tililix");
        }
        // Shaders, so the Effects step is among the pages measured.
        let shaders = config_dir.join("shaders");
        std::fs::create_dir_all(&shaders).expect("the shaders folder");
        for n in 0..9 {
            std::fs::write(
                shaders.join(format!("s{n}.glsl")),
                "// A long description of an effect\n",
            )
            .expect("a shader");
        }
        let fake = fake_desktop(tag, FakeXdg::Honest, None);
        // A usual home: the folder reads `~/tililix`, as `~/.config/tililix` would.
        let home = std::env::temp_dir();
        with_home(&home, || open_setup_with(&app, &window, fake.env.clone()));
        let dialog = setup_dialog(&window).expect("the setup");
        let check = default_checkbox(&dialog);
        wait_for("the checkbox to appear", || check.is_visible());
        let carousel = stepper(&dialog);
        assert_eq!(carousel.n_pages(), 6, "all six steps");
        let content = dialog.child().expect("the dialog's content");
        let session = OPEN
            .with(|open| open.borrow().clone())
            .expect("the open setup");
        let mut too_tall = Vec::new();
        for index in 0..carousel.n_pages() {
            session.show(index as usize);
            wait_step(&carousel, index);
            wait_fitted(&carousel, index);
            let page = step(&carousel, index);
            let (natural, _, _, _) = page.measure(gtk4::Orientation::Vertical, page.width());
            let bottom = page
                .last_child()
                .and_then(|last| last.compute_bounds(&page))
                .map_or(0.0, |b| b.y() + b.height());
            eprintln!(
                "FIT {tag} page {index}: natural {natural} px at width {}, page {} px, last child ends at {bottom}, carousel {} px, dialog content {} px",
                page.width(),
                page.height(),
                carousel.height(),
                content.height(),
            );
            // The Ready page is held to its whole measured height; the others to their content,
            // since a bottom margin is allowed to be cut.
            let needed = if index == carousel.n_pages() - 1 {
                natural
            } else {
                bottom.ceil() as i32
            };
            if needed > carousel.height() {
                too_tall.push((index, needed));
            }
        }
        assert!(too_tall.is_empty(), "pages over the carousel: {too_tall:?}");
        let ready = step(&carousel, carousel.n_pages() - 1);
        let open = open_folder_button(&ready).expect("the Open Folder link");
        assert!(open.width() > 0, "the link stays allocated");
        let row = open.parent().expect("the path row");
        let bounds = open.compute_bounds(&row).expect("laid out");
        assert!(
            bounds.x() + bounds.width() <= row.width() as f32,
            "the link stays inside the row"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_dialog_fits_every_page_with_the_checkbox"]
    fn first_run_dialog_fits_every_page_with_the_checkbox() {
        assert_every_page_fits("dt-fit", None);
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_ready_step_leaves_no_gap_without_the_offer"]
    fn first_run_ready_step_leaves_no_gap_without_the_offer() {
        let (app, window, _) = open_app("dt-no-offer");
        let fake = fake_desktop("dt-no-offer", FakeXdg::Missing, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        to_last_step(&dialog);
        let carousel = stepper(&dialog);
        let last = carousel.n_pages() - 1;
        wait_fitted(&carousel, last);
        assert!(!default_checkbox(&dialog).is_visible(), "no offer here");
        let ready = step(&carousel, last);
        let first = ready.first_child().expect("the check icon");
        let top = first.compute_bounds(&ready).expect("laid out").y();
        assert!(
            top <= first.margin_top() as f32,
            "the check sits at the top of the step, {top} px down"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_dialog_fits_with_a_long_config_path"]
    fn first_run_dialog_fits_with_a_long_config_path() {
        assert_every_page_fits(
            "dt-fit-long",
            Some("a-very-long-folder-name/for-the-test/with-several/nested-levels/below-it"),
        );
    }

    /// Where the Ready page's blocks sit, from the real allocations, logical px. `x` values
    /// are relative to the page's column, `y` values to the dialog content.
    #[derive(Debug)]
    struct ReadyLayout {
        left_margin: f32,
        right_margin: f32,
        tile_icon_x: f32,
        check_x: f32,
        footnote_x: f32,
        tile_pad: [f32; 4],
        icon_gap: f32,
        tile_h: f32,
        row_check_pad: [f32; 4],
        row_h: f32,
        gap_tiles_note: f32,
        gap_note_list: f32,
        gap_list_start: f32,
        gap_start_dots: f32,
        /// Each tile name with the width it wants, the width it got and whether it is cut.
        names: Vec<(String, i32, i32, bool)>,
        natural: i32,
        carousel: i32,
    }

    /// Opens the setup with the offer visible on the Ready step and measures it.
    fn measure_ready(tag: &str, long_config_home: Option<&str>) -> ReadyLayout {
        let (app, window, mut config_dir) = open_app(tag);
        if let Some(long) = long_config_home {
            let long = std::env::temp_dir().join(long);
            std::env::set_var("XDG_CONFIG_HOME", &long);
            config_dir = long.join("tililix");
        }
        let _ = config_dir;
        let fake = fake_desktop(tag, FakeXdg::Honest, None);
        // A usual home: the folder reads `~/tililix`, as `~/.config/tililix` would.
        let home = std::env::temp_dir();
        with_home(&home, || open_setup_with(&app, &window, fake.env.clone()));
        let dialog = setup_dialog(&window).expect("the setup");
        let check = default_checkbox(&dialog);
        wait_for("the checkbox to appear", || check.is_visible());
        let carousel = stepper(&dialog);
        let index = carousel.n_pages() - 1;
        let session = OPEN
            .with(|open| open.borrow().clone())
            .expect("the open setup");
        session.show(index as usize);
        wait_step(&carousel, index);
        // Exactly at rest: the page's x is the margin only then.
        wait_for("the carousel to stop", || {
            (carousel.position() - f64::from(index)).abs() < 1e-6
        });
        settle();
        let content = dialog.child().expect("the dialog's content");
        let ready = step(&carousel, index);
        let at = |w: &gtk4::Widget, root: &gtk4::Widget| w.compute_bounds(root).expect("laid out");
        let page = at(ready.upcast_ref(), carousel.upcast_ref());
        let tiles = descendants::<gtk4::Grid>(ready.upcast_ref())
            .into_iter()
            .next()
            .expect("the tile grid");
        let tile = tiles.first_child().expect("a tile");
        let icon = descendants::<gtk4::Image>(tile.upcast_ref())
            .into_iter()
            .next()
            .expect("a tile's icon");
        let tile_box = at(&tile, ready.upcast_ref());
        let icon_box = at(icon.upcast_ref(), ready.upcast_ref());
        let text = icon.next_sibling().expect("the tile's text row");
        let text_box = at(&text, ready.upcast_ref());
        let tile_pad = [
            icon_box.x() - tile_box.x(),
            text_box.y() - tile_box.y(),
            tile_box.x() + tile_box.width() - (text_box.x() + text_box.width()),
            tile_box.y() + tile_box.height() - (text_box.y() + text_box.height()),
        ];
        // The check's drawn edge: its node's allocation plus that node's own CSS margin.
        let indicator = check.first_child().expect("the check's indicator node");
        #[allow(deprecated)]
        let margin = indicator.style_context().margin();
        let indicator_box = at(&indicator, ready.upcast_ref());
        let check_x = indicator_box.x() + f32::from(margin.left());
        let check_y = indicator_box.y() + f32::from(margin.top());
        let list = offer_list(&check);
        let list_box = at(list.upcast_ref(), ready.upcast_ref());
        let row_check_pad = [
            check_x - list_box.x(),
            check_y - list_box.y(),
            list_box.x() + list_box.width() - (indicator_box.x() + indicator_box.width()),
            list_box.y() + list_box.height() - (check_y + indicator_box.height()),
        ];
        let sentence = descendants::<gtk4::Label>(ready.upcast_ref())
            .into_iter()
            .find(|l| l.label() == "Settings, themes and shaders are in")
            .expect("the footnote");
        let note = at(sentence.upcast_ref(), ready.upcast_ref());
        let note_box = sentence.parent().expect("the footnote block");
        let note_block = at(&note_box, content.upcast_ref());
        let start = button_labelled(&dialog, "Start Using Tililix");
        let start_box = at(start.upcast_ref(), content.upcast_ref());
        let tiles_box = at(tiles.upcast_ref(), content.upcast_ref());
        let list_in_content = at(list.upcast_ref(), content.upcast_ref());
        let dots = descendants::<adw::CarouselIndicatorDots>(content.upcast_ref())
            .into_iter()
            .next()
            .expect("the dots");
        let dots_box = at(dots.upcast_ref(), content.upcast_ref());
        // The tile names are the labels that have a sibling keys widget.
        let names = descendants::<gtk4::Label>(tiles.upcast_ref())
            .into_iter()
            .filter(|l| l.hexpands())
            .map(|l| {
                let wanted = l.create_pango_layout(Some(&l.label())).pixel_size().0;
                (
                    l.label().to_string(),
                    wanted,
                    l.width(),
                    l.layout().is_ellipsized(),
                )
            })
            .collect();
        let (natural, _, _, _) = ready.measure(gtk4::Orientation::Vertical, ready.width());
        ReadyLayout {
            left_margin: page.x(),
            right_margin: carousel.width() as f32 - page.x() - page.width(),
            tile_icon_x: icon_box.x(),
            check_x,
            footnote_x: note.x(),
            tile_pad,
            icon_gap: text_box.x() - (icon_box.x() + icon_box.width()),
            tile_h: tile_box.height(),
            row_check_pad,
            row_h: list_box.height(),
            gap_tiles_note: note_block.y() - (tiles_box.y() + tiles_box.height()),
            gap_note_list: list_in_content.y() - (note_block.y() + note_block.height()),
            gap_list_start: start_box.y() - (list_in_content.y() + list_in_content.height()),
            gap_start_dots: dots_box.y() + DOTS_INNER_TOP as f32
                - (start_box.y() + start_box.height()),
            names,
            natural,
            carousel: carousel.height(),
        }
    }

    /// Prints `layout` as one `READY` table and asserts the spacing rules on it.
    fn assert_ready_rules(tag: &str, l: &ReadyLayout) {
        let font = gtk4::Settings::default().and_then(|s| s.gtk_font_name());
        let line = format!("READY {tag} font {font:?}: {l:?}\n");
        eprint!("{line}");
        // `TILILIX_TEST_REPORT` collects the table of a passing run too.
        if let Some(path) = std::env::var_os("TILILIX_TEST_REPORT") {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .expect("the report file");
            file.write_all(line.as_bytes()).expect("the report");
        }
        let close = |what: &str, got: f32, want: f32| {
            assert!(
                (got - want).abs() <= 1.0,
                "{tag}: {what} is {got}, the rule says {want}"
            );
        };
        close("left side margin", l.left_margin, SIDE_MARGIN as f32);
        close("right side margin", l.right_margin, SIDE_MARGIN as f32);
        close("check x vs tile icon x", l.check_x, l.tile_icon_x);
        close("footnote x vs tile icon x", l.footnote_x, l.tile_icon_x);
        close("tile icon inner edge", l.tile_icon_x, READY_PADDING as f32);
        let want = [
            READY_PADDING,
            READY_TILE_VPAD,
            READY_PADDING,
            READY_TILE_VPAD,
        ];
        for ((side, pad), want) in ["left", "top", "right", "bottom"]
            .iter()
            .zip(l.tile_pad)
            .zip(want)
        {
            close(&format!("tile {side} padding"), pad, want as f32);
        }
        close("tile icon to name", l.icon_gap, READY_ICON_GAP as f32);
        close(
            "check left inset in the row",
            l.row_check_pad[0],
            READY_PADDING as f32,
        );
        close(
            "check right inset vs left",
            l.row_check_pad[0],
            l.tile_icon_x,
        );
        assert!(l.tile_h > 0.0 && l.row_h > 0.0);
        close("tiles to footnote", l.gap_tiles_note, READY_GAP_NOTE as f32);
        close(
            "footnote to the row",
            l.gap_note_list,
            READY_GAP_BLOCK as f32,
        );
        close("the row to Start", l.gap_list_start, READY_GAP_BLOCK as f32);
        close("Start to the dots", l.gap_start_dots, l.gap_list_start);
        // Tile names fit when the UI font is a proportional one (`TILILIX_TEST_GTK_FONT`): the
        // bundled test fonts are all monospace and far wider.
        if std::env::var_os("TILILIX_TEST_GTK_FONT").is_some() {
            let cut: Vec<_> = l.names.iter().filter(|(.., cut)| *cut).collect();
            assert!(cut.is_empty(), "{tag}: cut tile names {cut:?}");
        }
        assert!(
            l.natural <= l.carousel,
            "{tag}: Ready needs {}, has {}",
            l.natural,
            l.carousel
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_ready_page_follows_the_spacing_rules"]
    fn first_run_ready_page_follows_the_spacing_rules() {
        let layout = measure_ready("rules", None);
        assert_ready_rules("rules", &layout);
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_ready_page_follows_the_spacing_rules_with_a_long_path"]
    fn first_run_ready_page_follows_the_spacing_rules_with_a_long_path() {
        let layout = measure_ready(
            "rules-long",
            Some("a-very-long-folder-name/for-the-test/with-several/nested-levels/below-it"),
        );
        assert_ready_rules("rules-long", &layout);
    }

    /// The colour of the pixel at (`x`, `y`) of `window` as it is painted, 0..=255 RGB.
    fn painted_pixel(window: &Window, x: f32, y: f32) -> [u8; 3] {
        use gtk4::graphene;
        let (width, height) = (window.width() as f32, window.height() as f32);
        let paintable = gtk4::WidgetPaintable::new(Some(window));
        let snapshot = gtk4::Snapshot::new();
        paintable.snapshot(
            snapshot.upcast_ref::<gdk4::Snapshot>(),
            f64::from(width),
            f64::from(height),
        );
        let node = snapshot.to_node().expect("a render node");
        let renderer = window
            .native()
            .and_then(|native| native.renderer())
            .expect("the window's renderer");
        let texture =
            renderer.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, width, height)));
        let mut downloader = gdk4::TextureDownloader::new(&texture);
        downloader.set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, stride) = downloader.download_bytes();
        let at = y as usize * stride + x as usize * 4;
        [bytes[at], bytes[at + 1], bytes[at + 2]]
    }

    /// Relative luminance, 0..=1, of an sRGB colour.
    fn luminance([r, g, b]: [u8; 3]) -> f32 {
        let lin = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_offer_list_is_darker_in_dark_and_lighter_in_light"]
    fn first_run_offer_list_is_darker_in_dark_and_lighter_in_light() {
        let (app, window, _) = open_app("inset-colour");
        let fake = fake_desktop("inset-colour", FakeXdg::Honest, None);
        open_setup_with(&app, &window, fake.env.clone());
        let dialog = setup_dialog(&window).expect("the setup");
        let check = default_checkbox(&dialog);
        wait_for("the checkbox to appear", || check.is_visible());
        let carousel = stepper(&dialog);
        let index = carousel.n_pages() - 1;
        let session = OPEN
            .with(|open| open.borrow().clone())
            .expect("the open setup");
        session.show(index as usize);
        wait_step(&carousel, index);
        wait_for("the carousel to stop", || {
            (carousel.position() - f64::from(index)).abs() < 1e-6
        });
        let list = offer_list(&check);
        let themes = app.themes();
        let light_slug = LIGHT_THEMES
            .iter()
            .find(|slug| themes.get(slug).is_some())
            .expect("a shipped light theme");
        for (slug, dark) in [("dracula", true), (*light_slug, false)] {
            // The dialog's palette follows the chosen theme, and so does the desktop style.
            pick_theme(slug);
            // The application derives this from the default profile's theme; a test
            // application has not started up, so do the same here.
            adw::StyleManager::default().set_color_scheme(if dark {
                adw::ColorScheme::ForceDark
            } else {
                adw::ColorScheme::ForceLight
            });
            settle();
            session.show(index as usize);
            wait_step(&carousel, index);
            wait_for("the carousel to stop", || {
                (carousel.position() - f64::from(index)).abs() < 1e-6
            });
            crate::presenter::test_support::pump_for(Duration::from_millis(500));
            assert_eq!(
                list.has_css_class(crate::default_terminal::offer::DARK_CLASS),
                dark,
                "the list follows the style live"
            );
            let bounds = list.compute_bounds(&window).expect("laid out");
            let inside = painted_pixel(
                &window,
                bounds.x() + bounds.width() - 6.0,
                bounds.y() + bounds.height() / 2.0,
            );
            let outside =
                painted_pixel(&window, bounds.x() + bounds.width() / 2.0, bounds.y() - 9.0);
            let line = format!(
                "COLOUR {} list {inside:?} (lum {:.4}) dialog {outside:?} (lum {:.4})\n",
                if dark { "dark" } else { "light" },
                luminance(inside),
                luminance(outside)
            );
            eprint!("{line}");
            if let Some(path) = std::env::var_os("TILILIX_TEST_REPORT") {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .expect("the report file");
                file.write_all(line.as_bytes()).expect("the report");
            }
            let (list_lum, dialog_lum) = (luminance(inside), luminance(outside));
            if dark {
                assert!(list_lum < dialog_lum, "darker than the dialog in dark");
            } else {
                assert!(list_lum > dialog_lum, "lighter than the dialog in light");
            }
        }
    }

    /// Waits for the carousel to rest on `index`.
    fn wait_step(carousel: &adw::Carousel, index: u32) {
        wait_for("the step to arrive", || on_step(carousel, index));
        settle();
    }

    fn pump_until(limit_ms: u64, done: impl Fn() -> bool) -> bool {
        let ctx = glib::MainContext::default();
        let end = Instant::now() + Duration::from_millis(limit_ms);
        while Instant::now() < end {
            if done() {
                return true;
            }
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
        done()
    }

    /// Every `T` under `root`, in document order (`root` itself excluded).
    fn descendants<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Vec<T> {
        let mut found = Vec::new();
        let mut child = root.first_child();
        while let Some(widget) = child {
            if let Some(hit) = widget.downcast_ref::<T>() {
                found.push(hit.clone());
            }
            found.extend(descendants::<T>(&widget));
            child = widget.next_sibling();
        }
        found
    }

    /// A display, libadwaita, a fresh `XDG_CONFIG_HOME` named after `tag`, and an app with
    /// the shipped themes, the default config and one window. Returns the app, its window and
    /// the (not yet created) Tililix config folder.
    fn open_app(tag: &str) -> (Application, Window, std::path::PathBuf) {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        // Fit measurements: `TILILIX_TEST_GTK_FONT` stands in for the desktop's UI font.
        if let Ok(font) = std::env::var("TILILIX_TEST_GTK_FONT") {
            gtk4::Settings::default()
                .expect("the display's settings")
                .set_gtk_font_name(Some(&font));
        }
        let home =
            std::env::temp_dir().join(format!("tililix-first-run-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("scratch config home");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let app = Application::default();
        app.set_config_for_test(tililix_core::Config::default());
        app.set_themes_for_test(ThemeLibrary::from_schemes(
            tililix_core::color_scheme::bundled_color_schemes()
                .values()
                .cloned(),
        ));
        crate::cli_ops::open_window(&app, None);
        wait_for("the window", || !app.known_windows().is_empty());
        let window = app.known_windows().into_iter().next().expect("the window");
        wait_for("the window to map", || window.is_mapped());
        settle();
        (app, window, home.join("tililix"))
    }

    fn setup_dialog(window: &Window) -> Option<adw::Dialog> {
        window
            .visible_dialog()
            .filter(|d| d.has_css_class(CSS_CLASS))
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_shows_only_on_the_first_window_of_a_plain_launch"]
    fn first_run_shows_only_on_the_first_window_of_a_plain_launch() {
        let (app, window, _) = open_app("first-window");
        app.set_first_run_read_for_test(missing());
        on_first_window(&app, LaunchKind::Command);
        settle();
        assert!(window.visible_dialog().is_none(), "not for -e");
        app.set_first_run_read_for_test(missing());
        on_first_window(&app, LaunchKind::Plain);
        wait_for("the setup", || setup_dialog(&window).is_some());
        let dialog = setup_dialog(&window).expect("the setup over the first window");
        assert!(
            shows_text(&dialog, "Welcome to Tililix"),
            "the Welcome step"
        );
        assert!(pump_until(1000, || on_step(&stepper(&dialog), 0)));
        assert!(!dialog.can_close(), "a close asks first");
        crate::cli_ops::open_window(&app, None);
        wait_for("a second window", || app.known_windows().len() == 2);
        settle();
        on_first_window(&app, LaunchKind::Plain);
        settle();
        let second = app
            .known_windows()
            .into_iter()
            .find(|w| *w != window)
            .expect("a second window");
        assert!(second.visible_dialog().is_none(), "only the first window");
    }

    #[test]
    fn launch_kind_of_follows_the_flags() {
        let command = Some(vec![std::ffi::OsString::from("htop")]);
        let placed = SpawnOpts {
            cwd: Some("/tmp".into()),
            title: Some("logs".into()),
            ..SpawnOpts::default()
        };
        let named = SpawnOpts {
            profile: Some("work".into()),
            ..SpawnOpts::default()
        };
        let both = SpawnOpts {
            argv: command,
            profile: Some("work".into()),
            ..SpawnOpts::default()
        };
        assert_eq!(LaunchKind::of(&placed), LaunchKind::Plain);
        assert_eq!(LaunchKind::of(&named), LaunchKind::Profile);
        assert_eq!(LaunchKind::of(&both), LaunchKind::Command);
        for kind in [LaunchKind::Command, LaunchKind::Profile, LaunchKind::Remote] {
            assert!(!should_show(&missing(), &kind), "{kind:?}");
        }
    }

    #[test]
    fn only_a_not_found_read_with_nothing_at_the_path_is_missing() {
        let dir =
            std::env::temp_dir().join(format!("tililix-first-run-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        assert!(is_missing(&missing(), &path));
        assert!(!is_missing(&Ok(String::new()), &path), "an empty file");
        assert!(!is_missing(
            &Err(io::ErrorKind::PermissionDenied.into()),
            &path
        ));
        std::os::unix::fs::symlink(dir.join("nowhere.toml"), &path).unwrap();
        assert!(
            !is_missing(&missing(), &path),
            "a dangling symlink counts as a file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scheme(slug: &str, display: &str) -> ColorScheme {
        let mut scheme = tililix_core::color_scheme::default_scheme().clone();
        scheme.name = slug.to_owned();
        scheme.display_name = display.to_owned();
        scheme
    }

    fn first_terminal(app: &Application) -> crate::terminal_widget::TerminalWidget {
        let (tid, pane) = {
            let ws = app.workspace();
            let ws = ws.borrow();
            let tid = ws.windows()[0].tabs[0];
            (tid, ws.tab(tid).expect("the tab").layout.focused())
        };
        app.tab_widget(tid)
            .expect("the tab widget")
            .terminal_for(pane)
            .expect("the terminal")
    }

    fn background(term: &crate::terminal_widget::TerminalWidget) -> [u8; 3] {
        assert!(
            pump_until(3000, || term.last_frame_params().is_some()),
            "a frame"
        );
        term.last_frame_params().expect("a frame").background.rgb
    }

    fn chrome() -> adw::ColorScheme {
        adw::StyleManager::default().color_scheme()
    }

    fn draft_of(app: &Application) -> Profile {
        let config = app.config();
        config.profiles[&config.default_profile].clone()
    }

    #[test]
    fn shader_entries_keep_file_name_order() {
        let names = ["Alpha".to_owned(), "beta".to_owned(), "c.v2".to_owned()];
        let raws: Vec<String> = shader_entries(&names, &[true, false, true])
            .into_iter()
            .map(|e| e.raw)
            .collect();
        assert_eq!(raws, ["Alpha", "c.v2"]);
    }

    const OTHER: &str = "default_profile = \"Other\"\n\n[profiles.Other]\nfont_size = 20.0\n";
    const KEPT: &str = "Settings from another Tililix window were kept";

    fn shows_text(root: &impl IsA<gtk4::Widget>, text: &str) -> bool {
        descendants::<gtk4::Label>(root.upcast_ref())
            .iter()
            .any(|l| l.label() == text)
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_keeps_another_instance_s_config"]
    fn first_run_keeps_another_instance_s_config() {
        let (app, window, config_dir) = open_app("elsewhere");
        let file = config_dir.join("config.toml");
        std::fs::create_dir_all(&config_dir).expect("the config folder");

        // Before Done: the file appears while page 1 is open. A save asked for meanwhile (a
        // close confirmation's "Don't ask again") is held, and must never rewrite that file.
        open_setup(&app, &window);
        pick_theme("dracula");
        app.schedule_config_write();
        std::fs::write(&file, OTHER).expect("another instance's file");
        let inode = file.metadata().expect("the file").ino();
        app.reload_config();
        wait_for("the setup to close on the toast", || {
            setup_dialog(&window).is_none() && shows_text(&window, KEPT)
        });
        assert!(setup_dialog(&window).is_none(), "closed");
        assert!(shows_text(&window, KEPT), "the toast");
        assert_eq!(app.config().default_profile, "Other", "that file is loaded");
        assert_eq!(
            std::fs::read_to_string(&file).expect("the file"),
            OTHER,
            "kept as written"
        );
        assert_eq!(
            file.metadata().expect("the file").ino(),
            inode,
            "never replaced"
        );

        // At Done: the file appeared after page 1 opened, but no reload came yet.
        std::fs::remove_file(&file).expect("remove the file");
        open_setup(&app, &window);
        app.schedule_config_write();
        std::fs::write(&file, OTHER).expect("another instance's file");
        let inode = file.metadata().expect("the file").ino();
        let dialog = setup_dialog(&window).expect("the setup");
        finish(&dialog);
        wait_no_write();
        assert_eq!(
            std::fs::read_to_string(&file).expect("the file"),
            OTHER,
            "not replaced"
        );
        assert_eq!(
            file.metadata().expect("the file").ino(),
            inode,
            "never replaced"
        );
        assert!(setup_dialog(&window).is_none(), "closed");
        assert_eq!(app.config().default_profile, "Other", "that file is loaded");
    }

    fn button_labelled(root: &impl IsA<gtk4::Widget>, label: &str) -> gtk4::Button {
        descendants::<gtk4::Button>(root.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("no button {label:?}"))
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_close_asks_and_skip_writes_the_comment"]
    fn first_run_close_asks_and_skip_writes_the_comment() {
        let (app, window, config_dir) = open_app("skip");
        open_setup(&app, &window);
        let term = first_terminal(&app);
        let before = background(&term);
        pick_theme("solarized-light");
        let dialog = setup_dialog(&window).expect("the setup");

        assert!(!dialog.close(), "a close only asks");
        wait_for("the question", || {
            window
                .visible_dialog()
                .is_some_and(|d| d.is::<adw::AlertDialog>())
        });
        let alert = window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .expect("the alert");
        assert_eq!(alert.heading().as_deref(), Some("Skip setup?"));
        assert_eq!(alert.default_response().as_deref(), Some(CONTINUE));
        assert_eq!(alert.close_response(), CONTINUE);
        alert.emit_by_name::<()>("response", &[&CONTINUE]);
        alert.force_close();
        wait_for("the setup back on top", || setup_dialog(&window).is_some());
        assert!(setup_dialog(&window).is_some(), "Continue Setup keeps it");
        assert!(!config_dir.join("config.toml").exists());

        skip_setup(&window, &dialog);
        assert_eq!(
            std::fs::read_to_string(config_dir.join("config.toml")).expect("written"),
            SKIP_TOML
        );
        assert!(setup_dialog(&window).is_none(), "closed without asking");
        assert_eq!(
            draft_of(&app),
            crate::application::new_profile(),
            "the draft is reverted"
        );
        assert!(
            pump_until(2000, || background(&term) == before),
            "the pane follows back"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_closing_the_window_writes_nothing"]
    fn first_run_closing_the_window_writes_nothing() {
        let (app, window, config_dir) = open_app("quit");
        open_setup(&app, &window);
        pick_theme("dracula");
        // Quitting on the last step writes nothing either.
        to_last_step(&setup_dialog(&window).expect("the setup"));
        // A save asked for elsewhere (another window's Preferences) while the draft is live.
        app.schedule_config_write();
        // A close request goes to the dialog (libadwaita asks it first), so the window
        // goes away only when it is destroyed, as quitting does.
        window.destroy();
        wait_for("the setup to end", || {
            OPEN.with(|open| open.borrow().is_none())
        });
        wait_no_write();
        assert!(!config_dir.join("config.toml").exists(), "nothing written");
        assert!(
            OPEN.with(|open| open.borrow().is_none()),
            "the setup is over"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_quitting_with_another_window_writes_nothing"]
    fn first_run_quitting_with_another_window_writes_nothing() {
        let (app, window, config_dir) = open_app("quit-two");
        crate::cli_ops::open_window(&app, None);
        wait_for("a second window", || app.known_windows().len() == 2);
        settle();
        open_setup(&app, &window);
        pick_theme("dracula");
        // A save asked for in the other window's Preferences while the setup is open.
        app.schedule_config_write();
        app.emit_by_name::<()>("shutdown", &[]);
        window.destroy();
        wait_for("the setup to end", || {
            OPEN.with(|open| open.borrow().is_none())
        });
        wait_no_write();
        assert!(!config_dir.join("config.toml").exists(), "nothing written");
        assert!(
            OPEN.with(|open| open.borrow().is_none()),
            "the setup is over"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_dialog_closed_alone_restores_the_default"]
    fn first_run_dialog_closed_alone_restores_the_default() {
        let (app, window, config_dir) = open_app("closed-alone");
        open_setup(&app, &window);
        pick_theme("dracula");
        setup_dialog(&window).expect("the setup").force_close();
        wait_for("the draft to revert", || {
            draft_of(&app) == crate::application::new_profile()
        });
        assert_eq!(
            draft_of(&app),
            crate::application::new_profile(),
            "the draft is reverted"
        );
        app.schedule_config_write();
        assert!(
            pump_until(2000, || config_dir.join("config.toml").exists()),
            "writes resume"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_unwritable_config_reverts_with_an_error"]
    fn first_run_unwritable_config_reverts_with_an_error() {
        let (app, window, config_dir) = open_app("unwritable");
        let failed = |window: &Window| shows_text(window, crate::config_save::HEADLINE);

        // The config folder's path is a file.
        std::fs::write(&config_dir, "not a folder").expect("a file at the folder's path");
        open_setup(&app, &window);
        pick_theme("dracula");
        finish(&setup_dialog(&window).expect("the setup"));
        wait_for("the failure toast", || failed(&window));
        assert!(setup_dialog(&window).is_none(), "closed");
        assert!(failed(&window), "the save-failure toast");
        assert!(
            !shows_text(&window, KEPT),
            "nothing was kept from elsewhere"
        );
        assert_eq!(
            draft_of(&app),
            crate::application::new_profile(),
            "the draft is reverted"
        );
        assert_eq!(
            std::fs::read_to_string(&config_dir).expect("the file"),
            "not a folder"
        );

        // A dangling symlink takes the config file's name after page 1 opened.
        std::fs::remove_file(&config_dir).expect("remove the file");
        std::fs::create_dir_all(&config_dir).expect("the config folder");
        open_setup(&app, &window);
        pick_theme("dracula");
        let link = config_dir.join("config.toml");
        std::os::unix::fs::symlink(config_dir.join("nowhere.toml"), &link).expect("the link");
        skip_setup(&window, &setup_dialog(&window).expect("the setup"));
        assert!(setup_dialog(&window).is_none(), "closed");
        assert_eq!(
            draft_of(&app),
            crate::application::new_profile(),
            "the draft is reverted"
        );
        assert!(
            link.symlink_metadata()
                .expect("the link")
                .file_type()
                .is_symlink(),
            "left alone"
        );
        assert!(
            !config_dir.join("nowhere.toml").exists(),
            "nothing written through it"
        );
    }

    /// Puts `slug` in the open setup's draft, as ticking its card does.
    fn pick_theme(slug: &str) {
        let session = OPEN
            .with(|open| open.borrow().clone())
            .expect("an open setup");
        session.edit(|p| p.color_scheme = slug.to_owned());
        settle();
    }

    /// Step `index` itself, inside its scroller.
    fn step(carousel: &adw::Carousel, index: u32) -> gtk4::Widget {
        carousel
            .nth_page(index)
            .downcast::<gtk4::ScrolledWindow>()
            .expect("a step scroller")
            .child()
            .and_then(|viewport| viewport.first_child())
            .expect("the step")
    }

    fn stepper(dialog: &adw::Dialog) -> adw::Carousel {
        descendants::<adw::Carousel>(dialog.upcast_ref())
            .into_iter()
            .next()
            .expect("the steps")
    }

    fn on_step(carousel: &adw::Carousel, index: u32) -> bool {
        (carousel.position() - f64::from(index)).abs() < 0.01
    }

    /// The text of `button`'s label, which sits beside its icon.
    fn label_of(button: &gtk4::Button) -> Option<String> {
        descendants::<gtk4::Label>(button.upcast_ref())
            .first()
            .map(|l| l.label().to_string())
    }

    fn forward_button(dialog: &adw::Dialog) -> gtk4::Button {
        descendants::<gtk4::Button>(dialog.upcast_ref())
            .into_iter()
            .find(|b| b.has_css_class(FORWARD_CLASS))
            .expect("the forward button")
    }

    fn header_skip(dialog: &adw::Dialog) -> gtk4::Button {
        let header = descendants::<adw::HeaderBar>(dialog.upcast_ref())
            .into_iter()
            .next()
            .expect("the header");
        button_labelled(&header, "Skip")
    }

    /// Customize quickly, then Next until the last step, where Next hides.
    fn to_last_step(dialog: &adw::Dialog) {
        let carousel = stepper(dialog);
        button_labelled(dialog, "Customize quickly").emit_clicked();
        wait_step(&carousel, 1);
        for _ in 0..6 {
            let forward = forward_button(dialog);
            if !forward.is_visible() {
                return;
            }
            let next = carousel.position().round() as u32 + 1;
            forward.emit_clicked();
            wait_step(&carousel, next);
        }
        panic!("Next never hid");
    }

    /// Every step to the last, then Start Using Tililix, which does Done.
    fn finish(dialog: &adw::Dialog) {
        to_last_step(dialog);
        let carousel = stepper(dialog);
        let ready = step(&carousel, carousel.n_pages() - 1);
        button_labelled(&ready, "Start Using Tililix").emit_clicked();
        wait_for("the setup to close", || !dialog.is_mapped());
        settle();
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_steps_fit_without_scrolling"]
    fn first_run_steps_fit_without_scrolling() {
        let (app, window, config_dir) = open_app("fixed-size");
        // More shaders than the Effects step shows, so its cap is measured too.
        let shaders = config_dir.join("shaders");
        std::fs::create_dir_all(&shaders).expect("the shaders folder");
        for n in 0..9 {
            std::fs::write(
                shaders.join(format!("s{n}.glsl")),
                "// A long description of an effect\n",
            )
            .expect("a shader");
        }
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        wait_for("the shader rows", || {
            shows_text(
                &step(&stepper(&dialog), 4),
                "A long description of an effect",
            )
        });
        assert_eq!(dialog.content_width(), DIALOG_WIDTH);
        let session = OPEN
            .with(|open| open.borrow().clone())
            .expect("the open setup");
        let carousel = stepper(&dialog);
        for index in 0..carousel.n_pages() {
            session.show(index as usize);
            wait_step(&carousel, index);
            wait_fitted(&carousel, index);
            let shown = carousel
                .nth_page(index)
                .downcast::<gtk4::ScrolledWindow>()
                .expect("a step scroller");
            let adjustment = shown.vadjustment();
            assert!(
                adjustment.upper() <= adjustment.page_size(),
                "step {index} scrolls: {} over {}",
                adjustment.upper(),
                adjustment.page_size()
            );
            for scroller in descendants::<gtk4::ScrolledWindow>(&step(&carousel, index)) {
                let inner =
                    std::iter::successors(Some(scroller.upcast::<gtk4::Widget>()), |w| w.parent())
                        .any(|w| w.has_css_class(INNER_LIST_CLASS) || w.is::<gtk4::Popover>());
                assert!(
                    inner,
                    "step {index}: only the font list and a long shader list scroll (and drop-downs)"
                );
            }
        }
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_steps_navigate_with_back_next_and_dots"]
    fn first_run_steps_navigate_with_back_next_and_dots() {
        let (app, window, _) = open_app("navigate");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let carousel = stepper(&dialog);
        assert!(!carousel.is_interactive(), "no swiping");
        let dots = descendants::<adw::CarouselIndicatorDots>(dialog.upcast_ref())
            .into_iter()
            .next()
            .expect("the dots");
        assert_eq!(dots.carousel().as_ref(), Some(&carousel));
        let forward = forward_button(&dialog);
        let back = button_with_tooltip(&dialog, "Back");
        let header = descendants::<adw::HeaderBar>(dialog.upcast_ref())
            .into_iter()
            .next()
            .expect("the header");
        let chrome = || {
            (
                back.is_visible(),
                header_skip(&dialog).is_visible(),
                forward.is_visible(),
                header.shows_end_title_buttons(),
            )
        };
        assert_eq!(
            chrome(),
            (false, false, false, false),
            "Welcome: an empty header"
        );

        button_labelled(&dialog, "Customize quickly").emit_clicked();
        assert!(pump_until(5000, || on_step(&carousel, 1)), "Theme");
        assert_eq!(
            chrome(),
            (true, true, true, false),
            "back, Skip, Next; no close"
        );
        assert_eq!(label_of(&forward).as_deref(), Some("Next"));
        assert!(
            descendants::<gtk4::Image>(forward.upcast_ref())
                .iter()
                .any(|i| i.icon_name().as_deref() == Some(GO_NEXT_ICON)),
            "a forward arrow after the label"
        );
        forward.emit_clicked();
        assert!(pump_until(5000, || on_step(&carousel, 2)), "Font");
        back.emit_clicked();
        assert!(pump_until(5000, || on_step(&carousel, 1)), "back to Theme");
        back.emit_clicked();
        assert!(
            pump_until(5000, || on_step(&carousel, 0)),
            "back to Welcome"
        );
        assert_eq!(chrome(), (false, false, false, false));
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_ready_step_shows_shortcuts_and_closes"]
    fn first_run_ready_step_shows_shortcuts_and_closes() {
        let (app, window, config_dir) = open_app("ready");
        open_setup(&app, &window);
        pick_theme("dracula");
        let dialog = setup_dialog(&window).expect("the setup");
        to_last_step(&dialog);
        let file = config_dir.join("config.toml");
        assert!(
            !file.exists(),
            "nothing is written before the last step is left"
        );

        let carousel = stepper(&dialog);
        let last = carousel.n_pages() - 1;
        assert!(pump_until(5000, || on_step(&carousel, last)), "Ready");
        let ready = step(&carousel, last);
        let tiles: Vec<&str> = ready_tiles().iter().map(|(_, label, _)| *label).collect();
        assert_eq!(
            tiles,
            [
                "Split right",
                "Split down",
                "New tab",
                "Move focus",
                "Search",
                "Close pane"
            ],
            "Close pane has a default binding"
        );
        for title in &tiles {
            assert!(shows_text(&ready, title), "{title}");
        }
        assert_eq!(
            descendants::<crate::kbd::Kbd>(&ready).len(),
            6,
            "current bindings as keycaps"
        );
        assert!(
            shows_text(&ready, "\u{2190}\u{2192}\u{2191}\u{2193}"),
            "Move focus: the modifiers, then the arrows"
        );
        assert!(
            !shows_text(&ready, "Preferences: main menu"),
            "no Preferences hint"
        );
        assert!(
            descendants::<gtk4::Label>(&ready)
                .iter()
                .any(|l| l.label() == "Settings, themes and shaders are in"),
            "the storage line"
        );
        assert!(open_folder_button(&ready).is_some(), "the Open Folder link");
        assert!(
            descendants::<gtk4::Image>(&ready)
                .iter()
                .any(
                    |i| i.icon_name().as_deref() == Some("tililix-circle-check-symbolic")
                        && i.pixel_size() == 32
                        && i.has_css_class("accent")
                        && !i.has_css_class("success")
                ),
            "the large Tabler circle-check, in the accent colour"
        );
        assert!(
            button_with_tooltip(&dialog, "Back").is_visible(),
            "the way back stays"
        );
        assert!(
            descendants::<adw::HeaderBar>(dialog.upcast_ref())[0].shows_end_title_buttons(),
            "the last step has the close button"
        );
        // Escape or ✕ on the last step: Done, as Start Using Tililix.
        assert!(!dialog.close(), "a close attempt");
        wait_for("the setup to close", || setup_dialog(&window).is_none());
        assert!(setup_dialog(&window).is_none(), "closed without asking");
        let expected = Profile {
            color_scheme: "dracula".into(),
            ..crate::application::new_profile()
        };
        assert_eq!(
            std::fs::read_to_string(&file).expect("written"),
            first_run_toml(PROFILE_NAME, &expected, &FirstRunLook::default())
        );
        assert_eq!(app.config().profiles.get(PROFILE_NAME), Some(&expected));
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_back_and_forth_writes_once_at_the_end"]
    fn first_run_back_and_forth_writes_once_at_the_end() {
        let (app, window, config_dir) = open_app("once");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let file = config_dir.join("config.toml");
        let carousel = stepper(&dialog);
        let last = carousel.n_pages() - 1;
        to_last_step(&dialog);
        assert!(
            pump_until(5000, || on_step(&carousel, last)),
            "the last step"
        );
        button_with_tooltip(&dialog, "Back").emit_clicked();
        assert!(pump_until(5000, || on_step(&carousel, last - 1)), "back");
        assert!(!file.exists(), "going back writes nothing");
        forward_button(&dialog).emit_clicked();
        assert!(
            pump_until(5000, || on_step(&carousel, last)),
            "forward again"
        );
        assert!(!file.exists(), "arriving writes nothing");
        let ready = step(&carousel, last);
        button_labelled(&ready, "Start Using Tililix").emit_clicked();
        wait_for("the setup to close", || setup_dialog(&window).is_none());
        let text = std::fs::read_to_string(&file).expect("written at the end");
        // A second write would come after the config write's 500 ms delay.
        wait_no_write();
        assert_eq!(
            std::fs::read_to_string(&file).expect("the file"),
            text,
            "written once"
        );
    }

    #[test]
    fn the_dark_side_opens_on_tililix_and_the_light_side_lists_light_themes() {
        let library = ThemeLibrary::from_schemes([
            scheme("gamma", "Gamma"),
            scheme("nord", "Nord"),
            scheme("alpha", "Alpha"),
            scheme("dracula", "Dracula"),
        ]);
        let slugs =
            |list: Vec<&ColorScheme>| list.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(
            slugs(dark_themes(&library)),
            ["tililix", "dracula", "nord"],
            "the default first, compiled-in"
        );
        let full = ThemeLibrary::from_schemes(
            tililix_core::color_scheme::bundled_color_schemes()
                .values()
                .cloned(),
        );
        let dark = dark_themes(&full);
        assert_eq!(dark.len(), THEME_CARDS);
        assert!(dark.iter().all(|s| is_dark(s)), "only dark themes");
        assert_eq!(
            slugs(light_themes(&full)),
            LIGHT_THEMES,
            "every light theme ships"
        );
        assert!(light_themes(&full).iter().all(|s| !is_dark(s)));
    }

    /// The cards of the Theme step's side on screen.
    fn shown_cards(dialog: &adw::Dialog) -> Vec<gtk4::ToggleButton> {
        let stack = descendants::<gtk4::Stack>(&step(&stepper(dialog), 1))
            .into_iter()
            .next()
            .expect("the two sides");
        descendants::<gtk4::ToggleButton>(&stack.visible_child().expect("a side"))
    }

    /// The card whose name label reads `title`.
    fn card_titled(dialog: &adw::Dialog, title: &str) -> gtk4::ToggleButton {
        descendants::<gtk4::ToggleButton>(dialog.upcast_ref())
            .into_iter()
            .find(|card| shows_text(card, title))
            .unwrap_or_else(|| panic!("no card {title:?}"))
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_theme_card_recolours_the_pane_and_the_chrome"]
    fn first_run_theme_card_recolours_the_pane_and_the_chrome() {
        let (app, window, config_dir) = open_app("theme-card");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let cards = shown_cards(&dialog);
        assert_eq!(cards.len(), 9, "a 3×3 grid");
        for card in &cards {
            let name = descendants::<gtk4::Label>(card.upcast_ref())
                .into_iter()
                .last()
                .expect("the name");
            assert!(!name.layout().is_ellipsized(), "{} is cut", name.label());
        }
        let heights: Vec<i32> = cards.iter().map(|c| c.height()).collect();
        assert!(
            heights.iter().all(|h| *h == heights[0]),
            "one height: {heights:?}"
        );
        assert!(
            descendants::<gtk4::DrawingArea>(cards[0].upcast_ref())
                .iter()
                .any(|a| a.has_css_class(PALETTE_CLASS)),
            "the palette strip, drawn by the shared swatch code"
        );
        let default = app.themes().get("tililix").map_or_else(
            || {
                tililix_core::color_scheme::default_scheme()
                    .display_name
                    .clone()
            },
            |s| s.display_name.clone(),
        );
        assert!(
            card_titled(&dialog, &default).is_active(),
            "the pane's theme is ticked on arrival"
        );
        assert_eq!(cards.iter().filter(|c| c.is_active()).count(), 1);
        let term = first_terminal(&app);
        let before = background(&term);
        let dark = app
            .themes()
            .get("dracula")
            .expect("shipped")
            .display_name
            .clone();
        card_titled(&dialog, &dark).set_active(true);
        wait_for("the draft to take the theme", || {
            draft_of(&app).color_scheme == "dracula"
        });
        assert_eq!(draft_of(&app).color_scheme, "dracula");
        assert!(
            pump_until(2000, || background(&term) != before),
            "the pane follows"
        );
        assert_eq!(chrome(), adw::ColorScheme::ForceDark);
        wait_no_write();
        assert!(
            !config_dir.join("config.toml").exists(),
            "a draft is never written"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_more_themes_lists_every_theme_as_plain_text"]
    fn first_run_more_themes_lists_every_theme_as_plain_text() {
        let (app, window, _) = open_app("more-themes");
        let mut themes: Vec<ColorScheme> = tililix_core::color_scheme::bundled_color_schemes()
            .values()
            .cloned()
            .collect();
        themes.push(scheme("odd", "<b>Odd</b> & Co"));
        app.set_themes_for_test(ThemeLibrary::from_schemes(themes));
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        descendants::<adw::ActionRow>(&step(&stepper(&dialog), 1))
            .into_iter()
            .find(|r| r.title() == "More themes")
            .expect("the More themes row")
            .emit_by_name::<()>("activated", &[]);
        let nav = descendants::<adw::NavigationView>(dialog.upcast_ref())
            .into_iter()
            .next()
            .expect("nav");
        wait_for("the theme list page", || {
            nav.visible_page().and_then(|p| p.tag()).as_deref() == Some(MORE_THEMES_TAG)
        });
        settle();
        let page = nav.visible_page().expect("a page");
        assert_eq!(page.tag().as_deref(), Some(MORE_THEMES_TAG));
        // Preferences' own theme list: its model lists every theme by display name.
        let list = descendants::<gtk4::ListView>(page.upcast_ref())
            .into_iter()
            .next()
            .expect("the theme list");
        let model = list
            .model()
            .and_downcast::<gtk4::SingleSelection>()
            .expect("a selection")
            .model()
            .and_downcast::<gtk4::StringList>()
            .expect("the names");
        let names: Vec<String> = (0..model.n_items())
            .filter_map(|i| model.string(i).map(|s| s.to_string()))
            .collect();
        let themes = app.themes();
        assert_eq!(
            names,
            crate::preferences::scheme_choices(&themes)
                .into_iter()
                .map(|(_, label)| label)
                .collect::<Vec<_>>(),
            "every theme, in Preferences' order"
        );
        assert!(
            descendants::<gtk4::Label>(page.upcast_ref())
                .iter()
                .all(|l| !l.uses_markup()),
            "display names are plain text"
        );
        let odd = names
            .iter()
            .position(|n| n == "<b>Odd</b> & Co")
            .expect("the odd theme");
        list.emit_by_name::<()>("activate", &[&(odd as u32)]);
        wait_for("the grid again", || {
            nav.visible_page().and_then(|p| p.tag()).as_deref() == Some(STEPS_TAG)
        });
        settle();
        assert_eq!(draft_of(&app).color_scheme, "odd");
        assert_eq!(
            nav.visible_page().and_then(|p| p.tag()).as_deref(),
            Some(STEPS_TAG),
            "back to the grid"
        );
        assert!(
            descendants::<gtk4::ToggleButton>(&step(&stepper(&dialog), 1))
                .iter()
                .filter(|c| c.has_css_class(CARD_CLASS))
                .all(|c| !c.is_active()),
            "no card for it"
        );
    }

    fn button_with_tooltip(root: &impl IsA<gtk4::Widget>, tooltip: &str) -> gtk4::Button {
        descendants::<gtk4::Button>(root.upcast_ref())
            .into_iter()
            .find(|b| b.tooltip_text().as_deref() == Some(tooltip))
            .unwrap_or_else(|| panic!("no button {tooltip:?}"))
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_font_step_builds_the_picker_in"]
    fn first_run_font_step_builds_the_picker_in() {
        let (app, window, _) = open_app("font");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let font = step(&stepper(&dialog), 2);
        let search = descendants::<gtk4::SearchEntry>(&font)
            .into_iter()
            .find(|e| e.placeholder_text().as_deref() == Some("Search fonts"))
            .expect("its search field");
        assert_eq!(
            descendants::<gtk4::ListView>(&font)
                .iter()
                .filter(|l| l.has_css_class("navigation-sidebar"))
                .count(),
            1,
            "its typeface list"
        );
        let titles: Vec<String> = descendants::<adw::ComboRow>(&font)
            .iter()
            .map(|r| r.title().to_string())
            .collect();
        assert_eq!(titles, ["Weight"], "one weight row");
        assert_eq!(
            descendants::<crate::pane_surface::PaneSurface>(&font).len(),
            1,
            "the picker's own preview"
        );
        let settings = descendants::<adw::ComboRow>(&font)[0]
            .parent()
            .expect("in a list");
        assert!(
            descendants::<adw::SpinRow>(&settings).len() == 1,
            "Weight and Size in one boxed list"
        );
        let list = descendants::<gtk4::ScrolledWindow>(&font)
            .into_iter()
            .next()
            .expect("the list's box");
        assert_eq!(
            list.max_content_height(),
            FONT_LIST_HEIGHT,
            "scrolls inside its box"
        );
        assert_eq!(
            draft_of(&app),
            crate::application::new_profile(),
            "opening changes nothing"
        );

        search.set_text("Fira Mono");
        // The draft's own row stays listed beside the match; a click picks the match.
        let list = descendants::<gtk4::ListView>(&font)
            .into_iter()
            .find(|l| l.has_css_class("navigation-sidebar"))
            .expect("the typeface list");
        let selection = list
            .model()
            .and_downcast::<gtk4::SingleSelection>()
            .expect("a single selection");
        wait_for("the search to filter the list", || selection.n_items() == 2);
        assert_eq!(selection.n_items(), 2, "the match and the draft's own row");
        selection.set_selected(1 - selection.selected().min(1));
        assert!(
            pump_until(2000, || draft_of(&app).font_family == "Fira Mono"),
            "the only match is picked, and the pane previews it"
        );
        let size = descendants::<adw::SpinRow>(&font)
            .into_iter()
            .next()
            .expect("the Size row");
        assert!(
            size.has_css_class(crate::preferences::FONT_SIZE_ROW_CLASS),
            "the Size row Preferences shows"
        );
        size.set_value(100.0);
        wait_for("the size to clamp", || draft_of(&app).font_size == 72.0);
        assert_eq!(draft_of(&app).font_size, 72.0, "clamped");
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_shader_rows_wrap_toggle_and_finish_writes_them"]
    fn first_run_shader_rows_wrap_toggle_and_finish_writes_them() {
        // Under the reader's 120-character cap, and longer than one line of the column.
        let long = "A rain of glyphs that falls behind the text, slows near the cursor and settles in puddles";
        let (app, window, config_dir) = open_app("effects");
        let shaders = config_dir.join("shaders");
        std::fs::create_dir_all(&shaders).expect("the shaders folder");
        std::fs::write(shaders.join("Alpha.glsl"), "// Soft glow\n").expect("a shader");
        std::fs::write(shaders.join("beta.glsl"), format!("// <b>{long}</b>\n")).expect("a shader");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let carousel = stepper(&dialog);
        assert_eq!(carousel.n_pages(), 6, "six dots");
        let shaders_page = step(&carousel, 4);
        let whole = format!("<b>{long}</b>");
        assert!(
            pump_until(3000, || shows_text(&shaders_page, &whole)),
            "the whole description, as plain text"
        );
        let label = descendants::<gtk4::Label>(&shaders_page)
            .into_iter()
            .find(|l| l.label() == whole)
            .expect("the description");
        assert!(
            label.wraps() && label.ellipsize() == pango::EllipsizeMode::None,
            "wrapped, never cut"
        );
        let switches = descendants::<gtk4::Switch>(&shaders_page);
        assert_eq!(switches.len(), 2, "one row per file");
        assert!(
            switches.iter().all(|s| !s.is_active()),
            "none on by default"
        );
        let beta = descendants::<adw::ActionRow>(&shaders_page)
            .into_iter()
            .find(|r| r.title() == "beta")
            .expect("beta's row");
        adw::prelude::ActionRowExt::activate(&beta);
        // The switch animates to its new state.
        assert!(
            pump_until(3000, || switches[1].is_active()),
            "activating the row toggles its switch"
        );
        wait_for("the draft to take the shader", || {
            draft_of(&app).custom_shaders == vec![ShaderPath::parse("beta").unwrap()]
        });
        assert_eq!(
            draft_of(&app).custom_shaders,
            vec![ShaderPath::parse("beta").unwrap()]
        );
        finish(&dialog);
        let expected = Profile {
            custom_shaders: vec![ShaderPath::parse("beta").unwrap()],
            ..crate::application::new_profile()
        };
        assert_eq!(
            std::fs::read_to_string(config_dir.join("config.toml")).expect("written"),
            first_run_toml(PROFILE_NAME, &expected, &FirstRunLook::default())
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_no_shaders_skips_the_effects_step"]
    fn first_run_no_shaders_skips_the_effects_step() {
        let (app, window, config_dir) = open_app("no-shaders");
        let shaders = config_dir.join("shaders");
        std::fs::create_dir_all(&shaders).expect("the shaders folder");
        std::fs::write(shaders.join("Alpha.glsl"), "// Soft glow\n").expect("a shader");
        crate::shaders::registry().set_disabled(true);
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        assert_eq!(stepper(&dialog).n_pages(), 5, "five dots");
        assert!(
            !descendants::<gtk4::Image>(dialog.upcast_ref())
                .iter()
                .any(|i| i.icon_name().as_deref() == Some(SHADER_ICON)),
            "no shader rows"
        );
        let carousel = stepper(&dialog);
        button_labelled(&dialog, "Customize quickly").emit_clicked();
        wait_step(&carousel, 1);
        forward_button(&dialog).emit_clicked();
        wait_step(&carousel, 2);
        forward_button(&dialog).emit_clicked();
        wait_step(&carousel, 3);
        assert_eq!(
            label_of(&forward_button(&dialog)).as_deref(),
            Some("Next"),
            "no Finish anywhere: the last step saves"
        );
    }

    /// Skip setup in the header, then Skip in the question it asks.
    fn skip_setup(window: &Window, dialog: &adw::Dialog) {
        header_skip(dialog).emit_clicked();
        wait_for("the question", || {
            window
                .visible_dialog()
                .is_some_and(|d| d.is::<adw::AlertDialog>())
        });
        let alert = window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .expect("Skip setup asks");
        alert.emit_by_name::<()>("response", &[&SKIP]);
        alert.force_close();
        wait_for("the setup to close", || setup_dialog(window).is_none());
        settle();
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_skip_asks_first_and_sits_by_next"]
    fn first_run_skip_asks_first_and_sits_by_next() {
        let (app, window, config_dir) = open_app("skip-asks");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let header = descendants::<adw::HeaderBar>(dialog.upcast_ref())
            .into_iter()
            .next()
            .expect("the header");
        assert!(
            header.has_css_class("flat"),
            "Welcome's header wears the body colour"
        );
        let welcome = step(&stepper(&dialog), 0);
        button_labelled(&welcome, "Skip setup").emit_clicked();
        wait_for("the question", || {
            window
                .visible_dialog()
                .is_some_and(|d| d.is::<adw::AlertDialog>())
        });
        let alert = window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .expect("the link asks first");
        assert_eq!(alert.heading().as_deref(), Some("Skip setup?"));
        alert.emit_by_name::<()>("response", &[&CONTINUE]);
        alert.force_close();
        wait_for("the setup back on top", || setup_dialog(&window).is_some());
        assert!(setup_dialog(&window).is_some() && !config_dir.join("config.toml").exists());

        button_labelled(&dialog, "Customize quickly").emit_clicked();
        wait_step(&stepper(&dialog), 1);
        assert!(
            header.has_css_class("flat"),
            "every step's header wears the body colour"
        );
        let skip = header_skip(&dialog);
        let at = skip
            .compute_point(&header, &gtk4::graphene::Point::new(0.0, 0.0))
            .expect("inside the header");
        assert!(
            at.x() > header.width() as f32 / 2.0,
            "at the end, by Next: {}",
            at.x()
        );
        skip_setup(&window, &dialog);
        assert_eq!(
            std::fs::read_to_string(config_dir.join("config.toml")).expect("written"),
            SKIP_TOML
        );
        assert!(setup_dialog(&window).is_none(), "closed");
    }

    #[test]
    fn every_setup_icon_is_bundled() {
        gio::resources_register_include!("tililix.gresource").expect("resources register");
        for name in [
            BACK_ICON,
            GO_NEXT_ICON,
            SHADER_ICON,
            CHECK_ICON,
            EXTERNAL_LINK_ICON,
            SPLIT_RIGHT_ICON,
            SPLIT_DOWN_ICON,
            NEW_TAB_ICON,
            SWITCH_PANES_ICON,
            SEARCH_ICON,
            CLOSE_PANE_ICON,
        ] {
            let path = format!("/tililix/icons/scalable/actions/{name}.svg");
            gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE)
                .unwrap_or_else(|_| panic!("{name} is not bundled"));
        }
    }

    #[test]
    fn a_sentence_that_names_the_shader_gives_the_row_its_title() {
        assert_eq!(
            shader_title("koi-pond", "Koi pond: a few koi swim in quiet water."),
            (
                "Koi pond".to_owned(),
                "A few koi swim in quiet water.".to_owned()
            )
        );
        assert_eq!(
            shader_title("rain", "Drops fall slowly, then: puddles."),
            (
                "rain".to_owned(),
                "Drops fall slowly, then: puddles.".to_owned()
            ),
            "a clause before the colon does not name it"
        );
        assert_eq!(
            shader_title("glow", "A soft glow."),
            ("glow".to_owned(), "A soft glow.".to_owned())
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_steps_keep_the_side_margins"]
    fn first_run_steps_keep_the_side_margins() {
        let (app, window, config_dir) = open_app("margins");
        let shaders = config_dir.join("shaders");
        std::fs::create_dir_all(&shaders).expect("the shaders folder");
        std::fs::write(
            shaders.join("koi-pond.glsl"),
            "// Koi pond: a few koi swim in quiet water behind the text, under shifting light,\n\
             // and lily pads float along its edges.\n",
        )
        .expect("a shader");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let carousel = stepper(&dialog);
        wait_for("the shader row", || {
            descendants::<gtk4::Label>(&step(&carousel, 4))
                .iter()
                .any(|l| l.label().starts_with("Koi pond"))
        });
        for index in 1..carousel.n_pages() {
            let room = carousel.width() - 2 * SIDE_MARGIN;
            let page = step(&carousel, index);
            let (minimum, ..) = page.measure(gtk4::Orientation::Horizontal, -1);
            // The measure counts the margins: the column and both margins fit the dialog.
            assert!(
                minimum <= carousel.width(),
                "step {index} needs {minimum}, over {}",
                carousel.width()
            );
            assert!(
                page.width() <= room,
                "step {index} is {} wide, over {room}",
                page.width()
            );
            let mut child = page.first_child();
            while let Some(widget) = child {
                if !widget.is_visible() {
                    child = widget.next_sibling();
                    continue;
                }
                let bounds = widget.compute_bounds(&page).expect("inside its step");
                assert!(
                    bounds.x() >= 0.0 && bounds.x() + bounds.width() <= page.width() as f32,
                    "step {index}: a {} runs past the column",
                    widget.type_().name()
                );
                child = widget.next_sibling();
            }
        }
    }

    /// Applies the app's scheme the way startup and every colour change do, from a default
    /// profile using `theme` (`None`: the shipped one), then opens the setup's theme step.
    fn open_theme_step(app: &Application, window: &Window, theme: Option<String>) -> gtk4::Widget {
        let mut config = app.config();
        if let Some(name) = theme {
            let default = config.default_profile.clone();
            config.profiles.entry(default).or_default().color_scheme = name;
        }
        app.apply_color_changes(&config);
        settle();
        assert_eq!(
            adw::StyleManager::default().is_dark(),
            chrome() == adw::ColorScheme::ForceDark,
            "every reader sees the forced scheme"
        );
        open_setup(app, window);
        let dialog = setup_dialog(window).expect("the setup");
        step(&stepper(&dialog), 1)
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_theme_opens_on_dark_for_a_dark_default_theme"]
    fn first_run_theme_opens_on_dark_for_a_dark_default_theme() {
        let (app, window, _) = open_app("sides-dark");
        let page = open_theme_step(&app, &window, Some("dracula".into()));
        assert!(adw::StyleManager::default().is_dark(), "the app is dark");
        let dark = descendants::<gtk4::ToggleButton>(&page)
            .into_iter()
            .find(|b| b.label().as_deref() == Some("Dark"))
            .expect("a Dark side");
        assert!(dark.is_active(), "opens on Dark whatever the desktop is");
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_draft_theme_follows_the_desktop"]
    fn first_run_draft_theme_follows_the_desktop() {
        let (app, window, _) = open_app("draft-desktop");
        let expected = tililix_core::default_scheme_for(adw::StyleManager::default().is_dark());
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        assert_eq!(draft_of(&app).color_scheme, expected);
        let display = tililix_core::color_scheme::bundled_color_schemes()[expected]
            .display_name
            .clone();
        assert!(
            card_titled(&dialog, &display).is_active(),
            "the desktop's theme is ticked on arrival"
        );
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_theme_sides_follow_the_desktop_style"]
    fn first_run_theme_sides_follow_the_desktop_style() {
        let (app, window, _) = open_app("sides");
        let light_theme = light_themes(&app.themes())[0].name.clone();
        let page = open_theme_step(&app, &window, Some(light_theme));
        let dialog = setup_dialog(&window).expect("the setup");
        let side = |label: &str| {
            descendants::<gtk4::ToggleButton>(&page)
                .into_iter()
                .find(|b| b.label().as_deref() == Some(label))
                .unwrap_or_else(|| panic!("no {label} side"))
        };
        assert!(
            side("Light").is_active(),
            "a light default theme opens on Light"
        );
        let names = |cards: Vec<gtk4::ToggleButton>| {
            cards
                .iter()
                .flat_map(|c| descendants::<gtk4::Label>(c.upcast_ref()))
                .map(|l| l.label().to_string())
                .collect::<Vec<_>>()
        };
        let themes = app.themes();
        let light: Vec<String> = light_themes(&themes)
            .iter()
            .map(|s| s.display_name.clone())
            .collect();
        assert_eq!(names(shown_cards(&dialog)), light, "only light themes");
        let dark: Vec<String> = dark_themes(&themes)
            .iter()
            .map(|s| s.display_name.clone())
            .collect();
        side("Dark").set_active(true);
        wait_for("the dark cards", || names(shown_cards(&dialog)) == dark);
        assert_eq!(names(shown_cards(&dialog)), dark);
    }

    #[test]
    #[ignore = "needs a display; run via scripts/gtk-test.sh first_run_look_step_edits_live_and_finish_writes_it"]
    fn first_run_look_step_edits_live_and_finish_writes_it() {
        let (app, window, config_dir) = open_app("look");
        open_setup(&app, &window);
        let dialog = setup_dialog(&window).expect("the setup");
        let look = step(&stepper(&dialog), 3);
        assert!(shows_text(&look, "Look & Notifications"));
        let titles: Vec<String> = descendants::<adw::PreferencesRow>(&look)
            .iter()
            .map(|r| r.title().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        assert_eq!(
            titles,
            [
                "Background Opacity",
                "Accent Colour",
                "Bell Sound",
                "Flash Header",
                "Notification Sound"
            ],
            "Preferences' own rows, around the accent chips"
        );
        let scale = descendants::<gtk4::Scale>(&look)[0].clone();
        assert_eq!(scale.value(), 0.9, "the 90 % default");
        assert_eq!(
            (scale.adjustment().step_increment(), scale.round_digits()),
            (0.01, 2),
            "whole percents, so every stored value is reachable"
        );
        crate::preferences::percent_scale::user_drag(&scale, 0.37);
        wait_for("the opacity to go live", || {
            app.config().appearance.background_opacity == 0.37
        });
        assert_eq!(app.config().appearance.background_opacity, 0.37, "live");
        crate::preferences::percent_scale::user_drag(&scale, 0.8);
        wait_for("the opacity to go live again", || {
            app.config().appearance.background_opacity == 0.8
        });
        assert_eq!(app.config().appearance.background_opacity, 0.8, "live");
        let chips: Vec<gtk4::ToggleButton> = descendants::<gtk4::ToggleButton>(&look)
            .into_iter()
            .filter(|c| c.has_css_class(crate::preferences::ACCENT_CHIP_CLASS))
            .collect();
        assert_eq!(chips.len(), 14, "Auto, the twelve ANSI colours and System");
        assert_eq!(
            descendants::<gtk4::DrawingArea>(chips[0].upcast_ref()).len(),
            1,
            "Auto shows the colour it resolves to"
        );
        assert!(chips[0].is_active(), "Auto to begin with");
        chips
            .iter()
            .find(|c| c.tooltip_text().as_deref() == Some("Red"))
            .expect("the red chip")
            .set_active(true);
        wait_for("the accent to go live", || {
            app.config().notifications.accent_color == AccentColor::Red
        });
        assert_eq!(
            app.config().notifications.accent_color,
            AccentColor::Red,
            "live"
        );
        let flash = descendants::<adw::SwitchRow>(&look)[0].clone();
        flash.set_active(!flash.is_active());
        settle();

        finish(&dialog);
        let mut expected = crate::application::new_profile();
        expected.notifications.bell.flash = !expected.notifications.bell.flash;
        let written_look = FirstRunLook {
            background_opacity: 0.8,
            accent_color: AccentColor::Red,
        };
        assert_eq!(
            std::fs::read_to_string(config_dir.join("config.toml")).expect("written"),
            first_run_toml(PROFILE_NAME, &expected, &written_look)
        );
    }
}
