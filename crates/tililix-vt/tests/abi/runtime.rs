//! runtime-manifest-matches-golden: the layouts the linked library reports
//! for its own target are the ones of the golden every other check reads.
//!
//! Upstream commits a golden for `x86_64-linux-gnu` only. On any other
//! 64-bit little-endian Linux target the golden stands in for the layouts if
//! the library built for that target reports the same types, which this
//! test establishes at run time.

use crate::manifest::manifest;
use serde_json::Value;

#[test]
fn the_linked_library_reports_the_golden_types() {
    let runtime: Value = serde_json::from_str(tililix_vt::ffi::type_json())
        .expect("the library's type manifest is JSON");
    assert_eq!(runtime["schema"], 1, "manifest schema changed");
    assert_eq!(runtime["abi"]["pointer_size"], 8, "not a 64-bit library");
    assert_eq!(
        runtime["abi"]["endian"], "little",
        "not a little-endian library"
    );

    let golden = manifest();
    let runtime_types = runtime["types"].as_object().expect("`types` object");
    let mut problems = Vec::new();
    for (name, ty) in runtime_types {
        match golden.ty(name) {
            None => problems.push(format!("{name}: in the library, not in the golden")),
            Some(g) if g != ty => problems.push(format!("{name}: differs from the golden")),
            Some(_) => {}
        }
    }
    problems.extend(
        golden
            .type_names()
            .filter(|n| !runtime_types.contains_key(*n))
            .map(|n| format!("{n}: in the golden, not in the library")),
    );
    assert!(
        problems.is_empty(),
        "the library's layouts are not the golden's on this target:\n  {}",
        problems.join("\n  ")
    );
}
