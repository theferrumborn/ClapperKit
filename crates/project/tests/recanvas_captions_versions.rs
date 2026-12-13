//! Judge tests for re-canvas, subtitle export, caption presets and scene version snapshots.
use rve_project::{
    recanvas::recanvas,
    scene_edit::{apply_edit_operations, parse_edit_request},
    subtitle_cues::{SubtitleFormat, export_subtitle_cues, parse_srt_cues},
    validate,
    versions::{list_versions, read_version, save_version},
};
use rve_scene::{AudioWordCue, Scene};
use serde_json::{Value, json};

fn parse(bytes: &[u8]) -> Scene {
    rve_scene::parse_scene_bytes(bytes).unwrap()
}
fn rig_cue() -> Scene {
    parse(include_bytes!("../../../examples/rig-cue/scene.json"))
}
fn karaoke_study() -> Scene {
    parse(include_bytes!("../../../examples/karaoke-study/scene.json"))
}
fn sticker() -> Scene {
    parse(include_bytes!(
        "../../../examples/sticker-workshop/scene.json"
    ))
}
fn v<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}
fn near(value: &Value, expected: f64) {
    let got = value.as_f64().unwrap();
    assert!((got - expected).abs() < 1e-3, "{got} != {expected}");
}

// ---- recanvas ----

fn check_wrap(original: &Scene, width: u32, height: u32, cover: bool) -> Scene {
    validate(original).unwrap();
    let out = recanvas(original, width, height, cover).unwrap();
    validate(&out).unwrap();
    assert_eq!((out.width, out.height), (width, height));
    assert_eq!(out.layers.len(), 1);
    let layer = v(&out.layers[0]);
    assert_eq!(layer["content"]["type"], "composition");
    let id = layer["content"]["composition"].as_str().unwrap();
    assert_eq!(out.compositions.len(), original.compositions.len() + 1);
    let wrapped = out.compositions.iter().find(|c| c.id == id).unwrap();
    assert_eq!(
        (wrapped.width, wrapped.height),
        (original.width, original.height)
    );
    assert_eq!(wrapped.duration_frames, original.duration_frames);
    assert_eq!(v(&wrapped.layers), v(&original.layers));
    assert_eq!(v(&wrapped.camera), v(&original.camera));
    assert_eq!(v(&wrapped.rig), v(&original.rig));
    assert_eq!(wrapped.font_scope, original.font_scope);
    assert!(out.camera.is_none() && out.rig.is_none() && out.font_scope.is_none());
    // The serialized result must survive the normal parse path too.
    let reparsed = parse(&serde_json::to_vec(&out).unwrap());
    validate(&reparsed).unwrap();
    out
}

#[test]
fn recanvas_wraps_layers_camera_and_rig() {
    let rig = rig_cue();
    assert!(rig.rig.is_some());
    check_wrap(&rig, 128, 32, false);
    let camera = sticker();
    assert!(camera.camera.is_some());
    check_wrap(&camera, 1080, 1920, true);
}

#[test]
fn translucent_legacy_scene_has_one_background_after_recanvas() {
    let source = parse(
        br#"{"schema_version":1,"name":"alpha","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"fonts":[],"layers":[],
        "background":[0.25,0.5,0.75,0.5]}"#,
    );
    for cover in [false, true] {
        let result = recanvas(&source, 80, 48, cover).unwrap();
        assert_eq!(result.schema_version, 5);
        assert_eq!(result.background, [0.0; 4]);
        assert_eq!(result.compositions[0].background, source.background);
        // Both CLI and editor must be able to reopen the wrapped scene.
        let reloaded = parse(&serde_json::to_vec(&result).unwrap());
        assert_eq!(result, reloaded);
    }
    assert_eq!(source.schema_version, 1);
}

#[test]
fn recanvas_contain_and_cover_geometry() {
    let mut scene = rig_cue();
    scene.width = 1920;
    scene.height = 1080;
    let contain = v(&check_wrap(&scene, 1080, 1920, false).layers[0]);
    near(&contain["transform"]["scale_x"], 0.5625);
    near(&contain["transform"]["scale_y"], 0.5625);
    near(&contain["transform"]["x"], 0.0);
    near(&contain["transform"]["y"], 656.25);
    let cover = v(&check_wrap(&scene, 1080, 1920, true).layers[0]);
    near(&cover["transform"]["scale_x"], 1920.0 / 1080.0);
    near(&cover["transform"]["scale_y"], 1920.0 / 1080.0);
    near(
        &cover["transform"]["x"],
        (1080.0 - 1920.0 * 1920.0 / 1080.0) / 2.0,
    );
    near(&cover["transform"]["y"], 0.0);
}

#[test]
fn recanvas_keeps_local_transform_anchors_in_the_wrapped_composition() {
    let mut scene = rig_cue();
    scene.schema_version = 34;
    scene.layers[0].transform.anchor = Some([13.0, -7.5]);
    scene.layers[0].transform.rotation_degrees = 35.0;
    // Re-canvas adds a parent transform; it must not reinterpret the child's local pivot.
    for cover in [false, true] {
        let wrapped = check_wrap(&scene, 1080, 1920, cover);
        let preserved = &wrapped.compositions.last().unwrap().layers[0].transform;
        assert_eq!(preserved.anchor, Some([13.0, -7.5]));
        assert_eq!(preserved.rotation_degrees, 35.0);
        assert_eq!(wrapped.layers[0].transform.anchor, None);
    }
}

#[test]
fn recanvas_keeps_font_scope_and_existing_compositions_valid() {
    let mut scoped = rig_cue();
    scoped.schema_version = 33; // font scopes need schema v19
    scoped.font_scope = Some(Vec::new());
    check_wrap(&scoped, 1080, 1920, false);

    let mut nested = parse(include_bytes!("../../../examples/nested-study/scene.json"));
    assert!(!nested.compositions.is_empty());
    check_wrap(&nested, 1080, 1920, false);
    nested.schema_version = 33;
    nested.font_scope = Some(nested.fonts.iter().map(|font| font.id.clone()).collect());
    check_wrap(&nested, 1080, 1080, true);
}

#[test]
fn recanvas_rejections() {
    let scene = rig_cue();
    assert!(recanvas(&scene, 0, 100, false).is_err());
    assert!(recanvas(&scene, 100, 0, true).is_err());
    let once = recanvas(&scene, 100, 200, false).unwrap();
    assert!(recanvas(&once, 200, 100, false).is_err());

    let karaoke = karaoke_study();
    assert!(karaoke.layers.iter().any(|layer| layer.karaoke.is_some()));
    assert!(recanvas(&karaoke, 1080, 1920, false).is_err());

    let hash = "0".repeat(64);
    let mut managed = rig_cue();
    managed.authoring = Some(
        serde_json::from_value(json!({
            "recipe_id": "r", "recipe_revision": 1, "instance_id": "i",
            "compiler_version": "rve-recipe-1", "storage_hash": hash,
            "compiler_source_hash": hash, "compiler_generated_digest": hash,
            "managed_scene_digest": hash, "bindings": []
        }))
        .unwrap(),
    );
    assert!(recanvas(&managed, 100, 100, false).is_err());
}

// ---- subtitle export ----

fn with_cues(cues: Vec<AudioWordCue>) -> Scene {
    let mut scene = rig_cue();
    scene.audio.as_mut().unwrap().word_cues = cues;
    scene
}
fn cue(text: &str, start_sample: u64, end_sample: u64) -> AudioWordCue {
    AudioWordCue {
        text: text.into(),
        start_sample,
        end_sample,
    }
}

#[test]
fn subtitle_export_exact_text() {
    // 48 kHz: 48_000 samples per second; 3_723_004 ms = 01:02:03.004.
    let scene = with_cues(vec![
        cue("Hello\nworld", 48_000, 120_000),
        cue("Bye", 3_723_004 * 48, 3_724_999 * 48 + 47),
    ]);
    assert_eq!(
        export_subtitle_cues(&scene, SubtitleFormat::Srt).unwrap(),
        "1\n00:00:01,000 --> 00:00:02,500\nHello\nworld\n\n\
         2\n01:02:03,004 --> 01:02:04,999\nBye\n\n"
    );
    assert_eq!(
        export_subtitle_cues(&scene, SubtitleFormat::Vtt).unwrap(),
        "WEBVTT\n\n00:00:01.000 --> 00:00:02.500\nHello\nworld\n\n\
         01:02:03.004 --> 01:02:04.999\nBye\n\n"
    );
}

#[test]
fn subtitle_srt_round_trip_at_48k() {
    let srt = "1\n00:00:00,001 --> 00:00:00,999\nOne\n\n\
               2\n00:00:01,333 --> 00:00:02,667\nTwo\nlines\n\n\
               3\n00:59:59,999 --> 01:00:00,001\nThree\n\n\
               4\n123:07:08,009 --> 123:07:09,010\nFour\n\n";
    let scene = with_cues(parse_srt_cues(srt.as_bytes(), 48_000).unwrap());
    assert_eq!(
        export_subtitle_cues(&scene, SubtitleFormat::Srt).unwrap(),
        srt
    );
}

#[test]
fn subtitle_export_checks_the_duration_after_rounding() {
    // At 48 kHz an interval of one sample can either collapse or cross a millisecond.
    for format in [SubtitleFormat::Srt, SubtitleFormat::Vtt] {
        assert!(export_subtitle_cues(&with_cues(vec![cue("tap", 46, 47)]), format).is_err());
        assert!(export_subtitle_cues(&with_cues(vec![cue("tap", 47, 48)]), format).is_ok());
    }
}

#[test]
fn subtitle_export_errors() {
    let mut silent = rig_cue();
    silent.audio = None;
    assert!(export_subtitle_cues(&silent, SubtitleFormat::Srt).is_err());
    assert!(export_subtitle_cues(&with_cues(vec![]), SubtitleFormat::Vtt).is_err());
    for text in ["a\n\nb", "a --> b", "", "\n", "a\n \nb", "a\n", "a\r\rb"] {
        for format in [SubtitleFormat::Srt, SubtitleFormat::Vtt] {
            assert!(
                export_subtitle_cues(&with_cues(vec![cue(text, 0, 48)]), format).is_err(),
                "{text:?} must be rejected"
            );
        }
    }
}

// ---- caption presets ----

fn style(scene: &Scene, id: &str, preset: &str) -> Result<Scene, rve_project::ProjectError> {
    let request = parse_edit_request(
        json!({"version": 1, "operations": [
            {"type": "apply_caption_style", "id": id, "preset": preset}
        ]})
        .to_string()
        .as_bytes(),
    )?;
    apply_edit_operations(scene, &request)
}

#[test]
fn caption_presets_validate_and_touch_karaoke_only_when_present() {
    let scene = karaoke_study();
    // Pin the legacy branch explicitly so updating the editable example preserves this check.
    let mut old = scene.clone();
    old.schema_version = 7;
    validate(&old).unwrap();
    let old_id = old
        .layers
        .iter()
        .find(|l| l.karaoke.is_some())
        .unwrap()
        .id
        .clone();
    assert!(style(&old, &old_id, "plain").is_ok());
    assert!(style(&old, &old_id, "outline").is_err());
    validate(&scene).unwrap();
    let karaoke_id = scene
        .layers
        .iter()
        .find(|l| l.karaoke.is_some())
        .unwrap()
        .id
        .clone();
    let plain_id = scene
        .layers
        .iter()
        .find(|l| l.karaoke.is_none())
        .unwrap()
        .id
        .clone();
    let white = [1.0f32, 1.0, 1.0, 1.0];
    for (preset, effects, active) in [
        ("plain", 0, white),
        ("outline", 1, white),
        ("shadow", 1, white),
        ("glow", 1, white),
        ("highlight", 2, [1.0, 0.85, 0.1, 1.0]),
    ] {
        let edited = style(&scene, &karaoke_id, preset).unwrap();
        validate(&edited).unwrap();
        let layer = edited.layers.iter().find(|l| l.id == karaoke_id).unwrap();
        assert_eq!(layer.color, white, "{preset}");
        assert_eq!(layer.effects.len(), effects, "{preset}");
        let karaoke = layer.karaoke.as_ref().unwrap();
        assert_eq!(karaoke.before_color, [1.0, 1.0, 1.0, 0.55]);
        assert_eq!(karaoke.active_color, active, "{preset}");
        assert_eq!(karaoke.after_color, white);
        // Bindings and every other layer are untouched.
        let before = scene.layers.iter().find(|l| l.id == karaoke_id).unwrap();
        assert_eq!(
            v(&karaoke.bindings),
            v(&before.karaoke.as_ref().unwrap().bindings)
        );
        for (a, b) in scene.layers.iter().zip(&edited.layers) {
            if a.id != karaoke_id {
                assert_eq!(v(a), v(b));
            }
        }

        let edited = style(&scene, &plain_id, preset).unwrap();
        validate(&edited).unwrap();
        let layer = edited.layers.iter().find(|l| l.id == plain_id).unwrap();
        assert!(layer.karaoke.is_none());
        assert_eq!(
            (layer.color, layer.effects.len()),
            (white, effects),
            "{preset}"
        );
        let other = edited.layers.iter().find(|l| l.id == karaoke_id).unwrap();
        assert_eq!(
            v(other),
            v(scene.layers.iter().find(|l| l.id == karaoke_id).unwrap())
        );
    }
    assert!(style(&scene, &karaoke_id, "neon").is_err());
    assert!(style(&scene, &karaoke_id, "").is_err());
    assert!(style(&scene, "no-such-layer", "plain").is_err());
}

// ---- versions ----

#[test]
fn versions_round_trip_order_and_id_rejection() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("judge-versions-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let scene = root.join("scene.json");
    assert!(list_versions(&scene).unwrap().is_empty());

    // Back-to-back saves, including identical bytes, must list in creation order.
    let mut saved = Vec::new();
    for round in 0..12u32 {
        let bytes = format!("{{\"round\":{}}}", round / 2).into_bytes();
        std::fs::write(&scene, &bytes).unwrap();
        let version = save_version(&scene, 1024).unwrap();
        assert_eq!(version.bytes, bytes.len() as u64);
        assert_eq!(read_version(&scene, &version.id, 1024).unwrap(), bytes);
        saved.push(version);
    }
    assert_eq!(list_versions(&scene).unwrap(), saved);
    // Saving never rewrites the scene and stray files are not versions.
    assert_eq!(std::fs::read(&scene).unwrap(), b"{\"round\":5}");
    std::fs::write(root.join(".rve-versions/scene.json/notes.txt"), b"x").unwrap();
    std::fs::write(root.join(".rve-versions/scene.json/bad id.json"), b"x").unwrap();
    assert_eq!(list_versions(&scene).unwrap(), saved);

    let long = "a".repeat(65);
    for id in [
        "../scene",
        "a/b",
        "a\\b",
        "a.b",
        "",
        "..",
        long.as_str(),
        "a b",
    ] {
        assert!(read_version(&scene, id, 1024).is_err(), "{id:?}");
    }
    assert!(read_version(&scene, "0000-missing", 1024).is_err());
    assert!(save_version(&scene, 4).is_err());
    assert!(save_version(&root.join("absent.json"), 1024).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}
