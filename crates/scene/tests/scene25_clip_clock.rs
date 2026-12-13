//! Scene25 keeps the clip source clock separate from the owner animation clock.
use serde_json::{Value, json};

fn scene() -> Value {
    json!({"schema_version":25,"name":"clock","width":64,"height":64,
      "fps":{"numerator":30,"denominator":1},"duration_frames":30,"background":[0,0,0,1],"fonts":[],
      "assets":[{"id":"clip","path":"clip.mp4","kind":"clip"}],
      "layers":[{"id":"video","start_frame":5,"end_frame":25,"color":[1,1,1,1],
        "clip_clock":{"numerator":1,"denominator":2},"content":{"type":"video_clip","asset":"clip",
          "width":64,"height":64,"source_fps":{"numerator":30,"denominator":1},"source_start_frame":10,"source_frames":20}}]})
}
fn parse(value: &Value) -> Result<rve_scene::Scene, rve_scene::SceneParseError> {
    rve_scene::parse_scene_bytes(&serde_json::to_vec(value).unwrap())
}
#[test]
fn scene25_clip_clock_is_versioned_and_validated() {
    let value = scene();
    let parsed = parse(&value).unwrap();
    parsed.validate().unwrap();
    assert_eq!(
        rve_scene::schema_json_for_version(25).unwrap()["properties"]["schema_version"]["const"],
        25
    );
    for version in [18, 23, 24] {
        let mut old = value.clone();
        old["schema_version"] = json!(version);
        assert!(parse(&old).is_err(), "version {version}");
        old["layers"][0]["clip_clock"] = Value::Null;
        assert!(parse(&old).is_err(), "null in version {version}");
    }
    // Every frozen version rejects the field by presence, including explicit null.
    for version in 1..=24 {
        let mut old = value.clone();
        old["schema_version"] = json!(version);
        old.as_object_mut().unwrap().remove("assets");
        old["layers"][0]["content"] = json!({"type":"rect","width":10,"height":10});
        old["layers"][0]["clip_clock"] = Value::Null;
        let error = parse(&old).unwrap_err().to_string();
        assert!(
            error.contains("clip_clock requires schema v25"),
            "version {version}: {error}"
        );
    }
    let mut zero = value.clone();
    zero["layers"][0]["clip_clock"]["denominator"] = json!(0);
    assert!(parse(&zero).unwrap().validate().is_err());
    zero["layers"][0]["clip_clock"] = json!({"numerator":0,"denominator":1});
    assert!(parse(&zero).unwrap().validate().is_err());
    let mut rect = value.clone();
    rect["layers"][0]["content"] = json!({"type":"rect","width":10,"height":10});
    assert!(parse(&rect).unwrap().validate().is_err());
    let mut old = value.clone();
    old["schema_version"] = json!(24);
    old["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("clip_clock");
    let previous = parse(&old).unwrap();
    let migrated = rve_scene::migrate_to_v25(&previous).unwrap();
    let mut migrated_json = serde_json::to_value(&migrated).unwrap();
    migrated_json["schema_version"] = json!(24);
    assert_eq!(migrated_json, serde_json::to_value(previous).unwrap());
    assert!(rve_scene::migrate_to_v24(&migrated).is_err());
    let old_schema = rve_scene::schema_json_for_version(25).unwrap();
    let mut v27 = rve_scene::schema_json_for_version(27).unwrap();
    // Apart from the version and Scene26/Scene27 audio fields the published Scene25 graph matches v27.
    v27["properties"]["schema_version"] = old_schema["properties"]["schema_version"].clone();
    v27["$defs"]["AudioTrack"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("playback_rate");
    v27["$defs"]["AudioTrack"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("transition");
    v27["$defs"]
        .as_object_mut()
        .unwrap()
        .remove("AudioTransition");
    v27["$defs"]
        .as_object_mut()
        .unwrap()
        .remove("AudioSampleRange");
    assert_eq!(old_schema, v27);
}
