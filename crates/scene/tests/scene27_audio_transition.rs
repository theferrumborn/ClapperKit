//! Absolute audio transition windows are a new, versioned scene contract.
use serde_json::{Value, json};

fn document() -> Value {
    json!({"schema_version":27,"name":"transition","width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":30,
        "background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"a.wav"}],
            "tracks":[{"id":"t","asset":"a","start_frame":6,"end_frame":20,"channel_map":[[1]],
                "transition":{"fade_in":{"start":8000,"end":16000},"fade_out":{"start":24000,"end":32000}}}]}})
}
fn parse(value: &Value) -> Result<rve_scene::Scene, rve_scene::SceneParseError> {
    rve_scene::parse_scene_bytes(&serde_json::to_vec(value).unwrap())
}
#[test]
fn transition_windows_require_scene27_and_preserve_old_migration() {
    let value = document();
    parse(&value).unwrap().validate().unwrap();
    for version in 3..=26 {
        let mut old = value.clone();
        old["schema_version"] = json!(version);
        for transition in [Value::Null, json!({"fade_in":{"start":0,"end":1}})] {
            old["audio"]["tracks"][0]["transition"] = transition;
            assert!(
                parse(&old)
                    .unwrap_err()
                    .to_string()
                    .contains("requires schema v27"),
                "version {version}"
            );
        }
    }
    for range in [json!({"start":9,"end":9}), json!({"start":0,"end":48001})] {
        let mut invalid = value.clone();
        invalid["audio"]["tracks"][0]["transition"]["fade_in"] = range;
        assert!(parse(&invalid).unwrap().validate().is_err());
    }
    let mut old = value;
    old["schema_version"] = json!(26);
    old["audio"]["tracks"][0]
        .as_object_mut()
        .unwrap()
        .remove("transition");
    let previous = parse(&old).unwrap();
    let migrated = rve_scene::migrate_to_v27(&previous).unwrap();
    let mut result = serde_json::to_value(&migrated).unwrap();
    result["schema_version"] = json!(26);
    assert_eq!(result, serde_json::to_value(previous).unwrap());
    assert!(rve_scene::migrate_to_v26(&migrated).is_err());
    let mut v27 = rve_scene::schema_json_for_version(27).unwrap();
    assert_eq!(v27["properties"]["schema_version"]["const"], 27);
    assert!(
        v27["$defs"]["AudioTrack"]["properties"]
            .get("transition")
            .is_some()
    );
    assert!(v27["$defs"].get("AudioTransition").is_some());
    assert!(v27["$defs"].get("AudioSampleRange").is_some());
    let v26 = rve_scene::schema_json_for_version(26).unwrap();
    v27["properties"]["schema_version"] = v26["properties"]["schema_version"].clone();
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
    assert_eq!(v27, v26);
}

#[test]
fn standalone_track_edit_does_not_silently_erase_null_transition() {
    let mut track = document()["audio"]["tracks"][0].clone();
    assert!(serde_json::from_value::<rve_scene::AudioTrack>(track.clone()).is_ok());
    track["transition"] = Value::Null;
    assert!(serde_json::from_value::<rve_scene::AudioTrack>(track.clone()).is_err());
    track.as_object_mut().unwrap().remove("transition");
    assert!(serde_json::from_value::<rve_scene::AudioTrack>(track).is_ok());
}
