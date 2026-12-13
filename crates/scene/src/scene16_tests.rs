//! Scene16 admission keeps audio drivers explicit and all earlier scene branches frozen.
use crate::*;
use serde_json::{Value, json};

#[test]
fn scene16_generated_schema_matches_its_snapshot() {
    // The versioned JSON contract must not drift from the generated live types.
    let snapshot: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v16.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(16).unwrap(), snapshot);
}

fn driver() -> Value {
    json!({"property":"x","measure":"rms","window_samples":480,"gain":20.0,"bias":2.0,"min":0.0,"max":100.0})
}

fn document() -> Value {
    json!({"schema_version":16,"name":"audio driver admission","width":16,"height":16,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,"background":[0,0,0,0],"fonts":[],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[]},
        "layers":[{"id":"driven","content":{"type":"rect","width":8.0,"height":8.0},"color":[1,1,1,1],"audio_driver":driver()}]})
}

fn errors(value: Value) -> String {
    let scene: Scene = serde_json::from_value(value).unwrap();
    scene
        .validate()
        .unwrap_err()
        .into_iter()
        .map(|error| format!("{}: {}", error.path, error.message))
        .collect::<Vec<_>>()
        .join("; ")
}

#[test]
fn scene16_driver_roundtrip_and_shared_configuration_are_explicit() {
    let scene: Scene = serde_json::from_value(document()).unwrap();
    scene.validate().unwrap();
    assert_eq!(
        scene.audio_envelope_spec(),
        Some((480, AudioEnvelopeMeasure::Rms))
    );
    let roundtrip: Scene = serde_json::from_value(serde_json::to_value(&scene).unwrap()).unwrap();
    assert_eq!(scene, roundtrip);
    let mut absent = document();
    absent["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("audio_driver");
    let scene: Scene = serde_json::from_value(absent).unwrap();
    assert_eq!(scene.audio_envelope_spec(), None);
    assert!(
        serde_json::to_value(scene).unwrap()["layers"][0]
            .get("audio_driver")
            .is_none()
    );
}

#[test]
fn old_versions_reject_driver_presence_including_null_and_unused_definitions() {
    for version in 1..=15 {
        for value in [driver(), Value::Null] {
            let mut wire = document();
            wire["schema_version"] = json!(version);
            // Older audio support is irrelevant to the presence-aware layer boundary.
            wire.as_object_mut().unwrap().remove("audio");
            wire["layers"][0]["audio_driver"] = value.clone();
            assert!(
                serde_json::from_value::<Scene>(wire.clone()).is_err(),
                "root v{version}"
            );
            if version >= 5 {
                wire["compositions"] = json!([{"id":"unused","width":16,"height":16,"duration_frames":10,
                    "background":[0,0,0,0],"layers":wire["layers"]}]);
                wire["layers"] = json!([]);
                assert!(
                    serde_json::from_value::<Scene>(wire).is_err(),
                    "unused v{version}"
                );
            }
        }
    }
}

#[test]
fn invalid_dormant_driver_conflicts_bounds_and_audio_are_rejected() {
    let mut wire = document();
    wire.as_object_mut().unwrap().remove("audio");
    assert!(errors(wire).contains("root audio timeline"));
    for (field, value) in [("window_samples", json!(0)), ("min", json!(101.0))] {
        let mut wire = document();
        wire["layers"][0]["audio_driver"][field] = value;
        assert!(errors(wire).contains(field));
    }
    let mut wire = document();
    wire["layers"][0]["audio_driver"]["property"] = json!("opacity");
    assert!(errors(wire).contains("opacity driver bounds"));
    let mut wire = document();
    wire["layers"][0]["animations"] = json!([{"property":"x","keyframes":[{"frame":0,"value":0}]}]);
    assert!(errors(wire).contains("conflicts with an authored track"));
    let mut wire = document();
    wire["layers"][0]["rig_playback"] = json!({});
    assert!(errors(wire).contains("do not support rig attachment/playback"));
    let mut wire = document();
    let mut other = wire["layers"][0].clone();
    other["id"] = json!("other");
    other["audio_driver"]["measure"] = json!("peak");
    wire["compositions"] = json!([{"id":"unused","width":16,"height":16,"duration_frames":10,
        "background":[0,0,0,0],"layers":[other]}]);
    assert!(errors(wire).contains("share one measure"));
    let mut scene: Scene = serde_json::from_value(document()).unwrap();
    scene.layers[0].audio_driver.as_mut().unwrap().gain = f64::NAN;
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|error| error.path.ends_with("audio_driver.gain"))
    );
    let mut scene: Scene = serde_json::from_value(document()).unwrap();
    scene.schema_version = 15;
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("require schema v16"))
    );
}

#[test]
fn strict_pixel_owner_and_mask_driver_syntax_are_rejected() {
    let mut wire = document();
    wire["output"] = json!({"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}}});
    assert!(errors(wire).contains("strict pixel canvases reject continuous audio drivers"));
    let mut wire = document();
    wire["layers"][0]["mask"] =
        json!({"content":{"type":"circle","radius":2.0},"audio_driver":driver()});
    assert!(serde_json::from_value::<Scene>(wire).is_err());
}

#[test]
fn scene16_schema_and_migration_preserve_all_fifteen_prior_contracts() {
    for version in 1..=15 {
        let source = std::fs::read_to_string(format!(
            "{}/../../schema/scene-v{version}.schema.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let frozen: Value = serde_json::from_str(&source).unwrap();
        assert_eq!(schema_json_for_version(version).unwrap(), frozen);
        assert!(!source.contains("audio_driver"));
    }
    let schema = schema_json_for_version(16).unwrap();
    assert_eq!(schema["properties"]["schema_version"]["const"], 16);
    assert!(
        schema["$defs"]["Layer"]["properties"]
            .get("audio_driver")
            .is_some()
    );
    let mut old: Scene = serde_json::from_value(document()).unwrap();
    old.layers[0].audio_driver = None;
    old.schema_version = 15;
    let migrated = migrate_to_v16(&old).unwrap();
    assert_eq!(migrated.schema_version, 16);
    assert_eq!(migrated.layers, old.layers);
    assert!(migrate_to_v15(&migrated).is_err());
}
