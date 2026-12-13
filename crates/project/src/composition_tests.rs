use super::*;

fn sandbox() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rve-nested-project-{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn document() -> serde_json::Value {
    json!({"schema_version":5,"name":"Original nested dependency proof","width":32,"height":32,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":12,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"instance","start_frame":2,
            "content":{"type":"composition","composition":"card"},"color":[1,1,1,1]}],
        "compositions":[{"id":"card","width":16,"height":16,"duration_frames":6,
            "background":[0,0,0,0],"layers":[
                {"id":"same","content":{"type":"rect","width":8,"height":8},"color":[1,0,0,1],"end_frame":3},
                {"id":"future","content":{"type":"rect","width":12,"height":12},"color":[0,1,0,1],"start_frame":3}]}]})
}

fn open(root: &Path, value: &serde_json::Value) -> Project {
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    Project::open(&path).unwrap()
}

#[test]
fn nested_effective_cache_preserves_inactive_future_edits_and_uses_the_shared_child_clock() {
    let root = sandbox();
    let mut project = open(&root, &document());
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let early = cache.key(&project, 2).unwrap();
    let future = cache.key(&project, 5).unwrap();
    project.scene.compositions[0].layers[1].color = [0.2, 0.5, 0.8, 1.0];
    assert_eq!(early, cache.key(&project, 2).unwrap());
    assert_ne!(future, cache.key(&project, 5).unwrap());
    // Equal mapped child states at different root times share a verified output key.
    project.scene.layers[0].start_frame = 0;
    assert_eq!(early, cache.key(&project, 0).unwrap());
    project.scene.layers[0].start_frame = 2;
    let ended = cache.key(&project, 9).unwrap();
    project.scene.compositions[0].background = [1.0, 0.0, 0.0, 1.0];
    assert_eq!(ended, cache.key(&project, 9).unwrap());
    assert_ne!(early, cache.key(&project, 2).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn nested_active_asset_snapshots_invalidate_by_bytes_and_protect_global_library_inputs() {
    let root = sandbox();
    let a = br#"<svg width="16" height="16"><path id="shape" d="M1 1H12V12H1Z"/></svg>"#;
    let b = br#"<svg width="16" height="16"><path id="shape" d="M6 6H15V15H6Z"/></svg>"#;
    fs::write(root.join("used.svg"), a).unwrap();
    fs::write(root.join("unused.svg"), a).unwrap();
    let mut value = document();
    value["assets"] = json!([
        {"id":"used","path":"used.svg","kind":"svg"},
        {"id":"unused","path":"unused.svg","kind":"svg"}]);
    value["compositions"][0]["layers"][0]["content"] = json!({"type":"vector","shape":{
        "source":{"type":"svg_path","asset":"used","path_id":"shape"}}});
    let old = open(&root, &value);
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let early = cache.key(&old, 2).unwrap();
    assert!(old.check_output(&root.join("used.svg")).is_err());
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &old.scene,
        old.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let expected = renderer.render(&old.scene, 2).unwrap().rgba;
    fs::write(root.join("unused.svg"), b).unwrap();
    let irrelevant = Project::open(&root.join("scene.json")).unwrap();
    assert_eq!(early, cache.key(&irrelevant, 2).unwrap());
    assert_ne!(old.content_hash, irrelevant.content_hash);
    fs::write(root.join("used.svg"), b).unwrap();
    assert_eq!(expected, renderer.render(&old.scene, 2).unwrap().rgba);
    assert_eq!(early, cache.key(&old, 2).unwrap());
    let changed = Project::open(&root.join("scene.json")).unwrap();
    assert_ne!(early, cache.key(&changed, 2).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn nested_child_vector_masks_and_definition_seeds_are_visual_dependencies() {
    let root = sandbox();
    let mut value = document();
    value["compositions"][0]["layers"][0]["mask"] = json!({"content":{"type":"vector","shape":{
        "source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},
            {"type":"line","to":[8,0]},{"type":"line","to":[8,8]},{"type":"close"}]}}}}});
    let mut project = open(&root, &value);
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let original = cache.key(&project, 2).unwrap();
    project.scene.compositions[0].seed = 17;
    assert_ne!(original, cache.key(&project, 2).unwrap());
    project.scene.compositions[0].seed = 0;
    let mask = project.scene.compositions[0].layers[0]
        .mask
        .as_mut()
        .unwrap();
    let Content::Vector { shape } = &mut mask.content else {
        panic!("vector")
    };
    let rve_scene::VectorSource::Inline { path } = &mut shape.source else {
        panic!("inline")
    };
    path.commands[1] = rve_scene::vector::PathCommand::Line { to: [7.0, 0.0] };
    assert_ne!(original, cache.key(&project, 2).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn v5_project_migration_preserves_legacy_and_rejects_semantic_downgrades() {
    let root = sandbox();
    let mut value = document();
    value.as_object_mut().unwrap().remove("compositions");
    value["schema_version"] = json!(4);
    value["layers"] = json!([]);
    let old = open(&root, &value);
    let before = fs::read(&old.scene_path).unwrap();
    let new = migrate_project(&old.scene_path, &root.join("v5.json"), 5).unwrap();
    assert_eq!(new.scene.schema_version, 5);
    assert_eq!(new.scene.fps, old.scene.fps);
    assert_eq!(new.scene.layers, old.scene.layers);
    assert_eq!(fs::read(&old.scene_path).unwrap(), before);
    assert!(migrate_project(&new.scene_path, &root.join("v4.json"), 4).is_err());
    assert!(!root.join("v4.json").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn equal_local_frames_with_opposite_path_tangents_do_not_reuse_the_wrong_frame() {
    let root = sandbox();
    let mut value = document();
    value["layers"][0]["start_frame"] = json!(0);
    value["compositions"][0]["duration_frames"] = json!(10);
    value["compositions"][0]["layers"] = json!([{"id":"oriented","color":[1,1,1,1],
        "content":{"type":"rect","width":4,"height":2},"transform":{"x":6,"y":6},
        "motion_path":{"path":{"segments":[{"type":"line","start":[0,0],"end":[4,0]}]},
            "start_frame":0,"end_frame":4,"orient_to_path":true},
        "timeline":{"stages":[{"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,
            "duration_frames":5,"iterations":2,"direction":"alternate"},"stagger_index":0}]}}]);
    let project = open(&root, &value);
    let cache = FrameCache::new(&root, 100_000).unwrap();
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let forward = renderer.render(&project.scene, 2).unwrap();
    let reverse = renderer.render(&project.scene, 7).unwrap();
    let forward_key = cache.key(&project, 2).unwrap();
    let reverse_key = cache.key(&project, 7).unwrap();
    // Local frame/position agree, but path-facing rotation changes by 180 degrees.
    assert_ne!(forward.rgba, reverse.rgba);
    assert_ne!(forward_key, reverse_key);
    cache.store(&forward_key, &forward).unwrap();
    assert!(
        cache
            .load(&reverse_key, project.scene.width, project.scene.height)
            .unwrap()
            .is_none()
    );
    fs::remove_dir_all(root).unwrap();
}
