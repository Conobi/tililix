//! The pty pump drives a real child through a subject; the esctest2 run itself is ignored by
//! default (it needs python3, the network on first use, and a few minutes).

use std::path::PathBuf;
use std::time::Duration;

use tililix_conformance::engine::EngineSubject;
use tililix_conformance::esctest::{parse_log, stable};
use tililix_conformance::fetch::{ensure, parse_pins, Curl};
use tililix_conformance::intercept::{ChecksumSource, Interceptor, RawRect};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::runner::{esctest_dir, pump, run_esctest, EsctestConfig};
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Level, Size, SubjectConfig};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tililix-conf-run-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `sh -c` script run on a pty at 80x25.
fn sh(script: &str, arg0: &std::path::Path) -> Vec<std::ffi::OsString> {
    vec!["/bin/sh".into(), "-c".into(), script.into(), arg0.into()]
}

#[test]
fn the_pump_feeds_the_subject_and_writes_its_replies_back() {
    let dir = scratch("reply");
    let out = dir.join("got");
    // Raw mode, print "ab" and ask for the cursor, keep the six reply bytes.
    let script = "stty raw -echo; printf 'ab\\033[6n'; dd bs=1 count=6 2>/dev/null > \"$0\"";
    let mut s = OracleSubject::new(Size::new(25, 80), &SubjectConfig::default());
    let code = pump::<OracleSubject, NoSource>(
        &mut s,
        None,
        &sh(script, &out),
        Size::new(25, 80),
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(std::fs::read(&out).unwrap(), b"\x1b[1;3R");
    assert_eq!(s.read_state(Level::L0).screen[0].text, "ab");
}

#[test]
fn a_size_query_in_the_same_read_as_a_resize_sees_the_new_size() {
    // Key mutation: the resize is applied once the whole read is fed, so the query answers 80.
    let dir = scratch("resize");
    let out = dir.join("got");
    // One write: allow DECCOLM, enter 132 columns, ask for the size; keep the eleven reply bytes.
    let script = "stty raw -echo; printf '\\033[?40h\\033[?3h\\033[18t'; dd bs=1 count=11 2>/dev/null > \"$0\"";
    let mut s = EngineSubject::new(Size::new(25, 80), &SubjectConfig::default());
    let code = pump::<EngineSubject, NoSource>(
        &mut s,
        None,
        &sh(script, &out),
        Size::new(25, 80),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(std::fs::read(&out).unwrap(), b"\x1b[8;25;132t");
}

struct NoSource;
impl<S: Subject> ChecksumSource<S> for NoSource {
    fn checksum(&mut self, _: &mut S, _: RawRect, _: u8) -> u16 {
        unreachable!("not used without an interceptor")
    }
}

struct Fixed;
impl ChecksumSource<OracleSubject> for Fixed {
    fn checksum(&mut self, _: &mut OracleSubject, rect: RawRect, flags: u8) -> u16 {
        u16::from(flags) * 100 + rect.right
    }
}

#[test]
fn the_pump_routes_checksum_requests_through_the_interceptor() {
    let dir = scratch("sum");
    let out = dir.join("got");
    // ESC P 7 ! ~ 0 9 2 5 ESC \  = 11 bytes; flags 23 * 100 + right edge 25 = 2325 = 0x0915.
    let script =
        "stty raw -echo; printf '\\033[7;1;1;1;1;25*y'; dd bs=1 count=11 2>/dev/null > \"$0\"";
    let mut s = OracleSubject::new(Size::new(25, 80), &SubjectConfig::default());
    let mut ic = Interceptor::new(23);
    pump(
        &mut s,
        Some((&mut ic, &mut Fixed)),
        &sh(script, &out),
        Size::new(25, 80),
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), b"\x1bP7!~0915\x1b\\");
}

#[test]
fn a_hung_child_is_killed_at_the_deadline() {
    let dir = scratch("hang");
    let mut s = OracleSubject::new(Size::new(25, 80), &SubjectConfig::default());
    let started = std::time::Instant::now();
    let result = pump::<OracleSubject, NoSource>(
        &mut s,
        None,
        &sh("sleep 600", &dir.join("x")),
        Size::new(25, 80),
        Duration::from_secs(1),
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        result.unwrap_err().contains("deadline"),
        "the deadline is reported"
    );
}

fn esctest_config(tag: &str) -> (EsctestConfig, OracleSubject) {
    let pins = parse_pins(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/pins.toml")).unwrap(),
    )
    .unwrap();
    let pin = pins.iter().find(|p| p.name == "esctest2").unwrap();
    let cache = tililix_conformance::fetch::cache_root().unwrap();
    let tree = ensure(pin, &cache, &Curl).expect("esctest2 is fetched and verified");
    let cfg = EsctestConfig {
        python: tililix_conformance::runner::find_python().expect("python3 on PATH"),
        dir: esctest_dir(&tree, &pin.commit),
        scratch: scratch(tag),
        deadline: Duration::from_secs(900),
    };
    let sub = SubjectConfig {
        xt_checksum_extension: Some(23),
        ..SubjectConfig::default()
    };
    (cfg, OracleSubject::new(Size::new(25, 80), &sub))
}

#[test]
#[ignore = "runs esctest2 under a pty for minutes; needs python3 and, once, the network"]
fn esctest_runner_tally_is_stable_across_three_runs() {
    let mut runs = Vec::new();
    for i in 0..3 {
        let (cfg, mut subject) = esctest_config(&format!("t{i}"));
        let log = run_esctest::<OracleSubject, NoSource>(&mut subject, None, &cfg)
            .expect("esctest2 finishes");
        runs.push(parse_log(&log).expect("the log parses"));
    }
    stable(&runs).unwrap();
    assert!(
        runs[0].passed.len() > 300,
        "only {} tests pass",
        runs[0].passed.len()
    );
}
