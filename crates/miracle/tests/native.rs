use rve_miracle::{
    LayerPath, MiracleEdit, MiracleEditPlan, MiracleOptions, analyze, apply_edits, decompose,
    write_bundle,
};
use rve_render::Backend;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_project(tag: &str, scene: serde_json::Value) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.target/tmp")
        .join(format!(
            "miracle-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("scene.json"),
        serde_json::to_vec_pretty(&scene).unwrap(),
    )
    .unwrap();
    root
}

fn base_scene() -> serde_json::Value {
    serde_json::json!({
        "schema_version": 24,
        "name": "miracle test",
        "width": 320,
        "height": 180,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 30,
        "background": [0.02, 0.03, 0.05, 1.0],
        "fonts": [],
        "layers": [
            {
                "id": "backdrop",
                "content": {"type": "rect", "width": 320.0, "height": 180.0, "radius": 0.0},
                "color": [0.08, 0.12, 0.20, 1.0],
                "transform": {"x": 0.0, "y": 0.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
                "start_frame": 0,
                "end_frame": 30
            },
            {
                "id": "box",
                "content": {"type": "rect", "width": 80.0, "height": 80.0, "radius": 8.0},
                "color": [1.0, 0.55, 0.18, 1.0],
                "transform": {"x": 120.0, "y": 50.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
                "start_frame": 0,
                "end_frame": 30
            }
        ]
    })
}

fn open(root: &Path) -> rve_project::Project {
    rve_project::Project::open(&root.join("scene.json")).unwrap()
}

#[test]
fn decomposition_extracts_layers_depth_and_pick() {
    let root = temp_project("decompose", base_scene());
    let project = open(&root);
    let analysis = analyze(&project, 0).unwrap();
    assert_eq!(analysis.manifest.layers.len(), 2);
    assert_eq!(analysis.manifest.world.layer_count, 2);
    assert_eq!(analysis.manifest.source.scene_path, "scene.json");
    let options = MiracleOptions {
        backend: Backend::Cpu,
        ..Default::default()
    };
    let frame = decompose(&project, 0, &options).unwrap();
    assert_eq!(frame.composite.width, 320);
    assert_eq!(frame.captures.len(), 2, "all visible layers should extract");
    let box_layer = frame
        .manifest
        .layers
        .iter()
        .find(|layer| layer.id == "box")
        .unwrap();
    assert!(box_layer.active_at_frame);
    assert!(box_layer.coverage > 0.0);
    assert!(box_layer.capture_index.is_some());
    assert!(box_layer.bounds.is_some());

    // The backdrop is full-frame; the box wins the pick at its centre.
    let picked = frame.pick(160, 90).unwrap();
    assert_eq!(picked.id, "box");
    let outside = frame.pick(10, 10).unwrap();
    assert_eq!(outside.id, "backdrop");

    let box_capture = &frame.captures[box_layer.capture_index.unwrap()];
    let center = (90 * 320 + 160) * 4 + 3;
    let outside_alpha = (10 * 320 + 10) * 4 + 3;
    assert!(box_capture.frame.rgba[center] > 200);
    assert_eq!(box_capture.frame.rgba[outside_alpha], 0);

    let bundle = write_bundle(&frame, &root.join("miracle"), false).unwrap();
    assert!(bundle.manifest_path.exists());
    assert!(bundle.composite_path.exists());
    assert!(bundle.depth_path.exists());
    assert_eq!(bundle.layer_paths.len(), 2);
    let saved: rve_miracle::MiracleManifest =
        serde_json::from_slice(&std::fs::read(&bundle.manifest_path).unwrap()).unwrap();
    assert_eq!(saved.frame, 0);
    assert_eq!(saved.layers.len(), 2);
    assert!(saved.depth.is_some());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn cancelled_decomposition_returns_before_rendering() {
    let root = temp_project("cancel", base_scene());
    let project = open(&root);
    let error =
        rve_miracle::decompose_cancellable(&project, 0, &MiracleOptions::default(), || true)
            .unwrap_err();
    assert!(matches!(error, rve_miracle::MiracleError::Cancelled));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn nested_composition_child_is_isolated_by_authored_path() {
    let mut scene = base_scene();
    scene["layers"] = serde_json::json!([
        {
            "id": "backdrop",
            "content": {"type": "rect", "width": 320.0, "height": 180.0, "radius": 0.0},
            "color": [0.02, 0.03, 0.05, 1.0],
            "transform": {"x": 0.0, "y": 0.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
            "start_frame": 0,
            "end_frame": 30
        },
        {
            "id": "panel-instance",
            "content": {"type": "composition", "composition": "panel"},
            "color": [1.0, 1.0, 1.0, 1.0],
            "transform": {"x": 30.0, "y": 20.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
            "start_frame": 0,
            "end_frame": 30
        }
    ]);
    scene["compositions"] = serde_json::json!([
        {
            "id": "panel",
            "width": 160,
            "height": 100,
            "duration_frames": 30,
            "background": [0.2, 0.0, 0.0, 1.0],
            "layers": [
                {
                    "id": "panel-bg",
                    "content": {"type": "rect", "width": 160.0, "height": 100.0, "radius": 0.0},
                    "color": [0.2, 0.0, 0.0, 1.0],
                    "transform": {"x": 0.0, "y": 0.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
                    "start_frame": 0,
                    "end_frame": 30
                },
                {
                    "id": "panel-dot",
                    "content": {"type": "circle", "radius": 12.0},
                    "color": [0.0, 0.9, 0.7, 1.0],
                    "transform": {"x": 60.0, "y": 45.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
                    "start_frame": 0,
                    "end_frame": 30
                }
            ]
        }
    ]);
    let root = temp_project("nested", scene);
    let project = open(&root);
    let options = MiracleOptions::default();
    let frame = decompose(&project, 0, &options).unwrap();
    let dot = frame
        .manifest
        .layers
        .iter()
        .find(|layer| layer.id == "panel-dot")
        .unwrap();
    assert_eq!(dot.scope.as_deref(), Some("panel"));
    assert_eq!(dot.parent_path.as_deref(), Some("root/layers/1"));
    let capture = &frame.captures[dot.capture_index.unwrap()];
    // Root panel background at (30,20) is hidden in the dot's extraction.
    let root_pixel = (25 * 320 + 35) * 4 + 3;
    assert_eq!(capture.frame.rgba[root_pixel], 0);

    let picked = frame.pick(30 + 60, 20 + 45).unwrap();
    assert_eq!(picked.id, "panel-dot");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn edits_are_local_and_validate() {
    let root = temp_project("edits", base_scene());
    let project = open(&root);
    let path = LayerPath::root(1);
    let plan = MiracleEditPlan {
        schema_version: rve_miracle::MIRACLE_SCHEMA_VERSION,
        edits: vec![
            MiracleEdit::SetOpacity {
                layer: path.clone(),
                value: 0.4,
            },
            MiracleEdit::Offset {
                layer: path.clone(),
                x: 44.0,
                y: 33.0,
            },
            MiracleEdit::SetColor {
                layer: path.clone(),
                color: [0.0, 1.0, 0.0, 1.0],
            },
        ],
    };
    let edited = apply_edits(&project.scene, &plan).unwrap();
    let layer = &edited.layers[1];
    assert!((layer.transform.opacity - 0.4).abs() < 1e-9);
    assert!((layer.transform.x - 44.0).abs() < 1e-9);
    assert_eq!(layer.color, [0.0, 1.0, 0.0, 1.0]);

    let bad_depth = MiracleEditPlan {
        schema_version: rve_miracle::MIRACLE_SCHEMA_VERSION,
        edits: vec![MiracleEdit::SetDepth {
            layer: path,
            z: 10.0,
        }],
    };
    assert!(apply_edits(&project.scene, &bad_depth).is_err());
    let _ = std::fs::remove_dir_all(root);
}
