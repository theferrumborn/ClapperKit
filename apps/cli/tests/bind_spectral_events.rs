//! Exercise spectral-to-recipe publication and compilation with protected inputs.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn invoke(args: &[&str], expected_success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        expected_success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if expected_success {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap()
}

#[test]
fn bind_and_compile_rejects_unsafe_or_incomplete_inputs() {
    // The uniquely owned directory is removed only after all checks complete.
    let parent = std::env::temp_dir().join(format!("rve-bind-spectral-{}", std::process::id()));
    fs::create_dir(&parent).unwrap();
    let assets = parent.join("assets/fonts");
    fs::create_dir_all(&assets).unwrap();
    fs::write(
        assets.join("NotoSans-Regular.ttf"),
        include_bytes!("../../../examples/bauhaus-recipes/assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    fs::write(
        parent.join("assets/primary.wav"),
        include_bytes!("../../../examples/bauhaus-recipes/assets/primary.wav"),
    )
    .unwrap();
    let request = parent.join("request.json");
    let analysis = parent.join("analysis.json");
    let bound = parent.join("bound.json");
    let scene = parent.join("scene.json");
    let original = include_bytes!("../../../examples/bauhaus-recipes/primary.request.json");
    fs::write(&request, original).unwrap();
    let report: Value = serde_json::from_slice(include_bytes!(
        "../../../fixtures/bauhaus-auto-onset-v1/shifted-analysis.json"
    ))
    .unwrap();
    fs::write(&analysis, serde_json::to_vec(&report).unwrap()).unwrap();
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let bind = [
        "styles".to_owned(),
        "bind-spectral-events".into(),
        text(&request),
        text(&analysis),
        "--output".into(),
        text(&bound),
    ];
    let args: Vec<&str> = bind.iter().map(String::as_str).collect();
    let receipt = invoke(&args, true);
    assert_eq!(
        receipt["events"],
        json!({"beat1":40,"beat2":100,"beat3":160,"beat4":220})
    );
    assert_eq!(fs::read(&request).unwrap(), original);
    let output_before = fs::read(&bound).unwrap();
    invoke(&args, false);
    assert_eq!(fs::read(&bound).unwrap(), output_before);
    // Internal storage and a different asset-relative directory cannot be destinations.
    let reserved = parent.join(".rve-private/rejected.json");
    invoke(
        &[
            "styles",
            "bind-spectral-events",
            request.to_str().unwrap(),
            analysis.to_str().unwrap(),
            "--output",
            reserved.to_str().unwrap(),
        ],
        false,
    );
    assert!(!reserved.exists());
    let elsewhere = parent.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let other_output = elsewhere.join("rejected.json");
    invoke(
        &[
            "styles",
            "bind-spectral-events",
            request.to_str().unwrap(),
            analysis.to_str().unwrap(),
            "--output",
            other_output.to_str().unwrap(),
        ],
        false,
    );
    assert!(!other_output.exists());
    let definition =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../presets/recipes/bauhaus-pulse-v1.json");
    invoke(
        &[
            "styles",
            "compile",
            definition.to_str().unwrap(),
            bound.to_str().unwrap(),
            "--output",
            scene.to_str().unwrap(),
        ],
        true,
    );
    let generated: Value = serde_json::from_slice(&fs::read(scene).unwrap()).unwrap();
    let layers = generated["layers"].as_array().unwrap();
    let red = layers
        .iter()
        .find(|v| v["id"] == "r.primary.red-block")
        .unwrap();
    assert_eq!(red["animations"][0]["keyframes"][1]["frame"], 40);
    let marker = layers
        .iter()
        .find(|v| v["id"] == "r.primary.beat-marker-4")
        .unwrap();
    assert_eq!(marker["start_frame"], 220);
    // An incomplete report cannot publish even when a destination is available.
    let mut invalid = report;
    invalid["complete"] = json!(false);
    fs::write(&analysis, serde_json::to_vec(&invalid).unwrap()).unwrap();
    let rejected = parent.join("rejected.json");
    invoke(
        &[
            "styles",
            "bind-spectral-events",
            request.to_str().unwrap(),
            analysis.to_str().unwrap(),
            "--output",
            rejected.to_str().unwrap(),
        ],
        false,
    );
    assert!(!rejected.exists());
    assert_eq!(fs::read(&bound).unwrap(), output_before);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn source_scene_checks_mix_bytes_and_report_identity() {
    // Separate owned roots expose same-named assets with independently mutable bytes.
    let parent = std::env::temp_dir().join(format!("rve-bind-identity-{}", std::process::id()));
    fs::create_dir(&parent).unwrap();
    let source_root = parent.join("source");
    let request_root = parent.join("request");
    for root in [&source_root, &request_root] {
        fs::create_dir_all(root.join("assets/fonts")).unwrap();
        fs::write(
            root.join("assets/fonts/NotoSans-Regular.ttf"),
            include_bytes!("../../../examples/bauhaus-recipes/assets/fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
        fs::write(
            root.join("assets/primary.wav"),
            include_bytes!("../../../examples/bauhaus-recipes/assets/primary.wav"),
        )
        .unwrap();
    }
    let mut source: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/bauhaus-recipes/primary.scene.json"
    ))
    .unwrap();
    source["layers"] = json!([]);
    source["audio"]["word_cues"] = json!([]);
    let scene = source_root.join("scene.json");
    fs::write(&scene, serde_json::to_vec(&source).unwrap()).unwrap();
    let request = request_root.join("request.json");
    let original = include_bytes!("../../../examples/bauhaus-recipes/primary.request.json");
    fs::write(&request, original).unwrap();
    let analysis = request_root.join("analysis.json");
    let report = invoke(
        &[
            "analyze-spectral-onsets",
            scene.to_str().unwrap(),
            "--fft-size",
            "1024",
            "--threshold",
            "0.0001",
            "--refractory-samples",
            "6000",
            "--max-events",
            "64",
            "--peak-radius-samples",
            "2000",
            "--event-use-peaks",
            "--event-name",
            "beat1",
            "--event-name",
            "beat2",
            "--event-name",
            "beat3",
            "--event-name",
            "beat4",
        ],
        true,
    );
    fs::write(&analysis, serde_json::to_vec(&report).unwrap()).unwrap();
    let valid = request_root.join("valid.json");
    let command = |destination: &Path| {
        vec![
            "styles".to_owned(),
            "bind-spectral-events".into(),
            request.to_str().unwrap().into(),
            analysis.to_str().unwrap().into(),
            "--source-scene".into(),
            scene.to_str().unwrap().into(),
            "--output".into(),
            destination.to_str().unwrap().into(),
        ]
    };
    let args = command(&valid);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    assert_eq!(invoke(&args, true)["audio_identity_verified"], true);

    // A track-gain mismatch is rejected even though the file names and timestamps match.
    let mut modified: Value = serde_json::from_slice(original).unwrap();
    modified["audio"]["tracks"][0]["gain"] = json!(0.5);
    fs::write(&request, serde_json::to_vec(&modified).unwrap()).unwrap();
    let bad_mix = request_root.join("bad-mix.json");
    let args = command(&bad_mix);
    let failure = invoke(&args.iter().map(String::as_str).collect::<Vec<_>>(), false);
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("audio mix declarations differ")
    );
    assert!(!bad_mix.exists());
    fs::write(&request, original).unwrap();

    // A valid but altered request-side WAV cannot impersonate the captured source.
    let wav = request_root.join("assets/primary.wav");
    let mut bytes = fs::read(&wav).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(&wav, &bytes).unwrap();
    let bad_bytes = request_root.join("bad-bytes.json");
    let args = command(&bad_bytes);
    let failure = invoke(&args.iter().map(String::as_str).collect::<Vec<_>>(), false);
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("audio asset bytes differ")
    );
    assert!(!bad_bytes.exists());
    fs::write(
        &wav,
        include_bytes!("../../../examples/bauhaus-recipes/assets/primary.wav"),
    )
    .unwrap();

    // The source scene or asset changing after analysis invalidates the report hash.
    let source_wav = source_root.join("assets/primary.wav");
    fs::write(&source_wav, bytes).unwrap();
    let stale = request_root.join("stale.json");
    let args = command(&stale);
    let failure = invoke(&args.iter().map(String::as_str).collect::<Vec<_>>(), false);
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("analysis content hash")
    );
    assert!(!stale.exists());
    fs::remove_dir_all(parent).unwrap();
}
