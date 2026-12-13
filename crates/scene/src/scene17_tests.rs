//! Scene17 keeps recipe metadata explicit and older wire versions frozen.
use crate::*;
use serde_json::{Value, json};

fn document(version: u32) -> Value {
    json!({"schema_version":version,"name":"metadata", "width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,
        "background":[0,0,0,0],"fonts":[],"layers":[]})
}

fn authoring() -> Value {
    json!({"recipe_id":"demo", "recipe_revision":1, "instance_id":"main",
        "compiler_version":"rve-recipe-1", "storage_hash":"a".repeat(64),
        "compiler_source_hash":"b".repeat(64),"compiler_generated_digest":"c".repeat(64),
        "managed_scene_digest":"d".repeat(64),
        "bindings":[{"role":"r/main/items[one]", "member_id":"r.main.items.one"}]})
}

#[test]
fn latest_schema_snapshot_and_previous_versions_remain_frozen() {
    let current: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v17.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(17).unwrap(), current);
    for (version, raw) in [
        (15, include_str!("../../../schema/scene-v15.schema.json")),
        (16, include_str!("../../../schema/scene-v16.schema.json")),
    ] {
        assert_eq!(
            schema_json_for_version(version).unwrap(),
            serde_json::from_str::<Value>(raw).unwrap()
        );
    }
}

#[test]
fn legacy_rejects_authoring_presence_even_when_null() {
    for version in 1..=16 {
        for field in [Value::Null, authoring()] {
            let mut value = document(version);
            value["authoring"] = field;
            assert!(
                serde_json::from_value::<Scene>(value).is_err(),
                "version {version}"
            );
        }
    }
}

#[test]
fn receipt_roundtrip_migration_and_invalid_fields_are_checked() {
    let old: Scene = serde_json::from_value(document(16)).unwrap();
    let mut migrated = migrate_to_v17(&old).unwrap();
    assert!(migrated.authoring.is_none());
    assert_eq!(migrated.layers, old.layers);
    let mut value = document(17);
    value["authoring"] = authoring();
    let scene: Scene = serde_json::from_value(value.clone()).unwrap();
    scene.validate().unwrap();
    assert_eq!(
        serde_json::from_value::<Scene>(serde_json::to_value(&scene).unwrap()).unwrap(),
        scene
    );
    migrated.authoring = scene.authoring.clone();
    assert!(migrated.validate().is_ok());
    for (field, invalid) in [
        ("storage_hash", json!("A".repeat(64))),
        ("compiler_source_hash", json!("short")),
        ("recipe_revision", json!(0)),
        ("compiler_version", json!("unknown")),
        ("instance_id", json!("../invalid")),
    ] {
        let mut bad = value.clone();
        bad["authoring"][field] = invalid;
        assert!(
            serde_json::from_value::<Scene>(bad)
                .unwrap()
                .validate()
                .is_err(),
            "{field}"
        );
    }
    let mut unknown = value.clone();
    unknown["authoring"]["extra"] = json!(1);
    assert!(serde_json::from_value::<Scene>(unknown).is_err());
    let mut duplicate = value;
    duplicate["authoring"]["bindings"] = json!([
        {"role":"one", "member_id":"r.same"},
        {"role":"two", "member_id":"r.same"}]);
    assert!(
        serde_json::from_value::<Scene>(duplicate)
            .unwrap()
            .validate()
            .is_err()
    );
}
