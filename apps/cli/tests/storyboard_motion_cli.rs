//! Real CLI version dispatch, canonical compile and visible moving-still output.
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) {
    let r = run(args);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
}
#[test]
fn motion_storyboard_prepares_compiles_and_previews_through_cli() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("story-motion-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("assets")).unwrap();
    fs::copy(
        base.join("examples/collage-recipes/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/NotoSans-Regular.ttf"),
    )
    .unwrap();
    // Source dimensions in the layout match these independently generated pixels.
    let rgba = (0..128)
        .flat_map(|i| [(i % 16 * 12 + 20) as u8, (i / 16 * 20 + 20) as u8, 100, 255])
        .collect();
    rve_render::Frame {
        width: 16,
        height: 8,
        rgba,
    }
    .save_png(root.join("assets/photo.png"))
    .unwrap();
    fs::write(
        root.join("layout.json"),
        include_bytes!("../../../examples/storyboard-motion/layout.json"),
    )
    .unwrap();
    fs::write(
        root.join("request.json"),
        include_bytes!("../../../examples/storyboard-motion/request.json"),
    )
    .unwrap();
    let layout = root.join("layout.json");
    let definition = root.join("definition.json");
    let request = root.join("request.json");
    let scene = root.join("scene.json");
    let args = [
        "styles",
        "storyboard",
        layout.to_str().unwrap(),
        "--output",
        definition.to_str().unwrap(),
    ];
    success(&args);
    let original = fs::read(&definition).unwrap();
    assert!(!run(&args).status.success());
    assert_eq!(original, fs::read(&definition).unwrap());
    success(&[
        "styles",
        "compile",
        definition.to_str().unwrap(),
        request.to_str().unwrap(),
        "--output",
        scene.to_str().unwrap(),
    ]);
    for frame in ["14", "30"] {
        success(&[
            "preview",
            scene.to_str().unwrap(),
            "--backend",
            "cpu",
            "--frame",
            frame,
            "--no-cache",
            "--output",
            root.join(format!("{frame}.png")).to_str().unwrap(),
        ]);
    }
    assert_ne!(
        fs::read(root.join("14.png")).unwrap(),
        fs::read(root.join("30.png")).unwrap()
    );
    // Resolve actual captured dimensions even when the author supplied a wrong hint.
    let mut wrong: serde_json::Value = serde_json::from_slice(&fs::read(&layout).unwrap()).unwrap();
    wrong["shots"][0]["source_size"] = serde_json::json!([1, 8]);
    fs::write(&layout, serde_json::to_vec(&wrong).unwrap()).unwrap();
    let resolved = root.join("resolved.json");
    let args = [
        "styles",
        "storyboard",
        layout.to_str().unwrap(),
        "--assets-from",
        scene.to_str().unwrap(),
        "--output",
        resolved.to_str().unwrap(),
    ];
    let output = run(&args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        receipt["sources"][0]["source_size"],
        serde_json::json!([16, 8])
    );
    assert_eq!(fs::read(&resolved).unwrap(), original);
    assert!(!run(&args).status.success());
    assert_eq!(fs::read(&resolved).unwrap(), original);
    let eased = serde_json::json!({"version":3,"motion":wrong,"easing":["ease_in_out"]});
    let mut linked = eased.clone();
    linked["motion"]["shots"][0]["poses"][1]["frame"] = 10.into();
    linked["motion"]["shots"][0]["poses"][2]["frame"] = 20.into();
    linked["motion"]["shots"][0]["shot"]["exit_start_event"] = "transition_start".into();
    linked["motion"]["shots"][0]["shot"]["end_event"] = "transition_end".into();
    let mut second = linked["motion"]["shots"][0].clone();
    second["shot"]["role"] = "second".into();
    second["shot"]["start_event"] = "transition_start".into();
    second["shot"]["enter_end_event"] = "transition_end".into();
    second["shot"]["exit_start_event"] = "second_exit".into();
    second["shot"]["end_event"] = "second_end".into();
    linked["motion"]["shots"]
        .as_array_mut()
        .unwrap()
        .push(second);
    linked["easing"] = serde_json::json!(["ease_in_out", "linear"]);
    let cross = serde_json::json!({"version":4,"eased":linked});
    let slide = serde_json::json!({"version":5,"eased":cross["eased"],"direction":"up"});
    for (version, value) in [(3, eased), (4, cross), (5, slide)] {
        fs::write(&layout, serde_json::to_vec(&value).unwrap()).unwrap();
        let output_path = root.join(format!("resolved-v{version}.json"));
        let args = [
            "styles",
            "storyboard",
            layout.to_str().unwrap(),
            "--assets-from",
            scene.to_str().unwrap(),
            "--output",
            output_path.to_str().unwrap(),
        ];
        let output = run(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            receipt["sources"][0]["source_size"],
            serde_json::json!([16, 8])
        );
        assert_eq!(receipt["revision"], version);
        let bytes = fs::read(&output_path).unwrap();
        assert!(!run(&args).status.success());
        assert_eq!(fs::read(&output_path).unwrap(), bytes);
        // Compile each wrapper and render beyond the linked transition. This
        // exercises version-specific preparation through the actual CLI.
        let mut input: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../examples/storyboard-motion/request.json"
        ))
        .unwrap();
        input["recipe"]["revision"] = version.into();
        if version >= 4 {
            input["timeline"]["duration_frames"] = 100.into();
            for (event, frame) in [
                ("transition_start", 30),
                ("transition_end", 40),
                ("second_exit", 90),
                ("second_end", 94),
            ] {
                input["timeline"]["events"][event] = frame.into();
            }
        }
        let request_path = root.join(format!("request-v{version}.json"));
        fs::write(&request_path, serde_json::to_vec(&input).unwrap()).unwrap();
        let result_scene = root.join(format!("scene-v{version}.json"));
        success(&[
            "styles",
            "compile",
            output_path.to_str().unwrap(),
            request_path.to_str().unwrap(),
            "--output",
            result_scene.to_str().unwrap(),
        ]);
        success(&[
            "preview",
            result_scene.to_str().unwrap(),
            "--backend",
            "cpu",
            "--frame",
            "44",
            "--no-cache",
            "--output",
            root.join(format!("v{version}.png")).to_str().unwrap(),
        ]);
    }
    // Version 1 remains the original manually positioned API.
    fs::write(&layout, b"{\"version\":1}").unwrap();
    assert!(
        !run(&[
            "styles",
            "storyboard",
            layout.to_str().unwrap(),
            "--assets-from",
            scene.to_str().unwrap(),
            "--output",
            root.join("unsupported.json").to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!root.join("unsupported.json").exists());
    // Strict version parsing must reject duplicates and leave no new output.
    fs::write(&layout, b"{\"version\":2,\"version\":1}").unwrap();
    let rejected = root.join("rejected.json");
    assert!(
        !run(&[
            "styles",
            "storyboard",
            layout.to_str().unwrap(),
            "--output",
            rejected.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!rejected.exists());
    fs::remove_dir_all(root).unwrap();
}
