//! Construct editable projects from small layout declarations and procedural geometry.
use serde_json::{Value, json};
use std::{
    env,
    f64::consts::{PI, TAU},
    fs,
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [recipe, output] = args.as_slice() else {
        return Err(
            "usage: studies <bloom|orbit|textured|corrected|observatory> <new-directory>".into(),
        );
    };
    let scene = generate(recipe)?;
    let bytes = serde_json::to_vec_pretty(&scene)?;
    rve_scene::parse_scene_bytes(&bytes)?
        .validate()
        .map_err(|errors| format!("{errors:?}"))?;
    let output = Path::new(output);
    fs::create_dir(output)?;
    let assets = output.join("assets");
    fs::create_dir(&assets)?;
    for file in ["NotoSans-Regular.ttf", "OFL.txt"] {
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/kinetic-bloom/assets")
                .join(file),
            assets.join(file),
        )?;
    }
    if matches!(recipe.as_str(), "textured" | "corrected") {
        texture()?.save_png(assets.join("petal-inlay.png"))?;
    }
    fs::write(output.join("scene.json"), bytes)?;
    Ok(())
}

fn generate(recipe: &str) -> Result<Value> {
    if recipe == "observatory" {
        let mut scene: Value = serde_json::from_str(include_str!(
            "../../../../examples/observatory-study/layout.json"
        ))?;
        let mesh = &mut scene["layers"][0]["content"]["scene"]["meshes"][2]["source"];
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();
        for i in 0..128 {
            let start = i * 4;
            for (radius, step) in [(1.53, i), (1.58, i), (1.58, i + 1), (1.53, i + 1)] {
                let (sin, cos) = (TAU * f64::from(step) / 128.).sin_cos();
                vertices.push(json!({"position":[radius*cos,radius*sin,0],"normal":[0,0,1],"color":[1,1,1,1]}));
            }
            triangles.extend([[start, start + 1, start + 2], [start, start + 2, start + 3]]);
        }
        mesh["vertices"] = json!(vertices);
        mesh["triangles"] = json!(triangles);
        return Ok(scene);
    }
    let mut scene: Value = serde_json::from_str(include_str!(
        "../../../../examples/kinetic-bloom/layout.json"
    ))?;
    let world = &mut scene["layers"][0]["content"]["scene"];
    petals(&mut world["meshes"][0]["source"], recipe == "corrected")?;
    match recipe {
        "bloom" => {}
        "orbit" => {
            orbit(world);
            scene["name"] = json!("Kinetic Bloom — orbit study");
        }
        "textured" | "corrected" => {
            world["width"] = json!(1920);
            world["height"] = json!(1080);
            scene["width"] = json!(1920);
            scene["height"] = json!(1080);
            scene["name"] = json!(if recipe == "corrected" {
                "Kinetic Bloom — separated petal geometry study"
            } else {
                "Kinetic Bloom — porcelain vein study"
            });
            scene["assets"] =
                json!([{"id":"petal-inlay","kind":"png","path":"assets/petal-inlay.png"}]);
            let uv: Vec<_> = (0..1080)
                .map(|i| [f64::from(i % 9) / 8., f64::from(i % 135 / 9) / 14.])
                .collect();
            let content = &mut scene["layers"][0]["content"];
            content["type"] = json!("scene3d_textured");
            content["textures"] = json!({"mesh_uvs":[{"mesh":"bloom","uv":uv}],"materials":[{"material":"petal","asset":"petal-inlay"}]});
            for layer in scene["layers"]
                .as_array_mut()
                .ok_or("missing layers")?
                .iter_mut()
                .skip(1)
            {
                for (section, key) in [
                    ("transform", "x"),
                    ("transform", "y"),
                    ("content", "size"),
                    ("content", "max_width"),
                ] {
                    let number = &mut layer[section][key];
                    *number = json!(number.as_u64().ok_or("invalid layout dimension")? * 3);
                }
            }
        }
        _ => return Err("unknown recipe".into()),
    }
    Ok(scene)
}

fn orbit(world: &mut Value) {
    let mut x = Vec::new();
    let mut z = Vec::new();
    let mut rotation = Vec::new();
    for frame in (0..300).step_by(10).chain([299]) {
        let t = f64::from(frame) / 299.;
        let angle = (-55. + 225. * t * t * (3. - 2. * t)).to_radians();
        let (sin, cos) = angle.sin_cos();
        let key = |v: f64| json!({"frame":frame,"value":v,"easing":{"type":"linear"}});
        x.push(key(1.12 - 1.1 * cos + 6.2 * sin));
        z.push(key(-6.6 + 1.1 * sin + 6.2 * cos));
        rotation.push(json!({"frame":frame,"value_xyzw":[0,(angle/2.).sin(),0,(angle/2.).cos()],"easing":{"type":"linear"}}));
    }
    world["camera"]["pose"] = json!({"translation":[x[0]["value"],0.1,z[0]["value"]],"rotation_xyzw":rotation[0]["value_xyzw"]});
    world["camera"]["animations"] = json!({"translation":[{"axis":"x","keyframes":x},{"axis":"z","keyframes":z}],"rotation":rotation});
    let angle = 75_f64.to_radians();
    world["lights"].as_array_mut().unwrap().push(json!({"id":"rear-fill","rotation_xyzw":[0,angle.sin(),0,angle.cos()],"rotation_keys":[],"linear_rgb":[0.65,0.72,1],"intensity":0.65,"intensity_keys":[],"shadow":{"type":"none"}}));
}

type Point = [f64; 3];
fn cross(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3])
}
fn delta(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn position(t: f64, u: f64, angle: f64, corrected: bool) -> Point {
    let radial = 0.20 + 1.42 * t;
    let wave = (PI * t).sin();
    let (width, camber) = if corrected {
        // Keep every petal inside its sector and remove the raised terminal lip.
        let raw = 0.004 + 0.34 * wave;
        (
            raw / (1. + (raw / (0.32 * radial)).powi(8)).powf(0.125),
            wave * wave,
        )
    } else {
        (0.025 + 0.32 * wave.powf(0.72), 1.)
    };
    let along = radial + 0.055 * (1. - u * u) * wave;
    let (sin, cos) = angle.sin_cos();
    [
        along * cos - u * width * sin,
        along * sin + u * width * cos,
        0.12 * wave + 0.28 * t * t + 0.08 * u * u * camber,
    ]
}
fn petals(mesh: &mut Value, corrected: bool) -> Result<()> {
    let mut points = Vec::new();
    let mut colors = Vec::new();
    let mut normals = Vec::new();
    let mut influences = Vec::new();
    let mut triangles = Vec::new();
    for petal in 0..8 {
        let angle = TAU * f64::from(petal) / 8. + PI / 8.;
        let point = |t, u| position(t, u, angle, corrected);
        for row in 0..15 {
            let t = f64::from(row) / 14.;
            for column in 0..9 {
                let u = f64::from(column) / 4. - 1.;
                let i = points.len();
                if row < 14 && column < 8 {
                    triangles.extend([[i, i + 9, i + 10], [i, i + 10, i + 1]]);
                }
                points.push(point(t, u));
                let e = 0.0001;
                normals.push(if corrected {
                    [0.; 3]
                } else {
                    cross(
                        delta(point((t + e).min(1.), u), point((t - e).max(0.), u)),
                        delta(point(t, u + e), point(t, u - e)),
                    )
                });
                let shade = 0.9 + 0.1 * (1. - u * u);
                colors.push([
                    (0.95 - 0.09 * t) * shade,
                    (0.51 + 0.23 * t) * shade,
                    (0.38 + 0.2 * t) * shade,
                    1.,
                ]);
                let strength = ((t - 0.04) / 0.76).clamp(0., 1.);
                let weight = strength * strength * (3. - 2. * strength);
                influences.push(json!({"joints":[0,petal+1,0,0],"weights":[1.-weight,weight,0,0]}));
            }
        }
    }
    if corrected {
        // Unnormalized face normals weight the contribution by triangle area.
        for &[a, b, c] in &triangles {
            let n = cross(delta(points[b], points[a]), delta(points[c], points[a]));
            for i in [a, b, c] {
                for (v, component) in normals[i].iter_mut().zip(n) {
                    *v += component;
                }
            }
        }
    }
    let mut vertices = Vec::new();
    for ((position, n), color) in points.into_iter().zip(normals).zip(colors) {
        let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
        if length <= 1e-12 {
            return Err("degenerate petal normal".into());
        }
        vertices.push(json!({"position":position,"normal":n.map(|v|v/length),"color":color}));
    }
    mesh["vertices"] = json!(vertices);
    mesh["triangles"] = json!(triangles);
    mesh["skin"]["influences"] = json!(influences);
    Ok(())
}

fn texture() -> Result<tiny_skia::Pixmap> {
    let mut image = tiny_skia::Pixmap::new(512, 512).ok_or("texture allocation failed")?;
    for (index, pixel) in image.data_mut().chunks_exact_mut(4).enumerate() {
        let u = (index % 512) as f64 / 511.;
        let t = (index / 512) as f64 / 511.;
        let side = (2. * u - 1.).abs();
        let midrib = (-((u - 0.5) / 0.016).powi(2)).exp();
        let veins = (1..8)
            .map(|i| {
                let center = 0.09 + f64::from(i) * 0.10 + 0.17 * side.powf(0.75);
                (-((t - center) / 0.016).powi(2)).exp()
            })
            .fold(0_f64, f64::max)
            * (1. - side.powi(6))
            * (1. - (-side * 9.).exp());
        let inlay = (midrib * 0.95).max(veins * 0.65);
        let glaze = 1. - 0.055 * side.powi(3) + 0.025 * (t * PI).cos() * (1. - side);
        for (channel, (base, gold)) in
            pixel
                .iter_mut()
                .zip([(249., 212.), (246., 183.), (235., 126.)])
        {
            *channel = (base * glaze * (1. - inlay) + gold * inlay).round_ties_even() as u8;
        }
        pixel[3] = 255;
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    // JSON formatting and floating point evaluation order can differ across toolchains.
    fn assert_matches(actual: &Value, expected: &Value) {
        match (actual, expected) {
            (Value::Array(a), Value::Array(b)) => {
                assert_eq!(a.len(), b.len());
                for (left, right) in a.iter().zip(b) {
                    assert_matches(left, right);
                }
            }
            (Value::Object(a), Value::Object(b)) => {
                assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
                for (name, value) in a {
                    assert_matches(value, &b[name]);
                }
            }
            (Value::Number(a), Value::Number(b)) => assert!(
                (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-10,
                "{a} != {b}"
            ),
            _ => assert_eq!(actual, expected),
        }
    }

    #[test]
    fn generated_studies_match_editable_reference_scenes() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        for (recipe, folder) in [
            ("bloom", "kinetic-bloom"),
            ("orbit", "kinetic-bloom-orbit"),
            ("textured", "kinetic-bloom-textured"),
            ("corrected", "kinetic-bloom-textured-corrected"),
            ("observatory", "observatory-study"),
        ] {
            let reference = fs::read(root.join(folder).join("scene.json"))?;
            assert_matches(&generate(recipe)?, &serde_json::from_slice(&reference)?);
        }
        let expected = tiny_skia::Pixmap::load_png(
            root.join("kinetic-bloom-textured/assets/petal-inlay.png"),
        )?;
        assert_eq!(texture()?.data(), expected.data());
        Ok(())
    }
}
