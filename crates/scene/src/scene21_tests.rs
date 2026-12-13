//! Scene21 fractional-alpha admission must never widen frozen older contracts.
use crate::{parse_scene_bytes, schema_json_for_version};
use serde_json::{Value, json};

fn wire() -> Value {
    let mut source: Value = serde_json::from_str(include_str!(
        "../../../fixtures/canonical-shadow-v1/scene.json"
    ))
    .unwrap();
    source["schema_version"] = json!(21);
    source["layers"][0]["content"]["scene"]["materials"][2]["alpha"] = json!({"type":"blend"});
    source["layers"][0]["content"]["scene"]["objects"][2]["casts_shadow"] = json!(false);
    source
}

#[test]
fn blend_requires_scene21_and_preserves_frozen_schema20() {
    let original = wire();
    let bytes = serde_json::to_vec(&original).unwrap();
    let scene = parse_scene_bytes(&bytes).unwrap();
    scene.validate().unwrap();
    // Exact-decimal versions may not pass through generic serde Value admission.
    assert!(serde_json::from_value::<crate::Scene>(original.clone()).is_err());
    for version in 15..=20 {
        let mut old = original.clone();
        old["schema_version"] = json!(version);
        let mut control = old.clone();
        control["layers"][0]["content"]["scene"]["materials"][2]["alpha"] =
            json!({"type":"mask","cutoff":0.45});
        assert!(
            parse_scene_bytes(&serde_json::to_vec(&control).unwrap()).is_ok(),
            "control version {version}"
        );
        assert!(
            parse_scene_bytes(&serde_json::to_vec(&old).unwrap()).is_err(),
            "version {version}"
        );
    }
    let mut old_typed = scene.clone();
    old_typed.schema_version = 20;
    assert!(old_typed.validate().is_err());
    assert!(crate::migrate_to_v20(&scene).is_err());
    let frozen: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v20.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(20).unwrap(), frozen);
    let current: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v21.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(21).unwrap(), current);
    assert_eq!(current["properties"]["schema_version"]["const"], 21);
}

#[test]
fn blend_material_cannot_silently_cast_opaque_shadow() {
    let mut value = wire();
    value["layers"][0]["content"]["scene"]["objects"][2]["casts_shadow"] = json!(true);
    let scene = parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(scene.validate().is_err());
}

#[test]
fn scene21_retains_direct_f32_decimal_rounding() {
    let mut value = wire();
    value["layers"][0]["effects"] = json!([{
        "type":"alpha_outline","radius_px":1,"threshold":0.5,"color":[1,1,1,1]
    }]);
    let decimal = "0.500000029802322387695312500000000001";
    let wire = serde_json::to_string(&value)
        .unwrap()
        .replace("\"threshold\":0.5", &format!("\"threshold\":{decimal}"));
    let scene = parse_scene_bytes(wire.as_bytes()).unwrap();
    let crate::Effect::AlphaOutline { threshold, .. } = scene.layers[0].effects[0] else {
        panic!("expected outline")
    };
    assert_eq!(
        threshold.to_bits(),
        decimal.parse::<f32>().unwrap().to_bits()
    );
}

#[test]
fn frozen_readers_reject_blend_in_unused_materials_and_native_masks() {
    let mut old = wire();
    old["schema_version"] = json!(20);
    // Even an unreferenced declaration widens the wire contract and must fail.
    let blend = old["layers"][0]["content"]["scene"]["materials"][2].clone();
    old["layers"][0]["content"]["scene"]["materials"][2]["alpha"] =
        json!({"type":"mask","cutoff":0.45});
    old["layers"][0]["content"]["scene"]["materials"]
        .as_array_mut()
        .unwrap()
        .push(blend);
    assert!(parse_scene_bytes(&serde_json::to_vec(&old).unwrap()).is_err());
    // A native mask is an independent source and cannot bypass the same version gate.
    let mut masked = wire();
    let native = masked["layers"][0]["content"].clone();
    masked["layers"][0]["content"] = json!({"type":"rect","width":512,"height":288});
    masked["layers"][0]["mask"] = json!({"content":native});
    masked["schema_version"] = json!(20);
    assert!(parse_scene_bytes(&serde_json::to_vec(&masked).unwrap()).is_err());
    masked["schema_version"] = json!(21);
    parse_scene_bytes(&serde_json::to_vec(&masked).unwrap())
        .unwrap()
        .validate()
        .unwrap();

    // A dormant composition is still parsed and cannot hide a new material variant.
    let mut nested = wire();
    let nested_layer = nested["layers"][0].clone();
    nested["layers"] = json!([]);
    nested["compositions"] = json!([{
        "id":"dormant","width":512,"height":288,"duration_frames":300,
        "background":[0,0,0,0],"layers":[nested_layer]
    }]);
    nested["schema_version"] = json!(20);
    assert!(parse_scene_bytes(&serde_json::to_vec(&nested).unwrap()).is_err());
    nested["schema_version"] = json!(21);
    parse_scene_bytes(&serde_json::to_vec(&nested).unwrap())
        .unwrap()
        .validate()
        .unwrap();
}
