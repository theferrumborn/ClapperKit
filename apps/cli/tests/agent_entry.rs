use serde_json::Value;
use std::{fs, process::Command};

fn run(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{:?} exited with {}: {}",
        args,
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn install_route_and_review_are_offline_and_non_destructive() {
    // Start without a repository or an existing agent directory.
    let root = std::env::temp_dir().join(format!(
        "rve-guides-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let dst = root.join("rustvideo");
    let args = ["skills", "install", "--dir", dst.to_str().unwrap()];
    let all = run(&["skills", "list"]);
    assert_eq!(run(&args)["skills"], all["skills"]);
    let entry = dst.join("SKILL.md");
    assert!(
        fs::read_to_string(&entry)
            .unwrap()
            .contains("name: rustvideo")
    );
    fs::write(&entry, "personal instructions").unwrap();
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(entry).unwrap(), "personal instructions");
    for name in all["skills"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        let body = run(&["skills", "show", name]);
        assert_eq!(
            body["markdown"],
            fs::read_to_string(dst.join(format!("references/skills/{name}/guide.md"))).unwrap()
        );
    }
    for brief in ["sessiz 2D dizi", "silent 3D animation"] {
        let route = run(&["skills", "route", brief]);
        let steps = route["skills"].as_array().unwrap();
        assert!(
            !steps.is_empty()
                && steps
                    .iter()
                    .all(|s| all["skills"].as_array().unwrap().contains(s))
        );
    }
    assert!(run(&["capabilities", "--json"])["features"].is_object());
    let scene = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/swallow-flight/scene.json"
    );
    let bytes = fs::read(scene).unwrap();
    assert!(run(&["diagnose", scene])["issues"].is_array());
    assert_eq!(run(&["repair", scene, "--dry-run"])["dry_run"], true);
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["repair", scene])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(bytes, fs::read(scene).unwrap());
    fs::remove_dir_all(root).unwrap();
}
