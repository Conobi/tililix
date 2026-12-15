//! Kani harnesses for the legacy key encoder. Compiled only under `cfg(kani)` (included by
//! `input/legacy/mod.rs`); run with `cargo kani -p tililix-engine --harness <name>` once
//! Kani is installed (`cargo install --locked kani-verifier && cargo kani setup`). Their
//! bounded twins run under `cargo test`: the builder tests in `bytes.rs` and the
//! adversarial suite in `tests/input_legacy_adversarial.rs`.

use super::bytes::{mods_param, KeyBytes};
use super::{encode_key, Key, KeyEvent, KeyModes};
use crate::input::{KeyText, KittyFlags, Mods};

/// Every legacy builder, for any parameter and scalar, never fails and stays small.
#[kani::proof]
fn legacy_builders_are_bounded() {
    let param: u8 = kani::any();
    kani::assume(param >= 2 && param <= 16);
    let scalar: char = kani::any();
    let mods = Mods::from_bits_truncate(kani::any());

    let mut out = KeyBytes::EMPTY;
    assert!(out.modify_other(param, scalar).is_ok());
    assert!(out.len() <= 16);

    let mut out = KeyBytes::EMPTY;
    assert!(out.csi_u(scalar, param).is_ok());
    assert!(out.len() <= 14);

    let mut out = KeyBytes::EMPTY;
    assert!(out.push_pc(b"\x1b[27;", mods, b";127~").is_ok());
    assert!(out.len() <= 12);

    let p = mods_param(mods);
    assert!(p >= 1 && p <= 16);
}

/// Any key, modifiers, mode vector and text of at most four bytes encodes without a panic,
/// never errors and stays within 128 bytes (the legacy path's bound).
#[kani::proof]
#[kani::unwind(6)]
fn legacy_encode_is_total() {
    let bytes: [u8; 4] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 4);
    let Ok(raw) = core::str::from_utf8(&bytes[..len]) else {
        return;
    };
    let Ok(text) = KeyText::new(raw) else {
        return;
    };
    let event = KeyEvent {
        key: kani::any(),
        action: kani::any(),
        mods: Mods::from_bits_truncate(kani::any()),
        consumed_mods: Mods::from_bits_truncate(kani::any()),
        text,
        unshifted: kani::any(),
        composing: kani::any(),
    };
    let modes = KeyModes {
        cursor_keys_application: kani::any(),
        keypad_application: kani::any(),
        backarrow_sends_bs: kani::any(),
        ignore_keypad_with_numlock: kani::any(),
        alt_sends_escape_prefix: kani::any(),
        modify_other_keys_2: kani::any(),
        kitty: KittyFlags::DISABLED,
    };
    let result = encode_key(&event, &modes);
    assert!(result.is_ok());
    if let Ok(out) = result {
        assert!(out.len() <= 128);
    }
}

/// A control scalar as the unshifted character never reaches the output: Alt held, mode
/// 1036 on and no text send nothing, not `ESC` plus a control.
#[kani::proof]
fn control_unshifted_never_reaches_the_output() {
    let code: u32 = kani::any();
    kani::assume(code <= 0x1F || (code >= 0x7F && code <= 0x9F));
    let Some(c) = char::from_u32(code) else {
        return;
    };
    let event = KeyEvent {
        mods: Mods::ALT,
        unshifted: Some(c),
        ..KeyEvent::new(Key::KeyA)
    };
    let result = encode_key(&event, &KeyModes::TERMINAL_DEFAULT);
    assert!(result.is_ok());
    if let Ok(out) = result {
        assert!(out.is_empty());
    }
}
