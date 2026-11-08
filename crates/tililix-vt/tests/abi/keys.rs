//! keys-match-manifest: a `void*` data or option parameter is only reached
//! through the typed helpers `typed_get!` / `typed_set!` generate, and each
//! helper's (key, type, direction) row agrees with the manifest.

use crate::ctypes::header_protos;
use crate::manifest::manifest;
use crate::rustsrc::{all_items, extern_fns, typed_rows, CallScan, Mode};
use std::collections::BTreeSet;
use syn::visit::Visit;

#[test]
fn typed_helpers_match_the_manifest_keys() {
    let manifest = manifest();
    let protos = header_protos();
    let (rows, mut problems) = typed_rows();
    if rows.len() < 40 {
        problems.push(format!("only {} typed helpers found", rows.len()));
    }

    for row in &rows {
        let who = format!("{} ({})", row.helper, row.key);
        let Some(key) = manifest.key(&row.key) else {
            problems.push(format!("{who}: not a manifest key"));
            continue;
        };
        let Some(proto) = protos.iter().find(|p| p.name == row.ext) else {
            problems.push(format!("{who}: {} is not a header function", row.ext));
            continue;
        };
        if !proto.params.contains(&key.enum_name) {
            problems.push(format!(
                "{who}: {} does not take a {}",
                row.ext, key.enum_name
            ));
        }
        let want_direction = if row.macro_name == "typed_get" {
            "out"
        } else {
            "in"
        };
        if key.direction != want_direction {
            problems.push(format!(
                "{who}: {} is a {} but the key's direction is `{}`",
                row.macro_name, want_direction, key.direction
            ));
        }
        let expected = match (row.mode, key.desc["type"].as_str()) {
            (Mode::Ptr, Some("opaque")) => "*const c_void".to_owned(),
            (Mode::Ptr, Some(name)) if manifest.kind(name) == Some("callback") => name.to_owned(),
            (Mode::Ptr, other) => {
                problems.push(format!(
                    "{who}: `ptr` needs a callback or opaque key, not {other:?}"
                ));
                continue;
            }
            (_, _) => manifest.canon_desc(&key.desc),
        };
        if row.ty != expected {
            problems.push(format!(
                "{who}: Rust type `{}`, manifest type `{expected}`",
                row.ty
            ));
        }
    }

    // No call to a `void*` function outside the macros.
    let voidptr: BTreeSet<String> = extern_fns()
        .into_iter()
        .filter(|f| {
            f.params
                .iter()
                .any(|p| p == "*mut c_void" || p == "*const c_void")
        })
        .map(|f| f.name)
        .collect();
    if voidptr.len() < 8 {
        problems.push(format!(
            "only {voidptr:?} take a void pointer; is the scan broken?"
        ));
    }
    let mut scan = CallScan::new(&voidptr);
    for item in all_items() {
        // `all_items` lists modules and their contents separately.
        if !matches!(item, syn::Item::Mod(_)) {
            scan.visit_item(item);
        }
    }
    problems.extend(
        scan.hits
            .into_iter()
            .map(|h| format!("{h}: call it through a typed_get!/typed_set! helper")),
    );

    assert!(
        problems.is_empty(),
        "typed key problems:\n  {}",
        problems.join("\n  ")
    );
}
