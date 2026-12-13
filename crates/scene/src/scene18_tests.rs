//! Scene18 owns only bounded metadata; it does not depend on source availability.
use crate::*;
use serde_json::{Value, json};

fn document(version: u32) -> Value {
    json!({"schema_version":version,"name":"instances","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,
        "background":[0,0,0,0],"fonts":[],"layers":[]})
}

fn instance(id: &str) -> Value {
    json!({"version":1,"recipe_id":"recipe","recipe_revision":1,"instance_id":id,
        "compiler_version":"rve-recipe-1","storage_hash":"a".repeat(64),
        "compiler_source_hash":"b".repeat(64),"compiler_generated_digest":"c".repeat(64),
        "subtree_digest":"d".repeat(64),"owner_layer_id":format!("owner.{id}"),
        "root_composition_id":format!("comp.{id}"),"composition_ids":[format!("comp.{id}")],
        "bindings":[{"role":"group/item", "member_id":format!("member.{id}")}]})
}

#[test]
fn old_contracts_reject_new_field_even_empty_and_null() {
    for version in 1..=17 {
        for value in [Value::Null, json!([]), json!([instance("a")])] {
            let mut doc = document(version);
            doc["authoring_instances"] = value;
            assert!(
                serde_json::from_value::<Scene>(doc).is_err(),
                "version {version}"
            );
        }
    }
    let snapshot: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v17.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(17).unwrap(), snapshot);
}

#[test]
fn instances_roundtrip_stale_records_and_independent_identity_constraints() {
    let mut doc = document(18);
    // Unresolved ownership metadata does not make standalone rendering invalid.
    doc["authoring_instances"] = json!([instance("a"), instance("b")]);
    let scene: Scene = serde_json::from_value(doc.clone()).unwrap();
    scene.validate().unwrap();
    assert_eq!(
        serde_json::from_value::<Scene>(serde_json::to_value(&scene).unwrap()).unwrap(),
        scene
    );
    for field in ["instance_id", "owner_layer_id"] {
        let mut bad = doc.clone();
        bad["authoring_instances"][1][field] = bad["authoring_instances"][0][field].clone();
        assert!(
            serde_json::from_value::<Scene>(bad)
                .unwrap()
                .validate()
                .is_err(),
            "{field}"
        );
    }
    let mut bad = doc.clone();
    bad["authoring_instances"][1]["composition_ids"] = json!(["comp.a", "comp.b"]);
    assert!(
        serde_json::from_value::<Scene>(bad)
            .unwrap()
            .validate()
            .is_err()
    );
    let mut bad = doc.clone();
    bad["authoring_instances"][0]["composition_ids"] = json!(["unrelated"]);
    assert!(
        serde_json::from_value::<Scene>(bad)
            .unwrap()
            .validate()
            .is_err()
    );
    for (field, invalid) in [
        ("version", json!(2)),
        ("storage_hash", json!("A".repeat(64))),
        ("owner_layer_id", json!("../outside")),
        ("compiler_version", json!("unknown")),
    ] {
        let mut bad = doc.clone();
        bad["authoring_instances"][0][field] = invalid;
        assert!(
            serde_json::from_value::<Scene>(bad)
                .unwrap()
                .validate()
                .is_err(),
            "{field}"
        );
    }
    let mut extra = doc;
    extra["authoring_instances"][0]["unknown"] = json!(true);
    assert!(serde_json::from_value::<Scene>(extra).is_err());
}

#[test]
fn ownership_modes_and_count_limits_are_explicit() {
    let mut doc = document(18);
    doc["authoring_instances"] = json!([instance("a")]);
    doc["authoring"] = json!({"recipe_id":"recipe","recipe_revision":1,
        "instance_id":"legacy","compiler_version":"rve-recipe-1",
        "storage_hash":"a".repeat(64),"compiler_source_hash":"b".repeat(64),
        "compiler_generated_digest":"c".repeat(64),"managed_scene_digest":"d".repeat(64),"bindings":[]});
    assert!(
        serde_json::from_value::<Scene>(doc)
            .unwrap()
            .validate()
            .is_err()
    );
    let mut doc = document(18);
    doc["authoring_instances"] =
        Value::Array((0..65).map(|i| instance(&format!("i{i}"))).collect());
    assert!(
        serde_json::from_value::<Scene>(doc)
            .unwrap()
            .validate()
            .is_err()
    );
}

#[test]
fn migration_rejects_legacy_ownership_without_source_aware_recomposition() {
    let mut doc = document(17);
    doc["authoring"] = json!({"recipe_id":"recipe","recipe_revision":1,
        "instance_id":"legacy","compiler_version":"rve-recipe-1",
        "storage_hash":"a".repeat(64),"compiler_source_hash":"b".repeat(64),
        "compiler_generated_digest":"c".repeat(64),"managed_scene_digest":"d".repeat(64),"bindings":[]});
    let old: Scene = serde_json::from_value(doc).unwrap();
    // Changing the version invalidates a whole-scene ownership receipt.
    assert!(migrate_to_v18(&old).is_err());
    assert_eq!(migrate_to_v17(&old).unwrap(), old);
    let schema = schema_json_for_version(18).unwrap();
    let snapshot: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v18.schema.json")).unwrap();
    assert_eq!(schema, snapshot);
    assert_eq!(schema["properties"]["schema_version"]["const"], 18);
    assert_eq!(schema["properties"]["authoring_instances"]["maxItems"], 64);
}
