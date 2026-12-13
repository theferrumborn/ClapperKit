//! End-to-end preparation and CPU preview for eased storyboard motion.
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn cli_prepares_and_previews_different_timing() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("eased-story-{}", std::process::id()));
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::copy(
        base.join("examples/collage-recipes/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/NotoSans-Regular.ttf"),
    )
    .unwrap();
    // This original asymmetric grid makes an early pan observable in a real preview.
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
    let motion: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../examples/storyboard-motion/layout.json"
    ))
    .unwrap();
    let mut request: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../examples/storyboard-motion/request.json"
    ))
    .unwrap();
    for (name, layout, revision) in [
        ("linear", motion.clone(), 2),
        (
            "eased",
            serde_json::json!({"version":3,"motion":motion,"easing":["ease_in_out"]}),
            3,
        ),
    ] {
        let layout_path = root.join(format!("{name}.layout.json"));
        let def = root.join(format!("{name}.definition.json"));
        let request_path = root.join(format!("{name}.request.json"));
        let scene = root.join(format!("{name}.scene.json"));
        fs::write(&layout_path, serde_json::to_vec(&layout).unwrap()).unwrap();
        request["recipe"]["revision"] = revision.into();
        fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
        run(&[
            "styles",
            "storyboard",
            layout_path.to_str().unwrap(),
            "--output",
            def.to_str().unwrap(),
        ]);
        let published: serde_json::Value =
            serde_json::from_slice(&fs::read(&def).unwrap()).unwrap();
        assert_eq!(published["revision"], revision);
        assert_eq!(
            published["nodes"][0]["nodes"][1]["layer"]["animations"][0]["keyframes"][0]["easing"]["type"],
            if name == "eased" {
                "cubic_bezier"
            } else {
                "linear"
            }
        );
        run(&[
            "styles",
            "compile",
            def.to_str().unwrap(),
            request_path.to_str().unwrap(),
            "--output",
            scene.to_str().unwrap(),
        ]);
        run(&[
            "preview",
            scene.to_str().unwrap(),
            "--backend",
            "cpu",
            "--frame",
            "15",
            "--no-cache",
            "--output",
            root.join(format!("{name}.png")).to_str().unwrap(),
        ]);
    }
    assert_ne!(
        fs::read(root.join("linear.png")).unwrap(),
        fs::read(root.join("eased.png")).unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}
