//! Scene12 transport preserves typed author data without widening earlier source contracts.

use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "../../../apps/mcp/tests/support/pixel_contract.rs"]
mod fixture;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "pixel-adapter-{}-{}",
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
fn scene12_edit_handoff_preserves_indices_palettes_samplers_and_owner_contracts() {
    let root = Root::new();
    fs::write(root.0.join("tile.png"), fixture::indexed_png()).unwrap();
    let original: Scene = serde_json::from_value(fixture::document()).unwrap();
    original.validate().unwrap();
    let author = Engine::open(&root.0, AgentLimits::default()).unwrap();
    let created = author
        .add_scene(AddScene {
            scene: "pixel.json".into(),
            document: original.clone(),
        })
        .unwrap();
    drop(author);
    let editor = Engine::open(&root.0, AgentLimits::default()).unwrap();
    let recovered = editor
        .inspect_project_view(InspectProject {
            scene: "pixel.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(recovered.project.content_hash, created.content_hash);
    assert_eq!(recovered.document.as_ref(), Some(&original));
    let mut changed = recovered.document.unwrap();
    if let rve_scene::Content::IndexedImage {
        palette: rve_scene::IndexedPalette::Embedded { cycle: Some(cycle) },
        ..
    } = &mut changed.layers[0].content
    {
        cycle.phase_offset = 1;
    } else {
        panic!("typed indexed binding was lost");
    }
    let updated = editor
        .update_scene(UpdateScene {
            scene: "pixel.json".into(),
            expected_hash: recovered.project.content_hash,
            document: changed.clone(),
        })
        .unwrap();
    assert_ne!(updated.content_hash, created.content_hash);
    let after = editor
        .inspect_project_view(InspectProject {
            scene: "pixel.json".into(),
            include_document: true,
            audio_analysis: None,
            recipe_storage_hash: None,
        })
        .unwrap();
    assert_eq!(after.document, Some(changed));
    let canary = fs::read(root.0.join("pixel.json")).unwrap();
    let mut legacy = original;
    legacy.schema_version = 11;
    assert!(
        editor
            .update_scene(UpdateScene {
                scene: "pixel.json".into(),
                expected_hash: updated.content_hash,
                document: legacy
            })
            .is_err()
    );
    assert_eq!(fs::read(root.0.join("pixel.json")).unwrap(), canary);
}

#[test]
fn migration_to_twelve_preserves_old_author_data_and_keeps_new_fields_absent() {
    let root = Root::new();
    let bytes = serde_json::to_vec_pretty(&json!({"schema_version":11,"name":"Original migration input","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":4,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"kept","color":[1,0,0,1],"content":{"type":"rect","width":8,"height":8}}]})).unwrap();
    let source = root.0.join("scene.json");
    fs::write(&source, &bytes).unwrap();
    let migrated = rve_project::migrate_project(&source, &root.0.join("v12.json"), 12).unwrap();
    let mut expected: Scene = serde_json::from_slice(&bytes).unwrap();
    expected.schema_version = 12;
    assert_eq!(migrated.scene, expected);
    assert!(migrated.scene.layers[0].sampling.is_none());
    assert!(migrated.scene.output.is_none());
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(
        rve_project::migrate_project(&migrated.scene_path, &root.0.join("downgrade.json"), 11)
            .is_err()
    );
    assert!(!root.0.join("downgrade.json").exists());
}
