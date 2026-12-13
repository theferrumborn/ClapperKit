//! Targeted audio edits keep large cue timelines usable through the actual CLI.

use rve_audio::{AudioFormat, AudioLimits, PcmBlock, WavSink};
use serde_json::{Value, json};
use std::{fs, io::Cursor, path::Path, process::Command};

fn edit(scene: &Path, operations: &Path, output: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("edit")
        .arg(scene)
        .arg("--ops")
        .arg(operations)
        .arg("--output")
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn cli_edits_audio_entries_without_resending_cues_or_overwriting_outputs() {
    // Audio-only test assets and every sibling remain in the configured SSD temp directory.
    let root = std::env::temp_dir().join(format!("rve-audio-edit-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let format = AudioFormat {
        sample_rate: 1000,
        channels: 1,
    };
    let limits = AudioLimits::default();
    let mut bytes = Cursor::new(Vec::new());
    let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
    sink.write_block(&PcmBlock::new(0, format, vec![0.0; 3000], &limits).unwrap())
        .unwrap();
    sink.finalize().unwrap();
    let bytes = bytes.into_inner();
    fs::write(root.join("voice.wav"), &bytes).unwrap();
    fs::write(root.join("alternate.wav"), &bytes).unwrap();
    let cues: Vec<_> = (0..1024)
        .map(|i| json!({"text":"x".repeat(1024),"start_sample":i*2,"end_sample":i*2+1}))
        .collect();
    let source = json!({
        "schema_version":3,"name":"audio-edit-cli","width":64,"height":64,
        "fps":{"numerator":10,"denominator":1},"duration_frames":30,
        "background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":1000,"channels":1,
            "assets":[{"id":"voice","path":"voice.wav"}],
            "tracks":[{"id":"voice","asset":"voice","start_frame":0,"end_frame":30,"channel_map":[[1]]}],
            "word_cues":cues}
    });
    let original = serde_json::to_vec(&source).unwrap();
    assert!(original.len() > 1024 * 1024);
    let scene = root.join("scene.json");
    let ops = root.join("ops.json");
    let output = root.join("edited.json");
    let rejected = root.join("rejected.json");
    fs::write(&scene, &original).unwrap();
    let request = serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"replace_audio_asset","asset":{"id":"voice","path":"alternate.wav"}},
        {"type":"replace_audio_track","track":{"id":"voice","asset":"voice","start_frame":0,"end_frame":30,"gain":0.5,"channel_map":[[1]]}},
        {"type":"add_audio_asset","asset":{"id":"effect","path":"voice.wav"}},
        {"type":"add_audio_track","track":{"id":"effect","asset":"effect","start_frame":0,"end_frame":10,"channel_map":[[1]]}}
    ]})).unwrap();
    assert!(request.len() < 1024);
    fs::write(&ops, request).unwrap();
    let result = edit(&scene, &ops, &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["operations"], 4);
    let edited_bytes = fs::read(&output).unwrap();
    let edited: Value = serde_json::from_slice(&edited_bytes).unwrap();
    assert_eq!(edited["audio"]["word_cues"], source["audio"]["word_cues"]);
    assert_eq!(edited["audio"]["assets"][0]["path"], "alternate.wav");
    assert_eq!(edited["audio"]["tracks"][0]["id"], "voice");
    assert_eq!(edited["audio"]["tracks"][0]["gain"].as_f64(), Some(0.5));
    assert_eq!(edited["audio"]["tracks"][1]["id"], "effect");
    assert_eq!(fs::read(&scene).unwrap(), original);
    assert!(!edit(&scene, &ops, &output).status.success());
    assert_eq!(fs::read(&output).unwrap(), edited_bytes);

    // A valid first edit followed by an unresolved reference must publish nothing.
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"replace_audio_asset","asset":{"id":"voice","path":"voice.wav"}},
            {"type":"remove_audio_asset","id":"effect"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    assert!(!edit(&output, &ops, &rejected).status.success());
    assert!(!rejected.exists());
    assert_eq!(fs::read(&output).unwrap(), edited_bytes);
    fs::write(
        &ops,
        serde_json::to_vec(&json!({"version":1,"operations":[
            {"type":"remove_audio_asset","id":"effect"},
            {"type":"remove_audio_track","id":"effect"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let removed = edit(&output, &ops, &rejected);
    assert!(
        removed.status.success(),
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    let final_scene: Value = serde_json::from_slice(&fs::read(&rejected).unwrap()).unwrap();
    assert_eq!(final_scene["audio"]["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(final_scene["audio"]["assets"].as_array().unwrap().len(), 1);
    assert_eq!(
        final_scene["audio"]["word_cues"],
        source["audio"]["word_cues"]
    );
    fs::remove_dir_all(root).unwrap();
}
