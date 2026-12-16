//! `dhat`: how much `decode::run` allocates. Alone in its file because dhat owns the allocator.

#![cfg(not(shuttle))]

use miniz_oxide::deflate::compress_to_vec_zlib;
use tililix_engine::graphics::budget::{
    ChargeKind, Charger, GraphicsPool, Lease, NoEvictor, PaneShare,
};
use tililix_engine::graphics::decode::{run, DecodeAnswer, DecodeJob, DecodeKind};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::rig::png::{chunk, file, solid, Spec};
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::atomic::AtomicBool;
use tililix_engine::sync::Arc;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

struct Budget {
    pool: Arc<GraphicsPool>,
    pane: Arc<PaneShare>,
}

impl Budget {
    fn lease(&self, bytes: u64) -> Lease {
        let mut none = NoEvictor;
        Charger::new(&self.pool, &self.pane, ScreenKey::Primary, &mut none, None)
            .charge(bytes, ChargeKind::DecodeOutput)
            .expect("fits")
    }

    fn job(&self, kind: DecodeKind, input: Vec<u8>, output: u64) -> DecodeJob {
        DecodeJob {
            kind,
            input_lease: self.lease(input.len() as u64),
            input,
            output_lease: self.lease(output),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

fn allocated() -> u64 {
    dhat::HeapStats::get().total_bytes
}

fn decoder_allocation_is_one_output_buffer_and_nothing_for_refusals() {
    let limits = GraphicsLimits::default();
    let b = Budget {
        pool: GraphicsPool::new(limits.pool_bytes()),
        pane: PaneShare::new(&limits),
    };
    // Inputs are built before the profiler starts so only `run` is counted.
    let big_header = solid(2_000, 2_000, [1, 2, 3, 4]);
    let mb = solid(1_000, 1_000, [5, 6, 7, 8]);
    let bomb = compress_to_vec_zlib(&vec![0_u8; 8 << 20], 9);
    let mut ztxt = b"Comment\0\0".to_vec();
    ztxt.extend_from_slice(&compress_to_vec_zlib(&vec![b'a'; 4 << 20], 9));
    let with_text = file(&Spec::new(1, 1, 8, 0), &[77], &[chunk(b"zTXt", &ztxt)]);
    let rgb = vec![9_u8; 1_000 * 1_000 * 3];

    let jobs = [
        b.job(DecodeKind::Png, big_header, 1_000),
        b.job(DecodeKind::Png, mb, 4_000_000),
        b.job(DecodeKind::Zlib { limit: 4 }, bomb, 4),
        b.job(DecodeKind::Png, with_text, 256),
        b.job(
            DecodeKind::WidenRgb {
                width: 1_000,
                height: 1_000,
            },
            rgb,
            4_000_000,
        ),
    ];
    let [refused, png, zbomb, text, widen] = jobs;
    let _profiler = dhat::Profiler::builder().testing().build();

    let before = allocated();
    assert!(matches!(run(refused), DecodeAnswer::Failed(_)));
    let used = allocated() - before;
    assert!(
        used < 1 << 20,
        "png-header-over-budget-allocates-nothing: {used} bytes for a 16 MB image"
    );

    let before = allocated();
    assert!(matches!(run(png), DecodeAnswer::Pixels { .. }));
    let used = allocated() - before;
    assert!(
        (4_000_000..4_000_000 + (3 << 19)).contains(&used),
        "png-peak-is-one-output-buffer: {used} bytes for a 4 MB image"
    );

    let before = allocated();
    assert!(matches!(run(zbomb), DecodeAnswer::Failed(_)));
    let used = allocated() - before;
    assert!(
        used < 256 << 10,
        "zlib-bomb-stops-at-the-expected-size: {used} bytes"
    );

    let before = allocated();
    assert!(matches!(run(text), DecodeAnswer::Pixels { .. }));
    let used = allocated() - before;
    assert!(
        used < 1 << 20,
        "png-with-a-large-ztxt-allocates-no-metadata: {used} bytes"
    );

    let before = allocated();
    assert!(matches!(run(widen), DecodeAnswer::Pixels { .. }));
    let used = allocated() - before;
    assert!(
        (4_000_000..4_000_000 + (1 << 18)).contains(&used),
        "widen: {used} bytes"
    );
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    decoder_allocation_is_one_output_buffer_and_nothing_for_refusals();
}
