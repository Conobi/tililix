//! Unit tests of the shared scene module, compiled into one test binary (render_cpu) only:
//! every binary that includes `scene_common` would otherwise run the same tests again.

use crate::scene_common::*;
use std::time::{Duration, Instant};
use tililix_render::compat::Snapshot;
use tililix_render::types::FrameStats;

#[test]
fn percentiles_take_the_nearest_rank() {
    let mut samples: Vec<u64> = (1..=200).rev().collect();
    assert_eq!(percentiles(&mut samples), (100, 190, 200));
    assert_eq!(percentiles(&mut [7]), (7, 7, 7));
    assert_eq!(percentiles(&mut []), (0, 0, 0));
}

fn report(stats: FrameStats) -> SceneReport {
    SceneReport {
        scene: SceneId::Sgr200x50,
        renderer: "probe".into(),
        warmup: 20,
        frames: 200,
        p50_ns: 1_250_000,
        p95_ns: 2_000_400,
        max_ns: 3_000_000,
        stats,
    }
}

#[test]
fn a_report_without_counters_stops_after_the_times() {
    assert_eq!(
        report(FrameStats::default()).line(),
        "render_cpu scene=sgr_200x50 renderer=probe warmup=20 frames=200 \
         p50_us=1250.0 p95_us=2000.4 max_us=3000.0"
    );
}

#[test]
fn a_report_appends_counters_and_the_hit_rate() {
    let stats = FrameStats {
        frames_built: 200,
        draw_calls: 1200,
        shape_hits: 300,
        shape_misses: 100,
        ..FrameStats::default()
    };
    let line = report(stats).line();
    assert!(
        line.ends_with(
            " built=200 draws=1200 rows=0 rebuilt=0 up_atlas=0 up_inst=0 up_img=0 \
             tex_allocs=0 tex_alloc=0 growths=0 resets=0 raster=0 hits=300 misses=100 \
             hit_rate=75.0%"
        ),
        "{line}"
    );
}

#[test]
fn the_hit_rate_needs_a_lookup() {
    assert_eq!(report(FrameStats::default()).hit_rate(), None);
    let stats = FrameStats {
        shape_hits: 3,
        shape_misses: 1,
        ..FrameStats::default()
    };
    assert_eq!(report(stats).hit_rate(), Some(0.75));
}

const ALL: [SceneId; 8] = [
    SceneId::Full200x50,
    SceneId::Sgr200x50,
    SceneId::Unicode200x50,
    SceneId::OneDirtyRow,
    SceneId::SourceCat,
    SceneId::LsR,
    SceneId::Flood4x,
    SceneId::Kitty200x50,
];

/// `scene_bytes` panics on a hash mismatch, so this pins every generator.
#[test]
fn every_scene_matches_its_pinned_hash() {
    for id in ALL {
        let expected = if id == SceneId::Kitty200x50 { 2 } else { 1 };
        assert_eq!(scene_bytes(id).len(), expected, "{id:?}");
    }
}

#[test]
fn the_flood_is_sixty_four_slices() {
    assert_eq!(scene_bytes(SceneId::Flood4x)[0].len(), 64 * (16 << 10));
}

#[test]
#[should_panic(expected = "generator changed")]
fn a_changed_stream_fails_its_hash() {
    checked(SceneId::Full200x50, b"not the scene".to_vec(), FULL_SHA256);
}

#[test]
fn base64_matches_the_rfc_vectors() {
    assert_eq!(base64(b"Man"), "TWFu");
    assert_eq!(base64(b"Ma"), "TWE=");
    assert_eq!(base64(b"M"), "TQ==");
    assert_eq!(base64(&[0, 0, 255, 255]), "AAD//w==");
}

#[test]
fn line_splitting_keeps_screens_bare_and_streams_terminated() {
    assert_eq!(
        screen_lines(b"\x1b[H\x1b[2Jab\r\ncd"),
        [b"ab".to_vec(), b"cd".to_vec()]
    );
    assert_eq!(
        stream_lines(b"a\r\nb\r\nc"),
        [b"a\r\n".to_vec(), b"b\r\n".to_vec(), b"c".to_vec()]
    );
    for id in [
        SceneId::Full200x50,
        SceneId::Sgr200x50,
        SceneId::Unicode200x50,
    ] {
        assert_eq!(
            screen_lines(&scene_bytes(id)[0]).len(),
            50,
            "{id:?}: one line per row"
        );
    }
}

#[test]
fn screen_scenes_never_scroll() {
    for id in [
        SceneId::Full200x50,
        SceneId::Sgr200x50,
        SceneId::Unicode200x50,
        SceneId::OneDirtyRow,
        SceneId::Kitty200x50,
    ] {
        let mut scene = Scene::new(id);
        scene.advance();
        scene.advance();
        let vp = scene.panes[0].snap.viewport();
        assert_eq!(vp.total, vp.len, "{id:?} pushed lines into history: {vp:?}");
    }
}

/// Counts calls and records, per frame, the rows changed since the pane's previous frame.
#[derive(Default)]
struct Probe {
    begun: Vec<(usize, u16, u16)>,
    calls: usize,
    seen: Vec<u64>,
    changed: Vec<usize>,
    changed_rows: Vec<Vec<usize>>,
    stats: Option<FrameStats>,
    budget: Option<(usize, usize)>,
    /// Per call: a hash of the drawn screen's characters.
    screens: Vec<u64>,
}

impl SceneRenderer for Probe {
    fn name(&self) -> &str {
        "probe"
    }

    fn begin_scene(&mut self, panes: usize, rows: u16, cols: u16) {
        self.begun.push((panes, rows, cols));
        self.seen = vec![0; panes];
    }

    fn frame(&mut self, pane: usize, snap: &Snapshot) -> Option<FrameStats> {
        self.calls += 1;
        let rows: Vec<usize> = snap.rows_changed_since(self.seen[pane]).collect();
        self.changed.push(rows.len());
        self.changed_rows.push(rows);
        self.screens.push(screen_hash(snap));
        self.seen[pane] = snap.generation();
        self.stats
    }

    fn frame_budget(&self) -> (usize, usize) {
        self.budget.unwrap_or((WARMUP_FRAMES, MEASURED_FRAMES))
    }
}

#[test]
fn the_first_replay_excludes_the_warm_up_and_reports_it() {
    let mut probe = Probe {
        stats: Some(FrameStats {
            frames_built: 1,
            shape_hits: 3,
            shape_misses: 1,
            ..FrameStats::default()
        }),
        ..Probe::default()
    };
    let reports = run_scene(SceneId::Full200x50, 2, &mut probe);
    assert_eq!(probe.begun, [(1, 50, 200)], "begin_scene once per run");
    assert_eq!(probe.calls, 2 * (WARMUP_FRAMES + MEASURED_FRAMES));
    assert_eq!((reports[0].warmup, reports[0].frames), (20, 200));
    assert_eq!(
        reports[0].stats.frames_built, 200,
        "warm-up counters are not summed"
    );
    assert_eq!(reports[0].hit_rate(), Some(0.75));
    assert_eq!((reports[1].warmup, reports[1].frames), (0, 220));
    assert_eq!(reports[1].renderer, "probe");
}

#[test]
fn a_flood_frame_is_one_slice_on_four_panes() {
    let mut probe = Probe::default();
    let reports = run_scene(SceneId::Flood4x, 1, &mut probe);
    assert_eq!(probe.begun, [(4, 40, 120)]);
    assert_eq!(probe.calls, 64 * 4);
    assert_eq!((reports[0].warmup, reports[0].frames), (20, 44));
    assert_eq!(
        reports[0].stats,
        FrameStats::default(),
        "no counters, nothing summed"
    );
}

#[test]
fn a_smaller_budget_shortens_every_scene_flood_included() {
    let mut probe = Probe {
        budget: Some((10, 40)),
        ..Probe::default()
    };
    let reports = run_scene(SceneId::Full200x50, 2, &mut probe);
    assert_eq!(probe.calls, 2 * 50);
    assert_eq!((reports[0].warmup, reports[0].frames), (10, 40));
    assert_eq!((reports[1].warmup, reports[1].frames), (0, 50));
    let mut probe = Probe {
        budget: Some((10, 40)),
        ..Probe::default()
    };
    let reports = run_scene(SceneId::Flood4x, 1, &mut probe);
    assert_eq!(
        probe.calls,
        50 * 4,
        "one slice per frame, capped by the budget"
    );
    assert_eq!((reports[0].warmup, reports[0].frames), (10, 40));
}

/// Hash of every character on `snap`'s screen.
fn screen_hash(snap: &Snapshot) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let screen = snap.screen();
    let mut hasher = DefaultHasher::new();
    for r in 0..screen.rows() {
        for cell in screen.row(r) {
            cell.c.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The second replay must draw what the first drew, frame for frame, once the screen
/// holds only input of the current replay.
#[test]
fn every_replay_feeds_the_same_input_from_the_start() {
    for (id, budget, settled) in [
        (SceneId::SourceCat, None, 50 / STREAM_LINES_PER_FRAME + 1),
        (SceneId::Flood4x, Some((10, 40)), 1),
    ] {
        let mut probe = Probe {
            budget,
            ..Probe::default()
        };
        run_scene(id, 2, &mut probe);
        let half = probe.screens.len() / 2;
        let (first, second) = probe.screens.split_at(half);
        let panes = id.layout().0;
        assert_eq!(
            first[settled * panes..],
            second[settled * panes..],
            "{id:?}"
        );
    }
}

#[test]
#[should_panic(expected = "leaves no frame to measure")]
fn a_warm_up_as_long_as_the_replay_fails() {
    let mut probe = Probe {
        budget: Some((64, 10)),
        ..Probe::default()
    };
    run_scene(SceneId::Flood4x, 1, &mut probe);
}

#[test]
#[should_panic(expected = "2-minute cap")]
fn a_scene_past_its_cap_fails() {
    check_cap(SceneId::Flood4x, Instant::now(), Duration::ZERO, 0);
}

#[test]
fn screen_scenes_rewrite_every_row_each_frame() {
    for id in [
        SceneId::Full200x50,
        SceneId::Sgr200x50,
        SceneId::Unicode200x50,
    ] {
        let mut probe = Probe::default();
        run_scene(id, 1, &mut probe);
        assert!(
            probe.changed.iter().all(|&n| n == 50),
            "{id:?}: {:?}",
            &probe.changed[..5]
        );
    }
}

/// The cursor leaves its row and comes back every frame; the engine marks rows by content, so
/// only the written row is dirty.
#[test]
fn one_dirty_row_rewrites_only_its_row() {
    use std::collections::BTreeSet;
    let mut probe = Probe::default();
    run_scene(SceneId::OneDirtyRow, 1, &mut probe);
    assert_eq!(
        probe.changed[0], 50,
        "the first frame sees the whole screen"
    );
    for (frame, rows) in probe.changed_rows.iter().enumerate().skip(1) {
        let rows: BTreeSet<usize> = rows.iter().copied().collect();
        let expected = BTreeSet::from([frame % 50]);
        assert_eq!(rows, expected, "frame {frame}");
    }
}

#[test]
fn streamed_scenes_change_rows_on_almost_every_frame() {
    for id in [SceneId::SourceCat, SceneId::LsR] {
        let mut probe = Probe::default();
        run_scene(id, 1, &mut probe);
        let active = probe.changed.iter().filter(|&&n| n > 0).count();
        assert!(
            active * 10 >= probe.changed.len() * 9,
            "{id:?}: {active} active frames"
        );
    }
}

#[test]
fn the_unicode_scene_holds_wide_cells_graphemes_and_box_drawing() {
    let mut scene = Scene::new(SceneId::Unicode200x50);
    scene.advance();
    let screen = scene.panes[0].snap.screen();
    let cells: Vec<_> = (0..screen.rows()).flat_map(|r| screen.row(r)).collect();
    assert!(cells.iter().any(|c| c
        .flags
        .contains(tililix_render::compat::CellFlags::WIDE_CHAR)));
    assert!(
        cells.iter().any(|c| c.extra.is_some()),
        "combining marks and ZWJ clusters"
    );
    assert!(cells
        .iter()
        .any(|c| ('\u{2500}'..='\u{257f}').contains(&c.c)));
    assert!(cells
        .iter()
        .any(|c| ('\u{2800}'..='\u{28ff}').contains(&c.c)));
}

#[test]
fn the_kitty_scene_places_one_image_per_layer_every_frame() {
    use tililix_engine::graphics::display::geometry::Layer;
    let mut scene = Scene::new(SceneId::Kitty200x50);
    for _ in 0..3 {
        scene.advance();
        let kitty = scene.panes[0].snap.kitty();
        assert_eq!(kitty.images.len(), 3, "transmitted once, still stored");
        assert_eq!(kitty.placements.len(), 3);
        for layer in [Layer::BelowBackground, Layer::BelowText, Layer::AboveText] {
            assert!(
                kitty.placements.iter().any(|p| p.layer == layer),
                "{layer:?}"
            );
        }
    }
}
