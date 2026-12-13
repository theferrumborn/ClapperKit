//! Collapse three binary levels at once without reordering triangle storage.
use super::*;
use fearless_simd::{Level, dispatch, f64x8, prelude::*};
use std::sync::LazyLock;

static ISA: LazyLock<Level> = LazyLock::new(Level::new);

#[derive(Default)]
pub(super) struct Branch {
    // Six contiguous lane vectors let one ray test all child slabs together.
    bounds: [[[f64; 8]; 3]; 2],
    child: [u32; 8],
    // Eight tagged nibbles per direction. Zero is the end of a short branch.
    order: [u32; 8],
}
const LEAF: u32 = 1 << 31;
impl Branch {
    fn len(&self) -> usize {
        (8 - self.order[0].leading_zeros() / 4) as usize
    }
    fn collect(&mut self, nodes: &[Node], id: usize, depth: usize, sign: usize, count: &mut usize) {
        let n = &nodes[id];
        if depth == 3 || n.left == 0 {
            let lane = if sign == 0 {
                self.child[*count] = id as u32;
                for axis in 0..3 {
                    self.bounds[0][axis][*count] = n.lo[axis];
                    self.bounds[1][axis][*count] = n.hi[axis];
                }
                *count
            } else {
                self.child[..self.len()]
                    .iter()
                    .position(|&v| v == id as u32)
                    .unwrap()
            };
            self.order[sign] |= (8 | lane as u32) << (4 * *count);
            *count += 1;
        } else {
            // Preserve BVH2's exact tie breaking on shared edges, including -0.
            let (a, b) = if sign & (1 << n.axis) == 0 {
                (n.left, n.right)
            } else {
                (n.right, n.left)
            };
            self.collect(nodes, a, depth + 1, sign, count);
            self.collect(nodes, b, depth + 1, sign, count);
        }
    }
    fn build(nodes: &[Node], out: &mut Vec<Self>, root: usize) -> u32 {
        let mut branch = Self::default();
        for sign in 0..8 {
            branch.collect(nodes, root, 0, sign, &mut 0);
        }
        let index = out.len();
        out.push(branch);
        for i in 0..out[index].len() {
            let id = out[index].child[i];
            out[index].child[i] = if nodes[id as usize].left == 0 {
                // Store the contiguous triangle range directly. Leaves hold 1..=5
                // triangles and the scene budget bounds the start below 2^28.
                let n = &nodes[id as usize];
                debug_assert!(n.len <= 5 && n.start < 1 << 28);
                LEAF | ((n.start as u32) << 3) | n.len as u32
            } else {
                Self::build(nodes, out, id as usize)
            };
        }
        index as u32
    }
}
// Four lanes per vec4 and two packs per branch. Negative tokens encode
// triangle offset and count; positive tokens point at a one-based branch.
#[cfg(feature = "gpu")]
pub(super) fn pack(nodes: &[Node], id: usize, rows: &mut Vec<[f32; 4]>) -> usize {
    let mut branch = Branch::default();
    branch.collect(nodes, id, 0, 0, &mut 0);
    let base = rows.len();
    rows.resize(base + 14, [0.; 4]);
    for lane in 0..branch.len() {
        let child = branch.child[lane] as usize;
        let n = &nodes[child];
        let block = base + 7 * (lane / 4);
        for axis in 0..3 {
            let pad = 2e-6 * n.lo[axis].abs().max(n.hi[axis].abs()).max(1.);
            rows[block + axis][lane % 4] = (n.lo[axis] - pad) as f32;
            rows[block + 3 + axis][lane % 4] = (n.hi[axis] + pad) as f32;
        }
        let token = if n.left == 0 {
            -((8 * n.start + n.len) as f32)
        } else {
            (1 + pack(nodes, child, rows)) as f32
        };
        rows[block + 6][lane % 4] = token;
    }
    base / 14
}
struct Query {
    ray: Ray,
    inv: V,
    sign: usize,
    min: f64,
    shadow: bool,
    inside: Option<usize>,
    any: bool,
}

impl Bvh {
    pub(super) fn prepare_wide(&mut self) {
        // Small trees and hosts with no native SIMD retain scalar traversal.
        // Every wide branch consumes at least one binary internal node.
        // Reserve an upper bound only when it fits the optional 32 MiB budget.
        let bound = self.nodes.len() / 2;
        if self.t.len() >= 32 && !ISA.is_fallback() && bound <= (32 << 20) / size_of::<Branch>() {
            self.wide.reserve_exact(bound);
            Branch::build(&self.nodes, &mut self.wide, 0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn visit(
        &self,
        id: usize,
        r: Ray,
        inv: V,
        min: f64,
        shadow: bool,
        inside: Option<usize>,
        any: bool,
        h: &mut Hit,
    ) {
        if id != 0 || self.wide.is_empty() || inv.iter().any(|x| !x.is_finite()) {
            return self.binary(id, r, inv, min, shadow, inside, any, h);
        }
        let sign = usize::from(inv[0] < 0.)
            | (usize::from(inv[1] < 0.) << 1)
            | (usize::from(inv[2] < 0.) << 2);
        let q = Query {
            ray: r,
            inv,
            sign,
            min,
            shadow,
            inside,
            any,
        };
        dispatch!(*ISA,simd=>self.walk(simd,0,&q,h));
    }
    fn walk<S: Simd>(&self, simd: S, id: usize, q: &Query, h: &mut Hit) {
        let node = &self.wide[id];
        let mut near = f64x8::splat(simd, q.min);
        let mut far = f64x8::splat(simd, h.t);
        for axis in 0..3 {
            let flip = (q.sign >> axis) & 1;
            let a = f64x8::from_slice(simd, &node.bounds[flip][axis]);
            let b = f64x8::from_slice(simd, &node.bounds[1 - flip][axis]);
            near = near.max((a - q.ray.o[axis]) * q.inv[axis]);
            far = far.min((b - q.ray.o[axis]) * q.inv[axis]);
        }
        let hits = near.simd_le(far);
        if hits.all_false() {
            return;
        }
        let mut order = node.order[q.sign];
        while order != 0 {
            let k = (order & 7) as usize;
            order >>= 4;
            if hits.as_slice()[k] == 0 || near.as_slice()[k] > h.t {
                continue;
            }
            let child = node.child[k];
            if child & LEAF != 0 {
                let start = ((child ^ LEAF) >> 3) as usize;
                self.leaf(
                    start..start + (child & 7) as usize,
                    q.ray,
                    q.min,
                    q.shadow,
                    q.inside,
                    q.any,
                    h,
                );
            } else {
                self.walk(simd, child as usize, q, h);
            }
            if q.any && h.index != usize::MAX {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coplanar_ties_respect_cpu_order_and_half_open_interval() {
        // Coincident faces in different leaves expose traversal-dependent ties.
        let mut tree = Bvh::default();
        for p in [[-1., -1., -1.], [1., -1., -1.], [0., 1., -1.]] {
            tree.v.push(Vertex {
                p,
                n: ZERO,
                base: ZERO,
                local: p,
            });
        }
        for _ in 0..64 {
            tree.t.push(Tri {
                ids: [0, 1, 2],
                object: 0,
                back: false,
                shadow: true,
            });
        }
        tree.build(0, tree.t.len(), 0);
        tree.prepare_wide();
        let mut winners = std::collections::BTreeSet::new();
        for dx in [-0.125, -0., 0., 0.125] {
            for dy in [-0.125, -0., 0., 0.125] {
                let ray = Ray {
                    o: [-dx, -dy, 0.],
                    d: [dx, dy, -1.],
                };
                // Derive the first leaf without consulting a slab or triangle test.
                let mut node = &tree.nodes[0];
                while node.left != 0 {
                    node = &tree.nodes[if ray.d[node.axis] < 0. {
                        node.right
                    } else {
                        node.left
                    }];
                }
                for shadow in [false, true] {
                    let h = tree.trace(ray, 1., 2., shadow).unwrap();
                    winners.insert(h.index);
                    assert_eq!((h.index, h.t), (node.start, 1.));
                    assert!(tree.trace(ray, 0., 1., shadow).is_none());
                    assert!(tree.trace(ray, 1.0_f64.next_up(), 2., shadow).is_none());
                }
                assert!(tree.blocked(ray, 1.));
                assert!(!tree.blocked(ray, 1.0_f64.next_up()));
            }
        }
        eprintln!("CPU coincident face winners {winners:?}");
    }

    #[test]
    fn compact_branch_preserves_direction_order() {
        assert_eq!(size_of::<Branch>(), 448);
        let (tree, _) = fixture();
        for branch in &tree.wide {
            for mut order in branch.order {
                let mut lanes = 0u32;
                while order != 0 {
                    assert_ne!(order & 8, 0);
                    lanes |= 1 << (order & 7);
                    order >>= 4;
                }
                assert_eq!(lanes, (1 << branch.len()) - 1);
            }
        }
    }
    fn fixture() -> (Bvh, Vec<Ray>) {
        let mut tree = Bvh::default();
        let mut rng = Rng(42);
        for i in 0..4096 {
            let mut p = [0.; 3].map(|_| rng.next() * 8. - 4.);
            if i % 17 == 0 {
                p = ZERO;
            }
            let ids = [ZERO, [0.4, 0., 0.], [0., 0.45, 0.1]].map(|delta| {
                tree.v.push(Vertex {
                    p: add(p, delta),
                    base: ZERO,
                    n: ZERO,
                    local: ZERO,
                });
                tree.v.len() - 1
            });
            tree.t.push(Tri {
                ids,
                object: i % 3,
                back: i % 7 == 0,
                shadow: i % 4 != 0,
            });
        }
        tree.build(0, tree.t.len(), 0);
        tree.prepare_wide();
        let rays = (0..16384)
            .map(|i| {
                let mut r = Ray {
                    o: [0.; 3].map(|_| rng.next() * 12. - 6.),
                    d: [0.; 3].map(|_| rng.next() * 2. - 1.),
                };
                if i % 7 == 0 {
                    r.d[i % 3] = -0.;
                }
                if i % 31 == 0 {
                    r.o = [0.1, 0.1, 0.];
                }
                r
            })
            .collect();
        (tree, rays)
    }

    #[test]
    fn matches_binary_for_closest_shadow_and_medium() {
        let (tree, rays) = fixture();
        if !ISA.is_fallback() {
            assert!(tree.wide.len() > 1);
        }
        let mut hits = 0;
        for (i, r) in rays.into_iter().enumerate() {
            let mut expected = Hit {
                index: usize::MAX,
                t: if i % 5 == 0 { 2. } else { 1e10 },
                w: ZERO,
            };
            let mut actual = expected;
            let inv = r.d.map(f64::recip);
            let inside = (i % 4 == 2).then_some(1);
            let shadow = i % 4 == 1 || i % 4 == 3;
            let any = i % 4 == 3;
            tree.binary(0, r, inv, 0., shadow, inside, any, &mut expected);
            tree.visit(0, r, inv, 0., shadow, inside, any, &mut actual);
            assert_eq!(
                (expected.index, expected.t, expected.w),
                (actual.index, actual.t, actual.w),
                "ray {i}"
            );
            hits += usize::from(actual.index != usize::MAX);
        }
        assert!(hits > 1000);
    }

    #[test]
    #[ignore = "in-memory ray timing"]
    fn bench_traversal() {
        let (mut tree, rays) = fixture();
        let mut wide = std::mem::take(&mut tree.wide);
        for _ in 0..2 {
            let mut times = Vec::new();
            for _ in 0..11 {
                let start = std::time::Instant::now();
                for r in &rays {
                    std::hint::black_box(tree.trace(*r, 0., 1e10, false));
                }
                times.push(start.elapsed());
            }
            times.sort();
            eprintln!("wide={} median={:?}", tree.wide.len(), times[5]);
            std::mem::swap(&mut tree.wide, &mut wide);
        }
    }
}
