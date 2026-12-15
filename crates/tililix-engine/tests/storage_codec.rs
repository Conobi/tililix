//! The compression seam: round trips, corruption and size bounds.

use tililix_engine::storage::block::MAX_BLOCK_PAYLOAD_BYTES;
use tililix_engine::storage::codec::{BlockCodec, CodecError, Lz4Safe};

fn text(n: usize) -> Vec<u8> {
    (0..n).map(|i| b"the quick brown fox "[i % 20]).collect()
}

fn noise(n: usize) -> Vec<u8> {
    let mut s = 0x2545_F491_4F6C_DD1D_u64;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 24) as u8
        })
        .collect()
}

/// Catches: a codec that lets incompressible data grow by more than the one tag byte.
#[test]
fn round_trips_and_never_grows_by_more_than_one_byte() {
    let codec = Lz4Safe;
    for raw in [
        Vec::new(),
        vec![7],
        text(10),
        text(5_000),
        noise(5_000),
        noise(64),
    ] {
        let mut packed = Vec::new();
        codec.compress(&raw, &mut packed);
        assert!(packed.len() <= raw.len() + 1, "len {}", raw.len());
        let mut back = Vec::new();
        codec
            .decompress(&packed, raw.len(), &mut back)
            .expect("round trip");
        assert_eq!(back, raw);
    }
    let mut packed = Vec::new();
    codec.compress(&text(5_000), &mut packed);
    assert!(packed.len() < 1_000, "repetitive text must shrink");
}

/// Catches: packing an input above the block cap (the contract is an empty result, so the
/// caller keeps the raw payload and nothing past the cap is ever allocated for it).
#[test]
fn an_input_above_the_block_cap_is_not_packed() {
    let mut packed = vec![9_u8; 3];
    Lz4Safe.compress(&vec![b'a'; MAX_BLOCK_PAYLOAD_BYTES + 1], &mut packed);
    assert!(packed.is_empty());
}

/// Catches: allocating `expected_len` before checking it against the cap.
#[test]
fn an_oversized_declared_length_is_refused_before_allocating() {
    let mut out = Vec::new();
    let r = Lz4Safe.decompress(&[1, 0, 0], MAX_BLOCK_PAYLOAD_BYTES + 1, &mut out);
    assert_eq!(r, Err(CodecError::BadLength));
    assert_eq!(out.capacity(), 0);
}

/// Catches: trusting the framing length, so a stored body of the wrong size is accepted.
#[test]
fn a_wrong_declared_length_is_bad_length_or_truncated() {
    let mut packed = Vec::new();
    Lz4Safe.compress(&noise(300), &mut packed);
    let mut out = Vec::new();
    assert_eq!(
        Lz4Safe.decompress(&packed, 299, &mut out),
        Err(CodecError::BadLength)
    );
    assert_eq!(
        Lz4Safe.decompress(&packed, 301, &mut out),
        Err(CodecError::Truncated)
    );
    assert_eq!(
        Lz4Safe.decompress(&[], 0, &mut out),
        Err(CodecError::Truncated)
    );
    assert_eq!(
        Lz4Safe.decompress(&[9, 1], 1, &mut out),
        Err(CodecError::Corrupt)
    );
}

/// Catches: an lz4 body that decodes to fewer bytes than declared being accepted.
#[test]
fn every_truncation_and_bit_flip_of_an_lz4_body_is_an_error_or_the_exact_length() {
    let raw = text(3_000);
    let mut packed = Vec::new();
    Lz4Safe.compress(&raw, &mut packed);
    assert_eq!(packed[0], 1, "this input must pack");
    let mut out = Vec::new();
    for cut in 0..packed.len() {
        // A prefix that decodes short is zero padded to the declared length, so the length
        // alone proves nothing: an accepted prefix must reproduce the input exactly.
        if let Ok(()) = Lz4Safe.decompress(&packed[..cut], raw.len(), &mut out) {
            assert_eq!(
                out, raw,
                "a {cut}-byte prefix was accepted with other content"
            );
        }
    }
    for i in 0..packed.len() {
        for bit in 0..8 {
            let mut bad = packed.clone();
            bad[i] ^= 1 << bit;
            if let Ok(()) = Lz4Safe.decompress(&bad, raw.len(), &mut out) {
                assert_eq!(out.len(), raw.len());
            }
        }
    }
}

use tililix_engine::storage::block::{Block, BlockWriter, LineFlags, WidthMemo};
use tililix_engine::storage::{Color, Semantic, Style};

fn red() -> Style {
    Style {
        fg: Color::Palette(1),
        ..Style::default()
    }
}

/// A block of two lines: "hello" with a red run at 2, and "" (an empty line).
fn small_block() -> Block {
    let mut w = BlockWriter::new();
    let red_idx = w.intern_style(red(), 0, Semantic::None);
    assert_eq!(red_idx, 1, "first non-default style is palette index 1");
    w.text_mut().extend_from_slice(b"hello");
    w.push_run_raw(2, red_idx);
    w.push_run_raw(2, 0);
    w.close_line(5, LineFlags::ASCII.with(LineFlags::SIMPLE_WIDTH), 2);
    w.close_line(0, LineFlags::empty(), 0);
    Block::from_writer(w)
}

/// Catches: a palette index 0 that is not the default style (a default style must never
/// take a slot, or "return to default" runs would cost a palette entry).
#[test]
fn the_default_style_is_palette_index_zero() {
    let mut w = BlockWriter::new();
    assert_eq!(w.intern_style(Style::default(), 0, Semantic::None), 0);
    assert_eq!(w.intern_style(Style::default(), 0, Semantic::Prompt), 1);
    assert_eq!(
        w.intern_style(Style::default(), 0, Semantic::Prompt),
        1,
        "deduplicated"
    );
}

#[test]
fn links_are_deduplicated_by_id_and_uri() {
    let mut w = BlockWriter::new();
    let a = w.intern_link(Some("x"), "https://a");
    assert_eq!(a, 1);
    assert_eq!(w.intern_link(Some("x"), "https://a"), 1);
    assert_eq!(w.intern_link(Some("y"), "https://a"), 2);
    assert_eq!(w.intern_link(None, "https://a"), 3);
}

#[test]
fn a_finished_block_reports_its_resident_shape() {
    let b = small_block();
    assert_eq!(b.line_count(), 2);
    assert_eq!(b.cells(0), Some(5));
    assert_eq!(b.cells(1), Some(0));
    assert_eq!(b.text_bytes(), 5);
    assert!(!b.is_packed());
    assert!(b.resident_bytes() >= u64::try_from(b.stored_len()).unwrap());
}

#[test]
fn the_width_memo_keeps_two_widths_and_evicts_the_older() {
    use tililix_engine::storage::block::WidthState::Exact;
    let mut m = WidthMemo::default();
    m.put(80, Exact { rows: 3 });
    m.put(100, Exact { rows: 2 });
    assert_eq!(m.get(80), Some(Exact { rows: 3 }));
    m.put(120, Exact { rows: 1 });
    assert_eq!(m.get(100), None, "least recently used width is evicted");
    assert_eq!(m.get(80), Some(Exact { rows: 3 }));
}

use tililix_engine::storage::block::varint::encode_varint;

fn var(v: u32) -> Vec<u8> {
    let mut o = Vec::new();
    encode_varint(v, &mut o);
    o
}

/// Hand-built payload: no links, no palette, the given lines (text, runs bytes).
fn payload(lines: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut p = vec![1, 0, 0];
    p.extend(var(lines.len() as u32));
    for (t, rc, _) in lines {
        p.extend(var(t.len() as u32));
        p.extend(var(*rc));
    }
    for (t, _, _) in lines {
        p.extend_from_slice(t.as_bytes());
    }
    for (_, _, r) in lines {
        p.extend_from_slice(r);
    }
    p
}

fn block_of(p: Vec<u8>, cells: &[u32], text_bytes: u64) -> Block {
    Block::from_raw_parts(
        p,
        cells.to_vec(),
        vec![LineFlags::empty(); cells.len()],
        text_bytes,
    )
}

#[test]
fn a_valid_block_decodes_to_the_lines_and_runs_written() {
    let d = small_block().decode(&Lz4Safe).expect("valid");
    let l0 = d.line(0).expect("line 0");
    assert_eq!((l0.text, l0.cells), ("hello", 5));
    let runs = l0.styled_runs();
    assert_eq!(runs.len(), 2);
    assert_eq!((runs[0].start, runs[0].style.fg), (2, Color::Palette(1)));
    assert_eq!((runs[1].start, runs[1].style), (4, Style::default()));
    assert_eq!(d.line(1).expect("line 1").text, "");
    assert!(d.line(2).is_none());
}

/// Catches: a decoder that accepts a payload shorter than its own tables say.
#[test]
fn every_truncation_of_a_valid_payload_is_an_error() {
    let blk = small_block();
    let (full, cells) = blk.debug_payload();
    assert!(blk.decode(&Lz4Safe).is_ok());
    for cut in 0..full.len() {
        let b = Block::from_raw_parts(
            full[..cut].to_vec(),
            cells.to_vec(),
            vec![LineFlags::empty(); cells.len()],
            blk.text_bytes(),
        );
        assert!(b.decode(&Lz4Safe).is_err(), "prefix of {cut} bytes decoded");
    }
}

/// Catches: trusting `line_count` / `text_bytes` from the payload over the resident table the
/// budget was charged with.
#[test]
fn a_payload_that_disagrees_with_the_resident_table_is_corrupt() {
    let p = payload(&[("ab", 0, &[]), ("c", 0, &[])]);
    assert!(block_of(p.clone(), &[2, 1], 3).decode(&Lz4Safe).is_ok());
    assert_eq!(
        block_of(p.clone(), &[2], 3).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt)
    );
    assert_eq!(
        block_of(p.clone(), &[2, 1], 4).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt)
    );
    assert_eq!(
        block_of(p.clone(), &[2, 2], 3).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt),
        "two cells from one byte"
    );
    assert_eq!(
        block_of(p, &[0, 1], 3).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt),
        "empty text with cells"
    );
}

/// Catches: reserving from a declared count before comparing it with the bytes left.
#[test]
fn lying_counts_fail_before_any_large_allocation() {
    let mut p = vec![1];
    p.extend(var(0x0FFF_FFFF)); // link count
    assert!(block_of(p, &[], 0).decode(&Lz4Safe).is_err());
    let mut p = vec![1, 0];
    p.extend(var(0x0FFF_FFFF)); // palette count
    assert!(block_of(p, &[], 0).decode(&Lz4Safe).is_err());
    let mut p = vec![1, 0, 0];
    p.extend(var(5_000)); // line count above MAX_BLOCK_LINES and the resident table
    assert!(block_of(p, &[], 0).decode(&Lz4Safe).is_err());
}

/// Catches: reserving from a count that fits the heap cap but not the bytes that remain. The
/// counts are small enough to pass the cap, so only the remaining-bytes check rejects them as
/// `Corrupt`; without it the loop would run into the end of the payload (`Truncated`).
#[test]
fn a_count_larger_than_the_bytes_left_is_corrupt_not_truncated() {
    let mut p = vec![1];
    p.extend(var(50)); // 50 links need at least 100 bytes
    p.extend([0, 0, 0, 0]);
    assert_eq!(
        block_of(p, &[], 0).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt)
    );
    let mut p = vec![1, 0];
    p.extend(var(50)); // 50 palette entries need at least 300 bytes
    p.extend([0; 8]);
    assert_eq!(
        block_of(p, &[], 0).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt)
    );
}

/// Catches: summing text lengths with a wrapping add.
#[test]
fn line_text_lengths_that_overflow_are_corrupt() {
    let mut p = vec![1, 0, 0];
    p.extend(var(2));
    for _ in 0..2 {
        p.extend(var(u32::MAX));
        p.extend(var(0));
    }
    assert_eq!(
        block_of(p, &[1, 1], 0).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt)
    );
}

#[test]
fn invalid_utf8_and_a_line_boundary_inside_a_scalar_are_corrupt() {
    let mut p = payload(&[("ab", 0, &[])]);
    let at = p.len() - 1;
    p[at] = 0xFF;
    assert_eq!(
        block_of(p, &[2], 2).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt)
    );
    // "é" is two bytes; declaring two one-byte lines splits it.
    let mut p = vec![1, 0, 0];
    p.extend(var(2));
    for _ in 0..2 {
        p.extend(var(1));
        p.extend(var(0));
    }
    p.extend_from_slice("é".as_bytes());
    assert_eq!(
        block_of(p, &[1, 1], 2).decode(&Lz4Safe).err(),
        Some(CodecError::Corrupt)
    );
}

/// Catches: dropping any one of the run checks (start order, start < cells, palette bound).
#[test]
fn malformed_runs_are_corrupt() {
    let runs_ok = [1_u8, 0]; // start 1, index 0 (default)
    assert!(block_of(payload(&[("abc", 1, &runs_ok)]), &[3], 3)
        .decode(&Lz4Safe)
        .is_ok());
    let past_end = [3_u8, 0];
    assert!(block_of(payload(&[("abc", 1, &past_end)]), &[3], 3)
        .decode(&Lz4Safe)
        .is_err());
    let not_increasing = [1_u8, 0, 0, 0]; // second delta 0
    assert!(block_of(payload(&[("abc", 2, &not_increasing)]), &[3], 3)
        .decode(&Lz4Safe)
        .is_err());
    let bad_palette = [1_u8, 1]; // palette is empty
    assert!(block_of(payload(&[("abc", 1, &bad_palette)]), &[3], 3)
        .decode(&Lz4Safe)
        .is_err());
    let more_runs_than_cells = [0_u8, 0, 1, 0, 1, 0, 1, 0];
    assert!(
        block_of(payload(&[("ab", 4, &more_runs_than_cells)]), &[2], 2)
            .decode(&Lz4Safe)
            .is_err()
    );
}

#[test]
fn a_trailing_byte_a_wrong_version_and_a_reserved_flag_are_corrupt() {
    let mut p = payload(&[("ab", 0, &[])]);
    p.push(0);
    assert!(block_of(p, &[2], 2).decode(&Lz4Safe).is_err());
    let mut p = payload(&[("ab", 0, &[])]);
    p[0] = 2;
    assert!(block_of(p, &[2], 2).decode(&Lz4Safe).is_err());
    let p = payload(&[("ab", 0, &[])]);
    let b = Block::from_raw_parts(p, vec![2], vec![LineFlags::empty()], 2);
    assert!(b.decode(&Lz4Safe).is_ok());
}

/// Catches: a decoder that panics or over-reads on a flipped bit; a flip that
/// leaves valid UTF-8 text is not detectable, so the property is "no panic, and Ok means the
/// result is structurally valid".
#[test]
fn bit_flips_never_panic_and_never_overread() {
    let blk = {
        let mut w = BlockWriter::new();
        let red = w.intern_style(red(), 0, Semantic::None);
        let link = w.intern_link(Some("i"), "https://example.org/");
        let linked = w.intern_style(Style::default(), link, Semantic::Prompt);
        w.text_mut().extend_from_slice("héllo wörld".as_bytes());
        w.push_run_raw(1, red);
        w.push_run_raw(4, linked);
        w.close_line(11, LineFlags::empty().with_prompt(1), 2);
        w.text_mut().extend_from_slice(b"tail");
        w.close_line(4, LineFlags::ASCII, 0);
        Block::from_writer(w)
    };
    let raw = blk.decode(&Lz4Safe).expect("valid");
    assert_eq!(raw.line_count(), 2);
    let (payload_bytes, cells) = blk.debug_payload();
    for i in 0..payload_bytes.len() {
        for bit in 0..8 {
            let mut bad = payload_bytes.to_vec();
            bad[i] ^= 1 << bit;
            let b = Block::from_raw_parts(
                bad,
                cells.to_vec(),
                vec![LineFlags::empty(); cells.len()],
                blk.text_bytes(),
            );
            if let Ok(d) = b.decode(&Lz4Safe) {
                for n in 0..d.line_count() {
                    let l = d.line(n).expect("line");
                    let mut last = None;
                    for r in l.runs {
                        assert!(r.start < l.cells);
                        assert!(last.is_none_or(|p| r.start > p));
                        last = Some(r.start);
                    }
                }
            }
        }
    }
}

/// Catches: a codec injected through the trait object being bypassed by a hard-coded Lz4.
#[test]
fn compression_goes_through_the_injected_codec() {
    struct Reverse;
    impl BlockCodec for Reverse {
        fn compress(&self, raw: &[u8], out: &mut Vec<u8>) {
            out.clear();
            out.extend(raw.iter().rev().copied());
            out.truncate(raw.len().saturating_sub(1)); // pretend it shrank
        }
        fn decompress(&self, _: &[u8], _: usize, _: &mut Vec<u8>) -> Result<(), CodecError> {
            Err(CodecError::Corrupt)
        }
    }
    let packed = small_block().compressed(&Reverse).expect("shrinks");
    assert!(packed.is_packed());
    assert_eq!(packed.decode(&Reverse).err(), Some(CodecError::Corrupt));
    assert!(packed.compressed(&Reverse).is_none(), "already packed");
}

/// A payload with one link entry built from raw fields.
fn link_payload(has_id: u8, id_len: u32, uri_len: u32) -> Vec<u8> {
    let mut p = vec![1];
    p.extend(var(1));
    p.push(has_id);
    if has_id == 1 {
        p.extend(var(id_len));
        p.extend(std::iter::repeat_n(b'i', id_len.min(4_000) as usize));
    }
    p.extend(var(uri_len));
    p.extend(std::iter::repeat_n(b'u', uri_len.min(4_000) as usize));
    p.extend(var(0)); // palette
    p.extend(var(0)); // lines
    p
}

/// Catches: dropping any one of the link-field bounds (id 256, uri 2,083, has_id in {0,1}).
#[test]
fn oversized_or_malformed_link_fields_are_corrupt() {
    let ok = |p: Vec<u8>| block_of(p, &[], 0).decode(&Lz4Safe).is_ok();
    assert!(ok(link_payload(0, 0, 2_083)));
    assert!(ok(link_payload(1, 256, 10)));
    assert!(!ok(link_payload(0, 0, 2_084)));
    assert!(!ok(link_payload(1, 257, 10)));
    assert!(!ok(link_payload(2, 0, 10)));
}

/// A payload with one palette entry from raw bytes after the (empty) link section.
fn palette_payload(entry: &[u8]) -> Vec<u8> {
    let mut p = vec![1, 0];
    p.extend(var(1));
    p.extend_from_slice(entry);
    p.extend(var(0));
    p
}

/// Catches: dropping any palette check (colour tag, reserved attribute bits, link index, mark).
#[test]
fn malformed_palette_entries_are_corrupt() {
    let ok = |e: &[u8]| {
        block_of(palette_payload(e), &[], 0)
            .decode(&Lz4Safe)
            .is_ok()
    };
    assert!(ok(&[0, 0, 0, 1, 0, 0]), "bold, default colours");
    assert!(
        ok(&[1, 7, 2, 1, 2, 3, 0, 5, 0, 3]),
        "palette and rgb colours, a mark"
    );
    assert!(!ok(&[3, 0, 0, 0, 0, 0]), "colour tag 3");
    assert!(
        !ok(&[0, 0, 0, 0x80, 0x10, 0, 0]),
        "reserved attribute bit (0x800)"
    );
    assert!(!ok(&[0, 0, 0, 0, 1, 0]), "link index 1 with no links");
    assert!(!ok(&[0, 0, 0, 0, 0, 4]), "semantic mark 4");
}

/// Catches: no heap cap in the decoder. A payload of nothing but link entries
/// (2 bytes each, 48 or more decoded) has every count "fitting the remaining bytes" and would
/// still decode to about 25 times its size.
#[test]
fn lying_counts_are_refused_by_the_heap_cap() {
    let n = 30_000_usize;
    let mut p = vec![1];
    p.extend(var(n as u32));
    for _ in 0..n {
        p.extend([0, 0]); // no id, empty uri
    }
    p.extend([0, 0]); // empty palette, empty line table
    assert!(p.len() <= MAX_BLOCK_PAYLOAD_BYTES);
    // A decoded link is two `String`s plus an option: at least 48 bytes. The cap is
    // 20 x payload + 4 KiB (`HEAP_FACTOR`, `HEAP_SLACK`, private to the decoder).
    assert!(
        n * 48 > 20 * p.len() + 4096,
        "the fixture must exceed the cap, or the test proves nothing"
    );
    let b = block_of(p, &[], 0);
    assert!(matches!(b.decode(&Lz4Safe), Err(CodecError::Corrupt)));
}

/// Catches: a decode whose heap is not bounded by a small multiple of the payload (a benign
/// dense block must stay inside the cap that the hostile one is refused by).
#[test]
fn decoded_heap_is_bounded_by_a_multiple_of_the_payload() {
    let lines = 4_096_usize;
    let mut p = vec![1, 0, 0];
    p.extend(var(lines as u32));
    for _ in 0..lines {
        p.extend(var(1));
        p.extend(var(0));
    }
    p.extend(std::iter::repeat_n(b'a', lines));
    let b = block_of(p.clone(), &vec![1; lines], lines as u64);
    let d = b.decode(&Lz4Safe).expect("valid");
    assert!(
        d.heap_bytes() <= (20 * p.len() + 4096) as u64,
        "heap {} for {} bytes",
        d.heap_bytes(),
        p.len()
    );
}
