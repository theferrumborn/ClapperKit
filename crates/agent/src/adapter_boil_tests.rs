//! Transport-neutral compatibility checks for the new geometry document version.

use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "boil-adapter-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn restore_frozen_refs(root: &Value, schema: &mut Value, prefix: &str) {
    match schema {
        Value::Object(object) => {
            if let Some(reference) = object.get_mut("$ref") {
                let text = reference.as_str().unwrap();
                assert!(text.starts_with(prefix));
                assert!(root.pointer(text.strip_prefix('#').unwrap()).is_some());
                *reference = format!("#{}", text.strip_prefix(prefix).unwrap()).into();
            }
            for child in object.values_mut() {
                restore_frozen_refs(root, child, prefix);
            }
        }
        Value::Array(array) => {
            for child in array {
                restore_frozen_refs(root, child, prefix);
            }
        }
        _ => {}
    }
}

#[test]
fn compiler_one_result_keeps_a_strict_frozen_scene10_schema() {
    let schema =
        serde_json::to_value(schemars::schema_for!(rve_project::style::RecipeResult)).unwrap();
    let prefix = "#/$defs/RecipeCompilerSceneV10";
    assert_eq!(schema["properties"]["scene"]["$ref"], prefix);
    let mut actual = schema.pointer(&prefix[1..]).unwrap().clone();
    restore_frozen_refs(&schema, &mut actual, prefix);
    let mut expected: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v10.schema.json")).unwrap();
    expected.as_object_mut().unwrap().remove("$id");
    expected.as_object_mut().unwrap().remove("$schema");
    // Exact frozen equality preserves every field/variant constraint, not just its header.
    assert_eq!(actual, expected);
    assert_eq!(actual["properties"]["schema_version"]["const"], 10);
    assert!(
        actual["$defs"]["Layer"]["properties"]
            .get("geometry")
            .is_none()
    );
    let supported = rve_project::style::supported_capabilities();
    assert_eq!(supported.len(), 16);
    assert!(!supported.contains(&rve_project::style::Capability::LineBoil));
    assert!(!supported.contains(&rve_project::style::Capability::Rigs));
    assert!(!supported.contains(&rve_project::style::Capability::Camera2d5));
}

#[test]
fn explicit_project_migration_to_eleven_preserves_legacy_data_and_enables_nothing() {
    let root = Root::new();
    let source = root.0.join("scene.json");
    let bytes = serde_json::to_vec_pretty(
        &json!({"schema_version":10,"name":"Original unchanged migration study",
        "width":16,"height":16,"fps":{"numerator":30,"denominator":1},"duration_frames":4,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"kept","color":[1,0,0,1],
            "content":{"type":"rect","width":8,"height":8}}]}),
    )
    .unwrap();
    fs::write(&source, &bytes).unwrap();
    let output = root.0.join("v11.json");
    let migrated = rve_project::migrate_project(&source, &output, 11).unwrap();
    assert_eq!(migrated.scene.schema_version, 11);
    assert!(migrated.scene.layers[0].geometry.is_none());
    assert_eq!(fs::read(&source).unwrap(), bytes);
    let mut expected: Scene = serde_json::from_slice(&bytes).unwrap();
    expected.schema_version = 11;
    assert_eq!(migrated.scene, expected);
    assert!(rve_project::migrate_project(&output, &root.0.join("downgrade.json"), 10).is_err());
    assert!(!root.0.join("downgrade.json").exists());
}
