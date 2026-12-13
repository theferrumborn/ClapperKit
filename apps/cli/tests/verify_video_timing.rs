use serde_json::Value;
use std::{path::PathBuf, process::Command};

#[test]
fn cli_inspects_existing_fragment_timing_and_rejects_wrong_clock() {
    // This retained fixture is an engine export, not a new rendered video.
    let video = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/skill-audio-current-v1/project-sync/video.mp4");
    let run = |fps_den: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("verify-video-timing")
            .arg(&video)
            .args([
                "--fps-num",
                "30000",
                "--fps-den",
                fps_den,
                "--samples",
                "150",
                "--max-file-bytes",
                "1048576",
            ])
            .output()
            .unwrap()
    };
    let good = run("1001");
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    let report: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(report["samples"], 150);
    assert_eq!(report["duration_ticks"], 150150);
    assert_eq!(report["timescale"], 30000);
    assert_eq!(
        report["scope"],
        "supported-fragmented-mp4-declared-sample-timing-and-extents"
    );
    assert!(!run("1000").status.success());
}
