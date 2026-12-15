//! The golden's header agrees with the tables and with its own body.

use std::fs;

use xtask::fetch::sha256_hex;
use xtask::gen_unicode::{repo_root, TABLES_FILE};
use xtask::golden::{parse_header, split, GOLDEN_FILE};
use xtask::tables;

const UUCODE: &str = "uucode-0.2.0-ZZjBPm6FVgBcY-79AHV8ckQj86z0JwOyVyj89VeZrEiv";

#[test]
fn golden_header_matches_the_tables() {
    let root = repo_root();
    let bytes = fs::read(root.join(GOLDEN_FILE)).unwrap_or_else(|e| panic!("{GOLDEN_FILE}: {e}"));
    let (line, body) = split(&bytes).expect("a header line");
    let header = parse_header(line).expect("a valid header");
    let tables_source = fs::read_to_string(root.join(TABLES_FILE)).expect("tables.rs");
    let tables_header = tables::parse_header(&tables_source).expect("tables header");
    assert_eq!(
        header.ucd, tables_header.unicode,
        "the golden and the table name different Unicode versions"
    );
    assert!(
        GOLDEN_FILE.ends_with(&format!("-{}.rle", header.ucd)),
        "the file name carries the version"
    );
    assert_eq!(
        header.body_sha256,
        sha256_hex(body),
        "the body was edited after the dump"
    );
    match header.source.as_str() {
        "ghostty" => {
            let commit = header.ghostty.expect("a ghostty commit");
            assert!(
                commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
                "{commit}"
            );
            assert_eq!(header.uucode.as_deref(), Some(UUCODE));
        }
        "engine" => {}
        other => panic!("unknown source `{other}`"),
    }
}

#[test]
fn a_header_without_its_fields_is_rejected() {
    assert!(parse_header("# something else").is_err());
    assert!(parse_header("# ghostty-props v1 source=ghostty ucd=18.0.0").is_err());
    let ok =
        parse_header("# ghostty-props v1 source=engine ucd=18.0.0 body-sha256=ab").expect("ok");
    assert_eq!((ok.ghostty, ok.uucode), (None, None));
}
