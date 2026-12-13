//! Binned surface-area split. Keep large backdrop triangles out of high-detail leaves.
use super::*;
#[derive(Clone, Copy)]
struct Bounds {
    lo: V,
    hi: V,
    count: usize,
}
impl Bounds {
    const EMPTY: Self = Self {
        lo: [f64::INFINITY; 3],
        hi: [f64::NEG_INFINITY; 3],
        count: 0,
    };
    fn merge(&mut self, other: Self) {
        for i in 0..3 {
            self.lo[i] = self.lo[i].min(other.lo[i]);
            self.hi[i] = self.hi[i].max(other.hi[i]);
        }
        self.count += other.count;
    }
    fn cost(self) -> f64 {
        if self.count == 0 {
            return 0.;
        }
        let [x, y, z] = sub(self.hi, self.lo);
        (x * y + x * z + y * z) * self.count as f64
    }
}
pub(super) fn split(v: &[Vertex], tris: &mut [Tri], lo: V, hi: V, depth: usize) -> (usize, usize) {
    const N: usize = 12;
    let mut bins = [[Bounds::EMPTY; N]; 3];
    let scale: V = std::array::from_fn(|i| N as f64 / (3. * (hi[i] - lo[i]).max(1e-30)));
    let bin = |a: usize, p: f64| (((p - 3. * lo[a]) * scale[a]) as usize).min(N - 1);
    let mut best = (f64::INFINITY, 0, 0);
    if depth < 28 {
        for t in tris.iter() {
            let [p, q, r] = t.ids.map(|j| v[j].p);
            let b = Bounds {
                lo: std::array::from_fn(|i| p[i].min(q[i]).min(r[i])),
                hi: std::array::from_fn(|i| p[i].max(q[i]).max(r[i])),
                count: 1,
            };
            for i in 0..3 {
                bins[i][bin(i, p[i] + q[i] + r[i])].merge(b)
            }
        }
        for (axis, row) in bins.iter().enumerate() {
            let mut suffix = [Bounds::EMPTY; N + 1];
            for i in (0..N).rev() {
                suffix[i] = suffix[i + 1];
                suffix[i].merge(row[i])
            }
            let mut left = Bounds::EMPTY;
            for i in 0..N - 1 {
                left.merge(row[i]);
                let right = suffix[i + 1];
                if left.count > 0 && right.count > 0 {
                    let cost = left.cost() + right.cost();
                    if cost < best.0 {
                        best = (cost, axis, i)
                    }
                }
            }
        }
    }
    let (_, axis, edge) = best;
    let mut m = 0;
    if best.0.is_finite() {
        for i in 0..tris.len() {
            let [a, b, c] = tris[i].ids;
            if bin(axis, v[a].p[axis] + v[b].p[axis] + v[c].p[axis]) <= edge {
                tris.swap(i, m);
                m += 1
            }
        }
    }
    // Bound recursion even for coincident centroids and adversarial distributions.
    if m == 0 || m == tris.len() {
        m = tris.len() / 2
    }
    (m, axis)
}
