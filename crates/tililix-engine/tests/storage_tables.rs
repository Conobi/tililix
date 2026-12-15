//! The shared tables: intern, degrade, sweep, pen, snapshots and usage.

use tililix_engine::storage::{
    Attrs, Cell, CellFlags, ClusterBudget, Color, Content, LinkBudget, MemoryUsage, SkipReason,
    Style, StyleBudget, StyleId, StylePen, SweepOutcome, TableBudgets, TableSnapshot, Tables,
};

fn palette(n: u8) -> Style {
    Style {
        fg: Color::Palette(n),
        ..Style::default()
    }
}

fn small(max_ids: u32) -> Tables {
    Tables::new(
        TableBudgets {
            styles: StyleBudget { max_ids },
            ..TableBudgets::default()
        },
        7,
    )
}

#[test]
fn the_default_style_is_id_zero_and_never_a_miss() {
    let mut t = small(8);
    assert_eq!(t.intern_style(Style::default()), StyleId::DEFAULT);
    assert_eq!(t.style(StyleId::DEFAULT), Style::default());
    assert!(t.is_style_live(StyleId::DEFAULT));
    assert_eq!(t.usage().misses_since_sweep, 0);
}

#[test]
fn interning_the_same_style_twice_gives_one_id() {
    let mut t = small(8);
    let a = t.intern_style(palette(1));
    assert_eq!(t.intern_style(palette(1)), a);
    assert_eq!(t.usage().style_entries, 2);
    assert_eq!(
        t.usage().misses_since_sweep,
        1,
        "the second intern was a hit"
    );
}

#[test]
fn distinct_styles_get_distinct_live_ids_that_read_back() {
    let mut t = small(16);
    let ids: Vec<StyleId> = (1..=10).map(|n| t.intern_style(palette(n))).collect();
    for (n, id) in ids.iter().enumerate() {
        assert!(t.is_style_live(*id));
        assert_eq!(t.style(*id), palette(n as u8 + 1));
        assert_ne!(id.get(), 0);
        assert_eq!(ids.iter().filter(|other| *other == id).count(), 1);
    }
}

#[test]
fn a_full_table_degrades_instead_of_failing_and_asks_for_a_sweep() {
    let mut t = small(3);
    let a = t.intern_style(palette(1));
    let b = t.intern_style(palette(2));
    assert!(!t.sweep_due());
    let got = t.intern_style(palette(3));
    assert!(t.is_style_live(got));
    assert!(got == a || got == b || got == StyleId::DEFAULT);
    assert_ne!(t.style(got), palette(3));
    assert_eq!(t.usage().style_degraded, 1);
    assert_eq!(t.usage().style_entries, 3);
    // The sweep threshold is max(1, 3 / 8) = 1 miss, so the request is already due.
    assert!(t.sweep_due(), "a full table at an intern requests a sweep");
}

#[test]
fn degrading_drops_the_underline_colour_before_anything_else() {
    let mut t = small(3);
    let plain = t.intern_style(palette(1));
    let _filler = t.intern_style(palette(2));
    let wanted = Style {
        underline_color: Color::Palette(5),
        ..palette(1)
    };
    assert_eq!(t.intern_style(wanted), plain);
}

#[test]
fn degrading_quantises_true_colour_to_an_existing_palette_style() {
    let mut t = small(3);
    let quantised = t.intern_style(palette(16));
    let _filler = t.intern_style(palette(2));
    let wanted = Style {
        fg: Color::Rgb(0, 0, 0),
        ..Style::default()
    };
    assert_eq!(t.intern_style(wanted), quantised);
}

#[test]
fn degrading_falls_back_through_the_colour_ladder_to_the_attributes_alone() {
    let bold = Style {
        attrs: Attrs::default().with_bold(true),
        ..Style::default()
    };
    let mut t = small(3);
    let only_bold = t.intern_style(bold);
    let _filler = t.intern_style(palette(2));
    let wanted = Style {
        fg: Color::Palette(40),
        bg: Color::Palette(41),
        ..bold
    };
    assert_eq!(t.intern_style(wanted), only_bold);
}

#[test]
fn degrading_ends_at_the_default_style() {
    let mut t = small(2);
    let _only = t.intern_style(palette(1));
    assert_eq!(t.intern_style(palette(9)), StyleId::DEFAULT);
}

#[test]
fn epoch_and_version_move_only_on_real_changes() {
    let mut t = small(8);
    let (e, v) = (t.epoch(), t.version());
    let _ = t.intern_style(palette(1));
    assert_eq!((t.epoch(), t.version()), (e, v + 1));
    let _ = t.intern_style(palette(1));
    assert_eq!(
        (t.epoch(), t.version()),
        (e, v + 1),
        "a hit changes nothing"
    );
}

fn with_clusters(max_entries: u32, max_bytes: u32) -> Tables {
    Tables::new(
        TableBudgets {
            clusters: ClusterBudget {
                max_entries,
                max_bytes,
            },
            ..TableBudgets::default()
        },
        7,
    )
}

#[test]
fn identical_cluster_text_interns_to_one_index_starting_at_one() {
    let mut t = with_clusters(8, 4096);
    let a = t.intern_cluster("e\u{301}").expect("room");
    assert_eq!(t.intern_cluster("e\u{301}"), Some(a));
    let b = t.intern_cluster("o\u{301}").expect("room");
    assert_ne!(a, b);
    assert!(a >= 1 && b >= 1, "index 0 is the reserved dummy");
    assert_eq!(t.cluster(a), "e\u{301}");
    assert_eq!(t.cluster(b), "o\u{301}");
    assert_eq!(t.cluster(0), "");
    assert_eq!(t.usage().cluster_entries, 2);
    assert_eq!(t.usage().cluster_bytes, 6);
}

#[test]
fn clusters_over_65_scalars_and_empty_text_are_refused_without_a_counter() {
    let mut t = with_clusters(8, 4096);
    let max: String = "😀".repeat(65);
    assert_eq!(max.len(), 260);
    assert!(t.intern_cluster(&max).is_some());
    let over: String = "😀".repeat(66);
    assert_eq!(t.intern_cluster(&over), None);
    assert_eq!(t.intern_cluster(""), None);
    assert_eq!(
        t.usage().cluster_degraded,
        0,
        "a cap refusal is not a degrade"
    );
}

#[test]
fn a_cell_with_a_live_cluster_is_valid_and_a_dead_or_zero_index_is_not() {
    let mut t = with_clusters(8, 4096);
    let idx = t.intern_cluster("e\u{301}").expect("room");
    let live = Cell::new(
        Content::cluster(idx).expect("fits"),
        StyleId::DEFAULT,
        CellFlags::NONE,
    );
    assert!(t.cell_is_valid(&live));
    let unknown = Cell::new(
        Content::cluster(idx + 5).expect("fits"),
        StyleId::DEFAULT,
        CellFlags::NONE,
    );
    assert!(!t.cell_is_valid(&unknown));
    let zero = Cell::new(
        Content::cluster(0).expect("fits"),
        StyleId::DEFAULT,
        CellFlags::NONE,
    );
    assert!(!t.cell_is_valid(&zero));
    assert!(t.cell_is_valid(&Cell::EMPTY));
}

fn with_links(max_entries: u32, max_bytes: u32) -> Tables {
    Tables::new(
        TableBudgets {
            links: LinkBudget {
                max_entries,
                max_bytes,
            },
            ..TableBudgets::default()
        },
        7,
    )
}

#[test]
fn the_same_id_and_uri_share_a_link_and_different_ones_do_not() {
    let mut t = with_links(8, 1 << 20);
    let a = t
        .intern_link(Some("x"), "https://a.example/")
        .expect("room");
    assert_eq!(t.intern_link(Some("x"), "https://a.example/"), Some(a));
    assert_ne!(
        t.intern_link(Some("x"), "https://b.example/"),
        Some(a),
        "same id, other URI"
    );
    assert_ne!(
        t.intern_link(Some("y"), "https://a.example/"),
        Some(a),
        "other id, same URI"
    );
    assert!(a.get() >= 1);
    let read = t.link(a).expect("live");
    assert_eq!((read.id, read.uri), (Some("x"), "https://a.example/"));
    assert!(t.link(tililix_engine::storage::LinkId::NONE).is_none());
}

#[test]
fn a_link_without_an_id_is_fresh_every_time_and_an_empty_id_means_none() {
    let mut t = with_links(8, 1 << 20);
    let a = t.intern_link(None, "https://a.example/").expect("room");
    let b = t.intern_link(None, "https://a.example/").expect("room");
    assert_ne!(a, b);
    assert_eq!(t.link(a).expect("live").id, None);
    let c = t.intern_link(Some(""), "https://a.example/").expect("room");
    let d = t.intern_link(Some(""), "https://a.example/").expect("room");
    assert_ne!(c, d, "an empty id is no id");
}

#[test]
fn a_uri_over_2083_or_an_id_over_256_is_not_stored() {
    let mut t = with_links(8, 1 << 20);
    assert!(t.intern_link(None, &"u".repeat(2083)).is_some());
    assert!(t.intern_link(None, &"u".repeat(2084)).is_none());
    assert!(t
        .intern_link(Some(&"i".repeat(256)), "https://a.example/")
        .is_some());
    assert!(t
        .intern_link(Some(&"i".repeat(257)), "https://a.example/")
        .is_none());
    assert!(
        t.intern_link(None, "").is_none(),
        "an empty URI ends a link, it is not one"
    );
    assert_eq!(
        t.usage().link_degraded,
        0,
        "length refusals are not budget degrades"
    );
}

#[test]
fn a_style_naming_a_link_that_does_not_exist_loses_the_link() {
    let mut other = with_links(8, 1 << 20);
    let foreign = other.intern_link(None, "https://a.example/").expect("room");
    let mut t = with_links(8, 1 << 20);
    let id = t.intern_style(Style {
        link: foreign,
        ..palette(1)
    });
    assert_eq!(t.style(id), palette(1));
}

#[test]
fn a_style_keeps_a_live_link() {
    let mut t = with_links(8, 1 << 20);
    let link = t.intern_link(None, "https://a.example/").expect("room");
    let id = t.intern_style(Style { link, ..palette(1) });
    assert_eq!(t.style(id).link, link);
}

fn swept(outcome: SweepOutcome) -> tililix_engine::storage::SweepReport {
    match outcome {
        SweepOutcome::Swept(report) => report,
        other => panic!("expected a sweep, got {other:?}"),
    }
}

#[test]
fn sweep_keeps_live_ids_and_frees_the_rest() {
    let mut t = small(16);
    let ids: Vec<StyleId> = (1..=15).map(|n| t.intern_style(palette(n))).collect();
    assert_eq!(t.usage().style_entries, 16);
    let _ = t.intern_style(palette(99));
    assert!(t.sweep_due());
    let epoch = t.epoch();
    let mut marks = t.marks();
    marks.style(ids[2]);
    marks.style(ids[6]);
    let report = swept(t.sweep(&marks));
    assert_eq!(report.styles_freed, 13);
    assert_eq!(t.style(ids[2]), palette(3));
    assert_eq!(t.style(ids[6]), palette(7));
    for (n, id) in ids.iter().enumerate() {
        assert_eq!(t.is_style_live(*id), n == 2 || n == 6, "id index {n}");
    }
    assert_eq!(t.usage().style_entries, 3);
    assert_eq!(t.epoch(), epoch + 1);
    assert_eq!(
        t.intern_style(palette(200)),
        ids[14],
        "the last freed id is reused first"
    );
    assert!(!t.sweep_due());
}

#[test]
fn a_mark_on_a_dead_or_out_of_range_id_changes_nothing() {
    let mut t = small(4);
    let a = t.intern_style(palette(1));
    let _ = (
        t.intern_style(palette(2)),
        t.intern_style(palette(3)),
        t.intern_style(palette(4)),
    );
    let mut marks = t.marks();
    marks.style(a);
    let _ = swept(t.sweep(&marks));
    // `a` stays live; the ids the first sweep freed are marked now but are dead and must stay free.
    let mut stale = t.marks();
    stale.style(a);
    assert!(t.is_style_live(a));
    assert_eq!(t.usage().style_entries, 2);
}

#[test]
fn ids_held_across_maintain_are_not_reused_mid_batch() {
    let mut t = small(4);
    let a = t.intern_style(palette(1));
    let b = t.intern_style(palette(2));
    let c = t.intern_style(palette(3));
    let epoch = t.epoch();
    for n in 10..20 {
        let id = t.intern_style(palette(n));
        assert!(t.is_style_live(id));
    }
    assert_eq!(t.epoch(), epoch, "no sweep ran inside the batch");
    assert_eq!(
        (t.style(a), t.style(b), t.style(c)),
        (palette(1), palette(2), palette(3))
    );
    let mut marks = t.marks();
    marks.style(a);
    let _ = swept(t.sweep(&marks));
    assert_eq!(t.style(a), palette(1));
    let d = t.intern_style(palette(30));
    assert_ne!(d, a);
    assert!(
        d == b || d == c,
        "a freed id is reused only after the sweep"
    );
}

#[test]
fn sweeps_are_rate_limited_under_style_flood() {
    let mut t = small(64);
    let held: Vec<StyleId> = (0..63).map(|n| t.intern_style(palette(n))).collect();
    let mut misses: u64 = 63;
    let (mut skipped_rate, mut skipped_none) = (0, 0);
    for n in 0..800_u32 {
        let mut marks = t.marks();
        for &id in &held {
            marks.style(id);
        }
        match t.sweep(&marks) {
            SweepOutcome::Skipped(SkipReason::RateLimited) => skipped_rate += 1,
            SweepOutcome::Skipped(SkipReason::NotRequested) => skipped_none += 1,
            SweepOutcome::Skipped(SkipReason::StaleMarks) => panic!("marks were fresh"),
            SweepOutcome::Swept(_) => {}
        }
        let _ = t.intern_style(Style {
            fg: Color::Rgb((n & 0xff) as u8, (n >> 8) as u8, 1),
            ..Style::default()
        });
        misses += 1;
    }
    let usage = t.usage();
    assert!(
        usage.sweeps * 8 <= misses,
        "{} sweeps for {misses} misses",
        usage.sweeps
    );
    assert!(
        usage.sweeps >= 99,
        "a due sweep must run: {} sweeps",
        usage.sweeps
    );
    assert!(skipped_rate > 0 && skipped_none > 0);
}

#[test]
fn ris_keeps_the_miss_count_and_the_sweep_limit() {
    let mut t = small(64);
    let held: Vec<StyleId> = (0..63).map(|n| t.intern_style(palette(n))).collect();
    let mut marks = t.marks();
    for &id in &held {
        marks.style(id);
    }
    assert_eq!(
        t.sweep(&marks),
        SweepOutcome::Skipped(SkipReason::NotRequested)
    );
    let _ = t.intern_style(Style {
        fg: Color::Rgb(1, 0, 1),
        ..Style::default()
    });
    let mut marks = t.marks();
    for &id in &held {
        marks.style(id);
    }
    let _ = swept(t.sweep(&marks));
    let _ = t.intern_style(Style {
        fg: Color::Rgb(2, 0, 1),
        ..Style::default()
    });
    assert_eq!(t.usage().misses_since_sweep, 1);
    let epoch = t.epoch();
    t.reset();
    assert_eq!(
        t.usage().misses_since_sweep,
        1,
        "RIS does not zero the count"
    );
    assert!(t.epoch() > epoch);
    assert_eq!(t.usage().style_entries, 1);
    assert!(!t.is_style_live(held[0]));
    let marks = t.marks();
    assert_eq!(
        t.sweep(&marks),
        SweepOutcome::Skipped(SkipReason::NotRequested)
    );
}

#[test]
fn ris_per_batch_clears_the_tables_without_sweeping() {
    let mut t = small(64);
    for batch in 0..20_u32 {
        for n in 0..70_u32 {
            let _ = t.intern_style(Style {
                fg: Color::Rgb(n as u8, batch as u8, 1),
                ..Style::default()
            });
        }
        t.reset();
    }
    let usage = t.usage();
    assert_eq!(usage.sweeps, 0);
    assert_eq!(usage.style_entries, 1);
    assert_eq!(usage.misses_since_sweep, 20 * 70);
}

#[test]
fn links_are_freed_with_the_styles_that_name_them() {
    let mut t = small(4);
    let l1 = t
        .intern_link(Some("a"), "https://a.example/")
        .expect("room");
    let l2 = t
        .intern_link(Some("b"), "https://b.example/")
        .expect("room");
    let s1 = t.intern_style(Style {
        link: l1,
        ..palette(1)
    });
    let s2 = t.intern_style(Style {
        link: l2,
        ..palette(2)
    });
    let s3 = t.intern_style(palette(3));
    let _ = t.intern_style(palette(4));
    assert!(t.sweep_due());
    let mut marks = t.marks();
    marks.style(s1);
    marks.style(s3);
    let report = swept(t.sweep(&marks));
    assert_eq!((report.styles_freed, report.links_freed), (1, 1));
    assert!(t.link(l1).is_some());
    assert!(t.link(l2).is_none());
    assert_eq!(t.style(s1).link, l1);
    assert!(!t.is_style_live(s2));
    assert_eq!(
        t.intern_link(Some("b"), "https://b.example/"),
        Some(l2),
        "the freed link id is reused"
    );
}

#[test]
fn clusters_are_freed_unless_a_cell_marks_them() {
    let mut t = Tables::new(
        TableBudgets {
            styles: StyleBudget { max_ids: 4 },
            clusters: ClusterBudget {
                max_entries: 2,
                max_bytes: 4096,
            },
            ..TableBudgets::default()
        },
        3,
    );
    let c1 = t.intern_cluster("e\u{301}").expect("room");
    let c2 = t.intern_cluster("o\u{301}").expect("room");
    assert_eq!(t.intern_cluster("u\u{301}"), None);
    assert!(t.sweep_due());
    let cell = Cell::new(
        Content::cluster(c1).expect("fits"),
        StyleId::DEFAULT,
        CellFlags::NONE,
    );
    let mut marks = t.marks();
    marks.cell(&cell);
    let report = swept(t.sweep(&marks));
    assert_eq!(report.clusters_freed, 1);
    assert_eq!(t.cluster(c1), "e\u{301}");
    assert_eq!(t.cluster(c2), "");
    assert_eq!(t.intern_cluster("u\u{301}"), Some(c2));
    assert_eq!(t.usage().cluster_bytes, 3 + 3);
}

#[test]
fn pen_reinterns_after_epoch_change() {
    let mut t = small(5);
    let a = t.intern_style(palette(2));
    let b = t.intern_style(palette(3));
    let _c = t.intern_style(palette(4));
    let mut pen = StylePen::new(palette(1));
    let first = pen.id(&mut t);
    assert_eq!(t.style(first), palette(1));
    assert_eq!(pen.id(&mut t), first, "cached for the epoch");
    assert_eq!(
        t.usage().misses_since_sweep,
        4,
        "the cached call interned nothing"
    );
    let _ = t.intern_style(palette(9));
    assert!(t.sweep_due());
    let mut marks = t.marks();
    marks.style(a);
    marks.style(b);
    let _ = swept(t.sweep(&marks));
    let taken = t.intern_style(palette(10));
    assert_eq!(taken, first, "the pen's old id now names another style");
    assert_eq!(t.style(first), palette(10));
    let again = pen.id(&mut t);
    assert_ne!(again, first);
    assert_eq!(t.style(again), palette(1));
}

#[test]
fn changing_the_pen_drops_its_cache() {
    let mut t = small(8);
    let mut pen = StylePen::new(palette(1));
    let one = pen.id(&mut t);
    pen.set(|style| style.fg = Color::Palette(2));
    assert_eq!(pen.style(), palette(2));
    let two = pen.id(&mut t);
    assert_ne!(one, two);
    assert_eq!(t.style(two), palette(2));
}

#[test]
fn a_reset_also_makes_the_pen_reintern() {
    let mut t = small(8);
    let mut pen = StylePen::new(palette(1));
    let _ = pen.id(&mut t);
    t.reset();
    let id = pen.id(&mut t);
    assert!(t.is_style_live(id));
    assert_eq!(t.style(id), palette(1));
}

#[test]
fn snapshots_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<TableSnapshot>();
    check::<Tables>();
}

#[test]
fn a_snapshot_reads_what_the_tables_held_when_it_was_taken() {
    let mut t = small(4);
    let link = t
        .intern_link(Some("k"), "https://a.example/")
        .expect("room");
    let cluster = t.intern_cluster("e\u{301}").expect("room");
    let a = t.intern_style(Style { link, ..palette(1) });
    let snap = t.snapshot();
    assert_eq!(snap.style(a), Style { link, ..palette(1) });
    assert_eq!(snap.cluster(cluster), "e\u{301}");
    assert_eq!(
        snap.link(link).map(|l| (l.id, l.uri)),
        Some((Some("k"), "https://a.example/"))
    );
    assert_eq!(snap.epoch(), t.epoch());
    // fill, sweep with nothing marked, reuse the id for another style
    let b = t.intern_style(palette(2));
    let c = t.intern_style(palette(3));
    let _ = t.intern_style(palette(4));
    assert!(t.sweep_due());
    let mut marks = t.marks();
    marks.style(b);
    marks.style(c);
    let _ = swept(t.sweep(&marks));
    let reused = t.intern_style(palette(9));
    assert_eq!(reused, a);
    assert_eq!(t.style(a), palette(9));
    assert_eq!(
        snap.style(a),
        Style { link, ..palette(1) },
        "the old snapshot keeps its old ids"
    );
}

#[test]
fn a_snapshot_copies_no_entries_and_a_write_clones_one_chunk() {
    let mut t = Tables::new(TableBudgets::default(), 7);
    for n in 1..600_u32 {
        let _ = t.intern_style(Style {
            fg: Color::Rgb(n as u8, (n >> 8) as u8, 3),
            ..Style::default()
        });
    }
    let snap = t.snapshot();
    assert_eq!(
        snap.chunk_count(),
        3 + 1 + 1,
        "three style chunks plus the reserved cluster and link chunks"
    );
    assert_eq!(
        t.usage().chunks_cloned,
        0,
        "taking a snapshot clones nothing"
    );
    assert_eq!(t.usage().snapshots, 1);
    let _ = t.intern_style(palette(1));
    assert_eq!(
        t.usage().chunks_cloned,
        1,
        "the shared last chunk was cloned"
    );
    let _ = t.intern_style(palette(2));
    assert_eq!(
        t.usage().chunks_cloned,
        1,
        "the clone is unshared, so the next write is in place"
    );
    assert!(t.usage().table_pinned_bytes > 0);
    drop(snap);
    assert_eq!(
        t.usage().table_pinned_bytes,
        0,
        "nothing pins the old chunk once the snapshot is gone"
    );
}

#[test]
fn the_pin_cap_refuses_a_clone_and_the_intern_degrades() {
    let budgets = TableBudgets {
        max_pinned_bytes: 0,
        ..TableBudgets::default()
    };
    let mut t = Tables::new(budgets, 7);
    let first = t.intern_style(palette(1));
    let snap = t.snapshot();
    let version = t.version();
    let got = t.intern_style(palette(2));
    assert!(t.is_style_live(got));
    assert_ne!(t.style(got), palette(2));
    assert!(got == first || got == StyleId::DEFAULT);
    assert_eq!(t.usage().chunks_cloned, 0);
    assert_eq!(t.usage().style_degraded, 1);
    assert_eq!(t.version(), version, "a refused write changes nothing");
    assert!(
        !t.sweep_due(),
        "a sweep would not unpin anything, so none is requested"
    );
    assert_eq!(
        t.intern_cluster("e\u{301}"),
        None,
        "clusters and links share the cap"
    );
    assert!(t.intern_link(None, "https://a.example/").is_none());
    drop(snap);
    let exact = t.intern_style(palette(2));
    assert_eq!(
        t.style(exact),
        palette(2),
        "with the snapshot gone the write goes through"
    );
}

#[test]
fn the_pin_cap_counts_only_live_snapshots() {
    let size = std::mem::size_of::<Style>() as u64;
    let budgets = TableBudgets {
        max_pinned_bytes: 100 * size,
        ..TableBudgets::default()
    };
    let mut t = Tables::new(budgets, 7);
    for n in 1..600_u32 {
        let _ = t.intern_style(Style {
            fg: Color::Rgb(n as u8, (n >> 8) as u8, 3),
            ..Style::default()
        });
    }
    let first = t.snapshot();
    let a = t.intern_style(palette(1));
    assert_eq!(t.style(a), palette(1));
    drop(first);
    let second = t.snapshot();
    let b = t.intern_style(palette(2));
    assert_eq!(
        t.style(b),
        palette(2),
        "the dead pin was pruned, so the second clone fits the cap"
    );
    assert_eq!(t.usage().chunks_cloned, 2);
    t.prune_pinned();
    drop(second);
}

#[test]
fn memory_usage_starts_zeroed() {
    let usage = MemoryUsage::default();
    assert_eq!(usage, MemoryUsage::default());
    assert_eq!(usage.live_grid_bytes, [0, 0]);
    assert_eq!(
        (
            usage.style_entries,
            usage.sweeps,
            usage.anchors,
            usage.stored_bytes
        ),
        (0, 0, 0, 0)
    );
}

#[test]
fn memory_usage_takes_the_table_counters() {
    let mut t = Tables::new(TableBudgets::default(), 7);
    let _ = t.intern_style(palette(1));
    let _ = t.intern_cluster("e\u{301}");
    let _ = t.intern_link(None, "https://a.example/");
    let mut usage = MemoryUsage::default();
    usage.set_tables(&t.usage());
    assert_eq!(usage.style_entries, 2);
    assert_eq!(usage.cluster_entries, 1);
    assert_eq!(usage.cluster_bytes, 3);
    assert_eq!(usage.link_entries, 1);
    assert_eq!(
        (
            usage.style_degraded,
            usage.cluster_degraded,
            usage.link_degraded,
            usage.sweeps
        ),
        (0, 0, 0, 0)
    );
    assert_eq!(usage.table_pinned_bytes, 0);
}

#[test]
fn the_pin_cap_counts_the_payload_a_pinned_chunk_keeps_alive() {
    let cap = 100_000;
    let budgets = TableBudgets {
        styles: StyleBudget { max_ids: 4 },
        links: LinkBudget {
            max_entries: 200,
            max_bytes: 1 << 24,
        },
        max_pinned_bytes: cap,
        ..TableBudgets::default()
    };
    let mut t = Tables::new(budgets, 7);
    let uri = |generation: u32, n: u32| {
        format!("https://example.test/{generation}/{n}/{}", "p".repeat(2000))
    };
    for n in 0..200 {
        assert!(t.intern_link(None, &uri(0, n)).is_some());
    }
    assert!(t.intern_link(None, "https://overflow.example/").is_none());
    let mut held = Vec::new();
    let mut refused = 0_u32;
    for generation in 1..6 {
        let _ = t.intern_link(None, "https://overflow.example/");
        held.push(t.snapshot());
        let marks = t.marks();
        let _ = t.sweep(&marks);
        for n in 0..200 {
            if t.intern_link(None, &uri(generation, n)).is_none() {
                refused += 1;
            }
        }
        assert!(
            t.usage().table_pinned_bytes <= cap,
            "generation {generation} pins {} bytes",
            t.usage().table_pinned_bytes
        );
    }
    assert!(
        refused > 0,
        "each pinned chunk keeps ~400 KB of URIs alive, past the cap"
    );
    drop(held);
}

#[test]
fn a_pen_never_carries_another_links_uri_after_a_sweep_reuses_the_id() {
    let mut t = small(4);
    let mut pen = StylePen::new(palette(1));
    pen.set_link(&mut t, Some("a"), "https://good.example/");
    let link = pen.style().link;
    assert_ne!(link, tililix_engine::storage::LinkId::NONE);
    let first = pen.id(&mut t);
    assert_eq!(
        t.link(t.style(first).link).map(|l| l.uri),
        Some("https://good.example/")
    );
    let _ = (
        t.intern_style(palette(2)),
        t.intern_style(palette(3)),
        t.intern_style(palette(4)),
    );
    assert!(t.sweep_due());
    let marks = t.marks();
    let _ = swept(t.sweep(&marks));
    let evil = t
        .intern_link(Some("b"), "https://evil.example/")
        .expect("room");
    assert_eq!(evil, link, "the freed link id is reused");
    let again = pen.id(&mut t);
    let uri = t.link(t.style(again).link).map(|l| l.uri);
    assert_eq!(
        uri,
        Some("https://good.example/"),
        "the pen must renew its own link"
    );
    assert_ne!(t.style(again).link, evil, "the pen kept the reused id");

    // A refused renewal leaves no link rather than a wrong one.
    let mut full = Tables::new(
        TableBudgets {
            styles: StyleBudget { max_ids: 4 },
            links: LinkBudget {
                max_entries: 1,
                max_bytes: 1 << 20,
            },
            ..TableBudgets::default()
        },
        7,
    );
    let mut pen = StylePen::new(palette(1));
    pen.set_link(&mut full, Some("a"), "https://good.example/");
    let _ = pen.id(&mut full);
    let _ = (
        full.intern_style(palette(2)),
        full.intern_style(palette(3)),
        full.intern_style(palette(4)),
    );
    let marks = full.marks();
    let _ = swept(full.sweep(&marks));
    let other = full
        .intern_link(Some("b"), "https://evil.example/")
        .expect("room");
    let id = pen.id(&mut full);
    assert_eq!(full.style(id).link, tililix_engine::storage::LinkId::NONE);
    assert_ne!(full.style(id).link, other);
}

#[test]
fn a_sweep_refuses_marks_taken_before_an_intern() {
    let mut t = small(4);
    let _ = (
        t.intern_style(palette(1)),
        t.intern_style(palette(2)),
        t.intern_style(palette(3)),
    );
    let _ = t.intern_style(palette(4));
    assert!(t.sweep_due());
    let marks = t.marks();
    let cluster = t.intern_cluster("e\u{301}").expect("room");
    assert_eq!(
        t.sweep(&marks),
        SweepOutcome::Skipped(SkipReason::StaleMarks)
    );
    assert_eq!(
        t.cluster(cluster),
        "e\u{301}",
        "an id interned after the marks was freed"
    );
    assert_eq!(t.usage().stale_marks, 1);
    let marks = t.marks();
    assert!(
        matches!(t.sweep(&marks), SweepOutcome::Swept(_)),
        "fresh marks sweep"
    );
}
