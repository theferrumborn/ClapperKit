use super::*;
use crate::vector::VectorPath;
use serde_json::{Value, json};

fn path() -> Value {
    json!({"commands":[{"type":"move","to":[0,0]},
        {"type":"line","to":[8,0]},{"type":"line","to":[8,8]},
        {"type":"line","to":[0,8]},{"type":"close"}]})
}
fn boil() -> Value {
    json!({"path_id":"outline","drawing_rate_hz":{"numerator":12,"denominator":1},
        "amplitude":[1,2],"seed":19,"point_ids":["a","b","c","d"]})
}
fn wire() -> Value {
    json!({"schema_version":11,"name":"Independent geometry contract","width":24,"height":24,
        "fps":{"numerator":30,"denominator":1},"duration_frames":60,"background":[0,0,0,0],
        "fonts":[],"layers":[{"id":"ink","color":[1,1,1,1],
            "content":{"type":"vector","shape":{"source":{"type":"inline","path":path()}}},
            "geometry":{"source_boil":boil()}}]})
}
fn scene() -> Scene {
    serde_json::from_value(wire()).unwrap()
}
fn resolved(value: Value) -> VectorPath {
    serde_json::from_value(value).unwrap()
}
fn config() -> LineBoil {
    serde_json::from_value(boil()).unwrap()
}

#[test]
fn geometry_presence_is_rejected_in_all_ten_frozen_documents() {
    for version in 1..=10 {
        let mut old = wire();
        old["schema_version"] = version.into();
        old["layers"][0]["content"] = json!({"type":"rect","width":2,"height":2});
        for geometry in [Value::Null, json!({}), json!({"source_boil":boil()})] {
            old["layers"][0]["geometry"] = geometry.clone();
            assert!(
                serde_json::from_value::<Scene>(old.clone()).is_err(),
                "version{version}"
            );
            if version >= 5 {
                let mut nested = old.clone();
                nested["layers"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("geometry");
                nested["compositions"] = json!([{"id":"unused","width":2,"height":2,
                    "duration_frames":60,"background":[0,0,0,0],"layers":[{
                        "id":"part","content":{"type":"rect","width":1,"height":1},
                        "color":[1,1,1,1],"geometry":geometry}]}]);
                assert!(serde_json::from_value::<Scene>(nested).is_err());
            }
        }
    }
    for pointer in ["/layers/0/geometry", "/layers/0/geometry/source_boil"] {
        let mut value = wire();
        value
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), true.into());
        assert!(serde_json::from_value::<Scene>(value).is_err());
    }
    let valid = scene();
    valid.validate().unwrap();
    assert_eq!(
        serde_json::from_value::<Scene>(serde_json::to_value(&valid).unwrap()).unwrap(),
        valid
    );
}

#[test]
fn modifiers_require_the_corresponding_vector_and_nonempty_configuration() {
    let mut value = wire();
    value["layers"][0]["geometry"] = json!({});
    assert!(
        serde_json::from_value::<Scene>(value.clone())
            .unwrap()
            .validate()
            .is_err()
    );
    value["layers"][0]["geometry"] = json!({"mask_boil":boil()});
    assert!(
        serde_json::from_value::<Scene>(value.clone())
            .unwrap()
            .validate()
            .is_err()
    );
    value["layers"][0]["mask"] = json!({"content":{"type":"circle","radius":2}});
    assert!(
        serde_json::from_value::<Scene>(value.clone())
            .unwrap()
            .validate()
            .is_err()
    );
    value["layers"][0]["mask"]["content"] = value["layers"][0]["content"].clone();
    serde_json::from_value::<Scene>(value)
        .unwrap()
        .validate()
        .unwrap();
    let mut old = scene();
    old.schema_version = 10;
    assert!(
        old.validate()
            .unwrap_err()
            .iter()
            .any(|error| error.path.ends_with(".geometry"))
    );
}

#[test]
fn all_scalar_and_identity_parameters_validate_before_alias_allocation() {
    let limits = ResourceLimits::default();
    for amplitude in [
        [-1.0, 0.0],
        [f64::NAN, 0.0],
        [0.0, f64::INFINITY],
        [limits.max_abs_coordinate + 1.0, 0.0],
    ] {
        let mut spec = config();
        spec.amplitude = amplitude;
        assert!(spec.validate_parameters(&limits).is_err());
    }
    for rate in [
        FrameRate {
            numerator: 0,
            denominator: 1,
        },
        FrameRate {
            numerator: 1,
            denominator: 0,
        },
    ] {
        let mut spec = config();
        spec.drawing_rate_hz = rate;
        assert!(spec.validate_parameters(&limits).is_err());
    }
    for id in ["", "space key", "../", "ç"] {
        let mut spec = config();
        spec.path_id = id.into();
        assert!(spec.validate_parameters(&limits).is_err());
        let mut spec = config();
        spec.point_ids[0] = id.into();
        assert!(spec.validate_parameters(&limits).is_err());
    }
    let mut spec = config();
    spec.point_ids = vec!["a".into(); 49_153];
    assert!(
        spec.validate_parameters(&limits)
            .unwrap_err()
            .contains("count")
    );
    spec = config();
    spec.amplitude = [-0.0, 0.0];
    assert!(!spec.is_active());
    spec.validate_resolved(&resolved(path()), None, &limits)
        .unwrap();
    spec.amplitude[1] = f64::MIN_POSITIVE;
    assert!(spec.is_active());
}

#[test]
fn resolved_slot_order_counts_cubic_controls_and_close_adds_none() {
    let source = resolved(json!({"commands":[{"type":"move","to":[0,0]},
        {"type":"cubic","control1":[0,0],"control2":[4,6],"to":[8,8]},
        {"type":"line","to":[0,0]},{"type":"close"}]}));
    assert_eq!(control_point_count(&source).unwrap(), 5);
    let mut spec = config();
    spec.point_ids = ["a", "a", "handle", "b", "a"].map(str::to_string).into();
    spec.validate_resolved(&source, None, &ResourceLimits::default())
        .unwrap();
    spec.point_ids.swap(1, 2);
    assert!(
        spec.validate_resolved(&source, None, &ResourceLimits::default())
            .unwrap_err()
            .contains("aliased")
    );
    spec.point_ids.pop();
    assert!(
        spec.validate_resolved(&source, None, &ResourceLimits::default())
            .unwrap_err()
            .contains("count")
    );
}

#[test]
fn shared_ids_and_explicit_closing_anchors_are_checked_even_at_zero_amplitude() {
    let source = resolved(json!({"commands":[{"type":"move","to":[0,0]},
        {"type":"line","to":[8,0]},{"type":"line","to":[8,8]},
        {"type":"line","to":[0,0]},{"type":"close"}]}));
    let mut spec = config();
    spec.amplitude = [0.0; 2];
    assert!(
        spec.validate_resolved(&source, None, &ResourceLimits::default())
            .unwrap_err()
            .contains("closing")
    );
    spec.point_ids[3] = "a".into();
    spec.validate_resolved(&source, None, &ResourceLimits::default())
        .unwrap();
    spec.point_ids[1] = "a".into();
    assert!(
        spec.validate_resolved(&source, None, &ResourceLimits::default())
            .unwrap_err()
            .contains("aliased")
    );
}

#[test]
fn source_target_aliases_topology_and_expanded_hulls_are_all_admitted() {
    let source = resolved(json!({"commands":[{"type":"move","to":[0,0]},
        {"type":"line","to":[8,0]},{"type":"line","to":[8,8]},
        {"type":"line","to":[0,0]},{"type":"close"}]}));
    let mut target = source.clone();
    let mut spec = config();
    spec.point_ids[3] = "a".into();
    spec.validate_resolved(&source, Some(&target), &ResourceLimits::default())
        .unwrap();
    if let vector::PathCommand::Line { to } = &mut target.commands[3] {
        to[0] = 1.0;
    }
    assert!(
        spec.validate_resolved(&source, Some(&target), &ResourceLimits::default())
            .unwrap_err()
            .contains("aliased")
    );
    target = source.clone();
    target.fill_rule = vector::FillRule::EvenOdd;
    assert!(
        spec.validate_resolved(&source, Some(&target), &ResourceLimits::default())
            .unwrap_err()
            .contains("topology")
    );
    let limits = ResourceLimits {
        max_abs_coordinate: 8.5,
        ..ResourceLimits::default()
    };
    assert!(
        spec.validate_resolved(&source, None, &limits)
            .unwrap_err()
            .contains("expanded")
    );
}

#[test]
fn svg_binding_validation_is_deferred_but_resolved_helpers_remain_strict() {
    let mut value = wire();
    value["assets"] = json!([{"id":"drawing","kind":"svg","path":"assets/drawing.svg"}]);
    value["layers"][0]["content"]["shape"]["source"] =
        json!({"type":"svg_path","asset":"drawing","path_id":"outline"});
    let loaded: Scene = serde_json::from_value(value).unwrap();
    loaded.validate().unwrap();
    let mut spec = config();
    spec.point_ids.pop();
    assert!(
        spec.validate_resolved(&resolved(path()), None, &ResourceLimits::default())
            .is_err()
    );
}

#[test]
fn declared_id_and_byte_budgets_include_unused_definitions_and_zero_amplitude() {
    let mut value = wire();
    value["layers"][0]["geometry"]["source_boil"]["amplitude"] = json!([0, 0]);
    value["compositions"] = json!([{"id":"unused","width":24,"height":24,
        "duration_frames":60,"background":[0,0,0,0],"layers":[value["layers"][0].clone()]}]);
    let loaded: Scene = serde_json::from_value(value).unwrap();
    let limits = ResourceLimits {
        max_declared_boil_control_slots: 7,
        ..ResourceLimits::default()
    };
    let errors = loaded.validate_with_limits(&limits).unwrap_err();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("declared control"));
    let limits = ResourceLimits {
        max_scene_bytes: 3,
        ..ResourceLimits::default()
    };
    assert!(
        loaded.validate_with_limits(&limits).unwrap_err()[0]
            .message
            .contains("ID bytes")
    );
}

#[test]
fn zero_amplitude_has_no_dynamic_work_but_keeps_its_stored_binding_budget() {
    let mut value = wire();
    value["layers"][0]["geometry"]["source_boil"]["amplitude"] = json!([0, 0]);
    let mut loaded: Scene = serde_json::from_value(value).unwrap();
    let limits = ResourceLimits {
        max_boil_control_visits: 0,
        ..ResourceLimits::default()
    };
    loaded.validate_with_limits(&limits).unwrap();
    loaded.layers[0]
        .geometry
        .as_mut()
        .unwrap()
        .source_boil
        .as_mut()
        .unwrap()
        .amplitude[0] = 1.0;
    assert!(
        loaded
            .validate_with_limits(&limits)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("control visits"))
    );
    loaded.layers[0]
        .geometry
        .as_mut()
        .unwrap()
        .source_boil
        .as_mut()
        .unwrap()
        .amplitude = [0.0; 2];
    let limits = ResourceLimits {
        max_declared_boil_control_slots: 3,
        ..ResourceLimits::default()
    };
    assert!(
        loaded.validate_with_limits(&limits).unwrap_err()[0]
            .message
            .contains("declared control")
    );
}

#[test]
fn dag_multiplicity_and_shutter_samples_multiply_active_control_work() {
    let mut value = wire();
    let part = value["layers"][0].clone();
    value["compositions"] = json!([{"id":"drawing","width":24,"height":24,
        "duration_frames":60,"background":[0,0,0,0],"layers":[part]}]);
    value["layers"] = json!([
        {"id":"one","color":[1,1,1,1],"content":{"type":"composition","composition":"drawing"}},
        {"id":"two","color":[1,1,1,1],"content":{"type":"composition","composition":"drawing"}}]);
    let limits = ResourceLimits {
        max_boil_control_visits: 12,
        ..ResourceLimits::default()
    };
    let normal: Scene = serde_json::from_value(value.clone()).unwrap();
    normal.validate_with_limits(&limits).unwrap();
    value["output"] = json!({"temporal":{"type":"motion_blur","samples":2,
        "shutter":{"numerator":1,"denominator":1}}});
    let blurred: Scene = serde_json::from_value(value.clone()).unwrap();
    assert!(
        blurred
            .validate_with_limits(&limits)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("control visits"))
    );
    value["compositions"][0]["layers"][0]["geometry"]["source_boil"]["amplitude"] = json!([0, 0]);
    serde_json::from_value::<Scene>(value)
        .unwrap()
        .validate_with_limits(&limits)
        .unwrap();
}

#[test]
fn migration_is_explicit_non_enabling_and_old_targets_do_not_downgrade() {
    let mut value = wire();
    value["schema_version"] = 10.into();
    value["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("geometry");
    let old: Scene = serde_json::from_value(value).unwrap();
    let migrated = migrate_to_v11(&old).unwrap();
    assert_eq!(migrated.schema_version, 11);
    assert!(migrated.layers[0].geometry.is_none());
    let mut restored = migrated.clone();
    restored.schema_version = 10;
    assert_eq!(old, restored);
    assert_eq!(migrate_to_v11(&migrated).unwrap(), migrated);
    assert!(migrate_to_v10(&migrated).is_err());
    for version in 1..=10 {
        assert!(
            schema_json_for_version(version).unwrap()["$defs"]["Layer"]["properties"]
                .get("geometry")
                .is_none()
        );
    }
    let latest = schema_json_for_version(11).unwrap();
    let draft: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v11.schema.json")).unwrap();
    // This working-tree draft only becomes a frozen publication after parent runtime integration.
    assert_eq!(latest, draft);
    assert!(
        latest["$defs"]["Layer"]["properties"]
            .get("geometry")
            .is_some()
    );
    assert_eq!(latest["properties"]["schema_version"]["const"], 11);
}
