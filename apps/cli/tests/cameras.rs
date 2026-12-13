// Public-process proof of v6 admission, independently authored expected pixels and migration safety.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn root() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "cli-camera-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn rve(args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if success {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap()
}

fn document() -> Value {
    json!({"schema_version":6,"name":"Original CLI camera overlap proof","width":64,"height":32,
        "fps":{"numerator":60,"denominator":1},"duration_frames":4,"background":[0,0,0,1],"fonts":[],
        "camera":{"position":[32,16,-1000],"projection":{"type":"perspective","focal_length_px":1000},"near":1,"far":3000,"order":"depth"},
        "layers":[
            {"id":"near-red","depth":{"z":0},"transform":{"x":20,"y":10},"color":[1,0,0,1],"content":{"type":"rect","width":24,"height":20}},
            {"id":"far-blue","depth":{"z":1000},"transform":{"x":8,"y":4},"color":[0,0,1,1],"content":{"type":"rect","width":48,"height":40}},
            {"id":"clipped-green","depth":{"z":-999.5},"color":[0,1,0,1],"content":{"type":"rect","width":64,"height":32}}],
        "compositions":[{"id":"unused-view","width":8,"height":8,"duration_frames":4,"background":[0,0,0,0],
            "camera":{"position":[4,4,-10],"projection":{"type":"orthographic","pixels_per_unit":1},"near":1,"far":20},"layers":[]}]})
}

#[test]
fn process_camera_depth_order_clipping_metadata_and_nondestructive_migration() {
    let root = root();
    let source = root.join("scene.json");
    let png = root.join("actual.png");
    let arg = source.to_str().unwrap();
    let mut value = document();
    fs::write(&source, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    assert_eq!(rve(&["validate", arg], true)["schema_version"], 6);
    let info = rve(&["inspect", arg], true);
    assert_eq!(info["root_camera"]["projection"]["type"], "perspective");
    assert_eq!(info["camera_definitions"], 1);
    assert_eq!(info["depth_layers"], 3);
    let preview = rve(
        &[
            "preview",
            arg,
            "--frame",
            "0",
            "--output",
            png.to_str().unwrap(),
        ],
        true,
    );
    assert_eq!(preview["cache_hit"], false);
    // Hand-derived projection: far blue occupies the same 24x20 rectangle; near red must cover it.
    let mut expected = value.clone();
    expected.as_object_mut().unwrap().remove("camera");
    expected["layers"] = json!([{"id":"expected-red","transform":{"x":20,"y":10},"color":[1,0,0,1],"content":{"type":"rect","width":24,"height":20}}]);
    let expected: rve_scene::Scene = serde_json::from_value(expected).unwrap();
    let mut renderer = rve_render::Renderer::new(&expected, &root).unwrap();
    let expected_png = root.join("expected.png");
    renderer
        .render(&expected, 0)
        .unwrap()
        .save_png(&expected_png)
        .unwrap();
    assert_eq!(fs::read(&png).unwrap(), fs::read(expected_png).unwrap());
    assert_eq!(
        rve(
            &[
                "preview",
                arg,
                "--frame",
                "0",
                "--output",
                png.to_str().unwrap()
            ],
            true
        )["cache_hit"],
        true
    );
    value["camera"]["order"] = json!("layer_order");
    fs::write(&source, serde_json::to_vec(&value).unwrap()).unwrap();
    let painter = rve(
        &[
            "preview",
            arg,
            "--frame",
            "0",
            "--output",
            png.to_str().unwrap(),
        ],
        true,
    );
    assert_ne!(painter["cache_key"], preview["cache_key"]);
    // An independent flat-blue control distinguishes actual painter order from a mere cache miss.
    let mut expected = value.clone();
    expected.as_object_mut().unwrap().remove("camera");
    expected["layers"] = json!([{"id":"expected-blue","transform":{"x":20,"y":10},"color":[0,0,1,1],"content":{"type":"rect","width":24,"height":20}}]);
    let expected: rve_scene::Scene = serde_json::from_value(expected).unwrap();
    let mut renderer = rve_render::Renderer::new(&expected, &root).unwrap();
    let expected_png = root.join("blue.png");
    renderer
        .render(&expected, 0)
        .unwrap()
        .save_png(&expected_png)
        .unwrap();
    assert_eq!(fs::read(&png).unwrap(), fs::read(expected_png).unwrap());
    let preserved = fs::read(&source).unwrap();
    let denied = root.join("denied.json");
    rve(
        &[
            "migrate",
            arg,
            "--target-version",
            "5",
            "--output",
            denied.to_str().unwrap(),
        ],
        false,
    );
    assert!(!denied.exists());
    assert_eq!(fs::read(&source).unwrap(), preserved);
    assert!(
        rve(&["schema", "--version", "6"], true)["properties"]
            .get("camera")
            .is_some()
    );
    assert!(
        rve(&["schema", "--version", "5"], true)["properties"]
            .get("camera")
            .is_none()
    );
    value.as_object_mut().unwrap().remove("camera");
    value["compositions"] = json!([]);
    value["layers"] = json!([]);
    value["schema_version"] = json!(5);
    let legacy = serde_json::to_vec(&value).unwrap();
    fs::write(&source, &legacy).unwrap();
    let migrated = root.join("v6.json");
    assert_eq!(
        rve(
            &[
                "migrate",
                arg,
                "--target-version",
                "6",
                "--output",
                migrated.to_str().unwrap()
            ],
            true
        )["schema_version"],
        6
    );
    assert_eq!(fs::read(&source).unwrap(), legacy);
    assert_eq!(
        rve(&["validate", migrated.to_str().unwrap()], true)["valid"],
        true
    );
    fs::remove_dir_all(root).unwrap();
}
