//! Rewrites the bundled symbolic icons so GTK 4.20 draws them correctly.
//!
//! Shared by `build.rs` (which bakes the result into the gresource) and the
//! unit tests (which check it), hence no dependency on the crate.
//!
//! GTK 4.20's built-in symbolic-SVG parser ignores `viewBox`: it clips to
//! `(0, 0, width, height)` and draws path coordinates as raw user units, so a
//! Material icon (`viewBox="80 -880 800 800"`) renders blank or cropped.
//! GTK 4.22 honours the viewBox. The one form both read the same way is a
//! `0 0 16 16` viewBox with the scale and offset on each drawing element
//! (a transform on a wrapping `<g>` is ignored by 4.20).

/// Elements that paint; each gets the transform.
const DRAWING: [&str; 7] = [
    "path", "circle", "rect", "ellipse", "line", "polyline", "polygon",
];

/// Edge of the normalised canvas, the size symbolic icons are drawn for.
const SIZE: f64 = 16.0;

/// Returns `svg` with a `0 0 16 16` canvas and `transform="matrix(k 0 0 k tx ty)"`
/// on every drawing element, path data untouched.
///
/// # Errors
/// A message naming the problem for a non-square or missing `viewBox`, an
/// existing `transform`, a `<g>` or `<use>`: better a failed build than a
/// silently wrong icon.
pub fn normalise(svg: &str) -> Result<String, String> {
    if svg.contains("transform=") {
        return Err("has a transform attribute".into());
    }
    let root_at = svg.find("<svg").ok_or("no <svg> root")?;
    let root_end = root_at + svg[root_at..].find('>').ok_or("unterminated <svg>")?;
    let root = &svg[root_at..root_end];
    let view_box = attr(root, "viewBox").ok_or("no viewBox")?;
    let nums: Vec<f64> = view_box
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| format!("unparsable viewBox {view_box:?}"))?;
    let [x0, y0, w, h] = nums[..] else {
        return Err(format!("viewBox {view_box:?} is not four numbers"));
    };
    if w <= 0.0 || (w - h).abs() > 1e-9 {
        return Err(format!("viewBox {view_box:?} is not square"));
    }
    let k = SIZE / w;
    let matrix = format!(
        "transform=\"matrix({} 0 0 {} {} {})\"",
        num(k),
        num(k),
        num(-x0 * k),
        num(-y0 * k)
    );

    let mut out = String::with_capacity(svg.len() + 64);
    out.push_str(&svg[..root_at]);
    out.push_str("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"");
    let mut rest = &svg[root_end..];
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        rest = &rest[lt..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").ok_or("unterminated comment")? + 3;
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let name: String = rest[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        match name.as_str() {
            "g" | "use" | "defs" | "symbol" => return Err(format!("has a <{name}>")),
            n if DRAWING.contains(&n) => {
                let head = 1 + name.len();
                out.push_str(&rest[..head]);
                out.push(' ');
                out.push_str(&matrix);
                rest = &rest[head..];
                continue;
            }
            _ => {}
        }
        out.push('<');
        rest = &rest[1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Value of `name="…"` inside one tag, matched on a whole attribute name.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let from = tag.find(&key)? + key.len();
    Some(&tag[from..from + tag[from..].find('"')?])
}

/// Shortest decimal form, without float noise (`0.02`, not `0.020000000000000004`).
fn num(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sources() -> Vec<(String, String)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/scalable/actions");
        let mut v: Vec<_> = std::fs::read_dir(dir)
            .expect("icon dir")
            .flatten()
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read_to_string(e.path()).expect("svg"),
                )
            })
            .collect();
        v.sort();
        assert!(v.len() >= 25, "icon sources went missing");
        v
    }

    fn assert_normalised(name: &str, svg: &str) {
        assert!(
            svg.contains("width=\"16\" height=\"16\" viewBox=\"0 0 16 16\""),
            "{name}: canvas is not 16x16"
        );
        let drawing = svg.matches("<path").count();
        assert!(drawing > 0, "{name}: no path");
        assert_eq!(
            svg.matches("transform=\"matrix(").count(),
            drawing,
            "{name}: a drawing element lacks its transform"
        );
    }

    #[test]
    fn every_source_icon_normalises() {
        for (name, svg) in sources() {
            let out = normalise(&svg).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_normalised(&name, &out);
        }
    }

    #[test]
    fn material_viewbox_becomes_scale_and_offset() {
        let out = normalise(
            r#"<svg xmlns="x" width="16" height="16" viewBox="80 -880 800 800"><path d="M0 0"/></svg>"#,
        )
        .unwrap();
        assert!(out.contains(r#"<path transform="matrix(0.02 0 0 0.02 -1.6 17.6)" d="M0 0"/>"#));
    }

    #[test]
    fn unsafe_inputs_fail_loudly() {
        let svg = |root: &str, body: &str| format!("<svg {root}>{body}</svg>");
        let sq = r#"viewBox="0 0 24 24""#;
        assert!(normalise(&svg(r#"viewBox="0 0 24 20""#, "<path d=\"\"/>")).is_err());
        assert!(normalise(&svg("", "<path d=\"\"/>")).is_err());
        assert!(normalise(&svg(sq, "<g><path d=\"\"/></g>")).is_err());
        assert!(normalise(&svg(sq, "<path transform=\"scale(2)\" d=\"\"/>")).is_err());
    }

    /// What ships in the binary, not just what the function could produce.
    #[test]
    fn compiled_in_icons_are_normalised() {
        use gtk4::gio;
        gio::resources_register_include!("tililix.gresource").expect("resources register");
        for (name, _) in sources() {
            let path = format!("/tililix/icons/scalable/actions/{name}");
            let data = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let svg = std::str::from_utf8(&data).expect("utf8");
            assert_normalised(&name, svg);
        }
    }
}
