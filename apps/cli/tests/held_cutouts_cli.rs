//! Exercise cutout preparation and the resulting ordinary scene through real CLI commands.
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) {
    let output = run(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn cutouts_prepare_compile_preview_and_preserve_outputs() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("held-cutouts-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("assets")).unwrap();
    for asset in ["cutout-a.png", "cutout-b.png"] {
        fs::copy(
            base.join("examples/collage-recipes/assets").join(asset),
            root.join("assets").join(asset),
        )
        .unwrap();
    }
    let layout = root.join("layout.json");
    let definition = root.join("definition.json");
    let request = root.join("request.json");
    let scene = root.join("scene.json");
    fs::write(
        &layout,
        include_bytes!("../../../examples/collage-recipes/held.layout.json"),
    )
    .unwrap();
    fs::write(
        &request,
        include_bytes!("../../../examples/collage-recipes/held.request.json"),
    )
    .unwrap();
    let args = [
        "styles",
        "cutouts",
        layout.to_str().unwrap(),
        "--output",
        definition.to_str().unwrap(),
    ];
    success(&args);
    let bytes = fs::read(&definition).unwrap();
    assert!(!run(&args).status.success());
    assert_eq!(bytes, fs::read(&definition).unwrap());
    let source = fs::read(&layout).unwrap();
    assert!(
        !run(&[
            "styles",
            "cutouts",
            layout.to_str().unwrap(),
            "--output",
            layout.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(source, fs::read(&layout).unwrap());
    // Reserved paths fail before creating the internal destination directory.
    assert!(
        !run(&[
            "styles",
            "cutouts",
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
    for frame in ["9", "10"] {
        let image = root.join(format!("preview-{frame}.png"));
        success(&[
            "preview",
            scene.to_str().unwrap(),
            "--frame",
            frame,
            "--backend",
            "cpu",
            "--no-cache",
            "--output",
            image.to_str().unwrap(),
        ]);
        let bytes = fs::read(image).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        images.push(bytes);
    }
    assert_ne!(images[0], images[1]);
    fs::write(&layout, b"{\"version\":1,\"cutouts\":[]}").unwrap();
    let rejected = root.join("rejected.json");
    assert!(
        !run(&[
            "styles",
            "cutouts",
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
