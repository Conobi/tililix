//! libghostty-vt's internal logs reach the `log` facade under `ghostty::*`.
//! One test only: the logger and the library's callback are process-global.

use std::sync::Mutex;

use log::{Level, Log, Metadata, Record};
use tililix_vt::terminal::Terminal;

static CAPTURED: Mutex<Vec<(Level, String, String)>> = Mutex::new(Vec::new());

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &Record<'_>) {
        let entry = (
            record.level(),
            record.target().to_owned(),
            record.args().to_string(),
        );
        CAPTURED.lock().expect("capture lock").push(entry);
    }
    fn flush(&self) {}
}

#[test]
fn ghostty_messages_reach_the_log_facade() {
    log::set_logger(&Capture).expect("first logger");
    log::set_max_level(log::LevelFilter::Trace);
    assert!(tililix_vt::log_bridge::install());

    let mut term = Terminal::new(24, 80, 100).expect("terminal");
    // OSC 1 (icon name) is logged by libghostty-vt's stream handler.
    term.feed(b"\x1b]1;probe-icon\x07");

    let captured = CAPTURED.lock().expect("capture lock");
    assert!(
        captured
            .iter()
            .any(|(_, target, msg)| target.starts_with("ghostty::") && msg.contains("probe-icon")),
        "no ghostty record captured: {captured:?}"
    );
}
