//! Assemble a native 3D gallop from independently baked rider and horse clips.
mod field;
#[path = "../shared/noise.rs"]
mod noise;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, f64::consts::PI, fs, path::Path};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Point = [f64; 3];

#[derive(Deserialize)]
struct Bake {
    poses: Vec<Vec<Part>>,
    colors: Vec<[f64; 4]>,
}
#[derive(Deserialize)]
struct Part {
    material: usize,
    vertices: Vec<Vertex>,
    triangles: Vec<[usize; 3]>,
}
#[derive(Deserialize)]
struct Vertex {
    position: Point,
    normal: Point,
}

fn read(path: &str) -> Result<Bake> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let (scene, path, horizon) = match args.as_slice() {
        [action, source, out] if action == "sequel" => {
            let mut scene: Value =
                serde_json::from_slice(&fs::read(Path::new(source).join("scene.json"))?)?;
            sequel(&mut scene)?;
            (
                scene,
                out,
                include_str!("../../../../examples/horseback-3d/river.svg"),
            )
        }
        [horse, out, rider, options @ ..] if options.len() <= 3 => {
            let travel = options.first().map_or("0", String::as_str).parse::<f64>()?;
            let ground = options.get(1).map_or("backdrop", String::as_str);
            let foliage = options.get(2).map_or("basic", String::as_str);
            if !(0.0..=2.0).contains(&travel)
                || !matches!(
                    ground,
                    "backdrop" | "tiled" | "tiled-shadow" | "single-shadow"
                )
                || !matches!(foliage, "basic" | "dense")
            {
                return Err("invalid travel, ground mode or foliage".into());
            }
            (
                build(
                    read(horse)?,
                    read(rider)?,
                    travel,
                    ground,
                    foliage == "dense",
                )?,
                out,
                include_str!("../../../../examples/horseback-3d/horizon.svg"),
            )
        }
        _ => return Err(
            "usage: gallop HORSE OUTPUT RIDER [TRAVEL [GROUND [FOLIAGE]]] | sequel INPUT OUTPUT"
                .into(),
        ),
    };
    let bytes = serde_json::to_vec(&scene)?;
    rve_scene::parse_scene_bytes(&bytes)?
        .validate()
        .map_err(|errors| format!("{errors:?}"))?;
    let out = Path::new(path);
    fs::create_dir(out)?;
    fs::create_dir(out.join("assets"))?;
    fs::write(out.join("assets/horizon.svg"), horizon)?;
    fs::write(out.join("scene.json"), bytes)?;
    Ok(())
}
fn object(id: &str, mesh: &str, mat: &str, translation: Point, scale: f64) -> Value {
    json!({"id":id,"mesh":mesh,"material":mat,"transform":{"translation":translation,"rotation_xyzw":[0,0,0,1],"scale":[scale,scale,scale]},"animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false})
}
fn combine(parts: &[Part], colors: &[[f64; 4]]) -> Result<Value> {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for part in parts {
        let offset = vertices.len();
        let color = colors.get(part.material).ok_or("missing pose material")?;
        for v in &part.vertices {
            vertices.push(json!({"position":v.position,"normal":v.normal,"color":color}))
        }
        for tri in &part.triangles {
            if tri.iter().any(|&i| i >= part.vertices.len()) {
                return Err("out-of-range pose index".into());
            }
            triangles.push(tri.map(|i| i + offset));
        }
    }
    Ok(json!({"type":"indexed","vertices":vertices,"triangles":triangles}))
}
fn build(horse: Bake, rider: Bake, travel: f64, ground: &str, dense: bool) -> Result<Value> {
    let mut scene: Value = serde_json::from_str(include_str!(
        "../../../../examples/horseback-3d/layout.json"
    ))?;
    let world = &mut scene["layers"][1]["content"]["scene"];
    if !matches!(horse.poses.len(), 6 | 12 | 18) {
        return Err("expected six, twelve or eighteen gallop poses".into());
    }
    let colors = world["materials"].as_array().unwrap()[..8]
        .iter()
        .map(|m| serde_json::from_value(m["base_rgba"].clone()))
        .collect::<std::result::Result<Vec<[f64; 4]>, _>>()?;
    for (i, pose) in horse.poses.iter().enumerate() {
        let id = format!("pose-{i}");
        let mesh = combine(pose, &colors)?;
        world["meshes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"source":mesh}));
        world["objects"].as_array_mut().unwrap().push(object(
            &id,
            &id,
            "horse",
            [0., 0., -6.],
            0.38,
        ));
    }
    let rider = combine(
        rider.poses.first().ok_or("missing rider pose")?,
        &rider.colors,
    )?;
    world["meshes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"rider-mesh","source":rider}));
    world["objects"].as_array_mut().unwrap().push(object(
        "rider",
        "rider-mesh",
        "horse",
        [0., 1.05, -6.],
        0.31,
    ));
    field::populate(world, ground, dense)?;
    animate(world, -6., travel, false)?;
    Ok(scene)
}
fn track(axis: &str, values: impl Iterator<Item = (usize, f64)>, step: bool) -> Value {
    let kind = if step { "step" } else { "linear" };
    let keys = values
        .map(|(frame, value)| json!({"frame":frame,"value":value,"easing":{"type":kind}}))
        .collect::<Vec<_>>();
    json!({"axis":axis,"keyframes":keys})
}
fn anchors(world: &Value) -> Result<Vec<Point>> {
    let meshes = world["meshes"].as_array().ok_or("missing meshes")?;
    let mut anchors = Vec::new();
    let mut saddle = Vec::new();
    for i in 0..18 {
        let Some(mesh) = meshes.iter().find(|m| m["id"] == format!("pose-{i}")) else {
            break;
        };
        let vertices = mesh["source"]["vertices"]
            .as_array()
            .ok_or("missing vertices")?;
        if i == 0 {
            // A fixed set of back vertices follows the same surface through every pose.
            for (j, v) in vertices.iter().enumerate() {
                let [x, y, z]: Point = serde_json::from_value(v["position"].clone())?;
                if x.abs() < 0.3 && z.abs() < 0.3 && y > 3.3 {
                    saddle.push(j)
                }
            }
            if saddle.len() < 3 {
                return Err("missing saddle anchors".into());
            }
        }
        let mut point = [0.; 3];
        for (axis, value) in point.iter_mut().enumerate() {
            let mut coordinates = saddle
                .iter()
                .map(|&j| {
                    vertices
                        .get(j)
                        .and_then(|v| v["position"][axis].as_f64())
                        .ok_or("inconsistent pose topology")
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            coordinates.sort_by(f64::total_cmp);
            let n = coordinates.len();
            *value = (coordinates[(n - 1) / 2] + coordinates[n / 2]) * 0.5;
        }
        anchors.push(point);
    }
    if !matches!(anchors.len(), 6 | 12 | 18) {
        return Err("expected consecutive pose meshes".into());
    }
    Ok(anchors)
}
fn animate(world: &mut Value, z: f64, travel: f64, sequel: bool) -> Result<()> {
    let samples = anchors(world)?;
    let count = samples.len();
    let pose = |f: usize| ((f + if sequel { 300 } else { 0 }) * count / 18) % count;
    let depth = |f: usize| z - travel * f as f64 / 299.;
    let objects = world["objects"].as_array_mut().ok_or("missing objects")?;
    for i in 0..count {
        let obj = objects
            .iter_mut()
            .find(|obj| obj["id"] == format!("pose-{i}"))
            .ok_or("missing pose object")?;
        let show = (0..300)
            .filter(|&f| f == 0 || (pose(f) == i) != (pose(f - 1) == i))
            .map(|f| (f, if pose(f) == i { 0. } else { 200. }));
        obj["transform"]["translation"][2] = json!(z);
        obj["animations"]["translation"] = json!([
            track("x", show, true),
            track("z", [(0, z), (299, depth(299))].into_iter(), false)
        ]);
    }
    let rider = objects
        .iter_mut()
        .find(|obj| obj["id"] == "rider")
        .ok_or("missing rider")?;
    rider["transform"]["translation"][2] = json!(z);
    rider["animations"]["translation"] = Value::Array(
        ["x", "y", "z"]
            .iter()
            .enumerate()
            .map(|(j, axis)| {
                let positions = (0..300)
                    .filter(|&f| j == 2 || f == 0 || f == 299 || pose(f) != pose(f - 1))
                    .map(|f| {
                        let origin = [0., 1.05, depth(f)][j];
                        (f, origin + (samples[pose(f)][j] - samples[0][j]) * 0.38)
                    });
                track(axis, positions, j != 2)
            })
            .collect(),
    );
    // Constant-radius orbit with a fixed downward pitch. Match the prior cut exactly.
    let pitch = -(1.45_f64 / 5.8).atan() / 2.;
    let (sp, cp) = pitch.sin_cos();
    let mut positions = Vec::new();
    let mut rotations = Vec::new();
    for i in 0..=12 {
        let f = (299. * f64::from(i) / 12.).round_ties_even() as usize;
        let angle = if sequel { 2. * PI } else { PI / 2. } + 1.5 * PI * f64::from(i) / 12.;
        let (s, c) = (angle / 2.).sin_cos();
        let mut eye = [5.8 * angle.sin(), 2.65, depth(f) + 5.8 * angle.cos()];
        let mut q = [sp * c, cp * s, -sp * s, cp * c];
        if sequel && i == 0 {
            let camera = &world["camera"]["animations"];
            for (axis, v) in ["x", "y", "z"].into_iter().zip(&mut eye) {
                *v = last_axis(&camera["translation"], axis)?;
            }
            q = serde_json::from_value(
                camera["rotation"]
                    .as_array()
                    .and_then(|k| k.last())
                    .ok_or("missing camera keys")?["value_xyzw"]
                    .clone(),
            )?;
        }
        positions.push((f, eye));
        rotations.push(json!({"frame":f,"value_xyzw":q,"easing":{"type":"linear"}}));
    }
    let translation = ["x", "y", "z"]
        .iter()
        .enumerate()
        .map(|(j, axis)| track(axis, positions.iter().map(|(f, p)| (*f, p[j])), false))
        .collect::<Vec<_>>();
    world["camera"] = json!({"pose":{"translation":positions[0].1,"rotation_xyzw":rotations[0]["value_xyzw"]},"animations":{"translation":translation,"rotation":rotations},"projection":{"type":"perspective","vertical_fov_degrees":48},"near":0.1,"far":100});
    Ok(())
}
fn last_axis(tracks: &Value, axis: &str) -> Result<f64> {
    tracks
        .as_array()
        .and_then(|t| t.iter().find(|track| track["axis"] == axis))
        .and_then(|t| t["keyframes"].as_array())
        .and_then(|v| v.last())
        .and_then(|k| k["value"].as_f64())
        .ok_or_else(|| format!("missing {axis} key").into())
}
fn sequel(scene: &mut Value) -> Result<()> {
    if scene["duration_frames"] != 300
        || scene["fps"] != json!({"numerator":30,"denominator":1})
        || scene["layers"][1]["id"] != "world"
        || scene["assets"] != json!([{"id":"horizon","path":"assets/horizon.svg","kind":"svg"}])
        || !scene["layers"][1]["content"]["scene"]["lights"][0].is_object()
        || scene.get("audio").is_some()
    {
        return Err("expected the silent 300-frame gallop scene".into());
    }
    let world = &mut scene["layers"][1]["content"]["scene"];
    let first = world["objects"]
        .as_array()
        .and_then(|o| o.iter().find(|v| v["id"] == "pose-0"))
        .ok_or("missing first pose")?;
    let z = last_axis(&first["animations"]["translation"], "z")?;
    animate(world, z, 1.5, true)?;
    field::river(world)?;
    scene["name"] = json!("Highland river - second shot");
    Ok(())
}
