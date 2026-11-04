//! Untrusted shader text, checked before it reaches the GL compiler: size, encoding, the
//! `#version`/`#extension` lines the prefix owns, the identifier prefix of our helpers, and for
//! a file with the `#pragma tililix` marker its pragmas and functions. Syntax, a missing entry
//! point or a redeclared uniform are left to the compiler's log.

use std::borrow::Cow;

use sha2::{Digest, Sha256};
use tililix_i18n::{gettext_in, gettext_in_f, Lang};

use super::tililix::{
    BufferPrecision, BufferSize, BufferSpec, CellAgeSpec, ImageFormat, ShaderImage,
    TililixFunction, TililixFunctions, TililixLayout, MAX_BUFFER_SIDE, MAX_IMAGES, MAX_IMAGE_SIDE,
};
use crate::types::{CauseSet, CellCause};

/// Largest accepted shader file (Ghostty reads at most this much).
pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;

/// Identifiers starting with this belong to the prefix's helpers. A Tililix file may not use
/// `##`, so it cannot build such a name; a Ghostty file still can (its compile then fails and
/// the log says why). The check prevents accidental collisions: it is not a security boundary.
pub const RESERVED_PREFIX: &str = "_tl_";

/// Most bytes of an offending identifier a `Reserved` error repeats.
const SHOWN_IDENT_BYTES: usize = 64;

/// Validated shader text, its SHA-256 and what the checks found; only `validate` builds one.
/// Shared as `Arc`.
#[derive(PartialEq, Eq)]
pub struct ShaderSource {
    text: String,
    sha256: [u8; 32],
    defines_normalize: bool,
    tililix: Option<TililixLayout>,
    pragma_lines: Vec<(usize, usize)>,
    images: Vec<ShaderImage>,
}

impl ShaderSource {
    /// The file's text, byte for byte as read.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// SHA-256 of the text: programs are shared by content, whatever the path.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// The source defines (not calls, not declares) a function `normalize`. GLSL ES forbids
    /// overloading a built-in, so the ES prefix then renames it.
    pub fn defines_normalize(&self) -> bool {
        self.defines_normalize
    }

    /// `Some` for a file with the marker: the layout `validate` found. `None` is a Ghostty
    /// shader, whatever its functions are called.
    pub fn tililix(&self) -> Option<&TililixLayout> {
        self.tililix.as_ref()
    }

    /// Physical lines (first, last; 1-based) of each `#pragma tililix…` logical line, in file
    /// order; empty for a Ghostty shader. Assembly blanks them.
    pub(crate) fn pragma_lines(&self) -> &[(usize, usize)] {
        &self.pragma_lines
    }

    /// The `#pragma tililix image`s of a marked file, in declaration order (texture units 13
    /// and 14); empty for a Ghostty shader.
    pub fn images(&self) -> &[ShaderImage] {
        &self.images
    }
}

/// Length, hash prefix and what the checks found: the text itself may be 4 MiB.
impl std::fmt::Debug for ShaderSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = &self.sha256;
        f.debug_struct("ShaderSource")
            .field("len", &self.text.len())
            .field(
                "sha256",
                &format_args!("{:02x}{:02x}{:02x}{:02x}…", s[0], s[1], s[2], s[3]),
            )
            .field("defines_normalize", &self.defines_normalize)
            .field("tililix", &self.tililix)
            .field("images", &self.images)
            .finish()
    }
}

/// Why a shader file was refused before compiling. Lines are physical lines, 1-based.
/// `message` follows the file's label in shader notices and the Shaders list.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SourceError {
    TooLarge,
    NotUtf8 {
        line: usize,
    },
    Nul {
        line: usize,
    },
    Empty,
    VersionDirective {
        line: usize,
    },
    ExtensionDirective {
        line: usize,
    },
    Reserved {
        line: usize,
        ident: String,
    },
    MarkerAfterCode {
        line: usize,
    },
    DuplicateMarker {
        line: usize,
    },
    UnknownPragma {
        line: usize,
        word: String,
    },
    BadBuffer {
        line: usize,
    },
    BufferTooLarge {
        line: usize,
    },
    BufferTwice {
        line: usize,
    },
    BufferWithoutFunction {
        line: usize,
        name: char,
    },
    BadCellAge {
        line: usize,
    },
    CellAgeTwice {
        line: usize,
    },
    MainImageInTililix {
        line: usize,
    },
    NoTililixFunction,
    BadImage {
        line: usize,
    },
    ImageName {
        line: usize,
        name: String,
    },
    ImageTooLarge {
        line: usize,
    },
    ImageTwice {
        line: usize,
    },
    TooManyImages {
        line: usize,
    },
    ImageUndeclared {
        line: usize,
    },
    BadImageData {
        line: usize,
    },
    BadImagePalette {
        line: usize,
    },
    ImagePaletteLength {
        line: usize,
        colours: usize,
    },
    ImageIndex {
        line: usize,
        index: usize,
        colours: usize,
    },
    ImageDataLength {
        line: usize,
        got: usize,
        expected: usize,
    },
}

impl SourceError {
    /// The reason, lowercase (it follows a label), in `lang`. GLSL words stay as written.
    pub fn message(&self, lang: Lang) -> String {
        match self {
            // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. MiB is the binary megabyte unit.
            Self::TooLarge => gettext_in(lang, "larger than 4 MiB"),
            Self::NotUtf8 { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The shader file is not UTF-8 text. {line}: line number, e.g. `12`.
                "line {line}: not UTF-8",
                &[("line", line)],
            ),
            Self::Nul { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The file holds a NUL character, which text cannot. Keep NUL as written. {line}: line number, e.g. `12`.
                "line {line}: NUL byte",
                &[("line", line)],
            ),
            // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The file holds no code.
            Self::Empty => gettext_in(lang, "empty or comments only"),
            Self::VersionDirective { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep #version as written: a GLSL directive. {line}: line number, e.g. `12`.
                "line {line}: #version is set by Tililix",
                &[("line", line)],
            ),
            Self::ExtensionDirective { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep #extension as written: a GLSL directive. {line}: line number, e.g. `12`.
                "line {line}: #extension is not allowed",
                &[("line", line)],
            ),
            Self::Reserved { line, ident } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. {line}: line number, e.g. `12`. {ident}: the GLSL identifier from the file, e.g. `_tl_time`. {prefix}: the GLSL name prefix kept for Tililix’s own code, e.g. `_tl_`.
                "line {line}: `{ident}` uses the reserved prefix {prefix}",
                &[("line", line), ("ident", ident), ("prefix", &RESERVED_PREFIX)],
            ),
            Self::MarkerAfterCode { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep #pragma tililix as written: a shader directive. {line}: line number, e.g. `12`.
                "line {line}: #pragma tililix must come before the first line of code",
                &[("line", line)],
            ),
            Self::DuplicateMarker { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep #pragma tililix as written: a shader directive. {line}: line number, e.g. `12`.
                "line {line}: #pragma tililix appears twice",
                &[("line", line)],
            ),
            Self::UnknownPragma { line, word } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep #pragma tililix as written: a shader directive. {line}: line number, e.g. `12`. {word}: the unknown word from the file, e.g. `bufer`.
                "line {line}: unknown #pragma tililix `{word}`",
                &[("line", line), ("word", word)],
            ),
            Self::BadBuffer { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep everything after “expected” as written: it is the directive’s syntax. {line}: line number, e.g. `12`.
                "line {line}: expected #pragma tililix buffer A–D [size pane|WxH] [precision 16|32]",
                &[("line", line)],
            ),
            Self::BufferTooLarge { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. A shader buffer with a fixed size is too big. Keep 512×512 as written: width × height in pixels. {line}: line number, e.g. `12`.
                "line {line}: a fixed buffer is at most 512×512",
                &[("line", line)],
            ),
            Self::BufferTwice { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. A shader buffer (A to D) is declared on two lines. {line}: line number, e.g. `12`.
                "line {line}: this buffer is declared twice",
                &[("line", line)],
            ),
            Self::BufferWithoutFunction { line, name } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The function name after “but” is GLSL code: keep it as written. {line}: line number, e.g. `12`. {name}: the buffer letter, A to D, e.g. `A`.
                "line {line}: buffer {name} is declared but buffer{name}() is not defined",
                &[("line", line), ("name", name)],
            ),
            Self::BadCellAge { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep everything after “expected” as written: it is the directive’s syntax. {line}: line number, e.g. `12`.
                "line {line}: expected #pragma tililix cell-age SECONDS (0 < SECONDS ≤ 10) \
                 [written|typed|scrolled|swap|pasted]…",
                &[("line", line)],
            ),
            Self::CellAgeTwice { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep #pragma tililix cell-age as written: a shader directive. {line}: line number, e.g. `12`.
                "line {line}: #pragma tililix cell-age appears twice",
                &[("line", line)],
            ),
            Self::MainImageInTililix { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep mainImage as written: a GLSL function name. {line}: line number, e.g. `12`.
                "line {line}: a Tililix shader cannot define mainImage",
                &[("line", line)],
            ),
            // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Keep the function names as written: GLSL code.
            Self::NoTililixFunction => gettext_in(lang, "a Tililix shader needs background(), moveLetter(), warp(), cursor() or front()"),
            Self::BadImage { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Everything after “expected” is the directive’s syntax: keep it as written, translating only the word “or”. {line}: line number, e.g. `12`.
                "line {line}: expected #pragma tililix image NAME size WxH format r8|rgba8|indexed, or image NAME palette|data …",
                &[("line", line)],
            ),
            Self::ImageName { line, name } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The image name in the file is a word GLSL or Tililix already uses. {line}: line number, e.g. `12`. {name}: the name from the file, e.g. `texture`.
                "line {line}: `{name}` cannot name an image (a GLSL or Tililix name)",
                &[("line", line), ("name", name)],
            ),
            Self::ImageTooLarge { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. A shader image is too big. Keep 512×512 as written: width × height in pixels. {line}: line number, e.g. `12`.
                "line {line}: an image is at most 512×512",
                &[("line", line)],
            ),
            Self::ImageTwice { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. A shader image's size line appears twice. {line}: line number, e.g. `12`.
                "line {line}: this image is declared twice",
                &[("line", line)],
            ),
            Self::TooManyImages { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The shader declares more images than allowed. {line}: line number, e.g. `12`.
                "line {line}: a shader holds at most 2 images",
                &[("line", line)],
            ),
            Self::ImageUndeclared { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Image pixels or colours come before the line that gives the image's size. {line}: line number, e.g. `12`.
                "line {line}: image data or palette before the image's size line",
                &[("line", line)],
            ),
            Self::BadImageData { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. Image pixels are written in a wrong form. Keep “base64” and “A–Z a–z 0–9 + -” as written. {line}: line number, e.g. `12`.
                "line {line}: image data is one run of hex digits, an even count per line, or of base64 (A–Z a–z 0–9 + -) for an indexed image",
                &[("line", line)],
            ),
            Self::BadImagePalette { line } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. An image's colour list is written in a wrong form or place. Keep RRGGBB as written: a colour format. {line}: line number, e.g. `12`.
                "line {line}: a palette is RRGGBB hex colours, one space apart, on an indexed image before its data",
                &[("line", line)],
            ),
            Self::ImagePaletteLength { line, colours } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. An image's colour list has too few or too many colours. {line}: line number, e.g. `12`. {colours}: how many colours the file gives, e.g. `300`.
                "line {line}: a palette holds 2 to 256 colours, not {colours}",
                &[("line", line), ("colours", colours)],
            ),
            Self::ImageIndex {
                line,
                index,
                colours,
            } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. A pixel names a colour the image's colour list does not have. {line}: line number, e.g. `12`. {index}: the colour number from the file, counted from 0, e.g. `9`. {colours}: how many colours the list has, e.g. `8`.
                "line {line}: palette index {index} is past the palette's {colours} colours",
                &[("line", line), ("index", index), ("colours", colours)],
            ),
            Self::ImageDataLength {
                line,
                got,
                expected,
            } => gettext_in_f(
                lang,
                // Translators: [error] Shader notice and Preferences › Shaders list. Follows “<file>: ”. The image has fewer or more pixels than its size says. {line}: line number, e.g. `12`. {got}: how many bytes the file gives, e.g. `1000`. {expected}: how many the size needs, e.g. `1024`.
                "line {line}: the image data holds {got} bytes, its size needs {expected}",
                &[("line", line), ("got", got), ("expected", expected)],
            ),
        }
    }
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Lang::English))
    }
}

/// Linear, never panics; `bytes` longer than `MAX_SOURCE_BYTES` → `TooLarge`. Checks run in
/// this order: size, UTF-8, NUL, then one pass over the tokens (the first offending token or
/// `#pragma tililix` line wins), then emptiness, then a marked file's whole-file rules. A
/// `Reserved` or `UnknownPragma` error repeats at most 64 bytes of the word.
pub fn validate(bytes: Vec<u8>) -> Result<ShaderSource, SourceError> {
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(SourceError::TooLarge);
    }
    let text = String::from_utf8(bytes).map_err(|e| SourceError::NotUtf8 {
        line: line_at(e.as_bytes(), e.utf8_error().valid_up_to()),
    })?;
    if let Some(at) = text.bytes().position(|b| b == 0) {
        return Err(SourceError::Nul {
            line: line_at(text.as_bytes(), at),
        });
    }
    let found = check(text.as_bytes())?;
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&Sha256::digest(text.as_bytes()));
    Ok(ShaderSource {
        text,
        sha256,
        defines_normalize: found.defines_normalize,
        tililix: found.tililix,
        pragma_lines: found.pragma_lines,
        images: found.images,
    })
}

/// 1-based physical line of byte `offset`: LF, CR LF and a lone CR each end a line.
fn line_at(bytes: &[u8], offset: usize) -> usize {
    let head = &bytes[..offset.min(bytes.len())];
    1 + head
        .iter()
        .enumerate()
        .filter(|&(i, &b)| b == b'\n' || (b == b'\r' && bytes.get(i + 1) != Some(&b'\n')))
        .count()
}

/// What the pass over the tokens found in an accepted file.
struct Findings {
    defines_normalize: bool,
    tililix: Option<TililixLayout>,
    pragma_lines: Vec<(usize, usize)>,
    images: Vec<ShaderImage>,
}

/// Every token check in one pass, the line checks between logical lines, then the whole-file
/// rules.
fn check(text: &[u8]) -> Result<Findings, SourceError> {
    let spliced = splice(text);
    let mut tokens = Tokens::new(&spliced);
    let mut checker = Checker::default();
    for token in tokens.by_ref() {
        if token.starts_line {
            checker.end_line(token.ended)?;
        }
        checker.feed(token)?;
    }
    checker.end_line(tokens.line_end())?;
    checker.finish()
}

/// Stands for one removed backslash-newline in spliced text (a real NUL is refused before).
const JOIN: u8 = 0;

/// Each backslash-newline (`\` LF, `\` CR LF or `\` CR) replaced by one `JOIN`, as the GLSL
/// preprocessor splices lines before anything else. Borrows when there is no backslash.
fn splice(text: &[u8]) -> Cow<'_, [u8]> {
    if !text.contains(&b'\\') {
        return Cow::Borrowed(text);
    }
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while let Some(&byte) = text.get(at) {
        let skip = match (byte, text.get(at + 1), text.get(at + 2)) {
            (b'\\', Some(&b'\n'), _) => 2,
            (b'\\', Some(&b'\r'), Some(&b'\n')) => 3,
            (b'\\', Some(&b'\r'), _) => 2,
            _ => 0,
        };
        if skip > 0 {
            out.push(JOIN);
            at += skip;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    Cow::Owned(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ident,
    Number,
    Punct(u8),
}

/// One significant token: comments and whitespace skipped, joins removed from its text.
#[derive(Debug, Clone)]
struct Token<'a> {
    kind: Kind,
    text: Cow<'a, [u8]>,
    /// Physical line of its first byte, 1-based.
    line: usize,
    /// First token of its logical line (only whitespace and comments before it).
    starts_line: bool,
    /// When `starts_line`: physical line where the previous logical line ended.
    ended: usize,
    /// Nothing (no space, comment or line end) separates it from the previous token.
    glued: bool,
}

/// The tokens of spliced text, in order, in one pass.
struct Tokens<'a> {
    text: &'a [u8],
    at: usize,
    line: usize,
    starts_line: bool,
    /// Physical line of the newline that ended the last logical line holding a token.
    ended_at: usize,
    /// Where the last token ended.
    last_end: usize,
}

impl<'a> Tokens<'a> {
    fn new(text: &'a [u8]) -> Self {
        Self {
            text,
            at: 0,
            line: 1,
            starts_line: true,
            ended_at: 0,
            last_end: 0,
        }
    }

    /// Whether `at` is a line end: LF, or a CR not followed by LF.
    fn ends_line(&self, at: usize) -> bool {
        match self.text.get(at) {
            Some(b'\n') => true,
            Some(b'\r') => self.text.get(at + 1) != Some(&b'\n'),
            _ => false,
        }
    }

    /// Whether only joins lie between the previous token and `start`; records `end`.
    fn glue(&mut self, start: usize, end: usize) -> bool {
        let glued = self.text[self.last_end..start].iter().all(|&b| b == JOIN);
        self.last_end = end;
        glued
    }

    /// Last physical line of the logical line the text ends in.
    fn line_end(&self) -> usize {
        if self.starts_line {
            self.ended_at
        } else {
            self.line
        }
    }

    /// The first byte at or after `from` that is not a `JOIN`, with its index.
    fn peek_past_joins(&self, from: usize) -> Option<(u8, usize)> {
        let rest = self.text.get(from..)?;
        let skip = rest.iter().position(|&b| b != JOIN)?;
        Some((rest[skip], from + skip))
    }

    /// Adds the `JOIN`s in `from..to` to the line count (skipped bytes still end lines).
    fn count_joins(&mut self, from: usize, to: usize) {
        self.line += self.text[from..to].iter().filter(|&&b| b == JOIN).count();
    }

    /// From the first `/` of `//` up to (not through) the line end.
    fn skip_line_comment(&mut self) {
        while let Some(&b) = self.text.get(self.at) {
            if self.ends_line(self.at) {
                return;
            }
            if b == JOIN {
                self.line += 1;
            }
            self.at += 1;
        }
    }

    /// From a `/` whose `*` sits at `star` through the closing `*/`, or to the end of the
    /// text. Lines inside are counted; the comment never ends a logical line.
    fn skip_block_comment(&mut self, star: usize) {
        self.count_joins(self.at + 1, star);
        let mut at = star + 1;
        while let Some(&b) = self.text.get(at) {
            match b {
                JOIN => self.line += 1,
                _ if self.ends_line(at) => self.line += 1,
                b'*' => {
                    if let Some((b'/', slash)) = self.peek_past_joins(at + 1) {
                        self.count_joins(at + 1, slash);
                        self.at = slash + 1;
                        return;
                    }
                }
                _ => {}
            }
            at += 1;
        }
        self.at = at;
    }

    /// An identifier (`[A-Za-z0-9_]` and non-ASCII characters, so a word shows whole) or a
    /// number (also `.`) starting at `self.at`.
    fn word(&mut self, kind: Kind) -> Token<'a> {
        let continues = |b: u8| {
            b.is_ascii_alphanumeric()
                || b == b'_'
                || b >= 0x80
                || (kind == Kind::Number && b == b'.')
        };
        let (start, line, starts_line) = (self.at, self.line, self.starts_line);
        let mut end = start + 1;
        let mut joined = false;
        while let Some(&b) = self.text.get(end) {
            if b == JOIN {
                joined = true;
                self.line += 1;
            } else if !continues(b) {
                break;
            }
            end += 1;
        }
        self.at = end;
        self.starts_line = false;
        let glued = self.glue(start, end);
        let all: &'a [u8] = self.text;
        let raw = &all[start..end];
        let text = if joined {
            Cow::Owned(raw.iter().copied().filter(|&b| b != JOIN).collect())
        } else {
            Cow::Borrowed(raw)
        };
        Token {
            kind,
            text,
            line,
            starts_line,
            ended: self.ended_at,
            glued,
        }
    }

    /// The one-byte punctuation token at `self.at`.
    fn single(&mut self, kind: Kind) -> Token<'a> {
        let all: &'a [u8] = self.text;
        let glued = self.glue(self.at, self.at + 1);
        let token = Token {
            kind,
            text: Cow::Borrowed(&all[self.at..self.at + 1]),
            line: self.line,
            starts_line: self.starts_line,
            ended: self.ended_at,
            glued,
        };
        self.at += 1;
        self.starts_line = false;
        token
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let byte = *self.text.get(self.at)?;
            match byte {
                JOIN => {
                    self.line += 1;
                    self.at += 1;
                }
                _ if self.ends_line(self.at) => {
                    if !self.starts_line {
                        self.ended_at = self.line;
                    }
                    self.line += 1;
                    self.starts_line = true;
                    self.at += 1;
                }
                b' ' | b'\t' | b'\r' | 0x0b | 0x0c => self.at += 1,
                b'/' => match self.peek_past_joins(self.at + 1) {
                    Some((b'/', _)) => self.skip_line_comment(),
                    Some((b'*', star)) => self.skip_block_comment(star),
                    _ => return Some(self.single(Kind::Punct(b'/'))),
                },
                b'_' | b'a'..=b'z' | b'A'..=b'Z' | 0x80..=0xff => {
                    return Some(self.word(Kind::Ident))
                }
                b'0'..=b'9' => return Some(self.word(Kind::Number)),
                b'.' if self.text.get(self.at + 1).is_some_and(u8::is_ascii_digit) => {
                    return Some(self.word(Kind::Number))
                }
                other => return Some(self.single(Kind::Punct(other))),
            }
        }
    }
}

/// A definition the checker looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Defined {
    Normalize,
    MainImage,
    Tililix(TililixFunction),
}

/// Where a candidate definition stands; the last `usize` of each state is its name's line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Definition {
    #[default]
    Idle,
    /// A type-like identifier then the name.
    Named(Defined, usize),
    /// Inside its parameter list, at this paren depth.
    Params(Defined, usize, usize),
    /// The list closed: a `{` next makes it a definition.
    Closed(Defined, usize),
}

/// Either name outside comments (directives included) means the shader reads the cell grid.
const GRID_NAMES: [&[u8]; 2] = [b"tililixCell", b"tililixGrid"];

/// Names that turn on cell ages, and so the grid; matched like `GRID_NAMES`. `tililixNowMs`
/// is not one: the clock alone needs no bookkeeping.
const AGE_NAMES: [&[u8]; 6] = [
    b"tililixCellAge",
    b"tililixCellCause",
    b"tililixTypedCount",
    b"tililixTypedCells",
    b"tililixTypedCell",
    b"tililixTypedAge",
];

/// Identifiers that may precede `normalize(` in a statement (so it is a call).
const NOT_TYPES: [&[u8]; 4] = [b"return", b"else", b"case", b"do"];

/// Most tokens of a directive kept for the `#pragma tililix` rules: a full buffer pragma has
/// 9, a full cell-age pragma 12 (`# pragma tililix cell - age 1.5` and five cause words).
const PRAGMA_TOKENS: usize = 12;

/// The per-token checks of `validate`, fed in order, with `end_line` between logical lines.
#[derive(Default)]
struct Checker<'a> {
    any: bool,
    in_directive: bool,
    /// Line of a directive's `#`, until the token after it.
    hash_line: Option<usize>,
    /// Previous token outside directives.
    prev: Option<Token<'a>>,
    definition: Definition,
    /// `{` minus `}` outside directives.
    braces: usize,
    functions: TililixFunctions,
    uses_grid: bool,
    uses_age: bool,
    defines_normalize: bool,
    /// The current directive's first `PRAGMA_TOKENS` tokens; `overflow` when it had more.
    directive: Vec<Token<'a>>,
    overflow: bool,
    /// The text after `#pragma tililix image NAME data|palette`, any length: each token's
    /// text, a space before each one not glued to the token before it.
    payload: Vec<u8>,
    /// Physical line of the current logical line's first token.
    line_start: usize,
    /// A code line (anything but a `#pragma tililix…` line) started before.
    code_seen: bool,
    marker: bool,
    /// Line of the previous token when it was a `#`.
    after_hash: Option<usize>,
    /// Each buffer pragma's spec and line, A to D.
    buffers: [Option<(BufferSpec, usize)>; 4],
    /// The cell-age pragma, once seen.
    cell_age: Option<CellAgeSpec>,
    pragma_lines: Vec<(usize, usize)>,
    /// Each image pragma's declaration and the data so far, in declaration order.
    images: Vec<PendingImage>,
}

/// An image whose data lines are still being read.
struct PendingImage {
    name: String,
    /// Line of its size pragma.
    line: usize,
    size: (u32, u32),
    /// The uploaded format: `Rgba8` for an indexed image.
    format: ImageFormat,
    texels: Vec<u8>,
    /// Texel bytes the size and format ask for.
    expected: usize,
    /// `Some` for `format indexed`: its data is base64 palette indices, not hex texels.
    indexed: Option<Indexed>,
}

/// What an image's `format` word declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    /// Texels of this format, as hex.
    Hex(ImageFormat),
    /// A palette, then its indices packed MSB-first, as base64; expanded to sRGB `Rgba8`.
    Indexed,
}

/// The decoding state of an indexed image: its palette grows until the first data line
/// freezes it, then each base64 character feeds 6 bits and every full index becomes a texel.
#[derive(Default)]
struct Indexed {
    colours: Vec<[u8; 3]>,
    /// Bits per index, ceil(log2(colours)); 0 until the first data line.
    bits: u32,
    /// Bytes of packed indices the size asks for; set with `bits`.
    bytes: usize,
    /// Base64 characters read.
    chars: usize,
    /// The low `pending` bits of `acc` are read and not yet used.
    acc: u32,
    pending: u32,
}

impl Indexed {
    /// Fixes the palette (2..=256 colours) and with it the index width, the first time.
    fn freeze(&mut self, line: usize, texels: usize) -> Result<(), SourceError> {
        let colours = self.colours.len();
        if self.bits == 0 {
            if !(2..=256).contains(&colours) {
                return Err(SourceError::ImagePaletteLength { line, colours });
            }
            self.bits = usize::BITS - (colours - 1).leading_zeros();
            self.bytes = (texels * self.bits as usize).div_ceil(8);
        }
        Ok(())
    }

    /// Decodes the base64 `text` of one data line into opaque RGBA `out` texels, up to
    /// `expected` bytes; bits past the last index are padding.
    fn data(
        &mut self,
        line: usize,
        text: &[u8],
        expected: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), SourceError> {
        if !text.iter().all(|&c| sextet(c).is_some()) {
            return Err(SourceError::BadImageData { line });
        }
        self.freeze(line, expected / 4)?;
        let chars = self.chars + text.len();
        if chars > base64_len(self.bytes) {
            return Err(SourceError::ImageDataLength {
                line,
                got: (chars * 6).div_ceil(8),
                expected: self.bytes,
            });
        }
        self.chars = chars;
        for value in text.iter().filter_map(|&c| sextet(c)) {
            // At most 7 bits wait before these 6 arrive: 14 bits hold them.
            self.acc = (self.acc << 6 | value) & 0x3fff;
            self.pending += 6;
            while self.pending >= self.bits && out.len() < expected {
                self.pending -= self.bits;
                let index = (self.acc >> self.pending) as usize & ((1 << self.bits) - 1);
                let [r, g, b] = *self.colours.get(index).ok_or(SourceError::ImageIndex {
                    line,
                    index,
                    colours: self.colours.len(),
                })?;
                out.extend([r, g, b, 0xff]);
            }
        }
        Ok(())
    }
}

/// Unpadded base64 characters holding `bytes` bytes.
fn base64_len(bytes: usize) -> usize {
    (bytes * 4).div_ceil(3)
}

/// The 6-bit value of a base64 character, alphabet `A–Z a–z 0–9 + -`: standard base64 with
/// `-` for `/`, so no `//` or `/*` (a comment to the tokenizer) can appear in the data.
fn sextet(c: u8) -> Option<u32> {
    let value = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'-' => 63,
        _ => return None,
    };
    Some(u32::from(value))
}

impl PendingImage {
    fn new(name: String, line: usize, size: (u32, u32), encoding: Encoding) -> Self {
        let (format, indexed) = match encoding {
            Encoding::Hex(format) => (format, None),
            Encoding::Indexed => (ImageFormat::Rgba8, Some(Indexed::default())),
        };
        let expected = size.0 as usize * size.1 as usize * format.bytes_per_texel();
        Self {
            name,
            line,
            size,
            format,
            texels: Vec::with_capacity(expected),
            expected,
            indexed,
        }
    }

    /// Appends the colours of a `palette` line; `payload` as `Checker::payload` holds it.
    fn palette(&mut self, line: usize, payload: &[u8]) -> Result<(), SourceError> {
        let bad = SourceError::BadImagePalette { line };
        let Some(indexed) = self.indexed.as_mut().filter(|indexed| indexed.bits == 0) else {
            return Err(bad);
        };
        let words = payload.strip_prefix(b" ").ok_or(bad.clone())?;
        let mut colours = Vec::new();
        for word in words.split(|&b| b == b' ') {
            let [r1, r2, g1, g2, b1, b2] = word else {
                return Err(bad);
            };
            if !word.iter().all(u8::is_ascii_hexdigit) {
                return Err(bad);
            }
            let byte = |high: &u8, low: &u8| nibble(*high) << 4 | nibble(*low);
            colours.push([byte(r1, r2), byte(g1, g2), byte(b1, b2)]);
        }
        let total = indexed.colours.len() + colours.len();
        if total > 256 {
            return Err(SourceError::ImagePaletteLength {
                line,
                colours: total,
            });
        }
        indexed.colours.extend(colours);
        Ok(())
    }

    /// Appends the texels of a `data` line, never past the image's size.
    fn data(&mut self, line: usize, payload: &[u8]) -> Result<(), SourceError> {
        let bad = SourceError::BadImageData { line };
        let text = payload.strip_prefix(b" ").ok_or(bad.clone())?;
        if let Some(indexed) = &mut self.indexed {
            return indexed.data(line, text, self.expected, &mut self.texels);
        }
        if text.len() % 2 != 0 || !text.iter().all(u8::is_ascii_hexdigit) {
            return Err(bad);
        }
        let got = self.texels.len() + text.len() / 2;
        if got > self.expected {
            return Err(SourceError::ImageDataLength {
                line,
                got,
                expected: self.expected,
            });
        }
        self.texels.extend(
            text.as_chunks::<2>()
                .0
                .iter()
                .map(|&[high, low]| nibble(high) << 4 | nibble(low)),
        );
        Ok(())
    }

    /// The decoded image, once every line was read and its data is complete.
    fn finish(mut self) -> Result<ShaderImage, SourceError> {
        let line = self.line;
        if let Some(indexed) = &mut self.indexed {
            indexed.freeze(line, self.expected / 4)?;
            if indexed.chars != base64_len(indexed.bytes) {
                return Err(SourceError::ImageDataLength {
                    line,
                    got: indexed.chars * 6 / 8,
                    expected: indexed.bytes,
                });
            }
        } else if self.texels.len() != self.expected {
            return Err(SourceError::ImageDataLength {
                line,
                got: self.texels.len(),
                expected: self.expected,
            });
        }
        Ok(ShaderImage::new(
            self.name,
            self.size,
            self.format,
            self.texels,
        ))
    }
}

impl<'a> Checker<'a> {
    fn feed(&mut self, token: Token<'a>) -> Result<(), SourceError> {
        self.any = true;
        let directive_line = if token.starts_line {
            self.in_directive = token.kind == Kind::Punct(b'#');
            self.hash_line = self.in_directive.then_some(token.line);
            self.line_start = token.line;
            self.code_seen |= !self.in_directive;
            None
        } else {
            self.hash_line.take()
        };
        let hash = token.kind == Kind::Punct(b'#');
        let pasted = self
            .after_hash
            .filter(|_| self.marker && hash && token.glued);
        self.after_hash = hash.then_some(token.line);
        if let Some(line) = pasted {
            // `##` could build a name with the reserved prefix, so a Tililix file may not paste.
            return Err(SourceError::Reserved {
                line,
                ident: "##".to_owned(),
            });
        }
        if token.kind == Kind::Ident {
            if let Some(line) = directive_line {
                match &*token.text {
                    b"version" => return Err(SourceError::VersionDirective { line }),
                    b"extension" => return Err(SourceError::ExtensionDirective { line }),
                    _ => {}
                }
            }
            if token.text.starts_with(RESERVED_PREFIX.as_bytes()) {
                return Err(reserved(&token));
            }
            if GRID_NAMES.contains(&&*token.text) {
                self.uses_grid = true;
            }
            if AGE_NAMES.contains(&&*token.text) {
                self.uses_age = true;
            }
        }
        if !self.in_directive {
            self.step_definition(&token)?;
            self.prev = Some(token);
        } else if is_payload_head(&self.directive) {
            if !token.glued {
                self.payload.push(b' ');
            }
            self.payload.extend_from_slice(&token.text);
        } else if self.directive.len() < PRAGMA_TOKENS {
            self.directive.push(token);
        } else {
            self.overflow = true;
        }
        Ok(())
    }

    /// Closes the logical line that ended on physical line `end`: a `#pragma tililix…` line is
    /// checked and its span kept for assembly; any other directive is code.
    fn end_line(&mut self, end: usize) -> Result<(), SourceError> {
        if !std::mem::take(&mut self.in_directive) {
            return Ok(());
        }
        let mut directive = std::mem::take(&mut self.directive);
        let mut payload = std::mem::take(&mut self.payload);
        let overflow = std::mem::take(&mut self.overflow);
        let result = match tililix_words(&directive) {
            Some(words) => {
                self.pragma_lines.push((self.line_start, end));
                self.pragma(self.line_start, words, overflow, &payload)
            }
            None => {
                self.code_seen = true;
                Ok(())
            }
        };
        directive.clear();
        self.directive = directive;
        payload.clear();
        self.payload = payload;
        result
    }

    /// One `#pragma tililix…` line: the marker (once, before any code), else a buffer or
    /// cell-age or image pragma at file scope after it; an unknown word fails wherever it
    /// is. The cell-age pragma also needs to come before any code.
    fn pragma(
        &mut self,
        line: usize,
        words: &[Token<'a>],
        overflow: bool,
        payload: &[u8],
    ) -> Result<(), SourceError> {
        let Some((word, rest)) = words.split_first() else {
            return if self.marker {
                Err(SourceError::DuplicateMarker { line })
            } else if self.code_seen {
                Err(SourceError::MarkerAfterCode { line })
            } else {
                self.marker = true;
                Ok(())
            };
        };
        let known = matches!(&*word.text, b"buffer" | b"cell" | b"image");
        if known && !self.marker {
            return Err(SourceError::MarkerAfterCode { line });
        }
        match &*word.text {
            b"cell" => {
                if self.code_seen || self.braces > 0 {
                    return Err(SourceError::BadCellAge { line });
                }
                if self.cell_age.is_some() {
                    return Err(SourceError::CellAgeTwice { line });
                }
                self.cell_age = Some(cell_age_pragma(line, words, overflow)?);
                Ok(())
            }
            b"buffer" if self.braces > 0 => Err(SourceError::BadBuffer { line }),
            b"buffer" => {
                let (index, spec) = buffer_pragma(line, rest, overflow)?;
                if self.buffers[index].is_some() {
                    return Err(SourceError::BufferTwice { line });
                }
                self.buffers[index] = Some((spec, line));
                Ok(())
            }
            b"image" if self.braces > 0 => Err(SourceError::BadImage { line }),
            b"image" => self.image(line, rest, overflow, payload),
            _ => Err(unknown_pragma(line, word)),
        }
    }

    /// `NAME size WxH format F` (options in either order, each once) declares an image;
    /// `NAME palette …` and `NAME data …` append to a declared one.
    fn image(
        &mut self,
        line: usize,
        words: &[Token<'a>],
        overflow: bool,
        payload: &[u8],
    ) -> Result<(), SourceError> {
        let bad = SourceError::BadImage { line };
        let [name, key, options @ ..] = words else {
            return Err(bad);
        };
        if name.kind != Kind::Ident {
            return Err(bad);
        }
        if matches!(&*key.text, b"data" | b"palette") {
            let image = self
                .images
                .iter_mut()
                .find(|image| image.name.as_bytes() == &*name.text)
                .ok_or(SourceError::ImageUndeclared { line })?;
            return if &*key.text == b"data" {
                image.data(line, payload)
            } else {
                image.palette(line, payload)
            };
        }
        let (size, encoding) = image_options(line, key, options, overflow)?;
        if refused_image_name(&name.text) {
            return Err(SourceError::ImageName {
                line,
                name: cut(&name.text),
            });
        }
        if self
            .images
            .iter()
            .any(|image| image.name.as_bytes() == &*name.text)
        {
            return Err(SourceError::ImageTwice { line });
        }
        if self.images.len() >= MAX_IMAGES {
            return Err(SourceError::TooManyImages { line });
        }
        self.images.push(PendingImage::new(
            String::from_utf8_lossy(&name.text).into_owned(),
            line,
            size,
            encoding,
        ));
        Ok(())
    }

    /// Whole-file results once every line ended.
    fn finish(self) -> Result<Findings, SourceError> {
        if !self.any {
            return Err(SourceError::Empty);
        }
        let tililix = if self.marker {
            Some(self.layout()?)
        } else {
            None
        };
        let images = self
            .images
            .into_iter()
            .map(PendingImage::finish)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Findings {
            defines_normalize: self.defines_normalize,
            tililix,
            pragma_lines: self.pragma_lines,
            images,
        })
    }

    /// A marked file's layout: every buffer pragma needs its function (the earliest such
    /// pragma is reported), at least one function draws, a buffer function without a pragma
    /// gets the defaults.
    fn layout(&self) -> Result<TililixLayout, SourceError> {
        let missing = TililixFunction::BUFFERS
            .into_iter()
            .zip(self.buffers)
            .zip(['A', 'B', 'C', 'D'])
            .filter_map(|((function, pragma), name)| {
                let (_, line) = pragma.filter(|_| !self.functions.has(function))?;
                Some((line, name))
            })
            .min();
        if let Some((line, name)) = missing {
            return Err(SourceError::BufferWithoutFunction { line, name });
        }
        if !TililixFunction::DRAWING
            .into_iter()
            .any(|f| self.functions.has(f))
        {
            return Err(SourceError::NoTililixFunction);
        }
        let buffers = std::array::from_fn(|i| match self.buffers[i] {
            Some((spec, _)) => Some(spec),
            None => self
                .functions
                .has(TililixFunction::BUFFERS[i])
                .then_some(BufferSpec::DEFAULT),
        });
        Ok(TililixLayout {
            functions: self.functions,
            buffers,
            uses_grid: self.uses_grid || self.uses_age || self.cell_age.is_some(),
            uses_age: self.uses_age || self.cell_age.is_some(),
            cell_age: self.cell_age,
        })
    }

    /// Advances the definition matcher (type, name, balanced parameter list, `{`) and the brace
    /// depth. Directives never reach it, so a `#define` body is not a definition.
    fn step_definition(&mut self, token: &Token<'a>) -> Result<(), SourceError> {
        let punct = |c: u8| token.kind == Kind::Punct(c);
        self.definition = match self.definition {
            Definition::Named(d, line) if punct(b'(') => Definition::Params(d, line, 1),
            Definition::Params(d, line, n) if punct(b'(') => Definition::Params(d, line, n + 1),
            Definition::Params(d, line, 1) if punct(b')') => Definition::Closed(d, line),
            Definition::Params(d, line, n) if punct(b')') => Definition::Params(d, line, n - 1),
            Definition::Params(d, line, n) => Definition::Params(d, line, n),
            Definition::Closed(d, line) if punct(b'{') => {
                self.defined(d, line)?;
                Definition::Idle
            }
            _ => self
                .names_a_definition(token)
                .map_or(Definition::Idle, |d| Definition::Named(d, token.line)),
        };
        if punct(b'{') {
            self.braces += 1;
        } else if punct(b'}') {
            self.braces = self.braces.saturating_sub(1);
        }
        Ok(())
    }

    /// What `token` would define after a type-like identifier; Tililix functions and
    /// `mainImage` count at file scope only.
    fn names_a_definition(&self, token: &Token<'a>) -> Option<Defined> {
        let after_type = self
            .prev
            .as_ref()
            .is_some_and(|p| p.kind == Kind::Ident && !NOT_TYPES.contains(&&*p.text));
        if token.kind != Kind::Ident || !after_type {
            return None;
        }
        match &*token.text {
            b"normalize" => Some(Defined::Normalize),
            _ if self.braces > 0 => None,
            b"mainImage" => Some(Defined::MainImage),
            name => TililixFunction::from_name(name).map(Defined::Tililix),
        }
    }

    /// A definition's `{` was reached.
    fn defined(&mut self, defined: Defined, line: usize) -> Result<(), SourceError> {
        match defined {
            Defined::Normalize => self.defines_normalize = true,
            Defined::MainImage if self.marker => {
                return Err(SourceError::MainImageInTililix { line })
            }
            Defined::MainImage => {}
            Defined::Tililix(function) => self.functions.insert(function),
        }
        Ok(())
    }
}

/// Whether `directive` is `#pragma tililix image NAME data|palette`, so the rest of its line
/// is a payload of any length.
fn is_payload_head(directive: &[Token<'_>]) -> bool {
    directive.len() == 6
        && matches!(
            tililix_words(directive),
            Some([image, _, key]) if &*image.text == b"image"
                && matches!(&*key.text, b"data" | b"palette")
        )
}

/// The words after `# pragma tililix` when `directive` is such a line.
fn tililix_words<'t, 'a>(directive: &'t [Token<'a>]) -> Option<&'t [Token<'a>]> {
    match directive {
        [_, pragma, tililix, words @ ..]
            if &*pragma.text == b"pragma" && &*tililix.text == b"tililix" =>
        {
            Some(words)
        }
        _ => None,
    }
}

/// `NAME option*` after `buffer`: the buffer index (A = 0) and its spec. Each option at most
/// once; defaults `size pane`, `precision 16`.
fn buffer_pragma(
    line: usize,
    words: &[Token<'_>],
    overflow: bool,
) -> Result<(usize, BufferSpec), SourceError> {
    let bad = SourceError::BadBuffer { line };
    let Some((name, mut options)) = words.split_first().filter(|_| !overflow) else {
        return Err(bad);
    };
    let index = match &*name.text {
        b"A" => 0,
        b"B" => 1,
        b"C" => 2,
        b"D" => 3,
        _ => return Err(bad),
    };
    let (mut size, mut precision) = (None, None);
    while let [key, value, rest @ ..] = options {
        match (&*key.text, &*value.text) {
            (b"size", b"pane") if size.is_none() => size = Some(BufferSize::Pane),
            (b"size", _) if size.is_none() => {
                let (width, height) = fixed_size(value, MAX_BUFFER_SIDE).map_err(|e| match e {
                    SizeError::Malformed => bad.clone(),
                    SizeError::TooLarge => SourceError::BufferTooLarge { line },
                })?;
                size = Some(BufferSize::Fixed { width, height });
            }
            (b"precision", b"16") if precision.is_none() => precision = Some(BufferPrecision::Half),
            (b"precision", b"32") if precision.is_none() => precision = Some(BufferPrecision::Full),
            _ => return Err(bad),
        }
        options = rest;
    }
    if !options.is_empty() {
        return Err(bad);
    }
    Ok((
        index,
        BufferSpec {
            size: size.unwrap_or(BufferSize::Pane),
            precision: precision.unwrap_or(BufferPrecision::Half),
        },
    ))
}

/// Why a `WxH` size word was refused.
enum SizeError {
    Malformed,
    TooLarge,
}

/// `WxH` as one number token, each side decimal without sign or leading zero and at most
/// `max`.
fn fixed_size(value: &Token<'_>, max: u32) -> Result<(u32, u32), SizeError> {
    let side = |digits: &[u8]| -> Result<u32, SizeError> {
        if digits.first().is_none_or(|&d| d == b'0') || !digits.iter().all(u8::is_ascii_digit) {
            return Err(SizeError::Malformed);
        }
        digits
            .iter()
            .try_fold(0u32, |v, &d| {
                v.checked_mul(10)?.checked_add(u32::from(d - b'0'))
            })
            .filter(|&v| v <= max)
            .ok_or(SizeError::TooLarge)
    };
    if value.kind != Kind::Number {
        return Err(SizeError::Malformed);
    }
    let mut parts = value.text.splitn(2, |&b| b == b'x');
    let (Some(width), Some(height)) = (parts.next(), parts.next()) else {
        return Err(SizeError::Malformed);
    };
    Ok((side(width)?, side(height)?))
}

/// The `size` and `format` options of an image declaration, `key` first; both required,
/// each once.
fn image_options(
    line: usize,
    key: &Token<'_>,
    rest: &[Token<'_>],
    overflow: bool,
) -> Result<((u32, u32), Encoding), SourceError> {
    let bad = SourceError::BadImage { line };
    if overflow {
        return Err(bad);
    }
    let (mut size, mut format) = (None, None);
    let mut options = std::iter::once(key).chain(rest);
    while let Some(key) = options.next() {
        let value = options.next().ok_or_else(|| bad.clone())?;
        match &*key.text {
            b"size" if size.is_none() => {
                size = Some(fixed_size(value, MAX_IMAGE_SIDE).map_err(|e| match e {
                    SizeError::Malformed => bad.clone(),
                    SizeError::TooLarge => SourceError::ImageTooLarge { line },
                })?);
            }
            b"format" if format.is_none() => {
                format = Some(match &*value.text {
                    b"indexed" => Encoding::Indexed,
                    name => Encoding::Hex(ImageFormat::from_name(name).ok_or_else(|| bad.clone())?),
                });
            }
            _ => return Err(bad),
        }
    }
    size.zip(format).ok_or(bad)
}

/// A hex digit's value; pre: `digit.is_ascii_hexdigit()`.
fn nibble(digit: u8) -> u8 {
    match digit {
        b'0'..=b'9' => digit - b'0',
        b'a'..=b'f' => digit - b'a' + 10,
        _ => digit.wrapping_sub(b'A').wrapping_add(10),
    }
}

/// Words an image may not take: GLSL keywords and reserved words, built-in functions, and the
/// names Ghostty's and Tililix's preludes declare. `refused_image_name` adds the prefixes.
#[rustfmt::skip]
const NOT_IMAGE_NAMES: &[&str] = &[
    // Keywords and reserved words (GLSL 3.30 and ES 3.00).
    "attribute", "const", "uniform", "varying", "layout", "centroid", "flat", "smooth",
    "noperspective", "patch", "sample", "break", "continue", "do", "for", "while", "switch",
    "case", "default", "if", "else", "subroutine", "in", "out", "inout", "float", "double",
    "int", "void", "bool", "true", "false", "invariant", "precise", "discard", "return", "mat2",
    "mat3", "mat4", "mat2x2", "mat2x3", "mat2x4", "mat3x2", "mat3x3", "mat3x4", "mat4x2",
    "mat4x3", "mat4x4", "vec2", "vec3", "vec4", "ivec2", "ivec3", "ivec4", "bvec2", "bvec3",
    "bvec4", "uint", "uvec2", "uvec3", "uvec4", "dvec2", "dvec3", "dvec4", "lowp", "mediump",
    "highp", "precision", "sampler1D", "sampler2D", "sampler3D", "samplerCube",
    "sampler1DShadow", "sampler2DShadow", "samplerCubeShadow", "sampler1DArray",
    "sampler2DArray", "sampler1DArrayShadow", "sampler2DArrayShadow", "isampler1D",
    "isampler2D", "isampler3D", "isamplerCube", "isampler1DArray", "isampler2DArray",
    "usampler1D", "usampler2D", "usampler3D", "usamplerCube", "usampler1DArray",
    "usampler2DArray", "sampler2DRect", "sampler2DRectShadow", "isampler2DRect",
    "usampler2DRect", "samplerBuffer", "isamplerBuffer", "usamplerBuffer", "sampler2DMS",
    "isampler2DMS", "usampler2DMS", "sampler2DMSArray", "isampler2DMSArray",
    "usampler2DMSArray", "struct", "common", "partition", "active", "asm", "class", "union",
    "enum", "typedef", "template", "this", "packed", "resource", "goto", "inline", "noinline",
    "volatile", "public", "static", "extern", "external", "interface", "long", "short", "half",
    "fixed", "unsigned", "superp", "input", "output", "hvec2", "hvec3", "hvec4", "fvec2",
    "fvec3", "fvec4", "sampler3DRect", "filter", "sizeof", "cast", "namespace", "using",
    "defined",
    // Built-in functions.
    "radians", "degrees", "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh",
    "asinh", "acosh", "atanh", "pow", "exp", "log", "exp2", "log2", "sqrt", "inversesqrt",
    "abs", "sign", "floor", "trunc", "round", "roundEven", "ceil", "fract", "mod", "modf", "min",
    "max", "clamp", "mix", "step", "smoothstep", "isnan", "isinf", "floatBitsToInt",
    "floatBitsToUint", "intBitsToFloat", "uintBitsToFloat", "fma", "packSnorm2x16",
    "unpackSnorm2x16", "packUnorm2x16", "unpackUnorm2x16", "packHalf2x16", "unpackHalf2x16",
    "length", "distance", "dot", "cross", "normalize", "faceforward", "reflect", "refract",
    "matrixCompMult", "outerProduct", "transpose", "determinant", "inverse", "lessThan",
    "lessThanEqual", "greaterThan", "greaterThanEqual", "equal", "notEqual", "any", "all",
    "not", "textureSize", "texture", "textureProj", "textureLod", "textureOffset",
    "texelFetch", "texelFetchOffset", "textureProjOffset", "textureLodOffset",
    "textureProjLod", "textureProjLodOffset", "textureGrad", "textureGradOffset",
    "textureProjGrad", "textureProjGradOffset", "dFdx", "dFdy", "fwidth", "texture2D",
    // Names the preludes and wrappers declare.
    "main", "mainImage", "Globals", "iResolution", "iTime", "iTimeDelta", "iFrameRate",
    "iFrame", "iChannelTime", "iChannelResolution", "iMouse", "iDate", "iSampleRate",
    "iCurrentCursor", "iPreviousCursor", "iCurrentCursorColor", "iPreviousCursorColor",
    "iCurrentCursorStyle", "iPreviousCursorStyle", "iCursorVisible", "iTimeCursorChange",
    "iTimeFocus", "iFocus", "iPalette", "iBackgroundColor", "iForegroundColor", "iCursorColor",
    "iCursorText", "iSelectionForegroundColor", "iSelectionBackgroundColor", "iChannel0",
    "iChannel1", "iChannel2", "iChannel3", "BufferA", "BufferB", "BufferC", "BufferD",
];

/// A name an image may not take: not a plain ASCII identifier, a GLSL or prelude word, a
/// Tililix function, or a reserved spelling (`gl_…`, `…__…`, `tililix…` in any case,
/// `CURSORSTYLE_…`). `_tl_…` fails earlier, as any identifier does.
fn refused_image_name(name: &[u8]) -> bool {
    let plain = name
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_');
    !plain
        || name.starts_with(b"gl_")
        || name.windows(2).any(|pair| pair == b"__")
        || name.len() >= 7 && name[..7].eq_ignore_ascii_case(b"tililix")
        || name.starts_with(b"CURSORSTYLE_")
        || TililixFunction::from_name(name).is_some()
        || NOT_IMAGE_NAMES.iter().any(|word| word.as_bytes() == name)
}

/// `cell - age SECONDS [cause]…` (the words after `#pragma tililix`): each cause word at most
/// once, none meaning all five. Anything else is `BadCellAge`.
fn cell_age_pragma(
    line: usize,
    words: &[Token<'_>],
    overflow: bool,
) -> Result<CellAgeSpec, SourceError> {
    let bad = || SourceError::BadCellAge { line };
    let [cell, dash, age, seconds, names @ ..] = words else {
        return Err(bad());
    };
    if overflow || &*cell.text != b"cell" || dash.kind != Kind::Punct(b'-') || &*age.text != b"age"
    {
        return Err(bad());
    }
    let settle_ms = seconds_ms(seconds).ok_or_else(bad)?;
    let mut causes = CauseSet::default();
    for name in names {
        let cause = match &*name.text {
            b"written" => CellCause::Written,
            b"typed" => CellCause::Typed,
            b"scrolled" => CellCause::Scrolled,
            b"swap" => CellCause::Swap,
            b"pasted" => CellCause::Pasted,
            _ => return Err(bad()),
        };
        if causes.contains(cause) {
            return Err(bad());
        }
        causes.insert(cause);
    }
    Ok(CellAgeSpec {
        settle_ms,
        causes: if causes.is_empty() {
            CauseSet::ALL
        } else {
            causes
        },
    })
}

/// SECONDS as ms: digits, then optionally `.` and 1–3 digits; no sign or exponent; within
/// 0 < SECONDS ≤ 10. None otherwise, overflow included.
fn seconds_ms(token: &Token<'_>) -> Option<u32> {
    if token.kind != Kind::Number {
        return None;
    }
    let text = &*token.text;
    let (whole, fraction) = match text.iter().position(|&b| b == b'.') {
        Some(dot) => (&text[..dot], &text[dot + 1..]),
        None => (text, &b""[..]),
    };
    let digits = |d: &[u8]| d.iter().all(u8::is_ascii_digit);
    let dotted = whole.len() < text.len();
    if whole.is_empty() || !digits(whole) || !digits(fraction) {
        return None;
    }
    if dotted && !(1..=3).contains(&fraction.len()) {
        return None;
    }
    let number = |d: &[u8]| {
        d.iter().try_fold(0u32, |v, &b| {
            v.checked_mul(10)?.checked_add(u32::from(b - b'0'))
        })
    };
    let scale = [1_000, 100, 10, 1][fraction.len()];
    let ms = number(whole)?
        .checked_mul(1_000)?
        .checked_add(number(fraction)?.checked_mul(scale)?)?;
    (1..=10_000).contains(&ms).then_some(ms)
}

/// At most 64 bytes of `text`, cut on a character boundary, `…` when cut; control and
/// format characters dropped.
fn cut(text: &[u8]) -> String {
    let mut end = text.len().min(SHOWN_IDENT_BYTES);
    while end < text.len() && end > 0 && (0x80..0xc0).contains(&text[end]) {
        end -= 1;
    }
    let mut out = crate::text::display_safe(&String::from_utf8_lossy(&text[..end]));
    if end < text.len() {
        out.push('…');
    }
    out
}

/// The error for a `#pragma tililix` word this version does not know.
fn unknown_pragma(line: usize, word: &Token<'_>) -> SourceError {
    SourceError::UnknownPragma {
        line,
        word: cut(&word.text),
    }
}

/// The error for an identifier with the reserved prefix, cut to 64 bytes plus `…`. Every
/// identifier outside comments counts, `#error`/`#pragma` text included: an accepted
/// over-rejection, since the check guards against collisions only.
fn reserved(token: &Token<'_>) -> SourceError {
    SourceError::Reserved {
        line: token.line,
        ident: cut(&token.text),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;
    use sha2::{Digest, Sha256};

    use super::{validate, ShaderSource, SourceError, MAX_SOURCE_BYTES};

    #[test]
    fn source_errors_render_english_by_default() {
        let e = SourceError::VersionDirective { line: 1 };
        assert_eq!(e.to_string(), "line 1: #version is set by Tililix");
        let b = SourceError::BufferWithoutFunction { line: 3, name: 'A' };
        assert_eq!(
            b.message(tililix_i18n::Lang::English),
            "line 3: buffer A is declared but bufferA() is not defined"
        );
    }
    use crate::clock::thread_cpu_time;
    use crate::shader::tililix::{
        BufferPrecision, BufferSize, BufferSpec, CellAgeSpec, ImageFormat, TililixFunction,
        TililixLayout,
    };
    use crate::types::{CauseSet, CellCause};

    fn check(text: &str) -> Result<ShaderSource, SourceError> {
        validate(text.as_bytes().to_vec())
    }

    fn reserved(line: usize, ident: &str) -> Result<ShaderSource, SourceError> {
        Err(SourceError::Reserved {
            line,
            ident: ident.to_owned(),
        })
    }

    fn line_of(error: &SourceError) -> Option<usize> {
        match error {
            SourceError::NotUtf8 { line }
            | SourceError::Nul { line }
            | SourceError::VersionDirective { line }
            | SourceError::ExtensionDirective { line }
            | SourceError::Reserved { line, .. }
            | SourceError::MarkerAfterCode { line }
            | SourceError::DuplicateMarker { line }
            | SourceError::UnknownPragma { line, .. }
            | SourceError::BadBuffer { line }
            | SourceError::BufferTooLarge { line }
            | SourceError::BufferTwice { line }
            | SourceError::BadCellAge { line }
            | SourceError::CellAgeTwice { line }
            | SourceError::BufferWithoutFunction { line, .. }
            | SourceError::MainImageInTililix { line }
            | SourceError::BadImage { line }
            | SourceError::ImageName { line, .. }
            | SourceError::ImageTooLarge { line }
            | SourceError::ImageTwice { line }
            | SourceError::TooManyImages { line }
            | SourceError::ImageUndeclared { line }
            | SourceError::BadImageData { line }
            | SourceError::BadImagePalette { line }
            | SourceError::ImagePaletteLength { line, .. }
            | SourceError::ImageIndex { line, .. }
            | SourceError::ImageDataLength { line, .. } => Some(*line),
            SourceError::TooLarge | SourceError::Empty | SourceError::NoTililixFunction => None,
        }
    }

    const BODY: &str = "void mainImage(out vec4 c, in vec2 p) { c = vec4(0.0); }\n";

    /// A drawing function: completes a marked text.
    const DRAW: &str = "vec4 background(vec2 p, vec4 c) { return c; }\n";

    /// `head` then `DRAW`.
    fn marked(head: &str) -> Result<ShaderSource, SourceError> {
        check(&format!("{head}{DRAW}"))
    }

    fn layout(text: &str) -> TililixLayout {
        *check(text)
            .unwrap_or_else(|e| panic!("{text:?}: {e}"))
            .tililix()
            .expect("a marked file")
    }

    #[test]
    fn source_tililix_functions_are_found_at_file_scope_only() {
        let text = "#pragma tililix\n\
            vec2 moveLetter(ivec2 cell) { return vec2(0.0); }\n\
            highp vec2 warp(in vec2 p)\n{ return p; }\n\
            vec4 front(vec2 p, vec4 c) { vec4 background = c; return background; }\n\
            struct S { float cursor; };\n\
            vec4 cursor(vec2 p, vec4 c);\n\
            #define BG vec4 background(vec2 p, vec4 c) { return c; }\n";
        let found: Vec<TililixFunction> = layout(text).functions.iter().collect();
        assert_eq!(
            found,
            [
                TililixFunction::MoveLetter,
                TililixFunction::Warp,
                TililixFunction::Front
            ]
        );
        let buffers = layout(&format!(
            "#pragma tililix\nvec4 bufferB(vec2 p) {{ return vec4(0.0); }}\n{DRAW}"
        ))
        .buffers;
        assert!(buffers[0].is_none() && buffers[1].is_some() && buffers[2].is_none());
    }

    #[test]
    fn source_tililix_needs_a_drawing_function() {
        for text in [
            "#pragma tililix\nfloat helper(float x) { return x; }\n",
            "#pragma tililix\nvec4 bufferA(vec2 p) { return vec4(0.0); }\n",
            "#pragma tililix\nvec4 cursor(vec2 p, vec4 c);\n",
        ] {
            assert_eq!(check(text), Err(SourceError::NoTililixFunction), "{text:?}");
        }
        for name in ["moveLetter", "warp", "background", "cursor", "front"] {
            assert!(
                check(&format!("#pragma tililix\nvoid {name}() {{}}\n")).is_ok(),
                "{name}"
            );
        }
    }

    #[test]
    fn source_tililix_cannot_define_main_image() {
        assert_eq!(
            check(&format!(
                "#pragma tililix\n{DRAW}\nvoid mainImage(out vec4 c, in vec2 p)\n{{ c = vec4(0.0); }}\n"
            )),
            Err(SourceError::MainImageInTililix { line: 4 })
        );
        assert!(check(&format!(
            "#pragma tililix\n{DRAW}void f(vec4 c, vec2 p) {{ mainImage(c, p); }}\n"
        ))
        .is_ok());
    }

    #[test]
    fn source_tililix_uses_grid_when_a_grid_name_is_outside_comments() {
        let uses = |body: &str| layout(&format!("#pragma tililix\n{body}\n{DRAW}")).uses_grid;
        assert!(uses(
            "float f(ivec2 c) { return float(tililixCell(c).codepoint); }"
        ));
        assert!(uses(
            "uint g() { return texelFetch(tililixGrid, ivec2(0), 0).r; }"
        ));
        assert!(uses("#define GRID tililixGrid"));
        assert!(uses(
            "float h() { return float(tililix\\\nCell(ivec2(0)).codepoint); }"
        ));
        assert!(!uses("// tililixCell\n/* tililixGrid */"));
        assert!(!uses("ivec2 f(vec2 p) { return tililixCellAt(p); }"));
        assert!(!uses(
            "TililixCell f() { return TililixCell(0u, vec3(0.0), vec3(0.0), 0u, 0u); }"
        ));
    }

    fn spec(size: BufferSize, precision: BufferPrecision) -> Option<BufferSpec> {
        Some(BufferSpec { size, precision })
    }

    /// A marked file with `pragma` on line 2 and `bufferA()` defined.
    fn with_pragma(pragma: &str) -> Result<ShaderSource, SourceError> {
        check(&format!(
            "#pragma tililix\n{pragma}\nvec4 bufferA(vec2 p) {{ return vec4(0.0); }}\n{DRAW}"
        ))
    }

    #[test]
    fn source_tililix_buffer_pragmas_follow_the_grammar() {
        let text = format!(
            "#pragma tililix\n\
             #pragma tililix buffer A size 32x32 precision 32\n\
             #pragma tililix buffer B precision 16 size pane\n\
             #pragma tililix buffer D size 512x1\n\
             vec4 bufferA(vec2 p) {{ return vec4(0.0); }}\n\
             vec4 bufferB(vec2 p) {{ return vec4(0.0); }}\n\
             vec4 bufferC(vec2 p) {{ return vec4(0.0); }}\n\
             vec4 bufferD(vec2 p) {{ return vec4(0.0); }}\n{DRAW}"
        );
        assert_eq!(
            layout(&text).buffers,
            [
                spec(
                    BufferSize::Fixed {
                        width: 32,
                        height: 32
                    },
                    BufferPrecision::Full
                ),
                spec(BufferSize::Pane, BufferPrecision::Half),
                spec(BufferSize::Pane, BufferPrecision::Half),
                spec(
                    BufferSize::Fixed {
                        width: 512,
                        height: 1
                    },
                    BufferPrecision::Half
                ),
            ]
        );
        assert_eq!(
            layout(&format!("#pragma tililix\n{DRAW}")).buffers,
            [None; 4]
        );
        assert!(with_pragma("#pragma tililix buffer A size 1x1").is_ok());
        assert!(with_pragma("#pragma tililix buffer A \\\n size 8x8").is_ok());
    }

    #[test]
    fn source_tililix_bad_buffer_pragmas() {
        for pragma in [
            "#pragma tililix buffer",
            "#pragma tililix buffer E",
            "#pragma tililix buffer a",
            "#pragma tililix buffer A size",
            "#pragma tililix buffer A size 0x8",
            "#pragma tililix buffer A size 08x8",
            "#pragma tililix buffer A size 8x",
            "#pragma tililix buffer A size x8",
            "#pragma tililix buffer A size 8X8",
            "#pragma tililix buffer A size 8 x 8",
            "#pragma tililix buffer A size -8x8",
            "#pragma tililix buffer A size 8.5x8",
            "#pragma tililix buffer A size 8x8x8",
            "#pragma tililix buffer A size window",
            "#pragma tililix buffer A precision 8",
            "#pragma tililix buffer A precision half",
            "#pragma tililix buffer A size pane size pane",
            "#pragma tililix buffer A precision 16 precision 32",
            "#pragma tililix buffer A pane",
            "#pragma tililix buffer A B",
            "#pragma tililix buffer A size 8x8 precision 32 size 8x8 precision 32 size 8x8",
        ] {
            assert_eq!(
                with_pragma(pragma),
                Err(SourceError::BadBuffer { line: 2 }),
                "{pragma}"
            );
        }
    }

    #[test]
    fn source_tililix_fixed_buffers_are_at_most_512() {
        for pragma in [
            "#pragma tililix buffer A size 513x1",
            "#pragma tililix buffer A size 1x513",
            "#pragma tililix buffer A size 1000x1000",
            "#pragma tililix buffer A size 99999999999999x1",
        ] {
            assert_eq!(
                with_pragma(pragma),
                Err(SourceError::BufferTooLarge { line: 2 }),
                "{pragma}"
            );
        }
        assert!(with_pragma("#pragma tililix buffer A size 512x512").is_ok());
    }

    #[test]
    fn source_tililix_buffer_declared_twice() {
        assert_eq!(
            with_pragma("#pragma tililix buffer A\n\n#pragma tililix buffer A size 8x8"),
            Err(SourceError::BufferTwice { line: 4 })
        );
    }

    #[test]
    fn source_tililix_buffer_pragma_needs_its_function() {
        let text = format!(
            "#pragma tililix\n#pragma tililix buffer C\n#pragma tililix buffer B size 8x8\n{DRAW}"
        );
        assert_eq!(
            check(&text),
            Err(SourceError::BufferWithoutFunction { line: 2, name: 'C' })
        );
    }

    #[test]
    fn source_tililix_buffer_pragma_needs_the_marker_first() {
        assert_eq!(
            check(&format!(
                "#pragma tililix buffer A\n#pragma tililix\n{DRAW}"
            )),
            Err(SourceError::MarkerAfterCode { line: 1 })
        );
        let at_end = format!(
            "#pragma tililix\n{DRAW}vec4 bufferA(vec2 p) {{ return vec4(0.0); }}\n#pragma tililix buffer A"
        );
        assert_eq!(
            check(&at_end).expect("valid").pragma_lines(),
            [(1, 1), (4, 4)]
        );
    }

    #[test]
    fn source_tililix_refuses_token_pasting() {
        let pasted = |line| reserved(line, "##");
        assert_eq!(
            marked("#pragma tililix\n#define J(a, b) a##b\nfloat J(_tl, _x);\n"),
            pasted(2)
        );
        assert_eq!(
            marked("#pragma tililix\n\n#define J(a, b) a #\\\n# b\n"),
            pasted(3)
        );
        assert!(marked("#pragma tililix\n#define H(a) a # b\n").is_ok());
        assert!(marked("#pragma tililix\n#define H(a) a #/**/# b\n").is_ok());
        assert!(check("#define J(a, b) a##b\nfloat J(_tl, _x);\n").is_ok());
    }

    #[test]
    fn source_a_lone_carriage_return_ends_a_line() {
        assert_eq!(check("float a;\rfloat _tl_b;"), reserved(2, "_tl_b"));
        assert_eq!(check("a;\r\nb;\rc;\n_tl_d;"), reserved(4, "_tl_d"));
        assert_eq!(
            validate(b"a;\rb;\r\xff;".to_vec()),
            Err(SourceError::NotUtf8 { line: 3 })
        );
        assert_eq!(
            check("float a;\r#version 330\r"),
            Err(SourceError::VersionDirective { line: 2 })
        );
        assert_eq!(check("// c\rfloat _tl_e;"), reserved(2, "_tl_e"));
        assert_eq!(check("/* a\rb */ float _tl_f;"), reserved(2, "_tl_f"));
        assert_eq!(check("float a \\\r; float _tl_g;"), reserved(2, "_tl_g"));
        assert_eq!(
            marked("float a;\r#pragma tililix\r"),
            Err(SourceError::MarkerAfterCode { line: 2 })
        );
        let lines = |text: &str| check(text).expect("valid").pragma_lines().to_vec();
        assert_eq!(lines(&format!("// c\r#pragma tililix\r{DRAW}")), [(2, 2)]);
        assert_eq!(lines(&format!("#pragma \\\rtililix\r{DRAW}")), [(1, 2)]);
    }

    #[test]
    fn source_tililix_buffer_pragmas_stay_at_file_scope() {
        assert_eq!(
            check(&format!(
                "#pragma tililix\nvec4 bufferA(vec2 p) {{\n#pragma tililix buffer A\n\
                 return vec4(0.0); }}\n{DRAW}"
            )),
            Err(SourceError::BadBuffer { line: 3 })
        );
    }

    #[test]
    fn source_tililix_unknown_words_show_whole_characters() {
        let unknown = |line, word: &str| {
            Err(SourceError::UnknownPragma {
                line,
                word: word.to_owned(),
            })
        };
        assert_eq!(marked("#pragma tililix été\n"), unknown(1, "été"));
        assert_eq!(
            marked("#pragma tililix\n#pragma tililix wörd A\n"),
            unknown(2, "wörd")
        );
        let long = format!("#pragma tililix\n#pragma tililix a{}\n", "é".repeat(40));
        assert_eq!(marked(&long), unknown(2, &format!("a{}…", "é".repeat(31))));
        assert_eq!(check("float _tl_\u{202e}x;"), reserved(1, "_tl_x"));
    }

    #[test]
    fn source_tililix_marker_may_follow_comments_and_blank_lines() {
        for head in [
            "#pragma tililix\n",
            "// koi\n\n#pragma tililix\n",
            "/* a\n block */\n  \t\n# pragma  tililix // trailing comment\n",
            "#pragma \\\ntililix\n",
        ] {
            let source = marked(head).unwrap_or_else(|e| panic!("{head:?}: {e}"));
            assert!(source.tililix().is_some(), "{head:?}");
        }
    }

    #[test]
    fn source_tililix_marker_after_code_fails() {
        let after = |line| Err(SourceError::MarkerAfterCode { line });
        assert_eq!(marked("float a;\n#pragma tililix\n"), after(2));
        assert_eq!(marked("#define GAIN 2.0\n#pragma tililix\n"), after(2));
        assert_eq!(marked("#pragma once\n\n#pragma tililix\n"), after(3));
        assert_eq!(check(&format!("{DRAW}#pragma tililix\n")), after(2));
    }

    #[test]
    fn source_tililix_second_marker_fails() {
        let twice = |line| Err(SourceError::DuplicateMarker { line });
        assert_eq!(marked("#pragma tililix\n\n#pragma tililix\n"), twice(3));
        assert_eq!(
            check(&format!("#pragma tililix\n{DRAW}#pragma tililix\n")),
            twice(3)
        );
    }

    #[test]
    fn source_tililix_unknown_pragma_words_fail() {
        let unknown = |line, word: &str| {
            Err(SourceError::UnknownPragma {
                line,
                word: word.to_owned(),
            })
        };
        assert_eq!(
            marked("#pragma tililix\n#pragma tililix bufer A\n"),
            unknown(2, "bufer")
        );
        assert_eq!(marked("#pragma tililix grid\n"), unknown(1, "grid"));
        assert_eq!(
            marked("#pragma tililix\n#pragma tililix 42\n"),
            unknown(2, "42")
        );
        assert_eq!(
            marked("#pragma tililix\n#pragma tililix \u{7}\n"),
            unknown(2, "")
        );
        let long = format!("#pragma tililix\n#pragma tililix {}\n", "w".repeat(100));
        assert_eq!(marked(&long), unknown(2, &format!("{}…", "w".repeat(64))));
    }

    #[test]
    fn source_ghostty_files_have_no_layout() {
        let ghostty = check(
            "vec4 background(vec2 uv) { return texture(iChannel0, uv); }\n\
             void mainImage(out vec4 c, in vec2 p) { c = background(p / iResolution.xy); }\n",
        )
        .expect("a Ghostty shader");
        assert_eq!(ghostty.tililix(), None);
        assert!(ghostty.pragma_lines().is_empty());
        let other = check("#pragma tililixx\n#pragma optimize(off)\nfloat a;\n").expect("valid");
        assert_eq!(other.tililix(), None);
    }

    #[test]
    fn source_tililix_pragma_lines_span_whole_logical_lines() {
        let lines = |text: &str| check(text).expect("valid").pragma_lines().to_vec();
        assert_eq!(lines(&format!("// c\n#pragma tililix\n{DRAW}")), [(2, 2)]);
        assert_eq!(
            lines(&format!("#pragma \\\ntililix /* a\nb */\n\n{DRAW}")),
            [(1, 3)]
        );
        assert_eq!(
            lines(&format!("#pragma tililix // note\r\n{DRAW}")),
            [(1, 1)]
        );
    }

    #[test]
    fn source_empty_and_comment_only_files_are_empty() {
        for text in [
            "",
            "  \n\t\r\n",
            "// only a comment\n/* and\n another */\n",
            "\\\n",
        ] {
            assert_eq!(check(text), Err(SourceError::Empty), "{text:?}");
        }
    }

    #[test]
    fn source_size_limit_is_four_mebibytes() {
        let mut bytes = BODY.as_bytes().to_vec();
        bytes.resize(MAX_SOURCE_BYTES, b' ');
        assert!(validate(bytes.clone()).is_ok());
        bytes.push(b' ');
        assert_eq!(validate(bytes), Err(SourceError::TooLarge));
    }

    #[test]
    fn source_reports_the_line_of_bad_utf8_and_nul() {
        let mut bad = b"a;\nb;\nc;\nd;\ne;\nf;\ng\xff;\n".to_vec();
        assert_eq!(validate(bad.clone()), Err(SourceError::NotUtf8 { line: 7 }));
        bad = b"a;\nb;\nc\0;\n".to_vec();
        assert_eq!(validate(bad), Err(SourceError::Nul { line: 3 }));
    }

    #[test]
    fn source_rejects_version_and_extension_directives() {
        let version = |line| Err(SourceError::VersionDirective { line });
        assert_eq!(check("#version 330\n"), version(1));
        assert_eq!(check("/**/#version 330\n"), version(1));
        assert_eq!(check("\n\t# /* x */ version 330\n"), version(2));
        assert_eq!(check("#\\\nversion 330\n"), version(1));
        assert_eq!(
            check("\n  # extension GL_X : enable\n"),
            Err(SourceError::ExtensionDirective { line: 2 })
        );
        for accepted in [
            "// #version 330\nfloat a;",
            "/* #version 330 */ float a;",
            "float a; #version 330\n",
            "#define X 1 \\\n#version 330\n",
            "#versions\n",
        ] {
            assert!(check(accepted).is_ok(), "{accepted:?}");
        }
    }

    #[test]
    fn source_rejects_the_reserved_prefix() {
        assert_eq!(check("float _tl_x;"), reserved(1, "_tl_x"));
        assert_eq!(check("#define _tl_m 1\n"), reserved(1, "_tl_m"));
        assert_eq!(check("float v = a._tl_y;"), reserved(1, "_tl_y"));
        assert_eq!(check("float _t\\\nl_x;"), reserved(1, "_tl_x"));
        for accepted in [
            "float my_tl_x;",
            "// _tl_x\nfloat a;",
            "/* _tl_x */ float a;",
        ] {
            assert!(check(accepted).is_ok(), "{accepted:?}");
        }
        let long = format!("float _tl_{};", "a".repeat(1000));
        let shown = format!("_tl_{}…", "a".repeat(60));
        assert_eq!(check(&long), reserved(1, &shown));
    }

    #[test]
    fn source_token_pasting_is_not_caught() {
        assert!(check("#define J(a,b) a##b\nfloat J(_tl,_x);\n").is_ok());
    }

    #[test]
    fn source_lines_are_physical_across_continuations_comments_and_crlf() {
        assert_eq!(
            check("float a; \\\nfloat b;\n/*\n\n*/ float _tl_c;"),
            reserved(5, "_tl_c")
        );
        assert_eq!(check("float a;\r\nfloat _tl_b;\r\n"), reserved(2, "_tl_b"));
        assert_eq!(check("float a \\\r\n; float _tl_b;"), reserved(2, "_tl_b"));
    }

    #[test]
    fn source_keeps_the_text_and_hashes_it() {
        let source = check("abc").expect("valid");
        assert_eq!(source.text(), "abc");
        let hex: String = source.sha256().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let debug = format!("{source:?}");
        assert!(
            debug.contains("len: 3") && debug.contains("ba7816bf"),
            "{debug}"
        );
    }

    #[test]
    fn defines_normalize_only_for_a_definition() {
        let defines = |text: &str| check(text).expect("valid").defines_normalize();
        assert!(defines(
            "vec2 normalize(vec2 value, float isPosition) {\n    return value;\n}"
        ));
        assert!(defines(
            "highp vec3 normalize(in vec3 v , float k)\n/* body */\n{ return v; }"
        ));
        assert!(defines(
            "vec2 normalize(vec2 v, float k[(2)]) { return v; }"
        ));
        assert!(!defines("vec2 normalize(vec2 v, float k);"));
        assert!(!defines("void f() { vec2 n = normalize(v); }"));
        assert!(!defines("vec2 f(vec2 v) { return normalize(v); }"));
        assert!(!defines(
            "// vec2 normalize(vec2 v) { return v; }\nfloat a;"
        ));
        assert!(!defines(
            "#define N vec2 normalize(vec2 v) { return v; }\nfloat a;"
        ));
    }

    #[test]
    fn source_stays_linear_on_hostile_input() {
        let patterns: [&[u8]; 12] = [
            b"vec2 normalize(",
            b"/*",
            b"\\\n",
            b"a\\\n",
            b"*\\\n",
            b"/\\\n",
            b"#\n",
            b"((((",
            b"_tl",
            b"#pragma tililix buffer A ",
            b"{",
            b"vec4 bufferA(){}",
        ];
        for pattern in patterns {
            let bytes: Vec<u8> = pattern
                .iter()
                .copied()
                .cycle()
                .take(MAX_SOURCE_BYTES)
                .collect();
            let start = thread_cpu_time();
            let result = validate(bytes);
            let spent = thread_cpu_time().saturating_sub(start);
            assert!(
                spent < Duration::from_secs(10),
                "{:?}: {spent:?}",
                String::from_utf8_lossy(pattern)
            );
            if let Err(SourceError::Reserved { ident, .. }) = result {
                assert!(ident.len() <= 64 + '…'.len_utf8(), "{} bytes", ident.len());
            }
        }
    }

    /// A marked file: `pragmas` from line 2, then `DRAW`.
    fn with_images(pragmas: &str) -> Result<ShaderSource, SourceError> {
        check(&format!("#pragma tililix\n{pragmas}\n{DRAW}"))
    }

    /// The pragma block of a `width`×`height` r8 image named `name`, `per_line` bytes per data
    /// line, every byte `byte`.
    fn image_block(name: &str, size: (u32, u32), per_line: usize, byte: u8) -> String {
        format_block(name, size, ("r8", 1), per_line, byte)
    }

    /// `image_block` in `format` (its pragma word, bytes per texel).
    fn format_block(
        name: &str,
        (width, height): (u32, u32),
        (format, bytes): (&str, usize),
        per_line: usize,
        byte: u8,
    ) -> String {
        let total = width as usize * height as usize * bytes;
        let mut text =
            format!("#pragma tililix image {name} size {width}x{height} format {format}\n");
        let hex = format!("{byte:02x}");
        let mut left = total;
        while left > 0 {
            let n = left.min(per_line);
            text.push_str(&format!(
                "#pragma tililix image {name} data {}\n",
                hex.repeat(n)
            ));
            left -= n;
        }
        text
    }

    #[test]
    fn source_tililix_images_decode_in_file_order() {
        let source = with_images(
            "#pragma tililix image rocks size 3x2 format r8\n\
             #pragma tililix image rocks data 00ff\n\
             #pragma tililix image rocks data 7F80 // second row starts here\n\
             #pragma tililix image rocks data 0102\n\
             #pragma tililix image pebbles format r8 size 1x1\n\
             #pragma tililix image pebbles data 2\\\na",
        )
        .expect("valid");
        let images = source.images();
        assert_eq!(images.len(), 2);
        assert_eq!(
            (images[0].name(), images[0].size(), images[0].format()),
            ("rocks", (3, 2), ImageFormat::R8)
        );
        assert_eq!(images[0].texels(), [0x00, 0xff, 0x7f, 0x80, 0x01, 0x02]);
        assert_eq!((images[1].name(), images[1].size()), ("pebbles", (1, 1)));
        assert_eq!(images[1].texels(), [0x2a]);
        assert_eq!(
            source.pragma_lines(),
            [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6), (7, 8)]
        );
        assert!(check(BODY).expect("a Ghostty shader").images().is_empty());
    }

    #[test]
    fn source_tililix_image_data_must_match_the_size_exactly() {
        let length = |line, got, expected| {
            Err(SourceError::ImageDataLength {
                line,
                got,
                expected,
            })
        };
        let size = "#pragma tililix image rocks size 2x2 format r8\n";
        assert!(with_images(&format!("{size}#pragma tililix image rocks data 00112233")).is_ok());
        assert_eq!(with_images(size), length(2, 0, 4));
        assert_eq!(
            with_images(&format!("{size}#pragma tililix image rocks data 0011")),
            length(2, 2, 4)
        );
        assert_eq!(
            with_images(&format!(
                "{size}#pragma tililix image rocks data 0011223344"
            )),
            length(3, 5, 4)
        );
        assert_eq!(
            with_images(&format!(
                "{size}#pragma tililix image rocks data 001122\n\
                 #pragma tililix image rocks data 3344"
            )),
            length(4, 5, 4)
        );
    }

    #[test]
    fn source_tililix_image_data_needs_its_size_line_first() {
        let undeclared = |line| Err(SourceError::ImageUndeclared { line });
        assert_eq!(
            with_images("#pragma tililix image rocks data 00"),
            undeclared(2)
        );
        assert_eq!(
            with_images(
                "#pragma tililix image rocks data 00\n\
                 #pragma tililix image rocks size 1x1 format r8"
            ),
            undeclared(2)
        );
        assert_eq!(
            with_images(
                "#pragma tililix image rocks size 1x1 format r8\n\
                 #pragma tililix image pebbles data 00"
            ),
            undeclared(3)
        );
    }

    #[test]
    fn source_tililix_image_declared_twice() {
        assert_eq!(
            with_images(
                "#pragma tililix image rocks size 1x1 format r8\n\
                 #pragma tililix image rocks data 00\n\
                 #pragma tililix image rocks size 1x1 format r8"
            ),
            Err(SourceError::ImageTwice { line: 4 })
        );
    }

    #[test]
    fn source_tililix_bad_image_data() {
        let size = "#pragma tililix image rocks size 4x1 format r8\n";
        for data in [
            "data",
            "data 0",
            "data 012",
            "data 0g",
            "data zz",
            "data 00.1",
            "data 00 11",
            "data 00-11",
            "data été",
            "data 0x00",
        ] {
            assert_eq!(
                with_images(&format!("{size}#pragma tililix image rocks {data}")),
                Err(SourceError::BadImageData { line: 3 }),
                "{data}"
            );
        }
    }

    #[test]
    fn source_tililix_bad_image_pragmas() {
        for pragma in [
            "#pragma tililix image",
            "#pragma tililix image rocks",
            "#pragma tililix image rocks size",
            "#pragma tililix image rocks size 2x2",
            "#pragma tililix image rocks format r8",
            "#pragma tililix image rocks size 0x2 format r8",
            "#pragma tililix image rocks size 02x2 format r8",
            "#pragma tililix image rocks size 2X2 format r8",
            "#pragma tililix image rocks size pane format r8",
            "#pragma tililix image rocks size 2x2 format rgb8",
            "#pragma tililix image rocks size 2x2 format RGBA8",
            "#pragma tililix image rocks size 2x2 format R8",
            "#pragma tililix image rocks size 2x2 format r8 format r8",
            "#pragma tililix image rocks size 2x2 size 2x2 format r8",
            "#pragma tililix image rocks size 2x2 format r8 extra",
            "#pragma tililix image rocks colour r8 size 2x2",
            "#pragma tililix image 9lives size 2x2 format r8",
            "#pragma tililix image rocks pebbles size 2x2 format r8",
            "#pragma tililix image rocks size 2x2 format r8 a b c d e f",
        ] {
            assert_eq!(
                with_images(pragma),
                Err(SourceError::BadImage { line: 2 }),
                "{pragma}"
            );
        }
        assert_eq!(
            check(
                "#pragma tililix\nvec4 background(vec2 p, vec4 c) {\n\
                 #pragma tililix image rocks size 1x1 format r8\nreturn c; }\n"
            ),
            Err(SourceError::BadImage { line: 3 })
        );
    }

    #[test]
    fn source_tililix_images_are_at_most_512_a_side() {
        for size in ["513x1", "1x513", "99999999999x1"] {
            assert_eq!(
                with_images(&format!(
                    "#pragma tililix image rocks size {size} format r8"
                )),
                Err(SourceError::ImageTooLarge { line: 2 }),
                "{size}"
            );
        }
        assert!(with_images(&image_block("rocks", (512, 1), 128, 0)).is_ok());
        assert!(with_images(&image_block("rocks", (1, 512), 128, 0)).is_ok());
    }

    #[test]
    fn source_tililix_holds_at_most_two_images() {
        let two = format!(
            "{}{}",
            image_block("a", (1, 1), 1, 0),
            image_block("b", (1, 1), 1, 0)
        );
        assert_eq!(with_images(&two).expect("valid").images().len(), 2);
        assert_eq!(
            with_images(&format!("{two}#pragma tililix image c size 1x1 format r8")),
            Err(SourceError::TooManyImages { line: 6 })
        );
    }

    #[test]
    fn source_tililix_image_names_avoid_glsl_and_tililix_words() {
        let refused =
            |name: &str| with_images(&format!("#pragma tililix image {name} size 1x1 format r8"));
        for name in [
            "tililixRocks",
            "TililixCell",
            "TILILIX_EDGE_TOP",
            "gl_FragCoord",
            "gl_rocks",
            "a__b",
            "floor",
            "texture",
            "texture2D",
            "texelFetch",
            "float",
            "uniform",
            "sampler2D",
            "main",
            "mainImage",
            "BufferA",
            "background",
            "bufferB",
            "iChannel0",
            "CURSORSTYLE_BAR",
            "été",
        ] {
            assert_eq!(
                refused(name),
                Err(SourceError::ImageName {
                    line: 2,
                    name: name.to_owned()
                }),
                "{name}"
            );
        }
        assert_eq!(refused("_tl_rocks"), reserved(2, "_tl_rocks"));
        for name in ["rocks", "Rocks2", "_pebbles", "noise_a"] {
            let block = image_block(name, (1, 1), 1, 7);
            assert!(with_images(&block).is_ok(), "{name}");
        }
    }

    #[test]
    fn source_image_names_cover_every_prelude_declaration() {
        let prelude = [
            crate::shader::dialect::GLOBALS,
            crate::shader::dialect::CURSOR_STYLES,
            &crate::shader::tililix::prelude_for_tests(),
        ]
        .concat();
        let declared = prelude.lines().filter_map(|line| {
            let words: Vec<&str> = line
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .filter(|w| !w.is_empty())
                .collect();
            if line.starts_with("layout") {
                return None;
            }
            match words.as_slice() {
                ["define", name, ..] => Some(*name),
                ["uniform", _, name, ..] if !line.contains('{') => Some(*name),
                [_, name, ..] if line.contains('(') && !line.starts_with(' ') => Some(*name),
                _ => None,
            }
        });
        for name in declared.filter(|n| !n.starts_with("_tl_")) {
            assert!(
                matches!(
                    with_images(&format!("#pragma tililix image {name} size 1x1 format r8")),
                    Err(SourceError::ImageName { .. })
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn source_tililix_images_need_the_marker_first() {
        let image = "#pragma tililix image rocks size 1x1 format r8\n\
                     #pragma tililix image rocks data 00\n";
        assert_eq!(
            check(&format!("{image}#pragma tililix\n{DRAW}")),
            Err(SourceError::MarkerAfterCode { line: 1 })
        );
        assert_eq!(
            check(&format!("{image}{BODY}")),
            Err(SourceError::MarkerAfterCode { line: 1 })
        );
    }

    #[test]
    fn source_a_512_square_image_fits_the_size_limit() {
        let text = format!(
            "#pragma tililix\n{}{DRAW}",
            image_block("rocks", (512, 512), 128, 0xa5)
        );
        assert!(text.len() < MAX_SOURCE_BYTES, "{} bytes", text.len());
        let source = check(&text).expect("valid");
        assert_eq!(source.images()[0].texels().len(), 512 * 512);
        assert!(source.images()[0].texels().iter().all(|&b| b == 0xa5));
    }

    #[test]
    fn source_tililix_rgba8_images_hold_four_bytes_a_texel() {
        let source = with_images(
            "#pragma tililix image moss size 2x1 format rgba8\n\
             #pragma tililix image moss data 0080ffff\n\
             #pragma tililix image moss data BC402080",
        )
        .expect("valid");
        let moss = &source.images()[0];
        assert_eq!((moss.size(), moss.format()), ((2, 1), ImageFormat::Rgba8));
        assert_eq!(
            moss.texels(),
            [0x00, 0x80, 0xff, 0xff, 0xbc, 0x40, 0x20, 0x80]
        );
        let size = "#pragma tililix image moss size 2x1 format rgba8\n";
        assert_eq!(
            with_images(&format!("{size}#pragma tililix image moss data 0080ffff")),
            Err(SourceError::ImageDataLength {
                line: 2,
                got: 4,
                expected: 8
            })
        );
        assert_eq!(
            with_images(&format!(
                "{size}#pragma tililix image moss data 0080ffffbc40208000"
            )),
            Err(SourceError::ImageDataLength {
                line: 3,
                got: 9,
                expected: 8
            })
        );
        assert_eq!(
            with_images("#pragma tililix image moss size 513x1 format rgba8"),
            Err(SourceError::ImageTooLarge { line: 2 })
        );
    }

    #[test]
    fn source_a_512_square_rgba8_image_fits_and_validates_quickly() {
        let text = format!(
            "#pragma tililix\n{}{DRAW}",
            format_block("rocks", (512, 512), ("rgba8", 4), 128, 0x5a)
        );
        assert!(text.len() < MAX_SOURCE_BYTES, "{} bytes", text.len());
        let start = thread_cpu_time();
        let source = check(&text).expect("valid");
        let program = crate::shader::tililix::assemble_tililix(
            crate::shader::dialect::ShaderDialect::Essl30,
            &source,
            TililixFunction::Background,
        );
        let spent = thread_cpu_time().saturating_sub(start);
        assert!(spent < Duration::from_secs(5), "{spent:?}");
        assert!(!program.contains("#pragma"));
        assert_eq!(source.images()[0].texels().len(), 512 * 512 * 4);
    }

    #[test]
    fn source_one_byte_image_lines_stay_linear() {
        let text = format!(
            "#pragma tililix\n{}{DRAW}",
            image_block("rocks", (256, 256), 1, 3)
        );
        let start = thread_cpu_time();
        let source = check(&text).expect("valid");
        let program = crate::shader::tililix::assemble_tililix(
            crate::shader::dialect::ShaderDialect::Essl30,
            &source,
            TililixFunction::Background,
        );
        let spent = thread_cpu_time().saturating_sub(start);
        assert!(spent < Duration::from_secs(5), "{spent:?}");
        assert!(!program.contains("#pragma"));
    }

    /// `indices` packed MSB-first, `bits` each, the last byte zero-padded.
    fn pack(indices: &[u8], bits: u32) -> Vec<u8> {
        let mut out = vec![0u8; (indices.len() * bits as usize).div_ceil(8)];
        for (i, &index) in indices.iter().enumerate() {
            for bit in 0..bits as usize {
                if index >> (bits as usize - 1 - bit) & 1 == 1 {
                    let at = i * bits as usize + bit;
                    out[at / 8] |= 0x80 >> (at % 8);
                }
            }
        }
        out
    }

    /// `bytes` in base64 with `-` for `/`, unpadded.
    fn base64(bytes: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+-";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let word = chunk
                .iter()
                .enumerate()
                .fold(0u32, |w, (i, &b)| w | u32::from(b) << (16 - 8 * i));
            for i in 0..=chunk.len() {
                out.push(char::from(ALPHABET[(word >> (18 - 6 * i) & 63) as usize]));
            }
        }
        out
    }

    /// Bits an index takes with `colours` palette entries.
    fn index_bits(colours: usize) -> u32 {
        usize::BITS - (colours - 1).leading_zeros()
    }

    /// The pragma block of an indexed image: its palette, 8 colours a line, then its packed
    /// `indices` as data lines of `per_line` characters.
    fn indexed_block(
        name: &str,
        (width, height): (u32, u32),
        palette: &[[u8; 3]],
        indices: &[u8],
        per_line: usize,
    ) -> String {
        let mut text =
            format!("#pragma tililix image {name} size {width}x{height} format indexed\n");
        for colours in palette.chunks(8) {
            let hex: Vec<String> = colours
                .iter()
                .map(|[r, g, b]| format!("{r:02x}{g:02x}{b:02x}"))
                .collect();
            text.push_str(&format!(
                "#pragma tililix image {name} palette {}\n",
                hex.join(" ")
            ));
        }
        let data = base64(&pack(indices, index_bits(palette.len())));
        for chunk in data.as_bytes().chunks(per_line) {
            text.push_str(&format!(
                "#pragma tililix image {name} data {}\n",
                std::str::from_utf8(chunk).expect("ASCII")
            ));
        }
        text
    }

    /// The RGBA texels `indices` expand to: each palette entry, opaque.
    fn expanded(palette: &[[u8; 3]], indices: &[u8]) -> Vec<u8> {
        indices
            .iter()
            .flat_map(|&i| {
                let [r, g, b] = palette[usize::from(i)];
                [r, g, b, 0xff]
            })
            .collect()
    }

    /// `colours` distinct palette entries.
    fn palette_of(colours: usize) -> Vec<[u8; 3]> {
        (0..colours)
            .map(|i| [i as u8, (i * 37) as u8, 255 - i as u8])
            .collect()
    }

    #[test]
    fn source_tililix_indexed_images_expand_to_opaque_srgb_texels() {
        let source = with_images(
            "#pragma tililix image moss size 2x2 format indexed\n\
             #pragma tililix image moss palette 0080ff BC4020\n\
             #pragma tililix image moss palette 000000 ffffff 102030\n\
             #pragma tililix image moss data i\n\
             #pragma tililix image moss data IA // indices 4 2 1 0, then padding",
        )
        .expect("valid");
        let moss = &source.images()[0];
        assert_eq!((moss.size(), moss.format()), ((2, 2), ImageFormat::Rgba8));
        assert_eq!(
            moss.texels(),
            [
                0x10, 0x20, 0x30, 0xff, 0x00, 0x00, 0x00, 0xff, 0xbc, 0x40, 0x20, 0xff, 0x00, 0x80,
                0xff, 0xff
            ]
        );
    }

    #[test]
    fn source_tililix_indexed_images_unpack_every_index_width() {
        for colours in [2, 3, 5, 16, 32, 255, 256] {
            let palette = palette_of(colours);
            let indices: Vec<u8> = (0..15).map(|i| (i * 7 % colours) as u8).collect();
            let block = indexed_block("rocks", (5, 3), &palette, &indices, 5);
            let source = with_images(&block).expect("valid");
            assert_eq!(
                source.images()[0].texels(),
                expanded(&palette, &indices),
                "{colours} colours"
            );
        }
    }

    #[test]
    fn source_tililix_indexed_data_must_match_the_size_exactly() {
        let head = "#pragma tililix image rocks size 4x4 format indexed\n\
                    #pragma tililix image rocks palette 000000 111111 222222 333333 444444\n";
        let length = |line, got, expected| {
            Err(SourceError::ImageDataLength {
                line,
                got,
                expected,
            })
        };
        // 16 indices × 3 bits: 6 bytes, 8 characters.
        assert!(with_images(&format!("{head}#pragma tililix image rocks data AAAAAAAA")).is_ok());
        assert_eq!(
            with_images(&format!("{head}#pragma tililix image rocks data AAAAAAA")),
            length(2, 5, 6)
        );
        assert_eq!(
            with_images(&format!(
                "{head}#pragma tililix image rocks data AAAA\n\
                 #pragma tililix image rocks data AAAAA"
            )),
            length(5, 7, 6)
        );
        assert_eq!(with_images(head), length(2, 0, 6));
    }

    #[test]
    fn source_tililix_indexed_indices_stay_inside_the_palette() {
        let head = "#pragma tililix image rocks size 4x4 format indexed\n\
                    #pragma tililix image rocks palette 000000 111111 222222 333333 444444\n";
        // The eighth index is 7 (the last 3 bits of `H`), past the five colours.
        assert_eq!(
            with_images(&format!(
                "{head}#pragma tililix image rocks data AAA\n\
                 #pragma tililix image rocks data H-AAA"
            )),
            Err(SourceError::ImageIndex {
                line: 5,
                index: 7,
                colours: 5
            })
        );
        assert_eq!(
            with_images(&format!("{head}#pragma tililix image rocks data AAAAAAAF")),
            Err(SourceError::ImageIndex {
                line: 4,
                index: 5,
                colours: 5
            })
        );
    }

    #[test]
    fn source_tililix_palettes_hold_2_to_256_colours() {
        let colours = |line, colours| Err(SourceError::ImagePaletteLength { line, colours });
        let size = "#pragma tililix image rocks size 1x1 format indexed\n";
        assert_eq!(
            with_images(&format!(
                "{size}#pragma tililix image rocks palette 000000\n\
                 #pragma tililix image rocks data AA"
            )),
            colours(4, 1)
        );
        assert_eq!(
            with_images(&format!("{size}#pragma tililix image rocks data AA")),
            colours(3, 0)
        );
        assert_eq!(with_images(size), colours(2, 0));
        let block = indexed_block("rocks", (1, 1), &palette_of(256), &[255], 4);
        assert!(with_images(&block).is_ok());
        assert_eq!(
            with_images(&block.replace(
                " data ",
                " palette 000000\n#pragma tililix image rocks data "
            )),
            colours(35, 257)
        );
    }

    #[test]
    fn source_tililix_bad_palettes() {
        let size = "#pragma tililix image rocks size 1x1 format indexed\n";
        for palette in [
            "palette",
            "palette 00000",
            "palette 0000000",
            "palette 00000g",
            "palette 000000,ffffff",
            "palette 000000-ffffff",
            "palette 0x0000",
            "palette 00.000",
            "palette ééé",
        ] {
            assert_eq!(
                with_images(&format!("{size}#pragma tililix image rocks {palette}")),
                Err(SourceError::BadImagePalette { line: 3 }),
                "{palette}"
            );
        }
        assert_eq!(
            with_images(
                "#pragma tililix image rocks size 1x1 format r8\n\
                 #pragma tililix image rocks palette 000000 ffffff"
            ),
            Err(SourceError::BadImagePalette { line: 3 })
        );
        assert_eq!(
            with_images(&format!(
                "{size}#pragma tililix image rocks palette 000000 ffffff\n\
                 #pragma tililix image rocks data AA\n\
                 #pragma tililix image rocks palette 000000"
            )),
            Err(SourceError::BadImagePalette { line: 5 })
        );
        assert_eq!(
            with_images("#pragma tililix image rocks palette 000000 ffffff"),
            Err(SourceError::ImageUndeclared { line: 2 })
        );
    }

    #[test]
    fn source_tililix_bad_indexed_data() {
        let head = "#pragma tililix image rocks size 4x4 format indexed\n\
                    #pragma tililix image rocks palette 000000 111111 222222 333333 444444\n";
        for data in [
            "data",
            "data AAAA/AAA",
            "data AAAA_AAA",
            "data AAAAAA==",
            "data AAAA.AAA",
            "data AAAA AAAA",
            "data AAAA*AAA",
            "data AAAAéA",
        ] {
            assert_eq!(
                with_images(&format!("{head}#pragma tililix image rocks {data}")),
                Err(SourceError::BadImageData { line: 4 }),
                "{data}"
            );
        }
    }

    #[test]
    fn source_a_192_square_indexed_image_validates_quickly() {
        let palette = palette_of(32);
        let indices: Vec<u8> = (0..192 * 192).map(|i| (i * 13 % 32) as u8).collect();
        let text = format!(
            "#pragma tililix\n{}{DRAW}",
            indexed_block("rocks", (192, 192), &palette, &indices, 128)
        );
        let start = thread_cpu_time();
        let source = check(&text).expect("valid");
        let spent = thread_cpu_time().saturating_sub(start);
        assert!(spent < Duration::from_secs(5), "{spent:?}");
        assert_eq!(source.images()[0].texels(), expanded(&palette, &indices));
    }

    /// Physical lines of `bytes`: LF, CR LF and a lone CR each end one.
    fn physical_lines(bytes: &[u8]) -> usize {
        1 + bytes
            .iter()
            .enumerate()
            .filter(|&(i, &b)| b == b'\n' || (b == b'\r' && bytes.get(i + 1) != Some(&b'\n')))
            .count()
    }

    fn glslish() -> impl Strategy<Value = Vec<u8>> {
        let piece = prop_oneof![
            Just(b"/*".to_vec()),
            Just(b"*/".to_vec()),
            Just(b"//".to_vec()),
            Just(b"\\\n".to_vec()),
            Just(b"\\\r\n".to_vec()),
            Just(b"#".to_vec()),
            Just(b"version".to_vec()),
            Just(b"extension".to_vec()),
            Just(b"_tl_".to_vec()),
            Just(b"normalize".to_vec()),
            Just(b"vec2".to_vec()),
            Just(b"(".to_vec()),
            Just(b")".to_vec()),
            Just(b"{".to_vec()),
            Just(b"\n".to_vec()),
            Just(b" ".to_vec()),
            Just(b"\0".to_vec()),
            Just(vec![0xc3, 0xa9]),
            Just(vec![0xff]),
            Just(b"#pragma tililix".to_vec()),
            Just(b"buffer".to_vec()),
            Just(b"A".to_vec()),
            Just(b"size".to_vec()),
            Just(b"32x32".to_vec()),
            Just(b"precision".to_vec()),
            Just(b"background".to_vec()),
            Just(b"bufferA".to_vec()),
            Just(b"mainImage".to_vec()),
            Just(b"tililixCell".to_vec()),
            Just(b"}".to_vec()),
            Just(b"\r".to_vec()),
            Just(b"##".to_vec()),
            Just(b"image".to_vec()),
            Just(b"rocks".to_vec()),
            Just(b"data".to_vec()),
            Just(b"00ff".to_vec()),
            Just(b"2x2".to_vec()),
            Just(b"format".to_vec()),
            Just(b"r8".to_vec()),
            Just(b"indexed".to_vec()),
            Just(b"palette".to_vec()),
            Just(b"00ff00".to_vec()),
            Just(b"+-".to_vec()),
            prop::collection::vec(any::<u8>(), 0..8),
        ];
        prop::collection::vec(piece, 0..64).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn validate_never_panics(
            bytes in prop_oneof![
                prop::collection::vec(any::<u8>(), 0..2048),
                glslish(),
                glslish().prop_map(|body| {
                    [&b"#pragma tililix\n"[..], &body, b"\nvec4 front(vec2 p, vec4 c) { return c; }\n"]
                        .concat()
                }),
            ]
        ) {
            let physical = physical_lines(&bytes);
            match validate(bytes.clone()) {
                Ok(source) => {
                    prop_assert_eq!(source.text().as_bytes(), &bytes[..]);
                    let digest: Vec<u8> = Sha256::digest(&bytes).to_vec();
                    prop_assert_eq!(source.sha256().to_vec(), digest);
                    if let Some(layout) = source.tililix() {
                        prop_assert!(TililixFunction::DRAWING.iter().any(|f| layout.functions.has(*f)));
                        for (i, f) in TililixFunction::BUFFERS.into_iter().enumerate() {
                            prop_assert_eq!(layout.buffers[i].is_some(), layout.functions.has(f));
                        }
                    } else {
                        prop_assert!(source.pragma_lines().is_empty());
                    }
                    let mut last = 0;
                    for &(first, end) in source.pragma_lines() {
                        prop_assert!(last < first && first <= end && end <= physical,
                            "{:?} of {}", source.pragma_lines(), physical);
                        last = end;
                    }
                }
                Err(error) => {
                    if let Some(line) = line_of(&error) {
                        prop_assert!((1..=physical).contains(&line), "{error:?} of {physical}");
                    }
                }
            }
        }

        #[test]
        fn validate_images_round_trip(
            (width, height, texels) in (1u32..6, 1u32..6).prop_flat_map(|(w, h)| {
                (Just(w), Just(h), prop::collection::vec(any::<u8>(), (w * h) as usize))
            }),
            per_line in 1usize..8,
            upper in any::<bool>(),
        ) {
            let mut text = format!(
                "#pragma tililix\n#pragma tililix image rocks size {width}x{height} format r8\n"
            );
            for chunk in texels.chunks(per_line) {
                let hex: String = chunk
                    .iter()
                    .map(|b| if upper { format!("{b:02X}") } else { format!("{b:02x}") })
                    .collect();
                text.push_str(&format!("#pragma tililix image rocks data {hex}\n"));
            }
            text.push_str(DRAW);
            let source = validate(text.into_bytes()).expect("valid");
            prop_assert_eq!(source.images()[0].texels(), &texels[..]);
        }

        #[test]
        fn validate_indexed_images_round_trip(
            (colours, width, height, indices) in (2usize..=256, 1u32..8, 1u32..8)
                .prop_flat_map(|(c, w, h)| {
                    (
                        Just(c),
                        Just(w),
                        Just(h),
                        prop::collection::vec(0..c, (w * h) as usize)
                            .prop_map(|v| v.into_iter().map(|i| i as u8).collect::<Vec<u8>>()),
                    )
                }),
            per_line in 1usize..12,
        ) {
            let palette = palette_of(colours);
            let block = indexed_block("rocks", (width, height), &palette, &indices, per_line);
            let source = validate(format!("#pragma tililix\n{block}{DRAW}").into_bytes())
                .expect("valid");
            prop_assert_eq!(source.images()[0].texels(), &expanded(&palette, &indices)[..]);
        }

        #[test]
        fn validate_reserved_matches_a_word_scan(
            words in prop::collection::vec(
                (
                    prop_oneof![
                        Just("_tl_x"), Just("my_tl_x"), Just("x_tl_"), Just("float"),
                        Just("a1"), Just(";"), Just("1.0"),
                    ],
                    prop_oneof![Just(" "), Just("\n")],
                ),
                0..40,
            )
        ) {
            let text: String = words.iter().map(|(word, sep)| format!("{word}{sep}")).collect();
            let mut line = 1;
            let mut expected = None;
            for (word, sep) in &words {
                if expected.is_none() && word.starts_with("_tl_") {
                    expected = Some(line);
                }
                if *sep == "\n" {
                    line += 1;
                }
            }
            let got = validate(text.into_bytes());
            match expected {
                Some(line) => prop_assert_eq!(got, reserved(line, "_tl_x")),
                None if words.is_empty() => prop_assert_eq!(got, Err(SourceError::Empty)),
                None => prop_assert!(got.is_ok(), "{got:?}"),
            }
        }
    }

    #[test]
    fn age_names_turn_on_ages_and_the_grid() {
        for read in [
            "tililixCellAge(ivec2(0))",
            "float(tililixCellCause(ivec2(0)))",
            "float(tililixTypedCount)",
            "float(tililixTypedCells[0].x)",
            "float(tililixTypedCell(0).x)",
            "tililixTypedAge(0)",
        ] {
            let l = layout(&format!(
                "#pragma tililix\nfloat f() {{ return {read}; }}\n{DRAW}"
            ));
            assert!(l.uses_age && l.uses_grid, "{read}");
            assert_eq!(l.cell_age, None, "{read}: no pragma");
        }
        let l = layout(&format!(
            "#pragma tililix\n#define AGE tililixCellAge\n{DRAW}"
        ));
        assert!(l.uses_age && l.uses_grid, "a directive counts");
    }

    #[test]
    fn age_names_match_whole_identifiers_only() {
        for text in [
            "float mytililixCellAge(ivec2 c) { return 0.0; }",
            "float tililixCellAges;",
            "int tililixTypedCountX;",
            "// tililixCellAge(c)",
            "/* tililixTypedAge(0) */",
        ] {
            let l = layout(&format!("#pragma tililix\n{text}\n{DRAW}"));
            assert!(!l.uses_age && !l.uses_grid, "{text}");
        }
    }

    #[test]
    fn now_ms_alone_does_not_turn_on_ages() {
        let l = layout(&format!(
            "#pragma tililix\nfloat f() {{ return float(tililixNowMs); }}\n{DRAW}"
        ));
        assert!(!l.uses_age && !l.uses_grid);
    }

    /// The set of `causes`.
    fn causes(causes: &[CellCause]) -> CauseSet {
        let mut set = CauseSet::default();
        for cause in causes {
            set.insert(*cause);
        }
        set
    }

    #[test]
    fn the_cell_age_pragma_parses_seconds_and_causes() {
        use CellCause::{Pasted, Scrolled, Swap, Typed, Written};
        let spec = |pragma: &str| layout(&format!("#pragma tililix\n{pragma}\n{DRAW}")).cell_age;
        let age = |settle_ms: u32, causes: CauseSet| Some(CellAgeSpec { settle_ms, causes });
        assert_eq!(
            spec("#pragma tililix cell-age 1.5"),
            age(1_500, CauseSet::ALL)
        );
        assert_eq!(
            spec("#pragma tililix cell-age 0.8 typed pasted"),
            age(800, causes(&[Typed, Pasted]))
        );
        assert_eq!(
            spec("#pragma tililix cell-age 10 swap written scrolled"),
            age(10_000, causes(&[Swap, Written, Scrolled]))
        );
        assert_eq!(
            spec("#pragma tililix cell-age 0.001"),
            age(1, CauseSet::ALL)
        );
        assert_eq!(
            spec("#pragma tililix cell-age 1.25"),
            age(1_250, CauseSet::ALL)
        );
        assert_eq!(
            spec("#pragma tililix cell - age 2 pasted"),
            age(2_000, causes(&[Pasted]))
        );
        assert_eq!(
            spec("#pragma tililix cell-age 3 written typed scrolled swap pasted"),
            age(3_000, CauseSet::ALL)
        );
        let l = layout(&format!(
            "#pragma tililix\n#pragma tililix cell-age 1\n{DRAW}"
        ));
        assert!(l.uses_age && l.uses_grid, "the pragma alone turns ages on");
        assert_eq!(layout(&format!("#pragma tililix\n{DRAW}")).cell_age, None);
        assert!(
            check(&format!(
                "#pragma tililix\n#pragma tililix buffer A\n#pragma tililix cell-age 1\n\
                 vec4 bufferA(vec2 p) {{ return vec4(0.0); }}\n{DRAW}"
            ))
            .is_ok(),
            "after a buffer pragma"
        );
    }

    #[test]
    fn the_cell_age_pragma_rejects_bad_values_and_repeats() {
        let bad = |line| Err(SourceError::BadCellAge { line });
        for pragma in [
            "#pragma tililix cell-age",
            "#pragma tililix cell-age 0",
            "#pragma tililix cell-age 0.000",
            "#pragma tililix cell-age 11",
            "#pragma tililix cell-age 10.001",
            "#pragma tililix cell-age 1.2345",
            "#pragma tililix cell-age -1",
            "#pragma tililix cell-age .5",
            "#pragma tililix cell-age 1.",
            "#pragma tililix cell-age 1e3",
            "#pragma tililix cell-age 1.5.2",
            "#pragma tililix cell-age 99999999999999999999",
            "#pragma tililix cell-age one",
            "#pragma tililix cell-age 1 typo",
            "#pragma tililix cell-age 1 typed typed",
            "#pragma tililix cell-age 1 written typed scrolled swap pasted written",
            "#pragma tililix cell age 1",
            "#pragma tililix cell-ages 1",
            "#pragma tililix cell+age 1",
        ] {
            assert_eq!(
                check(&format!("#pragma tililix\n{pragma}\n{DRAW}")),
                bad(2),
                "{pragma}"
            );
        }
        assert_eq!(
            check(&format!(
                "#pragma tililix\n{DRAW}float f() {{\n#pragma tililix cell-age 1\nreturn 0.0; }}\n"
            )),
            bad(4),
            "inside braces"
        );
        assert_eq!(
            check(&format!(
                "#pragma tililix\n{DRAW}#pragma tililix cell-age 1\n"
            )),
            bad(3),
            "after code"
        );
        assert_eq!(
            check(&format!(
                "#pragma tililix\n#pragma tililix cell-age 1\n#pragma tililix cell-age 2\n{DRAW}"
            )),
            Err(SourceError::CellAgeTwice { line: 3 })
        );
        assert_eq!(
            check(&format!(
                "#pragma tililix cell-age 1\n#pragma tililix\n{DRAW}"
            )),
            Err(SourceError::MarkerAfterCode { line: 1 }),
            "before the marker, as a buffer pragma"
        );
        assert_eq!(
            SourceError::BadCellAge { line: 2 }.to_string(),
            "line 2: expected #pragma tililix cell-age SECONDS (0 < SECONDS ≤ 10) \
             [written|typed|scrolled|swap|pasted]…"
        );
        assert_eq!(
            SourceError::CellAgeTwice { line: 3 }.to_string(),
            "line 3: #pragma tililix cell-age appears twice"
        );
    }
}
