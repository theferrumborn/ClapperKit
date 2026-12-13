// Inspect must provide a portable, hash-matched edit snapshot without exposing admitted asset bytes.
use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn inspection_output_embeds_exact_frozen_version_contracts_with_resolvable_isolated_refs() {
    let schema = serde_json::to_value(schemars::schema_for!(ProjectInspection)).unwrap();
    let branches = schema["properties"]["document"]["oneOf"]
        .as_array()
        .unwrap();
    // The agent protocol remains frozen even as direct engine schemas advance.
    assert_eq!(MAX_AGENT_SCENE_VERSION, 18);
    assert_eq!(branches.len(), MAX_AGENT_SCENE_VERSION as usize);
    let contracts = [
        include_str!("../../../schema/scene-v1.schema.json"),
        include_str!("../../../schema/scene-v2.schema.json"),
        include_str!("../../../schema/scene-v3.schema.json"),
        include_str!("../../../schema/scene-v4.schema.json"),
        include_str!("../../../schema/scene-v5.schema.json"),
        include_str!("../../../schema/scene-v6.schema.json"),
        include_str!("../../../schema/scene-v7.schema.json"),
        include_str!("../../../schema/scene-v8.schema.json"),
        include_str!("../../../schema/scene-v9.schema.json"),
        include_str!("../../../schema/scene-v10.schema.json"),
        include_str!("../../../schema/scene-v11.schema.json"),
        include_str!("../../../schema/scene-v12.schema.json"),
        include_str!("../../../schema/scene-v13.schema.json"),
        include_str!("../../../schema/scene-v14.schema.json"),
        include_str!("../../../schema/scene-v15.schema.json"),
        include_str!("../../../schema/scene-v16.schema.json"),
        include_str!("../../../schema/scene-v17.schema.json"),
        include_str!("../../../schema/scene-v18.schema.json"),
    ];
    let expected_contracts = contracts
        .into_iter()
        .map(|contract| serde_json::from_str::<serde_json::Value>(contract).unwrap())
        .collect::<Vec<_>>();
    // Every branch is checked against its independent versioned contract.
    assert_eq!(expected_contracts.len(), branches.len());
    for (index, expected) in expected_contracts
        .into_iter()
        .take(MAX_AGENT_SCENE_VERSION as usize)
        .enumerate()
    {
        let version = index + 1;
        let prefix = format!("#/$defs/ReadableSceneV{version}");
        assert_eq!(branches[index]["$ref"], prefix);
        let mut embedded = schema.pointer(&prefix[1..]).unwrap().clone();
        assert!(embedded.get("$id").is_none());
        assert!(embedded.get("$schema").is_none());
        assert_eq!(embedded["properties"]["schema_version"]["const"], version);
        assert_eq!(embedded["properties"]["schema_version"]["minimum"], version);
        assert_eq!(embedded["properties"]["schema_version"]["maximum"], version);
        restore_refs_and_assert_targets(&schema, &mut embedded, &prefix);
        embedded["$id"] = expected["$id"].clone();
        embedded["$schema"] = expected["$schema"].clone();
        // Published equality and isolated reference targets prevent cross-version widening.
        assert_eq!(
            embedded, expected,
            "inspection changed scene version {version}"
        );
    }
}

fn restore_refs_and_assert_targets(
    root: &serde_json::Value,
    value: &mut serde_json::Value,
    prefix: &str,
) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(reference) = object.get_mut("$ref") {
                let text = reference.as_str().unwrap();
                assert!(
                    text.starts_with(prefix),
                    "reference escaped its version: {text}"
                );
                assert!(
                    root.pointer(&text[1..]).is_some(),
                    "unresolved reference: {text}"
                );
                *reference = format!("#{}", text.strip_prefix(prefix).unwrap()).into();
            }
            for child in object.values_mut() {
                restore_refs_and_assert_targets(root, child, prefix);
            }
        }
        serde_json::Value::Array(array) => {
            for child in array {
                restore_refs_and_assert_targets(root, child, prefix);
            }
        }
        _ => {}
    }
}

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "inspection-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn engine(&self) -> Engine {
        Engine::open(&self.0, AgentLimits::default()).unwrap()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn document() -> Scene {
    serde_json::from_value(json!({"schema_version":6,"name":"Unannounced author document",
        "width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":3,
        "background":[0,0,0,1],"fonts":[],
        "camera":{"position":[16,16,-1000],"projection":{"type":"orthographic","pixels_per_unit":1},"near":1,"far":3000},
        "layers":[{"id":"unknown-instance","color":[1,1,1,1],"content":{"type":"composition","composition":"unknown-card"}}],
        "compositions":[{"id":"unknown-card","width":32,"height":32,"duration_frames":3,"background":[0,0,0,0],
        "camera":{"position":[16,16,-1000],"projection":{"type":"perspective","focal_length_px":1000},"near":1,"far":3000},
        "layers":[{"id":"unknown-disc","color":[1,0,0,1],"transform":{"x":16,"y":16},"content":{"type":"circle","radius":5}}]}]})).unwrap()
}

#[test]
#[cfg(unix)]
fn two_managed_instances_preserve_host_edits_and_detach_without_source() {
    let root = Root::new();
    fs::create_dir_all(root.0.join("assets/fonts")).unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf"),
        root.0.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let engine = root.engine();
    let first: RecipeBuild = serde_json::from_value(json!({
        "definition":serde_json::from_str::<serde_json::Value>(include_str!("../../../presets/recipes/held-ink-v1.json")).unwrap(),
        "request":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.request.json")).unwrap()
    })).unwrap();
    let mut second = first.clone();
    second.request.instance_id = "another-instance".into();
    let mut host = rve_project::style::compile(&first.definition, &first.request)
        .unwrap()
        .scene;
    host.schema_version = 18;
    host.authoring = None;
    host.authoring_instances.clear();
    host.layers.clear();
    host.compositions.clear();
    let scene_path = PathBuf::from("instances.json");
    let created = engine
        .add_scene(AddScene {
            scene: scene_path.clone(),
            document: host,
        })
        .unwrap();
    let request = |expected_hash: String, authoring| {
        ApplyStyleView::Instances(Box::new(ManagedInstanceRequest {
            scene: scene_path.clone(),
            expected_hash,
            authoring_version: 2,
            authoring,
        }))
    };
    let first_added = engine
        .apply_style_view(request(
            created.content_hash,
            ManagedInstanceAction::AttachInstance {
                recipe: Box::new(first.clone()),
            },
        ))
        .unwrap();
    let second_added = engine
        .apply_style_view(request(
            first_added.content_hash,
            ManagedInstanceAction::AttachInstance {
                recipe: Box::new(second.clone()),
            },
        ))
        .unwrap();
    let mut scene: Scene =
        serde_json::from_slice(&fs::read(root.0.join(&scene_path)).unwrap()).unwrap();
    assert_eq!(scene.authoring_instances.len(), 2);
    // A forged A receipt pointing to valid B source must never redirect a request to B.
    let original_a_hash = scene.authoring_instances[0].storage_hash.clone();
    scene.authoring_instances[0].storage_hash = scene.authoring_instances[1].storage_hash.clone();
    let forged = engine
        .update_scene(UpdateScene {
            scene: scene_path.clone(),
            expected_hash: second_added.content_hash,
            document: scene.clone(),
        })
        .unwrap();
    let before_redirect = fs::read(root.0.join(&scene_path)).unwrap();
    let sources_before = fs::read_dir(root.0.join(".rve/recipes")).unwrap().count();
    let mut redirected = second.clone();
    redirected.request.theme.get_mut("accent").unwrap()[0] = 0.375;
    let error = engine
        .apply_style_view(request(
            forged.content_hash.clone(),
            ManagedInstanceAction::ComposeInstance {
                instance_id: first.request.instance_id.clone(),
                recipe: Box::new(redirected),
            },
        ))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(fs::read(root.0.join(&scene_path)).unwrap(), before_redirect);
    assert_eq!(
        fs::read_dir(root.0.join(".rve/recipes")).unwrap().count(),
        sources_before
    );
    scene.authoring_instances[0].storage_hash = original_a_hash;
    let restored = engine
        .update_scene(UpdateScene {
            scene: scene_path.clone(),
            expected_hash: forged.content_hash,
            document: scene.clone(),
        })
        .unwrap();
    // A correct A source with a replacement naming B is also an identity conflict.
    let before_wrong_replacement = fs::read(root.0.join(&scene_path)).unwrap();
    let error = engine
        .apply_style_view(request(
            restored.content_hash.clone(),
            ManagedInstanceAction::ComposeInstance {
                instance_id: first.request.instance_id.clone(),
                recipe: Box::new(second.clone()),
            },
        ))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(
        fs::read(root.0.join(&scene_path)).unwrap(),
        before_wrong_replacement
    );
    assert_eq!(
        fs::read_dir(root.0.join(".rve/recipes")).unwrap().count(),
        sources_before
    );
    // Insert a user-owned layer before either instance; it must survive recomposition.
    let mut outside = scene.layers[0].clone();
    outside.id = "outside-user-layer".into();
    outside.content = rve_scene::Content::Circle { radius: 5.0 };
    scene.layers.insert(0, outside.clone());
    let with_user = engine
        .update_scene(UpdateScene {
            scene: scene_path.clone(),
            expected_hash: restored.content_hash,
            document: scene,
        })
        .unwrap();
    let mut changed = first.clone();
    changed.request.theme.get_mut("accent").unwrap()[0] = 0.125;
    let composed = engine
        .apply_style_view(request(
            with_user.content_hash.clone(),
            ManagedInstanceAction::ComposeInstance {
                instance_id: first.request.instance_id.clone(),
                recipe: Box::new(changed.clone()),
            },
        ))
        .unwrap();
    let mut scene: Scene =
        serde_json::from_slice(&fs::read(root.0.join(&scene_path)).unwrap()).unwrap();
    assert_eq!(scene.layers[0], outside);
    assert_eq!(scene.authoring_instances.len(), 2);
    assert_eq!(
        scene.authoring_instances[1].instance_id,
        second.request.instance_id
    );
    let stale = engine
        .apply_style_view(request(
            with_user.content_hash,
            ManagedInstanceAction::DetachInstance {
                instance_id: first.request.instance_id.clone(),
            },
        ))
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::Conflict);
    // An owned subtree change stays renderable, but must not be silently overwritten.
    scene.compositions[0].layers[0].transform.x += 1.0;
    let manually_edited = engine
        .update_scene(UpdateScene {
            scene: scene_path.clone(),
            expected_hash: composed.content_hash,
            document: scene.clone(),
        })
        .unwrap();
    let before_conflict = fs::read(root.0.join(&scene_path)).unwrap();
    let conflict = engine
        .apply_style_view(request(
            manually_edited.content_hash.clone(),
            ManagedInstanceAction::ComposeInstance {
                instance_id: first.request.instance_id.clone(),
                recipe: Box::new(changed),
            },
        ))
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::Conflict);
    assert_eq!(fs::read(root.0.join(&scene_path)).unwrap(), before_conflict);
    let hash = scene.authoring_instances[0].storage_hash.clone();
    fs::remove_file(root.0.join(".rve/recipes").join(format!("{hash}.json"))).unwrap();
    let detached = engine
        .apply_style_view(request(
            manually_edited.content_hash,
            ManagedInstanceAction::DetachInstance {
                instance_id: first.request.instance_id.clone(),
            },
        ))
        .unwrap();
    let after: Scene =
        serde_json::from_slice(&fs::read(root.0.join(&scene_path)).unwrap()).unwrap();
    assert_eq!(after.authoring_instances.len(), 1);
    assert_eq!(after.layers, scene.layers);
    assert_eq!(after.compositions, scene.compositions);
    let wrong_version = ApplyStyleView::Instances(Box::new(ManagedInstanceRequest {
        scene: scene_path,
        expected_hash: detached.content_hash,
        authoring_version: 1,
        authoring: ManagedInstanceAction::DetachInstance {
            instance_id: second.request.instance_id,
        },
    }));
    assert_eq!(
        engine.apply_style_view(wrong_version).unwrap_err().code,
        ErrorCode::InvalidRequest
    );
}

#[test]
#[cfg(unix)]
fn managed_recipe_create_recompose_conflict_attach_and_detach() {
    let root = Root::new();
    fs::create_dir_all(root.0.join("assets/fonts")).unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf"),
        root.0.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let engine = root.engine();
    let recipe: RecipeBuild = serde_json::from_value(json!({
        "definition":serde_json::from_str::<serde_json::Value>(include_str!("../../../presets/recipes/held-ink-v1.json")).unwrap(),
        "request":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.request.json")).unwrap(),
        "boil":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.boil.json")).unwrap()
    })).unwrap();
    let built = engine
        .add_scene_view(AddSceneView {
            scene: "managed.json".into(),
            document: None,
            recipe: Some(recipe.clone()),
            persist_source: false,
            managed: true,
        })
        .unwrap();
    let old_hash = built.storage_hash.unwrap();
    let original = fs::read(root.0.join("managed.json")).unwrap();
    let held = engine.operations.lock().unwrap();
    let started = std::time::Instant::now();
    let cancelled = engine.apply_style_view_cancellable(
        ApplyStyleView::Managed(Box::new(ManagedStyleRequest {
            authoring_version: 1,
            scene: "managed.json".into(),
            expected_hash: built.project.content_hash.clone(),
            authoring: ManagedStyleAction::Detach,
        })),
        || started.elapsed() >= std::time::Duration::from_millis(50),
    );
    drop(held);
    assert_eq!(cancelled.unwrap_err().code, ErrorCode::Cancelled);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(fs::read(root.0.join("managed.json")).unwrap(), original);
    let mut oversized = recipe.clone();
    oversized.request.name = "\\".repeat(150_000);
    let source_count = fs::read_dir(root.0.join(".rve/recipes")).unwrap().count();
    let error = engine
        .apply_style_view(ApplyStyleView::Managed(Box::new(ManagedStyleRequest {
            authoring_version: 1,
            scene: "managed.json".into(),
            expected_hash: built.project.content_hash.clone(),
            authoring: ManagedStyleAction::Compose {
                recipe: Box::new(oversized),
            },
        })))
        .unwrap_err();
    // Scene validation may reject the oversized name even before reply-budget admission.
    assert!(matches!(
        error.code,
        ErrorCode::Capacity | ErrorCode::InvalidRequest
    ));
    assert_eq!(fs::read(root.0.join("managed.json")).unwrap(), original);
    assert_eq!(
        fs::read_dir(root.0.join(".rve/recipes")).unwrap().count(),
        source_count
    );
    let mut changed = recipe.clone();
    changed.request.name = "Recomposed title".into();
    let recompose = |expected_hash, recipe| {
        ApplyStyleView::Managed(Box::new(ManagedStyleRequest {
            authoring_version: 1,
            scene: "managed.json".into(),
            expected_hash,
            authoring: ManagedStyleAction::Compose {
                recipe: Box::new(recipe),
            },
        }))
    };
    let updated = engine
        .apply_style_view(recompose(
            built.project.content_hash.clone(),
            changed.clone(),
        ))
        .unwrap();
    assert_eq!(updated.schema_version, 17);
    let info = engine
        .inspect_project_view(InspectProject {
            scene: "managed.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    let scene = info.document.unwrap();
    let new_hash = scene.authoring.as_ref().unwrap().storage_hash.clone();
    assert_ne!(new_hash, old_hash);
    assert!(
        root.0
            .join(".rve/recipes")
            .join(format!("{new_hash}.json"))
            .exists()
    );
    // Manual edits stay renderable, but composing them away is rejected.
    let mut edited = scene.clone();
    edited.name = "manual edit".into();
    let edited = engine
        .update_scene(UpdateScene {
            scene: "managed.json".into(),
            expected_hash: updated.content_hash,
            document: edited,
        })
        .unwrap();
    let before = fs::read(root.0.join("managed.json")).unwrap();
    let error = engine
        .apply_style_view(recompose(edited.content_hash.clone(), changed))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(fs::read(root.0.join("managed.json")).unwrap(), before);
    fs::remove_file(root.0.join(".rve/recipes").join(format!("{new_hash}.json"))).unwrap();
    let detached = engine
        .apply_style_view(ApplyStyleView::Managed(Box::new(ManagedStyleRequest {
            authoring_version: 1,
            scene: "managed.json".into(),
            expected_hash: edited.content_hash,
            authoring: ManagedStyleAction::Detach,
        })))
        .unwrap();
    let detached_scene = engine
        .inspect_project_view(InspectProject {
            scene: "managed.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap()
        .document
        .unwrap();
    assert_eq!(detached_scene.name, "manual edit");
    assert!(detached_scene.authoring.is_none());
    assert_eq!(detached.schema_version, 17);
    // The original unmanaged compile can be attached to the independently retained source.
    let plain = engine
        .add_scene_view(AddSceneView {
            scene: "plain.json".into(),
            document: None,
            recipe: Some(recipe),
            persist_source: false,
            managed: false,
        })
        .unwrap();
    let attached = engine
        .apply_style_view(ApplyStyleView::Managed(Box::new(ManagedStyleRequest {
            authoring_version: 1,
            scene: "plain.json".into(),
            expected_hash: plain.project.content_hash,
            authoring: ManagedStyleAction::Attach {
                storage_hash: old_hash,
            },
        })))
        .unwrap();
    assert_eq!(attached.schema_version, 17);
}

#[cfg(unix)]
fn managed_transaction_recipe(parent: &Path) -> RecipeBuild {
    fs::create_dir_all(parent.join("assets/fonts")).unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf"),
        parent.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    serde_json::from_value(json!({
        "definition": serde_json::from_str::<serde_json::Value>(include_str!("../../../presets/recipes/held-ink-v1.json")).unwrap(),
        "request": serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.request.json")).unwrap(),
        "boil": serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.boil.json")).unwrap()
    })).unwrap()
}

#[cfg(unix)]
fn managed_compose_request(
    scene: &str,
    expected_hash: &str,
    recipe: RecipeBuild,
) -> ApplyStyleView {
    ApplyStyleView::Managed(Box::new(ManagedStyleRequest {
        authoring_version: 1,
        scene: scene.into(),
        expected_hash: expected_hash.into(),
        authoring: ManagedStyleAction::Compose {
            recipe: Box::new(recipe),
        },
    }))
}

#[test]
#[cfg(unix)]
fn competing_managed_composes_from_independent_roots_publish_only_one_source_and_scene() {
    let root = Root::new();
    let project = root.0.join("nested");
    let recipe = managed_transaction_recipe(&project);
    let outer = root.engine();
    let built = outer
        .add_scene_view(AddSceneView {
            scene: "nested/managed.json".into(),
            document: None,
            recipe: Some(recipe.clone()),
            persist_source: false,
            managed: true,
        })
        .unwrap();
    let inner = Engine::open(&project, AgentLimits::default()).unwrap();
    let mut first = recipe.clone();
    first.request.name = "First competing compose".into();
    let mut second = recipe;
    second.request.name = "Second competing compose".into();
    let first_hash = source_storage_hash(&rve_project::style::RecipeSourceEnvelope::compiler1(
        first.clone(),
    ))
    .unwrap();
    let second_hash = source_storage_hash(&rve_project::style::RecipeSourceEnvelope::compiler1(
        second.clone(),
    ))
    .unwrap();
    let barrier = std::sync::Barrier::new(3);
    let (first_result, second_result) = std::thread::scope(|scope| {
        let first_task = scope.spawn(|| {
            barrier.wait();
            outer.apply_style_view(managed_compose_request(
                "nested/managed.json",
                &built.project.content_hash,
                first,
            ))
        });
        let second_task = scope.spawn(|| {
            barrier.wait();
            inner.apply_style_view(managed_compose_request(
                "managed.json",
                &built.project.content_hash,
                second,
            ))
        });
        barrier.wait();
        (first_task.join().unwrap(), second_task.join().unwrap())
    });
    // Even when scheduling serializes the race, the losing old hash cannot overwrite the winner.
    let (winner, loser, winning_hash, losing_hash) = match (first_result, second_result) {
        (Ok(winner), Err(loser)) => (winner, loser, first_hash, second_hash),
        (Err(loser), Ok(winner)) => (winner, loser, second_hash, first_hash),
        outcomes => panic!("expected exactly one managed commit: {outcomes:?}"),
    };
    assert!(matches!(loser.code, ErrorCode::Busy | ErrorCode::Conflict));
    let final_scene: Scene =
        serde_json::from_slice(&fs::read(project.join("managed.json")).unwrap()).unwrap();
    assert_eq!(final_scene.name, winner.name);
    assert_eq!(
        final_scene.authoring.as_ref().unwrap().storage_hash,
        winning_hash
    );
    assert_eq!(
        outer
            .inspect_project(ProjectRequest {
                scene: "nested/managed.json".into()
            })
            .unwrap()
            .content_hash,
        winner.content_hash
    );
    let store = rve_project::style::RecipeSourceStore::open_existing(&project)
        .unwrap()
        .unwrap();
    let source = store.load_envelope(&winning_hash).unwrap().unwrap();
    rve_project::style::verify_managed_scene(&final_scene, &source, &winning_hash).unwrap();
    assert!(store.load_envelope(&losing_hash).unwrap().is_none());
    assert!(
        store
            .load_envelope(&built.storage_hash.unwrap())
            .unwrap()
            .is_some()
    );
}

#[test]
#[cfg(unix)]
fn failed_managed_scene_publication_retains_verified_orphan_and_original_scene() {
    struct ResetFailure;
    impl Drop for ResetFailure {
        fn drop(&mut self) {
            *FAIL_MANAGED_SCENE_PUBLICATION.lock().unwrap() = None;
        }
    }
    let root = Root::new();
    let recipe = managed_transaction_recipe(&root.0);
    let engine = root.engine();
    let built = engine
        .add_scene_view(AddSceneView {
            scene: "managed.json".into(),
            document: None,
            recipe: Some(recipe.clone()),
            persist_source: false,
            managed: true,
        })
        .unwrap();
    let original = fs::read(root.0.join("managed.json")).unwrap();
    let old_hash = built.storage_hash.unwrap();
    let old_source_path = root.0.join(".rve/recipes").join(format!("{old_hash}.json"));
    let old_source = fs::read(&old_source_path).unwrap();
    let mut next = recipe;
    next.request.name = "Source published before injected failure".into();
    let envelope = rve_project::style::RecipeSourceEnvelope::compiler1(next.clone());
    let next_hash = source_storage_hash(&envelope).unwrap();
    *FAIL_MANAGED_SCENE_PUBLICATION.lock().unwrap() =
        Some(root.0.join("managed.json").canonicalize().unwrap());
    let reset = ResetFailure;
    let error = engine
        .apply_style_view(managed_compose_request(
            "managed.json",
            &built.project.content_hash,
            next.clone(),
        ))
        .unwrap_err();
    drop(reset);
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(
        error
            .message
            .contains("injected managed scene publication failure")
    );
    assert_eq!(fs::read(root.0.join("managed.json")).unwrap(), original);
    assert_eq!(fs::read(&old_source_path).unwrap(), old_source);
    assert_eq!(
        engine
            .inspect_project(ProjectRequest {
                scene: "managed.json".into()
            })
            .unwrap()
            .content_hash,
        built.project.content_hash
    );
    let store = rve_project::style::RecipeSourceStore::open_existing(&root.0)
        .unwrap()
        .unwrap();
    assert_eq!(store.load_envelope(&next_hash).unwrap().unwrap(), envelope);
    // Retrying deduplicates the valid orphan instead of deleting it or damaging the old source.
    let source_files = fs::read_dir(root.0.join(".rve/recipes")).unwrap().count();
    let committed = engine
        .apply_style_view(managed_compose_request(
            "managed.json",
            &built.project.content_hash,
            next,
        ))
        .unwrap();
    assert_eq!(committed.name, "Source published before injected failure");
    assert_eq!(
        fs::read_dir(root.0.join(".rve/recipes")).unwrap().count(),
        source_files
    );
    assert_eq!(fs::read(&old_source_path).unwrap(), old_source);
    assert!(
        fs::read_dir(root.0.join(".rve/recipes"))
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".partial"))
    );
}

#[cfg(unix)]
#[test]
#[ignore = "subprocess helper for managed audio lock cancellation"]
fn managed_audio_owner_child() {
    let root = PathBuf::from(std::env::var_os("RVE_MANAGED_AUDIO_ROOT").unwrap());
    let owner = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".rve/audio-inputs/owner.lock"))
        .unwrap();
    owner.lock().unwrap();
    fs::write(root.join("audio-owner-ready"), b"ready").unwrap();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

#[cfg(unix)]
#[test]
fn managed_compose_cancels_during_new_audio_admission_without_publication() {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};
    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let root = Root::new();
    fs::create_dir_all(root.0.join("assets/fonts")).unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf"),
        root.0.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32 + 2048).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&96000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&2048u32.to_le_bytes());
    wav.resize(44 + 2048, 0);
    fs::write(root.0.join("original.wav"), wav).unwrap();
    let engine = root.engine();
    let mut recipe: RecipeBuild = serde_json::from_value(json!({
        "definition":serde_json::from_str::<serde_json::Value>(include_str!("../../../presets/recipes/held-ink-v1.json")).unwrap(),
        "request":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.request.json")).unwrap()
    })).unwrap();
    let built = engine
        .add_scene_view(AddSceneView {
            scene: "managed.json".into(),
            document: None,
            recipe: Some(recipe.clone()),
            persist_source: false,
            managed: true,
        })
        .unwrap();
    recipe.request.audio = Some(serde_json::from_value(json!({"sample_rate":48000,"channels":1,"assets":[{"id":"sound","path":"original.wav"}],"tracks":[{"id":"track","asset":"sound","start_frame":0,"end_frame":1,"source_end_sample":512,"channel_map":[[1]]}]})).unwrap());
    fs::create_dir_all(root.0.join(".rve/audio-inputs")).unwrap();
    let mut child = ChildGuard(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "inspection_tests::managed_audio_owner_child",
                "--ignored",
            ])
            .env("RVE_MANAGED_AUDIO_ROOT", &root.0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.0.join("audio-owner-ready").exists() {
        assert!(Instant::now() < deadline, "audio lock holder did not start");
        assert!(child.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    let before = fs::read(root.0.join("managed.json")).unwrap();
    let source_count = fs::read_dir(root.0.join(".rve/recipes")).unwrap().count();
    let started = Instant::now();
    let checks = std::cell::Cell::new(0_u32);
    let error = engine
        .apply_style_view_cancellable(
            ApplyStyleView::Managed(Box::new(ManagedStyleRequest {
                authoring_version: 1,
                scene: "managed.json".into(),
                expected_hash: built.project.content_hash,
                authoring: ManagedStyleAction::Compose {
                    recipe: Box::new(recipe),
                },
            })),
            || {
                checks.set(checks.get() + 1);
                checks.get() >= 80 || started.elapsed() >= Duration::from_secs(5)
            },
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(checks.get() >= 80);
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(child.0.try_wait().unwrap().is_none());
    assert_eq!(fs::read(root.0.join("managed.json")).unwrap(), before);
    assert_eq!(
        fs::read_dir(root.0.join(".rve/recipes")).unwrap().count(),
        source_count
    );
    assert_eq!(
        fs::read_dir(root.0.join(".rve/audio-inputs"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn recipe_scene_rejects_cancelled_and_oversized_receipts_before_publication() {
    use std::cell::Cell;
    let root = Root::new();
    let engine = root.engine();
    let recipe: RecipeBuild = serde_json::from_value(json!({
        "definition":serde_json::from_str::<serde_json::Value>(include_str!("../../../presets/recipes/held-ink-v1.json")).unwrap(),
        "request":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.request.json")).unwrap(),
        "boil":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.boil.json")).unwrap()
    })).unwrap();
    let checks = Cell::new(0);
    let error = engine
        .add_scene_view_cancellable(
            AddSceneView {
                scene: "cancelled.json".into(),
                document: None,
                recipe: Some(recipe),
                persist_source: false,
                managed: false,
            },
            || {
                checks.set(checks.get() + 1);
                checks.get() >= 2
            },
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(!root.0.join("cancelled.json").exists());

    // Deep role names times 256 repeated members exceed the response budget even though
    // the recipe and expanded scene themselves stay within their independent limits.
    let leaf = json!({"type":"layer","layer":{"role":"leaf","content":{"type":"rect","width":{"type":"literal","value":1},"height":{"type":"literal","value":1},"radius":{"type":"literal","value":0}},"color":{"type":"literal","value":[1,1,1,1]}}});
    let mut node = json!({"type":"for_each","role":"repeat","items":"items","nodes":[leaf]});
    for index in 0..12 {
        node = json!({"type":"group","role":format!("g{index}{}", "a".repeat(115)),"nodes":[node]});
    }
    let definition = json!({"authoring_version":1,"id":"bounded","revision":1,"name":"bounded","description":"response admission fixture",
        "background":{"type":"literal","value":[0,0,0,1]},"nodes":[node]});
    let items: Vec<_> = (0..256).map(|i| json!({"id":format!("item{i}")})).collect();
    let request = json!({"authoring_version":1,"recipe":{"id":"bounded","revision":1},"instance_id":"x","name":"bounded",
        "canvas":{"width":16,"height":16,"fps":{"numerator":30,"denominator":1}},"timeline":{"duration_frames":1,"events":{}},
        "content":{"items":{"items":items},"text":{}},"theme":{},"parameters":{},"seed":0,"fonts":[],"assets":[]});
    let input: RecipeBuild =
        serde_json::from_value(json!({"definition":definition,"request":request})).unwrap();
    let error = engine
        .add_scene_view(AddSceneView {
            scene: "oversized.json".into(),
            document: None,
            recipe: Some(input),
            persist_source: false,
            managed: false,
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Capacity, "{error:?}");
    assert!(error.message.contains("response budget"), "{error:?}");
    assert!(!root.0.join("oversized.json").exists());
}

#[test]
#[cfg(unix)]
fn retained_recipe_is_project_local_verified_and_cancel_safe() {
    use std::cell::Cell;
    let root = Root::new();
    let nested = root.0.join("nested");
    fs::create_dir_all(nested.join("assets/fonts")).unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf"),
        nested.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let engine = root.engine();
    let recipe: RecipeBuild = serde_json::from_value(json!({
        "definition":serde_json::from_str::<serde_json::Value>(include_str!("../../../presets/recipes/held-ink-v1.json")).unwrap(),
        "request":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.request.json")).unwrap(),
        "boil":serde_json::from_str::<serde_json::Value>(include_str!("../../../examples/held-ink-recipes/harbor.boil.json")).unwrap()
    })).unwrap();
    let request = |name: &str| AddSceneView {
        scene: format!("nested/{name}.json").into(),
        document: None,
        recipe: Some(recipe.clone()),
        persist_source: true,
        managed: false,
    };
    let built = engine.add_scene_view(request("one")).unwrap();
    let hash = built.storage_hash.unwrap();
    let store = rve_project::style::RecipeSourceStore::new(&nested).unwrap();
    let envelope = store.load_envelope(&hash).unwrap().unwrap();
    assert_eq!(envelope.recipe, recipe);
    // A fresh engine can retrieve exact typed inputs without claiming the scene owns them.
    let reader = Engine::open(&nested, AgentLimits::default()).unwrap();
    let inspect = |hash: String| InspectProject {
        scene: "one.json".into(),
        include_document: false,
        audio_analysis: None,
        recipe_storage_hash: Some(hash),
    };
    let recovered = reader.inspect_project_view(inspect(hash.clone())).unwrap();
    let source = recovered.recipe_source.unwrap();
    assert_eq!(source.storage_hash, hash);
    assert_eq!(source.source, envelope);
    assert_eq!(
        reader
            .inspect_project_view(inspect("f".repeat(64)))
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(
        reader
            .inspect_project_view(inspect("../bad".into()))
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        reader
            .inspect_project_view_cancellable(inspect(hash.clone()), || true)
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    assert!(!root.0.join(".rve/recipes").exists());
    let second = engine.add_scene_view(request("two")).unwrap();
    assert_eq!(second.storage_hash.as_deref(), Some(hash.as_str()));
    let checks = Cell::new(0);
    let result = engine.add_scene_view_cancellable(request("cancelled"), || {
        checks.set(checks.get() + 1);
        checks.get() >= 4
    });
    assert_eq!(result.unwrap_err().code, ErrorCode::Cancelled);
    assert!(!nested.join("cancelled.json").exists());
    assert!(store.load_envelope(&hash).unwrap().is_some());
    // Existing corruption is never silently replaced or followed by scene publication.
    fs::write(
        nested.join(".rve/recipes").join(format!("{hash}.json")),
        b"{}",
    )
    .unwrap();
    assert_eq!(
        reader
            .inspect_project_view(inspect(hash.clone()))
            .unwrap_err()
            .code,
        ErrorCode::InvalidScene
    );
    assert!(engine.add_scene_view(request("corrupt")).is_err());
    assert!(!nested.join("corrupt.json").exists());
    let original = document();
    let rejected = engine.add_scene_view(AddSceneView {
        scene: "document.json".into(),
        document: Some(original),
        recipe: None,
        persist_source: true,
        managed: false,
    });
    assert_eq!(rejected.unwrap_err().code, ErrorCode::InvalidRequest);
    assert!(!root.0.join("document.json").exists());
}

#[test]
#[ignore = "helper process for cross-process recipe lock cancellation"]
#[cfg(unix)]
fn recipe_store_lock_child() {
    let directory = PathBuf::from(std::env::var_os("RVE_TEST_RECIPE_LOCK_ROOT").unwrap());
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".write.lock"))
        .unwrap();
    lock.lock().unwrap();
    fs::write(directory.join("test-ready"), b"ready").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !directory.join("test-stop").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
#[cfg(unix)]
fn recipe_store_wait_is_cancellable_across_processes() {
    let root = Root::new();
    let engine = root.engine();
    let directory = root.0.join(".rve/recipes");
    fs::create_dir_all(&directory).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "inspection_tests::recipe_store_lock_child",
            "--ignored",
        ])
        .env("RVE_TEST_RECIPE_LOCK_ROOT", &directory)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !directory.join("test-ready").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(directory.join("test-ready").exists());
    let definition = json!({"authoring_version":1,"id":"small","revision":1,"name":"small","description":"lock test",
        "background":{"type":"literal","value":[0,0,0,1]},"nodes":[{"type":"layer","layer":{"role":"block","content":{"type":"rect","width":{"type":"literal","value":1},"height":{"type":"literal","value":1},"radius":{"type":"literal","value":0}},"color":{"type":"literal","value":[1,1,1,1]}}}]});
    let request = json!({"authoring_version":1,"recipe":{"id":"small","revision":1},"instance_id":"x","name":"small",
        "canvas":{"width":16,"height":16,"fps":{"numerator":30,"denominator":1}},"timeline":{"duration_frames":1,"events":{}},
        "content":{"items":{},"text":{}},"theme":{},"parameters":{},"seed":0,"fonts":[],"assets":[]});
    let recipe =
        serde_json::from_value(json!({"definition":definition,"request":request})).unwrap();
    let started = std::time::Instant::now();
    let cancel_at = started + std::time::Duration::from_millis(300);
    let result = engine.add_scene_view_cancellable(
        AddSceneView {
            scene: "blocked.json".into(),
            document: None,
            recipe: Some(recipe),
            persist_source: true,
            managed: false,
        },
        || std::time::Instant::now() >= cancel_at,
    );
    let elapsed = started.elapsed();
    fs::write(directory.join("test-stop"), b"stop").unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(result.unwrap_err().code, ErrorCode::Cancelled);
    assert!(elapsed < std::time::Duration::from_secs(3), "{elapsed:?}");
    assert!(!root.0.join("blocked.json").exists());
}

#[test]
fn independent_engines_recover_unknown_ids_camera_and_definitions_for_hash_checked_edit() {
    let root = Root::new();
    let author = root.engine();
    let original = document();
    let added = author
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: original.clone(),
        })
        .unwrap();
    drop(author);
    let editor = root.engine();
    let metadata = editor
        .dispatch("inspect_project", json!({"scene":"scene.json"}))
        .unwrap();
    assert_eq!(metadata, serde_json::to_value(&added).unwrap());
    assert!(metadata.get("document").is_none());
    let _: ProjectInfo = serde_json::from_value(metadata).unwrap();
    let recovered = editor
        .inspect_project_view(InspectProject {
            scene: "scene.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(recovered.document.as_ref(), Some(&original));
    let decoded: ProjectInspection =
        serde_json::from_value(serde_json::to_value(&recovered).unwrap()).unwrap();
    assert_eq!(decoded.document, Some(original));
    assert_eq!(recovered.project.content_hash, added.content_hash);
    let mut changed = recovered.document.unwrap();
    changed.compositions[0].camera.as_mut().unwrap().position[0] += 3.;
    changed.compositions[0].layers[0].color = [0., 1., 0., 1.];
    let updated = editor
        .update_scene(UpdateScene {
            scene: recovered.project.scene,
            expected_hash: recovered.project.content_hash,
            document: changed.clone(),
        })
        .unwrap();
    drop(editor);
    let reviewer = root.engine();
    let final_view = reviewer
        .inspect_project_view(InspectProject {
            scene: "scene.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(final_view.document, Some(changed));
    assert_eq!(final_view.project.content_hash, updated.content_hash);
    let preview = reviewer
        .preview_frame(PreviewFrame {
            scene: "scene.json".into(),
            output: "review.png".into(),
            frame: 0,
            backend: RenderBackend::Cpu,
            cache: false,
        })
        .unwrap();
    assert_eq!(preview.content_hash, updated.content_hash);
    assert!(root.0.join("review.png").is_file());
}

#[test]
fn inspection_guards_paths_and_exposes_asset_references_without_source_bytes() {
    let root = Root::new();
    // An unused but admitted SVG asset makes the source-byte exclusion observable.
    fs::write(root.0.join("asset.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"><!-- private-source-marker --></svg>").unwrap();
    let mut document = document();
    document.assets.push(rve_scene::Asset {
        id: "source".into(),
        path: "asset.svg".into(),
        kind: rve_scene::AssetKind::Svg,
    });
    let engine = root.engine();
    engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document,
        })
        .unwrap();
    let reply = engine
        .dispatch(
            "inspect_project",
            json!({"scene":"scene.json","include_document":true}),
        )
        .unwrap();
    assert_eq!(reply["document"]["assets"][0]["path"], "asset.svg");
    let encoded = serde_json::to_string(&reply).unwrap();
    for excluded in [
        "private-source-marker",
        "asset_bytes",
        "font_bytes",
        "render_inputs",
    ] {
        assert!(!encoded.contains(excluded));
    }
    for path in ["../outside.json", "/etc/passwd", ".rve/jobs/private.json"] {
        assert_eq!(
            engine
                .dispatch(
                    "inspect_project",
                    json!({"scene":path,"include_document":true})
                )
                .unwrap_err()
                .code,
            ErrorCode::UnsafePath
        );
    }
    assert_eq!(
        engine
            .dispatch(
                "inspect_project",
                json!({"scene":"scene.json","include_document":true,"shell":"ignored"})
            )
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
}

#[test]
fn inspection_document_limit_accepts_exact_boundary_and_rejects_growth_without_truncation() {
    let root = Root::new();
    fs::write(
        root.0.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let mut value = serde_json::to_value(document()).unwrap();
    value["fonts"] = json!([{"id":"font","path":"font.ttf","family":"Test"}]);
    value["layers"] = json!([{"id":"text","color":[1,1,1,1],"content":{"type":"text","text":"","font":"font","size":10,"max_width":32}}]);
    value["compositions"] = json!([]);
    let mut scene: Scene = serde_json::from_value(value).unwrap();
    let base = serde_json::to_vec(&scene).unwrap().len();
    let rve_scene::Content::Text { text, .. } = &mut scene.layers[0].content else {
        unreachable!()
    };
    *text = "a".repeat(MAX_INSPECTION_DOCUMENT_BYTES - base);
    assert_eq!(
        serde_json::to_vec(&scene).unwrap().len(),
        MAX_INSPECTION_DOCUMENT_BYTES
    );
    let engine = root.engine();
    let added = engine
        .add_scene(AddScene {
            scene: "scene.json".into(),
            document: scene.clone(),
        })
        .unwrap();
    let accepted = engine
        .inspect_project_view(InspectProject {
            scene: "scene.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(accepted.document, Some(scene.clone()));
    let rve_scene::Content::Text { text, .. } = &mut scene.layers[0].content else {
        unreachable!()
    };
    text.push('a');
    let changed = engine
        .update_scene(UpdateScene {
            scene: "scene.json".into(),
            expected_hash: added.content_hash,
            document: scene,
        })
        .unwrap();
    let before = fs::read(root.0.join("scene.json")).unwrap();
    assert!((before.len() as u64) < ResourceLimits::default().max_scene_bytes);
    let error = engine
        .inspect_project_view(InspectProject {
            scene: "scene.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Capacity);
    assert!(error.message.contains("CLI"));
    assert_eq!(fs::read(root.0.join("scene.json")).unwrap(), before);
    assert_eq!(
        engine
            .inspect_project(ProjectRequest {
                scene: "scene.json".into()
            })
            .unwrap()
            .content_hash,
        changed.content_hash
    );
    assert_eq!(engine.job_usage().unwrap().snapshot_bytes, 0);
    // The counter stops at the first rejected write and cannot grow a payload allocation.
    let mut budget = InspectionBudget(2);
    assert!(serde_json::to_writer(&mut budget, &"huge").is_err());
}

#[test]
fn independent_editor_recovers_and_updates_v7_cluster_motion_and_root_cue_paint() {
    let root = Root::new();
    fs::write(
        root.0.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let original: Scene = serde_json::from_value(json!({"schema_version":7,"name":"Original typed text handoff",
        "width":160,"height":64,"fps":{"numerator":30,"denominator":1},"duration_frames":6,
        "background":[0,0,0,0],"fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[
            {"text":"office","start_sample":1600,"end_sample":6400}]},
        "layers":[{"id":"recovered-title","color":[1,1,1,1],"transform":{"x":4,"y":4},
            "content":{"type":"text","text":"office e\u{301}","font":"body","size":24,"max_width":150},
            "text_motion":{"unit":"shaped_cluster","stagger_frames":1,"tracks":[
                {"property":"y","keyframes":[{"frame":0,"value":4},{"frame":3,"value":0}]}]},
            "karaoke":{"clock":{"type":"root_audio_word_cues"},"mode":"step",
                "bindings":[{"cue_index":0,"byte_start":0,"byte_end":6}],
                "before_color":[0.2,0.2,0.2,1],"active_color":[0,1,0,1],"after_color":[0,1,0,1]}}]})).unwrap();
    let author = root.engine();
    let created = author
        .add_scene(AddScene {
            scene: "text.json".into(),
            document: original.clone(),
        })
        .unwrap();
    let first = author
        .preview_frame(PreviewFrame {
            scene: "text.json".into(),
            frame: 2,
            output: "first.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    drop(author);
    let editor = root.engine();
    let recovered = editor
        .inspect_project_view(InspectProject {
            scene: "text.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(recovered.project.content_hash, created.content_hash);
    assert_eq!(recovered.document.as_ref(), Some(&original));
    let mut changed = recovered.document.unwrap();
    assert_eq!(changed.layers[0].id, "recovered-title");
    changed.layers[0].karaoke.as_mut().unwrap().active_color = [0.1, 0.3, 1.0, 1.0];
    changed.layers[0]
        .text_motion
        .as_mut()
        .unwrap()
        .stagger_frames = 2;
    let edited = editor
        .update_scene(UpdateScene {
            scene: "text.json".into(),
            expected_hash: recovered.project.content_hash,
            document: changed.clone(),
        })
        .unwrap();
    let second = editor
        .preview_frame(PreviewFrame {
            scene: "text.json".into(),
            frame: 2,
            output: "second.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    assert_ne!(second.frame_hash, first.frame_hash);
    assert!(!second.cache_hit);
    let repeated = editor
        .preview_frame(PreviewFrame {
            scene: "text.json".into(),
            frame: 2,
            output: "repeat.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    assert!(repeated.cache_hit);
    assert_eq!(repeated.frame_hash, second.frame_hash);
    // Reject a mid-cluster binding before publishing an edit, even when that frame already has pixels.
    let before = fs::read(root.0.join("text.json")).unwrap();
    changed.audio.as_mut().unwrap().word_cues[0].text = "e".into();
    changed.layers[0].karaoke.as_mut().unwrap().bindings[0] = rve_scene::WordBinding {
        cue_index: 0,
        byte_start: 7,
        byte_end: 8,
    };
    let error = editor
        .update_scene(UpdateScene {
            scene: "text.json".into(),
            expected_hash: edited.content_hash.clone(),
            document: changed,
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidScene);
    assert_eq!(fs::read(root.0.join("text.json")).unwrap(), before);
    assert_eq!(
        editor
            .inspect_project(ProjectRequest {
                scene: "text.json".into()
            })
            .unwrap()
            .content_hash,
        edited.content_hash
    );
}

#[test]
fn independent_editor_recovers_and_updates_v8_pose_expression_and_attachment_data() {
    let root = Root::new();
    let original: Scene = serde_json::from_value(json!({"schema_version":8,"name":"Original rig authoring handoff",
        "width":64,"height":48,"fps":{"numerator":30,"denominator":1},"duration_frames":4,
        "background":[0,0,0,0],"fonts":[],
        "rig":{"bones":[{"id":"unknown-joint","rest":{"x":8,"y":8}}],
            "poses":[{"id":"idle","bones":[]}],
            "expressions":[{"id":"neutral","parts":[]},
                {"id":"half","parts":[{"layer":"unknown-part","delta":{"opacity":0.5}}]}],
            "playback":{"poses":[{"frame":0,"value":"idle"}],"expressions":[{"frame":0,"value":"neutral"}]}},
        "layers":[{"id":"unknown-part","color":[0.2,0.8,0.3,1],"rig_attachment":{"bone":"unknown-joint"},
            "content":{"type":"rect","width":12,"height":12}}]})).unwrap();
    let author = root.engine();
    let created = author
        .add_scene(AddScene {
            scene: "rig.json".into(),
            document: original.clone(),
        })
        .unwrap();
    let first = author
        .preview_frame(PreviewFrame {
            scene: "rig.json".into(),
            frame: 0,
            output: "before.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    drop(author);
    let editor = root.engine();
    let recovered = editor
        .inspect_project_view(InspectProject {
            scene: "rig.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(recovered.project.content_hash, created.content_hash);
    assert_eq!(recovered.document.as_ref(), Some(&original));
    let mut changed = recovered.document.unwrap();
    assert_eq!(
        changed.layers[0].rig_attachment.as_ref().unwrap().bone,
        "unknown-joint"
    );
    let rig = changed.rig.as_mut().unwrap();
    rig.bones[0].rest.x = 20.0;
    rig.playback.expressions[0].value = "half".into();
    let edited = editor
        .update_scene(UpdateScene {
            scene: "rig.json".into(),
            expected_hash: recovered.project.content_hash,
            document: changed.clone(),
        })
        .unwrap();
    let second = editor
        .preview_frame(PreviewFrame {
            scene: "rig.json".into(),
            frame: 0,
            output: "after.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    assert_ne!(first.frame_hash, second.frame_hash);
    assert!(!second.cache_hit);
    let repeated = editor
        .preview_frame(PreviewFrame {
            scene: "rig.json".into(),
            frame: 0,
            output: "repeat.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    assert!(repeated.cache_hit);
    assert_eq!(repeated.frame_hash, second.frame_hash);
    // Invalid local references fail before publication and leave the optimistic snapshot intact.
    let bytes = fs::read(root.0.join("rig.json")).unwrap();
    changed.layers[0].rig_attachment.as_mut().unwrap().bone = "missing".into();
    let error = editor
        .update_scene(UpdateScene {
            scene: "rig.json".into(),
            expected_hash: edited.content_hash.clone(),
            document: changed,
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidScene);
    assert_eq!(fs::read(root.0.join("rig.json")).unwrap(), bytes);
    assert_eq!(
        editor
            .inspect_project(ProjectRequest {
                scene: "rig.json".into()
            })
            .unwrap()
            .content_hash,
        edited.content_hash
    );
}

#[test]
fn v9_document_handoff_admits_builtin_effects_and_rejects_scene_supplied_programs() {
    let root = Root::new();
    let author = root.engine();
    let original: Scene =
        serde_json::from_value(json!({"schema_version":9,"name":"Original effects handoff",
        "width":32,"height":24,"fps":{"numerator":30,"denominator":1},"duration_frames":4,
        "background":[0.2,0.3,0.4,1],"fonts":[],"output":{"dither":{"type":"ordered_bayer8"}},
        "layers":[{"id":"unknown-liquid","color":[0.8,0.3,0.2,0.8],
            "content":{"type":"liquid_field","field":{"smoothness":2,"soft_edge":1,
                "blobs":[{"center":[12,12],"radius":8}]}},
            "effects":[{"type":"grain","amount":0.1,"hold_frames":2},
                {"type":"kernel","kernel":"posterize-linear-v1","parameters":[8]}],
            "backdrop":{"sigma":2,"tint":[0.1,0.2,0.4,0.2]}}]}))
        .unwrap();
    let created = author
        .add_scene(AddScene {
            scene: "fx.json".into(),
            document: original.clone(),
        })
        .unwrap();
    drop(author);
    let editor = root.engine();
    let recovered = editor
        .inspect_project_view(InspectProject {
            scene: "fx.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(recovered.project.content_hash, created.content_hash);
    assert_eq!(recovered.document, Some(original));
    let first = editor
        .preview_frame(PreviewFrame {
            scene: "fx.json".into(),
            frame: 0,
            output: "fx.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    let held = editor
        .preview_frame(PreviewFrame {
            scene: "fx.json".into(),
            frame: 1,
            output: "held.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    assert!(held.cache_hit);
    assert_eq!(first.frame_hash, held.frame_hash);
    let saved = fs::read(root.0.join("fx.json")).unwrap();
    let mut unknown = recovered.document.unwrap();
    if let rve_scene::Effect::Kernel { kernel, .. } = &mut unknown.layers[0].effects[1] {
        *kernel = "uninstalled-program-v1".into();
    }
    let rejected = editor
        .update_scene(UpdateScene {
            scene: "fx.json".into(),
            expected_hash: created.content_hash,
            document: unknown,
        })
        .unwrap_err();
    assert_eq!(rejected.code, ErrorCode::InvalidScene);
    assert_eq!(fs::read(root.0.join("fx.json")).unwrap(), saved);
    // There is no shader source field on the wire, even for otherwise valid registered kernel IDs.
    let mut injection: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    injection["layers"][0]["effects"][1]["wgsl"] = json!("fn injected() {}");
    assert!(serde_json::from_value::<Scene>(injection).is_err());
}
