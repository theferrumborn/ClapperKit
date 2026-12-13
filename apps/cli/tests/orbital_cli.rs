//! Real CLI admission and publication for derived orbital HUD readings.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

fn call(request: &Path, output: &Path) -> Output {
    invoke(&[
        "styles",
        "orbital",
        request.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ])
}

#[test]
fn orbital_cli_derives_labels_and_preserves_exclusive_publication() {
    // All controllable fixtures live on the repository SSD, independently of system TMPDIR.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("orbital-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let mut request: Value = serde_json::from_str(include_str!(
        "../../../examples/hud-recipes/orbital-a.request.json"
    ))
    .unwrap();
    request["fonts"][0]["path"] = json!("font.ttf");
    for (index, value) in [-0.1, 0.375, 1.5].into_iter().enumerate() {
        request["content"]["items"]["channels"][index]["numbers"]["value"] = json!(value);
        request["content"]["items"]["channels"][index]["text"]["reading"] =
            json!("incorrect old label");
    }
    let input = root.join("request.json");
    let bytes = serde_json::to_vec_pretty(&request).unwrap();
    fs::write(&input, &bytes).unwrap();
    let output = root.join("scene.json");
    let result = call(&input, &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(fs::read(&input).unwrap(), bytes);
    let normalized = &report["normalized_request"]["content"]["items"]["channels"];
    // Current scene versions require the exact public parser.
    let scene = rve_scene::parse_scene_bytes(&fs::read(&output).unwrap()).unwrap();
    for (index, (value, text)) in [(0.0, "0%"), (0.375, "38%"), (1.0, "100%")]
        .into_iter()
        .enumerate()
    {
        assert_eq!(normalized[index]["numbers"]["value"], value);
        assert_eq!(normalized[index]["text"]["reading"], text);
        let id = format!("r.orbital-a.channels.channel-{}.number", index + 1);
        let label = scene.layers.iter().find(|layer| layer.id == id).unwrap();
        assert!(
            matches!(&label.content, rve_scene::Content::Text { text: actual, .. } if actual == text)
        );
        let id = format!("r.orbital-a.channels.channel-{}.reading", index + 1);
        let bar = scene.layers.iter().find(|layer| layer.id == id).unwrap();
        assert!((bar.transform.scale_x - value).abs() < 1e-12);
    }
    // Repeating the command must preserve an existing scene exactly.
    let original = fs::read(&output).unwrap();
    assert!(!call(&input, &output).status.success());
    assert_eq!(fs::read(&output).unwrap(), original);
    let help = invoke(&["styles", "orbital", "--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("percent labels"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn orbital_cli_rejects_bad_data_and_reserved_outputs_before_publication() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("orbital-invalid-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let input = root.join("request.json");
    let output = root.join("scene.json");
    let valid: Value = serde_json::from_str(include_str!(
        "../../../examples/hud-recipes/orbital-a.request.json"
    ))
    .unwrap();
    let mut cases = Vec::new();
    let mut wrong = valid.clone();
    wrong["recipe"]["id"] = json!("other");
    cases.push(wrong);
    let mut wrong = valid.clone();
    wrong["canvas"]["width"] = json!(0);
    cases.push(wrong);
    let mut wrong = valid.clone();
    wrong["content"]["items"]["channels"][0]["text"]
        .as_object_mut()
        .unwrap()
        .remove("label");
    cases.push(wrong);
    let mut wrong = valid.clone();
    wrong["content"]["items"]["channels"][1]["id"] = json!("channel-1");
    cases.push(wrong);
    for invalid in cases {
        fs::write(&input, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(!call(&input, &output).status.success());
        assert!(!output.exists());
    }
    // Non-JSON NaN cannot enter the typed request or become a silently changed label.
    let nan = serde_json::to_string(&valid)
        .unwrap()
        .replace("\"value\":0.83", "\"value\":NaN");
    assert!(nan.contains("NaN"));
    fs::write(&input, nan).unwrap();
    assert!(!call(&input, &output).status.success());
    assert!(!output.exists());
    let reserved = root.join(".rve").join("scene.json");
    let rejected = call(&root.join("missing.json"), &reserved);
    assert!(!rejected.status.success());
    assert!(!root.join(".rve").exists());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("reserved engine storage"));
    fs::remove_dir_all(root).unwrap();
}
