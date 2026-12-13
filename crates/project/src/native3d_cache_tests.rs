//! A native source and its mask must each contribute their sampled state to cache identity.
use super::*;
use crate::{FrameCache, TEMP_ID};
use rve_render::{Backend, Renderer, scoped_layer_key, scoped_mask_key};
use std::{fs, path::PathBuf, sync::atomic::Ordering};

fn source(clear: [f32; 4]) -> Value {
    json!({"width":8,"height":8,"clear_rgba":clear,"samples":"center",
        "meshes":[],"materials":[],"objects":[],
        "camera":{"pose":{"translation":[0.0,0.0,0.0],"rotation_xyzw":[0.0,0.0,0.0,1.0]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":2.0},"near":1.0,"far":9.0},
        "ambient_rgb":[1.0,1.0,1.0],"lights":[]})
}

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "native3d-cache-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn open(&self, source_color: [f32; 4], mask_color: [f32; 4]) -> Project {
        let path = self.0.join("scene.json");
        let document = json!({"schema_version":15,"name":"native cache","width":8,"height":8,
            "fps":{"numerator":30,"denominator":1},"duration_frames":4,
            "background":[0,0,0,0],"fonts":[],"layers":[
            {"id":"native","content":{"type":"scene3d","scene":source(source_color)},
             "color":[1,1,1,1],"mask":{"content":{"type":"scene3d","scene":source(mask_color)}}}]});
        fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        Project::open(&path).unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn observe(project: &Project, cache: &FrameCache, frame: u64) -> (String, String, String) {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
    let layer = scoped_layer_key("root", "native");
    (
        cache
            .key_with_prepared(project, &prepared, "native3d-test-cpu")
            .unwrap(),
        prepared.native3d_digest(0, &layer).unwrap(),
        prepared
            .native3d_digest(0, &scoped_mask_key(&layer))
            .unwrap(),
    )
}

#[test]
fn static_native_source_and_mask_own_independent_cache_identity() {
    let root = Root::new();
    let cache = FrameCache::new(&root.0, 1024 * 1024).unwrap();
    let red = [1.0, 0.0, 0.0, 1.0];
    let white = [1.0, 1.0, 1.0, 1.0];
    let base = root.open(red, white);
    let first = observe(&base, &cache, 0);
    assert_eq!(first, observe(&base, &cache, 3));
    // Changing only the source changes the source digest and the frame key.
    let changed_source = observe(&root.open([0.0, 1.0, 0.0, 1.0], white), &cache, 0);
    assert_ne!(first.0, changed_source.0);
    assert_ne!(first.1, changed_source.1);
    assert_eq!(first.2, changed_source.2);
    // Changing only mask opacity changes the mask digest and the frame key.
    let changed_mask = observe(&root.open(red, [1.0, 1.0, 1.0, 0.5]), &cache, 0);
    assert_ne!(first.0, changed_mask.0);
    assert_eq!(first.1, changed_mask.1);
    assert_ne!(first.2, changed_mask.2);
}

#[test]
fn project_migrates_to_scene15_without_changing_or_downgrading_source() {
    let root = Root::new();
    let original = root.open([1.0, 0.0, 0.0, 1.0], [1.0; 4]);
    let mut legacy = serde_json::to_value(&original.scene).unwrap();
    legacy["schema_version"] = json!(14);
    legacy["layers"][0]["content"] = json!({"type":"circle","radius":2.0});
    legacy["layers"][0].as_object_mut().unwrap().remove("mask");
    let path = root.0.join("legacy.json");
    let bytes = serde_json::to_vec(&legacy).unwrap();
    fs::write(&path, &bytes).unwrap();
    let old = Project::open(&path).unwrap();
    let migrated = crate::migrate_project(&path, &root.0.join("scene15.json"), 15).unwrap();
    assert_eq!(migrated.scene.schema_version, 15);
    assert_eq!(migrated.scene.layers, old.scene.layers);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    // The explicit migration API never silently downgrades a newer source.
    assert!(crate::migrate_project(&migrated.scene_path, &root.0.join("back.json"), 14).is_err());
    assert!(!root.0.join("back.json").exists());
}

#[test]
fn project_migrates_unowned_scene_to_23_without_implicit_downgrade() {
    let root = Root::new();
    let original = root.open([1.0, 0.0, 0.0, 1.0], [1.0; 4]);
    let migrated =
        crate::migrate_project(&original.scene_path, &root.0.join("scene23.json"), 23).unwrap();
    assert_eq!(migrated.scene.schema_version, 23);
    assert_eq!(migrated.scene.layers, original.scene.layers);
    // A future-scene downgrade must never silently strip or reinterpret content.
    assert!(crate::migrate_project(&migrated.scene_path, &root.0.join("back22.json"), 22).is_err());
    assert!(!root.0.join("back22.json").exists());
}
