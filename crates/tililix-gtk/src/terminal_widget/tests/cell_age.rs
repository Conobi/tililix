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
use super::visibility_tests::{focused_pane, pump, seeded_app, terminal};
use super::{presenter_counters, pump_for, pump_until};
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

/// An unfocused pane under "When focused" with `cell-age 0.5` steps on the slow tick after
/// new output. It stops once the births are older than 0.5 s (plus one final frame), then
/// draws nothing and keeps no timer. `TILILIX_IDLE_COUNT_SECS` (default 3) sets how long the
/// idle count runs.
#[test]
#[ignore = "needs a display; run alone via scripts/gtk-test.sh an_unfocused_pane_with_an_age_shader_stops_drawing_once_ages_settle"]
fn an_unfocused_pane_with_an_age_shader_stops_drawing_once_ages_settle() {
    let (_app, _window, _a, b) = two_shader_panes_on(probe_config(
        "settle",
        "cell-age 0.5",
        ShaderAnimation::Focused,
    ));
    assert_eq!(
        b.imp().animation_state(),
        (false, false),
        "still before any output"
    );
    b.send_bytes(b"settle me\n");
    assert!(
        pump_until(Duration::from_secs(2), || b
            .imp()
            .settle_state()
            .0
            .is_some()),
        "the echo's births armed a deadline"
    );
    assert!(
        pump_until(Duration::from_secs(1), || b.imp().animation_state()
            == (false, true)),
        "settling steps it on the slow tick"
    );
    assert!(
        pump_until(Duration::from_secs(3), || b.imp().settle_state()
            == (None, false)
            && b.imp().animation_state() == (false, false)),
        "the births settled"
    );
    // The final frame.
    pump_for(Duration::from_millis(200));
    let surface = surface(&b);
    let before = presenter_counters(&surface).renders;
    let idle: u64 = std::env::var("TILILIX_IDLE_COUNT_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(3);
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
    // 1.5 s: room for a slow software-rendered frame before the slow tick starts.
    let (_app, _window, _a, b) = two_shader_panes_on(probe_config(
        "rearm",
        "cell-age 1.5",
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
        pump_until(Duration::from_secs(2), || b.imp().settle_state().1),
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
        pump_until(Duration::from_secs(2), || b.imp().settle_state().1),
        "the final frame's births re-armed the timer"
    );
    let second = b.imp().settle_state().0.expect("a new deadline");
    assert!(second > first, "{second} after {first}");
    assert!(
        pump_until(Duration::from_secs(1), || b.imp().animation_state()
            == (false, true)),
        "settling again"
    );
    assert!(
        pump_until(Duration::from_secs(4), || b.imp().settle_state()
            == (None, false)),
        "and it settles"
    );
}

/// The tab's pane, shaded and focused, with the pointer over it so it gets the keys.
fn focused_probe_pane(app: &Application, tid: TabId) -> TerminalWidget {
    let term = pane(app, tid, focused(app, tid));
    term.grab_focus();
    pump_for(Duration::from_millis(100));
    assert!(term.has_focus(), "precondition: the pane has the keys");
    assert!(until_shaded(&term), "the probe linked");
    point_at(&term);
    pump_for(Duration::from_millis(100));
    term
}

/// Pumps until the pane presented a birth of `cause` (3 s cap); every cause presented
/// meanwhile.
fn births_until(term: &TerminalWidget, cause: CellCause) -> CauseSet {
    let mut seen = CauseSet::default();
    pump_until(Duration::from_secs(3), || {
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
        pump_for(Duration::from_millis(50));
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
                pump_until(Duration::from_secs(2), || window.visible_dialog().is_some()),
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
    pump(100);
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
        pump_until(Duration::from_secs(2), || b.imp().settle_state().1),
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
        pump_until(Duration::from_secs(3), || b.imp().settle_state()
            == (None, false)
            && drawn_at() >= Some(deadline)),
        "the last frame, at {:?}, stopped short of the deadline {deadline}",
        drawn_at()
    );
}
