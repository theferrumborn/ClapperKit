use super::*;

fn sandbox() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rve-vector-project-{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn scene() -> serde_json::Value {
    json!({"schema_version":4,"name":"Original vector cache proof","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":40,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"line","start_frame":5,
        "color":[1,0.4,0.2,0.6],"content":{"type":"vector","shape":{"source":{"type":"inline",
        "path":{"commands":[{"type":"move","to":[8,32]},{"type":"line","to":[56,32]}]}},
        "fill":false,"stroke":{"width":4},"reveal":{"keyframes":[
            {"frame":0,"range":{"start":0,"end":0}},
            {"frame":10,"range":{"start":0,"end":1}},
            {"frame":30,"range":{"start":0,"end":1}}]}}}}]})
}

fn open(root: &Path, value: &serde_json::Value) -> Project {
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    Project::open(&path).unwrap()
}

#[test]
fn vector_cache_uses_local_evaluated_ranges_and_keeps_unaffected_future_edits() {
    let root = sandbox();
    let mut project = open(&root, &scene());
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let early = cache.key(&project, 6).unwrap();
    project.scene.layers[0].start_frame = 0;
    assert_eq!(early, cache.key(&project, 1).unwrap());
    project.scene.layers[0].start_frame = 5;
    let settled = cache.key(&project, 16).unwrap();
    assert_ne!(early, settled);
    assert_eq!(settled, cache.key(&project, 17).unwrap());
    let future = cache.key(&project, 30).unwrap();
    let Content::Vector { shape } = &mut project.scene.layers[0].content else {
        panic!("vector")
    };
    shape.reveal.as_mut().unwrap().keyframes[2].range.end = 0.5;
    // Only the segment leading into the edited future key changes; earlier segment stays cached.
    assert_eq!(early, cache.key(&project, 6).unwrap());
    assert_ne!(future, cache.key(&project, 30).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn named_svg_and_morph_target_bytes_are_dependencies_and_snapshots_are_immutable() {
    let root = sandbox();
    let first = br#"<svg width="64" height="64"><path id="curve" d="M8 8H28V28H8Z"/></svg>"#;
    let second = br#"<svg width="64" height="64"><path id="curve" d="M32 32H56V56H32Z"/></svg>"#;
    fs::write(root.join("source.svg"), first).unwrap();
    fs::write(root.join("target.svg"), first).unwrap();
    let mut value = scene();
    value["assets"] = json!([
        {"id":"source","path":"source.svg","kind":"svg"},
        {"id":"target","path":"target.svg","kind":"svg"}]);
    let shape = &mut value["layers"][0]["content"]["shape"];
    shape["source"] = json!({"type":"svg_path","asset":"source","path_id":"curve"});
    shape["morph"] = json!({"target":{"type":"svg_path","asset":"target","path_id":"curve"},
        "keyframes":[{"frame":0,"progress":0},{"frame":30,"progress":1}]});
    let old = open(&root, &value);
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let key = cache.key(&old, 20).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &old.scene,
        old.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let before = renderer.render(&old.scene, 20).unwrap();
    fs::write(root.join("target.svg"), second).unwrap();
    assert_eq!(key, cache.key(&old, 20).unwrap());
    assert_eq!(before.rgba, renderer.render(&old.scene, 20).unwrap().rgba);
    let changed = Project::open(&root.join("scene.json")).unwrap();
    assert_ne!(key, cache.key(&changed, 20).unwrap());
    assert_ne!(old.content_hash, changed.content_hash);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explicit_v4_migration_keeps_old_assets_time_and_original_file() {
    let root = sandbox();
    let value = json!({"schema_version":2,"name":"Migration proof","width":64,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":40,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"shape","color":[1,1,1,1],
        "content":{"type":"circle","radius":10}}]});
    let original = open(&root, &value);
    let bytes = fs::read(&original.scene_path).unwrap();
    let migrated = migrate_project(&original.scene_path, &root.join("scene-v4.json"), 4).unwrap();
    assert_eq!(migrated.scene.schema_version, 4);
    assert_eq!(migrated.scene.layers, original.scene.layers);
    assert_eq!(migrated.scene.fps, original.scene.fps);
    assert_eq!(
        migrated.scene.duration_frames,
        original.scene.duration_frames
    );
    assert_eq!(fs::read(&original.scene_path).unwrap(), bytes);
    assert!(migrate_project(&migrated.scene_path, &root.join("downgrade.json"), 3).is_err());
    assert!(!root.join("downgrade.json").exists());
    fs::remove_dir_all(root).unwrap();
}
