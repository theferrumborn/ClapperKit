//! HDR sources use the same immutable project snapshots and cache identity as other assets.
use rve_scene::{Asset, AssetKind, ResourceLimits};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

fn setup() -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "hdr-capture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&root).unwrap();
    let scene = rve_project::create_project(&root.join("project"), "flat-vector").unwrap();
    (root, scene)
}

#[test]
fn hdr_snapshot_changes_project_identity_and_rejects_paths_and_budgets() {
    let (root, scene_path) = setup();
    let project_root = scene_path.parent().unwrap();
    let mut scene = rve_project::Project::open(&scene_path).unwrap().scene;
    scene.schema_version = 35;
    scene.assets.push(Asset {
        id: "environment".into(),
        path: "environment.hdr".into(),
        kind: AssetKind::Hdr,
    });
    // Use a renderable 2:1 HDR fixture. Each scanline contains four eight-byte channel runs.
    let mut fixture = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n".to_vec();
    for _ in 0..4 {
        fixture.extend([2, 2, 0, 8, 136, 128, 136, 96, 136, 64, 136, 129]);
    }
    let hdr = fixture.as_slice();
    std::fs::write(project_root.join("environment.hdr"), hdr).unwrap();
    rve_project::atomic_write(&scene_path, &serde_json::to_vec_pretty(&scene).unwrap()).unwrap();
    let first = rve_project::Project::open(&scene_path).unwrap();
    assert_eq!(&*first.render_inputs.asset_bytes["environment"], hdr);
    let mut changed = hdr.to_vec();
    *changed.last_mut().unwrap() = 130;
    std::fs::write(project_root.join("environment.hdr"), &changed).unwrap();
    let second = rve_project::Project::open(&scene_path).unwrap();
    assert_ne!(first.content_hash, second.content_hash);
    assert_ne!(
        first.render_inputs.fingerprint(),
        second.render_inputs.fingerprint()
    );
    assert_eq!(&*first.render_inputs.asset_bytes["environment"], hdr);
    // The archive must contain the original captured bytes, not the changed on-disk file.
    let archive_path = root.join("inputs.rvedecl");
    let options = rve_project::project_package::CapturedPackageOptions {
        archive_byte_budget: 128 * 1024 * 1024,
        extras: None,
        managed_source_budget: None,
    };
    let package = rve_project::project_package::prepare_captured_declared_inputs(
        &first,
        first.scene.clone(),
        &archive_path,
        &ResourceLimits::default(),
        &options,
        || false,
    )
    .unwrap();
    package.publish().unwrap();
    let archive = std::fs::read(&archive_path).unwrap();
    let manifest_len = u64::from_le_bytes(archive[8..16].try_into().unwrap()) as usize;
    let manifest: serde_json::Value =
        serde_json::from_slice(&archive[16..16 + manifest_len]).unwrap();
    assert!(
        manifest["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "environment" && item["role"] == "visual")
    );
    assert!(archive.windows(hdr.len()).any(|bytes| bytes == hdr));
    let mut oversized = first.render_inputs.clone();
    oversized.asset_bytes.insert(
        "environment".into(),
        Arc::from(vec![0; rve_scene::MAX_HDR_ASSET_BYTES as usize + 1]),
    );
    assert!(
        oversized
            .validate(&scene, &ResourceLimits::default())
            .is_err()
    );
    let small_budget = ResourceLimits {
        max_total_asset_bytes: hdr.len() as u64 - 1,
        ..Default::default()
    };
    assert!(first.render_inputs.validate(&scene, &small_budget).is_err());
    // A real oversized source must fail before it can enter the immutable snapshot.
    let big = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(project_root.join("environment.hdr"))
        .unwrap();
    big.set_len(rve_scene::MAX_HDR_ASSET_BYTES + 1).unwrap();
    drop(big);
    assert!(rve_project::Project::open(&scene_path).is_err());
    let mut traversal = scene.clone();
    traversal.assets[0].path = "../escape.hdr".into();
    assert!(traversal.validate().is_err());
    let mut frozen = scene.clone();
    frozen.schema_version = 34;
    assert!(frozen.validate().is_err());
    assert!(
        rve_scene::parse_scene_bytes_with_limit(
            &serde_json::to_vec(&frozen).unwrap(),
            ResourceLimits::default().max_scene_bytes
        )
        .is_err()
    );
    std::fs::remove_file(project_root.join("environment.hdr")).unwrap();
    assert!(rve_project::Project::open(&scene_path).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn hdr_reference_rejects_wrong_kind_missing_ids_and_frozen_versions() {
    let source = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/native3d-orbit/scene.json"),
    )
    .unwrap();
    let mut wire: serde_json::Value = serde_json::from_slice(&source).unwrap();
    wire["schema_version"] = 35.into();
    wire["assets"] = serde_json::json!([{"id":"sky","path":"sky.hdr","kind":"hdr"}]);
    wire["layers"][0]["content"]["scene"]["environment_asset"] = "sky".into();
    let parse = |value: &serde_json::Value| {
        rve_scene::parse_scene_bytes_with_limit(
            &serde_json::to_vec(value).unwrap(),
            ResourceLimits::default().max_scene_bytes,
        )
    };
    let accepted = parse(&wire).unwrap();
    assert!(accepted.validate().is_ok());
    let mut wrong_kind = wire.clone();
    wrong_kind["assets"][0]["kind"] = "png".into();
    assert!(parse(&wrong_kind).unwrap().validate().is_err());
    let mut missing = wire.clone();
    missing["layers"][0]["content"]["scene"]["environment_asset"] = "missing".into();
    assert!(parse(&missing).unwrap().validate().is_err());
    let mut old = wire.clone();
    old["schema_version"] = 34.into();
    old["assets"][0]["kind"] = "png".into();
    assert!(parse(&old).is_err());
    // A hidden mask must not bypass the version check or the root asset binding.
    let mut masked = wire.clone();
    let native = masked["layers"][0]["content"].clone();
    masked["layers"][0]["mask"] = serde_json::json!({"content": native, "invert": false});
    masked["layers"][0]["mask"]["content"]["scene"]["environment_asset"] = "missing".into();
    assert!(parse(&masked).unwrap().validate().is_err());
}
