//! Actual CLI admission, migration and preview for ordered Scene21 3D alpha blending.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn root() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "scene21-blend-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn invoke(args: &[&str], success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(if success {
        &result.stdout
    } else {
        &result.stderr
    })
    .unwrap()
}

#[test]
fn cli_accepts_scene21_blend_preserves_old_wire_and_renders_ordered_layers() {
    let root = root();
    let source: Value = serde_json::from_str(include_str!(
        "../../../fixtures/scene21-blend-v1/scene.json"
    ))
    .unwrap();
    let scene = root.join("scene.json");
    fs::write(&scene, serde_json::to_vec_pretty(&source).unwrap()).unwrap();
    assert_eq!(
        invoke(&["validate", scene.to_str().unwrap()], true)["schema_version"],
        21
    );
    let preview = root.join("preview.png");
    invoke(
        &[
            "preview",
            scene.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            preview.to_str().unwrap(),
            "--no-cache",
        ],
        true,
    );
    let mut reversed = source.clone();
    reversed["layers"][0]["content"]["scene"]["objects"]
        .as_array_mut()
        .unwrap()
        .swap(2, 3);
    let reverse_scene = root.join("reverse.json");
    fs::write(
        &reverse_scene,
        serde_json::to_vec_pretty(&reversed).unwrap(),
    )
    .unwrap();
    let reverse_preview = root.join("reverse.png");
    invoke(
        &[
            "preview",
            reverse_scene.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            reverse_preview.to_str().unwrap(),
            "--no-cache",
        ],
        true,
    );
    // Order affects the actual rendered pixels, so an opaque/no-op implementation cannot pass.
    assert_ne!(
        fs::read(&preview).unwrap(),
        fs::read(&reverse_preview).unwrap()
    );
    // Fractional casters must not silently become opaque depth-only shadows.
    let mut invalid_caster = source.clone();
    invalid_caster["layers"][0]["content"]["scene"]["objects"][2]["casts_shadow"] = json!(true);
    let invalid_caster_scene = root.join("invalid-caster.json");
    fs::write(
        &invalid_caster_scene,
        serde_json::to_vec_pretty(&invalid_caster).unwrap(),
    )
    .unwrap();
    invoke(&["validate", invalid_caster_scene.to_str().unwrap()], false);
    let mut invalid = source.clone();
    invalid["schema_version"] = json!(20);
    let invalid_scene = root.join("invalid-old.json");
    fs::write(&invalid_scene, serde_json::to_vec_pretty(&invalid).unwrap()).unwrap();
    invoke(&["validate", invalid_scene.to_str().unwrap()], false);
    // A valid Scene20 can explicitly migrate without changing its rendered appearance.
    for i in [2, 3] {
        invalid["layers"][0]["content"]["scene"]["materials"][i]["alpha"] =
            json!({"type":"opaque"});
    }
    let legacy = root.join("legacy.json");
    fs::write(&legacy, serde_json::to_vec_pretty(&invalid).unwrap()).unwrap();
    let migrated = root.join("migrated.json");
    assert_eq!(
        invoke(
            &[
                "migrate",
                legacy.to_str().unwrap(),
                "--output",
                migrated.to_str().unwrap(),
                "--target-version",
                "21"
            ],
            true
        )["schema_version"],
        21
    );
    let legacy_png = root.join("legacy.png");
    let migrated_png = root.join("migrated.png");
    for (scene, image) in [(&legacy, &legacy_png), (&migrated, &migrated_png)] {
        invoke(
            &[
                "preview",
                scene.to_str().unwrap(),
                "--frame",
                "0",
                "--output",
                image.to_str().unwrap(),
                "--no-cache",
            ],
            true,
        );
    }
    assert_eq!(
        fs::read(legacy_png).unwrap(),
        fs::read(migrated_png).unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}
