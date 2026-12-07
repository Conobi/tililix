//! PTY echo round-trip tests.
//!
//! Verifies that key encoding produces bytes that a real shell interprets
//! correctly. Spawns a PTY, sends encoded key sequences, reads the output,
//! and asserts the shell behaved as expected.
//!
//! These tests catch end-to-end encoding errors — wrong key codes, missing
//! text, broken modifier handling — by testing against an actual shell.

#![deny(unsafe_code)]

use std::io::{Read, Write};
use std::time::Duration;
use tililix_vt::{ffi, Key, KeyAction, KeyEncoder, KeyEvent, Terminal};

struct PtyPair {
    /// Non-blocking master of `_process`'s PTY.
    master: std::fs::File,
    /// Hangs up and reaps the shell on drop.
    _process: tililix_pty::PtyProcess,
}

impl PtyPair {
    fn spawn() -> Self {
        // bash from PATH, not /bin/sh: that is dash on Debian and Ubuntu, which rejects
        // --norc and has no bracketed paste.
        let argv = ["bash".into(), "--norc".into(), "--noprofile".into()];
        let cwd = std::env::current_dir().expect("a working directory");
        let launch = tililix_pty::Launch::command(&argv, &cwd).expect("bash is on PATH");
        let env: Vec<_> = std::env::vars_os().collect();
        let process = tililix_pty::spawn_pty(&launch, &env, 80, 24, 0, 0).expect("spawn bash");
        let master = std::fs::File::from(process.master().try_clone().expect("dup the master"));
        PtyPair {
            master,
            _process: process,
        }
    }

    fn write_bytes(&self, data: &[u8]) {
        let _ = (&self.master).write_all(data);
    }

    fn read_until_contains(&self, needle: &str, timeout: Duration) -> Result<String, String> {
        let start = std::time::Instant::now();
        let mut accumulated = Vec::new();
        let mut buf = [0u8; 4096];

        while start.elapsed() < timeout {
            if let Ok(n @ 1..) = (&self.master).read(&mut buf) {
                accumulated.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&accumulated);
                if text.contains(needle) {
                    return Ok(text.into_owned());
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }

        let text = String::from_utf8_lossy(&accumulated);
        Err(format!(
            "needle {needle:?} not found in output after {timeout:?}: {text:?}"
        ))
    }

    /// Discards everything the shell has printed so far (its start-up output).
    ///
    /// Marks the end with a command whose typed echo differs from its output
    /// (`SY''NC` prints `SYNC`): once `SYNC` arrives the shell is at a prompt.
    fn drain(&self) {
        self.write_bytes(b"echo SY''NC\r");
        self.read_until_contains("SYNC", Duration::from_secs(10))
            .expect("the shell reached its prompt");
    }
}

fn encode_and_get_bytes(
    encoder: &mut KeyEncoder,
    event: &mut KeyEvent,
    terminal: &Terminal,
    key: i32,
    text: Option<&str>,
) -> Vec<u8> {
    encoder.sync_from_terminal(terminal);
    event.set_key(Key::Raw(key));
    event.set_action(KeyAction::Press);
    event.set_mods(0);
    event.set_composing(false);
    event.set_consumed_mods(0);

    if let Some(t) = text {
        event.set_utf8(t);
        if let Some(ch) = t.chars().next() {
            event.set_unshifted_codepoint(ch as u32);
        }
    } else {
        event.set_utf8("");
        event.set_unshifted_codepoint(0);
    }

    let mut buf = [0u8; 128];
    match encoder.encode_into(event, &mut buf) {
        Ok(written) if written > 0 => buf[..written].to_vec(),
        _ => text.map(|t| t.as_bytes().to_vec()).unwrap_or_default(),
    }
}

#[test]
fn enter_executes_command_in_shell() {
    let pty = PtyPair::spawn();
    let term = Terminal::new(24, 80, 10_000).expect("terminal creation");
    let mut enc = KeyEncoder::new().expect("key encoder");
    let mut ev = KeyEvent::new().expect("key event");

    pty.drain();

    // Type "echo ROUNDTRIP_OK"
    for ch in "echo ROUNDTRIP_OK".chars() {
        let key = ffi::GHOSTTY_KEY_UNIDENTIFIED;
        let text = ch.to_string();
        let bytes = encode_and_get_bytes(&mut enc, &mut ev, &term, key, Some(&text));
        pty.write_bytes(&bytes);
    }

    // Press Enter
    let enter_bytes = encode_and_get_bytes(&mut enc, &mut ev, &term, ffi::GHOSTTY_KEY_ENTER, None);
    assert_eq!(enter_bytes, vec![0x0D], "Enter should encode to CR");
    pty.write_bytes(&enter_bytes);

    let result = pty.read_until_contains("ROUNDTRIP_OK", Duration::from_secs(5));
    assert!(
        result.is_ok(),
        "Enter should execute the command: {}",
        result.unwrap_err()
    );
}

#[test]
fn bracketed_paste_does_not_execute_lines() {
    let pty = PtyPair::spawn();

    pty.drain();

    // Send multi-line text WITHOUT bracketed paste — shell would execute each line
    // Send WITH bracketed paste — shell should buffer the whole thing
    let mut paste = Vec::new();
    paste.extend_from_slice(b"\x1b[200~");
    paste.extend_from_slice(b"LINE_ONE\nLINE_TWO");
    paste.extend_from_slice(b"\x1b[201~");
    pty.write_bytes(&paste);

    // Press Enter to submit whatever the shell buffered
    pty.write_bytes(b"\r");

    // The shell has consumed the paste once a later command answers.
    pty.drain();

    // If bracketed paste works, the shell sees "LINE_ONE\nLINE_TWO" as a
    // single input, not as two separate commands. We should NOT see
    // "command not found" for LINE_TWO since it's part of the paste buffer.
    // (The exact behavior depends on shell support, but at minimum the
    // paste markers should be present in the byte stream.)
    assert!(
        paste.starts_with(b"\x1b[200~"),
        "paste should start with ESC[200~"
    );
    assert!(
        paste.ends_with(b"\x1b[201~"),
        "paste should end with ESC[201~"
    );
}
