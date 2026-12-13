//! Verify the real CLI's declaration inventory without producing video outputs.

use rve_audio::{AudioFormat, AudioLimits, PcmBlock, WavSink};
use serde_json::{Value, json};
use std::{fs, io::Cursor, path::Path, process::Command};

fn invoke(scene: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["project", "inputs"])
        .arg(scene)
        .output()
        .unwrap()
}

fn successful_report(scene: &Path, sizes: bool) -> Value {
    let output = if sizes {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["project", "inputs", "--sizes"])
            .arg(scene)
            .output()
            .unwrap()
    } else {
        invoke(scene)
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn inventory_preserves_role_namespaces_snapshot_hashes_and_read_only_behavior() {
    // All fixtures stay on the workspace SSD regardless of the host temp setting.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let parent = workspace.join(".tmp");
    fs::create_dir_all(&parent).unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = parent.join(format!("project-inputs-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let font = fs::read(workspace.join("assets/fonts/NotoSans-Regular.ttf")).unwrap();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#f00"/></svg>"##;
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate: 1000,
        channels: 1,
    };
    let mut audio = Cursor::new(Vec::new());
    let mut sink = WavSink::new(&mut audio, format, &limits).unwrap();
    sink.write_block(&PcmBlock::new(0, format, vec![0.0; 1000], &limits).unwrap())
        .unwrap();
    sink.finalize().unwrap();
    let audio = audio.into_inner();
    for (path, bytes) in [
        ("font.ttf", font.as_slice()),
        ("visual.svg", svg.as_slice()),
        ("sound.wav", audio.as_slice()),
    ] {
        fs::write(root.join(path), bytes).unwrap();
    }
    // Unused declarations are intentionally included, and IDs may repeat across roles.
    let scene = root.join("scene.json");
    let source = serde_json::to_vec(&json!({
        "schema_version":3,"name":"inventory","width":32,"height":32,
        "fps":{"numerator":10,"denominator":1},"duration_frames":10,
        "background":[0,0,0,1],"layers":[],
        "fonts":[{"id":"shared","path":"font.ttf","family":"Noto Sans"}],
        "assets":[{"id":"z_alias","path":"visual.svg","kind":"svg"},{"id":"shared","path":"visual.svg","kind":"svg"}],
        "audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"shared","path":"sound.wav"}],"tracks":[]}
    })).unwrap();
    fs::write(&scene, &source).unwrap();
    let report = successful_report(&scene, false);
    assert_eq!(report, successful_report(&scene, false));
    let sized = successful_report(&scene, true);
    assert_eq!(sized, successful_report(&scene, true));
    assert_eq!(report["format_version"], 1);
    assert_eq!(report["hash_algorithm"], "blake3");
    assert_eq!(report["scope"], "declared-font-visual-audio-snapshots");
    let expected = [
        ("audio", "shared", "sound.wav", audio.as_slice()),
        ("font", "shared", "font.ttf", font.as_slice()),
        ("visual", "shared", "visual.svg", svg.as_slice()),
        ("visual", "z_alias", "visual.svg", svg.as_slice()),
    ];
    assert_eq!(report["inputs"].as_array().unwrap().len(), expected.len());
    for ((input, sized_input), (role, id, path, bytes)) in report["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .zip(sized["inputs"].as_array().unwrap())
        .zip(expected)
    {
        assert_eq!(
            input,
            &json!({"role":role,"id":id,"path":path,"blake3":blake3::hash(bytes).to_hex().to_string()})
        );
        let mut expected_sized = input.clone();
        expected_sized["bytes"] = json!(bytes.len());
        assert_eq!(sized_input, &expected_sized);
        assert_eq!(fs::read(root.join(path)).unwrap(), bytes);
    }
    assert_eq!(fs::read(&scene).unwrap(), source);
    // Normal audio capture may leave its reserved `.rve` workspace directory.
    for entry in fs::read_dir(&root).unwrap() {
        assert!(
            ["scene.json", "font.ttf", "visual.svg", "sound.wav", ".rve"]
                .contains(&entry.unwrap().file_name().to_str().unwrap())
        );
    }
    // A new invocation captures revised bytes; the earlier report promises no future stability.
    let revised = String::from_utf8(svg.to_vec())
        .unwrap()
        .replace("#f00", "#00ff00");
    fs::write(root.join("visual.svg"), &revised).unwrap();
    let next = successful_report(&scene, true);
    assert_ne!(report["content_hash"], next["content_hash"]);
    assert_ne!(report["inputs"][2]["blake3"], next["inputs"][2]["blake3"]);
    assert_eq!(
        next["inputs"][2]["blake3"],
        blake3::hash(revised.as_bytes()).to_hex().to_string()
    );
    assert_eq!(next["inputs"][2]["blake3"], next["inputs"][3]["blake3"]);
    assert_ne!(sized["inputs"][2]["bytes"], next["inputs"][2]["bytes"]);
    assert_eq!(next["inputs"][2]["bytes"], revised.len());
    assert_eq!(next["inputs"][2]["bytes"], next["inputs"][3]["bytes"]);
    fs::remove_file(root.join("sound.wav")).unwrap();
    assert!(!invoke(&scene).status.success());
    fs::remove_dir_all(root).unwrap();
}
