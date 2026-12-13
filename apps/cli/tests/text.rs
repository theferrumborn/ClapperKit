// Exercise authored text controls through the real public CLI and immutable project admission.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "cli-text-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("font.ttf"),
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
        Self(path)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn rve(args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if success {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap()
}
fn document() -> Value {
    json!({"schema_version":7,"name":"Original CLI cluster authoring proof","width":192,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":8,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],
        "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[
            {"text":"office","start_sample":1600,"end_sample":4800}]},
        "layers":[{"id":"lyrics","color":[1,1,1,1],"transform":{"x":8,"y":4},
            "content":{"type":"text","text":"office e\u{301} İ","font":"body","size":24,"max_width":176},
            "text_motion":{"unit":"shaped_cluster","stagger_frames":1,"tracks":[
                {"property":"y","keyframes":[{"frame":0,"value":6},{"frame":3,"value":0}]}]},
            "karaoke":{"clock":{"type":"root_audio_word_cues"},"mode":"step",
                "bindings":[{"cue_index":0,"byte_start":0,"byte_end":6}],
                "before_color":[0.2,0.2,0.2,1],"active_color":[0,1,0,1],"after_color":[0,1,0,1]}}]})
}

#[test]
fn authored_v7_text_inspection_preview_and_font_aware_rejection_share_admission() {
    let root = Root::new();
    let scene = root.0.join("scene.json");
    let scene_arg = scene.to_str().unwrap();
    let mut authored = document();
    fs::write(&scene, serde_json::to_vec(&authored).unwrap()).unwrap();
    assert_eq!(rve(&["validate", scene_arg], true)["schema_version"], 7);
    let inspection = rve(&["inspect", scene_arg], true);
    assert_eq!(inspection["text_motion_layers"], 1);
    assert_eq!(inspection["karaoke_layers"], 1);
    let output = root.0.join("frame.png");
    let output_arg = output.to_str().unwrap();
    let before = rve(
        &["preview", scene_arg, "--frame", "0", "--output", output_arg],
        true,
    );
    let first_pixels = fs::read(&output).unwrap();
    let active = rve(
        &["preview", scene_arg, "--frame", "1", "--output", output_arg],
        true,
    );
    assert_ne!(before["cache_key"], active["cache_key"]);
    assert_ne!(first_pixels, fs::read(&output).unwrap());
    assert_eq!(
        rve(
            &["preview", scene_arg, "--frame", "1", "--output", output_arg],
            true
        )["cache_hit"],
        true
    );
    assert!(
        rve(&["schema", "--version", "7"], true)["$defs"]["Layer"]["properties"]
            .get("karaoke")
            .is_some()
    );
    assert!(
        rve(&["schema", "--version", "6"], true)["$defs"]["Layer"]["properties"]
            .get("karaoke")
            .is_none()
    );
    // A valid UTF-8 scalar boundary inside e+combining-acute is still an invalid shaped-cluster split.
    authored["audio"]["word_cues"][0]["text"] = json!("e");
    authored["layers"][0]["karaoke"]["bindings"][0] =
        json!({"cue_index":0,"byte_start":7,"byte_end":8});
    fs::write(&scene, serde_json::to_vec(&authored).unwrap()).unwrap();
    let rejected = root.0.join("rejected.png");
    assert!(
        rve(
            &[
                "preview",
                scene_arg,
                "--frame",
                "1",
                "--output",
                rejected.to_str().unwrap()
            ],
            false
        )["error"]
            .is_object()
    );
    assert!(!rejected.exists());
    // Frozen readers reject the new field's presence even if its value becomes null.
    authored["schema_version"] = json!(6);
    authored["layers"][0]["text_motion"] = Value::Null;
    authored["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("karaoke");
    fs::write(&scene, serde_json::to_vec(&authored).unwrap()).unwrap();
    assert!(rve(&["validate", scene_arg], false)["error"].is_object());
}

#[test]
fn text_fit_reports_bounded_candidates_without_mutating_scene() {
    let root = Root::new();
    let scene = root.0.join("scene.json");
    let mut value = document();
    value["layers"][0]["content"]["text"] = json!("A longer title that must wrap");
    // This test measures the static source, not the existing cluster animation.
    value["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("text_motion");
    value["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("karaoke");
    let bytes = serde_json::to_vec(&value).unwrap();
    fs::write(&scene, &bytes).unwrap();
    let scene_arg = scene.to_str().unwrap();
    let args = [
        "text-fit",
        scene_arg,
        "--layer",
        "lyrics",
        "--max-height",
        "45",
        "--min-size",
        "8",
        "--max-size",
        "40",
        "--steps",
        "17",
    ];
    let result = rve(&args, true);
    assert!(result["candidate"]["font_size"].as_f64().unwrap() <= 40.0);
    assert!(result["candidate"]["font_size"].as_f64().unwrap() >= 8.0);
    let bounds = result["candidate"]["ink_bounds"].as_array().unwrap();
    assert!(bounds[3].as_f64().unwrap() - bounds[1].as_f64().unwrap() <= 45.0);
    assert_eq!(fs::read(&scene).unwrap(), bytes);
    // Layout mode also accounts for explicit blank lines and returns placement information.
    value["layers"][0]["content"]["text"] = json!("A\n\n");
    let multiline = serde_json::to_vec(&value).unwrap();
    fs::write(&scene, &multiline).unwrap();
    let mut layout_args = args.to_vec();
    layout_args.push("--layout-box");
    let layout = rve(&layout_args, true);
    assert_eq!(layout["mode"], "layout_box");
    assert_eq!(layout["current"]["visual_lines"], 3);
    let fit_bounds = layout["candidate"]["bounds"].as_array().unwrap();
    assert!(fit_bounds[3].as_f64().unwrap() - fit_bounds[1].as_f64().unwrap() <= 45.0);
    assert_eq!(
        layout["candidate"]["align_offset"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(fs::read(&scene).unwrap(), multiline);
    let missing = rve(
        &[
            "text-fit",
            scene_arg,
            "--layer",
            "missing",
            "--max-height",
            "45",
            "--min-size",
            "8",
            "--max-size",
            "40",
        ],
        false,
    );
    assert!(missing["error"].is_object());
}
