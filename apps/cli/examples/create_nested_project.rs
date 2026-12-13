//! Original two-level composition study; all geometry, timing and direction are authored here.
// Generated scenes and their receipts use the current scene schema.
use rve_scene::Scene;
use serde_json::json;
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("examples/nested-study"));
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"Nested study — one card, two clocks",
        "width":640,"height":360,"fps":{"numerator":60,"denominator":1},"duration_frames":60,
        "seed":20261030,"background":[0.027,0.039,0.071,1],
        "fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}],
        "layers":[
            {"id":"eyebrow","color":[0.43,0.79,0.78,1],"transform":{"x":34,"y":20},
                "content":{"type":"text","text":"RVE   /   NESTED STUDY 01","font":"sans","size":10,"max_width":570}},
            {"id":"headline","color":[0.94,0.95,0.91,1],"transform":{"x":32,"y":41},
                "content":{"type":"text","text":"One card. Two clocks.","font":"sans","size":34,"max_width":580}},
            {"id":"left-label","color":[0.63,0.71,0.79,1],"transform":{"x":36,"y":102},
                "content":{"type":"text","text":"01   FORWARD / FULL ALPHA","font":"sans","size":10,"max_width":270}},
            {"id":"right-label","color":[0.63,0.71,0.79,1],"transform":{"x":338,"y":102},
                "content":{"type":"text","text":"02   REVERSE / GROUP ALPHA 0.5","font":"sans","size":10,"max_width":270}},
            {"id":"forward-card","color":[1,1,1,1],"transform":{"x":34,"y":128},
                "content":{"type":"composition","composition":"card"},
                "mask":{"content":{"type":"rect","width":244,"height":176,"radius":16},"transform":{"x":34,"y":128}},
                "animations":[{"property":"y","keyframes":[{"frame":0,"value":128},{"frame":29,"value":122},{"frame":59,"value":128}]}]},
            {"id":"reverse-card","color":[1,1,1,1],"start_frame":6,
                "transform":{"x":338,"y":128,"scale_x":0.96,"scale_y":0.96,"rotation_degrees":-2,"opacity":0.5},
                "content":{"type":"composition","composition":"card"},
                "timeline":{"stages":[{"mapping":{"start_frame":6,"duration_frames":48,"delay_frames":0,
                    "stagger_frames":0,"iterations":1,"direction":"reverse"},"stagger_index":0}]},
                "mask":{"content":{"type":"rect","width":244,"height":176,"radius":16},"transform":{"x":338,"y":128}}},
            {"id":"footer","color":[0.43,0.51,0.61,1],"transform":{"x":35,"y":328},
                "content":{"type":"text","text":"2 DEFINITIONS / 2 LEVELS / SHARED FONT / NATIVE VIEWPORTS / 60 FPS","font":"sans","size":9,"max_width":590}}
        ],
        "compositions":[
            {"id":"card","width":244,"height":176,"duration_frames":60,"seed":12,"background":[0,0,0,0],"layers":[
                {"id":"paper","color":[0.10,0.16,0.22,1],"content":{"type":"rect","width":244,"height":176,"radius":16}},
                {"id":"index","color":[0.56,0.72,0.76,1],"transform":{"x":18,"y":15},
                    "content":{"type":"text","text":"LOCAL MOTION / SHARED SOURCE","font":"sans","size":9,"max_width":215}},
                {"id":"main-mark","color":[1,1,1,1],"transform":{"x":18,"y":46,"scale_x":2.1,"scale_y":2.1},
                    "content":{"type":"composition","composition":"mark"},
                    "mask":{"content":{"type":"circle","radius":45},"transform":{"x":66,"y":95},
                        "animations":[{"property":"x","keyframes":[{"frame":0,"value":50},{"frame":47,"value":90}]}]}},
                {"id":"echo-mark","color":[0.72,0.87,1,1],"start_frame":8,"end_frame":54,
                    "transform":{"x":152,"y":64,"scale_x":1.35,"scale_y":1.35,"rotation_degrees":18,"opacity":0.72},
                    "content":{"type":"composition","composition":"mark"}},
                {"id":"caption","color":[0.76,0.83,0.83,1],"transform":{"x":18,"y":149},
                    "content":{"type":"text","text":"reused shapes / isolated time","font":"sans","size":10,"max_width":215}}
            ]},
            {"id":"mark","width":48,"height":48,"duration_frames":48,"seed":33,"background":[0,0,0,0],"layers":[
                {"id":"mint","color":[0.38,0.88,0.72,1],"transform":{"x":18,"y":25},
                    "content":{"type":"circle","radius":15},
                    "animations":[{"property":"x","keyframes":[{"frame":0,"value":15},{"frame":23,"value":22},{"frame":47,"value":15}]}]},
                {"id":"coral","color":[0.98,0.49,0.36,1],"transform":{"x":30,"y":25},
                    "content":{"type":"circle","radius":15},
                    "animations":[{"property":"y","keyframes":[{"frame":0,"value":28},{"frame":23,"value":17},{"frame":47,"value":28}]}]},
                {"id":"spark","color":[0.98,0.86,0.59,1],"transform":{"x":18,"y":7,"rotation_degrees":45},
                    "content":{"type":"rect","width":11,"height":11,"radius":2},
                    "effects":[{"type":"glow","sigma":1,"color":[0.98,0.68,0.24,0.3],"intensity":0.4}]}
            ]}
        ]
    }))?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid nested study: {errors:?}"))?;
    // Project creation refuses any existing directory before writing the shared licensed font assets.
    let path = rve_project::create_project(&directory, "flat-vector")?;
    fs::write(&path, serde_json::to_vec_pretty(&scene)?)?;
    let project = rve_project::Project::open(&path)?;
    println!(
        "{}",
        json!({"scene":project.scene_path,"content_hash":project.content_hash,
        "authorship":"original Rust-authored geometry, layout and timing; bundled OFL Noto Sans",
        "schema_version":rve_scene::SCHEMA_VERSION,"composition_definitions":2,"frames":60,"fps":60,"width":640,"height":360,"audio":"silent"})
    );
    Ok(())
}
