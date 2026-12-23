//! Cell-age display tests: settle pacing of unfocused panes, typed and pasted births, and
//! viewport moves. Run each alone via `scripts/gtk-test.sh <name>`.

use std::path::PathBuf;
use std::time::Duration;

use glib::subclass::prelude::ObjectSubclassIsExt;
use tililix_core::bench::LockSite;
use tililix_core::ShaderAnimation;

use super::shader_tests::{
    focused, pane, shader_app, shader_config_with_paths, surface, two_shader_panes_on, until_shaded,
};
use super::visibility_tests::{focused_pane, seeded_app, split, terminal};
use super::{await_frame, drain_idle, presenter_counters, pump_for, pump_until, wait_for, WAIT};
use crate::application::Application;
use crate::terminal_widget::TerminalWidget;
use crate::test_display::{point_at, xdotool};
use gtk4::prelude::*;
use tililix_core::TabId;
use tililix_render::types::{CauseSet, CellCause};

/// A Tililix shader that reads cell ages and declares `#pragma tililix {pragma}`, written to
/// a scratch folder of `test`'s own.
fn age_probe(test: &str, pragma: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tililix-age-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let path = dir.join("age_probe.glsl");
    let text = format!(
        "#pragma tililix\n#pragma tililix {pragma}\n\
         vec4 front(vec2 fragCoord, vec4 picture) {{\n    \
         float age = tililixCellAge(tililixCellAt(fragCoord));\n    \
         return age >= 0.0 && age < 0.25 ? picture * 0.98 : picture;\n}}\n"
    );
    std::fs::write(&path, text).expect("the probe");
    path
}

/// Profile "fx" running an age probe that declares `pragma`, under `animation`.
fn probe_config(test: &str, pragma: &str, animation: ShaderAnimation) -> tililix_core::Config {
    shader_config_with_paths("fx", &[age_probe(test, pragma)], animation)
}

/// An unfocused pane under "When focused" with `cell-age 2` steps on the slow tick after
/// new output. It stops once the births are older than 2 s (plus one final frame), then
/// draws nothing and keeps no timer. `TILILIX_IDLE_COUNT_SECS` (default 3) sets how long the
/// idle count runs.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh an_unfocused_pane_with_an_age_shader_stops_drawing_once_ages_settle"]
fn an_unfocused_pane_with_an_age_shader_stops_drawing_once_ages_settle() {
    let (_app, _window, _a, b) = two_shader_panes_on(probe_config(
        "settle",
        "cell-age 2",
        ShaderAnimation::Focused,
    ));
    assert_eq!(
        b.imp().animation_state(),
        (false, false),
        "still before any output"
    );
    b.send_bytes(b"settle me\n");
    assert!(
        pump_until(WAIT, || b.imp().settle_state().0.is_some()),
        "the echo's births armed a deadline"
    );
    // Sampled on every loop turn: the stepping state only lasts while the births settle.
    let mut stepped = false;
    assert!(
        pump_until(WAIT, || {
            stepped |= b.imp().animation_state() == (false, true);
            b.imp().settle_state() == (None, false) && b.imp().animation_state() == (false, false)
        }),
        "the births settled"
    );
    assert!(stepped, "settling steps it on the slow tick");
    // The final frame.
    await_frame(&b);
    let surface = surface(&b);
    let before = presenter_counters(&surface).renders;
    let idle: u64 = std::env::var("TILILIX_IDLE_COUNT_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(3);
    // A time wait: the claim is that nothing draws over `idle` seconds.
    pump_for(Duration::from_secs(idle));
    assert_eq!(
        presenter_counters(&surface).renders,
        before,
        "a settled pane drew within {idle} s"
    );
    assert_eq!(b.imp().settle_state(), (None, false), "no timer left");
}

/// The final frame is ordinary: text that only it shows is born there and arms a new, later
/// deadline, which then settles too.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_final_settle_frame_with_new_births_re_arms_the_deadline"]
fn a_final_settle_frame_with_new_births_re_arms_the_deadline() {
    // 3 s: room for a slow software-rendered frame on a loaded machine before the slow tick
    // starts.
    let (_app, _window, _a, b) = two_shader_panes_on(probe_config(
        "rearm",
        "cell-age 3",
        ShaderAnimation::Focused,
    ));
    let feed = |bytes: &[u8]| {
        b.imp()
            .with_terminal(LockSite::Other, |t| t.feed(bytes))
            .expect("the terminal");
    };
    feed(b"first\r\n");
    b.wake_shader_frame();
    assert!(
        pump_until(WAIT, || b.imp().settle_state().1),
        "the first births armed the timer"
    );
    let first = b.imp().settle_state().0.expect("a deadline");
    // Fed without asking for a draw: only the final frame shows it.
    feed(b"second\r\n");
    b.imp().settle_reached();
    assert_eq!(
        b.imp().settle_state(),
        (None, false),
        "the deadline ended settling"
    );
    assert!(
        pump_until(WAIT, || b.imp().settle_state().1),
        "the final frame's births re-armed the timer"
    );
    let second = b.imp().settle_state().0.expect("a new deadline");
    assert!(second > first, "{second} after {first}");
    let mut stepped = false;
    assert!(
        pump_until(WAIT, || {
            stepped |= b.imp().animation_state() == (false, true);
            b.imp().settle_state() == (None, false)
        }),
        "and it settles"
    );
    assert!(stepped, "settling again");
}

/// The tab's pane, shaded and focused, with the pointer over it so it gets the keys.
fn focused_probe_pane(app: &Application, tid: TabId) -> TerminalWidget {
    let term = pane(app, tid, focused(app, tid));
    term.grab_focus();
    wait_for("the pane never got the keys", || term.has_focus());
    assert!(until_shaded(&term), "the probe linked");
    point_at(&term);
    wait_for("the pointer never reached the pane", || {
        term.state_flags().contains(gtk4::StateFlags::PRELIGHT)
    });
    term
}

/// Pumps until the pane presented a birth of `cause` (3 s cap); every cause presented
/// meanwhile.
fn births_until(term: &TerminalWidget, cause: CellCause) -> CauseSet {
    let mut seen = CauseSet::default();
    pump_until(WAIT, || {
        seen = seen.union(term.imp().take_births_seen());
        seen.contains(cause)
    });
    seen
}

/// Keys typed into `cat` echo as typed cells, and none of them as pasted.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh keys_typed_into_cat_become_typed_cells"]
fn keys_typed_into_cat_become_typed_cells() {
    std::env::set_var("GTK_IM_MODULE", "simple");
    let (app, tid) = shader_app(probe_config(
        "typed",
        "cell-age 0.5 typed",
        ShaderAnimation::Focused,
    ));
    let term = focused_probe_pane(&app, tid);
    assert_eq!(term.imp().typed_key_for_test(), None, "no key yet");
    term.imp().take_births_seen();
    xdotool(&["type", "--delay", "40", "ls"]);
    let seen = births_until(&term, CellCause::Typed);
    assert!(seen.contains(CellCause::Typed), "typed births: {seen:?}");
    assert!(!seen.contains(CellCause::Pasted), "no paste: {seen:?}");
    assert!(
        term.imp().typed_key_for_test().is_some(),
        "the key instant was recorded"
    );
}

/// Each paste path opens the paste window, so its echo in `cat` is born pasted. The paths
/// are Ctrl+Shift+V, the tab's `terminal.paste` action (the context menu's "Paste"), and a
/// risky paste confirmed in its dialog.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh every_paste_path_marks_its_echo_pasted"]
fn every_paste_path_marks_its_echo_pasted() {
    use libadwaita::prelude::*;
    std::env::set_var("GTK_IM_MODULE", "simple");
    let (app, tid) = shader_app(probe_config(
        "pasted",
        "cell-age 0.5 pasted",
        ShaderAnimation::Focused,
    ));
    let term = focused_probe_pane(&app, tid);
    let tab = app.tab_widget(tid).expect("tab widget");
    let window = term
        .root()
        .and_downcast::<crate::window::Window>()
        .expect("a window");
    let pasted = |text: &str, paste: &dyn Fn()| {
        term.clipboard().set_text(text);
        drain_idle();
        term.imp().take_births_seen();
        paste();
        births_until(&term, CellCause::Pasted).contains(CellCause::Pasted)
    };
    assert!(
        pasted("one", &|| xdotool(&["key", "ctrl+shift+v"])),
        "Ctrl+Shift+V"
    );
    assert!(
        pasted("two", &|| tab
            .activate_action("terminal.paste", None)
            .expect("the tab's paste action")),
        "the tab action"
    );
    assert!(
        pasted("sudo true\n", &|| {
            term.imp().paste_from_clipboard(&term, &term.clipboard());
            assert!(
                pump_until(WAIT, || window.visible_dialog().is_some()),
                "a risky paste asks first"
            );
            let dialog = window
                .visible_dialog()
                .and_downcast::<libadwaita::AlertDialog>()
                .expect("the paste warning");
            dialog.emit_by_name::<()>("response", &[&"paste"]);
            dialog.force_close();
        }),
        "a confirmed risky paste"
    );
}

/// A wheel step that moves the view counts one viewport move, and so does the snap back to
/// the bottom. Output while scrolled up, and a snap at the bottom already, count nothing.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh wheel_scrolling_bumps_the_viewport_move_counter_and_output_does_not"]
fn wheel_scrolling_bumps_the_viewport_move_counter_and_output_does_not() {
    let (app, _wid, tid) = seeded_app();
    let term = terminal(&app, tid, focused_pane(&app, tid));
    let lines: Vec<u8> = (0..200)
        .flat_map(|i| format!("line {i}\r\n").into_bytes())
        .collect();
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(&lines))
        .expect("the terminal");
    let before = term.imp().viewport_moves_for_test();
    assert_eq!(
        term.imp()
            .on_wheel(-1.0, (20.0, 100.0), gdk4::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(
        term.imp().viewport_moves_for_test(),
        before + 1,
        "the wheel moved the view"
    );
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"more output\r\n"))
        .expect("the terminal");
    await_frame(&term);
    assert_eq!(
        term.imp().viewport_moves_for_test(),
        before + 1,
        "output while scrolled up is no move"
    );
    term.imp().on_typing();
    assert_eq!(
        term.imp().viewport_moves_for_test(),
        before + 2,
        "back to the bottom"
    );
    term.imp().on_typing();
    assert_eq!(
        term.imp().viewport_moves_for_test(),
        before + 2,
        "already at the bottom: no move"
    );
}

/// A profile with `scrollback_lines = 0` (no line limit) keeps history: the wheel moves the view.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh a_pane_with_scrollback_zero_scrolls_back_with_the_wheel"]
fn a_pane_with_scrollback_zero_scrolls_back_with_the_wheel() {
    let (app, _wid, tid) = seeded_app();
    let mut config = app.config();
    let profile = config.default_profile.clone();
    config.profiles.entry(profile).or_default().scrollback_lines = 0;
    app.set_config_for_test(config);
    let pane = split(&app, tid, focused_pane(&app, tid));
    let term = terminal(&app, tid, pane);
    let lines: Vec<u8> = (0..200)
        .flat_map(|i| format!("line {i}\r\n").into_bytes())
        .collect();
    term.imp()
        .with_terminal(LockSite::Other, |t| t.feed(&lines))
        .expect("the terminal");
    let before = term.imp().viewport_moves_for_test();
    term.imp()
        .on_wheel(-1.0, (20.0, 100.0), gdk4::ModifierType::empty());
    assert_eq!(
        term.imp().viewport_moves_for_test(),
        before + 1,
        "the wheel moved the view through the history"
    );
}

/// A resize re-wraps the rows a pane shows: its cells moved, nobody wrote them, so no frame
/// presents a birth for them.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh reflow_rewrapped_cells_are_not_born"]
fn reflow_rewrapped_cells_are_not_born() {
    let (app, tid) = shader_app(probe_config(
        "relayout",
        "cell-age 0.5",
        ShaderAnimation::Focused,
    ));
    let term = focused_probe_pane(&app, tid);
    let history: String = (0..60_000)
        .map(|n| format!("history {n:06}: the quick brown fox jumps over the lazy dog\r\n"))
        .collect();
    let imp = term.imp();
    imp.with_terminal(LockSite::Other, |t| t.feed(history.as_bytes()))
        .expect("the terminal");
    await_frame(&term);
    imp.take_births_seen();
    imp.resize_terminal_and_copy(|t| t.resize(24, 40).map(drop))
        .expect("the lock")
        .expect("resize");
    // The engine re-wraps at the resize, in the frame that shows the new size.
    await_frame(&term);
    let seen = imp.take_births_seen();
    assert!(
        !seen.contains(CellCause::Written) && !seen.contains(CellCause::Scrolled),
        "re-wrapped cells were born: {seen:?}"
    );
}

/// A final settle frame drawn before the deadline (a timer firing early, a lagging frame
/// clock) does not end settling: the pane keeps drawing until a frame at or after the
/// deadline shows every effect at its end.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh an_early_final_frame_keeps_the_pane_settling"]
fn an_early_final_frame_keeps_the_pane_settling() {
    let (_app, _window, _a, b) = two_shader_panes_on(probe_config(
        "early",
        "cell-age 0.5",
        ShaderAnimation::Focused,
    ));
    b.imp()
        .with_terminal(LockSite::Other, |t| t.feed(b"early\r\n"))
        .expect("the terminal");
    b.wake_shader_frame();
    assert!(
        pump_until(WAIT, || b.imp().settle_state().1),
        "the births armed the timer"
    );
    let deadline = b.imp().settle_state().0.expect("a deadline");
    // The timer fires long before the deadline: its final frame comes too early.
    b.imp().settle_reached();
    let drawn_at = || {
        b.last_frame_params()
            .and_then(|params| params.shader)
            .map(|shader| shader.now_us)
    };
    assert!(
        pump_until(WAIT, || b.imp().settle_state() == (None, false)
            && drawn_at() >= Some(deadline)),
        "the last frame, at {:?}, stopped short of the deadline {deadline}",
        drawn_at()
    );
}
