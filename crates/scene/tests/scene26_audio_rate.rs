//! Scene26 adds an audio clock without changing historical scene wires.
use serde_json::{Value, json};

fn document() -> Value {
    json!({"schema_version":26,"name":"audio rate","width":64,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":30,
        "background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":48000,"channels":1,
            "assets":[{"id":"voice","path":"voice.wav"}],
            "tracks":[{"id":"track","asset":"voice","start_frame":0,"end_frame":30,
                "channel_map":[[1]],"playback_rate":{"numerator":3,"denominator":2}}]}})
}
fn parse(value: &Value) -> Result<rve_scene::Scene, rve_scene::SceneParseError> {
    rve_scene::parse_scene_bytes(&serde_json::to_vec(value).unwrap())
}

#[test]
fn audio_rate_requires_scene26_even_when_explicitly_null() {
    let value = document();
    let scene = parse(&value).unwrap();
    scene.validate().unwrap();
    for version in 3..=25 {
        let mut old = value.clone();
        old["schema_version"] = json!(version);
        for rate in [Value::Null, json!({"numerator":1,"denominator":1})] {
            old["audio"]["tracks"][0]["playback_rate"] = rate;
            assert!(
                parse(&old)
                    .unwrap_err()
                    .to_string()
                    .contains("requires schema v26"),
                "version {version}"
            );
        }
    }
    for bad in [
        json!({"numerator":0,"denominator":1}),
        json!({"numerator":1,"denominator":0}),
    ] {
        let mut invalid = value.clone();
        invalid["audio"]["tracks"][0]["playback_rate"] = bad;
        assert!(parse(&invalid).unwrap().validate().is_err());
    }
    let mut old = value;
    old["schema_version"] = json!(25);
    old["audio"]["tracks"][0]
        .as_object_mut()
        .unwrap()
        .remove("playback_rate");
    let previous = parse(&old).unwrap();
    let migrated = rve_scene::migrate_to_v26(&previous).unwrap();
    let mut normalized = serde_json::to_value(&migrated).unwrap();
    normalized["schema_version"] = json!(25);
    assert_eq!(normalized, serde_json::to_value(&previous).unwrap());
    assert!(rve_scene::migrate_to_v25(&migrated).is_err());
    let schema = rve_scene::schema_json_for_version(26).unwrap();
    let mut v27 = rve_scene::schema_json_for_version(27).unwrap();
    v27["properties"]["schema_version"] = schema["properties"]["schema_version"].clone();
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
    assert_eq!(schema, v27);
}

#[test]
fn standalone_track_edits_do_not_erase_an_explicit_null_rate() {
    let mut track = document()["audio"]["tracks"][0].clone();
    assert!(serde_json::from_value::<rve_scene::AudioTrack>(track.clone()).is_ok());
    track["playback_rate"] = Value::Null;
    assert!(serde_json::from_value::<rve_scene::AudioTrack>(track.clone()).is_err());
    track.as_object_mut().unwrap().remove("playback_rate");
    assert!(serde_json::from_value::<rve_scene::AudioTrack>(track).is_ok());
}
