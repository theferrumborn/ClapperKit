//! Scene13 handoff keeps typed brush source and mask data across separate engine sessions.

use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "../../../apps/mcp/tests/support/brush_contract.rs"]
mod fixture;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "brush-adapter-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn scene13_brush_edit_handoff_preserves_typed_source_mask_and_deterministic_parameters() {
    let root = Root::new();
    let original: Scene = serde_json::from_value(fixture::document()).unwrap();
    original.validate().unwrap();
    let author = Engine::open(&root.0, AgentLimits::default()).unwrap();
    let created = author
        .add_scene(AddScene {
            scene: "brush.json".into(),
            document: original.clone(),
        })
        .unwrap();
    drop(author);
    let editor = Engine::open(&root.0, AgentLimits::default()).unwrap();
    let recovered = editor
        .inspect_project_view(InspectProject {
            scene: "brush.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(recovered.project.content_hash, created.content_hash);
    assert_eq!(recovered.document.as_ref(), Some(&original));
    let mut changed = recovered.document.unwrap();
    let rve_scene::Content::BrushStroke { stroke } =
        &mut changed.layers[0].mask.as_mut().unwrap().content
    else {
        panic!("typed brush mask was lost");
    };
    stroke.grain.amount = 0.75;
    stroke.seed = 91;
    let updated = editor
        .update_scene(UpdateScene {
            scene: "brush.json".into(),
            expected_hash: recovered.project.content_hash,
            document: changed.clone(),
        })
        .unwrap();
    assert_ne!(updated.content_hash, created.content_hash);
    let after = editor
        .inspect_project_view(InspectProject {
            scene: "brush.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(after.document, Some(changed));
    let canary = fs::read(root.0.join("brush.json")).unwrap();
    for version in 1..=12 {
        let mut legacy = original.clone();
        legacy.schema_version = version;
        // Programmatic transport must enforce the same old-version gate as JSON parsing.
        assert!(
            editor
                .update_scene(UpdateScene {
                    scene: "brush.json".into(),
                    expected_hash: updated.content_hash.clone(),
                    document: legacy
                })
                .is_err()
        );
        assert_eq!(fs::read(root.0.join("brush.json")).unwrap(), canary);
    }
}

#[test]
fn migration_to_thirteen_preserves_existing_author_data_and_source_bytes() {
    let root = Root::new();
    let bytes = serde_json::to_vec_pretty(&json!({"schema_version":12,"name":"Original migration input","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":4,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"kept","color":[1,0,0,1],"content":{"type":"rect","width":8,"height":8}}]})).unwrap();
    let source = root.0.join("scene.json");
    fs::write(&source, &bytes).unwrap();
    let migrated = rve_project::migrate_project(&source, &root.0.join("v13.json"), 13).unwrap();
    let mut expected: Scene = serde_json::from_slice(&bytes).unwrap();
    expected.schema_version = 13;
    assert_eq!(migrated.scene, expected);
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(
        rve_project::migrate_project(&migrated.scene_path, &root.0.join("downgrade.json"), 12)
            .is_err()
    );
    assert!(!root.0.join("downgrade.json").exists());
}
