//! Re-editing pauses must preserve take-local alignment, while a pickup invalidates it.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn write_json(dir: &Path, name: &str, value: &Value) {
    fs::write(dir.join(name), serde_json::to_vec(value).unwrap()).unwrap();
}

fn cli(dir: &Path, args: &[&str], success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(result.status.success(), success, "{result:?}");
    serde_json::from_slice(if success {
        &result.stdout
    } else {
        &result.stderr
    })
    .unwrap()
}

#[test]
fn pause_changes_move_words_and_replaced_audio_requires_new_alignment() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&root).unwrap();
    let dir = root.join(format!("speech-edit-identity-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut manifest = json!({"version":1,"takes":[{
        "speaker":"Duru","voice":"Leda","text":"On bir.","pause_before_ms":0,
        "pcm16le":{"path":"response.pcm","sample_rate":24000,"channels":1}
    }]});
    write_json(&dir, "takes.json", &manifest);
    fs::write(dir.join("response.pcm"), vec![0u8; 48000]).unwrap();
    let assemble = |out: &str| {
        cli(
            &dir,
            &["speech-assemble", "takes.json", "--output", out],
            true,
        )
    };
    let initial = assemble("first.wav");
    let fingerprint = &initial["cues"][0]["take_blake3"];
    assert_eq!(fingerprint.as_str().unwrap().len(), 64);
    write_json(
        &dir,
        "words.json",
        &json!([
            {"text":"On","startMs":80,"endMs":240},
            {"text":" bir.","startMs":300,"endMs":520}
        ]),
    );
    write_json(
        &dir,
        "mapping.json",
        &json!({"takes":[{
            "source":"response.pcm","alignment":"words.json","format":"remotion",
            "take_blake3":fingerprint
        }]}),
    );
    manifest["takes"][0]["pause_before_ms"] = 500.into();
    write_json(&dir, "takes.json", &manifest);
    let edited = assemble("edited.wav");
    assert_eq!(&edited["cues"][0]["take_blake3"], fingerprint);
    write_json(&dir, "receipt.json", &edited);
    let captions = |out: &str, success| {
        cli(
            &dir,
            &[
                "speech-captions",
                "receipt.json",
                "mapping.json",
                "--format",
                "words",
                "--track",
                "voice",
                "--output",
                out,
            ],
            success,
        )
    };
    captions("script.json", true);
    let script: Value =
        serde_json::from_slice(&fs::read(dir.join("script.json")).unwrap()).unwrap();
    assert_eq!(script["cues"][0]["start_sample"], 13920);
    // Keep the same path, text and byte count to exercise waveform identity alone.
    fs::write(dir.join("response.pcm"), vec![1u8; 48000]).unwrap();
    let pickup = assemble("pickup.wav");
    assert_ne!(&pickup["cues"][0]["take_blake3"], fingerprint);
    write_json(&dir, "receipt.json", &pickup);
    captions("stale.json", false);
    assert!(!dir.join("stale.json").exists());
    fs::remove_dir_all(dir).unwrap();
}
