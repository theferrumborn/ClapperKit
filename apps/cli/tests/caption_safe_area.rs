//! Exercise the editable safe-area layout through the actual CLI workflow.
use std::{fs, path::Path, process::Command};

fn invoke(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

fn succeeds(args: &[&str]) {
    let result = invoke(args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn adapted_layout_compiles_fits_and_rejects_invalid_destinations() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("caption-safe-area-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::copy(
        base.join("examples/caption-sequence/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let original = root.join("layout.json");
    let source = include_bytes!("../../../examples/caption-sequence/windows.layout.json");
    fs::write(&original, source).unwrap();
    for (name, width, height) in [("landscape", 1280, 720), ("portrait", 720, 1280)] {
        let adapted = root.join(format!("{name}.layout.json"));
        let definition = root.join(format!("{name}.recipe.json"));
        let request = root.join(format!("{name}.request.json"));
        let scene = root.join(format!("{name}.scene.json"));
        let fitted = root.join(format!("{name}.fitted.json"));
        let path = |p: &Path| p.to_str().unwrap().to_owned();
        let args = [
            "styles",
            "caption-safe-area",
            original.to_str().unwrap(),
            "--x",
            "0.1",
            "--y",
            "0.1",
            "--width",
            "0.8",
            "--height",
            "0.8",
            "--output",
            adapted.to_str().unwrap(),
        ];
        succeeds(&args);
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(&adapted).unwrap()).unwrap();
        let n = |key: &str| value[key].as_f64().unwrap();
        // Check the entire entrance and exit envelope, not just the resting panel.
        assert!(n("x") >= 0.1 && n("x") + n("width") <= 0.9);
        assert!(n("y") - n("exit_distance") >= 0.1);
        assert!(n("y") + n("height") + n("entrance_distance") <= 0.9);
        let adapted_bytes = fs::read(&adapted).unwrap();
        assert!(!invoke(&args).status.success());
        assert_eq!(fs::read(&adapted).unwrap(), adapted_bytes);
        succeeds(&[
            "styles",
            "captions",
            &path(&adapted),
            "--output",
            &path(&definition),
        ]);
        let mut request_json: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../examples/caption-sequence/windows.request.json"
        ))
        .unwrap();
        request_json["canvas"]["width"] = width.into();
        request_json["canvas"]["height"] = height.into();
        fs::write(&request, serde_json::to_vec(&request_json).unwrap()).unwrap();
        succeeds(&[
            "styles",
            "compile",
            &path(&definition),
            &path(&request),
            "--output",
            &path(&scene),
        ]);
        succeeds(&[
            "styles",
            "fit-captions",
            &path(&scene),
            &path(&adapted),
            &path(&request),
            "--min-size",
            "2",
            "--max-size",
            "40",
            "--output",
            &path(&fitted),
        ]);
        let preview = root.join(format!("{name}.png"));
        // Exercise the fitted scene through the public renderer at the authored aspect ratio.
        succeeds(&[
            "preview",
            &path(&fitted),
            "--frame",
            "36",
            "--backend",
            "cpu",
            "--no-cache",
            "--output",
            &path(&preview),
        ]);
        let png = fs::read(preview).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), width);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), height);
    }
    let invalid = root.join("invalid.json");
    assert!(
        !invoke(&[
            "styles",
            "caption-safe-area",
            original.to_str().unwrap(),
            "--x",
            "0.9",
            "--y",
            "0",
            "--width",
            "0.2",
            "--height",
            "1",
            "--output",
            invalid.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(!invalid.exists());
    for (x, y, width, height) in [
        ("0", "0", "0", "1"),
        ("0", "0", "1", "0"),
        ("NaN", "0", "1", "1"),
        ("0", "0.8", "1", "0.3"),
    ] {
        assert!(
            !invoke(&[
                "styles",
                "caption-safe-area",
                original.to_str().unwrap(),
                "--x",
                x,
                "--y",
                y,
                "--width",
                width,
                "--height",
                height,
                "--output",
                invalid.to_str().unwrap()
            ])
            .status
            .success()
        );
        assert!(!invalid.exists());
    }
    assert!(
        !invoke(&[
            "styles",
            "caption-safe-area",
            original.to_str().unwrap(),
            "--x",
            "0",
            "--y",
            "0",
            "--width",
            "1",
            "--height",
            "1",
            "--output",
            original.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(&original).unwrap(), source);
    fs::remove_dir_all(root).unwrap();
}
