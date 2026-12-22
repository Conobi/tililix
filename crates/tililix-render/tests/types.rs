//! Renderer shared types, cell-metric helpers and the thread CPU clock.

mod font_common;

use std::hint::black_box;

use tililix_render::clock::thread_cpu_time;

/// CPU time advances while this thread computes; nothing here reads a wall clock.
#[test]
fn thread_cpu_time_advances_under_a_spin() {
    let before = thread_cpu_time();
    let mut acc = 0u64;
    for i in 0..20_000_000u64 {
        acc = black_box(acc.wrapping_mul(31).wrapping_add(i));
    }
    black_box(acc);
    let after = thread_cpu_time();
    assert!(after > before, "{before:?} -> {after:?}");
}

mod font_types {
    use pango::prelude::*;
    use tililix_render::types::{
        FaceStyle, FeatureSetId, FontId, FontRenderOptions, FontSpec, FontStyle, HintStyle,
    };

    use super::font_common;

    #[test]
    fn styles_from_cell_attributes() {
        assert_eq!(FontStyle::from_attrs(false, false), FontStyle::Regular);
        assert_eq!(FontStyle::from_attrs(true, false), FontStyle::Bold);
        assert_eq!(FontStyle::from_attrs(false, true), FontStyle::Italic);
        assert_eq!(FontStyle::from_attrs(true, true), FontStyle::BoldItalic);
    }

    #[test]
    fn reserved_ids() {
        assert_eq!(FontId::SPRITE, FontId(u16::MAX));
        assert_eq!(FeatureSetId::DEFAULT, FeatureSetId(0));
    }

    #[test]
    fn font_spec_converts_points_to_device_px() {
        let spec = FontSpec::new("Fira Code", 12.0, 96.0, 1.5, FontRenderOptions::default());
        assert_eq!(spec.family, "Fira Code");
        assert_eq!(spec.size_px, 24.0);
        assert_eq!(spec.scale, 1.5);
        assert_eq!(
            spec.styles,
            [
                FaceStyle {
                    weight: 400,
                    italic: false
                },
                FaceStyle {
                    weight: 700,
                    italic: false
                },
                FaceStyle {
                    weight: 400,
                    italic: true
                },
                FaceStyle {
                    weight: 700,
                    italic: true
                },
            ]
        );
        assert_eq!(spec.styles[FontStyle::Bold as usize].weight, 700);
    }

    /// Size clamps to 1..=512 px; a non-finite size is 1 px; a bad scale is 1.
    #[test]
    fn font_spec_keeps_sizes_sane() {
        let px = |points: f64, dpi: f64, scale: f64| {
            FontSpec::new(
                "Fira Code",
                points,
                dpi,
                scale,
                FontRenderOptions::default(),
            )
        };
        assert_eq!(px(0.1, 96.0, 1.0).size_px, 1.0);
        assert_eq!(px(1000.0, 96.0, 1.0).size_px, 512.0);
        assert_eq!(px(f64::NAN, 96.0, 1.0).size_px, 1.0);
        assert_eq!(px(12.0, f64::INFINITY, 1.0).size_px, 1.0);
        assert_eq!(px(12.0, 0.0, 1.0).size_px, 1.0);
        let bad_scale = px(12.0, 96.0, f64::NAN);
        assert_eq!((bad_scale.scale, bad_scale.size_px), (1.0, 16.0));
        assert_eq!(px(12.0, 96.0, -2.0).scale, 1.0);
    }

    #[test]
    fn render_options_read_the_context_hint_style() {
        font_common::init();
        let ctx = font_common::context(1.0);
        assert_eq!(
            FontRenderOptions::from_context(&ctx).hint_style,
            HintStyle::Slight
        );
        let bare = pangocairo::FontMap::new().create_context();
        assert_eq!(
            FontRenderOptions::from_context(&bare),
            FontRenderOptions::default()
        );
    }
}

mod metrics {
    use tililix_render::types::CellMetrics;

    fn cell() -> CellMetrics {
        CellMetrics {
            width: 10,
            height: 20,
            baseline: 16,
            underline_position: 18,
            underline_thickness: 1,
            strikethrough_position: 10,
            strikethrough_thickness: 1,
        }
    }

    #[test]
    fn logical_size_divides_by_the_scale() {
        assert_eq!(cell().logical(2.0), (5.0, 10.0));
        assert_eq!(cell().logical(1.25), (8.0, 16.0));
    }

    #[test]
    fn grid_size_leaves_out_the_top_inset() {
        assert_eq!(cell().grid_size((800, 600), 0), (30, 80));
        assert_eq!(cell().grid_size((800, 600), 34), (28, 80));
    }

    #[test]
    fn min_size_px_adds_the_inset_to_the_rows_only() {
        assert_eq!(cell().min_size_px(16, 8, 0), (160, 160));
        assert_eq!(cell().min_size_px(16, 8, 34), (160, 194));
    }

    /// The inverse property, over many cells and insets: the size is exactly
    /// the floor, and one device px less on either axis gives fewer.
    #[test]
    fn min_size_px_is_the_smallest_size_holding_the_grid() {
        for width in 1..=24u32 {
            for height in 1..=40u32 {
                for inset in [0u32, 1, 34, 43] {
                    for (cols, rows) in [(1usize, 1usize), (16, 8), (80, 30)] {
                        let m = CellMetrics {
                            width,
                            height,
                            ..cell()
                        };
                        let (w, h) = m.min_size_px(cols, rows, inset);
                        assert_eq!(m.grid_size((w, h), inset), (rows, cols), "{m:?}");
                        if cols > 1 {
                            assert_eq!(m.grid_size((w - 1, h), inset).1, cols - 1);
                        }
                        if rows > 1 {
                            assert_eq!(m.grid_size((w, h - 1), inset).0, rows - 1);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn min_size_px_treats_zero_cells_and_zero_counts_as_one() {
        let zero = CellMetrics {
            width: 0,
            height: 0,
            ..cell()
        };
        assert_eq!(zero.min_size_px(16, 8, 0), (16, 8));
        assert_eq!(cell().min_size_px(0, 0, 0), (10, 20));
    }

    #[test]
    fn min_size_px_saturates() {
        let huge = CellMetrics {
            width: u32::MAX,
            height: u32::MAX,
            ..cell()
        };
        assert_eq!(huge.min_size_px(16, 8, u32::MAX), (u32::MAX, u32::MAX));
    }

    #[test]
    fn grid_size_is_at_least_one_by_one() {
        assert_eq!(cell().grid_size((5, 5), 0), (1, 1));
        assert_eq!(cell().grid_size((800, 30), 34), (1, 80));
        let zero = CellMetrics {
            width: 0,
            height: 0,
            ..cell()
        };
        assert_eq!(zero.grid_size((800, 600), 0), (600, 800));
    }
}

mod frame_types {
    use tililix_render::compat::testing::Term;
    use tililix_render::compat::{SearchRun, Snapshot};
    use tililix_render::types::{
        AtlasFormat, CellMetrics, CursorStyle, FeatureSetId, FenceHandle, FrameKey, FrameParams,
        FrameStats, GridId, SearchColors, SrgbAlpha, UnfocusedEffects,
    };

    fn metrics() -> CellMetrics {
        CellMetrics {
            width: 10,
            height: 20,
            baseline: 16,
            underline_position: 18,
            underline_thickness: 1,
            strikethrough_position: 10,
            strikethrough_thickness: 1,
        }
    }

    fn params() -> FrameParams {
        FrameParams {
            size_px: (800, 600),
            scale: 1.0,
            top_inset_px: 0,
            focused: true,
            cursor_visible: true,
            cursor_style: CursorStyle::Block,
            selection_color: SrgbAlpha {
                rgb: [53, 132, 228],
                alpha: 0.5,
            },
            hovered_url: Vec::new(),
            unfocused: UnfocusedEffects::default(),
            background: SrgbAlpha {
                rgb: [30, 30, 46],
                alpha: 0.92,
            },
            ligatures: true,
            feature_set: FeatureSetId::DEFAULT,
            preedit: None,
            search_colors: SearchColors::default(),
            shader: None,
        }
    }

    #[test]
    fn atlas_formats_have_their_pixel_size() {
        assert_eq!(AtlasFormat::R8.bytes_per_pixel(), 1);
        assert_eq!(AtlasFormat::Rgba8.bytes_per_pixel(), 4);
    }

    #[test]
    fn fence_handles_keep_their_raw_value() {
        assert_eq!(FenceHandle::from_raw(0xdead_beef).raw(), 0xdead_beef);
    }

    #[test]
    fn unavailable_font_services_say_so() {
        let err = tililix_render::types::FontError::Unavailable("font registry");
        assert_eq!(err.to_string(), "font registry is not available");
    }

    #[test]
    fn frame_stats_add_sums_every_counter() {
        let a = FrameStats {
            frames_built: 1,
            draw_calls: 5,
            rows_in_frame: 50,
            rows_rebuilt: 2,
            upload_atlas_bytes: 10,
            upload_instance_bytes: 20,
            upload_image_bytes: 30,
            texture_allocations: 1,
            texture_bytes_allocated: 40,
            texture_bytes_resident: 50,
            image_texture_bytes: 60,
            image_syncs_skipped: 4,
            atlas_growths: 1,
            atlas_resets: 3,
            glyphs_rasterized: 7,
            shape_hits: 8,
            shape_misses: 9,
            shader_passes: 3,
            grid_upload_bytes: 70,
            gpu_time_ns: None,
        };
        let b = FrameStats {
            gpu_time_ns: Some(100),
            ..a
        };
        let mut sum = a;
        sum.add(&b);
        assert_eq!(
            sum,
            FrameStats {
                frames_built: 2,
                draw_calls: 10,
                rows_in_frame: 100,
                rows_rebuilt: 4,
                upload_atlas_bytes: 20,
                upload_instance_bytes: 40,
                upload_image_bytes: 60,
                texture_allocations: 2,
                texture_bytes_allocated: 80,
                texture_bytes_resident: 100,
                image_texture_bytes: 120,
                image_syncs_skipped: 8,
                atlas_growths: 2,
                atlas_resets: 6,
                glyphs_rasterized: 14,
                shape_hits: 16,
                shape_misses: 18,
                shader_passes: 6,
                grid_upload_bytes: 140,
                gpu_time_ns: Some(100),
            }
        );
        sum.add(&b);
        assert_eq!(sum.gpu_time_ns, Some(200));
        let mut full = FrameStats {
            upload_atlas_bytes: u64::MAX,
            ..FrameStats::default()
        };
        full.add(&a);
        assert_eq!(full.upload_atlas_bytes, u64::MAX, "saturates");
    }

    #[test]
    fn key_hash_changes_with_every_field() {
        let base = params();
        assert_eq!(base.key_hash(), base.clone().key_hash());
        let variants = [
            FrameParams {
                size_px: (801, 600),
                ..base.clone()
            },
            FrameParams {
                scale: 1.25,
                ..base.clone()
            },
            FrameParams {
                top_inset_px: 34,
                ..base.clone()
            },
            FrameParams {
                focused: false,
                ..base.clone()
            },
            FrameParams {
                cursor_visible: false,
                ..base.clone()
            },
            FrameParams {
                cursor_style: CursorStyle::Hollow,
                ..base.clone()
            },
            FrameParams {
                selection_color: SrgbAlpha {
                    rgb: [53, 132, 228],
                    alpha: 0.4,
                },
                ..base.clone()
            },
            FrameParams {
                hovered_url: vec![(0, 1, 5)],
                ..base.clone()
            },
            FrameParams {
                unfocused: UnfocusedEffects {
                    transparency: 0.3,
                    desaturation: 0.0,
                },
                ..base.clone()
            },
            FrameParams {
                unfocused: UnfocusedEffects {
                    transparency: 0.0,
                    desaturation: 0.3,
                },
                ..base.clone()
            },
            FrameParams {
                background: SrgbAlpha {
                    rgb: [30, 30, 47],
                    alpha: 0.92,
                },
                ..base.clone()
            },
            FrameParams {
                background: SrgbAlpha {
                    rgb: [30, 30, 46],
                    alpha: 1.0,
                },
                ..base.clone()
            },
            FrameParams {
                ligatures: false,
                ..base.clone()
            },
            FrameParams {
                feature_set: FeatureSetId(1),
                ..base.clone()
            },
        ];
        for variant in &variants {
            assert_ne!(variant.key_hash(), base.key_hash(), "{variant:?}");
        }
    }

    /// Generation, selection (which does not bump the generation), params, atlas epoch,
    /// grid and metrics each change the key.
    #[test]
    fn frame_key_tracks_every_input() {
        let mut term = Term::new(4, 10, (8, 16), [255; 3], [0; 3]);
        let mut snap = Snapshot::new();
        term.refresh(&mut snap, b"hello");
        let p = params();
        let key = |snap: &Snapshot| FrameKey::new(snap, &p, 0, GridId(1), metrics());

        let first = key(&snap);
        assert_eq!(first, key(&snap));
        assert_eq!(
            (first.generation, first.params),
            (snap.generation(), p.key_hash())
        );

        snap.set_selection(Some(((0, 0), (0, 2))));
        let selected = key(&snap);
        assert_eq!(selected.generation, first.generation);
        assert_eq!(selected.selection, Some(((0, 0), (0, 2))));
        assert_ne!(selected, first);

        term.refresh(&mut snap, b"!");
        let now = key(&snap);
        assert!(now.generation > first.generation);

        assert_ne!(FrameKey::new(&snap, &p, 1, GridId(1), metrics()), now);
        assert_ne!(FrameKey::new(&snap, &p, 0, GridId(2), metrics()), now);
        let wider = CellMetrics {
            width: 11,
            ..metrics()
        };
        assert_ne!(FrameKey::new(&snap, &p, 0, GridId(1), wider), now);
        let unfocused = FrameParams {
            focused: false,
            ..p.clone()
        };
        assert_ne!(
            FrameKey::new(&snap, &unfocused, 0, GridId(1), metrics()),
            now
        );
    }

    /// A scroll that changes no row still changes the key: the scrollbar and the shaders read it.
    #[test]
    fn a_viewport_only_change_renders_again() {
        let mut term = Term::new(4, 10, (8, 16), [255; 3], [0; 3]);
        let mut snap = Snapshot::new();
        let lines: String = (0..40).map(|i| format!("line {i}\r\n")).collect();
        term.refresh(&mut snap, lines.as_bytes());
        let p = params();
        let key = |snap: &Snapshot| FrameKey::new(snap, &p, 0, GridId(1), metrics());
        let before = key(&snap);
        assert_eq!(
            before.scroll,
            (snap.viewport().offset, snap.viewport().total)
        );
        term.scroll_viewport_delta(-1);
        term.capture(&mut snap);
        assert_ne!(key(&snap).scroll, before.scroll);
        assert_ne!(key(&snap), before);
    }

    /// Every search colour moves the params hash.
    #[test]
    fn frame_params_hash_includes_search_colours() {
        let base = params();
        let c = SearchColors::default();
        let variants = [
            SearchColors {
                match_bg: [0xFF, 0xE0, 0x83],
                ..c
            },
            SearchColors {
                match_fg: [1, 0, 0],
                ..c
            },
            SearchColors {
                selected_bg: [0xF2, 0xA5, 0x7F],
                ..c
            },
            SearchColors {
                selected_fg: [0, 1, 0],
                ..c
            },
        ];
        for search_colors in variants {
            let p = FrameParams {
                search_colors,
                ..base.clone()
            };
            assert_ne!(p.key_hash(), base.key_hash(), "{search_colors:?}");
        }
    }

    #[test]
    fn search_colours_default_to_ghosttys() {
        assert_eq!(
            SearchColors::default(),
            SearchColors {
                match_bg: [0xFF, 0xE0, 0x82],
                match_fg: [0x00, 0x00, 0x00],
                selected_bg: [0xF2, 0xA5, 0x7E],
                selected_fg: [0x00, 0x00, 0x00],
            }
        );
    }

    /// Highlights do not bump the generation, so the key reads them itself; a stale basis
    /// draws nothing and keys as no highlight.
    #[test]
    fn frame_key_changes_with_highlights() {
        let mut term = Term::new(4, 12, (8, 16), [255; 3], [0; 3]);
        term.feed(b"foo bar foo");
        let mut snap = term.snapshot();
        let p = params();
        let key = |snap: &Snapshot| FrameKey::new(snap, &p, 0, GridId(1), metrics());
        let none = key(&snap);
        let run = |first, last, selected| SearchRun {
            row: 0,
            first,
            last,
            selected,
        };
        snap.set_search_runs_for_test(vec![run(0, 2, false), run(8, 10, false)]);
        let two = key(&snap);
        assert_eq!(two.generation, none.generation);
        assert_ne!(two.search, none.search);
        assert_ne!(two, none);
        snap.set_search_runs_for_test(vec![run(0, 2, false), run(8, 10, true)]);
        assert_ne!(key(&snap), two, "selecting a match");
        snap.set_search_runs_for_test(Vec::new());
        assert_eq!(key(&snap), none, "no cells draw nothing");
    }
}
