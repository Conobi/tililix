//! Hard guard for tests that need a real X display.
//!
//! Every display-gated test used to call `gtk4::init().expect("run under
//! xvfb-run")`. That string was a hint, not a rule: the test inherited
//! whatever `DISPLAY` the shell had, so a bare `cargo test -- --ignored ...`
//! on a developer machine opened real windows on the live desktop session.
//!
//! The rule now lives here. A display test may only initialise GTK when the
//! wrapper script has vouched for the display by exporting an opt-in variable
//! that nothing else sets. Anything else panics with the command to run
//! instead, so the failure mode is a readable message rather than a screenful
//! of windows.

/// Environment variable the wrapper scripts export to vouch for the display.
///
/// Deliberately set in exactly two places (`scripts/gtk-test.sh` and
/// `scripts/ui-test.sh`), both of which create a private Xvfb display first.
pub(crate) const OPT_IN_VAR: &str = "TILILIX_TEST_DISPLAY";

/// The command a developer or agent must use instead of a bare `cargo test`.
const WRAPPER: &str = "scripts/gtk-test.sh [test-name]";

/// Display numbers below this are assumed to be a live login session.
///
/// `xvfb-run -a` and this project's wrapper allocate from the high end, so a
/// single-digit display is almost certainly a human's screen.
const FIRST_HEADLESS_DISPLAY: u32 = 10;

/// Reports whether `display` looks like a developer's live session display.
///
/// Accepts the usual `:0`, `:0.0` and `unix:0` spellings; anything it cannot
/// parse is treated as not-a-session display, since the refusal message is
/// only made *stronger* by a true answer and no decision hinges on it.
fn is_session_display(display: &str) -> bool {
    let Some((_, tail)) = display.rsplit_once(':') else {
        return false;
    };
    let number = tail.split('.').next().unwrap_or(tail);
    number
        .parse::<u32>()
        .is_ok_and(|n| n < FIRST_HEADLESS_DISPLAY)
}

/// Returns the reason a display test must refuse to run, or `None` to proceed.
///
/// Pure so its truth table can be unit-tested without a display server:
/// [`refuse_unvouched_display`] is the only caller and simply panics with
/// whatever this returns.
///
/// * `opt_in` — value of [`OPT_IN_VAR`], `None` (or empty) when unset.
/// * `display` — value of `DISPLAY`, `None` (or empty) when unset.
///
/// Refuses when the opt-in is missing (the common accident: a bare
/// `cargo test -- --ignored`), and also when the opt-in is present but no
/// display exists, which would otherwise surface as an opaque GTK error.
pub(crate) fn test_display_refusal_reason(
    opt_in: Option<&str>,
    display: Option<&str>,
) -> Option<String> {
    let opt_in = opt_in.filter(|value| !value.is_empty());
    let display = display.filter(|value| !value.is_empty());

    match (opt_in, display) {
        (Some(_), Some(_)) => None,
        (Some(_), None) => Some(format!(
            "display test refused: DISPLAY is unset even though {OPT_IN_VAR} is set; \
             the wrapper must provide a private Xvfb display. \
             Run it through the wrapper instead: {WRAPPER}"
        )),
        (None, Some(display)) if is_session_display(display) => Some(format!(
            "display test refused: {OPT_IN_VAR} is not set. Running this test bare would \
             open real windows on DISPLAY={display}, which is your live desktop session. \
             Run it through the wrapper instead: {WRAPPER}"
        )),
        (None, Some(display)) => Some(format!(
            "display test refused: {OPT_IN_VAR} is not set. Running this test bare would \
             open real windows on DISPLAY={display}. \
             Run it through the wrapper instead: {WRAPPER}"
        )),
        (None, None) => Some(format!(
            "display test refused: {OPT_IN_VAR} is not set and there is no DISPLAY. \
             Run it through the wrapper instead: {WRAPPER}"
        )),
    }
}

/// Initialises GTK for a display-gated test, or panics with how to run it.
///
/// Call this in place of `gtk4::init()` in every `#[ignore]`d test that needs
/// a display. Under the wrapper the behaviour is identical to the old call;
/// outside it, the test refuses instead of taking over the developer's screen.
/// It also creates the app-wide GL context once: terminals render through it,
/// and tests build them without running `Application::startup`.
///
/// # Panics
///
/// When [`test_display_refusal_reason`] rejects the environment, when GTK
/// itself fails to initialise on the display the wrapper provided, or when
/// that display offers no GL 3.3 / GLES 3.0.
///
/// Under `--wm openbox` a window manager runs, and only the `x11_*` tests are written for it.
pub(crate) fn init_test_display() {
    init_test_display_without_gl();
    if crate::gl_context::app_gl().is_none() {
        let display = gdk4::Display::default().expect("the wrapper's display");
        crate::gl_context::init(&display).expect("GL on the wrapper's private display");
    }
}

/// [`init_test_display`] without the GL context: for tests that install their
/// own GL loader or run with GL disabled, which must find no `AppGl` stored.
///
/// # Panics
///
/// When [`test_display_refusal_reason`] rejects the environment, or when GTK
/// fails to initialise on the display the wrapper provided.
pub(crate) fn init_test_display_without_gl() {
    refuse_unvouched_display();
    gtk4::init().expect("GTK failed to initialise on the wrapper's private display");
}

/// Panics with [`test_display_refusal_reason`]'s message unless a wrapper
/// vouched for `DISPLAY`. Anything that touches the X server (GTK, xdotool,
/// xmodmap) calls it first.
fn refuse_unvouched_display() {
    let opt_in = std::env::var(OPT_IN_VAR).ok();
    let display = std::env::var("DISPLAY").ok();
    if let Some(reason) = test_display_refusal_reason(opt_in.as_deref(), display.as_deref()) {
        panic!("{reason}");
    }
}

/// `fonts.conf` of the bundled test fonts (Fira Code, Fira Mono, Cascadia
/// Code, a Noto Color Emoji subset), as an absolute path.
pub(crate) fn test_fonts_conf() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tililix-render/tests/fonts/fonts.conf")
}

/// [`init_test_display`] with Fontconfig limited to the bundled test fonts, so
/// glyphs and feature tags are the same on every machine. Must run before
/// anything in the process touches Fontconfig.
pub(crate) fn init_test_display_with_test_fonts() {
    // `TILILIX_TEST_FONTCONF` points a fit measurement at another fonts.conf (a user's own
    // fonts, read-only, with a cache elsewhere); tests that compare pixels never set it.
    let conf = std::env::var_os("TILILIX_TEST_FONTCONF")
        .map_or_else(test_fonts_conf, std::path::PathBuf::from);
    assert!(conf.is_file(), "missing {}", conf.display());
    std::env::set_var("FONTCONFIG_FILE", &conf);
    init_test_display();
}

/// Sends real X input to the test display through XTEST. GTK4 drops
/// `XSendEvent` events, so xdotool's `--window` is never used.
#[cfg(test)]
pub(crate) fn xdotool(args: &[&str]) {
    refuse_unvouched_display();
    let status = std::process::Command::new("xdotool")
        .args(args)
        .status()
        .expect("xdotool runs");
    assert!(status.success(), "xdotool {args:?} failed");
}

/// Moves the pointer over `widget`'s centre. Plain Xvfb runs no window manager:
/// the keyboard follows the pointer (PointerRoot) and toplevels sit at the
/// root origin. A widget in a popover is offset by the popup's position in
/// its toplevel.
#[cfg(test)]
pub(crate) fn point_at(widget: &impl gtk4::prelude::IsA<gtk4::Widget>) {
    use gtk4::prelude::*;
    point_at_xy(
        widget,
        f64::from(widget.width()) / 2.0,
        f64::from(widget.height()) / 2.0,
    );
}

/// Moves the pointer over point (`x`, `y`) of `widget`, as [`point_at`] does
/// for its centre.
#[cfg(test)]
pub(crate) fn point_at_xy(widget: &impl gtk4::prelude::IsA<gtk4::Widget>, x: f64, y: f64) {
    use gtk4::prelude::*;
    let native = widget.native().expect("a native");
    let point = gtk4::graphene::Point::new(x as f32, y as f32);
    let in_native = widget
        .compute_point(&native, &point)
        .expect("the widget is inside its window");
    let (dx, dy) = native.surface_transform();
    let (px, py) = native
        .surface()
        .and_downcast::<gdk4::Popup>()
        .map_or((0, 0), |popup| (popup.position_x(), popup.position_y()));
    let x = (f64::from(in_native.x()) + dx).round() as i32 + px;
    let y = (f64::from(in_native.y()) + dy).round() as i32 + py;
    xdotool(&["mousemove", &x.to_string(), &y.to_string()]);
}

/// Binds `keysym` to a keycode that has none, unless a keycode already types
/// it, so xdotool sends it through XTEST without remapping a keycode around
/// the press (GTK would read that scratch mapping too late).
///
/// Call it once GTK is connected, then pump: Xvfb resets, keymap included,
/// whenever its last client disconnects, so a binding made before GTK
/// connects is gone by the time it does. GTK picks the change up from XKB's
/// notify. The binding lasts until the test's process exits.
#[cfg(test)]
pub(crate) fn map_spare_keysym(keysym: &str) {
    refuse_unvouched_display();
    let out = std::process::Command::new("xmodmap")
        .arg("-pke")
        .output()
        .expect("xmodmap runs");
    let table = String::from_utf8_lossy(&out.stdout);
    if table.split_whitespace().any(|word| word == keysym) {
        return;
    }
    let spare = table
        .lines()
        .rev()
        .find_map(|line| {
            let (code, syms) = line.split_once('=')?;
            let code = code.trim().strip_prefix("keycode")?.trim();
            syms.trim().is_empty().then(|| code.to_owned())
        })
        .expect("a keycode without keysyms");
    let status = std::process::Command::new("xmodmap")
        .args(["-e", &format!("keycode {spare} = {keysym}")])
        .status()
        .expect("xmodmap runs");
    assert!(status.success(), "xmodmap could not bind {keysym}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_run_on_the_session_display_is_refused() {
        let reason = test_display_refusal_reason(None, Some(":0"))
            .expect("a bare run on the session display must be refused");
        assert!(
            reason.contains("TILILIX_TEST_DISPLAY is not set"),
            "{reason}"
        );
        assert!(reason.contains("live desktop session"), "{reason}");
        assert!(reason.contains("scripts/gtk-test.sh"), "{reason}");
    }

    #[test]
    fn a_bare_run_is_refused_on_any_display() {
        for display in [":0", ":0.0", "unix:0", ":9", ":99", "localhost:10.0"] {
            let reason = test_display_refusal_reason(None, Some(display));
            assert!(reason.is_some(), "must refuse without opt-in on {display}");
        }
    }

    #[test]
    fn an_empty_opt_in_does_not_count_as_opting_in() {
        assert!(test_display_refusal_reason(Some(""), Some(":99")).is_some());
    }

    #[test]
    fn a_missing_display_is_refused_either_way() {
        assert!(test_display_refusal_reason(None, None).is_some());
        assert!(test_display_refusal_reason(Some("1"), None).is_some());
        assert!(test_display_refusal_reason(Some("1"), Some("")).is_some());
    }

    #[test]
    fn the_wrapper_environment_is_allowed() {
        assert_eq!(test_display_refusal_reason(Some("1"), Some(":99")), None);
        assert_eq!(test_display_refusal_reason(Some("1"), Some(":0")), None);
    }

    #[test]
    fn session_displays_are_recognised() {
        assert!(is_session_display(":0"));
        assert!(is_session_display(":0.0"));
        assert!(is_session_display("unix:1"));
        assert!(!is_session_display(":99"));
        assert!(!is_session_display(":10.0"));
        assert!(!is_session_display("nonsense"));
    }

    /// The bundled fonts live in tililix-render; the path must resolve from
    /// this crate whatever directory cargo runs the test from.
    #[test]
    fn the_bundled_test_fonts_are_reachable() {
        let conf = test_fonts_conf();
        assert!(conf.is_absolute(), "{}", conf.display());
        assert!(conf.is_file(), "missing {}", conf.display());
    }
}
