//! The held-button set and the motion-dedup cell of `MouseState`.

mod input_mouse_support;

use input_mouse_support::{event, gtk, modes, run, unit, BUTTONS};
use tililix_engine::input::mouse::{
    encode_mouse, GridCell, MouseButton as B, MouseFormat as F, MouseKind, MouseState,
    MouseTracking as T,
};

/// Applies one event in a mode that sends nothing, so only the state changes.
fn touch(state: &mut MouseState, kind: MouseKind) {
    let e = event(kind, 5.0, 5.0);
    let out = encode_mouse(&e, modes(T::None, F::Sgr), unit(), state);
    assert!(out.is_empty());
}

#[test]
fn a_new_state_holds_nothing_and_remembers_no_cell() {
    let s = MouseState::default();
    assert!(!s.any_held());
    assert_eq!(s.lowest_held(), None);
    assert_eq!(s.last_cell(), None);
    assert_eq!(s, MouseState::new());
}

#[test]
fn a_press_inserts_and_a_release_removes_whatever_the_tracking_mode() {
    let mut s = MouseState::default();
    touch(&mut s, MouseKind::Press(B::Left));
    assert!(s.is_held(B::Left) && s.any_held());
    touch(&mut s, MouseKind::Release(B::Left));
    assert!(!s.is_held(B::Left) && !s.any_held());
}

#[test]
fn unreportable_buttons_do_not_enter_the_held_set() {
    for b in [B::Unknown, B::Ten, B::Eleven] {
        let mut s = MouseState::default();
        touch(&mut s, MouseKind::Press(b));
        assert!(!s.any_held(), "{b:?}");
        assert!(!s.is_held(b), "{b:?}");
        assert_eq!(s.lowest_held(), None, "{b:?}");
    }
}

#[test]
fn every_reportable_button_can_be_held_and_released() {
    let mut s = MouseState::default();
    for b in BUTTONS.into_iter().filter(|b| b.is_reportable()) {
        touch(&mut s, MouseKind::Press(b));
        assert!(s.is_held(b), "{b:?}");
    }
    for b in BUTTONS {
        touch(&mut s, MouseKind::Release(b));
    }
    assert!(!s.any_held());
}

#[test]
fn lowest_held_follows_the_gdk_order() {
    let mut s = MouseState::default();
    touch(&mut s, MouseKind::Press(B::Right));
    touch(&mut s, MouseKind::Press(B::Nine));
    assert_eq!(s.lowest_held(), Some(B::Right));
    touch(&mut s, MouseKind::Press(B::Middle));
    assert_eq!(s.lowest_held(), Some(B::Middle));
    touch(&mut s, MouseKind::Press(B::Left));
    assert_eq!(s.lowest_held(), Some(B::Left));
    touch(&mut s, MouseKind::Release(B::Left));
    assert_eq!(s.lowest_held(), Some(B::Middle));
}

#[test]
fn forget_removes_a_button_without_reporting() {
    let mut s = MouseState::default();
    touch(&mut s, MouseKind::Press(B::Left));
    touch(&mut s, MouseKind::Press(B::Right));
    s.forget(B::Left);
    assert!(!s.is_held(B::Left) && s.is_held(B::Right));
    s.forget(B::Left);
    s.forget(B::Ten);
    assert!(
        s.any_held(),
        "forgetting an absent or unreportable button changes nothing"
    );
}

#[test]
fn a_press_while_another_button_is_held_keeps_the_held_state() {
    let mut s = MouseState::default();
    touch(&mut s, MouseKind::Press(B::Left));
    touch(&mut s, MouseKind::Press(B::Right));
    touch(&mut s, MouseKind::Release(B::Left));
    assert!(s.any_held(), "releasing one of two keeps it true");
    touch(&mut s, MouseKind::Release(B::Right));
    assert!(!s.any_held());
}

#[test]
fn a_wheel_pair_leaves_the_held_set_unchanged() {
    let mut s = MouseState::default();
    touch(&mut s, MouseKind::Press(B::Left));
    let before = s;
    touch(&mut s, MouseKind::Press(B::Four));
    assert!(s.is_held(B::Four));
    touch(&mut s, MouseKind::Release(B::Four));
    assert_eq!(s, before);
}

#[test]
fn reset_clears_the_dedup_cell_but_not_the_held_set() {
    let mut s = MouseState::default();
    let any = modes(T::Any, F::Sgr);
    run(
        &event(MouseKind::Press(B::Left), 12.0, 20.0),
        any,
        gtk(),
        &mut s,
    );
    assert_eq!(s.last_cell(), Some(GridCell { x: 1, y: 1 }));
    s.reset();
    assert_eq!(s.last_cell(), None);
    assert!(s.is_held(B::Left));
}

#[test]
fn a_release_removes_its_button_even_when_the_tracking_mode_sends_nothing() {
    let mut s = MouseState::default();
    run(
        &event(MouseKind::Press(B::Middle), 1.0, 1.0),
        modes(T::Normal, F::Sgr),
        unit(),
        &mut s,
    );
    run(
        &event(MouseKind::Release(B::Middle), 1.0, 1.0),
        modes(T::None, F::Sgr),
        unit(),
        &mut s,
    );
    assert!(!s.any_held());
}
