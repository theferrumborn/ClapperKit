//! Generate the three release studies from a shared clock and editable SVG plates.
mod orbital;
mod readable;
use serde_json::{Value, json};
use std::{env, fs, path::Path};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [action, input, output, size, gain] if action == "readable" => readable::edit(
            Path::new(input),
            Path::new(output),
            size.parse()?,
            gain.parse()?,
        ),
        [action, input] if action == "measure" => readable::measure(Path::new(input)),
        [config, out] => build(Path::new(config), Path::new(out)),
        _ => Err(
            "usage: showcase CONFIG OUTPUT | readable INPUT OUTPUT SIZE GAIN | measure ROOT".into(),
        ),
    }
}
fn build(config: &Path, output: &Path) -> Result<()> {
    let cfg: Value = serde_json::from_slice(&fs::read(config)?)?;
    let fps = cfg["fps"]
        .as_u64()
        .filter(|n| (1..=60).contains(n))
        .ok_or("fps must be in 1..60")?;
    let frames = fps
        * cfg["duration_seconds"]
            .as_u64()
            .filter(|n| (1..=300).contains(n))
            .ok_or("duration must be in 1..300 seconds")?;
    if frames < 120 {
        return Err("at least 120 frames required".into());
    }
    for (field, max) in [
        ("motion_title", 18),
        ("motion_subtitle", 64),
        ("cinema_title", 16),
        ("cinema_subtitle", 55),
        ("hud_title", 28),
        ("hud_subtitle", 42),
    ] {
        let text = cfg[field]
            .as_str()
            .ok_or_else(|| format!("missing {field}"))?;
        if text.trim().is_empty() || text.contains(['\n', '\r']) || text.chars().count() > max {
            return Err(format!("invalid {field}").into());
        }
    }
    if cfg
        .get("orbital_satellites")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err("invalid orbital_satellites".into());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::create_dir(output)?;
    for (name, title, mut layers) in [
        (
            "motion",
            "Make Space — editorial motion",
            motion(&cfg, frames),
        ),
        (
            "cinema",
            "The Orbital — original 3D study",
            cinema(&cfg, frames)?,
        ),
        ("hud", "Navigation Array — fictional FUI", hud(&cfg, frames)),
    ] {
        layers.insert(
            0,
            layer(
                "plate",
                json!({"type":"svg","asset":"plate","width":1920,"height":1080}),
                [0, 0],
                [1.; 4],
                vec![],
            ),
        );
        let scene = json!({"schema_version":35,"name":title,"width":1920,"height":1080,"fps":{"numerator":fps,"denominator":1},"duration_frames":frames,"seed":20261102,"background":[0.004,0.008,0.02,1],"fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}],"assets":[{"id":"plate","kind":"svg","path":"assets/plate.svg"}],"layers":layers});
        let bytes = checked(&scene)?;
        let dir = output.join(name);
        fs::create_dir_all(dir.join("assets/fonts"))?;
        for file in ["NotoSans-Regular.ttf", "OFL.txt"] {
            fs::copy(
                root.join("assets/fonts").join(file),
                dir.join("assets/fonts").join(file),
            )?;
        }
        fs::copy(
            root.join("examples/showcase-release")
                .join(format!("{name}.svg")),
            dir.join("assets/plate.svg"),
        )?;
        fs::write(dir.join("scene.json"), bytes)?;
    }
    Ok(())
}
fn checked(scene: &Value) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(scene)?;
    rve_scene::parse_scene_bytes(&bytes)?
        .validate()
        .map_err(|errors| format!("{errors:?}"))?;
    Ok(bytes)
}
fn layer(
    id: &str,
    content: Value,
    [x, y]: [i32; 2],
    color: [f64; 4],
    animations: Vec<Value>,
) -> Value {
    json!({"id":id,"content":content,"transform":{"x":x,"y":y},"color":color,"animations":animations,"start_frame":0})
}
fn track(property: &str, keys: impl IntoIterator<Item = (u64, f64)>) -> Value {
    let keys=keys.into_iter().map(|(frame,value)|json!({"frame":frame,"value":value,"easing":{"type":"cubic_bezier","x1":0.22,"y1":0,"x2":0.2,"y2":1}})).collect::<Vec<_>>();
    json!({"property":property,"keyframes":keys})
}
fn label(
    id: &str,
    value: &str,
    [x, y, size, width]: [i32; 4],
    color: [f64; 4],
    delay: u64,
    n: u64,
) -> Value {
    layer(
        id,
        json!({"type":"text","font":"sans","size":size,"text":value,"max_width":width}),
        [x, y],
        color,
        vec![track(
            "opacity",
            [(delay, 0.), (delay + 24, 1.), (n - 1, 1.)],
        )],
    )
}
fn rect(id: &str, [x, y, w, h]: [i32; 4], color: [f64; 4], animation: Value) -> Value {
    layer(
        id,
        json!({"type":"rect","width":w,"height":h,"radius":0}),
        [x, y],
        color,
        vec![animation],
    )
}
fn motion(cfg: &Value, n: u64) -> Vec<Value> {
    let mut layers = vec![
        label(
            "eyebrow",
            "STUDIO / 01     —     DESIGN IN MOTION",
            [112, 122, 25, 950],
            [0.48, 0.8, 0.85, 1.],
            4,
            n,
        ),
        label(
            "index",
            "01 / 03",
            [1650, 951, 25, 250],
            [0.7, 0.82, 0.8, 1.],
            20,
            n,
        ),
    ];
    for (i, (start, end, title, second, subtitle)) in [
        (
            0,
            n / 3,
            cfg["motion_title"].as_str().unwrap(),
            "FOR IDEAS.",
            cfg["motion_subtitle"].as_str().unwrap(),
        ),
        (
            n / 3,
            2 * n / 3,
            "LIGHT INTO",
            "FORM.",
            "A considered balance of contrast and calm.",
        ),
        (
            2 * n / 3,
            n - 1,
            "STORIES",
            "THAT MOVE.",
            "Precision in every detail. Space for possibility.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut frames = vec![0, start, start + 18, end - 18, end, n - 1];
        frames.sort_unstable();
        frames.dedup();
        for (id, value, bounds, color) in [
            (
                "title",
                title,
                [106, 265, 116, 1120],
                [0.95, 0.96, 0.92, 1.],
            ),
            (
                "second",
                second,
                [106, 402, 116, 1120],
                [0.95, 0.96, 0.92, 1.],
            ),
            (
                "subtitle",
                subtitle,
                [112, 588, 35, 920],
                [0.68, 0.79, 0.81, 1.],
            ),
        ] {
            let mut text = label(&format!("{id}-{i}"), value, bounds, color, 0, n);
            text["animations"][0] = track(
                "opacity",
                frames.iter().map(|&f| {
                    (
                        f,
                        if f >= start + 18 && f <= end - 18 {
                            1.
                        } else {
                            0.
                        },
                    )
                }),
            );
            layers.push(text);
        }
    }
    layers.push(label(
        "note",
        "A STUDY IN LIGHT, FORM AND RHYTHM",
        [112, 673, 20, 920],
        [0.42, 0.65, 0.68, 1.],
        40,
        n,
    ));
    layers.push(rect(
        "progress",
        [112, 894, 450, 5],
        [0.35, 0.87, 0.88, 1.],
        track("scale_x", [(0, 0.01), (n - 1, 1.)]),
    ));
    for i in 0..3 {
        let y = 350 + i * 115;
        layers.push(layer(
            &format!("satellite-{i}"),
            json!({"type":"circle","radius":5+i*2}),
            [1290 + i * 145, y],
            [0.5, 0.9, 0.88, 0.8],
            vec![track(
                "y",
                [(0, y as f64), (n / 2, (y + 40) as f64), (n - 1, y as f64)],
            )],
        ));
    }
    layers
}
fn hud(cfg: &Value, n: u64) -> Vec<Value> {
    let cyan = [0.4, 0.92, 0.91, 1.];
    let white = [0.85, 0.94, 0.92, 1.];
    let muted = [0.3, 0.57, 0.61, 1.];
    let mut out = vec![
        label(
            "head",
            cfg["hud_title"].as_str().unwrap(),
            [64, 54, 42, 1300],
            white,
            0,
            n,
        ),
        label(
            "eyebrow",
            cfg["hud_subtitle"].as_str().unwrap(),
            [66, 112, 19, 1100],
            cyan,
            0,
            n,
        ),
        label(
            "top-right",
            "SYSTEM ONLINE    /    07 : 42 : 18",
            [1480, 85, 20, 370],
            cyan,
            0,
            n,
        ),
    ];
    for (id, t, x, y) in [
        ("l1", "NAV / TRAJECTORY", 85, 195),
        ("l2", "SENSOR / SPECTRUM", 85, 558),
        ("r1", "SIGNAL / TELEMETRY", 1482, 195),
        ("r2", "SYSTEM / HEALTH", 1482, 558),
    ] {
        out.push(label(id, t, [x, y, 19, 350], cyan, 6, n))
    }
    for (id, t, x, y) in [
        ("a", "VECTOR  048.22°", 85, 263),
        ("b", "DELTA V  2.84 KM/S", 85, 293),
        ("c", "FREQUENCY  8.42 GHz", 85, 631),
        ("d", "TRACK CONFIDENCE", 1482, 263),
        ("e", "98.74 %", 1482, 302),
        ("f", "THERMAL  /  STABLE", 1482, 631),
        ("g", "POWER BUS   82.4 %", 1482, 665),
        ("h", "RANGE    3.84 × 10⁵ KM", 750, 927),
    ] {
        out.push(label(
            id,
            t,
            [
                x,
                y,
                if id == "e" { 40 } else { 22 },
                if id == "h" { 550 } else { 350 },
            ],
            white,
            16,
            n,
        ))
    }
    for (id, t, x, y) in [
        ("l3", "AZ  048.22    EL  16.41", 85, 467),
        ("l4", "SNR  48.6 DB   /   CH  04", 85, 852),
        ("r3", "UPLINK  42.8 MB/S   /   RX  99.2", 1482, 482),
        ("r4", "TEMP  18.4° C   /   LOAD  42%", 1482, 852),
        ("c1", "ATTITUDE /  VECTOR 01", 715, 270),
        ("c2", "ORBITAL SOLUTION  /  NOMINAL", 1010, 813),
    ] {
        out.push(label(id, t, [x, y, 15, 360], muted, 22, n))
    }
    out.push(label(
        "footer",
        "FICTIONAL DATA  •  NAVIGATION SYSTEMS  /  REV 04",
        [64, 992, 16, 1150],
        muted,
        0,
        n,
    ));
    out.push(label("index", "03 / 03", [1735, 992, 20, 130], muted, 0, n));
    out.push(rect(
        "scan",
        [638, 552, 644, 2],
        [0.25, 0.9, 0.8, 0.55],
        track("rotation_degrees", [(0, -9.), (n / 2, 8.), (n - 1, -9.)]),
    ));
    out.push(rect(
        "activity",
        [1482, 457, 300, 6],
        [0.22, 0.9, 0.83, 1.],
        track("scale_x", [(0, 0.12), (n / 2, 0.93), (n - 1, 0.72)]),
    ));
    for i in 0..10 {
        let start = 0.35 + f64::from(i % 4) * 0.12;
        out.push(rect(
            &format!("live-meter-{i}"),
            [92 + i * 27, 774, 18, 48],
            [0.25, 0.83, 0.78, 0.75],
            track(
                "scale_y",
                [
                    (0, start),
                    (n / 3, 0.9 - f64::from(i % 3) * 0.14),
                    (2 * n / 3, 0.4 + f64::from(i % 5) * 0.1),
                    (n - 1, start),
                ],
            ),
        ))
    }
    out
}
fn cinema(cfg: &Value, n: u64) -> Result<Vec<Value>> {
    let stage = orbital::world(n, cfg["orbital_satellites"] == true)?;
    Ok(vec![
        layer(
            "orbital-3d",
            json!({"type":"scene3d","scene":stage}),
            [800, 100],
            [1.; 4],
            vec![],
        ),
        label(
            "eyebrow",
            "OBJECT STUDY   /   02",
            [100, 132, 24, 700],
            [0.46, 0.72, 0.74, 1.],
            0,
            n,
        ),
        label(
            "title",
            cfg["cinema_title"].as_str().unwrap(),
            [94, 266, 96, 760],
            [0.94, 0.95, 0.91, 1.],
            12,
            n,
        ),
        label(
            "subtitle",
            cfg["cinema_subtitle"].as_str().unwrap(),
            [100, 410, 31, 720],
            [0.65, 0.75, 0.73, 1.],
            25,
            n,
        ),
        label(
            "detail",
            "TITANIUM  /  COPPER  /  LIGHT",
            [100, 550, 21, 700],
            [0.48, 0.71, 0.70, 1.],
            35,
            n,
        ),
        label(
            "foot",
            "FORM 02     •     MATERIAL EXPLORATION",
            [100, 927, 19, 900],
            [0.54, 0.68, 0.66, 1.],
            0,
            n,
        ),
        label(
            "index",
            "02 / 03",
            [1690, 927, 22, 150],
            [0.65, 0.78, 0.75, 1.],
            0,
            n,
        ),
    ])
}
