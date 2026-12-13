//! Scene17 authoring metadata is a project identity, not a pixel dependency.
use super::*;
use std::sync::atomic::Ordering;

#[test]
fn changing_only_authoring_changes_project_hash_but_not_pixels_or_frame_key() {
    let root = std::env::temp_dir().join(format!(
        "rve-scene17-cache-{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let path = root.join("scene.json");
    let value = serde_json::json!({"schema_version":17,"name":"cache","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[],"layers":[{"id":"box","content":{"type":"rect","width":8,"height":8},
        "color":[1,0,0,1]}]});
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let first = Project::open(&path).unwrap();
    let cache = FrameCache::new(&root, 1024 * 1024).unwrap();
    let first_key = cache.key(&first, 0).unwrap();
    let first_pixels =
        Renderer::new_with_inputs(&first.scene, first.render_inputs.clone(), Backend::Cpu)
            .unwrap()
            .render(&first.scene, 0)
            .unwrap()
            .rgba;
    let mut annotated = value;
    annotated["authoring"] = serde_json::json!({"recipe_id":"demo","recipe_revision":1,
        "instance_id":"main","compiler_version":"rve-recipe-1","storage_hash":"a".repeat(64),
        "compiler_source_hash":"b".repeat(64),"compiler_generated_digest":"c".repeat(64),
        "managed_scene_digest":"d".repeat(64),"bindings":[]});
    fs::write(&path, serde_json::to_vec(&annotated).unwrap()).unwrap();
    let second = Project::open(&path).unwrap();
    let second_key = cache.key(&second, 0).unwrap();
    let second_pixels =
        Renderer::new_with_inputs(&second.scene, second.render_inputs.clone(), Backend::Cpu)
            .unwrap()
            .render(&second.scene, 0)
            .unwrap()
            .rgba;
    assert_ne!(first.content_hash, second.content_hash);
    assert_eq!(first_key, second_key);
    assert_eq!(first_pixels, second_pixels);
    fs::remove_dir_all(root).unwrap();
}
