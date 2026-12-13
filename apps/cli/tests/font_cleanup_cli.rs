use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static ID: AtomicU64 = AtomicU64::new(0);

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

fn success(args: &[&str]) -> Value {
    let output = invoke(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn prune_unused_preserves_scopes_files_and_noop_bytes() {
    // The SSD wrapper supplies TMPDIR for all project fixtures and subprocesses.
    let root = std::env::temp_dir().join(format!(
        "rve-font-clean-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf");
    for name in ["a.ttf", "b.ttf", "old.ttf"] {
        fs::copy(&source, root.join(name)).unwrap();
    }
    let scene = root.join("scene.json");
    let doc = json!({"schema_version":19,"name":"cleanup","width":32,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
        "fonts":[{"id":"a","path":"a.ttf","family":"Noto Sans"},
                 {"id":"b","path":"b.ttf","family":"Noto Sans"},
                 {"id":"old","path":"old.ttf","family":"Noto Sans"}],
        "font_scope":["a"],"layers":[{"id":"main","content":{"type":"text","text":"A","font":"a","size":10,"max_width":30},"color":[1,1,1,1]}],
        "compositions":[{"id":"dormant","width":32,"height":32,"duration_frames":1,"background":[0,0,0,0],"font_scope":["b"],"layers":[]}]});
    fs::write(&scene, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    let scene_arg = scene.to_str().unwrap();
    let hash = success(&["inspect", scene_arg])["content_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    let result = success(&["fonts", "prune-unused", scene_arg, "--expected-hash", &hash]);
    assert_eq!(result["changed"], true);
    assert_eq!(result["removed_ids"], json!(["old"]));
    assert!(root.join("old.ttf").is_file());
    let kept: Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    assert_eq!(
        kept["fonts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|font| font["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(kept["compositions"][0]["font_scope"], json!(["b"]));
    let bytes = fs::read(&scene).unwrap();
    // Both stale writes and an idempotent cleanup preserve the exact existing bytes.
    assert!(
        !invoke(&["fonts", "prune-unused", scene_arg, "--expected-hash", &hash])
            .status
            .success()
    );
    assert_eq!(fs::read(&scene).unwrap(), bytes);
    let new_hash = result["content_hash"].as_str().unwrap();
    let noop = success(&[
        "fonts",
        "prune-unused",
        scene_arg,
        "--expected-hash",
        new_hash,
    ]);
    assert_eq!(noop["changed"], false);
    assert_eq!(noop["removed_ids"], json!([]));
    assert_eq!(noop["content_hash"], new_hash);
    assert_eq!(fs::read(&scene).unwrap(), bytes);
    // The CLI captures all declared inputs before editing; a missing one is rejected.
    fs::remove_file(root.join("b.ttf")).unwrap();
    assert!(
        !invoke(&[
            "fonts",
            "prune-unused",
            scene_arg,
            "--expected-hash",
            new_hash
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(&scene).unwrap(), bytes);
    fs::remove_dir_all(root).unwrap();
}
