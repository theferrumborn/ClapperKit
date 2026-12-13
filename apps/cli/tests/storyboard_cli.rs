//! Exercise actual storyboard preparation, compilation and previews with captured assets.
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
fn storyboard_prepare_compile_preview_and_publication_guards() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("storyboard-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    for asset in [
        "cutout-a.png",
        "cutout-b.png",
        "cutout-c.png",
        "fonts/NotoSans-Regular.ttf",
    ] {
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
        include_bytes!("../../../examples/collage-recipes/storyboard.layout.json"),
    )
    .unwrap();
    fs::write(
        &request,
        include_bytes!("../../../examples/collage-recipes/storyboard.request.json"),
    )
    .unwrap();
    let args = [
        "styles",
        "storyboard",
        layout.to_str().unwrap(),
        "--output",
        definition.to_str().unwrap(),
    ];
    success(&args);
    let bytes = fs::read(&definition).unwrap();
    assert!(!run(&args).status.success());
    assert_eq!(bytes, fs::read(&definition).unwrap());
    // Rejected publication must preserve input and avoid creating reserved storage.
    let source = fs::read(&layout).unwrap();
    assert!(
        !run(&[
            "styles",
            "storyboard",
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
            "storyboard",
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
    for frame in ["2", "24"] {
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
        fs::read(root.join("2.png")).unwrap(),
        fs::read(root.join("24.png")).unwrap()
    );
    fs::write(&layout, b"{\"version\":1,\"shots\":[]}").unwrap();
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
    fs::remove_dir_all(&root).unwrap();
}
