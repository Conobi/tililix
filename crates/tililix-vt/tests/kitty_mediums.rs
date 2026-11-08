//! mediums-refuse-system-paths: a program that names a FIFO, a system file
//! or a directory as a Kitty image source gets no image, and the parse
//! thread never blocks. A blocked `open` on a FIFO would freeze the pane
//! while it holds the terminal lock, so each transmission runs on a helper
//! thread and the test gives it two seconds.

#![deny(unsafe_code)]

use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;
use tililix_vt::{enable_kitty_graphics, Terminal};

/// `O_NONBLOCK` on Linux.
const O_NONBLOCK: i32 = 0o4000;
const IMAGE_ID: u32 = 7;

/// A scratch directory removed on drop. Its name carries the process id.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("tililix-medium-{tag}-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("create the scratch directory");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let triple = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(triple >> (18 - 6 * i) & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A 1x1 RGB image transmitted and displayed from `name` through `medium`
/// (`f` file, `t` temporary file, `s` shared memory).
fn transmit(medium: char, name: &str) -> Vec<u8> {
    format!(
        "\x1b_Ga=T,t={medium},f=24,s=1,v=1,i={IMAGE_ID},c=1,r=1,q=2;{}\x1b\\",
        base64(name.as_bytes())
    )
    .into_bytes()
}

fn kitty_terminal() -> Terminal {
    let mut terminal = Terminal::new(24, 80, 100).expect("terminal creation");
    enable_kitty_graphics(&mut terminal, 64 * 1024 * 1024).expect("kitty graphics enabled");
    terminal.set_cell_size(8, 16);
    terminal.resize(24, 80).expect("resize");
    terminal
}

/// Visible placements in the terminal's snapshot (the image-list work renames
/// `placements` and updates this line).
fn placements(terminal: &mut Terminal) -> usize {
    terminal.snapshot().kitty().placements.len()
}

/// Feeds `command` on a helper thread and returns the terminal. If the
/// library blocks past two seconds, a writer is opened on `fifo` (which
/// unblocks a reader stuck in `open`; `O_NONBLOCK` keeps this open from
/// blocking too), the helper is joined, and the test fails.
fn feed_without_hanging(
    mut terminal: Terminal,
    command: Vec<u8>,
    what: &str,
    fifo: Option<&Path>,
) -> Terminal {
    let (done, finished) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        terminal.feed(&command);
        let _ = done.send(());
        terminal
    });
    if finished.recv_timeout(Duration::from_secs(2)).is_err() {
        if let Some(fifo) = fifo {
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(O_NONBLOCK)
                .open(fifo);
        }
        let _ = worker.join();
        panic!("the parse thread blocked on {what}");
    }
    worker.join().expect("the feed thread")
}

fn make_fifo(path: &Path) -> bool {
    Command::new("mkfifo")
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

/// Feeds one transmission and asserts it was refused promptly.
fn assert_refused(medium: char, name: &str, what: &str, fifo: Option<&Path>) {
    let mut terminal = feed_without_hanging(kitty_terminal(), transmit(medium, name), what, fifo);
    assert_eq!(
        placements(&mut terminal),
        0,
        "{what} must not become an image"
    );
}

#[test]
fn mediums_refuse_system_paths() {
    let dir = Scratch::new("refuse");
    let path = |name: &str| dir.0.join(name);

    // A control: the harness does see an image when the medium accepts the file.
    std::fs::write(path("rgb"), [255u8, 0, 0]).expect("write the control image");
    let mut control = feed_without_hanging(
        kitty_terminal(),
        transmit('f', path("rgb").to_str().expect("utf-8 path")),
        "a regular file",
        None,
    );
    assert_eq!(
        placements(&mut control),
        1,
        "a regular file in the temp dir is accepted"
    );

    // A FIFO by the file medium and by the temporary-file medium.
    let fifo = path("pipe");
    assert!(make_fifo(&fifo), "mkfifo is required for this test");
    assert_refused(
        'f',
        fifo.to_str().expect("utf-8 path"),
        "a FIFO by the file medium",
        Some(&fifo),
    );
    let tty_fifo = path("tty-graphics-protocol-pipe");
    assert!(make_fifo(&tty_fifo));
    assert_refused(
        't',
        tty_fifo.to_str().expect("utf-8 path"),
        "a FIFO by the temporary-file medium",
        Some(&tty_fifo),
    );

    // A FIFO under /dev/shm by the shared-memory medium (skipped where /dev/shm is not writable).
    let shm_name = format!("tililix-fifo-{}", std::process::id());
    let shm_fifo = Path::new("/dev/shm").join(&shm_name);
    if make_fifo(&shm_fifo) {
        assert_refused(
            's',
            &format!("/{shm_name}"),
            "a FIFO by the shared-memory medium",
            Some(&shm_fifo),
        );
        let _ = std::fs::remove_file(&shm_fifo);
    } else {
        eprintln!("skipped: /dev/shm is not writable here");
    }

    // System files and a directory.
    assert_refused('f', "/proc/self/environ", "/proc/self/environ", None);
    std::os::unix::fs::symlink("/proc/self/environ", path("link")).expect("symlink");
    assert_refused(
        'f',
        path("link").to_str().expect("utf-8 path"),
        "a symlink to /proc/self/environ",
        None,
    );
    assert_refused('f', "/dev/zero", "/dev/zero", None);
    assert_refused(
        'f',
        dir.0.to_str().expect("utf-8 path"),
        "a directory",
        None,
    );
}
