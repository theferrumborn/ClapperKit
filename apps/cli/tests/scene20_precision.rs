//! Public-process proof of versioned numeric precision and migration safety.

use rve_render::Renderer;
use rve_scene::Scene;
use serde_json::Value;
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
            "cli-scene20-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir(&path).unwrap();
    path
}

fn rve(args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if success {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap()
}

#[test]
fn scene20_cli_preserves_precision_and_migration_preserves_loaded_legacy_values() {
    let root = root();
    let mut direct: Scene = serde_json::from_str(include_str!(
        "../../../fixtures/float-impact-v1/scene-positive.json"
    ))
    .unwrap();
    // Restore the original value lost by the frozen legacy parser in this counterexample.
    direct.layers[0].transform.x = f64::from_bits(100_000_000_f64.to_bits() - 1);
    direct.schema_version = 20;
    direct.validate().unwrap();
    let bytes = serde_json::to_vec_pretty(&direct).unwrap();
    let exact = root.join("exact.json");
    fs::write(&exact, &bytes).unwrap();
    assert!(serde_json::from_slice::<Scene>(&bytes).is_err());
    assert_eq!(
        rve(&["validate", exact.to_str().unwrap()], true)["schema_version"],
        20
    );
    let info = rve(&["inspect", exact.to_str().unwrap()], true);
    assert_eq!(info["schema_version"], 20);
    assert_eq!(info["layers"], 1);
    let expected = root.join("expected.png");
    Renderer::new(&direct, &root)
        .unwrap()
        .render(&direct, 0)
        .unwrap()
        .save_png(&expected)
        .unwrap();
    let preview = root.join("exact.png");
    rve(
        &[
            "preview",
            exact.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            preview.to_str().unwrap(),
            "--no-cache",
        ],
        true,
    );
    assert_eq!(fs::read(&preview).unwrap(), fs::read(expected).unwrap());

    // Loading Scene19 must retain the legacy interpretation; upgrading cannot recover lost bits.
    direct.schema_version = 19;
    let legacy_path = root.join("legacy.json");
    fs::write(&legacy_path, serde_json::to_vec_pretty(&direct).unwrap()).unwrap();
    let before = fs::read(&legacy_path).unwrap();
    let legacy: Scene = serde_json::from_slice(&before).unwrap();
    assert_ne!(
        legacy.layers[0].transform.x.to_bits(),
        direct.layers[0].transform.x.to_bits()
    );
    let legacy_png = root.join("legacy.png");
    rve(
        &[
            "preview",
            legacy_path.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            legacy_png.to_str().unwrap(),
            "--no-cache",
        ],
        true,
    );
    assert_ne!(fs::read(&preview).unwrap(), fs::read(&legacy_png).unwrap());
    let migrated = root.join("migrated.json");
    assert_eq!(
        rve(
            &[
                "migrate",
                legacy_path.to_str().unwrap(),
                "--output",
                migrated.to_str().unwrap(),
                "--target-version",
                "20"
            ],
            true
        )["schema_version"],
        20
    );
    let loaded = rve_scene::parse_scene_bytes(&fs::read(&migrated).unwrap()).unwrap();
    assert_eq!(
        loaded.layers[0].transform.x.to_bits(),
        legacy.layers[0].transform.x.to_bits()
    );
    assert_eq!(fs::read(&legacy_path).unwrap(), before);
    let migrated_png = root.join("migrated.png");
    rve(
        &[
            "preview",
            migrated.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            migrated_png.to_str().unwrap(),
            "--no-cache",
        ],
        true,
    );
    assert_eq!(
        fs::read(&legacy_png).unwrap(),
        fs::read(migrated_png).unwrap()
    );

    // A duplicate version or unknown field must never bypass byte-policy admission.
    let malformed = root.join("malformed.json");
    let text = String::from_utf8(bytes).unwrap();
    for invalid in [
        text.replacen('{', "{\"schema_version\":19,", 1),
        text.replacen('{', "{\"unknown_precision_field\":1,", 1),
    ] {
        fs::write(&malformed, invalid).unwrap();
        rve(&["validate", malformed.to_str().unwrap()], false);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn generic_owned_migration_is_rejected_before_publishing() {
    use rve_project::style::{
        self, RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope,
    };
    let root = root();
    let font_dir = root.join("assets/fonts");
    fs::create_dir_all(&font_dir).unwrap();
    fs::write(
        font_dir.join("NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition: RecipeDefinition =
        serde_json::from_str(include_str!("../../../presets/recipes/hud-orbital-v1.json")).unwrap();
    let request: RecipeRequest = serde_json::from_str(include_str!(
        "../../../examples/hud-recipes/orbital-a.request.json"
    ))
    .unwrap();
    let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition,
        request,
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    });
    let hash = blake3::hash(&serde_json::to_vec(&source).unwrap())
        .to_hex()
        .to_string();
    let scene = style::compile_managed_scene(&source, &hash).unwrap();
    let input = root.join("owned.json");
    let original = serde_json::to_vec_pretty(&scene).unwrap();
    fs::write(&input, &original).unwrap();
    for version in ["18", "19", "20"] {
        let output = root.join(format!("owned-{version}.json"));
        rve(
            &[
                "migrate",
                input.to_str().unwrap(),
                "--output",
                output.to_str().unwrap(),
                "--target-version",
                version,
            ],
            false,
        );
        assert!(!output.exists());
        assert_eq!(fs::read(&input).unwrap(), original);
    }
    fs::remove_dir_all(root).unwrap();
}
