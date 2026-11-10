//! Cost of the draw's pixel copy under the terminal lock: `begin_snapshot` on a terminal
//! holding one fresh image of 1, 4 and 16 MiB, RGB and RGBA. Reports, never fails.
//!
//!   cargo test --release -p tililix-vt --test copy_cost -- --ignored --nocapture --test-threads=1
#![deny(unsafe_code)]

mod common;

use common::{transmit, Rig};
use std::time::Instant;

#[test]
#[ignore = "reports timings; run in release with --ignored --nocapture"]
fn copy_cost() {
    for (label, bpp) in [("RGB", 3usize), ("RGBA", 4)] {
        for mib in [1usize, 4, 16] {
            let side_w = 1024u32;
            let side_h = u32::try_from(mib * (1 << 20) / (side_w as usize * bpp)).expect("fits");
            let pixels = vec![0x7fu8; side_w as usize * side_h as usize * bpp];
            let mut rig = Rig::new(24, 80);
            rig.term.feed(&transmit(
                "a=T,i=1,c=10,r=5,q=2",
                side_w,
                side_h,
                bpp,
                &pixels,
            ));
            let started = Instant::now();
            let frame = rig.refresh();
            let held = started.elapsed();
            assert_eq!(frame.entries.len(), 1, "{label} {mib} MiB was not listed");
            println!("{label} {mib:>2} MiB ({side_w}x{side_h}): begin_snapshot {held:?}");
        }
    }
}

/// 100,000 placements of one image: the cost of reading and ordering a hostile list.
/// Measurement only: reading is capped at `MAX_READ_ENTRIES`, so this should stay flat.
#[test]
#[ignore = "reports timings; run in release with --ignored --nocapture"]
fn many_placements_cost() {
    let mut rig = Rig::new(2, 10);
    let mut bytes = b"\x1b_Ga=t,f=32,s=1,v=1,i=5,q=2;/wAA/w==\x1b\\\x1b[1;1H".to_vec();
    for n in 1..=100_000u32 {
        bytes.extend_from_slice(format!("\x1b_Ga=p,i=5,p={n},c=1,r=1,C=1,q=2\x1b\\").as_bytes());
    }
    rig.term.feed(&bytes);
    let started = Instant::now();
    let frame = rig.refresh();
    println!(
        "100000 placements: begin_snapshot {:?}, {} kept",
        started.elapsed(),
        frame.entries.len()
    );
}
