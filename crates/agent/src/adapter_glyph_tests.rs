//! Scene14 edit handoff preserves authoritative text and independently editable field roles.

use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "../../../apps/mcp/tests/support/glyph_contract.rs"]
mod fixture;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "glyph-adapter-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("sans.ttf"),
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn scene14_glyph_edit_handoff_preserves_source_mask_fonts_and_held_cache() {
    let root = Root::new();
    let original: Scene = serde_json::from_value(fixture::document()).unwrap();
    original.validate().unwrap();
    let author = Engine::open(&root.0, AgentLimits::default()).unwrap();
    let created = author
        .add_scene(AddScene {
            scene: "glyph.json".into(),
            document: original.clone(),
        })
        .unwrap();
    let first = author
        .preview_frame(PreviewFrame {
            scene: "glyph.json".into(),
            frame: 0,
            output: "first.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    assert!(!first.cache_hit);
    drop(author);
    let editor = Engine::open(&root.0, AgentLimits::default()).unwrap();
    let recovered = editor
        .inspect_project_view(InspectProject {
            scene: "glyph.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(recovered.project.content_hash, created.content_hash);
    assert_eq!(recovered.document.as_ref(), Some(&original));
    let held = editor
        .preview_frame(PreviewFrame {
            scene: "glyph.json".into(),
            frame: 19,
            output: "held.png".into(),
            backend: RenderBackend::Cpu,
            cache: true,
        })
        .unwrap();
    assert!(held.cache_hit);
    assert_eq!(held.frame_hash, first.frame_hash);
    assert_eq!(
        fs::read(root.0.join("first.png")).unwrap(),
        fs::read(root.0.join("held.png")).unwrap()
    );
    let mut changed = recovered.document.unwrap();
    let rve_scene::Content::GlyphField { field } = &mut changed.layers[0].content else {
        panic!("typed glyph source was lost");
    };
    field.operation = rve_scene::GlyphFieldOperation::Intersection;
    field.blobs[0].radius = 9.0;
    let rve_scene::Content::GlyphField { field } =
        &mut changed.layers[0].mask.as_mut().unwrap().content
    else {
        panic!("typed glyph mask was lost");
    };
    field.glyph.alpha_threshold = 224;
    let updated = editor
        .update_scene(UpdateScene {
            scene: "glyph.json".into(),
            expected_hash: recovered.project.content_hash,
            document: changed.clone(),
        })
        .unwrap();
    assert_ne!(updated.content_hash, created.content_hash);
    let after = editor
        .inspect_project_view(InspectProject {
            scene: "glyph.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(after.document, Some(changed.clone()));
    let canary = fs::read(root.0.join("glyph.json")).unwrap();
    for version in 1..=13 {
        let mut legacy = original.clone();
        legacy.schema_version = version;
        // Direct Rust transport must enforce old-version gates before publishing changed bytes.
        assert!(
            editor
                .update_scene(UpdateScene {
                    scene: "glyph.json".into(),
                    expected_hash: updated.content_hash.clone(),
                    document: legacy,
                })
                .is_err()
        );
        assert_eq!(fs::read(root.0.join("glyph.json")).unwrap(), canary);
    }
    let mut unknown = serde_json::to_value(changed).unwrap();
    unknown["layers"][0]["content"]["field"]["glyph"]["execute"] = json!(true);
    assert_eq!(
        editor
            .dispatch(
                "update_scene",
                json!({"scene":"glyph.json","expected_hash":updated.content_hash,"document":unknown}),
            )
            .unwrap_err()
            .code,
        ErrorCode::InvalidRequest
    );
    assert_eq!(fs::read(root.0.join("glyph.json")).unwrap(), canary);
}

#[test]
fn migration_to_fourteen_preserves_scene13_values_and_source_bytes() {
    let root = Root::new();
    let bytes = serde_json::to_vec_pretty(
        &json!({"schema_version":13,"name":"Original glyph migration input",
        "width":16,"height":16,"fps":{"numerator":30,"denominator":1},"duration_frames":4,
        "seed":71,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"kept","color":[1,0,0,1],"content":{"type":"rect","width":8,"height":8}}]}),
    )
    .unwrap();
    let source = root.0.join("scene13.json");
    fs::write(&source, &bytes).unwrap();
    let migrated = rve_project::migrate_project(&source, &root.0.join("v14.json"), 14).unwrap();
    let mut expected: Scene = serde_json::from_slice(&bytes).unwrap();
    expected.schema_version = 14;
    assert_eq!(migrated.scene, expected);
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(
        rve_project::migrate_project(&migrated.scene_path, &root.0.join("downgrade.json"), 13)
            .is_err()
    );
    assert!(!root.0.join("downgrade.json").exists());
}
