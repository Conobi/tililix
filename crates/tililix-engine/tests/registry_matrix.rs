//! The committed matrix (one TSV line per registry row) must equal the registry.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::parser::{SeqKind, Spec, Support, REGISTRY};

fn render() -> String {
    let mut out = String::from("kind\tkey\tid\tspec\tsupport\tcaps\tdoc\n");
    for d in REGISTRY {
        let kind = match d.kind {
            SeqKind::C0 => "C0",
            SeqKind::Esc => "ESC",
            SeqKind::Csi => "CSI",
            SeqKind::Osc => "OSC",
            SeqKind::Dcs => "DCS",
            SeqKind::Apc => "APC",
        };
        let leader = d
            .leader
            .map(|b| (b as char).to_string())
            .unwrap_or_default();
        let inter: String = d.intermediates.iter().map(|b| *b as char).collect();
        let key = match d.kind {
            SeqKind::C0 | SeqKind::Osc => format!("{}", d.final_or_number),
            _ => format!("{leader}{inter}{}", d.final_or_number as u8 as char),
        };
        let spec = match d.spec {
            Spec::Ecma48 => "ECMA-48".to_string(),
            Spec::Dec => "DEC".to_string(),
            Spec::Xterm => "xterm".to_string(),
            Spec::Kitty => "kitty".to_string(),
            Spec::Ext(s) => format!("ext:{s}"),
        };
        let support = match d.support {
            Support::Supported => "supported".to_string(),
            Support::ParsedIgnored(why) => format!("ignored:{why}"),
            Support::Unsupported => "unsupported".to_string(),
        };
        out.push_str(&format!(
            "{kind}\t{key}\t{}\t{spec}\t{support}\t{}\t{}\n",
            d.id,
            d.caps.join(","),
            d.doc
        ));
    }
    out
}

#[test]
fn registry_and_matrix_in_sync() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/sequence-matrix.tsv"
    );
    let fresh = render();
    if std::env::var_os("TILILIX_BLESS").is_some() {
        std::fs::write(path, &fresh).expect("write the matrix");
        return;
    }
    let committed = std::fs::read_to_string(path)
        .expect("tests/data/sequence-matrix.tsv; bless with TILILIX_BLESS=1");
    assert_eq!(committed, fresh, "stale matrix: rerun with TILILIX_BLESS=1");
}

/// Writes a Markdown table to `$TILILIX_MATRIX_MD`; run by hand to refresh the git-ignored docs copy.
#[test]
#[ignore = "writes a file on request"]
fn render_markdown_matrix() {
    let Some(path) = std::env::var_os("TILILIX_MATRIX_MD") else {
        return;
    };
    let mut md = String::from(
        "| kind | key | id | spec | support | caps | doc |\n|---|---|---|---|---|---|---|\n",
    );
    for line in render().lines().skip(1) {
        md.push_str(&format!("| {} |\n", line.replace('\t', " | ")));
    }
    std::fs::write(path, md).expect("write markdown");
}
