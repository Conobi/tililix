//! The golden dump's file name and its one-line header.

/// The golden of Unicode 18.0.0, relative to the repository root.
pub const GOLDEN_FILE: &str = "crates/tililix-engine/tests/data/ghostty-props-18.0.0.rle";

/// The parsed `# ghostty-props v1 ...` line.
#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    /// `ghostty` (dumped from Ghostty's compiled table) or `engine` (see the bump procedure).
    pub source: String,
    /// Ghostty commit the dump was taken from (`source=ghostty` only).
    pub ghostty: Option<String>,
    /// The uucode package the table was built from (`source=ghostty` only).
    pub uucode: Option<String>,
    /// Unicode version.
    pub ucd: String,
    /// sha256 of the body after the header line.
    pub body_sha256: String,
}

/// The header line (without its newline) and the body after it.
pub fn split(bytes: &[u8]) -> Result<(&str, &[u8]), String> {
    let end = bytes
        .iter()
        .position(|&b| b == b'\n')
        .ok_or("no header line")?;
    let line = std::str::from_utf8(&bytes[..end]).map_err(|e| e.to_string())?;
    Ok((line, &bytes[end + 1..]))
}

/// Parses the header line.
pub fn parse_header(line: &str) -> Result<Header, String> {
    let rest = line
        .strip_prefix("# ghostty-props v1 ")
        .ok_or("not a ghostty-props v1 header")?;
    let field = |key: &str| {
        rest.split(' ')
            .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
            .map(str::to_string)
    };
    Ok(Header {
        source: field("source").ok_or("no source")?,
        ghostty: field("ghostty"),
        uucode: field("uucode"),
        ucd: field("ucd").ok_or("no ucd")?,
        body_sha256: field("body-sha256").ok_or("no body-sha256")?,
    })
}
