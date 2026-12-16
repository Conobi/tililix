//! `dhat`: the loader's own allocation: nothing with graphics off, nothing for a refused
//! command, one staged buffer for an upload.

#![cfg(not(shuttle))]

use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::rig::fakes::b64;
use tililix_engine::graphics::rig::Rig;
use tililix_engine::parser::Flow;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn the_loader_allocates_only_what_an_upload_needs() {
    let limits = GraphicsLimits::default();
    let mut off = Rig::new(&limits);
    off.host.graphics_on = false;
    let mut refused = Rig::new(&limits);
    let mut upload = Rig::new(&limits);
    let noise = vec![b'A'; 1 << 20];
    let mut refused_bytes = b"a=t,f=7,s=1,v=1,i=1;".to_vec();
    refused_bytes.extend_from_slice(&noise);
    let pixels: Vec<u8> = (0..512 * 512 * 4).map(|i| (i % 251) as u8).collect();
    let mut upload_bytes = b"a=t,f=32,s=512,v=512,i=1;".to_vec();
    upload_bytes.extend_from_slice(&b64(&pixels));
    let _profiler = dhat::Profiler::builder().testing().build();

    let before = dhat::HeapStats::get().total_blocks;
    assert_eq!(off.apc_sliced(&refused_bytes, 65_536), Flow::AbortStream);
    assert_eq!(
        dhat::HeapStats::get().total_blocks,
        before,
        "graphics off allocates nothing"
    );

    let before = dhat::HeapStats::get().total_bytes;
    assert_eq!(refused.apc_sliced(&refused_bytes, 65_536), Flow::Continue);
    let used = dhat::HeapStats::get().total_bytes - before;
    assert!(
        used < 16 << 10,
        "a refused first chunk is drained, not staged: {used} bytes"
    );
    assert_eq!(refused.replies.len(), 1);

    assert_eq!(upload.apc_sliced(&upload_bytes, 65_536), Flow::Continue);
    let peak = dhat::HeapStats::get().max_bytes as u64;
    let image = pixels.len() as u64;
    assert!(
        peak < 2 * image + (256 << 10),
        "peak {peak} bytes for a {image}-byte upload: no whole-text buffer"
    );
    assert_eq!(upload.host.transfers.stats().bytes_copied_under_lock, 0);
    assert_eq!(
        &*upload.host.store.images[0].pixels.bytes,
        pixels.as_slice()
    );
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    the_loader_allocates_only_what_an_upload_needs();
}
