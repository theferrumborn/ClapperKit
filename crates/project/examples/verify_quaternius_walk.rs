//! Compare the native skinned positions to independently baked source-asset poses.
use rve_render::scene3d::mesh::generate_animated_skinned_mesh;
use rve_scene::{
    Content, FrameSample,
    scene3d::{MeshSource3d, SourceLimits3d},
};
use serde_json::Value;
use std::{error::Error, fs};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    assert_eq!(
        args.len(),
        4,
        "usage: verify_quaternius_walk scene.json frame oracle.json"
    );
    let scene = rve_scene::parse_scene_bytes(&fs::read(&args[1])?).map_err(|e| e.to_string())?;
    let frame: u64 = args[2].to_string_lossy().parse()?;
    let Content::Scene3d { scene: native } = &scene.layers[0].content else {
        panic!("native scene required")
    };
    let source = &native.meshes[0].source;
    let MeshSource3d::SkinnedIndexed { skin, .. } = source else {
        panic!("skin required")
    };
    let mesh = generate_animated_skinned_mesh(
        source,
        skin,
        FrameSample::integer(frame),
        scene.duration_frames,
        &SourceLimits3d::default(),
        u64::MAX,
        "person",
    )?;
    let oracle: Value = serde_json::from_slice(&fs::read(&args[3])?)?;
    let parts = oracle["poses"][0].as_array().unwrap();
    // The baked reference preserves original GLB primitive and vertex order.
    let reference: Vec<_> = parts
        .iter()
        .flat_map(|part| part["vertices"].as_array().unwrap())
        .collect();
    assert_eq!(mesh.vertices().len(), reference.len());
    let mut maximum = 0.0_f64;
    for (vertex, expected) in mesh.vertices().iter().zip(reference) {
        for axis in 0..3 {
            let diff = (vertex.position[axis] - expected["position"][axis].as_f64().unwrap()).abs();
            maximum = maximum.max(diff);
        }
    }
    println!(
        "frame={frame} vertices={} max_position_difference={maximum:.9}",
        mesh.vertices().len()
    );
    // The external oracle rounds each coordinate to six decimal places.
    assert!(
        maximum < 0.0001,
        "source asset and native skeletal positions diverge"
    );
    Ok(())
}
