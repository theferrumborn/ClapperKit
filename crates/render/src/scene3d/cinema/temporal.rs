//! A bounded two-frame estimator. Regenerate the previous guide independently of seek order.
use super::*;
impl World<'_> {
    fn step(&self, z: f64) -> f64 {
        let span = match self.scene.camera().projection {
            Projection3d::Perspective {
                vertical_fov_degrees: f,
            } => 2. * z * (0.5 * f.to_radians()).tan(),
            Projection3d::Orthographic { vertical_span: s } => s,
        };
        span / self.scene.size()[1] as f64
    }
    pub(super) fn project(&self, p: V) -> Option<(f64, f64, f64)> {
        let [w, h] = self.scene.size().map(f64::from);
        let c = self.scene.camera();
        if -p[2] < c.near || -p[2] > c.far {
            return None;
        }
        let s = self.step(-p[2]);
        let x = w * 0.5 + p[0] / s;
        let y = h * 0.5 - p[1] / s;
        ((0.0..w).contains(&x) && (0.0..h).contains(&y)).then_some((x, y, s))
    }
    pub(super) fn unproject(&self, x: f64, y: f64, z: f64) -> V {
        let [w, h] = self.scene.size().map(f64::from);
        let s = self.step(z);
        [(x - 0.5 * w) * s, (0.5 * h - y) * s, -z]
    }
    pub(super) fn reproject(&self, old: &World<'_>, i: usize, current: &mut Pixel) {
        if current.group == 0 || self.scene.effective_lens().is_some() {
            return;
        }
        let w = self.scene.size()[0] as usize;
        let ray = self.primary((i % w) as f64 + 0.5, (i / w) as f64 + 0.5, &mut Rng(1));
        let camera = self.scene.camera();
        let Some(hit) =
            self.tree
                .trace(ray, camera.near / -ray.d[2], camera.far / -ray.d[2], false)
        else {
            return;
        };
        let tri = &self.tree.t[hit.index];
        if tri.object + 1 != current.group {
            return;
        }
        // Mesh generation preserves vertex order across sampled skin and object transforms.
        let mut p = ZERO;
        let mut normal = ZERO;
        for (j, index) in tri.ids.into_iter().enumerate() {
            let Some(v) = old.tree.v.get(index) else {
                return;
            };
            p = add(p, scale(v.p, hit.w[j]));
            normal = add(normal, scale(v.n, hit.w[j]));
        }
        let Some((x, y, s)) = old.project(p) else {
            return;
        };
        if (x - (i % w) as f64).hypot(y - (i / w) as f64) > 0.12 * w as f64 {
            return;
        }
        // The first four paths match a cold seek exactly.
        let index = y as usize * w + x as usize;
        let prev = match &old.guide {
            Some(Saved::Cpu(prefix)) => prefix[index],
            _ => old.pixel_samples(index, 4),
        };
        if prev.group != current.group
            || (prev.z + p[2]).abs() > 2. * s
            || dot(unit(normal), prev.n) < 0.91
        {
            return;
        }
        // Reject illumination jumps and clamp residuals separately to protect moving highlights.
        current.diff = blend(current.diff, prev.diff);
        current.rest = blend(current.rest, prev.rest);
    }
}
fn blend(a: V, b: V) -> V {
    let delta = sub(b, a);
    let limit = 0.035 + 0.32 * a.into_iter().fold(0., f64::max);
    let peak = delta.into_iter().map(f64::abs).fold(0., f64::max);
    if peak >= 2. * limit {
        return a;
    }
    add(a, scale(delta, 0.2 * (1. - (peak / (2. * limit)).powi(2))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_history_reduces_variance_and_cuts_are_rejected() {
        let mut rng = Rng(77);
        let mut before = 0.;
        let mut after = 0.;
        for _ in 0..4096 {
            let a = 0.45 + rng.next() * 0.1;
            let b = 0.45 + rng.next() * 0.1;
            before += (a - 0.5).powi(2);
            after += (blend([a; 3], [b; 3])[0] - 0.5).powi(2);
        }
        assert!(after < before * 0.8);
        assert_eq!(blend(ZERO, [1.; 3]), ZERO);
    }
    #[test]
    fn reproject_respects_visibility_and_geometry() {
        let scene = super::super::tests::fixture();
        let state = super::super::tests::sample(&scene);
        let opt = Settings {
            samples: 4,
            bounces: 0,
            ..Default::default()
        };
        let w = World::new(&state, &opt).unwrap();
        let i = 32 * 64 + 24;
        let mut p = w.pixel_samples(i, 4);
        assert_eq!(p.group, 1);
        p.diff = [0.01; 3];
        w.reproject(&w, i, &mut p);
        assert!(p.diff[0] < 0.01);
        let mut moved = scene.clone();
        moved.objects[0].transform.translation = [4., 0., 0.];
        let state2 = super::super::tests::sample(&moved);
        let old = World::new(&state2, &opt).unwrap();
        let unchanged = p.diff;
        w.reproject(&old, i, &mut p);
        assert_eq!(p.diff, unchanged);
    }
}
