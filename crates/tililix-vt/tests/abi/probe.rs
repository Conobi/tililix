//! c-probe-matches-ffi: header macros and static inlines are evaluated by
//! the C compiler itself, so no macro grammar is parsed.

use crate::consts::classify;
use crate::manifest::ghostty_dir;
use std::fmt::Write as _;
use std::process::Command;
use tililix_vt::ffi::ghostty_mode_new;

/// `ghostty_mode_new` arguments: `(value, ansi)`.
const MODE_SAMPLES: &[(u16, bool)] = &[
    (0, false),
    (1, false),
    (7, true),
    (1004, false),
    (2027, false),
    (0x7FFF, true),
    (0xFFFF, false),
    (0xFFFF, true),
];

/// A fresh scratch directory for the probe; removed when dropped.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("tililix-abi-probe-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).expect("create the probe directory");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn header_macros_and_static_inlines_match_c() {
    let classified = classify();
    assert!(
        classified.probed.len() >= 20,
        "only {} probed constants",
        classified.probed.len()
    );

    let mut source =
        String::from("#include <stdio.h>\n#include <ghostty/vt.h>\nint main(void) {\n");
    for p in &classified.probed {
        writeln!(
            source,
            "  printf(\"%s=%lld\\n\", \"{}\", (long long)({}));",
            p.rust, p.c
        )
        .unwrap();
    }
    for (value, ansi) in MODE_SAMPLES {
        writeln!(
            source,
            "  printf(\"mode_new({value},{ansi})=%lld\\n\", (long long)ghostty_mode_new({value}, {}));",
            u8::from(*ansi)
        )
        .unwrap();
    }
    source.push_str("  return 0;\n}\n");

    let scratch = Scratch::new();
    let (c_file, exe) = (scratch.0.join("probe.c"), scratch.0.join("probe"));
    std::fs::write(&c_file, source).expect("write probe.c");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".to_owned());
    let build = Command::new(&cc)
        .args([
            "-std=c11",
            "-Wall",
            "-Werror=implicit-function-declaration",
            "-I",
        ])
        .arg(ghostty_dir().join("include"))
        .arg("-o")
        .arg(&exe)
        .arg(&c_file)
        .output()
        .unwrap_or_else(|e| panic!("a C compiler is required (`{cc}`): {e}"));
    assert!(
        build.status.success(),
        "the probe does not compile (a Rust constant names no C macro?):\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run the probe");
    assert!(run.status.success(), "the probe failed");
    let printed = String::from_utf8_lossy(&run.stdout);

    let mut problems = Vec::new();
    let mut seen = 0usize;
    for line in printed.lines() {
        let Some((name, got)) = line.split_once('=') else {
            continue;
        };
        let got: i128 = got.parse().expect("number");
        seen += 1;
        if let Some(p) = classified.probed.iter().find(|p| p.rust == name) {
            // The probe prints through `long long`: a `UINT64_MAX` macro shows as -1.
            let wrapped = got < 0 && p.value == got + (1i128 << 64);
            if p.value != got && !wrapped {
                problems.push(format!("{name}: Rust {}, C {got} ({})", p.value, p.c));
            }
        } else if let Some(args) = name
            .strip_prefix("mode_new(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let (value, ansi) = args.split_once(',').expect("args");
            let (value, ansi): (u16, bool) = (value.parse().unwrap(), ansi == "true");
            let rust = i128::from(ghostty_mode_new(value, ansi));
            if rust != got {
                problems.push(format!(
                    "ghostty_mode_new({value}, {ansi}): Rust {rust}, C {got}"
                ));
            }
        }
    }
    assert_eq!(
        seen,
        classified.probed.len() + MODE_SAMPLES.len(),
        "probe output incomplete"
    );
    assert!(
        problems.is_empty(),
        "C probe mismatches:\n  {}",
        problems.join("\n  ")
    );
}
