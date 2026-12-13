//! Scene24 bounded video-clip contract and checked rational time mapping.
use rve_scene::{
    Content, SCHEMA_VERSION, Scene, migrate_to_v23, migrate_to_v24, parse_scene_bytes,
    schema_json_for_version,
};
use serde_json::{Value, json};

fn clip_document(version: u32) -> Value {
    json!({
        "schema_version": version,
        "name": "clip-contract",
        "width": 320,
        "height": 180,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 90,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": 320.0,
                "height": 180.0,
                "source_fps": {"numerator": 24, "denominator": 1},
                "source_start_frame": 10,
                "source_frames": 100
            },
            "color": [1.0, 1.0, 1.0, 1.0],
            "start_frame": 0,
            "end_frame": 90
        }]
    })
}

fn parse(value: &Value) -> Scene {
    parse_scene_bytes(&serde_json::to_vec(value).unwrap()).unwrap()
}

fn clip_content(scene: &Scene) -> &Content {
    &scene.layers[0].content
}

#[test]
fn clip_document_parses_validates_and_publishes_scene24_schema() {
    // Scene24 remains published after newer versions become current.
    const { assert!(SCHEMA_VERSION >= 24) };
    let scene = parse(&clip_document(24));
    scene.validate().unwrap();
    assert_eq!(scene.schema_version, 24);
    assert_eq!(scene.assets.len(), 1);
    assert_eq!(
        clip_content(&scene).video_clip_source_frame(scene.fps, 0),
        Some(10)
    );

    let schema = schema_json_for_version(24).unwrap();
    assert_eq!(schema["properties"]["schema_version"]["const"], 24);
    let text = serde_json::to_string(&schema).unwrap();
    assert!(text.contains("video_clip"));
    assert!(text.contains("\"clip\""));

    // The exact-number scene parser rejects generic serde for current versions.
    let bytes = serde_json::to_vec(&clip_document(24)).unwrap();
    let generic = serde_json::from_slice::<Scene>(&bytes).unwrap_err();
    assert!(
        generic.to_string().contains("require parse_scene_bytes"),
        "{generic}"
    );
    // The exact parser path is the valid scene24 entry point.
    assert!(parse_scene_bytes(&bytes).is_ok());
}

#[test]
fn older_versions_reject_clip_assets_and_content() {
    // A v23 asset declaration is rejected before content conversion runs.
    let asset_only = clip_document(23);
    let asset_error = parse_scene_bytes(&serde_json::to_vec(&asset_only).unwrap())
        .unwrap_err()
        .to_string();
    assert!(
        asset_error.contains("clip assets require schema v24"),
        "{asset_error}"
    );

    // Holding the asset as a legacy kind reaches the content gate itself.
    let mut content_only = clip_document(23);
    content_only["assets"][0]["kind"] = json!("png");
    let content_error = parse_scene_bytes(&serde_json::to_vec(&content_only).unwrap())
        .unwrap_err()
        .to_string();
    assert!(
        content_error.contains("video clip content requires schema v24"),
        "{content_error}"
    );
}

#[test]
fn video_clip_source_mapping_is_checked_rational() {
    let scene = parse(&clip_document(24));
    let content = clip_content(&scene);
    let mapping = |frame| content.video_clip_source_frame(scene.fps, frame);

    // floor(frame * 24 / 30) offset by source_start_frame = 10.
    assert_eq!(mapping(0), Some(10));
    assert_eq!(mapping(1), Some(10));
    assert_eq!(mapping(2), Some(11));
    assert_eq!(mapping(30), Some(34));
    assert_eq!(mapping(124), Some(109));
    assert_eq!(mapping(125), None); // first frame at or beyond the declared source range

    // A 30000/1001 scene clock against 30 fps source keeps exact floor behaviour.
    let mut ntsc = clip_document(24);
    ntsc["fps"] = json!({"numerator": 30000, "denominator": 1001});
    let scene = parse(&ntsc);
    assert_eq!(
        clip_content(&scene).video_clip_source_frame(scene.fps, 0),
        Some(10)
    );
    assert_eq!(
        clip_content(&scene).video_clip_source_frame(scene.fps, 30),
        Some(34)
    );

    // Non-clip content and non-positive rates have no mapping.
    let rect: Content = serde_json::from_value(json!({
        "type": "rect",
        "width": 10.0,
        "height": 10.0
    }))
    .unwrap();
    assert_eq!(rect.video_clip_source_frame(scene.fps, 0), None);
}

#[test]
fn invalid_clip_contracts_are_rejected() {
    let expect_invalid = |document: &Value, needle: &str| {
        let scene = parse(document);
        let errors = scene.validate().unwrap_err();
        let text = errors
            .iter()
            .map(|error| format!("{}: {}", error.path, error.message))
            .collect::<Vec<_>>()
            .join("; ");
        assert!(text.contains(needle), "expected {needle:?} in {text}");
    };

    let mut wrong_asset = clip_document(24);
    wrong_asset["layers"][0]["content"]["asset"] = json!("missing");
    expect_invalid(&wrong_asset, "unknown asset ID");

    let mut wrong_kind = clip_document(24);
    wrong_kind["assets"][0]["kind"] = json!("png");
    expect_invalid(&wrong_kind, "asset kind does not match content type");

    let mut zero_frames = clip_document(24);
    zero_frames["layers"][0]["content"]["source_frames"] = json!(0);
    expect_invalid(&zero_frames, "source frame count must be positive");

    let mut zero_fps = clip_document(24);
    zero_fps["layers"][0]["content"]["source_fps"] = json!({"numerator": 0, "denominator": 1});
    expect_invalid(
        &zero_fps,
        "source frame rate numerator and denominator must be positive",
    );

    let mut bad_size = clip_document(24);
    bad_size["layers"][0]["content"]["width"] = json!(0.0);
    expect_invalid(&bad_size, "width must be positive");

    let mut overflow = clip_document(24);
    overflow["layers"][0]["content"]["source_start_frame"] = json!(u64::MAX);
    expect_invalid(&overflow, "source frame range overflows u64");

    let mut masked = clip_document(24);
    masked["layers"][0]["mask"] = json!({
        "content": masked["layers"][0]["content"].clone()
    });
    expect_invalid(&masked, "video clip content is not supported in masks");
}

#[test]
fn scene24_migration_advances_the_clock_and_downgrade_is_rejected() {
    let mut legacy = clip_document(23);
    legacy["assets"] = json!([]);
    legacy["layers"] = json!([{
        "id": "box",
        "content": {"type": "rect", "width": 10.0, "height": 10.0},
        "color": [1.0, 0.0, 0.0, 1.0]
    }]);
    let scene = parse(&legacy);
    let migrated = migrate_to_v24(&scene).unwrap();
    assert_eq!(migrated.schema_version, 24);
    assert_eq!(migrated.layers[0].content, scene.layers[0].content);
    assert!(migrated.validate().is_ok());
    assert!(migrate_to_v23(&migrated).is_err());
    assert!(migrate_to_v24(&migrated).is_ok());
}
