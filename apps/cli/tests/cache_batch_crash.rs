//! Real process loss in the opt-in synchronous CLI exporter.
#![cfg(unix)]

use rve_project::FrameCache;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const FRAMES: u64 = 128;
const SIZE: u32 = 64;

fn samples(mut bytes: &[u8]) -> u32 {
    let mut count = 0;
    while !bytes.is_empty() {
        assert!(bytes.len() >= 8);
        let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert!((8..=bytes.len()).contains(&size));
        match &bytes[4..8] {
            b"moof" | b"traf" => count += samples(&bytes[8..size]),
            b"trun" => count += u32::from_be_bytes(bytes[12..16].try_into().unwrap()),
            _ => {}
        }
        bytes = &bytes[size..];
    }
    count
}

fn cache_keys(root: &Path) -> Vec<String> {
    let mut keys = Vec::new();
    for entry in fs::read_dir(root.join(".rve/cache")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "rgba") {
            keys.push(path.file_stem().unwrap().to_str().unwrap().to_owned());
        }
    }
    keys
}

fn bundle_stages(root: &Path, pid: u32) -> Vec<PathBuf> {
    let prefix = format!(".rve-bundle-{pid}-");
    fs::read_dir(root)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path())
        .collect()
}

struct ChildGuard(std::process::Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        // Never leave a test encoder behind after an assertion or timeout.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn killed_batched_cli_export_reuses_verified_frames_on_new_export() {
    // The synchronous CLI has no job checkpoint; rerun starts a fresh encode.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-batch-crash-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let scene = root.join("scene.json");
    fs::write(&scene, serde_json::to_vec(&json!({"schema_version":2,"name":"batch crash",
        "width":SIZE,"height":SIZE,"fps":{"numerator":30,"denominator":1},"duration_frames":FRAMES,
        "background":[0,0,0,1],"fonts":[],"layers":[{"id":"dot",
        "content":{"type":"circle","radius":4},"color":[1,0,0,1],
        "animations":[{"property":"x","keyframes":[{"frame":0,"value":4},{"frame":FRAMES-1,"value":60}]}]}]})).unwrap()).unwrap();
    let movie = root.join("resumed.mp4");
    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args([
                "render",
                scene.to_str().unwrap(),
                "--output",
                movie.to_str().unwrap(),
                "--cache-batch-size",
                "8",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = child.0.stderr.take().unwrap();
    let (send, receive) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["progress"]["frames"]
                .as_u64()
                .is_some_and(|n| n >= 30)
            {
                let _ = send.send(());
            }
        }
    });
    receive
        .recv_timeout(Duration::from_secs(60))
        .expect("encoded progress before kill");
    // SIGKILL bypasses Rust destructors and simulates abrupt process loss.
    let writer_pid = child.0.id();
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    reader.join().unwrap();
    let abandoned_stages = bundle_stages(&root, writer_pid);
    assert!(
        !abandoned_stages.is_empty(),
        "killed export left a private bundle stage"
    );
    assert!(
        !movie.exists(),
        "partial AV1 must never be published as final output"
    );
    assert!(
        !root.join(".rve/jobs").exists(),
        "this CLI path has no job checkpoint"
    );
    let keys = cache_keys(&root);
    assert!(keys.len() >= 8 && keys.len() < FRAMES as usize);
    let cache = FrameCache::new(&root, 128 * 1024 * 1024).unwrap();
    for key in &keys {
        // Real cache admission verifies dimensions, payload checksum and length.
        assert!(cache.load(key, SIZE, SIZE).unwrap().is_some());
    }
    let rerun = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "render",
            scene.to_str().unwrap(),
            "--output",
            movie.to_str().unwrap(),
            "--cache-batch-size",
            "8",
        ])
        .output()
        .unwrap();
    assert!(
        rerun.status.success(),
        "{}",
        String::from_utf8_lossy(&rerun.stderr)
    );
    // The next export sweeps only the verified inactive stage of the dead writer.
    assert!(bundle_stages(&root, writer_pid).is_empty());
    let response: Value = serde_json::from_slice(&rerun.stdout).unwrap();
    assert_eq!(response["stats"]["frames_submitted"], FRAMES);
    assert_eq!(response["stats"]["frames_encoded"], FRAMES);
    assert!(response["stats"]["source"]["cache_hits"].as_u64().unwrap() >= keys.len() as u64);
    assert_eq!(samples(&fs::read(&movie).unwrap()), FRAMES as u32);
    let reference = root.join("reference.mp4");
    let cold = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args([
            "render",
            scene.to_str().unwrap(),
            "--output",
            reference.to_str().unwrap(),
            "--no-frame-cache",
        ])
        .output()
        .unwrap();
    assert!(
        cold.status.success(),
        "{}",
        String::from_utf8_lossy(&cold.stderr)
    );
    assert_eq!(fs::read(movie).unwrap(), fs::read(reference).unwrap());
    fs::remove_dir_all(root).unwrap();
}
