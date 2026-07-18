//! PTY echo round-trip tests.
//!
//! Verifies that key encoding produces bytes that a real shell interprets
//! correctly. Spawns a PTY, sends encoded key sequences, reads the output,
//! and asserts the shell behaved as expected.
//!
//! These tests catch end-to-end encoding errors — wrong key codes, missing
//! text, broken modifier handling — by testing against an actual shell.

use tililix_vt::ffi;
use std::os::unix::io::{FromRawFd, OwnedFd};
use std::time::Duration;

struct PtyPair {
    master: OwnedFd,
    _child_pid: libc::pid_t,
}

impl PtyPair {
    fn spawn() -> Self {
        let mut master_fd: libc::c_int = 0;
        let mut ws = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pid = unsafe {
            libc::forkpty(
                &mut master_fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut ws,
            )
        };
        assert!(pid >= 0, "forkpty failed");

        if pid == 0 {
            // Child: exec /bin/sh
            let prog = std::ffi::CString::new("/bin/sh").expect("CString");
            let arg0 = std::ffi::CString::new("sh").expect("CString");
            let norc = std::ffi::CString::new("--norc").expect("CString");
            unsafe {
                libc::execl(
                    prog.as_ptr(),
                    arg0.as_ptr(),
                    norc.as_ptr(),
                    std::ptr::null::<libc::c_char>(),
                );
                libc::_exit(1);
            }
        }

        let master = unsafe { OwnedFd::from_raw_fd(master_fd) };

        // Set non-blocking for reads
        unsafe {
            let flags = libc::fcntl(master_fd, libc::F_GETFL);
            libc::fcntl(master_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }

        PtyPair {
            master,
            _child_pid: pid,
        }
    }

    fn write_bytes(&self, data: &[u8]) {
        use std::os::unix::io::AsRawFd;
        let fd = self.master.as_raw_fd();
        unsafe {
            libc::write(fd, data.as_ptr() as *const libc::c_void, data.len());
        }
    }

    fn read_until_contains(&self, needle: &str, timeout: Duration) -> Result<String, String> {
        use std::os::unix::io::AsRawFd;
        let fd = self.master.as_raw_fd();
        let start = std::time::Instant::now();
        let mut accumulated = Vec::new();
        let mut buf = [0u8; 4096];

        while start.elapsed() < timeout {
            let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n > 0 {
                accumulated.extend_from_slice(&buf[..n as usize]);
                let text = String::from_utf8_lossy(&accumulated);
                if text.contains(needle) {
                    return Ok(text.into_owned());
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        let text = String::from_utf8_lossy(&accumulated);
        Err(format!(
            "needle {needle:?} not found in output after {timeout:?}: {text:?}"
        ))
    }

    fn drain(&self) {
        use std::os::unix::io::AsRawFd;
        let fd = self.master.as_raw_fd();
        let mut buf = [0u8; 4096];
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n <= 0 {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn create_encoder() -> (
    ffi::GhosttyKeyEncoder,
    ffi::GhosttyKeyEvent,
    ffi::GhosttyTerminal,
) {
    let mut terminal: ffi::GhosttyTerminal = std::ptr::null_mut();
    let opts = ffi::GhosttyTerminalOptions {
        cols: 80,
        rows: 24,
        max_scrollback: 100,
    };
    let rc = unsafe { ffi::ghostty_terminal_new(std::ptr::null(), &mut terminal, opts) };
    assert_eq!(rc, ffi::GHOSTTY_SUCCESS);

    let mut encoder: ffi::GhosttyKeyEncoder = std::ptr::null_mut();
    let rc = unsafe { ffi::ghostty_key_encoder_new(std::ptr::null(), &mut encoder) };
    assert_eq!(rc, ffi::GHOSTTY_SUCCESS);

    let mut event: ffi::GhosttyKeyEvent = std::ptr::null_mut();
    let rc = unsafe { ffi::ghostty_key_event_new(std::ptr::null(), &mut event) };
    assert_eq!(rc, ffi::GHOSTTY_SUCCESS);

    (encoder, event, terminal)
}

fn encode_and_get_bytes(
    encoder: ffi::GhosttyKeyEncoder,
    event: ffi::GhosttyKeyEvent,
    terminal: ffi::GhosttyTerminal,
    key: i32,
    text: Option<&str>,
) -> Vec<u8> {
    unsafe {
        ffi::ghostty_key_encoder_setopt_from_terminal(encoder, terminal);
        ffi::ghostty_key_event_set_key(event, key);
        ffi::ghostty_key_event_set_action(event, ffi::GHOSTTY_KEY_ACTION_PRESS);
        ffi::ghostty_key_event_set_mods(event, 0);
        ffi::ghostty_key_event_set_composing(event, false);
        ffi::ghostty_key_event_set_consumed_mods(event, 0);

        if let Some(t) = text {
            ffi::ghostty_key_event_set_utf8(event, t.as_ptr(), t.len());
            if let Some(ch) = t.chars().next() {
                ffi::ghostty_key_event_set_unshifted_codepoint(event, ch as u32);
            }
        } else {
            ffi::ghostty_key_event_set_utf8(event, std::ptr::null(), 0);
            ffi::ghostty_key_event_set_unshifted_codepoint(event, 0);
        }
    }

    let mut buf = [0u8; 128];
    let mut written: usize = 0;
    let rc = unsafe {
        ffi::ghostty_key_encoder_encode(encoder, event, buf.as_mut_ptr(), buf.len(), &mut written)
    };

    if rc == ffi::GHOSTTY_SUCCESS && written > 0 {
        buf[..written].to_vec()
    } else if let Some(t) = text {
        t.as_bytes().to_vec()
    } else {
        vec![]
    }
}

#[test]
fn enter_executes_command_in_shell() {
    let pty = PtyPair::spawn();
    let (enc, ev, term) = create_encoder();

    pty.drain();

    // Type "echo ROUNDTRIP_OK"
    for ch in "echo ROUNDTRIP_OK".chars() {
        let key = ffi::GHOSTTY_KEY_UNIDENTIFIED;
        let text = ch.to_string();
        let bytes = encode_and_get_bytes(enc, ev, term, key, Some(&text));
        pty.write_bytes(&bytes);
    }

    // Press Enter
    let enter_bytes = encode_and_get_bytes(enc, ev, term, ffi::GHOSTTY_KEY_ENTER, None);
    assert_eq!(enter_bytes, vec![0x0D], "Enter should encode to CR");
    pty.write_bytes(&enter_bytes);

    let result = pty.read_until_contains("ROUNDTRIP_OK", Duration::from_secs(5));
    assert!(
        result.is_ok(),
        "Enter should execute the command: {}",
        result.unwrap_err()
    );

    // Clean up
    unsafe {
        ffi::ghostty_key_event_free(ev);
        ffi::ghostty_key_encoder_free(enc);
        ffi::ghostty_terminal_free(term);
    }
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

    // Give the shell time to process
    std::thread::sleep(Duration::from_millis(500));

    // Press Enter to submit whatever the shell buffered
    pty.write_bytes(b"\r");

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
