//! Exercise bounded chart preparation through the actual CLI and CPU preview.
use std::{fs, path::Path, process::Command};
fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) {
    let result = run(args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
#[test]
fn chart_prepare_compile_preview_and_publication_guards() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("line-chart-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let layout = root.join("layout.json");
    let definition = root.join("definition.json");
    let request = root.join("request.json");
    let scene = root.join("scene.json");
    fs::write(
        &layout,
        include_bytes!("../../../examples/line-chart/layout.json"),
    )
    .unwrap();
    fs::write(
        &request,
        include_bytes!("../../../examples/line-chart/request.json"),
    )
    .unwrap();
    let args = [
        "styles",
        "line-chart",
        layout.to_str().unwrap(),
        "--output",
        definition.to_str().unwrap(),
    ];
    success(&args);
    let bytes = fs::read(&definition).unwrap();
    assert!(!run(&args).status.success());
    assert_eq!(bytes, fs::read(&definition).unwrap());
    // Source aliasing and internal destinations must fail without publishing or creating storage.
    let source = fs::read(&layout).unwrap();
    assert!(
        !run(&[
            "styles",
            "line-chart",
            layout.to_str().unwrap(),
            "--output",
            layout.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(source, fs::read(&layout).unwrap());
    assert!(
        !run(&[
            "styles",
            "line-chart",
            layout.to_str().unwrap(),
            "--output",
            root.join(".rve/new.json").to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!root.join(".rve").exists());
    success(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ]);
    let mut images = Vec::new();
    for frame in ["0", "70"] {
        let path = root.join(format!("{frame}.png"));
        success(&[
            "preview",
            scene.to_str().unwrap(),
            "--frame",
            frame,
            "--backend",
            "cpu",
            "--no-cache",
            "--output",
            path.to_str().unwrap(),
        ]);
        images.push(fs::read(path).unwrap());
    }
    assert_ne!(images[0], images[1]);
    fs::write(&layout, b"{\"version\":1,\"points\":[]}").unwrap();
    assert!(
        !run(&[
            "styles",
            "line-chart",
            layout.to_str().unwrap(),
            "--output",
            root.join("bad.json").to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!root.join("bad.json").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn multi_chart_prepares_compiles_and_animates_two_series() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("multi-chart-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let layout = root.join("layout.json");
    let definition = root.join("definition.json");
    let request = root.join("request.json");
    let scene = root.join("scene.json");
    fs::write(
        &layout,
        serde_json::to_vec(&serde_json::json!({
            "version":1,"x_domain":[0,3],"y_domain":[0,3],"plot":[40,20,240,140],
            "stroke_width":2,"marker_radius":3,
            "series":[
                {"points":[[0,0],[1,2],[3,1]],"reveal_start_frame":10,"reveal_end_frame":40},
                {"points":[[0,2],[2,1],[3,3]],"reveal_start_frame":30,"reveal_end_frame":70}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let mut request_json: serde_json::Value =
        serde_json::from_slice(include_bytes!("../../../examples/line-chart/request.json"))
            .unwrap();
    request_json["recipe"]["id"] = "data-multi-line-chart".into();
    request_json["theme"]["series-0"] = serde_json::json!([1, 0, 0, 1]);
    request_json["theme"]["series-1"] = serde_json::json!([0, 1, 0, 1]);
    request_json["theme"]["marker-0"] = serde_json::json!([1, 0, 0, 1]);
    request_json["theme"]["marker-1"] = serde_json::json!([0, 1, 0, 1]);
    fs::write(&request, serde_json::to_vec(&request_json).unwrap()).unwrap();
    let args = [
        "styles",
        "multi-line-chart",
        layout.to_str().unwrap(),
        "--output",
        definition.to_str().unwrap(),
    ];
    success(&args);
    let before = fs::read(&definition).unwrap();
    // Exclusive publication protects both an existing definition and invalid requests.
    assert!(!run(&args).status.success());
    assert_eq!(before, fs::read(&definition).unwrap());
    success(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ]);
    let mut frames = Vec::new();
    for frame in ["0", "50", "70"] {
        let path = root.join(format!("{frame}.png"));
        success(&[
            "preview",
            scene.to_str().unwrap(),
            "--frame",
            frame,
            "--backend",
            "cpu",
            "--no-cache",
            "--output",
            path.to_str().unwrap(),
        ]);
        frames.push(fs::read(path).unwrap());
    }
    assert_ne!(frames[0], frames[1]);
    assert_ne!(frames[1], frames[2]);
    fs::remove_dir_all(root).unwrap();
}
