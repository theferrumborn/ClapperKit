use super::*;

#[derive(Default)]
struct Mesh {
    vertices: Vec<Value>,
    triangles: Vec<[usize; 3]>,
}
impl Mesh {
    fn face(&mut self, points: &[Point], normal: Point, color: [f64; 4]) {
        let k = self.vertices.len();
        self.vertices.extend(
            points
                .iter()
                .map(|p| json!({"position":p,"normal":normal,"color":color})),
        );
        self.triangles.push([k, k + 1, k + 2]);
        if points.len() == 4 {
            self.triangles.push([k, k + 2, k + 3]);
        }
    }
    fn add(self, world: &mut Value, id: &str, mat: &str) -> Result<()> {
        world["meshes"].as_array_mut().ok_or("missing meshes")?.push(json!({"id":id,"source":{"type":"indexed","vertices":self.vertices,"triangles":self.triangles}}));
        world["objects"]
            .as_array_mut()
            .ok_or("missing objects")?
            .push(object(id, id, mat, [0.; 3], 1.));
        Ok(())
    }
}
fn barley(dense: bool) -> Mesh {
    let mut mesh = Mesh::default();
    let mut rng = super::noise::Noise::new(2026);
    let mut random = |a: f64, b: f64| {
        // Generate a 53-bit fraction to match the original field placement.
        let u = (u64::from(rng.word() >> 5) << 26) | u64::from(rng.word() >> 6);
        a + (b - a) * (u as f64 / (1u64 << 53) as f64)
    };
    let front = [0., 0., 1.];
    for _ in 0..if dense { 1250 } else { 500 } {
        let x = random(-9.6, 9.6);
        let z = random(-15.6, 3.6);
        if x.abs() < 2.2 && (z + 6.).abs() < 3.2 {
            continue;
        }
        let y = -0.1;
        let top = y + random(0.4, 0.8);
        let (w, lean, color) = if dense {
            let lean = random(-0.09, 0.09);
            let tone = random(0.72, 1.);
            (0.009, lean, [tone, tone * 0.98, tone * 0.9, 1.])
        } else {
            (0.018, 0., [1.; 4])
        };
        let stem = x + lean;
        mesh.face(
            &[
                [x - w, y, z],
                [x + w, y, z],
                [stem + w, top, z],
                [stem - w, top, z],
            ],
            front,
            color,
        );
        mesh.face(
            &[
                [x, y, z - w],
                [x, y, z + w],
                [stem, top, z + w],
                [stem, top, z - w],
            ],
            [1., 0., 0.],
            color,
        );
        if dense {
            for j in 0..4 {
                let h = top - 0.035 * f64::from(j);
                let ex = stem + if j % 2 == 0 { 1. } else { -1. } * random(0.055, 0.095);
                mesh.face(
                    &[
                        [stem - 0.012, h - 0.018, z],
                        [stem + 0.012, h - 0.018, z],
                        [ex + 0.008, h + 0.052, z],
                        [ex - 0.008, h + 0.052, z],
                    ],
                    front,
                    color,
                );
            }
            mesh.face(
                &[
                    [x, y + 0.16, z],
                    [x + 0.012, y + 0.19, z],
                    [stem + 0.12, y + 0.43, z],
                ],
                front,
                color,
            );
        } else {
            for j in 0..3 {
                let h = top - 0.07 * f64::from(j);
                mesh.face(
                    &[
                        [x - 0.065, h - 0.04, z],
                        [x + 0.065, h - 0.04, z],
                        [x + 0.03, h + 0.04, z],
                        [x - 0.03, h + 0.04, z],
                    ],
                    front,
                    color,
                );
            }
        }
    }
    mesh
}
pub(super) fn populate(world: &mut Value, ground: &str, dense: bool) -> Result<()> {
    if ground.starts_with("tiled") {
        let mut tiles = Mesh::default();
        for row in 0..32 {
            for col in 0..32 {
                let x = -10. + f64::from(col) * 0.625;
                let z = -16. + f64::from(row) * 0.625;
                let tone = 0.94 + 0.04 * (x * 0.53 + z * 0.37).sin();
                tiles.face(
                    &[
                        [x, -0.1, z],
                        [x, -0.1, z + 0.625],
                        [x + 0.625, -0.1, z + 0.625],
                        [x + 0.625, -0.1, z],
                    ],
                    [0., 1., 0.],
                    [tone, tone, tone, 1.],
                );
            }
        }
        tiles.add(world, "tiled-ground", "earth")?;
    } else if ground == "single-shadow" {
        world["objects"].as_array_mut().unwrap().push(object(
            "single-ground",
            "ground",
            "earth",
            [0., -0.1, -6.],
            1.,
        ));
    }
    barley(dense).add(world, "barley", "grain")?;
    let mut ridge = Mesh::default();
    let peak = |a: f64| {
        1.8 + 0.55 * (3. * a + 0.4).sin()
            + 0.32 * (7. * a + 1.).sin()
            + 0.16 * (13. * a + 0.2).sin()
    };
    for i in 0..56 {
        let a = 2. * PI * f64::from(i) / 56.;
        let b = 2. * PI * f64::from(i + 1) / 56.;
        let point = |angle: f64, y| [9.8 * angle.cos(), y, -6. + 9.8 * angle.sin()];
        let mid = (a + b) / 2.;
        let shade = 0.82 + 0.05 * f64::from(i % 3);
        ridge.face(
            &[
                point(a, -0.08),
                point(b, -0.08),
                point(b, peak(b)),
                point(a, peak(a)),
            ],
            [-mid.cos(), 0., -mid.sin()],
            [shade, shade, shade, 1.],
        );
    }
    ridge.add(world, "mountain-ring", "mountain")?;
    if ground.ends_with("shadow") {
        for item in world["objects"].as_array_mut().unwrap() {
            let id = item["id"].as_str().unwrap();
            let casts = id.starts_with("pose-") || id == "rider";
            let receives = id.ends_with("-ground");
            item["casts_shadow"] = json!(casts);
            item["receives_shadow"] = json!(receives);
        }
        let angle = (-28_f64).to_radians();
        let sun = &mut world["lights"][0];
        sun["rotation_xyzw"] = json!([angle.sin(), 0, 0, angle.cos()]);
        sun["shadow"] = json!({"type":"orthographic","origin":[0,6,-2],"origin_translation_tracks":[],"vertical_span":9,"near":0.1,"far":16,"resolution":512,"bias_ndc":0.001,"filter":"pcf3x3"});
    }
    Ok(())
}
pub(super) fn river(world: &mut Value) -> Result<()> {
    let materials = world["materials"]
        .as_array_mut()
        .ok_or("missing materials")?;
    for material in materials.iter_mut() {
        if material["id"] == "earth" {
            material["base_rgba"] = json!([0.28, 0.39, 0.2, 1]);
        }
        if material["id"] == "mountain" {
            material["base_rgba"] = json!([0.34, 0.32, 0.39, 1]);
        }
    }
    materials.push(json!({"id":"river","base_rgba":[0.14,0.38,0.47,1],"alpha":{"type":"opaque"},"diffuse":0.85,"specular_rgb":[0.35,0.35,0.35],"shininess":48,"cull":"none"}));
    let mut river = Mesh::default();
    river.face(
        &[
            [-9.4, -0.075, -15.5],
            [-9.4, -0.075, 3.5],
            [-6.8, -0.075, 3.5],
            [-6.8, -0.075, -15.5],
        ],
        [0., 1., 0.],
        [1.; 4],
    );
    river.add(world, "river", "river")?;
    world["lights"][0]["linear_rgb"] = json!([1, 0.78, 0.58]);
    Ok(())
}
