//! Reading the whole of a screen: history, the open line, pending rows and live rows.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{BlockCache, LineResume, Pos, ReadLimits, DEFAULT_CACHE_BYTES};

fn text_of_everything(rig: &Rig) -> String {
    let lines = rig.s.lines(&rig.t).unwrap();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = String::new();
    let lim = ReadLimits {
        max_lines: usize::MAX,
        max_bytes: 1 << 24,
        max_blocks_decoded: 64,
    };
    let b = lines.bounds();
    lines
        .read_lines(
            Pos {
                line: b.first_line,
                off: 0,
            },
            &lim,
            LineResume::default(),
            &mut cache,
            &mut out,
        )
        .unwrap();
    out
}

/// Catches: live rows read from stale text, an open line that is not joined with the live rows
/// that continue it, or pending rows skipped.
#[test]
fn a_screen_reads_as_all_its_lines_in_order() {
    let mut rig = Rig::new(4, 10).small_blocks(8);
    for i in 0..30 {
        rig.line(&format!("row {i:02}"));
    }
    rig.line(&"w".repeat(35)); // wraps over several rows: one logical line
    rig.line("last");
    let all = text_of_everything(&rig);
    assert!(all.starts_with("row 00\n"));
    assert!(all.contains(&format!("\n{}\n", "w".repeat(35))));
    assert!(all.trim_end().ends_with("last"));
    assert!(all.matches('\n').count() >= 32);
}

#[test]
fn an_open_line_continues_into_the_live_rows_without_a_newline() {
    let mut rig = Rig::new(3, 10).small_blocks(8);
    rig.line(&"c".repeat(55));
    rig.lines(2, "x");
    let all = text_of_everything(&rig);
    assert!(
        all.contains(&"c".repeat(55)),
        "one line, not split at the freeze boundary"
    );
}

#[test]
fn the_screen_lines_value_is_a_snapshot_of_the_moment() {
    let mut rig = Rig::new(4, 20);
    rig.line("before");
    let lines = rig.s.lines(&rig.t).unwrap();
    rig.line("after");
    let mut out = String::new();
    let b = lines.bounds();
    lines
        .read_lines(
            Pos {
                line: b.first_line,
                off: 0,
            },
            &ReadLimits {
                max_lines: 100,
                max_bytes: 1 << 16,
                max_blocks_decoded: 8,
            },
            LineResume::default(),
            &mut BlockCache::new(DEFAULT_CACHE_BYTES),
            &mut out,
        )
        .unwrap();
    assert!(!out.contains("after"));
}

/// Catches: the trait and the inherent methods drifting apart (a host reads through the trait).
#[test]
fn the_trait_answers_like_the_inherent_methods_for_both_sources() {
    use tililix_engine::storage::{LineResume, LineSource, Pos, ReadLimits};
    fn first_text(src: &impl LineSource) -> String {
        let b = src.bounds();
        let lim = ReadLimits {
            max_lines: 1,
            max_bytes: 1 << 16,
            max_blocks_decoded: 4,
        };
        let mut out = String::new();
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        LineSource::read_lines(
            src,
            Pos {
                line: b.first_line,
                off: 0,
            },
            &lim,
            LineResume::default(),
            &mut cache,
            &mut out,
        )
        .unwrap();
        out
    }
    let mut rig = Rig::new(4, 20).small_blocks(4);
    rig.lines(20, "q");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let lines = rig.s.lines(&rig.t).unwrap();
    assert_eq!(first_text(&snap), first_text(&lines));
}
