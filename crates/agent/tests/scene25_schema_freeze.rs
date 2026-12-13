//! A newer local scene field must not expand the existing agent layer schema.
#[test]
fn layer_argument_remains_on_frozen_scene24_vocabulary() {
    let schema = serde_json::to_value(schemars::schema_for!(rve_agent::AddLayer)).unwrap();
    let reference = schema["properties"]["layer"]["$ref"].as_str().unwrap();
    assert_eq!(reference, "#/$defs/Layer");
    let layer = &schema["$defs"]["Layer"];
    assert!(layer["properties"].get("clip_clock").is_none());
    assert!(layer["properties"].get("content").is_some());
    assert_eq!(
        *layer,
        rve_scene::schema_json_for_version(24).unwrap()["$defs"]["Layer"]
    );
}

#[test]
fn layer_argument_rejects_scene25_clock_even_when_null() {
    // The frozen wire contract must reject the new key, not merely hide it in the schema.
    let mut request = serde_json::json!({
        "scene": "scene.json",
        "expected_hash": "test",
        "layer": {"id": "sample", "color": [1, 1, 1, 1],
                  "content": {"type": "rect", "width": 10, "height": 10}}
    });
    assert!(serde_json::from_value::<rve_agent::AddLayer>(request.clone()).is_ok());
    request["layer"]["clip_clock"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<rve_agent::AddLayer>(request).is_err());
}
