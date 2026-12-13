//! Local tile tuning survives an actual process loss without widening the job request wire.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[test]
fn local_tiled_job_rejects_changed_or_tampered_resume_then_recovers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "cli-job-tiles-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir(&root).unwrap();
    let scene = json!({"schema_version":1,"name":"Tiled process loss","width":256,"height":256,
        "fps":{"numerator":30,"denominator":1},"duration_frames":360,"background":[0,0,0,1],"fonts":[],
        "layers":[{"id":"marker","content":{"type":"rect","width":48,"height":80},"color":[1,0.2,0.1,1],
            "animations":[{"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"linear"}},
                {"frame":359,"value":200,"easing":{"type":"linear"}}]}]}]});
    let scene_path = root.join("scene.json");
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut request = json!({"scene":"scene.json","output":"video.mp4","backend":"cpu", "options":{
        "speed":10,"quantizer":120,"threads":2,"fragment_frames":30,"frame_cache":true,"pipeline":true}});
    let start_request = root.join("start.json");
    fs::write(&start_request, serde_json::to_vec(&request).unwrap()).unwrap();
    let binary = env!("CARGO_BIN_EXE_rve");
    let mut child = Command::new(binary)
        .arg("start-job")
        .arg(&start_request)
        .arg("--root")
        .arg(&root)
        .args(["--tiles", "4"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let (job_id, record_path) = 'capture: loop {
        let folder = root.join(".rve/jobs");
        if let Ok(entries) = fs::read_dir(folder) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "json") {
                    continue;
                }
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
                    continue;
                };
                if record["status"]["checkpoint"]["frames_encoded"]
                    .as_u64()
                    .unwrap_or(0)
                    >= 30
                    && record["status"]["checkpoint"]["source_identity"].is_string()
                {
                    assert_eq!(record["record_version"], 2);
                    assert_eq!(record["cli_tiles"], 4);
                    let id = record["status"]["job_id"].as_str().unwrap().to_string();
                    // Terminate the owning process only after the checksummed checkpoint exists.
                    child.kill().unwrap();
                    child.wait().unwrap();
                    break 'capture (id, path);
                }
            }
        }
        if child.try_wait().unwrap().is_some() {
            panic!("job finished before the interruption point");
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            panic!("job did not reach checkpoint");
        }
        thread::sleep(Duration::from_millis(10));
    };
    request["resume_job_id"] = json!(job_id);
    let resume_request = root.join("resume.json");
    fs::write(&resume_request, serde_json::to_vec(&request).unwrap()).unwrap();
    let run_resume = |tiles: &str| {
        Command::new(binary)
            .arg("resume-job")
            .arg(&resume_request)
            .arg("--root")
            .arg(&root)
            .args(["--tiles", tiles])
            .output()
            .unwrap()
    };
    // Missing source proves mismatched tuning is rejected before scene capture.
    fs::rename(&scene_path, root.join("scene.saved")).unwrap();
    let mismatch = run_resume("2");
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("tile target changed"));
    assert!(!root.join("video.mp4").exists());
    fs::rename(root.join("scene.saved"), &scene_path).unwrap();

    let genuine_record = fs::read(&record_path).unwrap();
    let mut forged: Value = serde_json::from_slice(&genuine_record).unwrap();
    forged["cli_tiles"] = json!(8);
    fs::write(&record_path, serde_json::to_vec(&forged).unwrap()).unwrap();
    let bad = run_resume("4");
    assert!(!bad.status.success());
    assert!(!root.join("video.mp4").exists());
    fs::write(&record_path, &genuine_record).unwrap();

    let resumed = run_resume("4");
    assert!(
        resumed.status.success(),
        "{}",
        String::from_utf8_lossy(&resumed.stderr)
    );
    let status: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(status["state"], "completed");
    assert_eq!(status["encoder_tuning"]["requested_tiles"], 4);
    assert_eq!(status["stats"]["frames_encoded"], 360);
    assert!(root.join("video.mp4").exists());
    // Keep the real movie on SSD for optional independent OS decoder verification.
    if std::env::var_os("RVE_KEEP_JOB_TILE_TEST").is_some() {
        println!("{}", root.display());
    } else {
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn default_local_job_retains_version_one_record_and_json() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "cli-job-default-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir(&root).unwrap();
    let scene = json!({"schema_version":1,"name":"Default job", "width":64,"height":64,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0.1,0.2,0.3,1],"fonts":[],"layers":[]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let request = json!({"scene":"scene.json","output":"default.mp4","backend":"cpu"});
    fs::write(
        root.join("request.json"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    // Omitted tuning follows the original V1 record and public CLI result path.
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("start-job")
        .arg(root.join("request.json"))
        .arg("--root")
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(status.get("encoder_tuning").is_none());
    let id = status["job_id"].as_str().unwrap();
    let record: Value = serde_json::from_slice(
        &fs::read(root.join(".rve/jobs").join(format!("{id}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(record["record_version"], 1);
    assert!(record.get("cli_tiles").is_none());
    fs::remove_dir_all(root).unwrap();
}
