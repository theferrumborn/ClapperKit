use super::*;
use std::f64::consts::TAU;

fn torus(major: f64, minor: f64) -> Value {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for i in 0..72 {
        let (su, cu) = (TAU * f64::from(i) / 72.).sin_cos();
        for j in 0..16 {
            let (sv, cv) = (TAU * f64::from(j) / 16.).sin_cos();
            vertices.push(json!({"position":[(major+minor*cv)*cu,(major+minor*cv)*su,minor*sv],"normal":[cv*cu,cv*su,sv],"color":[1,1,1,1]}));
            let a = i * 16 + j;
            let b = ((i + 1) % 72) * 16 + j;
            let c = ((i + 1) % 72) * 16 + (j + 1) % 16;
            let d = i * 16 + (j + 1) % 16;
            triangles.extend([[a, b, c], [a, c, d]]);
        }
    }
    json!({"type":"indexed","vertices":vertices,"triangles":triangles})
}

fn fins() -> Value {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for i in 0..24 {
        let (s, c) = (TAU * f64::from(i) / 24.).sin_cos();
        // Keep faces separate for hard normals at machined edges.
        for (corners, normal) in [
            ([0, 1, 3, 2], [0., 0., -1.]),
            ([4, 6, 7, 5], [0., 0., 1.]),
            ([0, 2, 6, 4], [-c, -s, 0.]),
            ([1, 5, 7, 3], [c, s, 0.]),
            ([0, 4, 5, 1], [s, -c, 0.]),
            ([2, 3, 7, 6], [-s, c, 0.]),
        ] {
            let k = vertices.len();
            for corner in corners {
                let r = if corner & 1 == 0 { 0.76 } else { 1.04 };
                let tangent = if corner & 2 == 0 { -0.025 } else { 0.025 };
                let z = if corner & 4 == 0 { -0.055 } else { 0.055 };
                vertices.push(json!({"position":[r*c-tangent*s,r*s+tangent*c,z],"normal":normal,"color":[1,1,1,1]}));
            }
            triangles.extend([[k, k + 1, k + 2], [k, k + 2, k + 3]]);
        }
    }
    json!({"type":"indexed","vertices":vertices,"triangles":triangles})
}
fn quat(axis: usize, angle: f64) -> [f64; 4] {
    let mut q = [0.; 4];
    (q[axis], q[3]) = (angle / 2.).sin_cos();
    q
}
pub(super) fn world(n: u64, satellites: bool) -> Result<Value> {
    let template: Value = serde_json::from_str(include_str!(
        "../../../../examples/native3d-orbit/scene-1080.json"
    ))?;
    let mut world = template["layers"][0]["content"]["scene"].clone();
    world["width"] = json!(1120);
    world["height"] = json!(880);
    world["clear_rgba"] = json!([0, 0, 0, 0]);
    world["samples"] = json!("fixed4");
    world["ambient_rgb"] = json!([0.26, 0.29, 0.31]);
    world["meshes"] = json!([{"id":"outer","source":torus(1.05,0.085)},{"id":"inner","source":torus(0.72,0.052)},{"id":"fine","source":torus(1.24,0.018)},{"id":"fins","source":fins()},{"id":"core","source":{"type":"uv_sphere","radius":0.39,"longitudes":48,"latitudes":24}}]);
    let material = |id: &str, color: [f64; 3], spec: [f64; 3], shine: i32| json!({"id":id,"base_rgba":[color[0],color[1],color[2],1],"alpha":{"type":"opaque"},"diffuse":0.85,"specular_rgb":spec,"shininess":shine,"cull":"none"});
    world["materials"] = json!([
        material("titanium", [0.35, 0.57, 0.61], [0.8, 0.9, 0.9], 70),
        material("copper", [0.88, 0.38, 0.16], [0.9, 0.62, 0.36], 48),
        material("coremat", [0.08, 0.32, 0.38], [0.9, 0.95, 1.], 90)
    ]);
    let mid = n / 2;
    let object = |id: &str, mesh: &str, mat: &str, axis, angle| {
        let rotation=[(0,angle),(mid,angle+1.5),(n-1,angle+3.)].map(|(frame,a)|json!({"frame":frame,"value_xyzw":quat(axis,a),"easing":{"type":"linear"}}));
        json!({"id":id,"mesh":mesh,"material":mat,"transform":{"translation":[0,0,-4.2],"rotation_xyzw":quat(axis,angle),"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":rotation},"casts_shadow":false,"receives_shadow":false})
    };
    let mut objects = vec![
        object("outer", "outer", "titanium", 1, 0.55),
        object("inner", "inner", "copper", 0, 0.85),
        object("fine", "fine", "copper", 1, 0.55),
        object("fins", "fins", "copper", 1, 0.55),
        object("core", "core", "coremat", 1, 0.),
    ];
    for i in 0..6 {
        let (sin, cos) = (TAU * f64::from(i) / 6.).sin_cos();
        let mut jewel = object(&format!("jewel-{i}"), "core", "titanium", 1, 0.2);
        jewel["transform"]["translation"] = json!([0.63 * cos, 0.63 * sin, -4.2]);
        jewel["transform"]["scale"] = json!([0.13, 0.13, 0.13]);
        if satellites {
            let poses = (0..=24)
                .map(|step| {
                    let f = ((n - 1) as f64 * f64::from(step) / 24.).round_ties_even() as u64;
                    let fraction = if f <= mid {
                        f as f64 / mid as f64
                    } else {
                        1. + (f - mid) as f64 / (n - 1 - mid) as f64
                    };
                    let (s, c) = (0.55 + 1.5 * fraction).sin_cos();
                    (f, [0.94 * cos * c, 0.94 * sin, -4.2 - 0.94 * cos * s])
                })
                .collect::<Vec<_>>();
            jewel["transform"]["translation"] = json!(poses[0].1);
            jewel["animations"]["translation"] = Value::Array(
                ["x", "y", "z"]
                    .iter()
                    .enumerate()
                    .map(|(j, axis)| {
                        let keys = poses
                            .iter()
                            .map(
                                |(f, p)| json!({"frame":f,"value":p[j],"easing":{"type":"linear"}}),
                            )
                            .collect::<Vec<_>>();
                        json!({"axis":axis,"keyframes":keys})
                    })
                    .collect(),
            );
        }
        objects.push(jewel);
    }
    world["objects"] = Value::Array(objects);
    world["camera"]["animations"]["translation"] = json!([{"axis":"x","keyframes":[{"frame":0,"value":-0.12},{"frame":mid,"value":0.12},{"frame":n-1,"value":-0.12}]}]);
    world["lights"][0]["linear_rgb"] = json!([0.75, 0.9, 1]);
    world["lights"][0]["intensity"] = json!(1.2);
    let mut rim = world["lights"][0].clone();
    rim["id"] = json!("rim");
    rim["rotation_xyzw"] = json!(quat(1, -1.1));
    rim["linear_rgb"] = json!([1, 0.48, 0.22]);
    rim["intensity"] = json!(0.45);
    world["lights"].as_array_mut().unwrap().push(rim);
    Ok(world)
}
