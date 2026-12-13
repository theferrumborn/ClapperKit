//! Real CLI publication of authored karaoke text is bounded and non-overwriting.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
#[test]
fn authored_karaoke_cues_publish_exact_spans_and_reject_partial_outputs() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "karaoke-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let source = root.join("scene.json");
    let script = root.join("cues.json");
    let target = root.join("applied.json");
    let scene = json!({"schema_version":20,"name":"Cue authoring CLI","width":160,"height":64,"fps":{"numerator":30000,"denominator":1001},"duration_frames":10,"background":[0,0,0,0],"fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],
    "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[{"text":"é","start_sample":0,"end_sample":1602},{"text":"go","start_sample":1602,"end_sample":4805}]},
    "layers":[{"id":"lyric","color":[1,1,1,1],"content":{"type":"text","text":"old","font":"body","size":24,"max_width":150}}]});
    fs::write(&source, serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut config = json!({"version":1,"layer_id":"lyric","first_cue":0,"last_cue":1,"separator":" ","mode":"step","before_color":[0,0,1,1],"active_color":[1,0,0,1],"after_color":[0,1,0,1]});
    fs::write(&script, serde_json::to_vec(&config).unwrap()).unwrap();
    let call = |output: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("apply-karaoke-cues")
            .arg(&source)
            .arg("--script")
            .arg(&script)
            .arg("--output")
            .arg(output)
            .output()
            .unwrap()
    };
    let result = call(&target);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(receipt["bindings"][0]["byte_end"], 2);
    assert_eq!(receipt["bindings"][1]["byte_start"], 3);
    let project = rve_project::Project::open(&target).unwrap();
    let rve_scene::Content::Text { text, .. } = &project.scene.layers[0].content else {
        panic!("text")
    };
    assert_eq!(text, "é go");
    let mut renderer = rve_render::Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        rve_render::Backend::Cpu,
    )
    .unwrap();
    assert_ne!(
        renderer.render(&project.scene, 1).unwrap().rgba,
        renderer.render(&project.scene, 2).unwrap().rgba
    );
    let bytes = fs::read(&target).unwrap();
    assert!(!call(&target).status.success());
    assert_eq!(fs::read(&target).unwrap(), bytes);
    // Version 2 replaces only the selected inter-cue separator with a newline.
    config["version"] = 2.into();
    config["line_break_after"] = json!([0]);
    fs::write(&script, serde_json::to_vec(&config).unwrap()).unwrap();
    let multiline = root.join("multiline.json");
    assert!(call(&multiline).status.success());
    let multiline_project = rve_project::Project::open(&multiline).unwrap();
    let rve_scene::Content::Text { text, .. } = &multiline_project.scene.layers[0].content else {
        panic!("text")
    };
    assert_eq!(text, "é\ngo");
    let fitted = root.join("karaoke-fitted.json");
    let fit = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "fit-text-box",
            multiline.to_str().unwrap(),
            "--layer",
            "lyric",
        ])
        .args(["--x", "10", "--y", "5", "--width", "120", "--height", "50"])
        .args(["--min-size", "8", "--max-size", "30", "--output"])
        .arg(&fitted)
        .output()
        .unwrap();
    assert!(
        fit.status.success(),
        "{}",
        String::from_utf8_lossy(&fit.stderr)
    );
    let fitted_project = rve_project::Project::open(&fitted).unwrap();
    // Fitting changes only geometry, preserving all word-to-sample bindings.
    assert_eq!(fitted_project.scene.audio, multiline_project.scene.audio);
    assert_eq!(
        fitted_project.scene.layers[0].karaoke,
        multiline_project.scene.layers[0].karaoke
    );
    config["line_break_after"] = json!([1]);
    fs::write(&script, serde_json::to_vec(&config).unwrap()).unwrap();
    let invalid_break = root.join("invalid-break.json");
    assert!(!call(&invalid_break).status.success());
    assert!(!invalid_break.exists());
    config.as_object_mut().unwrap().remove("line_break_after");
    config["version"] = 1.into();
    config["last_cue"] = 999.into();
    fs::write(&script, serde_json::to_vec(&config).unwrap()).unwrap();
    let rejected = root.join("rejected.json");
    assert!(!call(&rejected).status.success());
    assert!(!rejected.exists());
    // Caller script is versioned and rejects unknown fields before publication.
    config["last_cue"] = 1.into();
    config["unknown"] = true.into();
    fs::write(&script, serde_json::to_vec(&config).unwrap()).unwrap();
    assert!(!call(&rejected).status.success());
    assert!(!rejected.exists());
    // Version dispatch must not hide duplicate keys from strict deserialization.
    config.as_object_mut().unwrap().remove("unknown");
    let mut duplicate = serde_json::to_string(&config).unwrap();
    duplicate.pop();
    duplicate.push_str(",\"version\":1}");
    fs::write(&script, duplicate).unwrap();
    assert!(!call(&rejected).status.success());
    assert!(!rejected.exists());
    fs::remove_dir_all(root).unwrap();
}
