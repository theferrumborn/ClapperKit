//! Original vector showcase; all SVG geometry and direction are authored here.
// Generated scenes and their receipts use the current scene schema.
use rve_scene::Scene;
use serde_json::json;
use std::{error::Error, fs, path::PathBuf};

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="260">
<path id="seal" fill-rule="evenodd" d="M20 20H220V220H20Z M80 80H160V160H80Z"/>
<path id="diamond" fill-rule="evenodd" d="M120 10L230 120L120 230L10 120Z M120 80L160 120L120 160L80 120Z"/>
<path id="trace" fill="none" stroke="black" d="M25 130C70 10 170 10 200 130C230 250 330 250 375 130"/>
</svg>"#;

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("examples/vector-study"));
    let path = rve_project::create_project(&directory, "flat-vector")?;
    let assets = directory.join("assets");
    fs::write(assets.join("original-paths.svg"), SVG)?;
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&json!({
    "schema_version":rve_scene::SCHEMA_VERSION,"name":"Original vector study — paths, reveal and morph",
    "width":1920,"height":1080,"fps":{"numerator":60,"denominator":1},
    "duration_frames":180,"seed":20261030,"background":[0.025,0.043,0.09,1],
    "fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}],
    "assets":[{"id":"paths","path":"assets/original-paths.svg","kind":"svg"}],
    "layers":[
        {"id":"eyebrow","color":[0.25,0.82,0.94,1],"transform":{"x":100,"y":68},
            "content":{"type":"text","text":"RVE   /   VECTOR STUDY 01","font":"sans","size":28,"max_width":1600}},
        {"id":"headline","color":[0.94,0.96,1,1],"transform":{"x":94,"y":122},
            "content":{"type":"text","text":"Geometry in motion.","font":"sans","size":100,"max_width":1740}},
        {"id":"left-panel","color":[0.07,0.11,0.20,1],"transform":{"x":96,"y":310},
            "content":{"type":"rect","width":816,"height":570,"radius":32}},
        {"id":"right-panel","color":[0.07,0.11,0.20,1],"transform":{"x":1008,"y":310},
            "content":{"type":"rect","width":816,"height":570,"radius":32}},
        {"id":"morphing-seal","color":[0.23,0.85,0.78,1],"transform":{"x":288,"y":378,"scale_x":1.8,"scale_y":1.8},
            "gradient":{"type":"linear","start":[10,10],"end":[230,230],"stops":[
                {"offset":0,"color":[0.19,0.86,0.80,1]},{"offset":1,"color":[0.32,0.44,0.98,1]}]},
            "content":{"type":"vector","shape":{"source":{"type":"svg_path","asset":"paths","path_id":"seal"},
                "fill":true,"morph":{"target":{"type":"svg_path","asset":"paths","path_id":"diamond"},
                "keyframes":[{"frame":0,"progress":0},{"frame":59,"progress":1},
                    {"frame":119,"progress":0},{"frame":179,"progress":1}]}}}},
        {"id":"revealing-curve","color":[0.99,0.66,0.34,1],"transform":{"x":1066,"y":362,"scale_x":1.75,"scale_y":1.75},
            "effects":[{"type":"glow","sigma":8,"color":[0.99,0.34,0.16,0.35],"intensity":0.7}],
            "content":{"type":"vector","shape":{"source":{"type":"svg_path","asset":"paths","path_id":"trace"},
                "fill":false,"stroke":{"width":8,"line_cap":"round","line_join":"round","dash_array":[28,12],"dash_offset":-8},
                "reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":0}},
                    {"frame":89,"range":{"start":0,"end":1}},{"frame":179,"range":{"start":0.3,"end":1}}]}}}},
        {"id":"left-caption","color":[0.72,0.79,0.90,1],"transform":{"x":132,"y":912},
            "content":{"type":"text","text":"01   /   TOPOLOGY MORPH + EVEN-ODD HOLE","font":"sans","size":27,"max_width":820}},
        {"id":"right-caption","color":[0.72,0.79,0.90,1],"transform":{"x":1044,"y":912},
            "content":{"type":"text","text":"02   /   ARC REVEAL + DASHED STROKE","font":"sans","size":27,"max_width":820}},
        {"id":"footer","color":[0.44,0.52,0.67,1],"transform":{"x":100,"y":1006},
            "content":{"type":"text","text":"ORIGINAL SVG GEOMETRY  /  RUST CPU + METAL  /  1920 × 1080 · 60 FPS","font":"sans","size":22,"max_width":1700}}
    ]}))?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid showcase: {errors:?}"))?;
    // The project directory is newly created; subsequent production reads snapshot these bytes.
    fs::write(&path, serde_json::to_vec_pretty(&scene)?)?;
    let project = rve_project::Project::open(&path)?;
    println!(
        "{}",
        json!({"scene":project.scene_path,"content_hash":project.content_hash,
        "authorship":"original Rust-authored SVG paths and direction; bundled OFL font",
        "frames":180,"fps":60,"width":1920,"height":1080,"audio":"silent"})
    );
    Ok(())
}
