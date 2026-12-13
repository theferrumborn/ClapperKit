use super::*;

fn sandbox() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rve-camera-project-{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn document() -> serde_json::Value {
    json!({"schema_version":6,"name":"Original camera dependency proof","width":32,"height":32,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":12,"background":[0,0,0,0],"fonts":[],
        "camera":{"position":[16,16,-1000],"projection":{"type":"perspective","focal_length_px":1000},"near":1,"far":10000,
            "animations":[{"property":"x","keyframes":[{"frame":0,"value":16},{"frame":5,"value":20},{"frame":11,"value":24}]}]},
        "layers":[{"id":"disc","color":[1,0,0,1],"content":{"type":"circle","radius":4},"transform":{"x":16,"y":16},"depth":{"z":0}}]})
}

fn open(root: &Path, value: &serde_json::Value) -> Project {
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    Project::open(&path).unwrap()
}

fn render(project: &Project, frame: u64) -> Vec<u8> {
    rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&project.scene, frame)
    .unwrap()
    .rgba
}

#[test]
fn camera_cache_tracks_effective_projection_and_retains_unaffected_future_keys() {
    let root = sandbox();
    let mut project = open(&root, &document());
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let early = cache.key(&project, 1).unwrap();
    let early_pixels = render(&project, 1);
    let later = cache.key(&project, 7).unwrap();
    let later_pixels = render(&project, 7);
    project.scene.camera.as_mut().unwrap().animations[0].keyframes[2].value = 32.0;
    // The distant key is outside this segment; the current projection and its pixels stay unchanged.
    assert_eq!(early, cache.key(&project, 1).unwrap());
    assert_eq!(early_pixels, render(&project, 1));
    assert_ne!(later, cache.key(&project, 7).unwrap());
    assert_ne!(later_pixels, render(&project, 7));
    project.scene.camera.as_mut().unwrap().animations[0].keyframes[0].value = 12.0;
    assert_ne!(early, cache.key(&project, 1).unwrap());
    assert_ne!(early_pixels, render(&project, 1));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn orthographic_depth_crossing_invalidates_order_but_unobservable_depth_metadata_keeps_hits() {
    let root = sandbox();
    let mut value = document();
    value["camera"] = json!({"position":[16,16,-10],"projection":{"type":"orthographic","pixels_per_unit":1},"near":1,"far":100,"order":"depth"});
    value["layers"] = json!([
        {"id":"red","color":[1,0,0,1],"content":{"type":"rect","width":8,"height":8},"transform":{"x":12,"y":12},"depth":{"keyframes":[{"frame":0,"value":0},{"frame":11,"value":20}]}},
        {"id":"blue","color":[0,0,1,1],"content":{"type":"rect","width":8,"height":8},"transform":{"x":12,"y":12},"depth":{"z":10}}]);
    let mut project = open(&root, &value);
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let before = render(&project, 5);
    let after = render(&project, 6);
    let center = (16 * 32 + 16) * 4;
    assert_eq!(&before[center..center + 4], &[255, 0, 0, 255]);
    assert_eq!(&after[center..center + 4], &[0, 0, 255, 255]);
    assert_ne!(
        cache.key(&project, 5).unwrap(),
        cache.key(&project, 6).unwrap()
    );
    project.scene.layers.truncate(1);
    project.scene.layers[0]
        .depth
        .as_mut()
        .unwrap()
        .keyframes
        .clear();
    let key = cache.key(&project, 0).unwrap();
    let pixels = render(&project, 0);
    project.scene.layers[0].depth.as_mut().unwrap().z = 7.0;
    project.scene.camera.as_mut().unwrap().position[2] = -20.0;
    assert_eq!(key, cache.key(&project, 0).unwrap());
    assert_eq!(pixels, render(&project, 0));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn clipped_camera_assets_are_omitted_from_frame_dependencies_and_immutable_when_visible() {
    let root = sandbox();
    let a = br#"<svg width="12" height="12"><path id="shape" d="M1 1H9V9H1Z"/></svg>"#;
    let b = br#"<svg width="12" height="12"><path id="shape" d="M3 3H11V11H3Z"/></svg>"#;
    fs::write(root.join("shape.svg"), a).unwrap();
    let mut value = document();
    value["camera"] = json!({"position":[16,16,-10],"projection":{"type":"perspective","focal_length_px":10},"near":1,"far":20});
    value["assets"] = json!([{"id":"shape","path":"shape.svg","kind":"svg"}]);
    value["layers"][0]["content"] = json!({"type":"vector","shape":{"source":{"type":"svg_path","asset":"shape","path_id":"shape"}}});
    let mut old = open(&root, &value);
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let visible = cache.key(&old, 0).unwrap();
    let pixels = render(&old, 0);
    old.scene.camera.as_mut().unwrap().position[2] = 0.0;
    let clipped = cache.key(&old, 0).unwrap();
    assert_ne!(visible, clipped);
    assert!(render(&old, 0).iter().all(|channel| *channel == 0));
    fs::write(root.join("shape.svg"), b).unwrap();
    value["camera"]["position"][2] = json!(0);
    let changed = open(&root, &value);
    assert_eq!(clipped, cache.key(&changed, 0).unwrap());
    old.scene.camera.as_mut().unwrap().position[2] = -10.0;
    assert_eq!(pixels, render(&old, 0));
    value["camera"]["position"][2] = json!(-10);
    let changed_visible = open(&root, &value);
    assert_ne!(visible, cache.key(&changed_visible, 0).unwrap());
    assert_ne!(pixels, render(&changed_visible, 0));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mapped_child_camera_state_is_a_dependency_without_changing_legacy_migration() {
    let root = sandbox();
    let mut value = document();
    let child_camera = value.as_object_mut().unwrap().remove("camera").unwrap();
    let child_layers = value["layers"].take();
    value["compositions"] = json!([{"id":"child","width":32,"height":32,"duration_frames":12,
        "background":[0,0,0,0],"camera":child_camera,"layers":child_layers}]);
    value["layers"] = json!([{"id":"instance","color":[1,1,1,1],"content":{"type":"composition","composition":"child"},
        "timeline":{"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":12,"iterations":1,"direction":"reverse"},"stagger_index":0}]}}]);
    let mut project = open(&root, &value);
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let first = cache.key(&project, 0).unwrap();
    assert_ne!(first, cache.key(&project, 11).unwrap());
    assert_ne!(render(&project, 0), render(&project, 11));
    project.scene.compositions[0]
        .camera
        .as_mut()
        .unwrap()
        .animations[0]
        .keyframes[2]
        .value = 28.0;
    assert_ne!(first, cache.key(&project, 0).unwrap());
    // Explicit legacy upgrade preserves fields; v6 cannot be silently downgraded even if camera-free.
    let legacy = root.join("legacy.json");
    fs::write(&legacy,serde_json::to_vec(&json!({"schema_version":5,"name":"legacy","width":32,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"background":[0,0,0,0],"fonts":[],"layers":[]})).unwrap()).unwrap();
    let upgraded = migrate_project(&legacy, &root.join("v6.json"), 6).unwrap();
    assert!(upgraded.scene.camera.is_none());
    assert!(migrate_project(&upgraded.scene_path, &root.join("back.json"), 5).is_err());
    assert!(!root.join("back.json").exists());
    fs::remove_dir_all(root).unwrap();
}
