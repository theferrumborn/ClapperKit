//! Independent geometry, held-clock, cache-identity and admission regressions for vector boil.

use crate::vector::{PreparedVector, VectorBudget, VectorCache};
use crate::vector_boil::{BoilContext, BoilPlan, BoilRole};
use crate::{Affine, Backend, Frame, RenderError, Renderer, RendererInputs, Scene, Transform};
use rve_scene::vector::{FillRule, PathCommand, VectorPath};
use rve_scene::{FrameRate, FrameSample, LineBoil, ResourceLimits, VectorShape};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;

fn path(commands: Value) -> VectorPath {
    serde_json::from_value(json!({"commands":commands,"fill_rule":"even_odd"})).unwrap()
}

fn triangle() -> VectorPath {
    path(json!([
        {"type":"move","to":[4,4]},
        {"type":"line","to":[12,4]},
        {"type":"line","to":[8,12]},
        {"type":"close"}
    ]))
}

fn modifier(ids: &[&str], amplitude: [f64; 2]) -> LineBoil {
    serde_json::from_value(json!({"path_id":"original-outline",
        "drawing_rate_hz":{"numerator":12,"denominator":1},
        "amplitude":amplitude,"seed":91,"point_ids":ids}))
    .unwrap()
}

fn context(modifier: &LineBoil) -> BoilContext<'_> {
    BoilContext {
        modifier,
        fps: FrameRate {
            numerator: 30,
            denominator: 1,
        },
        scene_seed: 17,
        visual_seed: 23,
        role: BoilRole::Source,
    }
}

fn points(path: &VectorPath) -> Vec<[f64; 2]> {
    let mut result = Vec::new();
    for command in &path.commands {
        match command {
            PathCommand::Move { to } | PathCommand::Line { to } => result.push(*to),
            PathCommand::Cubic {
                control1,
                control2,
                to,
            } => {
                result.extend([*control1, *control2, *to]);
            }
            PathCommand::Close {} => {}
        }
    }
    result
}

// Keep fill rules and contour order in the raw geometry snapshot used by backend comparisons.
type GeometrySnapshot = Vec<(FillRule, Vec<Vec<(f64, f64)>>)>;

fn prepared_geometry(vector: &PreparedVector) -> GeometrySnapshot {
    vector
        .fills
        .iter()
        .map(|fill| (fill.rule, fill.contours.clone()))
        .collect()
}

fn inline_shape(path: &VectorPath) -> VectorShape {
    serde_json::from_value(json!({"source":{"type":"inline","path":path}})).unwrap()
}

fn budget(sets: &HashSet<usize>) -> VectorBudget<'_> {
    VectorBudget {
        normalize_for_gpu: false,
        remaining: 128 * 1024 * 1024,
        retained_vectors: sets,
        retained_boil_plans: sets,
    }
}

fn affine() -> Affine {
    Affine::new(&Transform::default()).unwrap()
}

#[test]
fn boil_offsets_are_bounded_and_shared_aliases_keep_closed_seams() {
    let source = path(json!([
        {"type":"move","to":[2,2]},
        {"type":"cubic","control1":[7,0],"control2":[11,7],"to":[8,10]},
        {"type":"line","to":[2,2]}, {"type":"close"},
        {"type":"move","to":[2,2]}, {"type":"line","to":[1,6]}
    ]));
    let boil = modifier(
        &[
            "joint", "handle-a", "handle-b", "tip", "joint", "joint", "tail",
        ],
        [0.75, 1.25],
    );
    boil.validate_resolved(&source, None, &ResourceLimits::default())
        .unwrap();
    let plan = BoilPlan::compile(context(&boil), "root.actor.arm");
    assert_eq!(plan.slots(), 7);
    assert!(plan.capacity_bytes() >= 7 * std::mem::size_of::<usize>());
    let original = points(&source);
    let mut first = None;
    for frame in [7, 0, 13, 7, 2] {
        let mut actual = source.clone();
        let state = plan
            .state(context(&boil), FrameSample::integer(frame))
            .unwrap();
        plan.apply(&mut actual, state, 1_000_000_000.0).unwrap();
        let moved = points(&actual);
        for (before, after) in original.iter().zip(&moved) {
            for axis in 0..2 {
                // This tolerance covers only subtraction rounding when recovering a bounded offset.
                assert!((after[axis] - before[axis]).abs() <= boil.amplitude[axis] + 1e-12);
            }
        }
        assert_eq!(moved[0], moved[4]);
        assert_eq!(moved[0], moved[5]);
        assert!(matches!(actual.commands[3], PathCommand::Close {}));
        if frame == 7 {
            if let Some(expected) = &first {
                assert_eq!(&moved, expected);
            } else {
                first = Some(moved);
            }
        }
    }
}

#[test]
fn zero_axes_preserve_coordinate_bits_and_both_zero_is_exact_identity() {
    let source = path(json!([
        {"type":"move","to":[-0.0,0]},
        {"type":"line","to":[8,0]},
        {"type":"line","to":[8,8]},
        {"type":"line","to":[-0.0,0]}, {"type":"close"}
    ]));
    let mut boil = modifier(&["origin", "right", "corner", "origin"], [0.0, 2.0]);
    boil.validate_resolved(&source, None, &ResourceLimits::default())
        .unwrap();
    let plan = BoilPlan::compile(context(&boil), "root.zero-axis");
    let mut actual = source.clone();
    let state = plan.state(context(&boil), FrameSample::integer(9)).unwrap();
    plan.apply(&mut actual, state, 1_000_000_000.0).unwrap();
    for (before, after) in points(&source).iter().zip(points(&actual)) {
        assert_eq!(before[0].to_bits(), after[0].to_bits());
    }
    boil.amplitude = [0.0, -0.0];
    let mut unchanged = source.clone();
    plan.apply(
        &mut unchanged,
        plan.state(context(&boil), FrameSample::integer(u64::MAX))
            .unwrap(),
        1_000_000_000.0,
    )
    .unwrap();
    assert_eq!(
        points(&source)
            .iter()
            .map(|p| p.map(f64::to_bits))
            .collect::<Vec<_>>(),
        points(&unchanged)
            .iter()
            .map(|p| p.map(f64::to_bits))
            .collect::<Vec<_>>()
    );
}

#[test]
fn semantic_point_insertion_preserves_old_offsets_and_domains_are_separate() {
    let source = path(json!([{"type":"move","to":[2,4]}, {"type":"line","to":[8,10]}]));
    let inserted = path(json!([{"type":"move","to":[2,4]},
        {"type":"line","to":[5,6]}, {"type":"line","to":[8,10]}]));
    let boil = modifier(&["start", "end"], [1.0, 1.0]);
    let expanded = modifier(&["start", "new-part", "end"], [1.0, 1.0]);
    let apply = |source: &VectorPath, ctx: BoilContext<'_>, key: &str| {
        ctx.modifier
            .validate_resolved(source, None, &ResourceLimits::default())
            .unwrap();
        let plan = BoilPlan::compile(ctx, key);
        let mut result = source.clone();
        plan.apply(
            &mut result,
            plan.state(ctx, FrameSample::integer(12)).unwrap(),
            1_000_000_000.0,
        )
        .unwrap();
        points(&result)
    };
    let original = apply(&source, context(&boil), "root.actor.part");
    let added = apply(&inserted, context(&expanded), "root.actor.part");
    assert_eq!(original[0], added[0]);
    assert_eq!(original[1], added[2]);
    let source_context = context(&boil);
    let variants = [
        BoilContext {
            role: BoilRole::Mask,
            ..source_context
        },
        BoilContext {
            visual_seed: 24,
            ..source_context
        },
        BoilContext {
            scene_seed: 18,
            ..source_context
        },
    ];
    for changed in variants {
        assert_ne!(original, apply(&source, changed, "root.actor.part"));
    }
    assert_ne!(
        original,
        apply(&source, source_context, "root.another-actor.part")
    );
}

#[test]
fn the_full_u128_phase_changes_drawings_even_with_identical_low_u64_bits() {
    let source = triangle();
    let mut boil = modifier(&["a", "b", "c"], [1.0, 1.0]);
    boil.drawing_rate_hz = FrameRate {
        numerator: 2,
        denominator: 1,
    };
    let ctx = BoilContext {
        fps: FrameRate {
            numerator: 1,
            denominator: 1,
        },
        ..context(&boil)
    };
    let plan = BoilPlan::compile(ctx, "root.wide-phase");
    let state = plan
        .state(ctx, FrameSample::new(u64::MAX, 3, 4).unwrap())
        .unwrap();
    assert_eq!(state.phase, (1_u128 << 65) - 1);
    let mut wide = source.clone();
    let mut narrowed = source;
    plan.apply(&mut wide, state, 1_000_000_000.0).unwrap();
    plan.apply(
        &mut narrowed,
        crate::vector_boil::BoilState {
            phase: u128::from(state.phase as u64),
            ..state
        },
        1_000_000_000.0,
    )
    .unwrap();
    assert_ne!(points(&wide), points(&narrowed));
}

#[test]
fn equal_physical_times_at_30_60_and_ntsc_fps_produce_the_same_drawing() {
    let source = triangle();
    let boil = modifier(&["a", "b", "c"], [1.0, 0.75]);
    let cases = [
        (
            FrameRate {
                numerator: 30,
                denominator: 1,
            },
            FrameSample::integer(75),
        ),
        (
            FrameRate {
                numerator: 60,
                denominator: 1,
            },
            FrameSample::integer(150),
        ),
        (
            FrameRate {
                numerator: 30_000,
                denominator: 1_001,
            },
            FrameSample::new(74, 926, 1_001).unwrap(),
        ),
    ];
    let mut expected = None;
    for (fps, sample) in cases {
        let ctx = BoilContext {
            fps,
            ..context(&boil)
        };
        let plan = BoilPlan::compile(ctx, "root.physical-time");
        let state = plan.state(ctx, sample).unwrap();
        // All three samples represent exactly2.5seconds;12drawings/second gives phase30.
        assert_eq!(state.phase, 30);
        let mut actual = source.clone();
        plan.apply(&mut actual, state, 1_000_000_000.0).unwrap();
        if let Some(expected) = &expected {
            assert_eq!(&actual, expected);
        } else {
            expected = Some(actual);
        }
    }
}

#[test]
fn vector_pipeline_boil_changes_the_morphed_path_before_flattening() {
    let source = triangle();
    let mut target = source.clone();
    for command in &mut target.commands {
        if let PathCommand::Move { to } | PathCommand::Line { to } = command {
            to[0] += 8.0;
        }
    }
    let shape: VectorShape =
        serde_json::from_value(json!({"source":{"type":"inline","path":source},
        "morph":{"target":{"type":"inline","path":target},
        "keyframes":[{"frame":0,"progress":0},{"frame":2,"progress":1}]}}))
        .unwrap();
    let boil = modifier(&["a", "b", "c"], [1.5, 0.75]);
    boil.validate_resolved(&source, Some(&target), &ResourceLimits::default())
        .unwrap();
    let ctx = context(&boil);
    let plan = BoilPlan::compile(ctx, "root.order");
    let state = plan.state(ctx, FrameSample::integer(1)).unwrap();
    let mut expected = source
        .morph(&target, 0.5, &ResourceLimits::default().vector)
        .unwrap();
    plan.apply(&mut expected, state, 1_000_000_000.0).unwrap();
    let mut wrong = source.clone();
    plan.apply(&mut wrong, state, 1_000_000_000.0).unwrap();
    // Perturbing only the source before interpolation incorrectly halves the drawing variation.
    let wrong = wrong
        .morph(&target, 0.5, &ResourceLimits::default().vector)
        .unwrap();
    let inputs = RendererInputs::default();
    let sets = HashSet::new();
    let mut cache = VectorCache::default();
    let actual = cache
        .get_sample_boil(
            &inputs,
            "root.order",
            &shape,
            affine(),
            FrameSample::integer(1),
            Some(ctx),
            budget(&sets),
        )
        .unwrap();
    let expected = cache
        .get(&inputs, "expected", &inline_shape(&expected), affine(), 0)
        .unwrap();
    let wrong = cache
        .get(&inputs, "wrong", &inline_shape(&wrong), affine(), 0)
        .unwrap();
    assert_eq!(prepared_geometry(&actual), prepared_geometry(&expected));
    assert_ne!(prepared_geometry(&actual), prepared_geometry(&wrong));
}

#[test]
fn effective_cache_state_tracks_amplitude_ordered_bindings_and_equivalent_rates() {
    let shape = inline_shape(&triangle());
    let mut boil = modifier(&["a", "b", "c"], [0.75, 0.5]);
    let inputs = RendererInputs::default();
    let sets = HashSet::new();
    let mut cache = VectorCache::default();
    let first = cache
        .get_sample_boil(
            &inputs,
            "root.cache",
            &shape,
            affine(),
            FrameSample::integer(2),
            Some(context(&boil)),
            budget(&sets),
        )
        .unwrap();
    boil.drawing_rate_hz = FrameRate {
        numerator: 24,
        denominator: 2,
    };
    let same = cache
        .get_sample_boil(
            &inputs,
            "root.cache",
            &shape,
            affine(),
            FrameSample::integer(2),
            Some(context(&boil)),
            budget(&sets),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&first, &same));
    boil.amplitude[0] = 1.5;
    let amplitude = cache
        .get_sample_boil(
            &inputs,
            "root.cache",
            &shape,
            affine(),
            FrameSample::integer(2),
            Some(context(&boil)),
            budget(&sets),
        )
        .unwrap();
    assert!(!Arc::ptr_eq(&same, &amplitude));
    assert_ne!(prepared_geometry(&same), prepared_geometry(&amplitude));
    boil.point_ids.swap(0, 1);
    let permuted = cache
        .get_sample_boil(
            &inputs,
            "root.cache",
            &shape,
            affine(),
            FrameSample::integer(2),
            Some(context(&boil)),
            budget(&sets),
        )
        .unwrap();
    assert!(!Arc::ptr_eq(&amplitude, &permuted));
    assert_ne!(prepared_geometry(&amplitude), prepared_geometry(&permuted));
}

#[test]
fn zero_amplitude_reuses_the_legacy_prepared_arc_after_binding_admission() {
    let shape = inline_shape(&triangle());
    let boil = modifier(&["a", "b", "c"], [0.0, 0.0]);
    let inputs = RendererInputs::default();
    let sets = HashSet::new();
    let mut cache = VectorCache::default();
    let legacy = cache
        .get_sample(
            &inputs,
            "root.identity",
            &shape,
            affine(),
            FrameSample::integer(2),
        )
        .unwrap();
    let zero = cache
        .get_sample_boil(
            &inputs,
            "root.identity",
            &shape,
            affine(),
            FrameSample::integer(2),
            Some(context(&boil)),
            budget(&sets),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&legacy, &zero));
    let mut bad = boil;
    bad.point_ids.pop();
    assert!(
        cache
            .get_sample_boil(
                &inputs,
                "root.identity",
                &shape,
                affine(),
                FrameSample::integer(2),
                Some(context(&bad)),
                budget(&sets)
            )
            .is_err()
    );
}

#[test]
fn tiny_metadata_budget_rejects_before_resolving_an_svg_source() {
    let shape: VectorShape = serde_json::from_value(json!({"source":{
        "type":"svg_path","asset":"not-loaded","path_id":"outline"}}))
    .unwrap();
    let boil = modifier(&["a", "b", "c"], [1.0, 1.0]);
    let sets = HashSet::new();
    let mut cache = VectorCache::default();
    let result = cache.get_sample_boil(
        &RendererInputs::default(),
        "root.no-allocation",
        &shape,
        affine(),
        FrameSample::integer(0),
        Some(context(&boil)),
        VectorBudget {
            normalize_for_gpu: false,
            remaining: 0,
            retained_vectors: &sets,
            retained_boil_plans: &sets,
        },
    );
    // A late resource check would instead reach the absent input and return InputSnapshot.
    assert!(matches!(result, Err(RenderError::ResourceLimit(_))));
}

#[test]
fn reused_svg_admission_rechecks_effective_exposure_and_zero_shutter_keeps_one_sample() {
    use std::fmt::Write;
    let mut svg = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"32\"><path id=\"zig\" d=\"M1 1",
    );
    for index in 0..9_000 {
        let x = if index % 2 == 0 { 30 } else { 2 };
        write!(&mut svg, " L{x} {}", 2 + index % 29).unwrap();
    }
    svg.push_str(" Z\"/></svg>");
    let bytes: Arc<[u8]> = Arc::from(svg.into_bytes());
    let limits = ResourceLimits::default();
    let resolved = rve_graphics::vector::import_svg_path(
        &bytes,
        "zig",
        &rve_graphics::SvgLimits::default(),
        &limits.vector,
    )
    .unwrap();
    assert!(resolved.commands.len() < limits.max_total_vector_commands);
    assert!(resolved.commands.len() * 16 > limits.max_total_vector_commands);
    let mut scene: Scene = serde_json::from_value(json!({
        "schema_version":10,"name":"Original SVG exposure admission regression",
        "width":32,"height":32,"fps":{"numerator":30,"denominator":1},
        "duration_frames":8,"background":[0,0,0,0],"fonts":[],
        "assets":[{"id":"zig","path":"zig.svg","kind":"svg"}],
        "layers":[{"id":"drawing","content":{"type":"vector","shape":{
            "source":{"type":"svg_path","asset":"zig","path_id":"zig"}}},"color":[1,0,0,1]}]
    }))
    .unwrap();
    let inputs = RendererInputs {
        asset_bytes: std::collections::BTreeMap::from([("zig".into(), bytes)]),
        ..RendererInputs::default()
    };
    let mut reused = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
    let key = crate::scoped_layer_key("root", "drawing");
    let first = reused.prepare_frame(&scene, 2).unwrap();
    let digest = first.geometry_digest(0, &key).unwrap().to_owned();
    assert_eq!(first.samples().len(), 1);
    drop(first);
    scene.output = Some(
        serde_json::from_value(json!({"temporal":{
            "type":"motion_blur","samples":16,"shutter":{"numerator":0,"denominator":1}
        }}))
        .unwrap(),
    );
    let zero = reused.prepare_frame(&scene, 2).unwrap();
    assert_eq!(zero.samples().len(), 1);
    assert_eq!(zero.geometry_digest(0, &key), Some(digest.as_str()));
    drop(zero);
    scene.output = Some(
        serde_json::from_value(json!({"temporal":{
            "type":"motion_blur","samples":16,"shutter":{"numerator":1,"denominator":1}
        }}))
        .unwrap(),
    );
    // Inline scene checks cannot count named SVG commands; resolved admission must rerun on N changes.
    scene.validate().unwrap();
    assert!(matches!(
        reused.prepare_frame(&scene, 2),
        Err(RenderError::ResourceLimit(_))
    ));
    assert!(matches!(
        Renderer::new_with_inputs(&scene, inputs, Backend::Cpu),
        Err(RenderError::ResourceLimit(_))
    ));
}

#[test]
fn cached_arc_budget_accounts_for_both_contours_and_retained_point_plan() {
    let shape = inline_shape(&triangle());
    let boil = modifier(&["a", "b", "c"], [0.5, 0.5]);
    let inputs = RendererInputs::default();
    let mut cache = VectorCache::default();
    let empty = HashSet::new();
    let first = cache
        .get_sample_boil(
            &inputs,
            "root.retention",
            &shape,
            affine(),
            FrameSample::integer(2),
            Some(context(&boil)),
            budget(&empty),
        )
        .unwrap();
    let mut vectors = HashSet::new();
    vectors.insert(Arc::as_ptr(&first) as usize);
    let result = cache.get_sample_boil(
        &inputs,
        "root.retention",
        &shape,
        affine(),
        FrameSample::integer(2),
        Some(context(&boil)),
        VectorBudget {
            normalize_for_gpu: false,
            remaining: 0,
            retained_vectors: &vectors,
            retained_boil_plans: &empty,
        },
    );
    assert!(matches!(result, Err(RenderError::ResourceLimit(_))));
    let mut plans = HashSet::new();
    plans.insert(Arc::as_ptr(first.boil_plan.as_ref().unwrap()) as usize);
    // Once both Arcs are already owned by this exposure, a held hit adds no retained payload.
    let same = cache
        .get_sample_boil(
            &inputs,
            "root.retention",
            &shape,
            affine(),
            FrameSample::integer(2),
            Some(context(&boil)),
            VectorBudget {
                normalize_for_gpu: false,
                remaining: 0,
                retained_vectors: &vectors,
                retained_boil_plans: &plans,
            },
        )
        .unwrap();
    assert!(Arc::ptr_eq(&first, &same));
}

#[test]
fn cached_held_drawings_still_spend_the_whole_exposure_control_budget() {
    let mut commands = Vec::with_capacity(16_384);
    commands.push(json!({"type":"move","to":[0,0]}));
    commands.extend((0..16_383).map(|_| {
        json!({"type":"cubic",
        "control1":[0,0],"control2":[0,0],"to":[0,0]})
    }));
    let source = path(Value::Array(commands));
    let shape = inline_shape(&source);
    let mut boil = modifier(&["joint"], [0.25, 0.25]);
    boil.point_ids = vec!["joint".to_owned(); 49_150];
    boil.validate_resolved(&source, None, &ResourceLimits::default())
        .unwrap();
    let inputs = RendererInputs::default();
    let sets = HashSet::new();
    let mut cache = VectorCache::default();
    cache.begin_frame();
    let first = cache
        .get_sample_boil(
            &inputs,
            "root.controls",
            &shape,
            affine(),
            FrameSample::integer(0),
            Some(context(&boil)),
            budget(&sets),
        )
        .unwrap();
    for _ in 1..21 {
        let same = cache
            .get_sample_boil(
                &inputs,
                "root.controls",
                &shape,
                affine(),
                FrameSample::integer(0),
                Some(context(&boil)),
                budget(&sets),
            )
            .unwrap();
        assert!(Arc::ptr_eq(&first, &same));
    }
    //21×49150=1032150 fits; the22nd identical Arc use exceeds1048576 controls.
    // Its separate vertex budget still fits22×16384coincident vertices, so control work rejects first.
    assert!(matches!(
        cache.get_sample_boil(
            &inputs,
            "root.controls",
            &shape,
            affine(),
            FrameSample::integer(0),
            Some(context(&boil)),
            budget(&sets)
        ),
        Err(RenderError::ResourceLimit(_))
    ));
    cache.begin_frame();
    assert!(
        cache
            .get_sample_boil(
                &inputs,
                "root.controls",
                &shape,
                affine(),
                FrameSample::integer(0),
                Some(context(&boil)),
                budget(&sets)
            )
            .is_ok()
    );
}

fn curved_masked_scene() -> Scene {
    let source = path(json!([
        {"type":"move","to":[3,3]},
        {"type":"cubic","control1":[14,1],"control2":[29,7],"to":[29,17]},
        {"type":"line","to":[3,23]}, {"type":"close"},
        {"type":"move","to":[12,9]}, {"type":"line","to":[20,9]},
        {"type":"line","to":[20,16]}, {"type":"line","to":[12,16]}, {"type":"close"}
    ]));
    let mask = path(json!([
        {"type":"move","to":[4,4]}, {"type":"line","to":[27,4]},
        {"type":"line","to":[27,22]}, {"type":"line","to":[4,22]}, {"type":"close"}
    ]));
    let mut source_boil = modifier(
        &["o0", "oc1", "oc2", "o1", "o2", "h0", "h1", "h2", "h3"],
        [0.35, 0.25],
    );
    source_boil.drawing_rate_hz = FrameRate {
        numerator: 15,
        denominator: 1,
    };
    let mut mask_boil = modifier(&["m0", "m1", "m2", "m3"], [0.15, 0.15]);
    mask_boil.drawing_rate_hz = source_boil.drawing_rate_hz;
    serde_json::from_value(
        json!({"schema_version":11,"name":"Original held vector drawing",
        "width":32,"height":28,"fps":{"numerator":30,"denominator":1},
        "duration_frames":8,"seed":17,"background":[0.05,0.1,0.2,1],"fonts":[],
        "output":{"temporal":{"type":"motion_blur","samples":4,
            "shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}},
        "layers":[{"id":"boil","start_frame":1,"color":[0.2,0.8,0.6,0.8],
            "content":{"type":"vector","shape":{"source":{"type":"inline","path":source},
                "stroke":{"width":0.8,"line_join":"round"}}},
            "mask":{"content":{"type":"vector","shape":{"source":{"type":"inline","path":mask}}}},
            "geometry":{"source_boil":source_boil,"mask_boil":mask_boil}}]}),
    )
    .unwrap()
}

fn pixel(frame: &Frame, x: usize, y: usize) -> &[u8] {
    let start = (y * frame.width as usize + x) * 4;
    &frame.rgba[start..start + 4]
}

#[cfg(feature = "gpu")]
fn independent_pixel_fill_oracle(vector: &PreparedVector, x: u32, y: u32) -> Value {
    // This midpoint ray-crossing oracle does not share the CPU rasterizer's slab/area algorithm.
    let edges = vector
        .fills
        .iter()
        .map(|fill| {
            fill.contours
                .iter()
                .flat_map(|contour| {
                    contour
                        .iter()
                        .copied()
                        .zip(contour.iter().copied().cycle().skip(1))
                        .take(contour.len())
                })
                .filter(|(a, b)| {
                    a.1.max(b.1) > f64::from(y)
                        && a.1.min(b.1) < f64::from(y) + 1.0
                        && a.0.max(b.0) > f64::from(x)
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut resolutions = Vec::new();
    for side in [256_u32, 512, 1024] {
        let mut counts = vec![0_u64; vector.fills.len()];
        let (mut union, mut intersection) = (0_u64, 0_u64);
        for sy in 0..side {
            let py = f64::from(y) + (f64::from(sy) + 0.5) / f64::from(side);
            for sx in 0..side {
                let px = f64::from(x) + (f64::from(sx) + 0.5) / f64::from(side);
                let (mut any, mut all) = (false, true);
                for (index, (fill, edges)) in vector.fills.iter().zip(&edges).enumerate() {
                    let mut winding = 0_i64;
                    for &(a, b) in edges {
                        if (a.1 <= py && b.1 > py) || (b.1 <= py && a.1 > py) {
                            let crossing = a.0 + (py - a.1) * (b.0 - a.0) / (b.1 - a.1);
                            if crossing > px {
                                winding += if b.1 > a.1 { 1 } else { -1 };
                            }
                        }
                    }
                    let inside = match fill.rule {
                        FillRule::EvenOdd => winding % 2 != 0,
                        FillRule::NonZero => winding != 0,
                    };
                    counts[index] += u64::from(inside);
                    any |= inside;
                    all &= inside;
                }
                union += u64::from(any);
                intersection += u64::from(all);
            }
        }
        let denominator = f64::from(side).powi(2);
        let areas = counts
            .iter()
            .map(|count| *count as f64 / denominator)
            .collect::<Vec<_>>();
        let averaged_over = 1.0 - areas.iter().map(|area| 1.0 - area).product::<f64>();
        resolutions.push(json!({"side":side,"fill_areas":areas,
            "averaged_over":averaged_over,"union_area":union as f64/denominator,
            "intersection_area":intersection as f64/denominator}));
    }
    json!({"x":x,"y":y,"resolutions":resolutions})
}

#[cfg(feature = "gpu")]
fn write_boil_raster_diagnostics(scene: &Scene, frame: u64, cpu: &Frame, gpu: &Frame) {
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/v11-boil-raster-diagnostic");
    std::fs::create_dir_all(&directory).unwrap();
    cpu.save_png(directory.join(format!("frame{frame}-cpu.png")))
        .unwrap();
    gpu.save_png(directory.join(format!("frame{frame}-metal.png")))
        .unwrap();
    let rows = |a: &Frame, b: &Frame| {
        let mut rows = a
            .rgba
            .chunks_exact(4)
            .zip(b.rgba.chunks_exact(4))
            .enumerate()
            .map(|(index, (a, b))| {
                let differences = std::array::from_fn::<_, 4, _>(|c| a[c].abs_diff(b[c]));
                (
                    differences.into_iter().max().unwrap(),
                    json!({"x":index%scene.width as usize,
                    "y":index/scene.width as usize,"cpu":a,"metal":b,"delta":differences}),
                )
            })
            .filter(|(error, _)| *error > 0)
            .collect::<Vec<_>>();
        rows.sort_by_key(|(error, _)| std::cmp::Reverse(*error));
        rows.truncate(24);
        rows.into_iter().map(|(_, row)| row).collect::<Vec<_>>()
    };
    let mut cases = vec![json!({"case":"original","worst":rows(cpu,gpu)})];
    for kind in [
        "source-white",
        "source-fill-white",
        "source-stroke-white",
        "mask-white",
        "joint-white",
    ] {
        let mut isolated = scene.clone();
        isolated.background = [0.0; 4];
        isolated.layers[0].color = [1.0; 4];
        if kind.starts_with("source-") {
            isolated.layers[0].mask = None;
            isolated.layers[0].geometry.as_mut().unwrap().mask_boil = None;
            if let rve_scene::Content::Vector { shape } = &mut isolated.layers[0].content {
                if kind == "source-fill-white" {
                    shape.stroke = None;
                } else if kind == "source-stroke-white" {
                    shape.fill = false;
                }
            }
        } else if kind == "mask-white" {
            isolated.layers[0].content = rve_scene::Content::Rect {
                width: f64::from(scene.width),
                height: f64::from(scene.height),
                radius: 0.0,
            };
            isolated.layers[0].geometry.as_mut().unwrap().source_boil = None;
        }
        let mut reference =
            Renderer::new_with_inputs(&isolated, RendererInputs::default(), Backend::Cpu).unwrap();
        let mut actual =
            Renderer::new_with_inputs(&isolated, RendererInputs::default(), Backend::Gpu).unwrap();
        let prepared = reference.prepare_frame(&isolated, frame).unwrap();
        let oracle = if kind.starts_with("source-") {
            let key = crate::scoped_layer_key("root", "boil");
            let vector = prepared.vector(0, &key).unwrap();
            Some(independent_pixel_fill_oracle(&vector, 12, 15))
        } else {
            None
        };
        let reference = reference.render_prepared(&isolated, &prepared).unwrap();
        let actual = actual.render(&isolated, frame).unwrap();
        reference
            .save_png(directory.join(format!("frame{frame}-{kind}-cpu.png")))
            .unwrap();
        actual
            .save_png(directory.join(format!("frame{frame}-{kind}-metal.png")))
            .unwrap();
        let alpha_max = reference
            .rgba
            .chunks_exact(4)
            .zip(actual.rgba.chunks_exact(4))
            .map(|(a, b)| a[3].abs_diff(b[3]))
            .max()
            .unwrap();
        cases.push(json!({"case":kind,"alpha_max":alpha_max,"worst":rows(&reference,&actual),
            "at_12_15":{"cpu":pixel(&reference,12,15),"metal":pixel(&actual,12,15)},"oracle":oracle}));
    }
    let report = serde_json::to_string_pretty(&cases).unwrap();
    std::fs::write(directory.join(format!("frame{frame}-deltas.json")), &report).unwrap();
    eprintln!("{report}");
}

#[test]
fn cpu_source_and_mask_hold_their_independent_fractional_clocks() {
    let scene = curved_masked_scene();
    let mut renderer =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let prepared = renderer.prepare_frame(&scene, 2).unwrap();
    let key = crate::scoped_layer_key("root", "boil");
    let mask_key = crate::scoped_mask_key(&key);
    let source = (0..4)
        .map(|i| prepared.geometry_digest(i, &key).unwrap().to_owned())
        .collect::<Vec<_>>();
    let mask = (0..4)
        .map(|i| prepared.geometry_digest(i, &mask_key).unwrap().to_owned())
        .collect::<Vec<_>>();
    // Source time is root−1, so all four samples stay in phase0; the owner-clock mask crosses phase1.
    assert!(source.iter().all(|digest| *digest == source[0]));
    assert_eq!(mask[0], mask[1]);
    assert_eq!(mask[2], mask[3]);
    assert_ne!(mask[0], mask[2]);
    let frame = renderer.render_prepared(&scene, &prepared).unwrap();
    assert!(pixel(&frame, 7, 10)[1] > 80);
    for (actual, expected) in pixel(&frame, 16, 12)[..3].iter().zip([13_u8, 26, 51]) {
        assert!(actual.abs_diff(expected) <= 1);
    }
    assert!(frame.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255));
    assert_eq!(
        renderer
            .last_render_diagnostics()
            .unwrap()
            .completed_root_draws,
        4
    );
}

fn analytic_overlap_scene(rule: FillRule) -> Scene {
    serde_json::from_value(json!({
        "schema_version":10,"name":"Analytic overlapping coverage","width":8,"height":8,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"fonts":[],
        "background":[0,0,0,0],"layers":[{"id":"overlap","color":[1,1,1,1],
            "content":{"type":"vector","shape":{"source":{"type":"inline","path":{
                "fill_rule":rule,"commands":[
                    {"type":"move","to":[2,2]},{"type":"line","to":[2.6,2]},
                    {"type":"line","to":[2.6,3]},{"type":"line","to":[2,3]},{"type":"close"},
                    {"type":"move","to":[2.4,2]},{"type":"line","to":[3,2]},
                    {"type":"line","to":[3,2.6]},{"type":"line","to":[2.4,2.6]},{"type":"close"}
                ]
            }}}}
        }]
    }))
    .unwrap()
}

#[test]
fn cpu_overlapping_contours_apply_fill_rule_before_pixel_integration() {
    // Exact union=.84 and XOR=.72; integrating signed winding before the rule instead gives .96.
    for (rule, alpha) in [(FillRule::NonZero, 214), (FillRule::EvenOdd, 184)] {
        let scene = analytic_overlap_scene(rule);
        let mut cpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let actual = cpu.render(&scene, 0).unwrap();
        assert_eq!(pixel(&actual, 2, 2)[3], alpha);
    }
}

#[test]
fn gpu_auxiliary_normalization_preserves_raw_geometry_and_caches_both_fill_rules() {
    let inputs = RendererInputs::default();
    let empty = HashSet::new();
    for (rule, area) in [(FillRule::NonZero, 0.84_f64), (FillRule::EvenOdd, 0.72)] {
        let scene = analytic_overlap_scene(rule);
        let rve_scene::Content::Vector { shape } = &scene.layers[0].content else {
            unreachable!()
        };
        let mut cache = VectorCache::default();
        let raw = cache
            .get_sample(
                &inputs,
                "root.analytic",
                shape,
                affine(),
                FrameSample::integer(0),
            )
            .unwrap();
        let actual = cache
            .get_sample_boil(
                &inputs,
                "root.analytic",
                shape,
                affine(),
                FrameSample::integer(0),
                None,
                VectorBudget {
                    normalize_for_gpu: true,
                    ..budget(&empty)
                },
            )
            .unwrap();
        assert_eq!(prepared_geometry(&raw), prepared_geometry(&actual));
        assert!(raw.gpu_fills.is_none());
        let normalized = actual.gpu_fills.as_ref().unwrap();
        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].rule, FillRule::NonZero);
        let total_area = normalized[0]
            .contours
            .iter()
            .map(|contour| {
                // The independent shoelace oracle sums the disjoint consistently oriented trapezoids.
                contour
                    .iter()
                    .zip(contour.iter().cycle().skip(1))
                    .take(contour.len())
                    .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
                    .sum::<f64>()
                    * 0.5
            })
            .sum::<f64>();
        assert!((total_area - area).abs() < 1e-12);
        assert!(actual.capacity_bytes() > raw.capacity_bytes());
        let retained = HashSet::from([Arc::as_ptr(&actual) as usize]);
        let cached = cache
            .get_sample_boil(
                &inputs,
                "root.analytic",
                shape,
                affine(),
                FrameSample::integer(0),
                None,
                VectorBudget {
                    normalize_for_gpu: true,
                    remaining: 0,
                    retained_vectors: &retained,
                    retained_boil_plans: &empty,
                },
            )
            .unwrap();
        assert!(Arc::ptr_eq(&actual, &cached));
        let zero = modifier(&["a", "b", "c", "d", "e", "f", "g", "h"], [0.0, 0.0]);
        let identity = cache
            .get_sample_boil(
                &inputs,
                "root.analytic",
                shape,
                affine(),
                FrameSample::integer(0),
                Some(context(&zero)),
                VectorBudget {
                    normalize_for_gpu: true,
                    ..budget(&empty)
                },
            )
            .unwrap();
        assert!(Arc::ptr_eq(&actual, &identity));
    }
}

#[test]
fn gpu_auxiliary_budget_rejects_before_svg_resolution_without_boil() {
    let shape: VectorShape = serde_json::from_value(json!({"source":{
        "type":"svg_path","asset":"not-loaded","path_id":"outline"}}))
    .unwrap();
    let empty = HashSet::new();
    let mut cache = VectorCache::default();
    assert!(matches!(
        cache.get_sample_boil(
            &RendererInputs::default(),
            "root.aux-budget",
            &shape,
            affine(),
            FrameSample::integer(0),
            None,
            VectorBudget {
                normalize_for_gpu: true,
                remaining: 0,
                retained_vectors: &empty,
                retained_boil_plans: &empty
            }
        ),
        Err(RenderError::ResourceLimit(_))
    ));
}

fn auxiliary_area(vector: &PreparedVector, operation: usize) -> f64 {
    vector.gpu_fills.as_ref().unwrap()[operation]
        .contours
        .iter()
        .map(|contour| {
            contour
                .iter()
                .zip(contour.iter().cycle().skip(1))
                .take(contour.len())
                .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
                .sum::<f64>()
                * 0.5
        })
        .sum()
}

#[test]
fn gpu_auxiliary_duplicate_contours_holes_and_operation_boundaries_keep_fill_semantics() {
    let empty = HashSet::new();
    let inputs = RendererInputs::default();
    let quarter = path(json!([
        {"type":"move","to":[0,0]},{"type":"line","to":[0.5,0]},
        {"type":"line","to":[0.5,0.5]},{"type":"line","to":[0,0.5]},{"type":"close"},
        {"type":"move","to":[0,0]},{"type":"line","to":[0.5,0]},
        {"type":"line","to":[0.5,0.5]},{"type":"line","to":[0,0.5]},{"type":"close"}
    ]));
    for (rule, expected) in [(FillRule::NonZero, 0.25_f64), (FillRule::EvenOdd, 0.0)] {
        let mut source = quarter.clone();
        source.fill_rule = rule;
        let mut cache = VectorCache::default();
        let vector = cache
            .get_sample_boil(
                &inputs,
                "root.duplicates",
                &inline_shape(&source),
                affine(),
                FrameSample::integer(0),
                None,
                VectorBudget {
                    normalize_for_gpu: true,
                    ..budget(&empty)
                },
            )
            .unwrap();
        // Duplicate winding covers the quarter once; duplicate parity covers it zero times.
        assert!((auxiliary_area(&vector, 0) - expected).abs() < 1e-12);
    }
    let mut hole = path(json!([
        {"type":"move","to":[0,0]},{"type":"line","to":[4,0]},
        {"type":"line","to":[4,4]},{"type":"line","to":[0,4]},{"type":"close"},
        {"type":"move","to":[1,1]},{"type":"line","to":[1,3]},
        {"type":"line","to":[3,3]},{"type":"line","to":[3,1]},{"type":"close"}
    ]));
    hole.fill_rule = FillRule::NonZero;
    let shape: VectorShape = serde_json::from_value(json!({"source":{"type":"inline","path":hole},
        "stroke":{"width":0.2}}))
    .unwrap();
    let mut cache = VectorCache::default();
    let vector = cache
        .get_sample_boil(
            &inputs,
            "root.oriented-hole",
            &shape,
            affine(),
            FrameSample::integer(0),
            None,
            VectorBudget {
                normalize_for_gpu: true,
                ..budget(&empty)
            },
        )
        .unwrap();
    assert_eq!(vector.fills.len(), 2);
    assert_eq!(vector.gpu_fills.as_ref().unwrap().len(), 2);
    // Opposite orientation preserves the four-unit hole; fill and stroke remain separate paints.
    assert!((auxiliary_area(&vector, 0) - 12.0).abs() < 1e-12);
    assert!(auxiliary_area(&vector, 1) > 0.0);
}

#[test]
fn cached_gpu_auxiliary_geometry_spends_cumulative_normalization_work_and_resets_per_exposure() {
    // Stacked thin horizontal strips share the same X-span [0, 512], generating genuine
    // overlapping sweep-line work while staying well under the vertex ceiling.
    let strips = 640_u32;
    let mut commands = Vec::with_capacity((strips as usize) * 5);
    for s in 0..strips {
        let y0 = f64::from(s) * 2.0;
        let y1 = y0 + 1.0;
        commands.push(PathCommand::Move { to: [0.0, y0] });
        commands.push(PathCommand::Line { to: [512.0, y0] });
        commands.push(PathCommand::Line { to: [512.0, y1] });
        commands.push(PathCommand::Line { to: [0.0, y1] });
        commands.push(PathCommand::Close {});
    }
    let shape = inline_shape(&VectorPath {
        commands,
        fill_rule: FillRule::NonZero,
    });
    let inputs = RendererInputs::default();
    let empty = HashSet::new();
    let mut cache = VectorCache::default();
    cache.begin_frame();
    let first = cache
        .get_sample_boil(
            &inputs,
            "root.sweep-budget",
            &shape,
            affine(),
            FrameSample::integer(0),
            None,
            VectorBudget {
                normalize_for_gpu: true,
                ..budget(&empty)
            },
        )
        .unwrap();
    let retained = HashSet::from([Arc::as_ptr(&first) as usize]);
    let raw_vertices = first
        .fills
        .iter()
        .flat_map(|fill| &fill.contours)
        .map(Vec::len)
        .sum::<usize>();
    let auxiliary_vertices = first
        .gpu_fills
        .as_ref()
        .unwrap()
        .iter()
        .flat_map(|fill| &fill.contours)
        .map(Vec::len)
        .sum::<usize>();
    let mut accepted = 1;
    let mut rejected = false;
    for frame in 1..100 {
        let result = cache.get_sample_boil(
            &inputs,
            "root.sweep-budget",
            &shape,
            affine(),
            FrameSample::integer(frame),
            None,
            VectorBudget {
                normalize_for_gpu: true,
                remaining: 0,
                retained_vectors: &retained,
                retained_boil_plans: &empty,
            },
        );
        match result {
            Ok(vector) => {
                assert!(Arc::ptr_eq(&first, &vector));
                accepted += 1;
            }
            Err(RenderError::ResourceLimit(reason)) => {
                assert!(reason.contains("GPU normalization work"), "{reason}");
                rejected = true;
                break;
            }
            Err(error) => panic!("unexpected cached normalization error: {error}"),
        }
    }
    assert!(rejected);
    // Both vertex limits still fit; retained Arc reuse cannot erase the expensive sweep cost.
    assert!((accepted + 1) * raw_vertices < 1_048_576);
    assert!((accepted + 1) * auxiliary_vertices < 1_048_576);
    cache.begin_frame();
    let fresh = cache
        .get_sample_boil(
            &inputs,
            "root.sweep-budget",
            &shape,
            affine(),
            FrameSample::integer(0),
            None,
            VectorBudget {
                normalize_for_gpu: true,
                remaining: 0,
                retained_vectors: &retained,
                retained_boil_plans: &empty,
            },
        )
        .unwrap();
    assert!(Arc::ptr_eq(&first, &fresh));
}

#[cfg(feature = "gpu")]
#[test]
fn metal_overlapping_contours_apply_fill_rule_before_pixel_integration() {
    let mut failures = Vec::new();
    for (rule, alpha) in [(FillRule::NonZero, 214), (FillRule::EvenOdd, 184)] {
        let scene = analytic_overlap_scene(rule);
        let mut cpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let expected = cpu.render(&scene, 0).unwrap();
        let actual = gpu.render(&scene, 0).unwrap();
        assert_eq!(pixel(&expected, 2, 2)[3], alpha);
        assert!(gpu.gpu_adapter_info().unwrap().contains("Metal"));
        eprintln!(
            "{rule:?} analytic coverage CPU={:?}, Metal={:?}",
            pixel(&expected, 2, 2),
            pixel(&actual, 2, 2)
        );
        if pixel(&actual, 2, 2)[3].abs_diff(alpha) > 1 {
            failures.push((rule, pixel(&actual, 2, 2)[3], alpha));
        }
    }
    assert!(
        failures.is_empty(),
        "analytic coverage failures: {failures:?}"
    );
}

#[cfg(feature = "gpu")]
#[test]
fn metal_boil_curves_holes_mask_and_temporal_samples_match_shared_geometry_and_cpu() {
    let scene = curved_masked_scene();
    let mut cpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let key = crate::scoped_layer_key("root", "boil");
    let mask_key = crate::scoped_mask_key(&key);
    let mut repeated = None;
    for frame in [2, 4, 2] {
        let reference = cpu.prepare_frame(&scene, frame).unwrap();
        let actual = gpu.prepare_frame(&scene, frame).unwrap();
        for i in 0..4 {
            assert_eq!(
                reference.geometry_digest(i, &key),
                actual.geometry_digest(i, &key)
            );
            assert_eq!(
                reference.geometry_digest(i, &mask_key),
                actual.geometry_digest(i, &mask_key)
            );
        }
        let reference = cpu.render_prepared(&scene, &reference).unwrap();
        let actual = gpu.render_prepared(&scene, &actual).unwrap();
        let maximum = reference
            .rgba
            .iter()
            .zip(&actual.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        let mean = reference
            .rgba
            .iter()
            .zip(&actual.rgba)
            .map(|(a, b)| f64::from(a.abs_diff(*b)))
            .sum::<f64>()
            / actual.rgba.len() as f64;
        eprintln!("held drawing frame={frame}, maximum={maximum}, mean={mean}");
        if maximum > 8 || mean >= 0.25 {
            // Preserve independent source/mask coverage cases before applying the original bound.
            write_boil_raster_diagnostics(&scene, frame, &reference, &actual);
        }
        assert!(
            maximum <= 8 && mean < 0.25,
            "frame={frame}, maximum={maximum}, mean={mean}"
        );
        if frame == 2 {
            if let Some(expected) = &repeated {
                assert_eq!(&actual, expected);
            } else {
                repeated = Some(actual);
            }
        }
        assert!(gpu.gpu_adapter_info().unwrap().contains("Metal"));
        let diagnostics = gpu.last_render_diagnostics().unwrap();
        assert_eq!(diagnostics.exposure_samples, 4);
        assert_eq!(diagnostics.completed_root_draws, 4);
        assert_eq!(diagnostics.gpu_readbacks, 1);
    }
}
