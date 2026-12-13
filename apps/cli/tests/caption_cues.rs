//! Authored audio cues can drive a reusable caption request through the CLI.
use serde_json::Value;
use std::{fs, path::PathBuf, process::Command};
fn run(args: &[&str], success: bool) -> Value {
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
#[test]
fn caption_cues_publish_exact_request_without_clobber_or_partial_failure() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-caption-cues-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let layout = root.join("layout.json");
    let request = root.join("request.json");
    let cues = root.join("bindings.json");
    let output = root.join("bound.json");
    fs::write(
        &layout,
        include_bytes!("../../../examples/caption-sequence/windows.layout.json"),
    )
    .unwrap();
    let original =
        include_bytes!("../../../examples/caption-sequence/windows.audio-cues.request.json")
            .to_vec();
    fs::write(&request, &original).unwrap();
    let mut bindings: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.cues.json"
    ))
    .unwrap();
    fs::write(&cues, serde_json::to_vec(&bindings).unwrap()).unwrap();
    let args = [
        "styles",
        "caption-cues",
        layout.to_str().unwrap(),
        request.to_str().unwrap(),
        "--cues",
        cues.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ];
    let report = run(&args, true);
    assert!(report.get("window_policy").is_none());
    assert_eq!(report["placements"][0]["start_frame"], 1);
    assert_eq!(report["placements"][3]["end_frame"], 120);
    let bytes = fs::read(&output).unwrap();
    let bound = rve_project::style::parse_request(&bytes).unwrap();
    assert_eq!(bound.content.text["a"], "İlk söz");
    assert_eq!(bound.timeline.events["a_in"], 1);
    assert_eq!(bound.timeline.events["d_end"], 120);
    run(&args, false);
    assert_eq!(fs::read(&output).unwrap(), bytes);
    fs::remove_file(&output).unwrap();
    // A bad final cue mapping leaves the input and output unpublished.
    bindings["bindings"][3]["last_cue"] = 999.into();
    fs::write(&cues, serde_json::to_vec(&bindings).unwrap()).unwrap();
    run(&args, false);
    assert!(!output.exists());
    assert_eq!(fs::read(&request).unwrap(), original);
    bindings["version"] = 2.into();
    fs::write(&cues, serde_json::to_vec(&bindings).unwrap()).unwrap();
    run(&args, false);
    assert!(!output.exists());
    // A version-2 request keeps the full cue visible between pre/post motion.
    bindings["bindings"][3]["last_cue"] = 3.into();
    let mut spaced: Value = serde_json::from_slice(&original).unwrap();
    for (i, cue) in spaced["audio"]["word_cues"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let start = 16_016 + i as u64 * 40_040;
        cue["start_sample"] = start.into();
        cue["end_sample"] = (start + 16_016).into();
    }
    fs::write(&request, serde_json::to_vec(&spaced).unwrap()).unwrap();
    fs::write(&cues, serde_json::to_vec(&bindings).unwrap()).unwrap();
    let v2 = run(&args, true);
    assert_eq!(v2["window_policy"], "cue_hold_with_preroll");
    assert_eq!(v2["placements"][0]["start_frame"], 8);
    assert_eq!(v2["placements"][0]["end_frame"], 22);
    let bound = rve_project::style::parse_request(&fs::read(&output).unwrap()).unwrap();
    assert_eq!(bound.timeline.events["a_settle"], 10);
    assert_eq!(bound.timeline.events["a_out"], 20);
    run(&args, false);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn caption_srt_imports_explicit_blocks_and_preserves_input() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-caption-srt-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let layout = root.join("layout.json");
    let request = root.join("request.json");
    let bindings_path = root.join("bindings.json");
    let source = root.join("source.srt");
    let output = root.join("bound.json");
    fs::write(
        &layout,
        include_bytes!("../../../examples/caption-sequence/windows.layout.json"),
    )
    .unwrap();
    let mut original: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.audio-cues.request.json"
    ))
    .unwrap();
    original["audio"]["sample_rate"] = 44_100.into();
    original["audio"]["word_cues"] = serde_json::json!([]);
    let original = serde_json::to_vec(&original).unwrap();
    fs::write(&request, &original).unwrap();
    let mut bindings: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.cues.json"
    ))
    .unwrap();
    bindings["version"] = 2.into();
    fs::write(&bindings_path, serde_json::to_vec(&bindings).unwrap()).unwrap();
    let srt = "1\n00:00:00,334 --> 00:00:00,667\nİlk e\u{301}\nikinci satır\n\n2\n00:00:01,334 --> 00:00:01,667\nשלום\n\n3\n00:00:02,334 --> 00:00:02,667\nمرحبا\n\n4\n00:00:03,134 --> 00:00:03,400\nFinal\n";
    fs::write(&source, srt).unwrap();
    let args = [
        "styles",
        "caption-srt",
        layout.to_str().unwrap(),
        request.to_str().unwrap(),
        "--srt",
        source.to_str().unwrap(),
        "--cues",
        bindings_path.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ];
    let report = run(&args, true);
    assert_eq!(report["source"], "authored_srt_blocks");
    assert_eq!(report["placements"][0]["start_frame"], 9);
    let result = fs::read(&output).unwrap();
    let bound = rve_project::style::parse_request(&result).unwrap();
    assert_eq!(bound.content.text["a"], "İlk e\u{301}\nikinci satır");
    // The imported cue text and authored hold feed the optional grapheme report directly.
    let reading = run(
        &[
            "styles",
            "caption-reading",
            layout.to_str().unwrap(),
            output.to_str().unwrap(),
            "--max-scalars-per-second",
            "1000",
            "--max-graphemes-per-second",
            "1000",
        ],
        true,
    );
    assert_eq!(reading["estimates"][0]["unicode_scalars"], 19);
    assert_eq!(reading["estimates"][0]["grapheme_clusters"], 18);
    assert_eq!(
        reading["estimates"][0]["exceeds_max_graphemes_per_second"],
        false
    );
    assert_eq!(
        (
            bound.audio.as_ref().unwrap().word_cues[0].start_sample,
            bound.audio.as_ref().unwrap().word_cues[0].end_sample
        ),
        (14_730, 29_415)
    );
    // Existing output must not be replaced; failed parsing must publish nothing.
    run(&args, false);
    assert_eq!(fs::read(&output).unwrap(), result);
    assert_eq!(fs::read(&request).unwrap(), original);
    // Version 3 moves the full-opacity start to the frame containing the first sample.
    bindings["version"] = 3.into();
    fs::write(&bindings_path, serde_json::to_vec(&bindings).unwrap()).unwrap();
    let full_output = root.join("bound-full.json");
    let full = run(
        &[
            "styles",
            "caption-srt",
            layout.to_str().unwrap(),
            request.to_str().unwrap(),
            "--srt",
            source.to_str().unwrap(),
            "--cues",
            bindings_path.to_str().unwrap(),
            "--output",
            full_output.to_str().unwrap(),
        ],
        true,
    );
    assert_eq!(full["clock"], "root_audio_sample_floor_start_ceiling_end");
    assert_eq!(full["window_policy"], "full_cue_hold_with_preroll");
    assert_eq!(full["placements"][0]["start_frame"], 8);
    let full_request = rve_project::style::parse_request(&fs::read(&full_output).unwrap()).unwrap();
    assert_eq!(full_request.timeline.events["a_settle"], 10);
    assert_eq!(full_request.timeline.events["a_out"], 20);
    let chained = root.join("chained.json");
    let report = run(
        &[
            "styles",
            "caption-cues",
            layout.to_str().unwrap(),
            full_output.to_str().unwrap(),
            "--cues",
            bindings_path.to_str().unwrap(),
            "--output",
            chained.to_str().unwrap(),
        ],
        true,
    );
    assert_eq!(report["window_policy"], "full_cue_hold_with_preroll");
    fs::remove_file(&output).unwrap();
    fs::write(&source, "not SRT").unwrap();
    run(&args, false);
    assert!(!output.exists());
    fs::remove_dir_all(root).unwrap();
}
