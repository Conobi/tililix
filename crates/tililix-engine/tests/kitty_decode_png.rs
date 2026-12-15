//! `decode::run` for PNG: one golden per colour type and depth, Adam7, refusals, cancel.

use miniz_oxide::deflate::compress_to_vec_zlib;
use tililix_engine::graphics::budget::{
    ChargeKind, Charger, GraphicsPool, Lease, NoEvictor, PaneShare,
};
use tililix_engine::graphics::decode::{run, DecodeAnswer, DecodeError, DecodeJob, DecodeKind};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::rig::png::{
    adam7_stream, chunk, file, file_from_stream, gradient_rgb, pack, solid, Spec,
};
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::atomic::{AtomicBool, Ordering};
use tililix_engine::sync::{thread, Arc};

struct Budget {
    pool: Arc<GraphicsPool>,
    pane: Arc<PaneShare>,
}

impl Budget {
    fn new() -> Budget {
        let limits = GraphicsLimits::default();
        Budget {
            pool: GraphicsPool::new(limits.pool_bytes()),
            pane: PaneShare::new(&limits),
        }
    }

    fn lease(&self, bytes: u64) -> Lease {
        let mut none = NoEvictor;
        Charger::new(&self.pool, &self.pane, ScreenKey::Primary, &mut none, None)
            .charge(bytes, ChargeKind::DecodeOutput)
            .expect("fits")
    }

    fn job(&self, png: Vec<u8>, out_bytes: u64) -> DecodeJob {
        DecodeJob {
            kind: DecodeKind::Png,
            input_lease: self.lease(png.len() as u64),
            input: png,
            output_lease: self.lease(out_bytes),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Decodes with an output lease of exactly `w * h * 4` (at least 256).
    fn decode(&self, png: Vec<u8>, w: u32, h: u32) -> DecodeAnswer {
        run(self.job(png, (u64::from(w) * u64::from(h) * 4).max(256)))
    }
}

fn rgba_of(answer: DecodeAnswer) -> (u32, u32, Vec<u8>) {
    match answer {
        DecodeAnswer::Pixels { width, height, buf } => (width, height, buf.bytes.to_vec()),
        other => panic!("{other:?}"),
    }
}

struct Case {
    name: &'static str,
    spec: Spec,
    rows: Vec<u8>,
    expected: Vec<u8>,
}

fn case(name: &'static str, spec: Spec, rows: Vec<u8>, expected: Vec<u8>) -> Case {
    Case {
        name,
        spec,
        rows,
        expected,
    }
}

fn with_palette(mut spec: Spec, palette: Vec<u8>, trns: Vec<u8>) -> Spec {
    spec.palette = palette;
    spec.trns = trns;
    spec
}

fn with_trns(mut spec: Spec, trns: Vec<u8>) -> Spec {
    spec.trns = trns;
    spec
}

/// One golden per colour type and bit depth. `ALPHA` expands only paletted images in png 0.17.16,
/// so gray and RGB reach the decoder's widening as 1 and 3 bytes per pixel.
fn cases() -> Vec<Case> {
    vec![
        case(
            "gray8",
            Spec::new(2, 1, 8, 0),
            vec![10, 200],
            vec![10, 10, 10, 255, 200, 200, 200, 255],
        ),
        case(
            "gray16",
            Spec::new(2, 1, 16, 0),
            vec![0x12, 0x34, 0xAB, 0xCD],
            vec![0x12, 0x12, 0x12, 255, 0xAB, 0xAB, 0xAB, 255],
        ),
        case(
            "gray1",
            Spec::new(8, 1, 1, 0),
            pack(&[1, 0, 1, 1, 0, 0, 0, 0], 1),
            [
                [255; 4],
                [0, 0, 0, 255],
                [255; 4],
                [255; 4],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
            ]
            .concat(),
        ),
        case(
            "gray2",
            Spec::new(4, 1, 2, 0),
            pack(&[0, 1, 2, 3], 2),
            vec![
                0, 0, 0, 255, 85, 85, 85, 255, 170, 170, 170, 255, 255, 255, 255, 255,
            ],
        ),
        case(
            "gray4",
            Spec::new(2, 1, 4, 0),
            pack(&[5, 15], 4),
            vec![85, 85, 85, 255, 255, 255, 255, 255],
        ),
        case(
            "gray-alpha8",
            Spec::new(1, 1, 8, 4),
            vec![7, 100],
            vec![7, 7, 7, 100],
        ),
        case(
            "rgb8",
            Spec::new(2, 1, 8, 2),
            vec![1, 2, 3, 4, 5, 6],
            vec![1, 2, 3, 255, 4, 5, 6, 255],
        ),
        case(
            "rgba8",
            Spec::new(1, 1, 8, 6),
            vec![1, 2, 3, 4],
            vec![1, 2, 3, 4],
        ),
        case(
            "rgb16",
            Spec::new(1, 1, 16, 2),
            vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
            vec![0x11, 0x33, 0x55, 255],
        ),
        case(
            "rgba16",
            Spec::new(1, 1, 16, 6),
            vec![0x10, 0, 0x20, 0, 0x30, 0, 0x40, 0],
            vec![0x10, 0x20, 0x30, 0x40],
        ),
        case(
            "palette8-trns",
            with_palette(Spec::new(2, 1, 8, 3), vec![255, 0, 0, 0, 255, 0], vec![128]),
            vec![0, 1],
            vec![255, 0, 0, 128, 0, 255, 0, 255],
        ),
        case(
            "palette4",
            with_palette(Spec::new(2, 1, 4, 3), vec![10, 20, 30, 40, 50, 60], vec![]),
            pack(&[1, 0], 4),
            vec![40, 50, 60, 255, 10, 20, 30, 255],
        ),
        case(
            "palette1",
            with_palette(Spec::new(2, 1, 1, 3), vec![1, 2, 3, 4, 5, 6], vec![]),
            pack(&[1, 0], 1),
            vec![4, 5, 6, 255, 1, 2, 3, 255],
        ),
        case(
            "gray8-colour-key",
            with_trns(Spec::new(2, 1, 8, 0), vec![0, 10]),
            vec![10, 11],
            vec![10, 10, 10, 0, 11, 11, 11, 255],
        ),
        case(
            "rgb8-colour-key",
            with_trns(Spec::new(2, 1, 8, 2), vec![0, 1, 0, 2, 0, 3]),
            vec![1, 2, 3, 9, 9, 9],
            vec![1, 2, 3, 0, 9, 9, 9, 255],
        ),
    ]
}

#[test]
fn png_rgb_gray_rgba_and_palette_widen_to_rgba() {
    let budget = Budget::new();
    for c in cases() {
        let png = file(&c.spec, &c.rows, &[]);
        let (w, h, rgba) = rgba_of(budget.decode(png, c.spec.width, c.spec.height));
        assert_eq!((w, h), (c.spec.width, c.spec.height), "{}", c.name);
        assert_eq!(rgba, c.expected, "{}", c.name);
    }
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn png_adam7_and_16_bit_decode() {
    let budget = Budget::new();
    for (w, h) in [(1, 1), (5, 5), (8, 8), (9, 3), (3, 9), (17, 13)] {
        let rgb = gradient_rgb(w, h);
        let mut spec = Spec::new(w, h, 8, 2);
        spec.interlaced = true;
        let png = file_from_stream(&spec, &adam7_stream(w, h, 3, &rgb), &[]);
        let (_, _, rgba) = rgba_of(budget.decode(png, w, h));
        let want: Vec<u8> = rgb
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        assert_eq!(rgba, want, "Adam7 {w}x{h}");
    }
    let (w, h) = (3, 3);
    let wide: Vec<u8> = (0..w * h * 8).map(|i| i as u8).collect();
    let mut spec = Spec::new(w, h, 16, 6);
    spec.interlaced = true;
    let png = file_from_stream(&spec, &adam7_stream(w, h, 8, &wide), &[]);
    let (_, _, rgba) = rgba_of(budget.decode(png, w, h));
    let want: Vec<u8> = wide
        .chunks_exact(8)
        .flat_map(|p| [p[0], p[2], p[4], p[6]])
        .collect();
    assert_eq!(rgba, want, "Adam7 16-bit RGBA keeps the high bytes");
}

#[test]
fn a_big_solid_image_decodes_to_its_exact_pixels() {
    let budget = Budget::new();
    let (w, h) = (300, 200);
    let (_, _, rgba) = rgba_of(budget.decode(solid(w, h, [9, 8, 7, 6]), w, h));
    assert_eq!(rgba.len(), 300 * 200 * 4);
    assert!(rgba.chunks_exact(4).all(|p| p == [9, 8, 7, 6]));
}

#[test]
fn png_1x1_with_huge_ihdr_refused() {
    let budget = Budget::new();
    let png = file(&Spec::new(40_000, 40_000, 8, 0), &[1, 2, 3], &[]);
    assert!(matches!(
        budget.decode(png, 1, 1),
        DecodeAnswer::Failed(DecodeError::TooLarge)
    ));
    let hundred_mpx = file(&Spec::new(10_000, 10_000, 8, 0), &[1], &[]);
    assert!(matches!(
        run(budget.job(hundred_mpx, 250_000_000)),
        DecodeAnswer::Failed(DecodeError::TooLarge)
    ));
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn a_png_larger_than_its_output_lease_is_refused() {
    let budget = Budget::new();
    let png = solid(100, 100, [1, 2, 3, 4]);
    assert!(matches!(
        run(budget.job(png, 100)),
        DecodeAnswer::Failed(DecodeError::TooLarge)
    ));
}

#[test]
fn a_missing_iend_is_ignored_once_the_image_is_complete() {
    let budget = Budget::new();
    let good = solid(64, 64, [1, 2, 3, 4]);
    let (w, h, pixels) = rgba_of(budget.decode(good[..good.len() - 12].to_vec(), 64, 64));
    assert_eq!((w, h), (64, 64));
    assert!(pixels.chunks_exact(4).all(|p| p == [1, 2, 3, 4]));
}

#[test]
fn broken_files_are_bad_png_and_release_everything() {
    let budget = Budget::new();
    let good = solid(64, 64, [1, 2, 3, 4]);
    let mut crc = good.clone();
    let at = 8 + 8 + 13; // the IHDR checksum: a later one may lie past the last row
    crc[at] ^= 0xFF;
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("signature only", good[..8].to_vec()),
        ("truncated", good[..good.len() / 2].to_vec()),
        ("bad crc", crc),
        ("zero width", file(&Spec::new(0, 4, 8, 0), &[], &[])),
        ("not a png", vec![0x42; 200]),
    ];
    for (name, png) in cases {
        let answer = budget.decode(png, 64, 64);
        assert!(
            matches!(answer, DecodeAnswer::Failed(DecodeError::BadPng)),
            "{name}: {answer:?}"
        );
    }
    assert_eq!(budget.pool.used(), 0);
}

/// Packs bits least-significant first, as deflate does.
struct Bits {
    out: Vec<u8>,
    acc: u32,
    used: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.acc |= value << self.used;
        self.used += count;
        while self.used >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.used -= 8;
        }
    }

    /// A Huffman code, which deflate packs most-significant bit first.
    fn code(&mut self, code: u32, count: u32) {
        self.put(code.reverse_bits() >> (32 - count), count);
    }
}

/// A zlib stream of `head` followed by `1 + 258 * matches` zero bytes, built without a
/// compressor: a stored block for `head`, then one fixed-Huffman block holding a literal zero and
/// `matches` copies of "length 258, distance 1" (13 bits each, about 160 to 1).
fn zlib_with_zero_tail(head: &[u8], matches: usize) -> Vec<u8> {
    let mut out = vec![0x78, 0x01, 0x00];
    out.extend_from_slice(&(head.len() as u16).to_le_bytes());
    out.extend_from_slice(&(!(head.len() as u16)).to_le_bytes());
    out.extend_from_slice(head);
    let mut bits = Bits {
        out: Vec::new(),
        acc: 0,
        used: 0,
    };
    bits.put(1, 1); // final block
    bits.put(1, 2); // fixed Huffman codes
    bits.code(0x30, 8); // literal 0
    for _ in 0..matches {
        bits.code(0xC5, 8); // symbol 285: length 258
        bits.code(0, 5); // distance 1
    }
    bits.code(0, 7); // end of block
    bits.put(0, 7); // flush
    out.extend(bits.out);
    // Adler-32: zeros leave `a` alone and add it to `b` once each.
    let (mut a, mut b) = (1_u64, 0_u64);
    for &byte in head {
        a = (a + u64::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    b = (b + (1 + 258 * matches as u64) % 65_521 * a) % 65_521;
    out.extend_from_slice(&((b << 16 | a) as u32).to_be_bytes());
    out
}

// Once the last row is read the image is complete: surplus IDAT data is ignored, as libpng does,
// and never inflated (a deflate bomb after a tiny image must not cost worker CPU).
#[test]
fn surplus_idat_data_is_ignored_and_never_inflated() {
    let budget = Budget::new();
    let spec = Spec::new(2, 2, 8, 2);
    let mut stream = Vec::new();
    let mut want = Vec::new();
    for y in 0..2u8 {
        stream.push(0);
        for x in 0..2u8 {
            stream.extend_from_slice(&[10 * y + x, 20 + x, 30 + y]);
            want.extend_from_slice(&[10 * y + x, 20 + x, 30 + y, 255]);
        }
    }
    let idat = zlib_with_zero_tail(&stream, SURPLUS_MATCHES);
    let mut png = file_from_stream(&spec, &[], &[]);
    png.truncate(8 + 25); // signature + IHDR: drop the file's own empty IDAT and IEND
    png.extend(chunk(b"IDAT", &idat));
    png.extend(chunk(b"IEND", &[]));
    let started = std::time::Instant::now();
    let answer = budget.decode(png, 2, 2);
    let took = started.elapsed();
    let (width, height, pixels) = rgba_of(answer);
    assert_eq!((width, height), (2, 2));
    assert_eq!(pixels, want);
    assert!(took.as_millis() < 500, "took {took:?}");
}

/// 8 GiB of surplus zeros in a 50 MB stream: well past what a decode may spend its time on.
const SURPLUS_MATCHES: usize = (8 << 30) / 258;

#[test]
fn a_png_whose_idat_is_too_short_fails() {
    let budget = Budget::new();
    let spec = Spec::new(2, 2, 8, 0);
    let short = file_from_stream(&spec, &[0, 1, 2], &[]);
    assert!(matches!(
        budget.decode(short, 2, 2),
        DecodeAnswer::Failed(DecodeError::BadPng)
    ));
}

#[test]
fn text_and_icc_chunks_before_the_image_are_skipped() {
    let budget = Budget::new();
    let bomb = compress_to_vec_zlib(&vec![b'a'; 4 * 1024 * 1024], 9);
    let mut ztxt = b"Comment\0\0".to_vec();
    ztxt.extend_from_slice(&bomb);
    let mut iccp = b"profile\0\0".to_vec();
    iccp.extend_from_slice(&bomb);
    let extra = vec![
        chunk(b"zTXt", &ztxt),
        chunk(b"iCCP", &iccp),
        chunk(b"tEXt", b"k\0v"),
    ];
    let png = file(&Spec::new(1, 1, 8, 0), &[77], &extra);
    let (_, _, rgba) = rgba_of(budget.decode(png, 1, 1));
    assert_eq!(rgba, vec![77, 77, 77, 255]);
}

#[test]
fn a_cancelled_png_job_returns_cancelled_and_frees_its_leases() {
    let budget = Budget::new();
    let job = budget.job(solid(64, 64, [1, 2, 3, 4]), 64 * 64 * 4);
    job.cancel.store(true, Ordering::Release);
    assert!(matches!(
        run(job),
        DecodeAnswer::Failed(DecodeError::Cancelled)
    ));
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn the_output_lease_comes_back_inside_the_pixel_buffer() {
    let budget = Budget::new();
    let png = solid(2, 2, [1, 2, 3, 4]);
    match run(budget.job(png, 4_096)) {
        DecodeAnswer::Pixels { buf, .. } => {
            assert_eq!(buf.lease_bytes(), 4_096);
            assert_eq!(buf.bytes.len(), 16);
            assert!(buf.belongs_to(&budget.pool, &budget.pane));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(budget.pool.used(), 0);
}

#[test]
fn png_decode_uses_bounded_stack() {
    let budget = Budget::new();
    let job = budget.job(solid(512, 512, [5, 6, 7, 8]), 512 * 512 * 4);
    let worker = thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || run(job))
        .expect("spawn");
    let (_, _, rgba) = rgba_of(worker.join().expect("no stack overflow"));
    assert_eq!(rgba.len(), 512 * 512 * 4);
}
