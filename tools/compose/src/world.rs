//! Composable, asset-free construction in world space.
use crate::{
    design::{Field, delta, dot},
    studio::{Finish, Stage},
    surfaces::{finish_mesh, noise, patch},
};
use rve_scene::scene3d::{MeshSource3d as Mesh, Vertex3d as Vertex};
use std::f64::consts::TAU;
type P = [f64; 3];

#[derive(Default)]
pub struct Assembly {
    vertices: Vec<Vertex>,
    triangles: Vec<[u32; 3]>,
}
impl Assembly {
    pub fn append(&mut self, mesh: &Mesh, origin: P, scale: P, yaw: f64) -> Result<(), String> {
        let Mesh::Indexed {
            vertices,
            triangles,
        } = mesh
        else {
            return Err("assembly needs indexed inputs".into());
        };
        if self.vertices.len() + vertices.len() > 131072
            || self.triangles.len() + triangles.len() > 65536
            || !origin.iter().all(|x| x.is_finite())
            || !scale.iter().all(|x| x.is_finite() && x.abs() > 1e-10)
            || !yaw.is_finite()
            || triangles
                .iter()
                .flatten()
                .any(|&i| i as usize >= vertices.len())
        {
            return Err("invalid instance or assembly budget".into());
        }
        let base = self.vertices.len() as u32;
        let (s, c) = yaw.to_radians().sin_cos();
        let turn = |[x, y, z]: P| [x * c + z * s, y, z * c - x * s];
        let mut batch = vec![];
        for v in vertices {
            let p = turn(std::array::from_fn(|k| v.position[k] * scale[k]));
            let n = turn(std::array::from_fn(|k| v.normal[k] / scale[k]));
            let length = dot(n, n).sqrt();
            let position: P = std::array::from_fn(|k| origin[k] + p[k]);
            if !length.is_finite() || length <= 0. || !position.iter().all(|x| x.is_finite()) {
                return Err("invalid instance transform".into());
            }
            batch.push(Vertex {
                position,
                normal: n.map(|x| x / length),
                color: v.color,
            });
        }
        self.vertices.extend(batch);
        // A reflection reverses winding. Keep culling consistent with inverse transpose normals.
        for &face in triangles {
            let mut f = face.map(|i| i + base);
            if scale.iter().filter(|x| **x < 0.).count() % 2 == 1 {
                f.swap(1, 2);
            }
            self.triangles.push(f);
        }
        Ok(())
    }
    pub fn build(self) -> Result<Mesh, String> {
        if self.triangles.is_empty() {
            return Err("empty assembly".into());
        }
        Ok(Mesh::Indexed {
            vertices: self.vertices,
            triangles: self.triangles,
        })
    }
    pub fn brick(&mut self, center: P, size: P, tint: [f32; 3]) -> Result<(), String> {
        if size.iter().any(|&x| x <= 0.) || tint.iter().any(|x| !(0.0..=1.).contains(x)) {
            return Err("invalid brick".into());
        }
        let mut vertices = vec![];
        let mut triangles = vec![];
        for axis in 0..3 {
            for side in [-1., 1.] {
                let mut normal = [0.; 3];
                normal[axis] = side;
                let i = vertices.len() as u32;
                for (u, v) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                    let mut position = normal.map(|x| x * 0.5);
                    position[(axis + 1) % 3] = u * side * 0.5;
                    position[(axis + 2) % 3] = v * 0.5;
                    vertices.push(Vertex {
                        position,
                        normal,
                        color: [tint[0], tint[1], tint[2], 1.],
                    });
                }
                triangles.extend([[i, i + 1, i + 2], [i, i + 2, i + 3]]);
            }
        }
        self.append(
            &Mesh::Indexed {
                vertices,
                triangles,
            },
            center,
            size,
            0.,
        )
    }
}
pub fn facade(floors: usize, bays: usize, seed: u64) -> Result<Mesh, String> {
    if !(1..=24).contains(&floors) || !(1..=16).contains(&bays) {
        return Err("facade module count".into());
    }
    let mut a = Assembly::default();
    let w = bays as f64 * 1.35;
    let h = floors as f64 * 1.7;
    let trim = [0.94, 0.82, 0.57];
    let wood = [0.23, 0.14, 0.12];
    a.brick([0., h / 2., -1.4], [w, h, 2.8], [0.62, 0.31, 0.17])?;
    for floor in 0..floors {
        let y = floor as f64 * 1.7;
        a.brick([0., y + 1.64, -1.4], [w + 0.22, 0.12, 3.1], trim)?;
        for bay in 0..bays {
            let x = (bay as f64 + 0.5) * 1.35 - w * 0.5;
            let door = bay == bays / 2 && floor == 0;
            let mid = y + if door { 0.72 } else { 0.89 };
            let height = if door { 1.44 } else { 0.98 };
            let light = if noise([x, y, 1.], seed) > 0.48 {
                [1., 0.73, 0.27]
            } else {
                [0.11, 0.23, 0.29]
            };
            a.brick([x, mid, 0.04], [0.9, height, 0.08], wood)?;
            a.brick(
                [x, mid, 0.09],
                [0.74, height - 0.14, 0.04],
                if door { [0.14, 0.29, 0.24] } else { light },
            )?;
            if !door {
                a.brick([x, mid, 0.125], [0.04, height, 0.03], trim)?;
                a.brick([x, mid + 0.1, 0.125], [0.8, 0.04, 0.03], trim)?;
                a.brick([x, mid - 0.52, 0.12], [1., 0.08, 0.31], trim)?;
                if floor > 0 && bay % 2 == 0 {
                    a.brick([x, y + 0.24, 0.28], [1.21, 0.08, 0.56], trim)?;
                    a.brick([x, y + 0.74, 0.53], [1.21, 0.04, 0.04], wood)?;
                    for j in 0..7 {
                        a.brick(
                            [x - 0.54 + j as f64 * 0.18, y + 0.49, 0.53],
                            [0.026, 0.50, 0.026],
                            wood,
                        )?;
                    }
                }
            }
        }
    }
    a.build()
}
pub fn sapling(seed: u64, branches: usize) -> Result<Mesh, String> {
    if !(3..=48).contains(&branches) {
        return Err("branch count".into());
    }
    let mut a = Assembly::default();
    let trunk = patch([12, 8], |u, v| {
        let r = 0.035 + 0.13 * (1. - v);
        [r * (TAU * u).cos(), v * 3.3, r * (-TAU * u).sin()]
    })?;
    let bark = finish_mesh(trunk, |_, _| ([0.34, 0.18, 0.085], 0.))?;
    a.append(&bark, [0.; 3], [1.; 3], 0.)?;
    for i in 0..branches {
        let t = i as f64 / branches as f64;
        let n = noise([i as f64, 2., 3.], seed);
        let r = (1.3 - t) * (0.72 + 0.4 * n);
        let y = 0.85 + 2.35 * t;
        let turn = i as f64 * 137.507 + n * 16.;
        let limb = patch([8, 4], |u, v| {
            let b = 0.05 - 0.042 * v;
            [
                v * r,
                b * (TAU * u).cos() + v * v * 0.51,
                b * (TAU * u).sin(),
            ]
        })?;
        a.append(
            &finish_mesh(limb, |_, _| ([0.31, 0.17, 0.09], 0.))?,
            [0., y, 0.],
            [1.; 3],
            turn,
        )?;
        for j in 0..9 {
            let f = 0.34 + 0.08 * j as f64;
            let side = if j % 2 == 0 { 1. } else { -1. };
            let leaf = patch([4, 4], |u, v| {
                let w = 0.02 + 0.135 * (v * TAU / 2.).sin();
                [
                    (u - 0.5) * w * 2.,
                    0.28 * v + 0.055 * (1. - (2. * u - 1.).abs()),
                    side * v * 0.38,
                ]
            })?;
            let leaf = finish_mesh(leaf, |_, _| {
                ([0.14 + 0.21 * n as f32, 0.54 + 0.26 * t as f32, 0.21], 0.)
            })?;
            let angle = turn.to_radians();
            let at = [r * f * angle.cos(), y + f * f * 0.51, -r * f * angle.sin()];
            // Duplicate the reverse face for paper-thin foliage.
            a.append(&leaf, at, [1.; 3], turn)?;
            let Mesh::Indexed {
                mut vertices,
                mut triangles,
            } = leaf
            else {
                unreachable!()
            };
            for v in &mut vertices {
                v.normal = v.normal.map(|x| -x);
            }
            for t in &mut triangles {
                t.swap(1, 2);
            }
            a.append(
                &Mesh::Indexed {
                    vertices,
                    triangles,
                },
                at,
                [1.; 3],
                turn,
            )?;
        }
    }
    a.build()
}
pub fn skeleton(bones: &[(P, P, f64, f64)], softness: f64) -> Result<Field, String> {
    if bones.is_empty() || bones.len() > 96 || !softness.is_finite() || softness < 0. {
        return Err("invalid anatomical chain".into());
    }
    let mut fields = vec![];
    for &(a, b, r, s) in bones {
        let d = delta(a, b);
        if !dot(d, d).is_finite() || !r.is_finite() || !s.is_finite() || r <= 0. || s <= 0. {
            return Err("invalid limb".into());
        }
        fields.push(Field::limb(a, b, r, s));
    }
    // Preserve the input order for reproducible junctions.
    let first = fields.remove(0);
    Ok(fields.into_iter().fold(first, |f, b| f.blend(b, softness)))
}
pub fn fabric(profile: &[[f64; 3]], pleats: u32, depth: f64) -> Result<Mesh, String> {
    if !(2..=64).contains(&profile.len())
        || pleats > 32
        || !depth.is_finite()
        || depth < 0.
        || profile.windows(2).any(|p| p[0][0] >= p[1][0])
        || profile
            .iter()
            .any(|r| r[1] <= depth || r[2] <= depth || !r.iter().all(|x| x.is_finite()))
    {
        return Err("invalid garment rings".into());
    }
    patch(
        [(pleats as usize * 6).max(24), (profile.len() - 1) * 2],
        |u, v| {
            let j = v * (profile.len() - 1) as f64;
            let i = (j as usize).min(profile.len() - 2);
            let [y, x, z] = std::array::from_fn(|k| {
                profile[i][k] + (profile[i + 1][k] - profile[i][k]) * (j - i as f64)
            });
            let a = -u * TAU;
            let fold = depth * (a * pleats as f64 + v * 0.8).sin() * (1. - v);
            [(x + fold) * a.cos(), y, (z + fold) * a.sin()]
        },
    )
}
#[derive(Clone, Copy)]
pub struct Grain {
    pub frequency: f64,
    pub seed: u64,
    pub relief: f64,
}
impl Stage {
    pub fn sculpt(
        mut self,
        id: &str,
        mesh: Mesh,
        finish: Finish,
        origin: P,
        grain: Grain,
    ) -> Result<Self, String> {
        let Grain {
            frequency,
            seed,
            relief,
        } = grain;
        if !(frequency > 0. && frequency.is_finite() && relief.is_finite()) {
            return Err("invalid texture scale".into());
        }
        let mesh = finish_mesh(mesh, |p, _| {
            let q = p.map(|x| x * frequency);
            let n = noise(q, seed);
            let m = noise(q.map(|x| x * 4.), seed ^ 91);
            let pattern = match finish {
                Finish::Walnut => (q[0].hypot(q[2]) * 6. + 2. * n).sin() * 0.5 + 0.5,
                Finish::Fabric => ((q[0] * 8.).sin() * (q[1] * 8.).cos() + 1.) * 0.5,
                Finish::Leather => m.sqrt(),
                Finish::Steel | Finish::Gold => noise([q[0] * 0.15, q[1] * 15., q[2]], seed),
                _ => 0.72 * n + 0.28 * m,
            };
            (
                [(0.58 + 0.42 * pattern) as f32; 3],
                (pattern - 0.5) * relief,
            )
        })?;
        self = self.object(id, mesh, finish, origin);
        Ok(self)
    }
}
