//! layout-matches-upstream-manifest: every `#[repr(C)]` type and every
//! constant mirroring an enum member agrees with the manifest upstream's CI
//! checks against the Zig types.

use crate::consts::classify;
use crate::manifest::manifest;
use crate::rustsrc::{ghostty_consts, repr_c_types};
use std::collections::BTreeSet;
use std::mem::{align_of, offset_of, size_of};
use tililix_vt::ffi::*;

/// A Rust type with the layout the compiler gave it.
struct Row {
    rust: &'static str,
    size: usize,
    align: usize,
    offsets: Vec<(&'static str, usize)>,
}

macro_rules! row {
    ($t:ident { $($f:ident),+ $(,)? }) => {
        Row {
            rust: stringify!($t),
            size: size_of::<$t>(),
            align: align_of::<$t>(),
            offsets: vec![$((stringify!($f), offset_of!($t, $f))),+],
        }
    };
}

/// Every `#[repr(C)]` struct and union of `ffi.rs` that is not an opaque
/// handle, with all its fields. The Rust name is the C name.
fn rows() -> Vec<Row> {
    vec![
        row!(GhosttyString { ptr, len }),
        row!(GhosttyColorRgb { r, g, b }),
        row!(GhosttyStyleColorValue { palette, rgb }),
        row!(GhosttyStyleColor { tag, value }),
        row!(GhosttyStyle {
            fg_color,
            bg_color,
            underline_color,
            flags,
            reserved
        }),
        row!(GhosttyTerminalScrollbar { total, offset, len }),
        row!(GhosttyPointCoordinate { x, y }),
        row!(GhosttyPointValue {
            coordinate,
            _padding
        }),
        row!(GhosttyPoint { tag, value }),
        row!(GhosttyGridRef { node, x, y }),
        row!(GhosttySelection {
            start,
            end,
            rectangle
        }),
        row!(GhosttyRenderStateColors {
            size,
            background,
            foreground,
            cursor,
            cursor_has_value,
            palette
        }),
        row!(GhosttyTerminalMemoryUsage {
            size,
            compression_supported,
            primary_pages,
            primary_virtual_bytes,
            primary_resident_bytes,
            primary_compressed_pages,
            primary_compressed_bytes,
            primary_image_bytes,
            alternate_pages,
            alternate_virtual_bytes,
            alternate_resident_bytes,
            alternate_compressed_pages,
            alternate_compressed_bytes,
            alternate_image_bytes
        }),
        row!(GhosttyTerminalReflowResult {
            size,
            state,
            rows_reflowed,
            rows_delta,
            viewport_changed
        }),
        row!(GhosttyTerminalReflowState {
            size,
            stale_rows,
            resize_generation,
            layout_generation,
            viewport_stale
        }),
        row!(GhosttyLineEdit {
            seq,
            first_line,
            lines
        }),
        row!(GhosttyTerminalLineState {
            size,
            first_line,
            end_line,
            rows_pruned,
            history_rows,
            edit_seq,
            edits_overflowed,
            index_ready
        }),
        row!(GhosttyLineResume { row, blanks, skip }),
        row!(GhosttyLineRead {
            lines,
            bytes,
            next_line,
            rows_formatted,
            next,
            reached_end,
            page_boundary
        }),
        row!(GhosttyLineCell { screen_row, col }),
        row!(GhosttyLocateResume {
            row,
            byte_base,
            blanks
        }),
        row!(GhosttyLocateResult {
            located,
            complete,
            next
        }),
        row!(GhosttyDeviceAttributesPrimary {
            conformance_level,
            features,
            num_features
        }),
        row!(GhosttyDeviceAttributesSecondary {
            device_type,
            firmware_version,
            rom_cartridge
        }),
        row!(GhosttyDeviceAttributesTertiary { unit_id }),
        row!(GhosttyDeviceAttributes {
            primary,
            secondary,
            tertiary
        }),
        row!(GhosttySizeReportSize {
            rows,
            columns,
            cell_width,
            cell_height
        }),
        row!(GhosttyTerminalScrollViewportValue {
            delta,
            row,
            delta_prompt,
            _padding
        }),
        row!(GhosttyTerminalScrollViewport { tag, value }),
        row!(GhosttyTerminalModeConfig { mode, value }),
        row!(GhosttyAllocatorVtable {
            alloc,
            resize,
            remap,
            free,
            reserved
        }),
        row!(GhosttyAllocator { ctx, vtable }),
        row!(GhosttySysImage {
            width,
            height,
            data,
            data_len
        }),
        row!(GhosttyMousePosition { x, y }),
        row!(GhosttyMouseEncoderSize {
            size,
            screen_width,
            screen_height,
            cell_width,
            cell_height,
            padding_top,
            padding_bottom,
            padding_right,
            padding_left
        }),
        row!(GhosttyTerminalDesktopNotification { title, body }),
        row!(GhosttyTerminalProgressReport { state, progress }),
        row!(GhosttyClipboardContent { mime, data }),
        row!(GhosttyClipboardWriteReply {
            size,
            result,
            remember
        }),
        row!(GhosttyClipboardWrite {
            location,
            contents,
            contents_len,
            name,
            granted,
            can_remember,
            ctx,
            reply
        }),
        row!(GhosttyClipboardRead {
            location,
            mimes,
            mimes_len,
            list,
            name,
            granted,
            can_remember,
            ctx,
            reply
        }),
        row!(GhosttyRenderStateRowSelection {
            size,
            start_x,
            end_x
        }),
        row!(GhosttyRenderStateRowId { bits }),
        row!(GhosttyWriter { write, userdata }),
        row!(GhosttyCodepointBuffer { ptr, cap, len }),
    ]
}

#[test]
fn layout_matches_the_upstream_manifest() {
    let manifest = manifest();
    let mut problems: Vec<String> = Vec::new();
    let rows = rows();

    for row in &rows {
        let Some(t) = manifest.ty(row.rust) else {
            problems.push(format!("{}: not in the manifest", row.rust));
            continue;
        };
        if !matches!(t["kind"].as_str(), Some("struct" | "union")) {
            problems.push(format!("{}: manifest kind is {}", row.rust, t["kind"]));
            continue;
        }
        let (size, align) = (t["size"].as_u64(), t["align"].as_u64());
        if size != Some(row.size as u64) {
            problems.push(format!(
                "{}: size {} but manifest says {:?}",
                row.rust, row.size, size
            ));
        }
        if align != Some(row.align as u64) {
            problems.push(format!(
                "{}: align {} but manifest says {:?}",
                row.rust, row.align, align
            ));
        }
        let fields = t["fields"].as_object().expect("fields");
        for (name, offset) in &row.offsets {
            match fields.get(*name).and_then(|f| f["offset"].as_u64()) {
                None => problems.push(format!("{}.{name}: not a manifest field", row.rust)),
                Some(o) if o != *offset as u64 => {
                    problems.push(format!(
                        "{}.{name}: offset {offset} but manifest says {o}",
                        row.rust
                    ));
                }
                Some(_) => {}
            }
        }
        for name in fields.keys() {
            if !row.offsets.iter().any(|(n, _)| n == name) {
                problems.push(format!(
                    "{}.{name}: manifest field missing from the Rust type",
                    row.rust
                ));
            }
        }
    }

    // Completeness: the table and the `#[repr(C)]` types of the source agree.
    let table: BTreeSet<&str> = rows.iter().map(|r| r.rust).collect();
    for ty in repr_c_types() {
        if let Some(c_name) = ty.name.strip_suffix("Opaque") {
            if manifest.kind(c_name) != Some("opaque") {
                problems.push(format!(
                    "{}: `{c_name}` is not an opaque handle upstream",
                    ty.name
                ));
            }
            continue;
        }
        match rows.iter().find(|r| r.rust == ty.name) {
            None => problems.push(format!(
                "{}: #[repr(C)] type missing from the layout table",
                ty.name
            )),
            Some(row) => {
                let listed: BTreeSet<&str> = row.offsets.iter().map(|(n, _)| *n).collect();
                let declared: BTreeSet<&str> = ty.fields.iter().map(String::as_str).collect();
                if listed != declared {
                    problems.push(format!(
                        "{}: table lists {listed:?} but the source declares {declared:?}",
                        ty.name
                    ));
                }
            }
        }
    }
    let declared: BTreeSet<String> = repr_c_types().into_iter().map(|t| t.name).collect();
    for name in table {
        if !declared.contains(name) {
            problems.push(format!(
                "{name}: in the layout table but not a #[repr(C)] type of ffi.rs"
            ));
        }
    }

    assert!(
        problems.is_empty(),
        "layout mismatches:\n  {}",
        problems.join("\n  ")
    );
}

/// `GhosttyStyleFlags` and `GhosttyCell` are packed integers upstream.
#[test]
fn packed_types_match_the_manifest() {
    let manifest = manifest();
    let consts: std::collections::BTreeMap<String, i128> = ghostty_consts()
        .into_iter()
        .filter_map(|c| Some((c.name, c.value?)))
        .collect();
    let mut problems = Vec::new();

    let flags = manifest.ty("GhosttyStyleFlags").expect("GhosttyStyleFlags");
    for (name, bit) in flags["bits"].as_object().expect("bits") {
        let (lsb, width) = (bit["lsb"].as_u64().unwrap(), bit["width"].as_u64().unwrap());
        if name == "underline" {
            let shift = consts.get("GHOSTTY_STYLE_UNDERLINE_SHIFT").copied();
            let mask = consts.get("GHOSTTY_STYLE_UNDERLINE_MASK").copied();
            let want_mask = (((1u64 << width) - 1) << lsb) as i128;
            if shift != Some(lsb as i128) {
                problems.push(format!(
                    "GHOSTTY_STYLE_UNDERLINE_SHIFT is {shift:?}, manifest lsb is {lsb}"
                ));
            }
            if mask != Some(want_mask) {
                problems.push(format!(
                    "GHOSTTY_STYLE_UNDERLINE_MASK is {mask:?}, manifest says {want_mask}"
                ));
            }
        } else {
            let c_name = format!("GHOSTTY_STYLE_FLAG_{}", name.to_uppercase());
            if consts.get(&c_name).copied() != Some(1i128 << lsb) {
                problems.push(format!(
                    "{c_name} is {:?}, manifest lsb {lsb}",
                    consts.get(&c_name)
                ));
            }
        }
    }
    if size_of::<GhosttyStyleFlags>() as u64 != flags["size"].as_u64().unwrap() {
        problems.push("GhosttyStyleFlags: size differs".to_owned());
    }
    let cell = manifest.ty("GhosttyCell").expect("GhosttyCell");
    if size_of::<GhosttyCell>() as u64 != cell["size"].as_u64().unwrap() {
        problems.push("GhosttyCell: size differs".to_owned());
    }
    assert!(
        problems.is_empty(),
        "packed type mismatches:\n  {}",
        problems.join("\n  ")
    );
}

#[test]
fn constants_mirroring_enum_members_match_the_manifest() {
    let classified = classify();
    assert!(
        classified.from_manifest > 300,
        "only {} constants matched a member",
        classified.from_manifest
    );
    assert!(
        classified.problems.is_empty(),
        "constant mismatches:\n  {}",
        classified.problems.join("\n  ")
    );
}
