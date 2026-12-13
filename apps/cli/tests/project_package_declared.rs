//! Exercise declared-input packaging through the actual CLI.

use std::{fs, path::Path, process::Command};

#[test]
fn package_declared_reports_scope_and_refuses_budget_or_existing_output() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "package-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let scene = root.join("scene.json");
    let scene_bytes = br#"{"schema_version":3,"name":"cli","width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,1],"fonts":[],"layers":[]}"#;
    fs::write(&scene, scene_bytes).unwrap();
    let output = root.join("project.rvepack");
    let invoke = |budget: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["project", "package-declared"])
            .arg(&scene)
            .arg("--output")
            .arg(&output)
            .args(["--max-bytes", budget])
            .output()
            .unwrap()
    };
    // A failed admission must not publish an output.
    assert!(!invoke("1").status.success());
    assert!(!output.exists());
    let result = invoke("1000000");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["format"], "RVEDECL1");
    assert_eq!(report["complete_project"], false);
    assert_eq!(
        report["bytes"].as_u64().unwrap(),
        fs::metadata(&output).unwrap().len()
    );
    let original = fs::read(&output).unwrap();
    assert_eq!(&original[..8], b"RVEDECL1");
    let verify = || {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["project", "verify-declared"])
            .arg(&output)
            .args(["--max-bytes", "1000000"])
            .output()
            .unwrap()
    };
    let verified = verify();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&verified.stdout).unwrap();
    assert_eq!(report["authenticated"], false);
    assert_eq!(report["restored"], false);
    // Existing archives and the input scene must survive a repeated command.
    assert!(!invoke("1000000").status.success());
    assert_eq!(fs::read(&output).unwrap(), original);
    assert_eq!(fs::read(&scene).unwrap(), scene_bytes);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let restored = root.join("restored");
        let run_restore = || {
            Command::new(env!("CARGO_BIN_EXE_rve"))
                .args(["project", "restore-declared"])
                .arg(&output)
                .arg("--output")
                .arg(&restored)
                .args(["--max-bytes", "1000000"])
                .output()
                .unwrap()
        };
        let result = run_restore();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["complete_project"], false);
        assert_eq!(report["path_profile"], "unicode-target-filesystem-v1");
        assert_eq!(fs::read(restored.join("scene.json")).unwrap(), scene_bytes);
        // A second restore cannot replace an existing destination directory.
        assert!(!run_restore().status.success());
        assert_eq!(fs::read(restored.join("scene.json")).unwrap(), scene_bytes);
    }
    // A modified payload must not pass the independent archive reader.
    let mut corrupted = original;
    *corrupted.last_mut().unwrap() ^= 1;
    fs::write(&output, corrupted).unwrap();
    assert!(!verify().status.success());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn restore_declared_accepts_turkish_asset_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "package-unicode-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(root.join("görseller")).unwrap();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#;
    fs::write(root.join("görseller/ışık.svg"), svg).unwrap();
    fs::write(root.join("görseller/izin.txt"), b"license fixture").unwrap();
    let scene = serde_json::json!({"schema_version":3,"name":"cli unicode","width":32,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,1],
        "fonts":[],"layers":[],"assets":[{"id":"image","path":"görseller/ışık.svg","kind":"svg"}]});
    let scene_path = root.join("scene.json");
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let package = root.join("project.rvepack");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["project", "package-declared"])
        .arg(&scene_path)
        .arg("--output")
        .arg(&package)
        .args([
            "--max-bytes",
            "1000000",
            "--extra",
            "görseller/izin.txt",
            "--max-extra-bytes",
            "1024",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["format"], "RVEDECL2");
    let checked = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["project", "verify-declared"])
        .arg(&package)
        .args(["--max-bytes", "1000000"])
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(report["format"], "RVEDECL2");
    let restored = root.join("restored");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["project", "restore-declared"])
        .arg(&package)
        .arg("--output")
        .arg(&restored)
        .args(["--max-bytes", "1000000"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["format"], "RVEDECL2");
    assert_eq!(fs::read(restored.join("görseller/ışık.svg")).unwrap(), svg);
    assert_eq!(
        fs::read(restored.join("görseller/izin.txt")).unwrap(),
        b"license fixture"
    );
    fs::remove_dir_all(root).unwrap();
}
