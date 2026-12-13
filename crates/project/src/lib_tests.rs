use super::*;
#[test]
fn recovery_hints_protect_existing_entries_but_never_bypass_scan_or_quota() {
    use super::*;
    let root = sandbox();
    let cache = FrameCache::new(&root, 2 * (48 + 4)).unwrap();
    let frame = Frame {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    };
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let c = "c".repeat(64);
    cache.store(&a, &frame).unwrap();
    cache.store(&b, &frame).unwrap();
    let mut protected = cache.recovery_keys().unwrap();
    assert_eq!(protected.len(), 2);
    assert!(!cache.store_protecting(&c, &frame, &protected).unwrap());
    assert!(cache.load(&a, 1, 1).unwrap().is_some());
    assert!(cache.load(&b, 1, 1).unwrap().is_some());
    protected.remove(&a);
    assert!(cache.store_protecting(&c, &frame, &protected).unwrap());
    assert!(cache.load(&a, 1, 1).unwrap().is_none());
    assert!(cache.load(&b, 1, 1).unwrap().is_some());
    assert!(cache.load(&c, 1, 1).unwrap().is_some());
    // A stale, unrelated initial hint can block every new write until the source ends.
    let stale = cache.recovery_keys().unwrap();
    assert!(!cache.store_protecting(&a, &frame, &stale).unwrap());
    assert!(cache.load(&a, 1, 1).unwrap().is_none());
    // A stale hint cannot conceal an externally inserted unsafe payload from the next scan.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("missing"), root.join(".rve/cache/unsafe.rgba"))
            .unwrap();
        assert!(cache.store_protecting(&a, &frame, &protected).is_err());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cache_stage_preserves_legacy_partials_and_unknown_private_files() {
    use super::*;
    let root = sandbox();
    let cache = FrameCache::new(&root, 4096).unwrap();
    let legacy = root.join(".rve/cache/.legacy.rgba.99-1.write.partial");
    fs::write(&legacy, b"unmarked legacy file").unwrap();
    let stages = root.join(".rve/cache/.staging");
    fs::create_dir(&stages).unwrap();
    let unknown = stages.join("user-data");
    fs::write(&unknown, b"preserve unknown data").unwrap();
    let frame = Frame {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    };
    cache.store(&format!("{:064x}", 1), &frame).unwrap();
    assert_eq!(fs::read(legacy).unwrap(), b"unmarked legacy file");
    assert_eq!(fs::read(unknown).unwrap(), b"preserve unknown data");
    assert!(
        !fs::read_dir(stages)
            .unwrap()
            .map(Result::unwrap)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rve-cache-frame-"))
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn cache_stage_rejects_symlink_parent_without_writing_its_target() {
    use super::*;
    let root = sandbox();
    let cache = FrameCache::new(&root, 4096).unwrap();
    let target = root.join("outside-cache-staging");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, root.join(".rve/cache/.staging")).unwrap();
    let frame = Frame {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    };
    assert!(cache.store(&format!("{:064x}", 1), &frame).is_err());
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn migrate_scene18_to_scene19_keeps_scopes_absent() {
    use super::*;
    let root = sandbox();
    let input = root.join("scene18.json");
    let output = root.join("scene19.json");
    let scene = json!({"schema_version":18,"name":"migration", "width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
        "fonts":[],"layers":[],"compositions":[{"id":"dormant","width":16,"height":16,
        "duration_frames":1,"background":[0,0,0,0],"layers":[]}]});
    let before = serde_json::to_vec(&scene).unwrap();
    fs::write(&input, &before).unwrap();
    let migrated = migrate_project(&input, &output, 19).unwrap();
    assert_eq!(fs::read(input).unwrap(), before);
    assert_eq!(migrated.scene.schema_version, 19);
    assert!(migrated.scene.font_scope.is_none());
    assert!(
        migrated
            .scene
            .compositions
            .iter()
            .all(|item| item.font_scope.is_none())
    );
    let persisted: serde_json::Value = serde_json::from_slice(&fs::read(output).unwrap()).unwrap();
    assert!(persisted.get("font_scope").is_none());
    assert!(persisted["compositions"][0].get("font_scope").is_none());
}
#[test]
fn scene19_cache_key_binds_font_scopes_to_each_owner() {
    use super::*;
    let root = sandbox();
    fs::write(root.join("font.ttf"), FONT).unwrap();
    let scene_path = root.join("scope-scene.json");
    let mut scene = json!({"schema_version":19,"name":"scope cache", "width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
        "fonts":[{"id":"a","path":"font.ttf","family":"Noto Sans"},
                 {"id":"b","path":"font.ttf","family":"Noto Sans"}],
        "font_scope":["a","b"],"layers":[
            {"id":"one","content":{"type":"composition","composition":"first"},"color":[1,1,1,1]},
            {"id":"two","content":{"type":"composition","composition":"second"},"color":[1,1,1,1]}],
        "compositions":[
            {"id":"first","width":16,"height":16,"duration_frames":1,"background":[0,0,0,0],"font_scope":["a"],
             "layers":[{"id":"text","content":{"type":"text","text":"A","font":"a","size":8,"max_width":16},"color":[1,1,1,1]}]},
            {"id":"second","width":16,"height":16,"duration_frames":1,"background":[0,0,0,0],"font_scope":["a","b"],
             "layers":[{"id":"text","content":{"type":"text","text":"A","font":"a","size":8,"max_width":16},"color":[1,1,1,1]}]} ]});
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let key = |scene: &serde_json::Value| {
        fs::write(&scene_path, serde_json::to_vec(scene).unwrap()).unwrap();
        cache.key(&Project::open(&scene_path).unwrap(), 0).unwrap()
    };
    let original = key(&scene);
    // The used scope set is unchanged by this exchange, but its ownership is not.
    scene["compositions"][0]["font_scope"] = json!(["a", "b"]);
    scene["compositions"][1]["font_scope"] = json!(["a"]);
    assert_ne!(original, key(&scene));
    scene["compositions"][0]["font_scope"] = json!(["a"]);
    scene["compositions"][1]["font_scope"] = json!(["a", "b"]);
    scene["font_scope"] = json!(["b", "a"]);
    // Neither visible owner inherits the root, so this edit has no pixels to invalidate.
    assert_eq!(original, key(&scene));
    scene["compositions"][0]
        .as_object_mut()
        .unwrap()
        .remove("font_scope");
    let inherited = key(&scene);
    scene["font_scope"] = json!(["a", "b"]);
    assert_ne!(inherited, key(&scene));
    // A dormant definition does not contribute its scope to the current frame.
    scene["compositions"].as_array_mut().unwrap().push(json!({
        "id":"dormant","width":16,"height":16,"duration_frames":1,
        "background":[0,0,0,0],"font_scope":["a"],"layers":[]
    }));
    let dormant = key(&scene);
    scene["compositions"][2]["font_scope"] = json!(["a", "b"]);
    assert_eq!(dormant, key(&scene));
}
#[test]
fn scoped_dependencies_track_order_and_used_bytes_only() {
    use super::*;
    let fonts = vec![
        rve_scene::FontAsset {
            id: "a".into(),
            path: "a.ttf".into(),
            family: "A".into(),
        },
        rve_scene::FontAsset {
            id: "b".into(),
            path: "b.ttf".into(),
            family: "B".into(),
        },
        rve_scene::FontAsset {
            id: "unused".into(),
            path: "c.ttf".into(),
            family: "C".into(),
        },
    ];
    let mut hashes = vec![
        ("a".into(), "1".into()),
        ("b".into(), "2".into()),
        ("unused".into(), "3".into()),
    ];
    let scope = BTreeSet::from([vec!["a".into(), "b".into()]]);
    let original = scoped_font_dependencies(&fonts, &hashes, &scope).unwrap();
    hashes[2].1 = "changed".into();
    assert_eq!(
        original,
        scoped_font_dependencies(&fonts, &hashes, &scope).unwrap()
    );
    hashes[0].1 = "changed".into();
    assert_ne!(
        original,
        scoped_font_dependencies(&fonts, &hashes, &scope).unwrap()
    );
    let reversed = BTreeSet::from([vec!["b".into(), "a".into()]]);
    assert_ne!(
        original.0,
        scoped_font_dependencies(&fonts, &hashes, &reversed)
            .unwrap()
            .0
    );
    hashes.clear();
    assert!(scoped_font_dependencies(&fonts, &hashes, &scope).is_err());
}
fn sandbox() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "rve-project-test-{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn cache_pressure_removes_only_the_oldest_entries_needed_for_reservation() {
    let root = sandbox();
    let frame = Frame {
        width: 4,
        height: 4,
        rgba: vec![127; 64],
    };
    let cache = FrameCache::new(&root, 1024).unwrap();
    let keys: Vec<_> = (0..5).map(|i| format!("{i:064x}")).collect();
    for (i, key) in keys.iter().enumerate() {
        cache.store(key, &frame).unwrap();
        // Independent timestamps make the intended eviction order explicit.
        fs::File::open(cache.path(key).unwrap())
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(100 + i as u64))
            .unwrap();
    }
    cache.evict(600, 1, None).unwrap();
    for (i, key) in keys.iter().enumerate() {
        assert_eq!(cache.path(key).unwrap().exists(), i >= 2);
    }
    assert_eq!(
        keys.iter()
            .filter(|key| cache.path(key).unwrap().exists())
            .count(),
        3
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cache_replacement_reserves_only_its_final_footprint() {
    let root = sandbox();
    let cache = FrameCache::new(&root, 224).unwrap();
    let keys = ["11".repeat(32), "22".repeat(32)];
    let original = Frame {
        width: 4,
        height: 4,
        rgba: vec![1; 64],
    };
    let replacement = Frame {
        width: 4,
        height: 4,
        rgba: vec![2; 64],
    };
    cache.store(&keys[0], &original).unwrap();
    cache.store(&keys[1], &original).unwrap();
    // Replacing either age of entry must not evict the other at a full quota.
    cache.store(&keys[1], &replacement).unwrap();
    assert_eq!(
        cache.load(&keys[0], 4, 4).unwrap().unwrap().rgba,
        original.rgba
    );
    assert_eq!(
        cache.load(&keys[1], 4, 4).unwrap().unwrap().rgba,
        replacement.rgba
    );
    cache.store(&keys[0], &replacement).unwrap();
    assert_eq!(
        cache.load(&keys[1], 4, 4).unwrap().unwrap().rgba,
        replacement.rgba
    );
    // A larger replacement still evicts another entry when the final size requires it.
    let larger = Frame {
        width: 4,
        height: 5,
        rgba: vec![3; 80],
    };
    cache.store(&keys[0], &larger).unwrap();
    assert!(cache.load(&keys[1], 4, 4).unwrap().is_none());
    assert_eq!(
        cache.load(&keys[0], 4, 5).unwrap().unwrap().rgba,
        larger.rgba
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cache_hits_refresh_recency_and_reserve_before_publishing() {
    let root = sandbox();
    let frame = Frame {
        width: 4,
        height: 4,
        rgba: vec![127; 64],
    };
    let cache = FrameCache::new(&root, 224).unwrap();
    let keys = ["11".repeat(32), "22".repeat(32), "33".repeat(32)];
    cache.store(&keys[0], &frame).unwrap();
    cache.store(&keys[1], &frame).unwrap();
    for (index, key) in keys[..2].iter().enumerate() {
        fs::File::open(cache.path(key).unwrap())
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(100 + index as u64),
            )
            .unwrap();
    }
    assert!(cache.load(&keys[0], 4, 4).unwrap().is_some());
    cache.store(&keys[2], &frame).unwrap();
    assert!(cache.load(&keys[0], 4, 4).unwrap().is_some());
    assert!(cache.load(&keys[1], 4, 4).unwrap().is_none());
    assert!(cache.load(&keys[2], 4, 4).unwrap().is_some());
    let bytes: u64 = fs::read_dir(root.join(".rve/cache"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "rgba")
        })
        .map(|entry| entry.metadata().unwrap().len())
        .sum();
    assert!(bytes <= 224);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn public_writes_reject_case_aliases_of_internal_names_before_creating_parents() {
    let root = sandbox();
    for path in [
        ".RVE-STAGING.LOCK",
        ".rVe/jobs/new/scene.json",
        ".RVE-BUNDLE-1-0.partial/output.mp4",
    ] {
        let destination = root.join(path);
        assert!(prepare_public_parent(&destination).is_err());
        assert!(!destination.exists());
    }
    assert!(create_project(&root.join(".RVE"), "flat-vector").is_err());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    let normal = root.join("ordinary/new/output.png");
    prepare_public_parent(&normal).unwrap();
    assert!(normal.parent().unwrap().is_dir());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn public_parent_creation_does_not_follow_an_alias_into_internal_storage() {
    let root = sandbox();
    fs::create_dir(root.join(".rve")).unwrap();
    std::os::unix::fs::symlink(root.join(".rve"), root.join("alias")).unwrap();
    let destination = root.join("alias/new/deeper/output.png");
    assert!(prepare_public_parent(&destination).is_err());
    assert!(!root.join(".rve/new").exists());
    assert!(create_project(&root.join("alias/new/project"), "flat-vector").is_err());
    assert!(!root.join(".rve/new").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn asset_snapshots_drive_rendering_and_precise_mask_cache_dependencies() {
    let root = sandbox();
    for (name, width, color) in [
        ("art", 16, "red"),
        ("mask", 8, "white"),
        ("later", 16, "blue"),
    ] {
        fs::write(root.join(format!("{name}.svg")),format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="{width}" height="16" fill="{color}"/></svg>"#)).unwrap();
    }
    let scene:Scene=serde_json::from_value(json!({"schema_version":2,"name":"snapshot","width":16,"height":16,
        "fps":{"numerator":60,"denominator":1},"duration_frames":10,"background":[0,0,0,0],"fonts":[],
        "assets":[{"id":"art","path":"art.svg","kind":"svg"},{"id":"mask","path":"mask.svg","kind":"svg"},{"id":"later","path":"later.svg","kind":"svg"}],
        "layers":[{"id":"main","content":{"type":"svg","asset":"art","width":16,"height":16},"color":[1,1,1,1],
            "mask":{"content":{"type":"svg","asset":"mask","width":16,"height":16}}},
            {"id":"later","start_frame":5,"content":{"type":"svg","asset":"later","width":16,"height":16},"color":[1,1,1,1]}]})).unwrap();
    let path = root.join("scene.json");
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let original = Project::open(&path).unwrap();
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let before = cache.key(&original, 0).unwrap();
    fs::write(root.join("later.svg"),r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="green"/></svg>"#).unwrap();
    let later_changed = Project::open(&path).unwrap();
    assert_eq!(cache.key(&later_changed, 0).unwrap(), before);
    assert_ne!(
        cache.key(&original, 7).unwrap(),
        cache.key(&later_changed, 7).unwrap()
    );
    fs::write(root.join("mask.svg"),r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="white"/></svg>"#).unwrap();
    let mask_changed = Project::open(&path).unwrap();
    assert_ne!(cache.key(&mask_changed, 0).unwrap(), before);
    let mut reordered = Project::open(&path).unwrap();
    reordered.scene.assets.reverse();
    reordered.media_asset_hashes.reverse();
    assert_eq!(
        cache.key(&mask_changed, 0).unwrap(),
        cache.key(&reordered, 0).unwrap()
    );
    // Construct after disk edits: the old renderer still consumes its original immutable bytes.
    let old_frame = rve_render::Renderer::new_with_inputs(
        &original.scene,
        original.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&original.scene, 0)
    .unwrap();
    let new_frame = rve_render::Renderer::new_with_inputs(
        &mask_changed.scene,
        mask_changed.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap()
    .render(&mask_changed.scene, 0)
    .unwrap();
    assert_eq!(old_frame.rgba[(8 * 16 + 12) * 4 + 3], 0);
    assert_eq!(new_frame.rgba[(8 * 16 + 12) * 4 + 3], 255);
    assert!(mask_changed.check_output(&root.join("mask.svg")).is_err());
    #[cfg(unix)]
    {
        fs::hard_link(root.join("mask.svg"), root.join("alias.png")).unwrap();
        assert!(mask_changed.check_output(&root.join("alias.png")).is_err());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scene34_migration_preserves_project_and_cache_tracks_anchor() {
    let root = sandbox();
    // This migration starts with a file from the frozen protocol.
    let source = create_agent_project(&root.join("project"), "flat-vector").unwrap();
    let original = Project::open(&source).unwrap();
    let output = source.with_file_name("v34.json");
    let mut migrated = migrate_project(&source, &output, 34).unwrap();
    assert_eq!(migrated.scene.schema_version, 34);
    assert_eq!(migrated.scene.layers, original.scene.layers);
    let cache = FrameCache::new(&original.root, 1024 * 1024).unwrap();
    migrated.scene.layers[0].transform.rotation_degrees = 30.0;
    let before = cache.key(&migrated, 0).unwrap();
    // A changed pivot changes the rendered layer and must invalidate frame cache entries.
    migrated.scene.layers[0].transform.anchor = Some([8.0, 4.0]);
    assert_ne!(cache.key(&migrated, 0).unwrap(), before);
    assert!(migrate_project(&output, &source.with_file_name("downgrade.json"), 33).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explicit_migration_preserves_v1_input_ids_time_and_rendered_frames() {
    let root = sandbox();
    let source = create_project(&root.join("project"), "flat-vector").unwrap();
    let v1:Scene=serde_json::from_value(json!({"schema_version":1,"name":"migration","width":64,"height":64,
        "fps":{"numerator":60000,"denominator":1001},"duration_frames":8,"background":[0.1,0.2,0.3,1],
        "fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}],
        "layers":[{"id":"circle","color":[1,0.2,0.1,0.5],"content":{"type":"circle","radius":12},"transform":{"x":18,"y":20},
            "animations":[{"property":"x","keyframes":[{"frame":0,"value":18},{"frame":8,"value":50}]}]},
            {"id":"label","color":[1,1,1,1],"content":{"type":"text","text":"v1 to v2","font":"sans","size":12,"max_width":60},"transform":{"x":2,"y":42}}]})).unwrap();
    let bytes = serde_json::to_vec_pretty(&v1).unwrap();
    fs::write(&source, &bytes).unwrap();
    let output = source.with_file_name("v2.json");
    let migrated = migrate_project(&source, &output, 2).unwrap();
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(migrated.scene.schema_version, 2);
    assert_eq!(
        migrated
            .scene
            .layers
            .iter()
            .map(|l| &l.id)
            .collect::<Vec<_>>(),
        v1.layers.iter().map(|l| &l.id).collect::<Vec<_>>()
    );
    assert_eq!(migrated.scene.fps, v1.fps);
    assert_eq!(migrated.scene.duration_frames, v1.duration_frames);
    let original = Project::open(&source).unwrap();
    let mut old_renderer = rve_render::Renderer::new_with_inputs(
        &original.scene,
        original.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    let mut new_renderer = rve_render::Renderer::new_with_inputs(
        &migrated.scene,
        migrated.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    for frame in [0, 3, 7] {
        assert_eq!(
            old_renderer.render(&original.scene, frame).unwrap().rgba,
            new_renderer.render(&migrated.scene, frame).unwrap().rgba
        );
    }
    assert!(migrate_project(&source, &source, 2).is_err());
    assert!(migrate_project(&source, &output, 2).is_err());
    assert!(migrate_project(&source, &root.join("moved.json"), 2).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn new_atomic_publication_never_overwrites_a_racing_destination() {
    let root = sandbox();
    let output = root.join("new.json");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let threads: Vec<_> = [b"first".to_vec(), b"second".to_vec()]
        .into_iter()
        .map(|data| {
            let output = output.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                atomic_write_new(&output, &data)
            })
        })
        .collect();
    let results = threads
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let data = fs::read(&output).unwrap();
    assert!(data == b"first" || data == b"second");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn projects_roundtrip_and_protect_inputs() {
    let root = sandbox();
    let scene = create_project(&root.join("demo"), "bauhaus").unwrap();
    let project = Project::open(&scene).unwrap();
    assert_eq!(project.scene.schema_version, rve_scene::SCHEMA_VERSION);
    assert_eq!(project.scene.duration_frames, 600);
    assert!(project.check_output(&scene).is_err());
    assert!(
        project
            .check_output(&project.root.join("assets/fonts/NotoSans-Regular.ttf"))
            .is_err()
    );
    assert!(safe_asset(&project.root, Path::new("../outside")).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn invalid_cache_cleanup_preserves_a_cooperative_replacement() {
    let root = sandbox();
    let cache = FrameCache::new(&root, 4096).unwrap();
    let key = "91".repeat(32);
    let frame = Frame {
        width: 2,
        height: 1,
        rgba: vec![7; 8],
    };
    let replacement = Frame {
        rgba: vec![19; 8],
        ..frame.clone()
    };
    let path = cache.path(&key).unwrap();
    let (expected, total) = frame_sizes(2, 1).unwrap();
    for truncated in [false, true] {
        cache.store(&key, &frame).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        if truncated {
            bytes.truncate(48);
        } else {
            bytes[48] ^= 1;
        }
        fs::write(&path, bytes).unwrap();
        let mut old = open_cache_payload(&path).unwrap();
        assert!(
            read_cache_frame(&mut old, 2, 1, expected)
                .unwrap()
                .is_none()
        );
        // Reproduce the read-to-cleanup race: a writer atomically replaces
        // the corrupt name while the reader still owns its old handle.
        cache.store(&key, &replacement).unwrap();
        cache
            .discard_invalid_payload(&path, 2, 1, expected, total)
            .unwrap();
        assert_eq!(
            cache.load(&key, 2, 1).unwrap().unwrap().rgba,
            replacement.rgba
        );
        drop(old);
    }
    fs::write(&path, b"corrupt").unwrap();
    cache
        .discard_invalid_payload(&path, 2, 1, expected, total)
        .unwrap();
    assert!(!path.exists());
    // A concurrent eviction is a harmless miss rather than a cleanup error.
    cache
        .discard_invalid_payload(&path, 2, 1, expected, total)
        .unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn invalid_cache_cleanup_rejects_a_substituted_symlink() {
    let root = sandbox();
    let cache = FrameCache::new(&root, 4096).unwrap();
    let path = cache.path(&"92".repeat(32)).unwrap();
    let target = root.join("preserved");
    fs::write(&target, b"preserve external bytes").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let (expected, total) = frame_sizes(2, 1).unwrap();
    // Cleanup must propagate an unsafe-path error rather than follow or
    // unlink a name substituted by an uncooperative filesystem mutator.
    assert!(
        cache
            .discard_invalid_payload(&path, 2, 1, expected, total)
            .is_err()
    );
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(target).unwrap(), b"preserve external bytes");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cache_payload_writer_preserves_wire_bytes_short_writes_and_failures() {
    let frame = Frame {
        width: 2,
        height: 1,
        rgba: vec![1, 2, 3, 255, 4, 5, 6, 127],
    };
    let mut expected = b"RVEFRM01".to_vec();
    expected.extend_from_slice(&2u32.to_le_bytes());
    expected.extend_from_slice(&1u32.to_le_bytes());
    expected.extend_from_slice(blake3::hash(&frame.rgba).as_bytes());
    expected.extend_from_slice(&frame.rgba);
    struct ShortWriter {
        bytes: Vec<u8>,
        fail_at: usize,
    }
    impl Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.bytes.len() == self.fail_at {
                return Err(std::io::Error::other("injected cache write failure"));
            }
            let count = bytes.len().min(3).min(self.fail_at - self.bytes.len());
            self.bytes.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = ShortWriter {
        bytes: Vec::new(),
        fail_at: usize::MAX,
    };
    write_cache_frame(&mut writer, &frame).unwrap();
    assert_eq!(writer.bytes, expected);
    // Failure in either the header or payload must prevent later publication.
    for fail_at in [0, 47, 48, 51] {
        let mut writer = ShortWriter {
            bytes: Vec::new(),
            fail_at,
        };
        assert!(write_cache_frame(&mut writer, &frame).is_err());
        assert_eq!(writer.bytes, expected[..fail_at]);
    }
}

#[test]
fn cache_payload_reader_preserves_exact_size_checksum_and_io_failures() {
    let pixels = vec![32u8, 64, 128, 255];
    let mut bytes = b"RVEFRM01".to_vec();
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(blake3::hash(&pixels).as_bytes());
    bytes.extend_from_slice(&pixels);
    let frame = read_cache_frame(&mut std::io::Cursor::new(&bytes), 1, 1, 4)
        .unwrap()
        .unwrap();
    assert_eq!(frame.rgba, pixels);
    // Simulate mutations after descriptor metadata passed the size check.
    for end in [0, 47, 48, 51] {
        assert!(
            read_cache_frame(&mut std::io::Cursor::new(&bytes[..end]), 1, 1, 4)
                .unwrap()
                .is_none()
        );
    }
    let mut overlong = bytes.clone();
    overlong.push(0);
    assert!(
        read_cache_frame(&mut std::io::Cursor::new(overlong), 1, 1, 4)
            .unwrap()
            .is_none()
    );
    let mut corrupt = bytes.clone();
    corrupt[48] ^= 1;
    assert!(
        read_cache_frame(&mut std::io::Cursor::new(corrupt), 1, 1, 4)
            .unwrap()
            .is_none()
    );
    assert!(
        read_cache_frame(&mut std::io::Cursor::new(&bytes), 2, 1, 4)
            .unwrap()
            .is_none()
    );
    struct FailAfterHeader(std::io::Cursor<Vec<u8>>);
    impl Read for FailAfterHeader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.0.position() >= 48 {
                return Err(std::io::Error::other("injected payload read failure"));
            }
            self.0.read(out)
        }
    }
    // Transient device errors must remain errors, rather than corruption misses.
    assert!(read_cache_frame(&mut FailAfterHeader(std::io::Cursor::new(bytes)), 1, 1, 4).is_err());
}

#[test]
fn cache_checks_corruption_and_effective_frame_state() {
    let root = sandbox();
    let scene = create_project(&root.join("demo"), "flat-vector").unwrap();
    let mut project = Project::open(&scene).unwrap();
    let cache = FrameCache::new(&project.root, 1000).unwrap();
    let key = cache.key(&project, 300).unwrap();
    let frame = Frame {
        width: 1,
        height: 1,
        rgba: vec![32, 64, 128, 255],
    };
    cache.store(&key, &frame).unwrap();
    assert_eq!(cache.load(&key, 1, 1).unwrap().unwrap().rgba, frame.rgba);
    fs::write(cache.path(&key).unwrap(), b"corrupted").unwrap();
    assert!(cache.load(&key, 1, 1).unwrap().is_none());
    project.scene.layers[0].start_frame = 400;
    let inactive = cache.key(&project, 300).unwrap();
    project.scene.layers[0].color = [0.0; 4];
    assert_eq!(cache.key(&project, 300).unwrap(), inactive);
    assert_ne!(cache.key(&project, 450).unwrap(), inactive);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn symlink_asset_escape_is_rejected() {
    let root = sandbox();
    fs::create_dir(root.join("project")).unwrap();
    fs::write(root.join("secret"), b"outside").unwrap();
    std::os::unix::fs::symlink(root.join("secret"), root.join("project/link")).unwrap();
    assert!(safe_asset(&root.join("project"), Path::new("link")).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn oversized_cache_is_invalidated_and_dimensions_are_checked() {
    let root = sandbox();
    let cache = FrameCache::new(&root, 1_000).unwrap();
    let key = "a".repeat(64);
    let file = cache.path(&key).unwrap();
    fs::File::create(&file).unwrap().set_len(1_048_576).unwrap();
    assert!(cache.load(&key, 1, 1).unwrap().is_none());
    assert!(!file.exists());
    let frame = Frame {
        width: 1,
        height: 1,
        rgba: vec![10, 20, 30, 255],
    };
    cache.store(&key, &frame).unwrap();
    let mut data = fs::read(&file).unwrap();
    data[48] ^= 1;
    fs::write(&file, data).unwrap();
    assert!(cache.load(&key, 1, 1).unwrap().is_none());
    cache.store(&key, &frame).unwrap();
    assert_eq!(cache.load(&key, 1, 1).unwrap().unwrap().rgba, frame.rgba);
    assert!(
        cache
            .store(
                &key,
                &Frame {
                    width: u32::MAX,
                    height: u32::MAX,
                    rgba: vec![]
                }
            )
            .is_err()
    );
    assert!(cache.load(&key, u32::MAX, u32::MAX).is_err());
    assert!(
        cache
            .store(
                &key,
                &Frame {
                    width: 0,
                    height: 1,
                    rgba: vec![]
                }
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn cache_payload_open_rejects_symlinks_and_does_not_block_on_fifo() {
    use std::os::unix::fs::symlink;
    let root = sandbox();
    let target = root.join("target");
    fs::write(&target, b"untouched").unwrap();
    let link = root.join("link");
    symlink(&target, &link).unwrap();
    // Exercise the open itself, independently of the earlier path metadata check.
    assert!(open_cache_payload(&link).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    let fifo = root.join("fifo");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
    let file = open_cache_payload(&fifo).unwrap();
    assert!(!file.metadata().unwrap().is_file());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn cache_writer_lock_open_rejects_raced_symlink_and_fifo() {
    use std::os::unix::fs::symlink;
    let root = sandbox();
    let cache = FrameCache::new(&root, 4096).unwrap();
    let lock = root.join(".rve/cache/.write.lock");
    let target = root.join("target");
    fs::write(&target, b"untouched").unwrap();

    // Exercise the open after replacement, independently of path preflight.
    symlink(&target, &lock).unwrap();
    assert!(open_cache_writer_lock(&lock).is_err());
    assert!(cache.writer_lock().is_err());
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    fs::remove_file(&lock).unwrap();

    nix::unistd::mkfifo(
        &lock,
        nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
    )
    .unwrap();
    assert!(open_cache_writer_lock(&lock).is_err());
    assert!(cache.writer_lock().is_err());
    fs::remove_file(&lock).unwrap();

    // Normal cache publication still works after the rejected replacements.
    let frame = Frame {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    };
    let key = "a".repeat(64);
    cache.store(&key, &frame).unwrap();
    assert_eq!(cache.load(&key, 1, 1).unwrap().unwrap().rgba, frame.rgba);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cache_writer_lock_still_serializes_writers() {
    use std::sync::mpsc;
    use std::time::Duration;
    let root = sandbox();
    let cache = FrameCache::new(&root, 4096).unwrap();
    let first = cache.writer_lock().unwrap();
    let other_root = root.clone();
    let (started_tx, started_rx) = mpsc::channel();
    let (acquired_tx, acquired_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let cache = FrameCache::new(&other_root, 4096).unwrap();
        started_tx.send(()).unwrap();
        let _second = cache.writer_lock().unwrap();
        acquired_tx.send(()).unwrap();
    });
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    // A second writer cannot acquire the same lock until its owner releases it.
    assert!(
        acquired_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err()
    );
    drop(first);
    acquired_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.join().unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn cache_special_file_opens_do_not_acquire_controlling_terminal() {
    use std::process::Command;
    const MODE: &str = "RVE_CACHE_TTY_TEST_MODE";
    const DEVICE: &str = "RVE_CACHE_TTY_TEST_DEVICE";
    if let Ok(mode) = std::env::var(MODE) {
        // Each child creates a fresh session so the control can acquire a tty.
        nix::unistd::setsid().unwrap();
        assert!(fs::File::open("/dev/tty").is_err());
        let device = PathBuf::from(std::env::var_os(DEVICE).unwrap());
        match mode.as_str() {
            "payload" => {
                assert!(
                    !open_cache_payload(&device)
                        .unwrap()
                        .metadata()
                        .unwrap()
                        .is_file()
                );
            }
            "writer" => assert!(open_cache_writer_lock(&device).is_err()),
            "control" => {
                let _file = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&device)
                    .unwrap();
            }
            _ => panic!("unknown terminal test mode"),
        }
        let has_tty = fs::File::open("/dev/tty").is_ok();
        assert_eq!(has_tty, mode == "control");
        return;
    }

    let pair = nix::pty::openpty(None, None).unwrap();
    let device = nix::unistd::ttyname(&pair.slave).unwrap();
    // A separate child per mode prevents one acquisition from affecting another.
    for mode in ["control", "payload", "writer"] {
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::cache_special_file_opens_do_not_acquire_controlling_terminal",
                "--nocapture",
            ])
            .env(MODE, mode)
            .env(DEVICE, &device)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn cache_symlink_ancestors_are_rejected_before_writing_outside() {
    use std::os::unix::fs::symlink;
    let root = sandbox();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    symlink(&outside, project.join(".rve")).unwrap();
    assert!(FrameCache::new(&project, 1_000).is_err());
    assert!(!outside.join("cache").exists());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(project.join(".rve")).unwrap();
    fs::create_dir(project.join(".rve")).unwrap();
    symlink(&outside, project.join(".rve/cache")).unwrap();
    assert!(FrameCache::new(&project, 1_000).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(project.join(".rve/cache")).unwrap();
    let cache = FrameCache::new(&project, 1_000).unwrap();
    fs::rename(project.join(".rve"), project.join("old-rve")).unwrap();
    symlink(&outside, project.join(".rve")).unwrap();
    assert!(
        cache
            .store(
                &"a".repeat(64),
                &Frame {
                    width: 1,
                    height: 1,
                    rgba: vec![0; 4]
                }
            )
            .is_err()
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_creation_never_replaces_existing_destinations() {
    let root = sandbox();
    let existing = root.join("existing");
    fs::create_dir(&existing).unwrap();
    assert!(create_project(&existing, "bauhaus").is_err());
    assert_eq!(fs::read_dir(&existing).unwrap().count(), 0);
    let destination = root.join("concurrent");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let destination = destination.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                create_project(&destination, "bauhaus")
            })
        })
        .collect();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(Project::open(&destination.join("scene.json")).is_ok());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn output_aliases_cannot_overwrite_font_or_scene_inputs() {
    let root = sandbox();
    let path = create_project(&root.join("project"), "bauhaus").unwrap();
    let project = Project::open(&path).unwrap();
    let font_alias = root.join("font-alias.mp4");
    fs::hard_link(
        project.root.join("assets/fonts/NotoSans-Regular.ttf"),
        &font_alias,
    )
    .unwrap();
    assert!(project.check_output(&font_alias).is_err());
    let scene_alias = root.join("scene-alias.mp4");
    fs::hard_link(&path, &scene_alias).unwrap();
    assert!(project.check_output(&scene_alias).is_err());
    let font_link = root.join("font-link.mp4");
    std::os::unix::fs::symlink(
        project.root.join("assets/fonts/NotoSans-Regular.ttf"),
        &font_link,
    )
    .unwrap();
    assert!(project.check_output(&font_link).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn font_aggregate_budget_and_cache_fallback_dependencies() {
    let root = sandbox();
    let path = create_project(&root.join("project"), "bauhaus").unwrap();
    let mut project = Project::open(&path).unwrap();
    let fallback_path = project.scene.fonts[0].path.clone();
    let fallback_family = project.scene.fonts[0].family.clone();
    project.scene.fonts.push(rve_scene::FontAsset {
        id: "fallback".into(),
        family: fallback_family,
        path: fallback_path,
    });
    fs::write(&path, serde_json::to_vec(&project.scene).unwrap()).unwrap();
    project = Project::open(&path).unwrap();
    let cache = FrameCache::new(&project.root, 1_000).unwrap();
    let text_key = cache.key(&project, 0).unwrap();
    project
        .asset_hashes
        .iter_mut()
        .find(|(id, _)| id == "fallback")
        .unwrap()
        .1 = "changed".into();
    assert_ne!(cache.key(&project, 0).unwrap(), text_key);
    for layer in &mut project.scene.layers {
        if matches!(layer.content, Content::Text { .. }) {
            layer.start_frame = 1;
        }
    }
    let shape_key = cache.key(&project, 0).unwrap();
    // Cache state now shares validated scene evaluation; remove unused declarations before fonts.
    project
        .scene
        .layers
        .retain(|layer| !matches!(layer.content, Content::Text { .. }));
    project.asset_hashes.clear();
    project.scene.fonts.clear();
    // A declaration edit captures new matching inputs; stale maps are not a valid prepared snapshot.
    fs::write(&path, serde_json::to_vec(&project.scene).unwrap()).unwrap();
    project = Project::open(&path).unwrap();
    assert_eq!(cache.key(&project, 0).unwrap(), shape_key);
    let limits = ResourceLimits {
        max_font_bytes: 4,
        ..ResourceLimits::default()
    };
    for id in ["first", "second", "third"] {
        fs::write(project.root.join(id), b"abc").unwrap();
        project.scene.fonts.push(rve_scene::FontAsset {
            id: id.into(),
            family: id.into(),
            path: id.into(),
        });
    }
    project.scene.layers.clear();
    fs::write(project.root.join("third"), b"large").unwrap();
    assert!(RendererInputs::load_with_limits(&project.scene, &project.root, &limits).is_err());
    project.scene.fonts.pop();
    assert_eq!(
        RendererInputs::load_with_limits(&project.scene, &project.root, &limits)
            .unwrap()
            .font_bytes
            .len(),
        2
    );
    fs::write(project.root.join("first"), b"").unwrap();
    assert!(RendererInputs::load_with_limits(&project.scene, &project.root, &limits).is_err());
    // Aggregate limits are independent of the per-file limit; three maximum fonts exceed 64 MiB.
    let defaults = ResourceLimits::default();
    for id in ["first", "second", "third"] {
        let file = fs::File::create(project.root.join(id)).unwrap();
        file.set_len(defaults.max_font_bytes).unwrap();
    }
    project.scene.fonts.push(rve_scene::FontAsset {
        id: "third".into(),
        family: "third".into(),
        path: "third".into(),
    });
    assert!(RendererInputs::load_with_limits(&project.scene, &project.root, &defaults).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_exclusive_write_preserves_preexisting_temporary_file() {
    let root = sandbox();
    let temporary = root.join("already-owned.partial");
    let output = root.join("output.json");
    fs::write(&temporary, b"owned by another writer").unwrap();
    assert!(atomic_write_with_temporary(&output, &temporary, b"new data").is_err());
    assert_eq!(fs::read(&temporary).unwrap(), b"owned by another writer");
    assert!(!output.exists());
    fs::remove_dir_all(root).unwrap();
}
