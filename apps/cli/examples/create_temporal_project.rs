//! Author a shutter-integrated study and a separate sharp control from ordinary scene data.
// Generated scenes and their receipts use the current scene schema.
use rve_scene::Scene;
use serde_json::{Value, json};
use std::{error::Error, fs, io::Write, path::Path};

const FRAMES: u64 = 90;
const PANEL: [f64; 4] = [0.055, 0.105, 0.15, 1.0];
const WHITE: [f64; 4] = [0.92, 0.95, 0.94, 1.0];
const MUTED: [f64; 4] = [0.48, 0.64, 0.7, 1.0];
const MINT: [f64; 4] = [0.25, 0.95, 0.78, 1.0];

fn rect(id: &str, x: f64, y: f64, width: f64, height: f64, radius: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":width,"height":height,"radius":radius},
        "transform":{"x":x,"y":y},"color":color})
}
fn label(id: &str, text: &str, x: f64, y: f64, size: f64, width: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"text","text":text,"font":"sans","size":size,"max_width":width},
        "transform":{"x":x,"y":y},"color":color})
}
fn track(property: &str, values: &[(u64, f64)]) -> Value {
    json!({"property":property,"keyframes":values.iter().map(|(frame,value)|
        json!({"frame":frame,"value":value,"easing":{"type":"linear"}})).collect::<Vec<_>>()})
}
fn rotor() -> Value {
    json!({"id":"rotor","width":160,"height":116,"duration_frames":FRAMES,"background":[0,0,0,0],
        "rig":{"bones":[{"id":"pivot","rest":{"x":80,"y":58}}],
            "poses":[{"id":"still","bones":[]},{"id":"spun","bones":[{"bone":"pivot","delta":{"rotation_degrees":2880}}]}],
            "expressions":[],"playback":{"poses":[{"frame":0,"value":"still"},{"frame":89,"value":"spun"}],"expressions":[]}},
        "layers":[{"id":"blade","content":{"type":"rect","width":35,"height":3.5,"radius":1.75},
                "transform":{"y":-1.75},"rig_attachment":{"bone":"pivot","mask_space":"owner"},"color":[0.98,0.58,0.38,1]},
            {"id":"hub","content":{"type":"circle","radius":5},"transform":{"x":80,"y":58},"color":WHITE}]})
}
fn glass_module() -> Value {
    json!({"id":"glass-module","width":366,"height":112,"duration_frames":FRAMES,"background":[0,0,0,0],
        "layers":[{"id":"moving-light","content":{"type":"circle","radius":18},"transform":{"x":50,"y":66},
                "animations":[track("x",&[(0,50.),(15,316.),(30,50.),(45,316.),(60,50.),(75,316.),(89,50.)])],"color":[0.14,0.44,1,0.9]},
            {"id":"owner-glass","content":{"type":"rect","width":286,"height":52,"radius":13},
                "transform":{"x":40,"y":42},"color":[1,1,1,1],
                "mask":{"content":{"type":"rect","width":270,"height":48,"radius":12},"transform":{"x":48,"y":44}},
                "backdrop":{"sigma":1.5,"tint":[0.4,0.7,0.9,0.12],
                    "refraction":{"amplitude_px":[2,-1],"cell_size_px":24,"seed":17,"hold_frames":1,"edge":"clamp"}}}]})
}

fn authored_scene() -> Result<Scene, Box<dyn Error>> {
    let mut bar = rect("analytic-bar", 72., 139., 6., 28., 0., MINT);
    bar["animations"] = json!([track(
        "x",
        &[
            (0, 72.),
            (20, 552.),
            (40, 72.),
            (60, 552.),
            (80, 72.),
            (89, 288.)
        ]
    )]);
    let layers = vec![
        label("issue", "TEMPORAL STUDY / 010", 30., 10., 10., 560., MINT),
        label("title", "Time, integrated", 28., 27., 30., 580., WHITE),
        label(
            "subtitle",
            "8 samples / 1 frame exposure / linear light",
            30.,
            71.,
            12.,
            580.,
            MUTED,
        ),
        label(
            "translation-caption",
            "01 / TRANSLATION AT 24 PIXELS PER FRAME",
            30.,
            102.,
            10.,
            580.,
            WHITE,
        ),
        rect("translation-panel", 28., 122., 584., 62., 10., PANEL),
        bar,
        label(
            "shared-caption",
            "ONE SHUTTER, SHARED CLOCKS",
            30.,
            190.,
            10.,
            580.,
            MUTED,
        ),
        rect("rotation-panel", 28., 205., 180., 112., 12., PANEL),
        json!({"id":"rotor-instance","content":{"type":"composition","composition":"rotor"},"transform":{"x":36,"y":204},"color":[1,1,1,1]}),
        label(
            "rotation-caption",
            "02 / ROTATION",
            46.,
            212.,
            10.,
            150.,
            WHITE,
        ),
        rect("glass-panel", 230., 205., 382., 112., 12., PANEL),
        json!({"id":"glass-instance","content":{"type":"composition","composition":"glass-module"},"transform":{"x":246,"y":205},"color":[1,1,1,1],
            "timeline":{"stages":[{"stagger_index":0,"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":30,"iterations":null,"direction":"alternate"}}]}}),
        label(
            "glass-caption",
            "03 / NESTED GLASS",
            246.,
            213.,
            10.,
            350.,
            WHITE,
        ),
        label(
            "glass-note",
            "Owner mask / alternating local time",
            246.,
            304.,
            9.,
            350.,
            MUTED,
        ),
        rect(
            "footer-rule",
            30.,
            336.,
            580.,
            1.,
            0.,
            [0.22, 0.35, 0.4, 1.],
        ),
        label(
            "footer-left",
            "RUST VIDEO ENGINE",
            30.,
            344.,
            9.,
            280.,
            WHITE,
        ),
        label(
            "footer-right",
            "SDR / 30 FPS / CENTERED SHUTTER",
            393.,
            344.,
            9.,
            219.,
            MUTED,
        ),
    ];
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(
        &json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"Time / integrated study",
        "width":640,"height":360,"fps":{"numerator":30,"denominator":1},"duration_frames":FRAMES,"seed":1010,
        "background":[0.025,0.06,0.09,1],"fonts":[{"id":"sans","family":"Noto Sans","path":"assets/fonts/NotoSans-Regular.ttf"}],
        "output":{"temporal":{"type":"motion_blur","samples":8,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}},
        "compositions":[rotor(),glass_module()],"layers":layers}),
    )?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid temporal study: {errors:?}"))?;
    Ok(scene)
}

fn expectations() -> Value {
    // Derive positions and spatial overlap from authored velocity, without any engine evaluator.
    let midpoint_offsets = (0..8)
        .map(|index| f64::from(2 * index + 1 - 8) / 16.)
        .collect::<Vec<_>>();
    let left_edges = midpoint_offsets
        .iter()
        .map(|offset| 312. + 24. * offset)
        .collect::<Vec<_>>();
    let profile = (296..=336)
        .map(|x| {
            let x = f64::from(x);
            let coverage = left_edges
                .iter()
                .map(|left| ((x + 1.).min(left + 6.) - x.max(*left)).max(0.))
                .sum::<f64>()
                / 8.;
            json!({"x":x as u32,"coverage":coverage})
        })
        .collect::<Vec<_>>();
    json!({"schema_version":rve_scene::SCHEMA_VERSION,"size":[640,360],"fps":[30,1],"frames":FRAMES,"audio":false,
        "shutter":{"samples":8,"width_frames":[1,1],"centered":true,"boundary":"clamp"},
        "translation_frame10":{"left_at_center":312,"top":139,"width":6,"height":28,"velocity_px_per_frame":24,
            "midpoint_time_offsets_frames":midpoint_offsets,"midpoint_left_edges":left_edges,
            "midpoint_support_x":[301.5,328.5],"continuous_shutter_support_x":[300,330],
            "integrated_area_output_pixels":168,"centroid_x":315,"profile_pixel_y":150,
            "coverage_profile":profile,"source_color_srgb":MINT,"background_color_srgb":PANEL,
            "oracle":"Average of analytic pixel/rectangle overlaps at the eight exact shutter midpoints. It does not call scene evaluation or average rendered screenshots. Finite midpoint quadrature is not claimed identical to continuous integration at all velocities."},
        "rotor":{"native_size":[160,116],"pivot":[80,58],"radius_px":35,"unwrapped_angle_range_degrees":[0,2880],"end_frame":89},
        "glass":{"owner_isolated":true,"mask_space":"owner","child_timeline":{"duration_frames":30,"direction":"alternate"}},
        "sharp_control":"scene-sharp.json","recommended_frames":[0,10,19,20,30,40,60,80,89],
        "font_sha256":"b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5",
        "authorship":"Original geometry, layout, text and motion; no reference art, character, source or music copied",
        "scope":"Three-second silent study. Actual fractional evaluation and linear integration are provided by the engine. No opaque trail approximation, physical camera optics, audio cue proof, real-time or human-review claim."})
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    // Every generated file is exclusive; repeated generation cannot overwrite an authored project.
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "examples/temporal-study".into());
    let scene = authored_scene()?;
    let mut sharp = scene.clone();
    // This companion scene changes only the root temporal setting, not the authored motion.
    sharp.output = None;
    sharp
        .validate()
        .map_err(|errors| format!("invalid sharp temporal control: {errors:?}"))?;
    fs::create_dir(&directory)?;
    fs::create_dir(directory.join("assets"))?;
    fs::create_dir(directory.join("assets/fonts"))?;
    write_new(
        &directory.join("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )?;
    write_new(
        &directory.join("assets/fonts/OFL.txt"),
        include_bytes!("../../../assets/fonts/OFL.txt"),
    )?;
    write_new(
        &directory.join("scene.json"),
        &serde_json::to_vec_pretty(&scene)?,
    )?;
    write_new(
        &directory.join("scene-sharp.json"),
        &serde_json::to_vec_pretty(&sharp)?,
    )?;
    write_new(
        &directory.join("expectations.json"),
        &serde_json::to_vec_pretty(&expectations())?,
    )?;
    write_new(&directory.join("README.md"), README.as_bytes())?;
    // Admit through the same immutable font/media/registry snapshot used by ordinary clients.
    let project = rve_project::Project::open(&directory.join("scene.json"))?;
    println!(
        "{}",
        json!({"scene":project.scene_path,"schema_version":rve_scene::SCHEMA_VERSION,"frames":FRAMES,
        "size":[640,360],"fps":30,"audio":false,"shutter_samples":8,"content_hash":project.content_hash})
    );
    Ok(())
}

const README: &str = r#"# Time / original integrated study

An independently authored 640×360,30FPS,90-frame silent scene uses eight centered shutter midpoints over one frame. A six-pixel mint bar moves at24pixels/frame; a small rig rotates through eight unwrapped turns; a separate glass module samples only its own lower moving light, with an independent owner-space mask and alternating local timeline. Static text stays sharp because its state is unchanged throughout the exposure. The normal engine evaluates every fractional clock and averages linear-premultiplied scene states once per output frame.

`scene-sharp.json` is the same authored scene with the temporal output setting disabled. `expectations.json` independently derives frame10 midpoint positions, exact pixel/rectangle overlaps,168pixel area and315px centroid. Its finite eight-midpoint oracle is distinct from continuous exposure integration, and no engine evaluator or rendered-frame average generated these expected values. The opaque background requires color/linear-light analysis to recover bar coverage; this is not a transparent-alpha landmark claim.

```sh
cargo run --locked -p rve-cli --example create_temporal_project -- artifacts/temporal-study-new
cargo build --release --locked -p rve-cli --features gpu
.target/release/rve preview examples/temporal-study/scene.json --frame 10 --backend cpu --no-cache --output artifacts/temporal-cpu-10.png
.target/release/rve preview examples/temporal-study/scene.json --frame 10 --backend gpu --no-cache --output artifacts/temporal-metal-10.png
.target/release/rve preview examples/temporal-study/scene-sharp.json --frame 10 --backend gpu --no-cache --output artifacts/temporal-sharp-10.png
.target/release/rve render examples/temporal-study/scene.json --backend gpu --output artifacts/temporal-study.mp4 --speed 10 --quantizer 120 --threads 2
```

These commands are reproduction instructions, not export/decode/performance evidence. Generation refuses an existing destination. All art, geometry, wording and motion are original. Noto Sans is the pinned unmodified local font with its SIL OFL1.1 text included beside it. Root audio/cue timing has separate engine tests; this sample contains no audio and establishes no audio synchronization. It makes no physical camera, real-time, complete style/reference or external human-review claim. Everything generated stays on KIOXIA.
"#;
