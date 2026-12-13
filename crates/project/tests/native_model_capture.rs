//! Compact model references retain their captured bytes across edits and file changes.
use rve_render::{Backend, Renderer};
use rve_scene::{Content, FrameRate};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn setup() -> (std::path::PathBuf, Vec<u8>) {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "project-compact-model-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&root).unwrap();
    let fixture =
        include_bytes!("../../../fixtures/models/untextured-cube.glb")
            .to_vec();
    std::fs::write(root.join("model.glb"), &fixture).unwrap();
    let scene = json!({
        "schema_version": 35, "name": "captured model", "width":160, "height":90,
        "fps":{"numerator":30,"denominator":1}, "duration_frames":3,
        "background":[0,0,0,1], "fonts":[],
        "assets":[{"id":"model-source","path":"model.glb","kind":"glb"}],
        "layers":[{
            "id":"model", "content":{"type":"scene3d_asset","asset":"model-source",
                "width":160,"height":90,"clear_rgba":[0,0,0,0]},
            "color":[1,1,1,1], "transform":{"x":0,"y":0,"scale_x":1,"scale_y":1,
                "rotation_degrees":0,"opacity":1}, "start_frame":0,"end_frame":3
        }]
    });
    std::fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    (root, fixture)
}

fn pixels(project: &rve_project::Project) -> Vec<u8> {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    renderer.render(&project.scene, 0).unwrap().rgba
}

#[test]
fn linked_clips_share_source_but_keep_independent_animation_and_survive_reopen() {
    let (root, _) = setup();
    let path = root.join("scene.json");
    let mut source_scene: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    source_scene["assets"] = json!([]);
    source_scene["layers"] = json!([]);
    source_scene["duration_frames"] = json!(60);
    std::fs::write(&path, serde_json::to_vec(&source_scene).unwrap()).unwrap();
    let source = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/horseback-3d/assets/quaternius-horse.glb");
    let project = rve_project::Project::open(&path).unwrap();
    let first = project
        .prepare_linked_animated_model_import_bounded(
            project.scene.clone(),
            &source,
            true,
            false,
            0,
            u64::MAX,
        )
        .unwrap();
    let first_info = first.animation().unwrap().clone();
    assert_eq!(first_info.index, 0);
    assert!(first_info.output_frames > 1);
    // The two frame-sampling warnings should be reported once each.
    let warnings = first.animation_warnings();
    assert_eq!(warnings.len(), 2);
    assert_ne!(warnings[0], warnings[1]);
    let first = first.publish().unwrap();
    let second = first
        .prepare_linked_animated_model_import_bounded(
            first.scene.clone(),
            &source,
            true,
            false,
            1,
            u64::MAX,
        )
        .unwrap();
    assert_eq!(second.animation().unwrap().index, 1);
    assert!(second.reuses_existing());
    let second = second.publish().unwrap();
    assert_eq!(second.scene.assets.len(), 1);
    let [Content::Scene3dAsset(a), Content::Scene3dAsset(b)] = [
        &second.scene.layers[0].content,
        &second.scene.layers[1].content,
    ] else {
        panic!("expected two linked models")
    };
    assert_eq!(a.asset, b.asset);
    assert_eq!((a.animation, b.animation), (Some(0), Some(1)));

    let mut renderer =
        Renderer::new_with_inputs(&second.scene, second.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let at_start = renderer.render(&second.scene, 0).unwrap().rgba;
    let later = renderer.render(&second.scene, 15).unwrap().rgba;
    assert_ne!(at_start, later);
    // Reusing one source must not reuse the other clip's fitted conversion.
    let mut first_only_scene = second.scene.clone();
    first_only_scene.layers.pop();
    let first_only = second.snapshot_with_scene(first_only_scene).unwrap();
    let mut first_renderer = Renderer::new_with_inputs(
        &first_only.scene,
        first_only.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    assert_ne!(
        first_renderer.render(&first_only.scene, 15).unwrap().rgba,
        later
    );
    std::fs::write(&path, serde_json::to_vec(&second.scene).unwrap()).unwrap();
    let reopened = rve_project::Project::open(&path).unwrap();
    assert_eq!(reopened.content_hash, second.content_hash);
    let mut reopened_renderer = Renderer::new_with_inputs(
        &reopened.scene,
        reopened.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    assert_eq!(
        reopened_renderer.render(&reopened.scene, 15).unwrap().rgba,
        later
    );

    assert!(
        project
            .prepare_linked_model_import(project.scene.clone(), &source, true)
            .is_err()
    );
    assert!(
        project
            .prepare_linked_animated_model_import_bounded(
                project.scene.clone(),
                &source,
                true,
                false,
                u32::MAX,
                u64::MAX
            )
            .is_err()
    );
    let mut short = project.scene.clone();
    short.duration_frames = 1;
    assert!(
        project
            .prepare_linked_animated_model_import_bounded(short, &source, true, false, 0, u64::MAX)
            .is_err()
    );
}

#[test]
fn captured_model_matches_expanded_scene_and_survives_file_change() {
    let (root, mut bytes) = setup();
    let path = root.join("scene.json");
    let project = rve_project::Project::open(&path).unwrap();
    let original = pixels(&project);
    assert!(original.chunks_exact(4).any(|p| p[0] > 30));

    // Independently assemble the same native preset for pixel-for-pixel comparison.
    let options = rve_import3d::GltfImportOptions {
        animation: rve_import3d::GltfAnimationSelection::Rest,
        fps: FrameRate {
            numerator: 30,
            denominator: 1,
        },
        ..Default::default()
    };
    let mut conversion = rve_import3d::convert_gltf_with_options(
        &bytes,
        &Default::default(),
        &mut |_| Err("unexpected external source".into()),
        &options,
    )
    .unwrap();
    let content =
        rve_import3d::placement::fitted_content(&mut conversion, 160, 90, [0.0; 4]).unwrap();
    let mut expanded = project.scene.clone();
    expanded.layers[0].content = content;
    let mut renderer =
        Renderer::new_with_inputs(&expanded, project.render_inputs.clone(), Backend::Cpu).unwrap();
    assert_eq!(renderer.render(&expanded, 0).unwrap().rgba, original);

    let cache = rve_project::FrameCache::new(&root, 1024 * 1024).unwrap();
    let original_key = cache.key(&project, 0).unwrap();
    let before_hash = project.content_hash.clone();
    let offset = bytes
        .windows(4)
        .position(|window| window == b"cube")
        .unwrap();
    bytes[offset] = b'C';
    std::fs::write(root.join("model.glb"), &bytes).unwrap();
    let changed = rve_project::Project::open(&path).unwrap();
    assert_ne!(changed.content_hash, before_hash);
    assert_ne!(cache.key(&changed, 0).unwrap(), original_key);
    assert_eq!(pixels(&project), original);
    assert_eq!(pixels(&changed), original);

    // The archive must restore the captured source, even after its on-disk file changed.
    let archive = root.join("snapshot.rvedecl");
    let limits = rve_scene::ResourceLimits::default();
    let options = rve_project::project_package::CapturedPackageOptions {
        archive_byte_budget: 32 * 1024 * 1024,
        extras: None,
        managed_source_budget: None,
    };
    rve_project::project_package::prepare_captured_declared_inputs(
        &project,
        project.scene.clone(),
        &archive,
        &limits,
        &options,
        || false,
    )
    .unwrap()
    .publish()
    .unwrap();
    rve_project::project_package::verify_declared_inputs(
        &archive,
        &limits,
        options.archive_byte_budget,
        || false,
    )
    .unwrap();
    let restored_root = root.join("restored");
    rve_project::project_package::restore_declared_inputs(
        &archive,
        &restored_root,
        &limits,
        options.archive_byte_budget,
        || false,
    )
    .unwrap();
    let restored = rve_project::Project::open(&restored_root.join("scene.json")).unwrap();
    assert_eq!(restored.content_hash, before_hash);
    assert_eq!(
        restored.render_inputs.asset_bytes["model-source"].as_ref(),
        fixture_bytes()
    );
    assert_eq!(pixels(&restored), original);

    // Public provider-map replacement must never acquire the original capture's authority.
    let mut tampered = project.clone();
    tampered.render_inputs.model_providers.clear();
    assert!(
        tampered
            .snapshot_with_scene(tampered.scene.clone())
            .is_err()
    );
}

fn fixture_bytes() -> &'static [u8] {
    include_bytes!("../../../fixtures/models/untextured-cube.glb")
}

#[test]
fn invalid_and_missing_model_fail_before_project_admission() {
    let (root, _) = setup();
    let path = root.join("scene.json");
    std::fs::write(root.join("model.glb"), b"bad").unwrap();
    assert!(rve_project::Project::open(&path).is_err());
    std::fs::remove_file(root.join("model.glb")).unwrap();
    assert!(rve_project::Project::open(&path).is_err());
}

#[test]
fn compact_geometry_uses_scene_wide_limits_during_open_and_edit() {
    let (root, _) = setup();
    let path = root.join("scene.json");
    let normal = rve_project::Project::open(&path).unwrap();
    let Content::Scene3dAsset(reference) = &normal.scene.layers[0].content else {
        panic!("compact model expected")
    };
    let native = normal.render_inputs.model_providers[&reference.asset]
        .resolve(reference, normal.scene.fps)
        .unwrap();
    let admitted = native
        .validate_source(normal.scene.duration_frames, &Default::default(), "test")
        .unwrap();
    assert!(admitted.declared_vertices > 0 && admitted.declared_triangles > 0);
    let limits = rve_scene::ResourceLimits {
        max_total_scene3d_vertices: admitted.declared_vertices,
        ..Default::default()
    };
    let strict = rve_project::Project::open_with_limits_and_kernels(
        &path,
        &limits,
        rve_render::kernels::TrustedKernelRegistry::builtin(),
    )
    .unwrap();
    let mut duplicate = strict.scene.clone();
    let mut second = duplicate.layers[0].clone();
    second.id = "second-model".into();
    duplicate.layers.push(second);
    assert!(strict.snapshot_with_scene(duplicate.clone()).is_err());
    std::fs::write(
        root.join("two-models.json"),
        serde_json::to_vec(&duplicate).unwrap(),
    )
    .unwrap();
    assert!(
        rve_project::Project::open_with_limits_and_kernels(
            &root.join("two-models.json"),
            &limits,
            rve_render::kernels::TrustedKernelRegistry::builtin(),
        )
        .is_err()
    );
    assert!(rve_project::Project::open(&root.join("two-models.json")).is_ok());

    // Embedded and linked geometry share one aggregate, even when they share an Arc.
    duplicate.layers[1].content = Content::Scene3d { scene: native };
    assert!(strict.snapshot_with_scene(duplicate).is_err());
}

#[test]
fn embedded_png_is_model_local_and_matches_expanded_textured_render() {
    let (root, _) = setup();
    let scene_path = root.join("scene.json");
    let model = include_bytes!("../../../examples/gltf-import/static-textured.glb");
    std::fs::write(root.join("model.glb"), model).unwrap();
    let project = rve_project::Project::open(&scene_path).unwrap();
    assert_eq!(project.scene.assets.len(), 1);
    assert_eq!(project.render_inputs.asset_bytes.len(), 1);
    let Content::Scene3dAsset(reference) = &project.scene.layers[0].content else {
        panic!("expected a compact model reference")
    };
    let provider = &project.render_inputs.model_providers[&reference.asset];
    let first = provider
        .resolve_native(reference, project.scene.fps)
        .unwrap();
    let second = provider
        .resolve_native(reference, project.scene.fps)
        .unwrap();
    assert!(std::sync::Arc::ptr_eq(&first.scene, &second.scene));
    let textures = first.textures.as_ref().unwrap();
    assert!(std::sync::Arc::ptr_eq(
        textures,
        second.textures.as_ref().unwrap()
    ));
    assert_eq!(textures.bytes.len(), 1);
    assert_eq!(textures.declarations.len(), 1);
    assert!(
        !project
            .render_inputs
            .asset_bytes
            .contains_key(&textures.declarations[0].id)
    );

    // Compare the model-local source to the ordinary declared-PNG native renderer.
    let mut expanded = project.scene.clone();
    expanded.layers[0].content = Content::Scene3dTextured {
        scene: first.scene.clone(),
        textures: textures.bindings.clone(),
    };
    expanded.assets.extend(textures.declarations.clone());
    let mut inputs = project.render_inputs.clone();
    inputs.asset_bytes.extend(textures.bytes.clone());
    let mut renderer = Renderer::new_with_inputs(&expanded, inputs, Backend::Cpu).unwrap();
    let expected = renderer.render(&expanded, 0).unwrap().rgba;
    let actual = pixels(&project);
    assert_eq!(actual, expected);
    assert!(
        actual
            .chunks_exact(4)
            .any(|rgba| rgba[0] > rgba[1].saturating_add(20))
    );
    assert!(
        actual
            .chunks_exact(4)
            .any(|rgba| rgba[1] > rgba[0].saturating_add(20))
    );

    // A same-named enclosing asset must not shadow model-local texture bytes.
    let mut collision: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&scene_path).unwrap()).unwrap();
    let texture_id = textures.declarations[0].id.clone();
    collision["assets"].as_array_mut().unwrap().push(json!({
        "id":texture_id.clone(), "path":"collision.png", "kind":"png"
    }));
    std::fs::write(
        root.join("collision.png"),
        include_bytes!("../../../assets/branding/rustvideo/icon_16.png"),
    )
    .unwrap();
    std::fs::write(
        root.join("collision.scene.json"),
        serde_json::to_vec(&collision).unwrap(),
    )
    .unwrap();
    let colliding = rve_project::Project::open(&root.join("collision.scene.json")).unwrap();
    assert_ne!(
        colliding.render_inputs.asset_bytes[&texture_id].as_ref(),
        textures.bytes[&texture_id].as_ref()
    );
    assert_eq!(pixels(&colliding), actual);
    // Warm the enclosing image cache with the conflicting ID before sampling the model.
    let mut timeline = colliding.scene.clone();
    timeline.layers[0].start_frame = 1;
    let mut image = rve_scene::Layer::for_duration(
        "cache-warmup".into(),
        Content::Image {
            asset: texture_id,
            width: f64::from(timeline.width),
            height: f64::from(timeline.height),
        },
        timeline.duration_frames,
    );
    image.end_frame = Some(1);
    timeline.layers.insert(0, image);
    let warmed = colliding.snapshot_with_scene(timeline).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&warmed.scene, warmed.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let image_frame = renderer.render(&warmed.scene, 0).unwrap().rgba;
    let model_frame = renderer.render(&warmed.scene, 1).unwrap().rgba;
    assert!(
        image_frame
            .chunks_exact(4)
            .any(|rgba| rgba[0] > 30 || rgba[1] > 30 || rgba[2] > 30)
    );
    assert_ne!(image_frame, actual);
    assert_eq!(model_frame, actual);
}

#[test]
fn bounded_model_capture_enforces_the_limit_even_for_reused_sources() {
    let (root, bytes) = setup();
    let scene_path = root.join("scene.json");
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&scene_path).unwrap()).unwrap();
    document["assets"] = json!([]);
    document["layers"] = json!([]);
    std::fs::write(&scene_path, serde_json::to_vec(&document).unwrap()).unwrap();
    let project = rve_project::Project::open(&scene_path).unwrap();
    let source = root.join("model.glb");
    let len = bytes.len() as u64;
    assert!(
        project
            .prepare_linked_model_import_bounded(
                project.scene.clone(),
                &source,
                false,
                false,
                len - 1
            )
            .is_err()
    );
    assert!(project.scene.assets.is_empty());
    let published = project
        .prepare_linked_model_import_bounded(project.scene.clone(), &source, false, false, len)
        .unwrap()
        .publish()
        .unwrap();
    assert_eq!(published.scene.assets.len(), 1);
    assert!(
        published
            .prepare_linked_model_import_bounded(
                published.scene.clone(),
                &source,
                false,
                false,
                len - 1
            )
            .is_err()
    );
    let repeated = published
        .prepare_linked_model_import_bounded(published.scene.clone(), &source, false, false, len)
        .unwrap();
    assert!(repeated.reuses_existing());
    assert_eq!(repeated.candidate().scene.assets.len(), 1);
    assert_eq!(repeated.candidate().scene.layers.len(), 2);
}

#[test]
fn distinct_staged_models_publish_render_and_reopen_together() {
    let (root, _) = setup();
    let scene_path = root.join("scene.json");
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&scene_path).unwrap()).unwrap();
    document["assets"] = json!([]);
    document["layers"] = json!([]);
    std::fs::write(&scene_path, serde_json::to_vec(&document).unwrap()).unwrap();
    let project = rve_project::Project::open(&scene_path).unwrap();
    let source_a = root.join("model.glb");
    let source_b = root.join("textured.glb");
    std::fs::write(
        &source_b,
        include_bytes!("../../../examples/gltf-import/static-textured.glb"),
    )
    .unwrap();
    let first = project
        .prepare_linked_model_import(project.scene.clone(), &source_a, false)
        .unwrap()
        .publish()
        .unwrap();
    let second = first
        .prepare_linked_model_import(first.scene.clone(), &source_b, false)
        .unwrap();
    assert_eq!(second.candidate().scene.assets.len(), 2);
    assert_eq!(second.candidate().scene.layers.len(), 2);
    assert_ne!(
        second.candidate().scene.assets[0].id,
        second.candidate().scene.assets[1].id
    );
    assert_ne!(
        second.candidate().scene.assets[0].path,
        second.candidate().scene.assets[1].path
    );

    // Separate the layers in time so both sources are visibly sampled by one renderer.
    let mut timeline = second.candidate().scene.clone();
    timeline.layers[0].end_frame = Some(1);
    timeline.layers[1].start_frame = 1;
    let project = second.with_scene(timeline).unwrap().publish().unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let cube = renderer.render(&project.scene, 0).unwrap().rgba;
    let textured = renderer.render(&project.scene, 1).unwrap().rgba;
    assert!(cube.chunks_exact(4).any(|rgba| rgba[0] > 30));
    assert!(
        textured
            .chunks_exact(4)
            .any(|rgba| rgba[1] > rgba[0].saturating_add(20))
    );
    assert_ne!(cube, textured);
    std::fs::write(
        &scene_path,
        serde_json::to_vec_pretty(&project.scene).unwrap(),
    )
    .unwrap();
    let reopened = rve_project::Project::open(&scene_path).unwrap();
    assert_eq!(reopened.content_hash, project.content_hash);
    let mut reopened_renderer = Renderer::new_with_inputs(
        &reopened.scene,
        reopened.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    assert_eq!(
        reopened_renderer.render(&reopened.scene, 0).unwrap().rgba,
        cube
    );
    assert_eq!(
        reopened_renderer.render(&reopened.scene, 1).unwrap().rgba,
        textured
    );
}

#[test]
fn staged_model_import_captures_reuses_and_never_clobbers() {
    let (root, original) = setup();
    let scene_path = root.join("scene.json");
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&scene_path).unwrap()).unwrap();
    document["assets"] = json!([]);
    document["layers"] = json!([]);
    std::fs::write(&scene_path, serde_json::to_vec(&document).unwrap()).unwrap();
    let limits = rve_scene::ResourceLimits {
        max_assets: 1,
        ..Default::default()
    };
    let project = rve_project::Project::open_with_limits_and_kernels(
        &scene_path,
        &limits,
        rve_render::kernels::TrustedKernelRegistry::builtin(),
    )
    .unwrap();
    let selected = root.join("model.glb");
    let proposal = project
        .prepare_linked_model_import(project.scene.clone(), &selected, false)
        .unwrap();
    let published_path = root.join(proposal.relative_path());
    assert!(!published_path.exists());
    assert!(!proposal.reuses_existing());
    assert_eq!(proposal.candidate().scene.assets.len(), 1);
    assert_eq!(proposal.candidate().scene.layers.len(), 1);

    // Publication uses the staged capture even if the original source subsequently changes.
    std::fs::write(&selected, b"changed after capture").unwrap();
    let first = proposal.publish().unwrap();
    assert_eq!(std::fs::read(&published_path).unwrap(), original);
    assert_eq!(
        first.render_inputs.asset_bytes["model-source"].as_ref(),
        original
    );
    std::fs::write(&selected, &original).unwrap();
    let second_proposal = first
        .prepare_linked_model_import(first.scene.clone(), &selected, false)
        .unwrap();
    assert!(second_proposal.reuses_existing());
    assert_eq!(
        second_proposal.relative_path(),
        published_path.file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(second_proposal.candidate().scene.assets.len(), 1);
    assert_eq!(second_proposal.candidate().scene.layers.len(), 2);
    assert_ne!(
        second_proposal.candidate().scene.layers[0].id,
        second_proposal.candidate().scene.layers[1].id
    );
    let second = second_proposal.publish().unwrap();
    assert_eq!(second.scene.assets.len(), 1);
    assert_eq!(std::fs::read(&published_path).unwrap(), original);

    // A competing destination created after staging must remain byte-for-byte intact.
    let (other_root, other_bytes) = setup();
    let other_scene = other_root.join("scene.json");
    let mut other_document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&other_scene).unwrap()).unwrap();
    other_document["assets"] = json!([]);
    other_document["layers"] = json!([]);
    std::fs::write(&other_scene, serde_json::to_vec(&other_document).unwrap()).unwrap();
    let other = rve_project::Project::open(&other_scene).unwrap();
    let other_selected = other_root.join("model.glb");
    let conflict = other
        .prepare_linked_model_import(other.scene.clone(), &other_selected, false)
        .unwrap();
    let destination = other_root.join(conflict.relative_path());
    std::fs::write(&destination, b"do not replace").unwrap();
    assert!(conflict.publish().is_err());
    assert_eq!(std::fs::read(&destination).unwrap(), b"do not replace");
    assert!(
        other
            .prepare_linked_model_import(other.scene.clone(), &other_selected, false)
            .is_err()
    );
    assert_eq!(std::fs::read(&destination).unwrap(), b"do not replace");
    assert_eq!(std::fs::read(&other_selected).unwrap(), other_bytes);

    #[cfg(unix)]
    {
        let symlink_source = other_root.join("source-link.glb");
        std::os::unix::fs::symlink(&other_selected, &symlink_source).unwrap();
        assert!(
            other
                .prepare_linked_model_import(other.scene.clone(), &symlink_source, false)
                .is_err()
        );
        assert_eq!(std::fs::read(&destination).unwrap(), b"do not replace");

        let (link_root, link_bytes) = setup();
        let link_scene = link_root.join("scene.json");
        let mut link_document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&link_scene).unwrap()).unwrap();
        link_document["assets"] = json!([]);
        link_document["layers"] = json!([]);
        std::fs::write(&link_scene, serde_json::to_vec(&link_document).unwrap()).unwrap();
        let link_project = rve_project::Project::open(&link_scene).unwrap();
        let link_target = link_root.join("protected");
        std::fs::write(&link_target, b"protected content").unwrap();
        let link_destination = link_root.join(format!(
            "rve-model-{}.glb",
            blake3::hash(&link_bytes).to_hex()
        ));
        std::os::unix::fs::symlink(&link_target, &link_destination).unwrap();
        assert!(
            link_project
                .prepare_linked_model_import(
                    link_project.scene.clone(),
                    &link_root.join("model.glb"),
                    false
                )
                .is_err()
        );
        assert_eq!(std::fs::read(&link_target).unwrap(), b"protected content");
    }
}

#[test]
fn linked_source_lights_require_each_reference_and_survive_reopen() {
    let (root, _) = setup();
    let scene_path = root.join("empty.json");
    std::fs::write(
        &scene_path,
        serde_json::to_vec(&json!({
            "schema_version": 35, "name": "source lights", "width": 160, "height": 90,
            "fps": {"numerator": 30, "denominator": 1}, "duration_frames": 3,
            "background": [0, 0, 0, 1], "fonts": [], "assets": [], "layers": []
        }))
        .unwrap(),
    )
    .unwrap();
    let project = rve_project::Project::open(&scene_path).unwrap();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/gltf-import/punctual-box.glb");
    // Source lights are opt-in, and rejection must precede publication.
    assert!(
        project
            .prepare_linked_model_import(project.scene.clone(), &fixture, false)
            .is_err()
    );
    let candidate = project
        .prepare_linked_model_import_with_scene_lights(project.scene.clone(), &fixture, true)
        .unwrap();
    let imported = candidate.publish().unwrap();
    let Content::Scene3dAsset(model) = &imported.scene.layers[0].content else {
        panic!("expected linked model");
    };
    assert!(model.pbr && model.scene_lights);
    let reference = pixels(&imported);
    assert!(reference.chunks_exact(4).any(|rgba| rgba[0] > 20));

    // Reuse the same asset but change its material mode. Its prepared entry
    // must not reuse the other material or a stale strict-admission decision.
    let mut other_material = imported.scene.clone();
    let Content::Scene3dAsset(model) = &mut other_material.layers[0].content else {
        panic!()
    };
    model.pbr = false;
    let other = imported.snapshot_with_scene(other_material).unwrap();
    assert_ne!(pixels(&other), reference);

    let mut disabled = imported.scene.clone();
    let Content::Scene3dAsset(model) = &mut disabled.layers[0].content else {
        panic!()
    };
    model.scene_lights = false;
    assert!(imported.snapshot_with_scene(disabled).is_err());
    let mut unreferenced = imported.scene.clone();
    unreferenced.layers.clear();
    assert!(imported.snapshot_with_scene(unreferenced).is_err());

    // A root mask and an uninstantiated composition still count as references.
    let mut mask_scene = imported.scene.clone();
    mask_scene.layers[0].mask = Some(rve_scene::Mask {
        content: mask_scene.layers[0].content.clone(),
        transform: Default::default(),
        animations: Vec::new(),
        invert: false,
    });
    assert!(imported.snapshot_with_scene(mask_scene.clone()).is_ok());
    let Content::Scene3dAsset(mask) = &mut mask_scene.layers[0].mask.as_mut().unwrap().content
    else {
        panic!()
    };
    mask.scene_lights = false;
    assert!(imported.snapshot_with_scene(mask_scene).is_err());

    let mut child_json = serde_json::to_value(&imported.scene).unwrap();
    child_json["compositions"] = json!([{
        "id": "child", "width": 160, "height": 90, "duration_frames": 3,
        "background": [0, 0, 0, 0], "layers": [child_json["layers"][0].clone()]
    }]);
    // Modern scene versions use the same exact-number reader as a real project.
    let child = rve_scene::parse_scene_bytes(&serde_json::to_vec(&child_json).unwrap()).unwrap();
    assert!(imported.snapshot_with_scene(child).is_ok());
    child_json["compositions"][0]["layers"][0]["content"]["scene_lights"] = false.into();
    let mixed = rve_scene::parse_scene_bytes(&serde_json::to_vec(&child_json).unwrap()).unwrap();
    assert!(imported.snapshot_with_scene(mixed).is_err());

    std::fs::write(&scene_path, serde_json::to_vec(&imported.scene).unwrap()).unwrap();
    let reopened = rve_project::Project::open(&scene_path).unwrap();
    assert_eq!(pixels(&reopened), reference);
    assert_eq!(reopened.content_hash, imported.content_hash);
}
