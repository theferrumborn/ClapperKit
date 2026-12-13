use super::*;
use crate::RendererInputs;
use rve_scene::{EvaluatedGlyphBlob, GlyphFieldSource};
use serde_json::json;

fn field() -> GlyphField {
    GlyphField {
        glyph: GlyphFieldSource {
            text: "BO".into(),
            font: "body".into(),
            size: 48.,
            max_width: 256.,
            alpha_threshold: 128,
            texel_size: 1.,
            distance_range: 16.,
        },
        blobs: Vec::new(),
        operation: GlyphFieldOperation::Union,
        smoothness: 4.,
        soft_edge: 2.,
    }
}

fn layout(field: &GlyphField) -> TextLayoutSnapshot {
    let scene: rve_scene::Scene = serde_json::from_value(json!({
        "schema_version":14,"name":"glyph field numeric source","width":96,"height":96,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"background":[0,0,0,0],
        "fonts":[{"id":"body","family":"Noto Sans","path":"body.ttf"}],"layers":[]
    }))
    .unwrap();
    let mut inputs = RendererInputs::default();
    inputs.font_bytes.insert(
        "body".into(),
        Arc::from(&include_bytes!("../../../../assets/fonts/NotoSans-Regular.ttf")[..]),
    );
    let (fonts, mut system) = crate::load_font_system(&scene, &inputs).unwrap();
    let key = crate::text_plan::glyph_text_key(&field.glyph, &fonts, [0; 32]).unwrap();
    crate::text_layout::shape_snapshot(&mut system, "glyph fixture", &key).unwrap()
}

fn identity() -> Affine {
    Affine {
        a: 1.,
        b: 0.,
        c: 0.,
        d: 1.,
        x: 0.,
        y: 0.,
    }
}

fn budget<'a>(fields: &'a HashSet<usize>, grids: &'a HashSet<usize>) -> GlyphFieldBudget<'a> {
    GlyphFieldBudget {
        remaining: 128 * 1024 * 1024,
        retained_fields: fields,
        retained_grids: grids,
        remaining_native_samples: MAX_NATIVE_SAMPLE_VISITS,
        remaining_glyph_visits: MAX_GLYPH_PIXEL_VISITS,
        remaining_model_work: MAX_MODEL_WORK,
    }
}

fn numeric_grid(field: &GlyphField, layout: &TextLayoutSnapshot) -> GlyphDistanceGrid {
    let plan = GridPlan::new(field, layout).unwrap();
    build_grid(field, layout, &plan, &mut edt::EdtScratch::new()).unwrap()
}

fn tiny_bitmap(layout: &mut TextLayoutSnapshot, index: usize, alpha: f32, x: f64, y: f64) {
    let bitmap = layout.glyphs[index].bitmap.as_mut().unwrap();
    bitmap.x = x;
    bitmap.y = y;
    bitmap.width = 1;
    bitmap.height = 1;
    bitmap.pixels = vec![[alpha; 4]];
}

#[test]
fn native_mask_bilinear_weights_and_once_completed_a8_threshold_have_independent_values() {
    let mut field = field();
    field.glyph.alpha_threshold = 96;
    let mut snapshot = layout(&field);
    tiny_bitmap(&mut snapshot, 0, 1., 0.25, 0.5);
    snapshot.glyphs[1].bitmap = None;
    let grid = numeric_grid(&field, &snapshot);
    assert!(!grid.empty);
    // At native center(.5,.5), independent bilinear weight=.75*.5=.375; round(255*.375)=96.
    let x = (-grid.origin[0] + 0.5) as usize;
    let y = (-grid.origin[1] + 0.5) as usize;
    assert!(grid.values[y * grid.size[0] as usize + x] < 0.);
    field.glyph.alpha_threshold = 97;
    let empty = numeric_grid(&field, &snapshot);
    assert!(empty.empty);
    assert_eq!(empty.values, vec![16.]);
    assert_eq!(empty.size, [1, 1]);
    assert!(empty.native_samples > 1);
}

#[test]
fn overlapping_glyphs_source_over_before_threshold_instead_of_max_add_or_individual_rounding() {
    let mut field = field();
    field.glyph.alpha_threshold = 160;
    let mut snapshot = layout(&field);
    tiny_bitmap(&mut snapshot, 0, 0.4, 0., 0.);
    tiny_bitmap(&mut snapshot, 1, 0.4, 0., 0.);
    let combined = numeric_grid(&field, &snapshot);
    // .4+.4*(1-.4)=.64 -> A8=163, whereas max/individual threshold would erase both.
    assert!(!combined.empty);
    let x = (-combined.origin[0] + 0.5) as usize;
    let y = (-combined.origin[1] + 0.5) as usize;
    assert!(combined.values[y * combined.size[0] as usize + x] < 0.);
    field.glyph.alpha_threshold = 164;
    assert!(numeric_grid(&field, &snapshot).empty);
    field.glyph.alpha_threshold = 255;
    assert!(numeric_grid(&field, &snapshot).empty);
}

#[test]
fn pinned_real_bo_has_three_enclosed_counters_and_exact_positive_padding() {
    let field = field();
    let snapshot = layout(&field);
    let grid = numeric_grid(&field, &snapshot);
    let (width, height) = (grid.size[0] as usize, grid.size[1] as usize);
    assert!(!grid.empty);
    for x in 0..width {
        assert_eq!(grid.values[x], 16.);
        assert_eq!(grid.values[(height - 1) * width + x], 16.);
    }
    for y in 0..height {
        assert_eq!(grid.values[y * width], 16.);
        assert_eq!(grid.values[y * width + width - 1], 16.);
    }
    let mut visited = vec![false; grid.values.len()];
    let mut queue = VecDeque::new();
    let mut holes = 0;
    for start in 0..grid.values.len() {
        if visited[start] || grid.values[start] <= 0. {
            continue;
        }
        let mut exterior = false;
        visited[start] = true;
        queue.push_back(start);
        while let Some(index) = queue.pop_front() {
            let (x, y) = (index % width, index / width);
            exterior |= x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            for next in [
                x.checked_sub(1).map(|x| y * width + x),
                (x + 1 < width).then_some(y * width + x + 1),
                y.checked_sub(1).map(|y| y * width + x),
                (y + 1 < height).then_some((y + 1) * width + x),
            ]
            .into_iter()
            .flatten()
            {
                if !visited[next] && grid.values[next] > 0. {
                    visited[next] = true;
                    queue.push_back(next);
                }
            }
        }
        holes += usize::from(!exterior);
    }
    assert_eq!(holes, 3, "Noto Sans B has two counters and O has one");
    assert_eq!(sample_grid(&grid, [-1., 0.]), 16.);
    assert_eq!(sample_grid(&grid, [grid.size[0] as f32, 0.]), 16.);
}

#[test]
fn whitespace_and_actual_turkish_combining_multiline_sources_keep_bounded_native_geometry() {
    let mut field = field();
    field.glyph.text = " \n\t ".into();
    let whitespace = numeric_grid(&field, &layout(&field));
    assert!(whitespace.empty);
    assert_eq!(whitespace.values, [16.]);
    field.glyph.text = "İş\nA\u{301}".into();
    field.glyph.texel_size = 0.5;
    let grid = numeric_grid(&field, &layout(&field));
    assert!(!grid.empty);
    assert!(grid.values.iter().any(|value| *value < 0.));
    assert!(grid.native_samples <= MAX_NATIVE_SAMPLES);
    assert!(grid.glyph_visits > 0);
    // The pinned shaper composes A plus acute into one visible glyph, beside İ and ş.
    assert_eq!(grid.glyph_count, 3);
}

#[test]
fn source_preflight_rejects_oversized_ink_before_canvas_allocations_and_missing_fonts_before_cache()
{
    let field = field();
    let mut snapshot = layout(&field);
    snapshot.glyphs[0].bitmap.as_mut().unwrap().width = 2048;
    assert!(matches!(
        admit_source(&field, &snapshot),
        Err(RenderError::ResourceLimit(_))
    ));
    assert!(matches!(
        crate::text_plan::glyph_text_key(&field.glyph, &Default::default(), [0; 32]),
        Err(RenderError::MissingFont(_))
    ));
    let valid = layout(&field);
    let plan = GridPlan::new(&field, &valid).unwrap();
    let empty = HashSet::new();
    let mut cache = GlyphFieldCache::default();
    let mut short = budget(&empty, &empty);
    short.remaining = plan.construction_bytes - 1;
    assert!(
        cache
            .get(
                &field,
                &field.evaluate(0, "field").unwrap(),
                &valid,
                identity(),
                [64, 48],
                short
            )
            .is_err()
    );
    assert!(
        cache.is_empty(),
        "failed preflight must precede control/canvas/EDT allocation"
    );
}

#[test]
fn effective_held_samples_ignore_future_tracks_and_zero_blob_operation_smoothing() {
    let mut field = field();
    let snapshot = layout(&field);
    let empty = HashSet::new();
    let mut cache = GlyphFieldCache::default();
    let first = cache
        .get(
            &field,
            &field.evaluate(0, "field").unwrap(),
            &snapshot,
            identity(),
            [64, 48],
            budget(&empty, &empty),
        )
        .unwrap();
    field.operation = GlyphFieldOperation::Intersection;
    field.smoothness = 8.;
    let second = cache
        .get(
            &field,
            &field.evaluate(0, "field").unwrap(),
            &snapshot,
            identity(),
            [64, 48],
            budget(&empty, &empty),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    field.blobs = serde_json::from_value(json!([{"center":[30.25,32.5],"radius":7.,"animations":[
        {"property":"x","keyframes":[{"frame":0,"value":30.25},{"frame":9,"value":40.}]}]}]))
    .unwrap();
    let third = cache
        .get(
            &field,
            &field.evaluate(0, "field").unwrap(),
            &snapshot,
            identity(),
            [64, 48],
            budget(&empty, &empty),
        )
        .unwrap();
    field.blobs[0].animations[0].keyframes[1].value = 80.;
    let fourth = cache
        .get(
            &field,
            &field.evaluate(0, "field").unwrap(),
            &snapshot,
            identity(),
            [64, 48],
            budget(&empty, &empty),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&third, &fourth));
    assert_ne!(first.digest(), third.digest());
}

#[test]
fn exact_prepared_byte_and_per_visit_work_boundaries_preserve_shared_arc_ownership() {
    let field = field();
    let snapshot = layout(&field);
    let evaluated = field.evaluate(0, "field").unwrap();
    let empty = HashSet::new();
    let mut cache = GlyphFieldCache::default();
    let prepared = cache
        .get(
            &field,
            &evaluated,
            &snapshot,
            identity(),
            [64, 48],
            budget(&empty, &empty),
        )
        .unwrap();
    let exact = prepared.capacity_bytes() + prepared.grid.capacity_bytes();
    let mut short = budget(&empty, &empty);
    short.remaining = exact - 1;
    assert!(
        cache
            .get(&field, &evaluated, &snapshot, identity(), [64, 48], short)
            .is_err()
    );
    let mut enough = budget(&empty, &empty);
    enough.remaining = exact;
    let restored = cache
        .get(&field, &evaluated, &snapshot, identity(), [64, 48], enough)
        .unwrap();
    assert_eq!(restored.digest(), prepared.digest());
    let retained_fields = HashSet::from([Arc::as_ptr(&restored) as usize]);
    let retained_grids = HashSet::from([Arc::as_ptr(&restored.grid) as usize]);
    let mut shared = budget(&retained_fields, &retained_grids);
    shared.remaining = 0;
    assert!(Arc::ptr_eq(
        &restored,
        &cache
            .get(&field, &evaluated, &snapshot, identity(), [64, 48], shared)
            .unwrap()
    ));
    for kind in 0..3 {
        let mut short = budget(&empty, &empty);
        match kind {
            0 => short.remaining_native_samples = restored.grid.native_samples as u64 - 1,
            1 => short.remaining_glyph_visits = restored.grid.glyph_visits as u64 - 1,
            _ => short.remaining_model_work = restored.prepare_work + restored.raster_work - 1,
        }
        assert!(
            cache
                .get(&field, &evaluated, &snapshot, identity(), [64, 48], short)
                .is_err()
        );
    }
}

#[test]
fn cache_entry_count_eviction_and_sticky_scratch_are_bounded_independent_of_frame_history() {
    let mut field = field();
    let snapshot = layout(&field);
    let empty = HashSet::new();
    let mut cache = GlyphFieldCache::default();
    for threshold in 1..=65 {
        field.glyph.alpha_threshold = threshold;
        cache
            .get(
                &field,
                &field.evaluate(0, "field").unwrap(),
                &snapshot,
                identity(),
                [64, 48],
                budget(&empty, &empty),
            )
            .unwrap();
        assert!(cache.entries.len() <= MAX_CACHE_ENTRIES);
        assert!(cache.capacity_bytes() <= MAX_CACHE_BYTES);
    }
    assert_eq!(cache.entries.len(), 64);
    cache.entries.clear();
    assert!(!cache.is_empty());
    assert!(cache.scratch.capacity_bytes() <= LINE_SCRATCH_RESERVE);
}

#[test]
fn common_rebasing_preserves_large_layout_origins_and_fractional_reflected_nonuniform_placement() {
    let mut field = field();
    field.glyph.texel_size = 0.5;
    let mut snapshot = layout(&field);
    tiny_bitmap(&mut snapshot, 0, 1., -3.25, 20_000_000.25);
    snapshot.glyphs[1].bitmap = None;
    let grid = numeric_grid(&field, &snapshot);
    let affine = Affine {
        a: -1.5,
        b: 0.,
        c: 0.,
        d: 0.75,
        x: 25.,
        y: 12. - 20_000_000.25 * 0.5 * 0.75,
    };
    let evaluated = EvaluatedGlyphField {
        blobs: vec![EvaluatedGlyphBlob {
            center: [-1.625, 10_000_000.125],
            radius: 3.5,
        }],
        operation: GlyphFieldOperation::Union,
        smoothness: 2.,
        soft_edge: 1.,
    };
    let canonical = Canonical::new(&grid, &evaluated, affine, [80, 72]).unwrap();
    for [x, y] in [[0.25, 0.75], [79.75, 71.25], [31.25, 15.75]] {
        let actual = map(canonical.device_to_grid, x as f32, y as f32);
        let local = affine.inverse_point(x, y);
        let expected = [
            (local.0 - grid.origin[0]) / 0.5,
            (local.1 - grid.origin[1]) / 0.5,
        ];
        for axis in 0..2 {
            assert!((f64::from(actual[axis]) - expected[axis]).abs() <= 1. / 16.);
        }
    }
    assert!(
        canonical.blobs[0]
            .center
            .iter()
            .all(|value| value.abs() < 100.)
    );
}

#[test]
fn collapsed_subnormal_and_cancelling_huge_circle_geometry_has_a_typed_shared_error() {
    let field = field();
    let grid = numeric_grid(&field, &layout(&field));
    let mut evaluated = field.evaluate(0, "field").unwrap();
    evaluated.blobs = vec![EvaluatedGlyphBlob {
        center: [10_000_000., 0.],
        radius: 10_000_000.,
    }];
    assert!(matches!(
        Canonical::new(&grid, &evaluated, identity(), [64, 48]),
        Err(RenderError::GlyphFieldDynamicRange)
    ));
    evaluated.blobs[0] = EvaluatedGlyphBlob {
        center: [0., 0.],
        radius: f64::MIN_POSITIVE,
    };
    assert!(matches!(
        Canonical::new(&grid, &evaluated, identity(), [64, 48]),
        Err(RenderError::GlyphFieldDynamicRange)
    ));
    assert!(matches!(
        Canonical::new(
            &grid,
            &field.evaluate(0, "field").unwrap(),
            Affine {
                a: 0.,
                ..identity()
            },
            [64, 48]
        ),
        Err(RenderError::GlyphFieldDynamicRange)
    ));
}

fn oracle(field: &PreparedGlyphField, x: u32, y: u32) -> f64 {
    fn map64(m: [f32; 6], x: f64, y: f64) -> [f64; 2] {
        [
            f64::from(m[0]) * x + f64::from(m[2]) * y + f64::from(m[4]),
            f64::from(m[1]) * x + f64::from(m[3]) * y + f64::from(m[5]),
        ]
    }
    fn min64(a: f64, b: f64, k: f64) -> f64 {
        if k == 0. {
            a.min(b)
        } else {
            let h = (1. - (a - b).abs() / k).max(0.);
            a.min(b) - k * h * h / 4.
        }
    }
    let mut result = 0.;
    for [dx, dy] in [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]] {
        let (x, y) = (f64::from(x) + dx, f64::from(y) + dy);
        let p = map64(field.device_to_grid, x, y);
        let grid = &field.grid;
        let mut distance = f64::from(grid.range);
        if !grid.empty
            && p[0] >= 0.
            && p[1] >= 0.
            && p[0] <= f64::from(grid.size[0] - 1)
            && p[1] <= f64::from(grid.size[1] - 1)
        {
            let (ix, iy) = (p[0].floor() as usize, p[1].floor() as usize);
            let (fx, fy) = (p[0] - ix as f64, p[1] - iy as f64);
            distance = 0.;
            for (ox, wx) in [(0, 1. - fx), (1, fx)] {
                for (oy, wy) in [(0, 1. - fy), (1, fy)] {
                    let index = (iy + oy).min(grid.size[1] as usize - 1) * grid.size[0] as usize
                        + (ix + ox).min(grid.size[0] as usize - 1);
                    distance += f64::from(grid.values[index]) * wx * wy;
                }
            }
        }
        let local = map64(field.device_to_local, x, y);
        let mut circles = None;
        for blob in &field.blobs {
            let value = (local[0] - f64::from(blob.center[0]))
                .hypot(local[1] - f64::from(blob.center[1]))
                - f64::from(blob.radius);
            circles =
                Some(circles.map_or(value, |old| min64(old, value, f64::from(field.smoothness))));
        }
        if let Some(circles) = circles {
            distance = if field.operation == 0 {
                min64(distance, circles, f64::from(field.smoothness))
            } else {
                -min64(-distance, -circles, f64::from(field.smoothness))
            };
        }
        result += if field.soft_edge == 0. {
            if distance <= 0. { 1. } else { 0. }
        } else {
            (0.5 - distance / f64::from(field.soft_edge)).clamp(0., 1.)
        };
    }
    result * 0.25
}

#[test]
fn hardcoded_scalar_sampling_circle_combination_and_soft_coverage_match_independent_f64_oracle() {
    for operation in 0..=1 {
        for k in [0., 0.7] {
            let field = PreparedGlyphField::from_test_parts(
                vec![8., 8., 8., 8., -1., 8., 8., 8., 8.],
                [3, 3],
                8.,
                1.,
                false,
                [0.4, 0.06, -0.04, 0.5, -0.6, -0.3],
                [1., 0., 0., 1., -1.5, -0.75],
                vec![
                    GlyphBlob {
                        center: [1.2, 1.5],
                        radius: 1.1,
                    },
                    GlyphBlob {
                        center: [3.5, 2.6],
                        radius: 0.9,
                    },
                ],
                operation,
                k,
                0.6,
                [8, 7],
            );
            for y in 0..7 {
                for x in 0..8 {
                    let expected = oracle(&field, x, y);
                    let actual = field.pixel(x, y);
                    assert!(
                        (f64::from(actual[3]) - expected).abs() < 0.00002,
                        "op{operation} k{k} at{x},{y}:{} vs{expected}",
                        actual[3]
                    );
                    assert_eq!(actual, [actual[3]; 4]);
                }
            }
        }
    }
}

#[test]
fn original_circle_order_is_effective_for_smooth_union_and_zero_blob_operations_are_identity() {
    let make = |blobs: Vec<GlyphBlob>, operation, k| {
        PreparedGlyphField::from_test_parts(
            vec![8.],
            [1, 1],
            8.,
            1.,
            true,
            IDENTITY,
            IDENTITY,
            blobs,
            operation,
            k,
            0.6,
            [8, 8],
        )
    };
    let blobs = vec![
        GlyphBlob {
            center: [2.2, 2.5],
            radius: 1.5,
        },
        GlyphBlob {
            center: [4.4, 2.8],
            radius: 1.1,
        },
        GlyphBlob {
            center: [3., 4.],
            radius: 1.3,
        },
    ];
    let forward = make(blobs.clone(), 0, 2.);
    let reverse = make(blobs.into_iter().rev().collect(), 0, 2.);
    let mut maximum = 0_f32;
    for y in 0..8 {
        for x in 0..8 {
            maximum = maximum.max((forward.pixel(x, y)[3] - reverse.pixel(x, y)[3]).abs());
        }
    }
    assert!(maximum > 0.00001);
    let plain = PreparedGlyphField::from_test_parts(
        vec![-1.; 4],
        [2, 2],
        8.,
        1.,
        false,
        [0.; 6],
        IDENTITY,
        Vec::new(),
        0,
        0.,
        0.,
        [2, 2],
    );
    let intersection = PreparedGlyphField::from_test_parts(
        vec![-1.; 4],
        [2, 2],
        8.,
        1.,
        false,
        [0.; 6],
        IDENTITY,
        Vec::new(),
        1,
        4.,
        0.,
        [2, 2],
    );
    assert_eq!(plain.pixel(0, 0), [1.; 4]);
    assert_eq!(plain.pixel(0, 0), intersection.pixel(0, 0));
}
