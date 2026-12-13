// Generated scenes and their receipts use the current scene schema.
use rve_render::Frame;
use rve_scene::Scene;
use serde_json::json;
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("artifacts/phase2-project"));
    let scene_path = rve_project::create_project(&directory, "flat-vector")?;
    fs::write(
        directory.join("assets/landscape.svg"),
        include_bytes!("../../../examples/vector-original.svg"),
    )?;
    // This original bitmap is generated in Rust and carries no external image/creator rights.
    let mut rgba = vec![0; 96 * 96 * 4];
    for y in 0..96 {
        for x in 0..96 {
            let dx = (x as f64 - 47.5) / 43.0;
            let dy = (y as f64 - 47.5) / 43.0;
            let alpha = ((1.0 - (dx * dx + dy * dy).sqrt()) * 10.0).clamp(0.0, 1.0);
            let pixel = &mut rgba[(y * 96 + x) * 4..][..4];
            if alpha > 0.0 {
                pixel.copy_from_slice(&[
                    if (x / 12 + y / 12) % 2 == 0 { 255 } else { 38 },
                    (110 + x) as u8,
                    (170 + y / 2) as u8,
                    (alpha * 255.0).round() as u8,
                ]);
            }
        }
    }
    Frame {
        width: 96,
        height: 96,
        rgba,
    }
    .save_png(directory.join("assets/orbit.png"))?;
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"Original asset and light study","width":1920,"height":1080,
        "fps":{"numerator":60,"denominator":1},"duration_frames":180,"seed":2026,"background":[0.035,0.055,0.105,1.0],
        "fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}],
        "assets":[{"id":"landscape","path":"assets/landscape.svg","kind":"svg"},{"id":"orbit","path":"assets/orbit.png","kind":"png"}],
        "layers":[
            {"id":"light-panel","content":{"type":"rect","width":550,"height":590,"radius":42},"color":[1,1,1,1],"transform":{"x":1250,"y":300,"opacity":0.85},
                "gradient":{"type":"linear","start":[0,0],"end":[550,590],"stops":[{"offset":0,"color":[0.37,0.16,0.9,0.6]},{"offset":0.5,"color":[0.05,0.78,0.85,0.85]},{"offset":1,"color":[0.94,0.2,0.42,0.45]}]},
                "effects":[{"type":"blur","sigma":1},{"type":"glow","sigma":8,"color":[0.2,0.38,1,0.5],"intensity":0.7}],
                "mask":{"content":{"type":"circle","radius":265},"transform":{"x":1525,"y":595}}},
            {"id":"landscape","content":{"type":"svg","asset":"landscape","width":1050,"height":590},"color":[1,1,1,1],"transform":{"x":80,"y":300},
                "effects":[{"type":"glow","sigma":3,"color":[0.2,0.75,1,0.6],"intensity":0.7}],
                "mask":{"content":{"type":"rect","width":1050,"height":590,"radius":18},"transform":{"x":80,"y":300},
                    "animations":[{"property":"scale_x","keyframes":[{"frame":0,"value":0.01,"easing":{"type":"cubic_bezier","x1":0.2,"y1":0.8,"x2":0.2,"y2":1}},{"frame":60,"value":1}]}]}},
            {"id":"orbit","content":{"type":"image","asset":"orbit","width":140,"height":140},"color":[1,1,1,1],"transform":{"x":1525,"y":555},
                "animations":[{"property":"rotation_degrees","keyframes":[{"frame":0,"value":0},{"frame":180,"value":360}]}],
                "effects":[{"type":"glow","sigma":4,"color":[0.1,1,0.8,0.8],"intensity":1.2}]},
            {"id":"accent","content":{"type":"rect","width":300,"height":10,"radius":5},"color":[1,1,1,1],"transform":{"x":80,"y":244},
                "gradient":{"type":"linear","start":[0,0],"end":[300,0],"stops":[{"offset":0,"color":[0.15,1,0.8,1]},{"offset":1,"color":[0.65,0.3,1,1]}]}},
            {"id":"title","content":{"type":"text","text":"RUST / MOTION","font":"sans","size":78,"max_width":1740},"color":[0.92,0.97,1,1],"transform":{"x":80,"y":66}},
            {"id":"subtitle","content":{"type":"text","text":"SVG + PNG  /  LINEAR LIGHT  /  METAL GPU","font":"sans","size":29,"max_width":1740},"color":[0.3,0.91,0.82,1],"transform":{"x":84,"y":182}},
            {"id":"footer","content":{"type":"text","text":"ORIGINAL ASSETS  /  IMMUTABLE INPUTS  /  YOUR TIMELINE","font":"sans","size":23,"max_width":1700},"color":[0.7,0.78,0.9,1],"transform":{"x":84,"y":978}}
        ]
    }))?)?;
    rve_project::validate(&scene)?;
    rve_project::atomic_write(&scene_path, &serde_json::to_vec_pretty(&scene)?)?;
    println!("{}", scene_path.display());
    Ok(())
}
