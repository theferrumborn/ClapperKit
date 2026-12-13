//! Position-based free-surface flow in a closed tank. One time unit is a second.
use crate::{Color, Layer};
use rve_scene::{Content, Easing, Keyframe, LiquidBlob, LiquidField, LiquidProperty, LiquidTrack};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Fluid<const D: usize> {
    extent: [f64; D],
    s: f64,
    p: Vec<[f64; D]>,
    v: Vec<[f64; D]>,
    solids: Vec<([f64; D], f64)>,
    pub viscosity: f64,
    pub cohesion: f64,
    pub gravity: [f64; D],
}
fn norm<const D: usize>(a: [f64; D]) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}
fn diff<const D: usize>(a: [f64; D], b: [f64; D]) -> [f64; D] {
    std::array::from_fn(|k| a[k] - b[k])
}
type Pair<const D: usize> = (usize, usize, [f64; D], f64);
impl<const D: usize> Fluid<D> {
    pub fn tank(extent: [f64; D], spacing: f64, gravity: [f64; D]) -> Result<Self, String> {
        if !matches!(D, 2 | 3)
            || !(1e-6..=1e6).contains(&spacing)
            || extent.iter().any(|x| !(2.0..=1e6).contains(&(x / spacing)))
        {
            return Err("invalid flow dimensions or spacing".into());
        }
        let tank = Self {
            extent,
            s: spacing,
            gravity,
            p: vec![],
            v: vec![],
            solids: vec![],
            viscosity: 0.04,
            cohesion: 0.01,
        };
        tank.validate()?;
        Ok(tank)
    }
    fn validate(&self) -> Result<(), String> {
        if !(0.0..=1.).contains(&self.viscosity)
            || !(0.0..=1.).contains(&self.cohesion)
            || !self.gravity.iter().all(|x| x.is_finite())
        {
            return Err("invalid fluid coefficients".into());
        }
        Ok(())
    }
    pub fn positions(&self) -> &[[f64; D]] {
        &self.p
    }
    pub fn velocities(&self) -> &[[f64; D]] {
        &self.v
    }
    pub fn obstacle(&mut self, center: [f64; D], radius: f64) -> Result<(), String> {
        if self.solids.len() >= 64
            || !radius.is_finite()
            || radius <= 0.
            || center
                .iter()
                .enumerate()
                .any(|(k, x)| !(radius..=self.extent[k] - radius).contains(x))
            || self
                .p
                .iter()
                .any(|&p| norm(diff(p, center)) < radius + self.s * 0.5)
            || self
                .solids
                .iter()
                .any(|&(p, r)| norm(diff(p, center)) < radius + r + self.s)
        {
            return Err("invalid or overlapping solid".into());
        }
        self.solids.push((center, radius));
        Ok(())
    }
    pub fn fill(
        &mut self,
        origin: [f64; D],
        count: [usize; D],
        velocity: [f64; D],
    ) -> Result<(), String> {
        let n = count
            .iter()
            .try_fold(1usize, |a, b| a.checked_mul(*b))
            .ok_or("particle count overflow")?;
        if n == 0 || n > 65536 - self.p.len() || !velocity.iter().all(|x| x.is_finite()) {
            return Err("invalid velocity or particle budget".into());
        }
        let high: [f64; D] = std::array::from_fn(|k| origin[k] + (count[k] - 1) as f64 * self.s);
        if (0..D).any(|k| {
            !(self.s * 0.5..=self.extent[k] - self.s * 0.5).contains(&origin[k])
                || high[k] > self.extent[k] - self.s * 0.5
        }) || self.p.iter().any(|p| {
            (0..D).all(|k| p[k] > origin[k] - self.s * 0.99 && p[k] < high[k] + self.s * 0.99)
        }) {
            return Err("fill outside tank or overlapping liquid".into());
        }
        let mut block = Vec::with_capacity(n);
        for mut i in 0..n {
            let p = std::array::from_fn(|k| {
                let x = origin[k] + (i % count[k]) as f64 * self.s;
                i /= count[k];
                x
            });
            if self
                .solids
                .iter()
                .any(|&(c, r)| norm(diff(p, c)) < r + self.s * 0.5)
            {
                return Err("fill overlaps obstacle".into());
            }
            block.push(p);
        }
        self.p.extend(block);
        self.v.resize(self.p.len(), velocity);
        Ok(())
    }
    fn pairs(&self) -> Result<Vec<Pair<D>>, String> {
        // Iterate particle indices and neighbour offsets in fixed order, never hash order.
        let mut cells: HashMap<[i32; D], Vec<usize>> = HashMap::new();
        let mut pairs = vec![];
        for (i, &p) in self.p.iter().enumerate() {
            let cell = p.map(|x| (x / (2. * self.s)).floor() as i32);
            for mut offset in 0..3usize.pow(D as u32) {
                let key = std::array::from_fn(|k| {
                    let x = cell[k] + (offset % 3) as i32 - 1;
                    offset /= 3;
                    x
                });
                if let Some(ids) = cells.get(&key) {
                    for &j in ids {
                        let d = diff(p, self.p[j]);
                        let r = norm(d);
                        if r < 2. * self.s {
                            if pairs.len() >= 2_000_000 {
                                return Err("fluid neighbour budget exhausted".into());
                            }
                            let mut dir = [0.; D];
                            dir[0] = 1.;
                            if r > 1e-12 {
                                dir = d.map(|x| x / r)
                            }
                            pairs.push((i, j, dir, r / self.s));
                        }
                    }
                }
            }
            cells.entry(cell).or_default().push(i);
        }
        Ok(pairs)
    }
    fn project(&mut self) -> Result<(), String> {
        let radius = self.s * 0.5;
        for p in &mut self.p {
            for (x, max) in p.iter_mut().zip(self.extent) {
                *x = x.clamp(radius, max - radius)
            }
            for &(c, r) in &self.solids {
                let d = diff(*p, c);
                let l = norm(d);
                if l < r + radius {
                    if l < 1e-12 {
                        return Err("ambiguous obstacle contact".into());
                    }
                    *p = std::array::from_fn(|k| c[k] + d[k] * (r + radius) / l);
                }
            }
            if p.iter()
                .enumerate()
                .any(|(k, x)| !(radius..=self.extent[k] - radius).contains(x))
            {
                return Err("particle trapped between obstacle and wall".into());
            }
        }
        Ok(())
    }
    fn substep(&mut self, dt: f64, iterations: usize) -> Result<(), String> {
        let old = self.p.clone();
        let n = old.len();
        for (p, v) in self.p.iter_mut().zip(&mut self.v) {
            for k in 0..D {
                v[k] += dt * self.gravity[k];
                p[k] += v[k] * dt;
            }
            if norm(*v) * dt > self.s * 0.5 {
                return Err("fluid CFL limit exceeded".into());
            }
        }
        self.project()?;
        // Dimensionless poly6 density calibrated on a square or cubic lattice.
        let rest = if D == 2 {
            1. + 4. * 0.75f64.powi(3) + 4. * 0.125
        } else {
            1. + 6. * 0.75f64.powi(3) + 12. * 0.125 + 8. / 64.
        };
        for _ in 0..iterations {
            let pairs = self.pairs()?;
            let mut density = vec![1.; n];
            let mut grad = vec![[0.; D]; n];
            let mut denom = vec![0.01; n];
            for &(i, j, d, r) in &pairs {
                let q = 1. - r * r * 0.25;
                let g = 1.5 * r * q * q / rest;
                for a in [i, j] {
                    density[a] += q * q * q;
                    denom[a] += g * g;
                }
                for k in 0..D {
                    grad[i][k] += g * d[k];
                    grad[j][k] -= g * d[k];
                }
            }
            let pressure: Vec<_> = (0..n)
                .map(|i| (density[i] / rest - 1.).max(0.) / (denom[i] + norm(grad[i]).powi(2)))
                .collect();
            let mut delta = vec![[0.; D]; n];
            for (i, j, d, r) in pairs {
                let g = 1.5 * r * (1. - 0.25 * r * r).powi(2) / rest;
                let correction = ((pressure[i] + pressure[j]) * g).max(0.48 * (0.85 - r))
                    - self.cohesion * (r - 1.).max(0.) * (2. - r) * dt * dt * 100.
                        / iterations as f64;
                for k in 0..D {
                    let x = d[k] * correction * self.s;
                    delta[i][k] += x;
                    delta[j][k] -= x;
                }
            }
            for (p, d) in self.p.iter_mut().zip(delta) {
                let scale = (norm(d) / (self.s * 0.2)).max(1.);
                for k in 0..D {
                    p[k] += d[k] / scale;
                }
            }
            self.project()?;
        }
        let v: Vec<_> = self
            .p
            .iter()
            .zip(old)
            .map(|(&p, x)| diff(p, x).map(|v| v / dt))
            .collect();
        self.v.clone_from(&v);
        let pairs = self.pairs()?;
        let mut total = vec![1_f64; n];
        for &(i, j, _, r) in &pairs {
            for a in [i, j] {
                total[a] += (2. - r).powi(2);
            }
        }
        for (i, j, _, r) in pairs {
            let w = self.viscosity * (2. - r).powi(2) / total[i].max(total[j]);
            for k in 0..D {
                let dv = w * (v[j][k] - v[i][k]);
                self.v[i][k] += dv;
                self.v[j][k] -= dv;
            }
        }
        Ok(())
    }
    pub fn advance(&mut self, seconds: f64, iterations: usize) -> Result<(), String> {
        self.validate()?;
        if !(1e-8..=1.).contains(&seconds) || !(1..=32).contains(&iterations) {
            return Err("invalid fluid timestep or iteration count".into());
        }
        // Keep the last good state if any substep fails.
        let mut next = self.clone();
        let mut left = seconds;
        for _ in 0..256 {
            let speed = next.v.iter().copied().map(norm).fold(0., f64::max);
            let dt = left
                .min(1. / 60.)
                .min(0.4 * self.s / (speed + norm(next.gravity) * left + 1e-12));
            if dt <= 0. || !dt.is_finite() {
                return Err("unsafe flow timestep".into());
            }
            next.substep(dt, iterations)?;
            left -= dt;
            if left <= 1e-12 {
                *self = next;
                return Ok(());
            }
        }
        Err("fluid substep budget exhausted".into())
    }
}
impl Fluid<2> {
    pub fn bake(
        &self,
        id: &str,
        frames: u32,
        fps: u32,
        color: Color,
    ) -> Result<Vec<Layer>, String> {
        if self.p.is_empty()
            || !(1..=1024).contains(&frames)
            || fps == 0
            || self.p.len() * frames as usize > 32768
        {
            return Err("invalid flow or animation budget".into());
        }
        let mut flow = self.clone();
        let mut blobs: Vec<_> = self
            .p
            .iter()
            .map(|&center| LiquidBlob {
                center,
                radius: self.s * 0.62,
                animations: [LiquidProperty::X, LiquidProperty::Y]
                    .map(|property| LiquidTrack {
                        property,
                        keyframes: vec![],
                    })
                    .into(),
            })
            .collect();
        for frame in 0..frames {
            if frame > 0 {
                flow.advance(1. / fps as f64, 5)?;
            }
            for (blob, p) in blobs.iter_mut().zip(&flow.p) {
                for (track, &value) in blob.animations.iter_mut().zip(p) {
                    track.keyframes.push(Keyframe {
                        frame: frame.into(),
                        value,
                        easing: Easing::Linear,
                    });
                }
            }
        }
        Ok(blobs
            .chunks(32)
            .enumerate()
            .map(|(i, b)| {
                Layer::native(
                    format!("{id}-{i}"),
                    0.,
                    0.,
                    Content::LiquidField {
                        field: LiquidField {
                            blobs: b.to_vec(),
                            smoothness: self.s * 0.3,
                            soft_edge: 1.,
                        },
                    },
                    color,
                )
            })
            .collect())
    }
}

impl Fluid<3> {
    // Stream one mesh at a time so a long shot never retains all tessellations.
    pub fn surfaces(
        &self,
        frames: u32,
        fps: u32,
        step: f64,
        mut emit: impl FnMut(u32, rve_scene::scene3d::MeshSource3d) -> Result<(), String>,
    ) -> Result<(), String> {
        if frames == 0 || fps == 0 {
            return Err("positive frame count and rate required".into());
        }
        let mut flow = self.clone();
        for frame in 0..frames {
            if frame > 0 {
                flow.advance(1. / fps as f64, 5)?;
            }
            emit(frame, flow.surface(step)?)?;
        }
        Ok(())
    }
    pub fn surface(&self, step: f64) -> Result<rve_scene::scene3d::MeshSource3d, String> {
        if !(0.25..=0.75).contains(&(step / self.s)) {
            return Err("surface step must be 0.25 to 0.75 spacings".into());
        }
        // Pad past the kernel support even when a particle rests against a wall.
        let pad = (1.45 * self.s / step).ceil();
        let dims = self
            .extent
            .map(|x| (x / step).ceil() as usize + 1 + 2 * pad as usize);
        let volume = dims
            .iter()
            .try_fold(1usize, |n, d| n.checked_mul(*d))
            .filter(|n| *n <= 2_000_000)
            .ok_or("surface grid too large")?;
        let mut field = vec![[0.; 4]; volume];
        let idx = |[x, y, z]: [usize; 3]| (z * dims[1] + y) * dims[0] + x;
        let point = |p: [usize; 3]| p.map(|x| (x as f64 - pad) * step);
        let h = 1.45 * self.s;
        // Splat a compact density kernel and its outward gradient in particle order.
        for &p in &self.p {
            let [xs, ys, zs] = std::array::from_fn(|k| {
                ((p[k] - h) / step + pad).ceil().max(0.) as usize
                    ..=(((p[k] + h) / step + pad) as usize).min(dims[k] - 1)
            });
            for z in zs {
                for y in ys.clone() {
                    for x in xs.clone() {
                        let d = diff(point([x, y, z]), p);
                        let q = (1. - (norm(d) / h).powi(2)).max(0.);
                        let f = &mut field[idx([x, y, z])];
                        f[3] += q * q * q;
                        for k in 0..3 {
                            f[k] += d[k] * q * q;
                        }
                    }
                }
            }
        }
        extract(dims, point, &field, 0.43)
    }
}

// Both flow and signed fields use the same oriented tetrahedral surface extraction.
pub(crate) fn extract(
    dims: [usize; 3],
    point: impl Fn([usize; 3]) -> [f64; 3],
    field: &[[f64; 4]],
    iso: f64,
) -> Result<rve_scene::scene3d::MeshSource3d, String> {
    use rve_scene::scene3d::{MeshSource3d, Vertex3d};
    let idx = |[x, y, z]: [usize; 3]| (z * dims[1] + y) * dims[0] + x;
    let mut vertices = vec![];
    let mut triangles = vec![];
    let mut edges = HashMap::new();
    // All cubes split along the same diagonal, sharing vertices across cells.
    for z in 0..dims[2] - 1 {
        for y in 0..dims[1] - 1 {
            for x in 0..dims[0] - 1 {
                let corners: [[usize; 3]; 8] =
                    std::array::from_fn(|i| [x + (i & 1), y + ((i >> 1) & 1), z + (i >> 2)]);
                let ids = corners.map(idx);
                let inside = ids.map(|i| field[i][3] >= iso);
                if inside.iter().all(|&b| b == inside[0]) {
                    continue;
                }
                for [a, b] in [[1, 3], [3, 2], [2, 6], [6, 4], [4, 5], [5, 1]] {
                    let mut tet = [0, a, b, 7];
                    tet.sort_unstable_by_key(|&i| !inside[i]);
                    let cut = tet.iter().take_while(|&&i| inside[i]).count();
                    if cut == 0 || cut == 4 {
                        continue;
                    }
                    let mut ring = vec![];
                    for (row, &i) in tet[..cut].iter().enumerate() {
                        for col in 0..4 - cut {
                            let j = tet[if row == 1 { 3 - col } else { cut + col }];
                            let key = (ids[i], ids[j]);
                            let index = *edges.entry(key).or_insert_with(|| {
                                let u = field[key.0];
                                let v = field[key.1];
                                let t = (u[3] - iso) / (u[3] - v[3]);
                                let start = point(corners[i]);
                                let end = point(corners[j]);
                                let position =
                                    std::array::from_fn(|k| start[k] + t * (end[k] - start[k]));
                                let mut normal = std::array::from_fn(|k| u[k] + t * (v[k] - u[k]));
                                if norm(normal) < 1e-12 {
                                    normal = diff(end, start)
                                }
                                let length = norm(normal);
                                vertices.push(Vertex3d {
                                    position,
                                    normal: normal.map(|x| x / length),
                                    color: [1.; 4],
                                });
                                vertices.len() - 1
                            });
                            ring.push(index);
                        }
                    }
                    for m in 1..ring.len() - 1 {
                        let (i, j, k) = (ring[0], ring[m], ring[m + 1]);
                        let v = &vertices[i];
                        let a = diff(vertices[j].position, v.position);
                        let b = diff(vertices[k].position, v.position);
                        let c = [
                            a[1] * b[2] - a[2] * b[1],
                            a[2] * b[0] - a[0] * b[2],
                            a[0] * b[1] - a[1] * b[0],
                        ];
                        if norm(c) == 0. {
                            continue;
                        }
                        let mut tri = [i, j, k];
                        let outward = diff(point(corners[tet[cut]]), point(corners[tet[0]]));
                        if (0..3).map(|d| c[d] * outward[d]).sum::<f64>() < 0. {
                            tri.swap(1, 2)
                        }
                        triangles.push(tri.map(|u| u as u32));
                        if triangles.len() > 100000 {
                            return Err("surface triangle limit".into());
                        }
                    }
                }
            }
        }
    }
    if triangles.is_empty() {
        return Err("no surface at selected resolution".into());
    }
    Ok(MeshSource3d::Indexed {
        vertices,
        triangles,
    })
}
