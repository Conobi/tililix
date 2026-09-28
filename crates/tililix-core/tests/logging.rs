//! Library code reports problems through the `log` facade, never raw stderr.
//!
//! Own test binary: it installs a capturing logger, which may happen only
//! once per process.

use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};

type Captured = (Level, String, String);

static CAPTURED: Mutex<Vec<Captured>> = Mutex::new(Vec::new());

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        CAPTURED.lock().expect("capture lock").push((
            record.level(),
            record.target().to_owned(),
            record.args().to_string(),
        ));
    }

    fn flush(&self) {}
}

static CAPTURE: Capture = Capture;

#[test]
fn color_scheme_bad_entry_warns() {
    log::set_logger(&CAPTURE).expect("the only logger in this test binary");
    log::set_max_level(LevelFilter::Trace);

    let schemes = tililix_core::color_scheme::load_bundled(&[("broken", "this is [not toml")]);

    assert!(schemes.is_empty());
    let captured = CAPTURED.lock().expect("capture lock");
    assert!(
        captured.iter().any(|(level, target, message)| {
            *level == Level::Warn
                && target.starts_with("tililix_core::color_scheme")
                && message == "failed to parse bundled theme \"broken\""
        }),
        "{captured:?}"
    );
}
