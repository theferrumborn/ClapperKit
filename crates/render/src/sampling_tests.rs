//! Independent fractional geometry oracles exercise the shared preparation helpers.
use super::*;
use rve_scene::FrameSample;
use serde_json::{Value, json};

fn scene(layer: Value) -> Scene {
    serde_json::from_value(
        json!({"schema_version":9,"name":"fractional helper oracles",
        "width":32,"height":32,"fps":{"numerator":60,"denominator":1},"duration_frames":16,
        "seed":2026,"background":[0,0,0,0],"fonts":[],"layers":[layer]}),
    )
    .unwrap()
}
fn renderer(scene: &Scene) -> Renderer {
    Renderer::new_with_inputs(scene, RendererInputs::default(), Backend::Cpu).unwrap()
}
fn bounds(prepared: &vector::PreparedVector) -> [f64; 4] {
    prepared
        .fills
        .iter()
        .flat_map(|fill| &fill.contours)
        .flatten()
        .fold(
            [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ],
            |mut b, p| {
                b[0] = b[0].min(p.0);
                b[1] = b[1].min(p.1);
                b[2] = b[2].max(p.0);
                b[3] = b[3].max(p.1);
                b
            },
        )
}

#[test]
fn fractional_motion_path_and_track_add_before_camera_without_losing_high_clock_bits() {
    let mut scene = scene(
        json!({"id":"moving","content":{"type":"rect","width":3,"height":1},"color":[1,1,1,1],
        "transform":{"y":8},"animations":[{"property":"x","keyframes":[{"frame":0,"value":4},{"frame":4,"value":12}]}],
        "motion_path":{"path":{"segments":[{"type":"line","start":[0,0],"end":[8,0]}]},
            "start_frame":0,"end_frame":4,"orient_to_path":true}}),
    );
    let mut renderer = renderer(&scene);
    for (whole, num, den, x) in [(1, 1, 2, 10.), (3, 1, 2, 18.)] {
        let actual = renderer
            .layer_transform_key_sample(
                &scene.layers[0],
                FrameSample::new(whole, num, den).unwrap(),
                "path",
            )
            .unwrap();
        // x=4+2*t from the track plus 2*t from constant-speed path traversal.
        assert_eq!([actual.x, actual.y, actual.rotation_degrees], [x, 8., 0.]);
    }
    let base = (1u64 << 53) + 17;
    scene.duration_frames = base + 16;
    for key in &mut scene.layers[0].animations[0].keyframes {
        key.frame += base;
    }
    let path = scene.layers[0].motion_path.as_mut().unwrap();
    path.start_frame += base;
    path.end_frame += base;
    let actual = renderer
        .layer_transform_key_sample(
            &scene.layers[0],
            FrameSample::new(base + 1, 1, 2).unwrap(),
            "path",
        )
        .unwrap();
    assert_eq!(actual.x, 10.);
}

#[test]
fn fractional_camera_and_owner_mask_do_not_follow_source_reverse_time() {
    let mut value=serde_json::to_value(scene(json!({"id":"masked","content":{"type":"rect","width":4,"height":4},"color":[1,1,1,1],
        "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":4,"value":8}]}],
        "timeline":{"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":5,"iterations":null,"direction":"reverse"},"stagger_index":0}]},
        "mask":{"content":{"type":"rect","width":4,"height":4},"animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":4,"value":4}]}]}}))).unwrap();
    value["camera"] = json!({"position":[16,16,-100],"projection":{"type":"orthographic","pixels_per_unit":1},"near":1,"far":200,
        "animations":[{"property":"x","keyframes":[{"frame":0,"value":16},{"frame":4,"value":20}]}]});
    let scene: Scene = serde_json::from_value(value).unwrap();
    let time = FrameSample::new(1, 1, 2).unwrap();
    let tree = scene.evaluate_tree_sample(time).unwrap();
    let placement = renderer(&scene)
        .layer_placement_sample(&tree.layers[0], time, "masked")
        .unwrap();
    // Source local=4-1.5=2.5 gives x5; owner camera pan=1.5, owner mask x=1.5.
    assert_eq!(placement.affine.x, 3.5);
    assert_eq!(placement.mask.unwrap().1.x, 0.);
}

#[test]
fn fractional_particle_ballistics_are_not_nearest_frame_positions_and_death_is_exclusive() {
    let emitter = json!({"seed":42,"start_frame":0,"interval_frames":3,"burst_count":1,"lifetime_frames":2,
        "emissions":2,"origin":[8,12],"position_spread":[0,0],"velocity_min":[2,0],"velocity_max":[2,0],"acceleration":[2,0]});
    let scene = scene(
        json!({"id":"particles","content":{"type":"particles","emitter":emitter,"radius":1},"color":[1,1,1,1]}),
    );
    let Content::Particles { emitter, radius } = &scene.layers[0].content else {
        unreachable!()
    };
    let mut renderer = renderer(&scene);
    let affine = Affine::new(&Transform::default()).unwrap();
    let contours = renderer
        .particle_contours_view_sample(
            scene.visual(),
            "particles",
            emitter,
            *radius,
            affine,
            FrameSample::new(1, 1, 2).unwrap(),
        )
        .unwrap();
    assert_eq!(contours.len(), 1);
    let (minimum, maximum) = contours[0]
        .iter()
        .map(|p| p.0)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        });
    // x(1.5)=8+2*1.5+0.5*2*1.5^2=13.25, measured independently from contour extrema.
    assert!(((minimum + maximum) * 0.5 - 13.25).abs() < 1e-10);
    assert!(
        renderer
            .particle_contours_view_sample(
                scene.visual(),
                "particles",
                emitter,
                *radius,
                affine,
                FrameSample::new(2, 1, 2).unwrap()
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        renderer
            .particle_contours_view_sample(
                scene.visual(),
                "particles",
                emitter,
                *radius,
                affine,
                FrameSample::integer(3)
            )
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn fractional_vector_geometry_uses_effective_morph_and_reveal_states_in_cache() {
    let path = |x: f64| {
        json!({"type":"inline","path":{"commands":[{"type":"move","to":[x,0]},
        {"type":"line","to":[x+4.,0]},{"type":"line","to":[x+4.,4]},{"type":"line","to":[x,4]},{"type":"close"}]}})
    };
    let shape=serde_json::from_value(json!({"source":path(0.),"morph":{"target":path(8.),"keyframes":[{"frame":0,"progress":0},{"frame":1,"progress":1}]}})).unwrap();
    let inputs = RendererInputs::default();
    let mut cache = vector::VectorCache::default();
    let affine = Affine::new(&Transform::default()).unwrap();
    let quarter = cache
        .get_sample(
            &inputs,
            "shape",
            &shape,
            affine,
            FrameSample::new(0, 1, 4).unwrap(),
        )
        .unwrap();
    assert_eq!(bounds(&quarter), [2., 0., 6., 4.]);
    let same = cache
        .get_sample(
            &inputs,
            "shape",
            &shape,
            affine,
            FrameSample::new(0, 1, 4).unwrap(),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&quarter, &same));
    let half = cache
        .get_sample(
            &inputs,
            "shape",
            &shape,
            affine,
            FrameSample::new(0, 1, 2).unwrap(),
        )
        .unwrap();
    assert!(!Arc::ptr_eq(&quarter, &half));
    assert_eq!(bounds(&half), [4., 0., 8., 4.]);
    let line=serde_json::from_value(json!({"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[8,0]}]}},
        "fill":false,"stroke":{"width":2,"line_cap":"butt"},"reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":0}},{"frame":1,"range":{"start":0,"end":1}}]}})).unwrap();
    let revealed = cache
        .get_sample(
            &inputs,
            "reveal",
            &line,
            affine,
            FrameSample::new(0, 1, 4).unwrap(),
        )
        .unwrap();
    assert_eq!(bounds(&revealed), [0., -1., 2., 1.]);
}
