//! prototypes-match-header: each `extern` function of `ffi.rs` is exported
//! by the library and declared with the parameter and return types of its
//! `GHOSTTY_API` prototype; each callback typedef matches the manifest.

use crate::ctypes::{canon_c, header_protos, symbols};
use crate::manifest::manifest;
use crate::rustsrc::{callback_aliases, extern_fns};
use std::collections::BTreeSet;

#[test]
fn headers_and_symbols_txt_agree() {
    let header_names: BTreeSet<&str> = header_protos()
        .iter()
        .filter(|p| p.file != "wasm.h")
        .map(|p| p.name.as_str())
        .collect();
    let symbols = symbols();
    let exported: BTreeSet<&str> = symbols.iter().map(String::as_str).collect();
    assert_eq!(
        header_names.difference(&exported).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "declared in a header, not exported"
    );
    assert_eq!(
        exported.difference(&header_names).collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "exported, not declared by the headers"
    );
    assert!(
        header_names.len() > 200,
        "parsed only {}",
        header_names.len()
    );
}

#[test]
fn extern_declarations_match_the_header_prototypes() {
    let symbols = symbols();
    let mut problems = Vec::new();
    let externs = extern_fns();
    if externs.len() < 80 {
        problems.push(format!(
            "found only {} extern functions; is the parser broken?",
            externs.len()
        ));
    }
    for f in &externs {
        if !symbols.contains(&f.name) {
            problems.push(format!(
                "{}: not exported by the library (symbols.txt)",
                f.name
            ));
            continue;
        }
        let Some(proto) = header_protos().iter().find(|p| p.name == f.name) else {
            problems.push(format!("{}: no prototype in the headers", f.name));
            continue;
        };
        if proto.params.len() != f.params.len() {
            problems.push(format!(
                "{}: {} parameters, the header has {}",
                f.name,
                f.params.len(),
                proto.params.len()
            ));
            continue;
        }
        for (i, (rust, c)) in f.params.iter().zip(&proto.params).enumerate() {
            match canon_c(c) {
                Ok(want) if want == *rust => {}
                Ok(want) => problems.push(format!(
                    "{}: parameter {i} is `{rust}`, the header's `{c}` is `{want}`",
                    f.name
                )),
                Err(e) => problems.push(format!("{}: parameter {i}: {e}", f.name)),
            }
        }
        match canon_c(&proto.ret) {
            Ok(want) if want == f.ret => {}
            Ok(want) => problems.push(format!(
                "{}: returns `{}`, the header's `{}` is `{want}`",
                f.name, f.ret, proto.ret
            )),
            Err(e) => problems.push(format!("{}: return type: {e}", f.name)),
        }
    }
    assert!(
        problems.is_empty(),
        "prototype mismatches:\n  {}",
        problems.join("\n  ")
    );
}

#[test]
fn callback_typedefs_match_the_manifest() {
    let manifest = manifest();
    let callbacks = callback_aliases();
    assert!(
        callbacks.len() >= 12,
        "found only {} callback typedefs",
        callbacks.len()
    );
    let mut problems = Vec::new();
    for (name, params, ret) in callbacks {
        let Some(t) = manifest.ty(&name).filter(|t| t["kind"] == "callback") else {
            problems.push(format!("{name}: not a callback in the manifest"));
            continue;
        };
        let want: Vec<String> = t["params"]
            .as_array()
            .expect("params")
            .iter()
            .map(|p| manifest.canon_desc(p))
            .collect();
        if want != params {
            problems.push(format!("{name}: parameters {params:?}, manifest {want:?}"));
        }
        let want_ret = manifest.canon_desc(&t["return"]);
        if want_ret != ret {
            problems.push(format!("{name}: returns `{ret}`, manifest `{want_ret}`"));
        }
    }
    assert!(
        problems.is_empty(),
        "callback mismatches:\n  {}",
        problems.join("\n  ")
    );
}
