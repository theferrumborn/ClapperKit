//! Generate the original camera observatory with licensed fonts and self-authored geometry.
// Generated scenes and their receipts use the current scene schema.
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("examples/camera-study"));
    // Read the checked-in scene through the exact current-version parser.
    let scene =
        rve_scene::parse_scene_bytes(include_bytes!("../../../examples/camera-study/scene.json"))?;
    // Exclusive project creation supplies the bundled OFL font and refuses existing destinations.
    let path = rve_project::create_project(&directory, "flat-vector")?;
    fs::write(
        directory.join("assets/compass.svg"),
        include_bytes!("../../../examples/camera-study/assets/compass.svg"),
    )?;
    let mut expectations: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../examples/camera-study/expectations.json"
    ))?;
    expectations["schema_version"] = rve_scene::SCHEMA_VERSION.into();
    fs::write(
        directory.join("expectations.json"),
        serde_json::to_vec_pretty(&expectations)?,
    )?;
    fs::write(
        directory.join("README.md"),
        include_bytes!("../../../examples/camera-study/README.md"),
    )?;
    // This small raster is an original two-color checker, authored as unambiguous source pixels.
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16 {
        for x in 0..16 {
            let color = if (x / 4 + y / 4) % 2 == 0 {
                [71, 224, 184, 255]
            } else {
                [13, 58, 51, 255]
            };
            rgba.extend_from_slice(&color);
        }
    }
    rve_render::Frame {
        width: 16,
        height: 16,
        rgba,
    }
    .save_png(directory.join("assets/checker.png"))?;
    fs::write(&path, serde_json::to_vec_pretty(&scene)?)?;
    let project = rve_project::Project::open(&path)?;
    println!(
        "{}",
        serde_json::json!({"scene":project.scene_path,"content_hash":project.content_hash,
        "schema_version":rve_scene::SCHEMA_VERSION,"width":1920,"height":1080,"fps":60,"frames":180,"audio":"silent",
        "authorship":"original geometric camera observatory; bundled OFL Noto Sans"})
    );
    Ok(())
}
