use rve_project::Project;
use rve_render::Renderer;
use rve_scene::Scene;
use std::{fs, path::PathBuf};

#[test]
fn project_open_preserves_precision_sensitive_scene_pixels() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let fixture = root.join("fixtures/float-impact-v1/scene-positive.json");
    let mut direct: Scene = serde_json::from_slice(&fs::read(fixture).unwrap()).unwrap();
    // Restore the pre-serialization position from the documented Scene6 counterexample.
    direct.layers[0].transform.x = f64::from_bits(100_000_000_f64.to_bits() - 1);
    direct.schema_version = 20;
    direct.validate().unwrap();
    let path = root.join(format!(
        ".tmp/scene20-precision-{}.json",
        std::process::id()
    ));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, serde_json::to_vec_pretty(&direct).unwrap()).unwrap();
    let loaded = Project::open(&path).unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(
        loaded.scene.layers[0].transform.x.to_bits(),
        direct.layers[0].transform.x.to_bits()
    );
    let a = Renderer::new(&direct, &root)
        .unwrap()
        .render(&direct, 0)
        .unwrap();
    let b = Renderer::new(&loaded.scene, &root)
        .unwrap()
        .render(&loaded.scene, 0)
        .unwrap();
    assert_eq!(a.rgba, b.rgba);
    // The legacy parser remains unchanged and exhibits the independently recorded drift.
    direct.schema_version = 19;
    let legacy: Scene = serde_json::from_slice(&serde_json::to_vec(&direct).unwrap()).unwrap();
    let old = Renderer::new(&legacy, &root)
        .unwrap()
        .render(&legacy, 0)
        .unwrap();
    assert_eq!(
        a.rgba
            .iter()
            .zip(old.rgba.iter())
            .filter(|(x, y)| x != y)
            .count(),
        16
    );
}
