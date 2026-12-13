//! Native orbit preparation produces an ordinary editable camera operation through the CLI.
use rve_scene::{Content, Scene, scene3d::Scene3d};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

struct TestRoot(PathBuf);
impl TestRoot {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-camera-orbit-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        Self(root)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        // Remove only the unique SSD-local project owned by this test.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(root: &TestRoot, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .env("TMPDIR", root.path("tmp"))
        .env("XDG_CACHE_HOME", root.path("cache"))
        .output()
        .unwrap()
}
fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn native(scene: &Scene) -> &Scene3d {
    match &scene.layers[0].content {
        Content::Scene3d { scene } => scene,
        _ => panic!("native3d-orbit fixture must have native content"),
    }
}
fn setup(root: &TestRoot) -> (PathBuf, PathBuf, Vec<u8>) {
    let fixture = include_bytes!("../../../examples/native3d-orbit/scene15-fixture.json");
    // Explicit migration preserves the established fixture while using current exact serialization.
    let source = rve_scene::parse_scene_bytes(fixture).unwrap();
    let source = rve_scene::migrate_to_v22(&source).unwrap();
    let bytes = serde_json::to_vec_pretty(&source).unwrap();
    let scene = root.path("scene.json");
    fs::write(&scene, &bytes).unwrap();
    let spec = root.path("orbit.json");
    fs::write(
        &spec,
        serde_json::to_vec(&json!({
            "version":1,"center":[0.0,0.0,-4.0],"radius":4.0,"height":1.0,
            "start_yaw_degrees":0.0,"end_yaw_degrees":270.0,
            "start_frame":0,"end_frame":299,"segments":9
        }))
        .unwrap(),
    )
    .unwrap();
    (scene, spec, bytes)
}
fn prepare(root: &TestRoot, scene: &Path, spec: &Path, layer: &str, output: &Path) -> Output {
    run(
        root,
        &[
            "camera-orbit",
            scene.to_str().unwrap(),
            "--layer",
            layer,
            "--spec",
            spec.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    )
}

#[test]
fn orbit_request_applies_through_edit_and_preserves_source_and_existing_outputs() {
    let root = TestRoot::new();
    let (scene_path, spec_path, source_bytes) = setup(&root);
    let spec_bytes = fs::read(&spec_path).unwrap();
    let ops = root.path("orbit-ops.json");
    let report = success(prepare(
        &root,
        &scene_path,
        &spec_path,
        "native-geometry",
        &ops,
    ));
    assert_eq!(report["clock"], "native_layer_local_frames");
    assert_eq!(report["key_count"], 10);
    let ops_bytes = fs::read(&ops).unwrap();
    let request = rve_project::scene_edit::parse_edit_request(&ops_bytes).unwrap();
    assert_eq!(request.operations.len(), 1);
    let rve_project::scene_edit::EditOperation::ReplaceNativeCamera { id, camera } =
        &request.operations[0]
    else {
        panic!("orbit must produce a normal replace-native-camera operation");
    };
    assert_eq!(id, "native-geometry");
    let edited_path = root.path("edited.json");
    success(run(
        &root,
        &[
            "edit",
            scene_path.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--output",
            edited_path.to_str().unwrap(),
        ],
    ));
    let edited_bytes = fs::read(&edited_path).unwrap();
    let edited = rve_scene::parse_scene_bytes(&edited_bytes).unwrap();
    let source = rve_scene::parse_scene_bytes(&source_bytes).unwrap();
    assert!(edited.validate().is_ok());
    assert_eq!(&native(&edited).camera, camera.as_ref());
    assert_eq!(native(&edited).camera.pose.translation, [0.0, 1.0, 0.0]);
    assert_eq!(native(&edited).camera.animations.translation.len(), 3);
    assert_eq!(native(&edited).camera.animations.rotation.len(), 10);
    assert_eq!(native(&edited).objects, native(&source).objects);
    assert_eq!(native(&edited).materials, native(&source).materials);
    assert_eq!(native(&edited).meshes, native(&source).meshes);
    assert_eq!(edited.schema_version, source.schema_version);
    // Neither preparing again nor editing again may clobber a published output.
    assert!(
        !prepare(&root, &scene_path, &spec_path, "native-geometry", &ops)
            .status
            .success()
    );
    assert!(
        !run(
            &root,
            &[
                "edit",
                scene_path.to_str().unwrap(),
                "--ops",
                ops.to_str().unwrap(),
                "--output",
                edited_path.to_str().unwrap()
            ]
        )
        .status
        .success()
    );
    assert_eq!(fs::read(&ops).unwrap(), ops_bytes);
    assert_eq!(fs::read(&edited_path).unwrap(), edited_bytes);
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
    assert_eq!(fs::read(&spec_path).unwrap(), spec_bytes);
}

#[test]
fn moving_target_orbit_is_editable_and_keeps_existing_scene() {
    let root = TestRoot::new();
    let (scene_path, spec_path, source_bytes) = setup(&root);
    let fixed_ops = root.path("fixed-ops.json");
    success(prepare(
        &root,
        &scene_path,
        &spec_path,
        "native-geometry",
        &fixed_ops,
    ));
    let mut request: Value = serde_json::from_slice(&fs::read(&spec_path).unwrap()).unwrap();
    request["end_center"] = json!([2.0, 1.0, -7.0]);
    fs::write(&spec_path, serde_json::to_vec(&request).unwrap()).unwrap();
    let moving_ops = root.path("moving-ops.json");
    success(prepare(
        &root,
        &scene_path,
        &spec_path,
        "native-geometry",
        &moving_ops,
    ));
    let camera = |path: &Path| {
        let request =
            rve_project::scene_edit::parse_edit_request(&fs::read(path).unwrap()).unwrap();
        let rve_project::scene_edit::EditOperation::ReplaceNativeCamera { camera, .. } =
            request.operations.into_iter().next().unwrap()
        else {
            panic!("expected camera edit");
        };
        camera
    };
    let fixed = camera(&fixed_ops);
    let moving = camera(&moving_ops);
    assert_eq!(fixed.animations.rotation, moving.animations.rotation);
    for (axis, delta) in [2.0, 1.0, -3.0].into_iter().enumerate() {
        let a = fixed.animations.translation[axis]
            .keyframes
            .last()
            .unwrap()
            .value;
        let b = moving.animations.translation[axis]
            .keyframes
            .last()
            .unwrap()
            .value;
        assert!((b - a - delta).abs() < 1e-12);
    }
    let output = root.path("moving-scene.json");
    success(run(
        &root,
        &[
            "edit",
            scene_path.to_str().unwrap(),
            "--ops",
            moving_ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    ));
    let scene = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(&native(&scene).camera, moving.as_ref());
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
}

#[test]
fn waypoint_orbit_publishes_edit_and_rejects_unordered_target() {
    let root = TestRoot::new();
    let (scene_path, spec_path, source_bytes) = setup(&root);
    let mut spec: Value = serde_json::from_slice(&fs::read(&spec_path).unwrap()).unwrap();
    spec["end_center"] = json!([2.0, 0.0, -6.0]);
    spec["target_waypoints"] = json!([
        {"frame": 50, "center": [1.0, 0.0, -4.0]},
        {"frame": 100, "center": [1.0, 0.0, -4.0]}
    ]);
    fs::write(&spec_path, serde_json::to_vec(&spec).unwrap()).unwrap();
    let operations = root.path("waypoints-ops.json");
    success(prepare(
        &root,
        &scene_path,
        &spec_path,
        "native-geometry",
        &operations,
    ));
    let edited = root.path("waypoints-scene.json");
    success(run(
        &root,
        &[
            "edit",
            scene_path.to_str().unwrap(),
            "--ops",
            operations.to_str().unwrap(),
            "--output",
            edited.to_str().unwrap(),
        ],
    ));
    let scene = rve_scene::parse_scene_bytes(&fs::read(edited).unwrap()).unwrap();
    let frames: Vec<_> = native(&scene)
        .camera
        .animations
        .rotation
        .iter()
        .map(|key| key.frame)
        .collect();
    assert!(frames.contains(&50));
    assert!(frames.contains(&100));
    // Invalid ordering must not create any new operation or alter the source.
    spec["target_waypoints"].as_array_mut().unwrap().reverse();
    fs::write(&spec_path, serde_json::to_vec(&spec).unwrap()).unwrap();
    let invalid = root.path("invalid-waypoints.json");
    assert!(
        !prepare(&root, &scene_path, &spec_path, "native-geometry", &invalid)
            .status
            .success()
    );
    assert!(!invalid.exists());
    assert_eq!(fs::read(scene_path).unwrap(), source_bytes);
}

#[test]
fn orbit_rejects_invalid_layer_spec_and_output_root_without_publication() {
    let root = TestRoot::new();
    let (scene_path, spec_path, source_bytes) = setup(&root);
    let output = root.path("orbit-ops.json");
    assert!(
        !prepare(&root, &scene_path, &spec_path, "missing", &output)
            .status
            .success()
    );
    assert!(!output.exists());
    let original_spec = fs::read(&spec_path).unwrap();
    let mut invalid: Value = serde_json::from_slice(&original_spec).unwrap();
    invalid["radius"] = json!(0);
    fs::write(&spec_path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert!(
        !prepare(&root, &scene_path, &spec_path, "native-geometry", &output)
            .status
            .success()
    );
    assert!(!output.exists());
    fs::write(&spec_path, &original_spec).unwrap();
    let outside = root.path("other");
    fs::create_dir(&outside).unwrap();
    let outside_output = outside.join("orbit-ops.json");
    assert!(
        !prepare(
            &root,
            &scene_path,
            &spec_path,
            "native-geometry",
            &outside_output
        )
        .status
        .success()
    );
    assert!(!outside_output.exists());
    // Input scene and specification survive every rejected operation.
    assert_eq!(fs::read(&scene_path).unwrap(), source_bytes);
    assert_eq!(fs::read(&spec_path).unwrap(), original_spec);
}

#[test]
fn legacy_numeric_round_trip_failure_publishes_nothing_and_explicit_migration_enables_orbit() {
    let root = TestRoot::new();
    let legacy_path = root.path("legacy.json");
    let legacy_bytes = include_bytes!("../../../examples/native3d-orbit/scene15-fixture.json");
    fs::write(&legacy_path, legacy_bytes).unwrap();
    let spec_path = root.path("orbit.json");
    let spec_bytes = serde_json::to_vec(&json!({
        "version":1,"center":[0,0,-4],"radius":6,"height":1,
        "start_yaw_degrees":-90,"end_yaw_degrees":180,
        "start_frame":0,"end_frame":299,"segments":12
    }))
    .unwrap();
    fs::write(&spec_path, &spec_bytes).unwrap();
    let ops_path = root.path("orbit-ops.json");
    // This real legacy camera yields decimals the frozen Scene15 parser cannot round-trip exactly.
    let rejected = prepare(
        &root,
        &legacy_path,
        &spec_path,
        "native-geometry",
        &ops_path,
    );
    assert!(
        !rejected.status.success(),
        "legacy orbit unexpectedly published: {}",
        String::from_utf8_lossy(&rejected.stdout)
    );
    assert!(!ops_path.exists());
    assert_eq!(fs::read(&legacy_path).unwrap(), legacy_bytes);
    assert_eq!(fs::read(&spec_path).unwrap(), spec_bytes);

    let migrated_path = root.path("scene22.json");
    // Migration is explicit and leaves the original legacy scene intact.
    success(run(
        &root,
        &[
            "migrate",
            legacy_path.to_str().unwrap(),
            "--output",
            migrated_path.to_str().unwrap(),
            "--target-version",
            "22",
        ],
    ));
    let migrated_bytes = fs::read(&migrated_path).unwrap();
    let migrated = rve_scene::parse_scene_bytes(&migrated_bytes).unwrap();
    assert_eq!(migrated.schema_version, 22);
    let report = success(prepare(
        &root,
        &migrated_path,
        &spec_path,
        "native-geometry",
        &ops_path,
    ));
    assert_eq!(report["key_count"], 13);
    let edited_path = root.path("edited22.json");
    success(run(
        &root,
        &[
            "edit",
            migrated_path.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--output",
            edited_path.to_str().unwrap(),
        ],
    ));
    let edited = rve_scene::parse_scene_bytes(&fs::read(edited_path).unwrap()).unwrap();
    assert!(edited.validate().is_ok());
    assert_eq!(edited.schema_version, 22);
    assert_eq!(native(&edited).camera.animations.rotation.len(), 13);
    assert_eq!(native(&edited).objects, native(&migrated).objects);
    assert_eq!(fs::read(&migrated_path).unwrap(), migrated_bytes);
    assert_eq!(fs::read(&legacy_path).unwrap(), legacy_bytes);
    assert_eq!(fs::read(&spec_path).unwrap(), spec_bytes);
}

#[test]
fn nested_textured_mask_and_content_use_their_respective_clocks() {
    let root = TestRoot::new();
    let mut source: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-textured/scene23-fixture.json"
    ))
    .unwrap();
    let mut layer = source["layers"][0].clone();
    layer["start_frame"] = 5.into();
    layer["end_frame"] = 25.into();
    layer["mask"] = json!({"content":layer["content"]});
    let id = layer["id"].as_str().unwrap().to_owned();
    source["duration_frames"] = 45.into();
    source["compositions"] = json!([{"id":"shot","width":source["width"],"height":source["height"],"duration_frames":30,
        "background":[0,0,0,1],"layers":[layer]}]);
    source["layers"] = json!([{"id":"instance","color":[1,1,1,1],"content":{"type":"composition","composition":"shot"}}]);
    let scene = root.path("scene.json");
    fs::write(&scene, serde_json::to_vec(&source).unwrap()).unwrap();
    fs::write(
        root.path("pattern.png"),
        include_bytes!("../../../examples/native3d-textured/pattern.png"),
    )
    .unwrap();
    let spec = root.path("orbit.json");
    let spec_for = |end: u64| {
        fs::write(
            &spec,
            serde_json::to_vec(
                &json!({"version":1,"center":[0,0,-4],"radius":4,"height":1,"start_yaw_degrees":0,
            "end_yaw_degrees":90,"start_frame":0,"end_frame":end,"segments":3}),
            )
            .unwrap(),
        )
        .unwrap();
    };
    let ops = root.path("camera.json");
    let mut args = vec![
        "camera-orbit",
        scene.to_str().unwrap(),
        "--composition",
        "shot",
        "--layer",
        &id,
        "--spec",
        spec.to_str().unwrap(),
        "--output",
        ops.to_str().unwrap(),
    ];
    spec_for(20);
    assert!(!run(&root, &args).status.success());
    assert!(!ops.exists());
    spec_for(19);
    let report = success(run(&root, &args));
    assert_eq!(report["duration_frames"], 20);
    let op: Value = serde_json::from_slice(&fs::read(&ops).unwrap()).unwrap();
    assert_eq!(op["operations"][0]["composition"], "shot");
    assert_eq!(op["operations"][0]["type"], "replace_scoped_native_camera");
    let mask_ops = root.path("mask.json");
    *args.last_mut().unwrap() = mask_ops.to_str().unwrap();
    args.push("--mask");
    spec_for(29);
    let report = success(run(&root, &args));
    assert_eq!(report["duration_frames"], 30);
    assert_eq!(report["clock"], "owner_composition_frames");
    let output = root.path("edited.json");
    success(run(
        &root,
        &[
            "edit",
            scene.to_str().unwrap(),
            "--ops",
            mask_ops.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ],
    ));
    let original = rve_scene::parse_scene_bytes(&fs::read(&scene).unwrap()).unwrap();
    let mut edited = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    let before = &original.compositions[0].layers[0];
    let after = &mut edited.compositions[0].layers[0];
    let mask = after.mask.as_ref().unwrap();
    let Content::Scene3dTextured { scene: native, .. } = &mask.content else {
        panic!("textured mask")
    };
    assert_eq!(native.camera.animations.rotation.last().unwrap().frame, 29);
    after.mask = before.mask.clone();
    assert_eq!(edited, original);
}

#[test]
fn trimmed_and_reverse_mapped_native_cameras_render_at_the_authored_clock() {
    let root = TestRoot::new();
    let mut base: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    base["schema_version"] = 35.into();
    base["duration_frames"] = 40.into();
    for (name, size) in [("width", 80), ("height", 45)] {
        base[name] = size.into();
        base["layers"][0]["content"]["scene"][name] = size.into();
    }
    for object in base["layers"][0]["content"]["scene"]["objects"]
        .as_array_mut()
        .unwrap()
    {
        object["animations"] = json!({"translation":[],"scale":[],"rotation":[]});
    }

    for mapped in [false, true] {
        let mut scene = base.clone();
        let layer = &mut scene["layers"][0];
        let (first, last, cases) = if mapped {
            layer["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,
                "duration_frames":80,"iterations":1,"direction":"reverse"},"stagger_index":0}]});
            (40, 79, [(0, 1.0), (20, 19.0 / 39.0), (39, 0.0)])
        } else {
            layer["start_frame"] = 20.into();
            layer["end_frame"] = 35.into();
            (20, 34, [(20, 0.0), (27, 0.5), (34, 1.0)])
        };
        layer["content"]["scene"]["camera"]["animations"]["translation"] = json!([{"axis":"x","keyframes":[
            {"frame":first,"value":0.0},{"frame":last,"value":1.0}]}]);
        if !mapped {
            let mut frozen = scene.clone();
            frozen["schema_version"] = 34.into();
            assert!(
                rve_scene::parse_scene_bytes(&serde_json::to_vec(&frozen).unwrap())
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
        let source = root.path(&format!("animated-{mapped}.json"));
        fs::write(&source, serde_json::to_vec(&scene).unwrap()).unwrap();
        let mut rendered = Vec::new();
        for (frame, x) in cases {
            let name = format!("{mapped}-{frame}");
            let reference = root.path(&format!("reference-{name}.json"));
            let mut held = base.clone();
            held["layers"][0]["content"]["scene"]["camera"]["pose"]["translation"] =
                json!([x, 0, 0]);
            fs::write(&reference, serde_json::to_vec(&held).unwrap()).unwrap();
            let mut images = Vec::new();
            for (stage, path) in [("animated", &source), ("held", &reference)] {
                let output = root.path(&format!("{stage}-{name}.png"));
                success(run(
                    &root,
                    &[
                        "preview",
                        path.to_str().unwrap(),
                        "--frame",
                        &frame.to_string(),
                        "--no-cache",
                        "--output",
                        output.to_str().unwrap(),
                    ],
                ));
                images.push(fs::read(&output).unwrap());
            }
            assert_eq!(images[0], images[1], "camera pose differs on {name}");
            let depth = root.path(&format!("depth-{name}.png"));
            let report = success(run(
                &root,
                &[
                    "model",
                    "depth",
                    source.to_str().unwrap(),
                    "--layer",
                    "native-geometry",
                    "--frame",
                    &frame.to_string(),
                    "--output",
                    depth.to_str().unwrap(),
                ],
            ));
            assert!((report["camera_pose"]["translation"][0].as_f64().unwrap() - x).abs() < 1e-12);
            assert!(report["covered_pixels"].as_u64().unwrap() > 0);
            rendered.push(images.swap_remove(0));
        }
        assert_ne!(rendered[0], rendered[1]);
        assert_ne!(rendered[1], rendered[2]);
    }
}
