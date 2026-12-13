//! Pose-space correctives and dual quaternion skinning for editable mesh snapshots.
use crate::dynamics::BodyKey;
use rve_scene::scene3d::MeshSource3d;
type Q = [f64; 4];
fn mul([a, b, c, d]: Q, [x, y, z, w]: Q) -> Q {
    [
        d * x + a * w + b * z - c * y,
        d * y + b * w + c * x - a * z,
        d * z + c * w + a * y - b * x,
        d * w - a * x - b * y - c * z,
    ]
}
fn dot(a: Q, b: Q) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn conj([x, y, z, w]: Q) -> Q {
    [-x, -y, -z, w]
}

#[derive(Clone, Copy)]
pub struct JointDelta {
    pub xyzw: Q,
    pub translation: [f64; 3],
}
impl JointDelta {
    pub fn around(pivot: [f64; 3], xyzw: Q) -> Result<Self, String> {
        let n = dot(xyzw, xyzw).sqrt();
        if !n.is_finite() || n < 1e-9 || !pivot.iter().all(|x| x.is_finite()) {
            return Err("invalid joint transform".into());
        }
        let q = xyzw.map(|x| x / n);
        let [x, y, z] = pivot;
        let p = mul(mul(q, [x, y, z, 0.]), conj(q));
        Ok(Self {
            xyzw: q,
            translation: std::array::from_fn(|k| pivot[k] - p[k]),
        })
    }
}

pub struct Corrective {
    pub weight: f64,
    pub offsets: Vec<(usize, [f64; 3], [f64; 3])>,
}
pub fn deform(
    source: &MeshSource3d,
    joints: &[JointDelta],
    weights: &[[(usize, f64); 4]],
    shapes: &[Corrective],
) -> Result<MeshSource3d, String> {
    let MeshSource3d::Indexed {
        vertices,
        triangles,
    } = source
    else {
        return Err("expected indexed bind mesh".into());
    };
    if weights.len() != vertices.len() || joints.is_empty() {
        return Err("missing binding".into());
    }
    let mut vertices = vertices.clone();
    // Apply sparse expression, tendon and muscle deltas before the rigid blend.
    for shape in shapes {
        if !shape.weight.is_finite() {
            return Err("invalid corrective".into());
        }
        for &(idx, dp, dn) in &shape.offsets {
            let v = vertices.get_mut(idx).ok_or("corrective outside mesh")?;
            for k in 0..3 {
                v.position[k] += dp[k] * shape.weight;
                v.normal[k] += dn[k] * shape.weight;
            }
        }
    }
    for (v, influences) in vertices.iter_mut().zip(weights) {
        let mut r = [0.; 4];
        let mut dual = [0.; 4];
        for &(index, w) in influences {
            if w == 0. {
                continue;
            }
            let joint = joints.get(index).ok_or("missing joint")?;
            let q = joint.xyzw;
            if !w.is_finite() || w < 0. || !dot(q, q).is_finite() || (dot(q, q) - 1.).abs() > 1e-6 {
                return Err("invalid joint weight or rotation".into());
            }
            let [x, y, z] = joint.translation;
            let t = mul([x, y, z, 0.], q);
            // The two quaternion signs describe the same rigid motion.
            let sign = if dot(r, q) < 0. { -w } else { w };
            for k in 0..4 {
                r[k] += q[k] * sign;
                dual[k] += 0.5 * t[k] * sign;
            }
        }
        let n = dot(r, r).sqrt();
        if !n.is_finite() || n < 1e-9 {
            return Err("degenerate joint blend".into());
        }
        r = r.map(|x| x / n);
        let translation = mul(dual.map(|x| 2. * x / n), conj(r));
        let rotate = |[x, y, z]: [f64; 3]| mul(mul(r, [x, y, z, 0.]), conj(r));
        let pos = rotate(v.position);
        let normal = rotate(v.normal);
        let length = normal[0].hypot(normal[1]).hypot(normal[2]);
        v.position = std::array::from_fn(|k| pos[k] + translation[k]);
        if !length.is_finite() || length < 1e-12 || !v.position.iter().all(|x| x.is_finite()) {
            return Err("invalid deformed vertex".into());
        }
        v.normal = std::array::from_fn(|k| normal[k] / length);
    }
    Ok(MeshSource3d::Indexed {
        vertices,
        triangles: triangles.clone(),
    })
}

pub fn walk(
    height: f64,
    origin: [f64; 2],
    stride_frames: u32,
    cycles: u32,
) -> Result<Vec<BodyKey>, String> {
    if !(1.0..=1e6).contains(&height)
        || !(1..=15).contains(&cycles)
        || stride_frames < 8
        || stride_frames.checked_mul(cycles).is_none()
        || !origin.iter().all(|x| x.is_finite())
    {
        return Err("invalid stride".into());
    }
    Ok((0..=cycles * 8)
        .map(|i| {
            let t = i as f64 / 8.;
            let phase = t * std::f64::consts::TAU;
            let x = origin[0] + height * 0.48 * t;
            let y = origin[1] - height * (0.43 + 0.015 * (phase * 2.).cos());
            let ankles = std::array::from_fn(|leg| {
                let f = (t + 0.5 * leg as f64).fract();
                let swing = (2. * f - 1.).max(0.);
                [
                    x + height * (0.12 - 0.48 * f + 0.48 * swing * swing * (3. - 2. * swing)),
                    origin[1] - height * 0.07 * (swing * std::f64::consts::PI).sin(),
                ]
            });
            let wrists = std::array::from_fn(|arm| {
                [
                    x + height * (arm as f64 * 2. - 1.) * (0.105 + 0.12 * phase.cos()),
                    y - height * 0.025,
                ]
            });
            BodyKey {
                frame: (i as u64 * stride_frames as u64 / 8) as u32,
                pelvis: [x, y],
                wrists,
                ankles,
                head_degrees: 2. * phase.sin(),
            }
        })
        .collect())
}
