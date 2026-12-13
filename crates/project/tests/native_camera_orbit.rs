//! Orbit authoring is checked through the existing native pose evaluator.
use rve_project::native_camera_orbit::{
    NativeCameraOrbit, NativeCameraTargetWaypoint, prepare_native_camera_orbit,
};
use rve_scene::scene3d::{Scene3d, SourceLimits3d};
use rve_scene::scene3d_eval::sample_scene3d;
use rve_scene::{Content, FrameSample, parse_scene_bytes};

fn source() -> Scene3d {
    let scene = parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    let Content::Scene3d { scene } = &scene.layers[0].content else {
        panic!("native fixture")
    };
    scene.as_ref().clone()
}

fn spec() -> NativeCameraOrbit {
    NativeCameraOrbit {
        version: 1,
        center: [1.0, -2.0, 5.0],
        end_center: None,
        target_waypoints: vec![],
        radius: 4.0,
        height: 2.0,
        start_yaw_degrees: 0.0,
        end_yaw_degrees: 360.0,
        start_frame: 0,
        end_frame: 400,
        segments: 8,
    }
}

#[test]
fn piecewise_target_preserves_corners_and_pauses_between_camera_keys() {
    let mut scene = source();
    let mut request = spec();
    request.height = 0.0;
    request.end_center = Some([5.0, -2.0, 5.0]);
    request.target_waypoints = vec![
        NativeCameraTargetWaypoint {
            frame: 75,
            center: [3.0, -2.0, 5.0],
        },
        NativeCameraTargetWaypoint {
            frame: 125,
            center: [3.0, -2.0, 5.0],
        },
        NativeCameraTargetWaypoint {
            frame: 275,
            center: [3.0, -2.0, 7.0],
        },
    ];
    let camera = prepare_native_camera_orbit(&scene.camera, &request, 401).unwrap();
    let frames: Vec<_> = camera
        .camera
        .animations
        .rotation
        .iter()
        .map(|k| k.frame)
        .collect();
    for frame in [75, 125, 275] {
        assert!(frames.contains(&frame));
    }
    scene.camera = camera.camera;
    let mut stationary = source();
    let mut stationary_request = request.clone();
    stationary_request.end_center = Some(request.center);
    for point in &mut stationary_request.target_waypoints {
        point.center = request.center;
    }
    stationary.camera = prepare_native_camera_orbit(&stationary.camera, &stationary_request, 401)
        .unwrap()
        .camera;
    // Integer and half-frame samples retain the target trajectory through corners and pauses.
    for half_frame in 0..=800 {
        let frame = half_frame as f64 / 2.0;
        let target = if frame <= 75.0 {
            [1.0 + 2.0 * frame / 75.0, -2.0, 5.0]
        } else if frame <= 125.0 {
            [3.0, -2.0, 5.0]
        } else if frame <= 275.0 {
            [3.0, -2.0, 5.0 + 2.0 * (frame - 125.0) / 150.0]
        } else {
            [
                3.0 + 2.0 * (frame - 275.0) / 125.0,
                -2.0,
                7.0 - 2.0 * (frame - 275.0) / 125.0,
            ]
        };
        let sample = |s: &Scene3d| {
            sample_scene3d(
                s,
                FrameSample::new(half_frame / 2, (half_frame % 2) as u32, 2).unwrap(),
                401,
                &SourceLimits3d::default(),
                "native",
            )
            .unwrap()
            .camera()
            .pose
        };
        let moved = sample(&scene);
        let fixed = sample(&stationary);
        for (axis, target_axis) in target.iter().enumerate() {
            close(
                moved.translation[axis] - fixed.translation[axis],
                *target_axis - request.center[axis],
            );
        }
        assert_eq!(moved.rotation, fixed.rotation);
    }
    for (frame, center) in [
        (75, [3.0, -2.0, 5.0]),
        (125, [3.0, -2.0, 5.0]),
        (275, [3.0, -2.0, 7.0]),
    ] {
        close(alignment(&scene, FrameSample::integer(frame), center), 1.0);
    }
    // Invalid and ambiguous paths must fail before publishing an edit.
    let mut invalid = request.clone();
    invalid.end_center = None;
    assert!(prepare_native_camera_orbit(&source().camera, &invalid, 401).is_err());
    invalid = request.clone();
    invalid.target_waypoints.swap(0, 1);
    assert!(prepare_native_camera_orbit(&source().camera, &invalid, 401).is_err());
    invalid = request;
    invalid.target_waypoints[0].center[0] = f64::NAN;
    assert!(prepare_native_camera_orbit(&source().camera, &invalid, 401).is_err());
}

#[test]
fn moving_target_translates_the_entire_orbit_in_the_same_frame_clock() {
    let mut fixed_scene = source();
    let mut moving_scene = source();
    let fixed = spec();
    let mut moving = fixed.clone();
    moving.end_center = Some([5.0, -1.0, -3.0]);
    fixed_scene.camera = prepare_native_camera_orbit(&fixed_scene.camera, &fixed, 401)
        .unwrap()
        .camera;
    moving_scene.camera = prepare_native_camera_orbit(&moving_scene.camera, &moving, 401)
        .unwrap()
        .camera;
    for frame in 0..=400 {
        let sample = |scene: &Scene3d| {
            sample_scene3d(
                scene,
                FrameSample::integer(frame),
                401,
                &SourceLimits3d::default(),
                "native",
            )
            .unwrap()
            .camera()
            .pose
        };
        let a = sample(&fixed_scene);
        let b = sample(&moving_scene);
        let fraction = frame as f64 / 400.0;
        for axis in 0..3 {
            let delta = (moving.end_center.unwrap()[axis] - moving.center[axis]) * fraction;
            close(b.translation[axis] - a.translation[axis], delta);
        }
        assert_eq!(a.rotation, b.rotation);
        if frame % 50 == 0 {
            let target = std::array::from_fn(|axis| {
                moving.center[axis]
                    + (moving.end_center.unwrap()[axis] - moving.center[axis]) * fraction
            });
            close(
                alignment(&moving_scene, FrameSample::integer(frame), target),
                1.0,
            );
        }
    }
    // A finite pair of endpoints can still have an overflowing difference.
    moving.center[0] = -f64::MAX;
    moving.end_center = Some([f64::MAX, 0.0, 0.0]);
    assert!(prepare_native_camera_orbit(&source().camera, &moving, 401).is_err());
}

#[test]
fn old_orbit_json_remains_compatible_without_an_end_center() {
    let value = serde_json::to_value(spec()).unwrap();
    assert!(value.get("end_center").is_none());
    assert!(value.get("target_waypoints").is_none());
    let parsed: NativeCameraOrbit = serde_json::from_value(value).unwrap();
    assert_eq!(parsed, spec());
}

#[test]
fn waypoint_and_orbit_keys_share_a_bounded_budget() {
    let mut request = spec();
    request.end_frame = 5000;
    request.end_yaw_degrees = 30.0;
    request.segments = 4095;
    request.end_center = Some(request.center);
    // Find a frame that is not already one of the evenly distributed orbit keys.
    let frames: std::collections::BTreeSet<u64> = (0..=4095).map(|i| 5000 * i / 4095).collect();
    let missing = (1..5000).find(|frame| !frames.contains(frame)).unwrap();
    request.target_waypoints.push(NativeCameraTargetWaypoint {
        frame: missing,
        center: request.center,
    });
    assert!(prepare_native_camera_orbit(&source().camera, &request, 5001).is_err());
    // Reusing an existing key does not consume an additional key slot.
    request.target_waypoints[0].frame = 1;
    assert!(frames.contains(&1));
    assert_eq!(
        prepare_native_camera_orbit(&source().camera, &request, 5001)
            .unwrap()
            .key_count,
        4096
    );
}

#[test]
fn piecewise_path_checks_adjacent_deltas_instead_of_direct_endpoint_delta() {
    let mut request = spec();
    request.center = [-1.0e308, 0.0, 0.0];
    request.end_center = Some([1.0e308, 0.0, 0.0]);
    request.height = 0.0;
    request.start_yaw_degrees = 0.0;
    request.end_yaw_degrees = 0.0;
    request.target_waypoints.push(NativeCameraTargetWaypoint {
        frame: 200,
        center: [0.0, 0.0, 0.0],
    });
    // Each segment remains finite even though a direct endpoint subtraction overflows.
    let result = prepare_native_camera_orbit(&source().camera, &request, 401).unwrap();
    assert_eq!(
        result.camera.animations.translation[0].keyframes[4].value,
        0.0
    );
}

fn close(left: f64, right: f64) {
    assert!((left - right).abs() < 2.0e-12, "{left} != {right}");
}

fn alignment(source: &Scene3d, frame: FrameSample, center: [f64; 3]) -> f64 {
    let state = sample_scene3d(source, frame, 401, &SourceLimits3d::default(), "native").unwrap();
    let pose = state.camera().pose;
    // This independent matrix probe checks local -Z against the actual target vector.
    let forward = pose
        .rotation
        .rotation_matrix()
        .transform([0.0, 0.0, -1.0, 0.0])
        .unwrap();
    let toward = std::array::from_fn::<_, 3, _>(|i| center[i] - pose.translation[i]);
    let length = toward[0].hypot(toward[1]).hypot(toward[2]);
    (0..3).map(|i| forward[i] * toward[i] / length).sum()
}

#[test]
fn authored_keys_look_at_target_across_full_turn_and_preserve_lens() {
    let mut scene = source();
    scene.samples = rve_scene::scene3d::SpatialSamples3d::Center;
    scene.camera.depth_of_field = Some(rve_scene::scene3d::DepthOfField3d {
        aperture_radius: 0.1,
        focus_distance: 4.0,
        post_process: false,
    });
    let original = scene.camera.clone();
    let request = spec();
    let prepared = prepare_native_camera_orbit(&original, &request, 401).unwrap();
    assert_eq!(prepared.key_count, 9);
    assert_eq!(prepared.camera.projection, original.projection);
    assert_eq!(prepared.camera.near, original.near);
    assert_eq!(prepared.camera.far, original.far);
    assert_eq!(prepared.camera.depth_of_field, original.depth_of_field);
    assert_eq!(prepared.camera.pose.translation, [1.0, 0.0, 9.0]);
    assert_eq!(prepared.camera.animations.translation.len(), 3);
    scene.camera = prepared.camera.clone();
    for frame in (0..=400).step_by(50) {
        close(
            alignment(&scene, FrameSample::integer(frame), request.center),
            1.0,
        );
    }
    // A full revolution closes despite canonical quaternion sign flips along the way.
    assert_eq!(
        scene.camera.animations.rotation[0].value_xyzw,
        scene.camera.animations.rotation[8].value_xyzw
    );
    assert_eq!(
        prepare_native_camera_orbit(&original, &request, 401).unwrap(),
        prepared
    );
}

#[test]
fn reverse_orbit_and_nonmonotonic_sampling_keep_authored_direction() {
    let mut scene = source();
    let mut request = spec();
    request.start_yaw_degrees = 170.0;
    request.end_yaw_degrees = -190.0;
    scene.camera = prepare_native_camera_orbit(&scene.camera, &request, 401)
        .unwrap()
        .camera;
    let sample = |frame| {
        sample_scene3d(
            &scene,
            FrameSample::integer(frame),
            401,
            &SourceLimits3d::default(),
            "native",
        )
        .unwrap()
        .camera()
        .pose
    };
    let first = sample(25);
    let later = sample(375);
    assert_ne!(first, later);
    assert_eq!(first, sample(25));
    for frame in (0..=400).step_by(50) {
        close(
            alignment(&scene, FrameSample::integer(frame), request.center),
            1.0,
        );
    }
    // Position keys use the requested descending yaw rather than shortest endpoint motion.
    let x = &scene.camera.animations.translation[0].keyframes;
    assert!(x[1].value > x[0].value);
}

#[test]
fn chord_error_and_intermediate_orientation_scope_are_observable() {
    let mut scene = source();
    let mut request = spec();
    request.end_yaw_degrees = 90.0;
    request.end_frame = 100;
    request.segments = 1;
    let prepared = prepare_native_camera_orbit(&scene.camera, &request, 401).unwrap();
    close(
        prepared.max_inward_radius_error,
        request.radius * (1.0 - 0.5_f64.sqrt()),
    );
    scene.camera = prepared.camera;
    let middle = sample_scene3d(
        &scene,
        FrameSample::integer(50),
        401,
        &SourceLimits3d::default(),
        "native",
    )
    .unwrap()
    .camera()
    .pose;
    let horizontal = (middle.translation[0] - request.center[0])
        .hypot(middle.translation[2] - request.center[2]);
    close(
        request.radius - horizontal,
        prepared.max_inward_radius_error,
    );
    // Elevated chord motion and fixed-pitch slerp are deliberately not exact continuous look-at.
    assert!(alignment(&scene, FrameSample::integer(50), request.center) < 0.999);
    request.height = 0.0;
    scene.camera = prepare_native_camera_orbit(&scene.camera, &request, 401)
        .unwrap()
        .camera;
    close(
        alignment(&scene, FrameSample::integer(50), request.center),
        1.0,
    );
}

#[test]
fn integer_key_spacing_survives_large_clocks_and_rejects_invalid_requests() {
    let camera = source().camera;
    let mut request = spec();
    request.start_frame = u64::MAX - 100;
    request.end_frame = u64::MAX - 1;
    request.segments = 8;
    let prepared = prepare_native_camera_orbit(&camera, &request, u64::MAX).unwrap();
    let frames: Vec<_> = prepared
        .camera
        .animations
        .rotation
        .iter()
        .map(|key| key.frame)
        .collect();
    assert_eq!(frames[0], request.start_frame);
    assert_eq!(*frames.last().unwrap(), request.end_frame);
    assert!(frames.windows(2).all(|pair| pair[0] < pair[1]));
    for mutate in [
        |x: &mut NativeCameraOrbit| x.version = 2,
        |x: &mut NativeCameraOrbit| x.radius = 0.0,
        |x: &mut NativeCameraOrbit| x.radius = f64::NAN,
        |x: &mut NativeCameraOrbit| x.height = f64::INFINITY,
        |x: &mut NativeCameraOrbit| x.center[0] = f64::NAN,
        |x: &mut NativeCameraOrbit| x.start_yaw_degrees = f64::NAN,
        |x: &mut NativeCameraOrbit| x.end_frame = x.start_frame,
        |x: &mut NativeCameraOrbit| x.end_frame = 401,
        |x: &mut NativeCameraOrbit| x.segments = 0,
        |x: &mut NativeCameraOrbit| x.segments = 4096,
        |x: &mut NativeCameraOrbit| x.segments = 401,
        |x: &mut NativeCameraOrbit| x.segments = 1,
    ] {
        let mut bad = spec();
        mutate(&mut bad);
        assert!(prepare_native_camera_orbit(&camera, &bad, 401).is_err());
    }
    let mut unrepresentable = spec();
    unrepresentable.center = [f64::MAX; 3];
    assert!(prepare_native_camera_orbit(&camera, &unrepresentable, 401).is_err());
    // A tall elevation must not hide loss of a tiny horizontal radius.
    let mut lost_radius = spec();
    lost_radius.center = [1.0e8, 0.0, 0.0];
    lost_radius.radius = 1.0e-9;
    lost_radius.height = 1.0;
    lost_radius.start_yaw_degrees = 90.0;
    lost_radius.end_yaw_degrees = 90.0;
    assert!(prepare_native_camera_orbit(&camera, &lost_radius, 401).is_err());
    let mut lens = camera;
    lens.far = lens.near;
    assert!(prepare_native_camera_orbit(&lens, &spec(), 401).is_err());
}

#[test]
fn unequal_integer_intervals_preserve_yaw_rate_in_both_directions() {
    for direction in [1.0, -1.0] {
        let mut scene = source();
        let mut request = spec();
        request.height = 0.0;
        request.start_yaw_degrees = 170.0;
        request.end_yaw_degrees = 170.0 + direction * 120.0;
        request.end_frame = 12;
        request.segments = 11;
        let prepared = prepare_native_camera_orbit(&scene.camera, &request, 401).unwrap();
        // The two-frame interval spans twice the angle of a one-frame interval.
        close(prepared.max_segment_yaw_degrees, 20.0);
        close(
            prepared.max_inward_radius_error,
            request.radius * (1.0 - 10.0_f64.to_radians().cos()),
        );
        scene.camera = prepared.camera;
        for half_frame in 0..=24 {
            let sample = FrameSample::new(half_frame / 2, (half_frame % 2) as u32, 2).unwrap();
            let state =
                sample_scene3d(&scene, sample, 401, &SourceLimits3d::default(), "native").unwrap();
            let forward = state
                .camera()
                .pose
                .rotation
                .rotation_matrix()
                .transform([0.0, 0.0, -1.0, 0.0])
                .unwrap();
            let angle = (170.0 + direction * 10.0 * half_frame as f64 / 2.0).to_radians();
            close(forward[0], -angle.sin());
            close(forward[1], 0.0);
            close(forward[2], -angle.cos());
        }
    }
}

#[test]
fn actual_largest_integer_interval_controls_shortest_arc_admission() {
    let camera = source().camera;
    let mut request = spec();
    request.end_frame = 3;
    request.end_yaw_degrees = 180.0;
    request.segments = 2;
    // Nominal 90-degree segments become 60 and 120 degrees after frame rounding.
    assert!(prepare_native_camera_orbit(&camera, &request, 401).is_err());
    request.end_yaw_degrees = -180.0;
    assert!(prepare_native_camera_orbit(&camera, &request, 401).is_err());
    // An inserted target key splits the longer interval and preserves rotation direction.
    request.end_center = Some(request.center);
    request.target_waypoints.push(NativeCameraTargetWaypoint {
        frame: 2,
        center: request.center,
    });
    let prepared = prepare_native_camera_orbit(&camera, &request, 401).unwrap();
    close(prepared.max_segment_yaw_degrees, 60.0);
    assert_eq!(prepared.key_count, 4);
}
