use serde_json::{Value, json};
use std::{env, error::Error, fs::OpenOptions, io::Write};

// Build narrow spherical ribbons in actual 3D, so the opaque globe hides their rear halves.
fn grid() -> (Vec<Value>, Vec<Value>) {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    let segments = 64;
    for ring in 0..10 {
        let longitude = ring < 6;
        let angle = if longitude {
            (ring as f64) * std::f64::consts::PI / 6.0
        } else {
            ((ring - 6) as f64 - 1.5) * 0.38
        };
        for i in 0..=segments {
            let t = i as f64 * std::f64::consts::TAU / segments as f64;
            for side in [-0.012, 0.012] {
                let (lat, lon) = if longitude {
                    (t, angle + side)
                } else {
                    (angle + side, t)
                };
                let normal = [lat.cos() * lon.sin(), lat.sin(), lat.cos() * lon.cos()];
                let position = normal.map(|n| n * 1.012);
                vertices.push(json!({"position": position, "normal": normal, "color": [1,1,1,1]}));
            }
            if i < segments {
                let a = (ring * (segments + 1) * 2 + i * 2) as u32;
                triangles.push(json!([a, a + 1, a + 2]));
                triangles.push(json!([a + 1, a + 3, a + 2]));
            }
        }
    }
    (vertices, triangles)
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().collect();
    if args.len() != 3 {
        return Err("usage: rve-hud-globe-builder INPUT_SCENE OUTPUT_SCENE".into());
    }
    // Read the input under its declared numeric rules before adding the globe.
    let source = rve_scene::parse_scene_bytes(&std::fs::read(&args[1])?)?;
    let source = rve_scene::migrate_to_v35(&source)
        .map_err(|errors| format!("cannot upgrade orbital scene: {errors:?}"))?;
    let mut scene = serde_json::to_value(source)?;
    if scene["width"] != 640 || scene["height"] != 360 || scene["duration_frames"] != 120 {
        return Err("expected a 640x360, 120-frame Compiler1 orbital scene".into());
    }
    let layers = scene["layers"].as_array_mut().ok_or("missing layers")?;
    let positions: Vec<_> = layers
        .iter()
        .enumerate()
        .filter(|(_, l)| l["id"].as_str().is_some_and(|s| s.ends_with(".globe")))
        .map(|(i, _)| i)
        .collect();
    if positions.len() != 1 || layers[positions[0]]["content"]["type"] != "vector" {
        return Err("expected exactly one vector globe".into());
    }
    let (vertices, triangles) = grid();
    let rotation = json!([
        {"frame":0,"value_xyzw":[0,0,0,1],"easing":{"type":"linear"}},
        {"frame":60,"value_xyzw":[0,std::f64::consts::FRAC_1_SQRT_2,0,std::f64::consts::FRAC_1_SQRT_2],"easing":{"type":"linear"}},
        {"frame":119,"value_xyzw":[0,1,0,0],"easing":{"type":"linear"}}
    ]);
    let object = |id: &str, mesh: &str, material: &str| {
        json!({"id":id,"mesh":mesh,"material":material,
        "transform":{"translation":[0,0,-3.8],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
        "animations":{"translation":[],"scale":[],"rotation":rotation},"casts_shadow":false,"receives_shadow":false})
    };
    // Preserve layer order and all authored telemetry while replacing the illustration.
    layers[positions[0]] = json!({"id":"native-globe","color":[1,1,1,1],"transform":{"x":48,"y":90,"scale_x":1,"scale_y":1,"rotation_degrees":0,"opacity":1},
        "content":{"type":"scene3d","scene":{"width":162,"height":162,"clear_rgba":[0,0,0,0],"samples":"fixed4",
        "meshes":[{"id":"sphere","source":{"type":"uv_sphere","radius":1,"longitudes":48,"latitudes":24}},
                  {"id":"grid","source":{"type":"indexed","vertices":vertices,"triangles":triangles}}],
        "materials":[{"id":"body","base_rgba":[0.015,0.11,0.16,1],"alpha":{"type":"opaque"},"diffuse":0.8,"specular_rgb":[0.15,0.3,0.3],"shininess":24,"cull":"back"},
                     {"id":"grid","base_rgba":[0.06,0.9,0.95,1],"alpha":{"type":"opaque"},"diffuse":0.8,"specular_rgb":[0,0,0],"shininess":8,"cull":"none"}],
        "objects":[object("body","sphere","body"),object("grid","grid","grid")],
        "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},"animations":{"translation":[],"rotation":[]},"projection":{"type":"perspective","vertical_fov_degrees":45},"near":0.1,"far":20},
        "ambient_rgb":[0.4,0.4,0.4],"lights":[{"id":"key","rotation_xyzw":[0,0,0,1],"rotation_keys":[],"linear_rgb":[1,1,1],"intensity":0.8,"intensity_keys":[],"shadow":{"type":"none"}}]}}});
    // Validate the generated mesh and its placement before reserving the output.
    let verified = rve_scene::parse_scene_bytes(&serde_json::to_vec(&scene)?)?;
    verified
        .validate()
        .map_err(|errors| format!("invalid globe scene: {errors:?}"))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&args[2])?;
    serde_json::to_writer_pretty(&mut file, &scene)?;
    writeln!(file)?;
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_has_finite_spherical_vertices_and_valid_triangles() {
        let (vertices, triangles) = grid();
        assert_eq!(vertices.len(), 10 * 65 * 2);
        assert_eq!(triangles.len(), 10 * 64 * 2);
        for vertex in &vertices {
            let p = vertex["position"].as_array().unwrap();
            let squared: f64 = p.iter().map(|v| v.as_f64().unwrap().powi(2)).sum();
            assert!((squared - 1.012_f64.powi(2)).abs() < 1e-12);
        }
        for triangle in &triangles {
            for index in triangle.as_array().unwrap() {
                assert!((index.as_u64().unwrap() as usize) < vertices.len());
            }
        }
    }
}
