//! Author an original material study using ordinary public scene-v9 controls.
// Generated scenes and their receipts use the current scene schema.
use rve_scene::Scene;
use serde_json::{Value, json};
use std::{error::Error, fs, io::Write, path::Path};

const FRAMES: u64 = 240;
const WHITE: [f64; 4] = [0.91, 0.95, 0.96, 1.0];
const MUTED: [f64; 4] = [0.48, 0.62, 0.68, 1.0];
const MINT: [f64; 4] = [0.29, 0.94, 0.76, 1.0];

fn rect(id: &str, x: f64, y: f64, width: f64, height: f64, radius: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"rect","width":width,"height":height,"radius":radius},
        "transform":{"x":x,"y":y},"color":color})
}
fn label(id: &str, text: &str, x: f64, y: f64, size: f64, width: f64, color: [f64; 4]) -> Value {
    json!({"id":id,"content":{"type":"text","text":text,"font":"sans","size":size,"max_width":width},
        "transform":{"x":x,"y":y},"color":color})
}
fn stops(a: [f64; 4], b: [f64; 4]) -> Value {
    json!([{"offset":0,"color":a},{"offset":1,"color":b}])
}
fn track(property: &str, values: &[(u64, f64)]) -> Value {
    json!({"property":property,"keyframes":values.iter().map(|(frame,value)|
        json!({"frame":frame,"value":value,"easing":{"type":"cubic_bezier","x1":0.4,"y1":0,"x2":0.6,"y2":1}})).collect::<Vec<_>>()})
}
fn orb(id: &str, x: f64, y: f64, r: f64, color: [f64; 4], drift: f64) -> Value {
    json!({"id":id,"content":{"type":"circle","radius":r},"color":color,
        "transform":{"x":x,"y":y},"animations":[track("x",&[(0,x),(120,x+drift),(239,x)])]})
}
fn authored_scene() -> Result<Scene, Box<dyn Error>> {
    let mut background = rect("background", 0., 0., 960., 540., 0., WHITE);
    background["gradient"] = json!({"type":"linear","start":[0,0],"end":[960,540],
        "stops":stops([0.025,0.07,0.12,1.],[0.09,0.14,0.18,1.])});
    let mut layers = vec![
        background,
        label("issue", "STUDIES IN LIGHT / 009", 44., 25., 13., 500., MINT),
        label("title", "Material intelligence", 41., 48., 42., 760., WHITE),
        label(
            "subtitle",
            "Liquid fields, refracted light and a little texture.",
            44.,
            107.,
            16.,
            800.,
            MUTED,
        ),
        orb(
            "mint-under-glass",
            146.,
            276.,
            98.,
            [0.07, 0.7, 0.54, 1.],
            135.,
        ),
        orb(
            "blue-under-glass",
            433.,
            342.,
            102.,
            [0.12, 0.26, 0.75, 1.],
            -80.,
        ),
        orb(
            "coral-under-glass",
            387.,
            205.,
            55.,
            [0.95, 0.35, 0.29, 1.],
            -90.,
        ),
    ];
    // These bars are lower siblings, so the glass samples real scene detail as the orbs move.
    for n in 0..11 {
        layers.push(rect(
            &format!("refraction-line-{n}"),
            60.,
            183. + n as f64 * 20.,
            478.,
            2.,
            0.,
            [0.42, 0.73, 0.79, 0.24],
        ));
    }
    let mut glass = rect("glass-card", 40., 152., 522., 290., 24., WHITE);
    glass["backdrop"] = json!({"sigma":7,"tint":[0.29,0.46,0.54,0.12],
        "refraction":{"amplitude_px":[5,3],"cell_size_px":60,"seed":11,"hold_frames":4,"edge":"clamp"}});
    layers.push(glass);
    layers.push(label(
        "glass-caption",
        "01 / LIQUID LIGHT",
        63.,
        168.,
        12.,
        450.,
        WHITE,
    ));
    let field = json!({"smoothness":27,"soft_edge":1.2,"blobs":[
        {"center":[204,303],"radius":60,"animations":[track("x",&[(0,204.),(100,276.),(150,276.),(239,204.)])]},
        {"center":[378,303],"radius":72,"animations":[track("x",&[(0,378.),(100,323.),(150,323.),(239,378.)]),track("y",&[(0,303.),(120,322.),(239,303.)])]}]});
    layers.push(json!({"id":"liquid-specimen","content":{"type":"liquid_field","field":field},"color":MINT,
        "gradient":{"type":"linear","start":[140,235],"end":[440,365],"stops":stops([0.65,1.,0.87,1.],[0.05,0.59,0.64,1.])},
        "effects":[{"type":"drop_shadow","offset":[0,9],"sigma":5,"color":[0,0.03,0.05,0.65]},
            {"type":"bloom","threshold":0.4,"knee":0.22,"sigma":7,"intensity":0.55}]}));
    layers.push(label(
        "liquid-note",
        "MERGE / HOLD / RELEASE",
        63.,
        405.,
        12.,
        450.,
        WHITE,
    ));

    layers.push(rect(
        "quantized-panel",
        598.,
        152.,
        322.,
        136.,
        18.,
        [0.045, 0.075, 0.11, 1.],
    ));
    layers.push(label(
        "quantized-caption",
        "02 / LIGHT IN STEPS",
        617.,
        165.,
        12.,
        285.,
        WHITE,
    ));
    let mut spectrum = rect("posterized-spectrum", 617., 201., 284., 47., 6., WHITE);
    spectrum["gradient"] = json!({"type":"linear","start":[0,0],"end":[284,0],"stops":stops([0.06,0.15,0.4,1.],[0.97,0.8,0.44,1.])});
    spectrum["effects"] =
        json!([{"type":"kernel","kernel":"posterize-linear-v1","parameters":[7]}]);
    layers.push(spectrum);
    layers.push(label(
        "steps-note",
        "7 levels / straight linear RGB",
        617.,
        260.,
        11.,
        285.,
        MUTED,
    ));

    layers.push(rect(
        "grain-panel",
        598.,
        306.,
        322.,
        136.,
        18.,
        [0.045, 0.075, 0.11, 1.],
    ));
    layers.push(label(
        "grain-caption",
        "03 / SIGNAL & TEXTURE",
        617.,
        320.,
        12.,
        285.,
        WHITE,
    ));
    let mut signal = rect("distorted-signal", 617., 357., 284., 45., 6., WHITE);
    signal["gradient"] = json!({"type":"linear","start":[0,0],"end":[284,0],"stops":stops([0.22,0.9,0.71,1.],[0.16,0.36,0.8,1.])});
    signal["effects"] = json!([{"type":"grain","amount":0.16,"seed":823,"hold_frames":6,"chromatic":false},
        {"type":"displacement","amplitude_px":[2,5],"cell_size_px":22,"seed":29,"hold_frames":3,"edge":"transparent"}]);
    layers.push(signal);
    layers.push(label(
        "texture-note",
        "Held noise / bounded refraction",
        617.,
        414.,
        11.,
        285.,
        MUTED,
    ));
    layers.push(rect(
        "footer-rule",
        44.,
        473.,
        872.,
        1.,
        0.,
        [0.24, 0.36, 0.42, 1.],
    ));
    layers.push(label(
        "footer-left",
        "RUST VIDEO ENGINE",
        44.,
        491.,
        12.,
        390.,
        WHITE,
    ));
    layers.push(label(
        "footer-right",
        "SDR / 60 FPS / ORDERED DITHER",
        610.,
        491.,
        12.,
        310.,
        MUTED,
    ));
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(
        &json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"Material / light study",
        "width":960,"height":540,"fps":{"numerator":60,"denominator":1},"duration_frames":FRAMES,"seed":903,
        "background":[0,0,0,1],"output":{"dither":{"type":"ordered_bayer8"}},
        "fonts":[{"id":"sans","family":"Noto Sans","path":"assets/fonts/NotoSans-Regular.ttf"}],"layers":layers}),
    )?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid effects study: {errors:?}"))?;
    Ok(scene)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    // Exclusive files protect an existing authored project if generation is repeated.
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
        .unwrap_or_else(|| "examples/effects-study".into());
    let scene = authored_scene()?;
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
        &directory.join("expectations.json"),
        &serde_json::to_vec_pretty(&json!({
            "schema_version":rve_scene::SCHEMA_VERSION,"size":[960,540],"fps":[60,1],"frames":FRAMES,"audio":false,
            "effects":["drop_shadow","bloom","grain","displacement","kernel","backdrop"],
            "liquid":{"blobs":2,"merge_hold_frames":[100,150],"soft_edge":1.2,"smoothness":27},
            "grain_hold_frames":6,"displacement_hold_frames":3,"glass_hold_frames":4,
            "kernel":{"id":"posterize-linear-v1","parameters":[7]},"dither":"ordered_bayer8",
            "authorship":"original geometry, layout, words and motion; no reference art/code copied",
            "font_sha256":"b85c38ecea8a7cfb39c24e395a4007474fa5a4fc864f6ee33309eb4948d232d5",
            "recommended_frames":[0,60,100,120,150,180,239],
            "scope":"Silent material study. SDR bloom, approximate four-sample smooth-circle coverage. No temporal motion blur, physical optics, human review, or real-time claim."
        }))?,
    )?;
    write_new(&directory.join("README.md"), README.as_bytes())?;
    let project = rve_project::Project::open(&directory.join("scene.json"))?;
    println!(
        "{}",
        json!({"scene":project.scene_path,"schema_version":rve_scene::SCHEMA_VERSION,"frames":FRAMES,"content_hash":project.content_hash})
    );
    Ok(())
}

const README: &str = r#"# Material / original light study

An independently authored 960×540,60FPS,240-frame silent scene demonstrates public scene-v9 effects. Two animated smooth-union circles merge, hold and separate above a glass region that blurs and refracts moving lower siblings. The liquid receives a shadow and SDR bloom. Two smaller panels show a trusted built-in posterize kernel and held deterministic grain followed by displacement. Ordered Bayer8 dithering applies once to the completed root output.

All shape, layout, text and motion choices are original. No reference assets or source code were copied. Noto Sans is the pinned, unmodified local font; its SIL OFL1.1 text is included beside it. `expectations.json` records authored parameters and useful sample frames. The normal engine interprets these controls; no renderer branch recognizes this fixture.

```sh
cargo run --locked -p rve-cli --example create_effects_project -- artifacts/effects-study-new
cargo build --release --locked -p rve-cli --features gpu
.target/release/rve preview examples/effects-study/scene.json --frame 120 --backend cpu --output artifacts/effects-cpu-120.png
.target/release/rve preview examples/effects-study/scene.json --frame 120 --backend gpu --output artifacts/effects-metal-120.png
.target/release/rve render examples/effects-study/scene.json --backend gpu --output artifacts/effects-study.mp4 --speed 10 --quantizer 120 --threads 2
```

These are reproduction commands, not export/decode/performance evidence. CPU/Metal comparison, independent movie decoding and human review are separate gates. The study claims neither physical optics nor HDR bloom. Liquid coverage averages four output samples of an analytic smooth-circle field. Temporal motion blur is a separate required feature. Everything generated by these commands stays on KIOXIA.
"#;
