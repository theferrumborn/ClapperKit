//! Validate a combined nested/shared edit through real CLI publication and previews.
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn nested_shared_window_mask_structure_workflow_is_rendered_and_atomic() {
    // Keep every generated file on the workspace volume, independent of the host temp setting.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("scoped-combined-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let scene_path = root.join("scene.json");
    let ops_path = root.join("ops.json");
    let edited_path = root.join("edited.json");
    let source = json!({"schema_version":5,"name":"combined scoped workflow","width":64,"height":32,
    "fps":{"numerator":30,"denominator":1},"duration_frames":12,"background":[0,0,0,1],"fonts":[],
    "layers":[
        {"id":"subject","content":{"type":"rect","width":4,"height":4},"color":[0,0,1,1],"transform":{"x":2,"y":24}},
        {"id":"left","content":{"type":"composition","composition":"outer"},"color":[1,1,1,1]},
        {"id":"right","content":{"type":"composition","composition":"outer"},"color":[1,1,1,1],"transform":{"x":32}}
    ],"compositions":[
        {"id":"outer","width":32,"height":24,"duration_frames":10,"background":[0,0,0,0],"layers":[
            {"id":"nested","content":{"type":"composition","composition":"leaf"},"color":[1,1,1,1],"transform":{"x":4,"y":4}}
        ]},
        {"id":"leaf","width":16,"height":16,"duration_frames":6,"background":[0,0,0,0],"layers":[
            {"id":"subject","content":{"type":"rect","width":16,"height":16},"color":[1,0,0,1]},
            {"id":"junk","content":{"type":"rect","width":2,"height":2},"color":[1,1,1,1],"transform":{"x":12,"y":12}}
        ]}
    ]});
    let original = serde_json::to_vec(&source).unwrap();
    fs::write(&scene_path, &original).unwrap();
    let overlay =
        json!({"id":"overlay","content":{"type":"rect","width":4,"height":16},"color":[0,1,0,1]});
    let mask = json!({"content":{"type":"rect","width":8,"height":16}});
    let operations = json!({"version":1,"operations":[
        {"type":"set_scoped_layer_window","composition":"leaf","id":"subject","start_frame":2,"end_frame":4},
        {"type":"set_scoped_layer_mask","composition":"leaf","id":"subject","mask":mask},
        {"type":"add_scoped_layer","composition":"leaf","index":0,"layer":overlay},
        {"type":"move_scoped_layer","composition":"leaf","id":"overlay","index":2},
        {"type":"remove_scoped_layer","composition":"leaf","id":"junk"}
    ]});
    fs::write(&ops_path, serde_json::to_vec(&operations).unwrap()).unwrap();
    let result = run(&[
        "edit",
        scene_path.to_str().unwrap(),
        "--ops",
        ops_path.to_str().unwrap(),
        "--output",
        edited_path.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["operations"], 5);
    assert_eq!(fs::read(&scene_path).unwrap(), original);
    let edited_bytes = fs::read(&edited_path).unwrap();
    let edited = rve_scene::parse_scene_bytes(&edited_bytes).unwrap();
    let inspected = run(&["inspect", edited_path.to_str().unwrap()]);
    assert!(inspected.status.success());
    let inspection: Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(inspection["content_hash"], report["content_hash"]);

    // Construct an expected scene independently, without the edit implementation.
    let mut expected_value = source.clone();
    let mut subject = source["compositions"][1]["layers"][0].clone();
    subject["start_frame"] = json!(2);
    subject["end_frame"] = json!(4);
    subject["mask"] = mask;
    expected_value["compositions"][1]["layers"] = json!([subject, overlay]);
    let expected =
        rve_scene::parse_scene_bytes(&serde_json::to_vec(&expected_value).unwrap()).unwrap();
    let mut renderer = Renderer::new_with_backend(&edited, &root, Backend::Cpu).unwrap();
    let mut oracle = Renderer::new_with_backend(&expected, &root, Backend::Cpu).unwrap();
    for frame in [0, 2, 3, 4] {
        let actual = renderer.render(&edited, frame).unwrap();
        let expected_frame = oracle.render(&expected, frame).unwrap();
        assert_eq!(actual.rgba, expected_frame.rgba);
        let pixel = |x: usize, y: usize| &actual.rgba[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
        // Both instances inherit the same local mask/window; the colliding root ID is untouched.
        for x in [4, 36] {
            assert_eq!(pixel(x + 1, 8), [0, 255, 0, 255]);
            assert_eq!(
                pixel(x + 6, 8),
                if (2..4).contains(&frame) {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 0, 255]
                }
            );
            assert_eq!(pixel(x + 10, 8), [0, 0, 0, 255]);
        }
        assert_eq!(pixel(3, 25), [0, 0, 255, 255]);
        let preview = root.join(format!("preview-{frame}.png"));
        let expected_png = root.join(format!("expected-{frame}.png"));
        expected_frame.save_png(&expected_png).unwrap();
        let preview_result = run(&[
            "preview",
            edited_path.to_str().unwrap(),
            "--frame",
            &frame.to_string(),
            "--output",
            preview.to_str().unwrap(),
            "--backend",
            "cpu",
            "--no-cache",
        ]);
        assert!(
            preview_result.status.success(),
            "{}",
            String::from_utf8_lossy(&preview_result.stderr)
        );
        assert_eq!(fs::read(preview).unwrap(), fs::read(expected_png).unwrap());
    }

    // A late invalid reference discards valid preceding edits and publishes nothing.
    let rejected_path = root.join("rejected.json");
    fs::write(&ops_path, serde_json::to_vec(&json!({"version":1,"operations":[
        {"type":"set_scoped_layer_mask","composition":"leaf","id":"subject","mask":{"content":{"type":"circle","radius":2}}},
        {"type":"add_scoped_layer","composition":"leaf","layer":{"id":"cycle","content":{"type":"composition","composition":"outer"},"color":[1,1,1,1]}}
    ]})).unwrap()).unwrap();
    let rejected = run(&[
        "edit",
        edited_path.to_str().unwrap(),
        "--ops",
        ops_path.to_str().unwrap(),
        "--output",
        rejected_path.to_str().unwrap(),
    ]);
    assert!(!rejected.status.success());
    assert!(!rejected_path.exists());
    assert_eq!(fs::read(&scene_path).unwrap(), original);
    assert_eq!(fs::read(&edited_path).unwrap(), edited_bytes);
    fs::remove_dir_all(root).unwrap();
}
