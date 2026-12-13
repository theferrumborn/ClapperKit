//! Parameterized surfaces, Loop refinement and spatial pigment.
use crate::design::{delta, dot};
use rve_scene::scene3d::{MeshSource3d as Mesh, Vertex3d as Vertex};
use std::collections::{BTreeMap, BTreeSet};
type P = [f64; 3];

fn rebuild(v: &mut [Vertex], tris: &[[u32; 3]]) -> Result<(), String> {
    if tris.is_empty() || tris.len() > 65536 || v.len() > 131072 {
        return Err("mesh budget".into());
    }
    for p in v.iter_mut() {
        p.normal = [0.; 3];
    }
    for &tri in tris {
        let [a, b, c] = tri.map(|i| i as usize);
        if a.max(b).max(c) >= v.len() {
            return Err("invalid triangle index".into());
        }
        let u = delta(v[b].position, v[a].position);
        let w = delta(v[c].position, v[a].position);
        let cross = [
            u[1] * w[2] - u[2] * w[1],
            u[2] * w[0] - u[0] * w[2],
            u[0] * w[1] - u[1] * w[0],
        ];
        for id in [a, b, c] {
            for (x, y) in v[id].normal.iter_mut().zip(cross) {
                *x += y;
            }
        }
    }
    for p in v {
        let n = dot(p.normal, p.normal).sqrt();
        if n == 0. || !n.is_finite() {
            return Err("undefined normal".into());
        }
        p.normal = p.normal.map(|x| x / n);
    }
    Ok(())
}
pub fn patch([u, v]: [usize; 2], mut f: impl FnMut(f64, f64) -> P) -> Result<Mesh, String> {
    if u == 0 || v == 0 || u.saturating_mul(v) > 32768 {
        return Err("patch resolution".into());
    }
    let mut vertices = Vec::with_capacity((u + 1) * (v + 1));
    let mut triangles = vec![];
    for j in 0..=v {
        for i in 0..=u {
            let position = f(i as f64 / u as f64, j as f64 / v as f64);
            let a = vertices.len() as u32;
            let b = a + u as u32 + 1;
            vertices.push(Vertex {
                position,
                normal: [0.; 3],
                color: [1.; 4],
            });
            if i < u && j < v {
                triangles.extend([[a, a + 1, b], [b, a + 1, b + 1]])
            }
        }
    }
    rebuild(&mut vertices, &triangles)?;
    Ok(Mesh::Indexed {
        vertices,
        triangles,
    })
}
fn basis(k: &[f64], d: usize, n: usize, unit: f64) -> Vec<f64> {
    let x = k[d] + (k[n] - k[d]) * unit;
    let mut b = vec![0.; n + d];
    if unit == 1. {
        b[n - 1] = 1.;
        return b;
    }
    for i in 0..b.len() {
        if x >= k[i] && x < k[i + 1] {
            b[i] = 1.;
        }
    }
    // Cox-de Boor with zero-width spans at repeated knots.
    let ratio = |a, b| if b == 0. { 0. } else { a / b };
    for p in 1..=d {
        for i in 0..b.len() - p {
            b[i] = b[i] * ratio(x - k[i], k[i + p] - k[i])
                + b[i + 1] * ratio(k[i + p + 1] - x, k[i + p + 1] - k[i + 1]);
        }
    }
    b
}
pub fn nurbs(
    net: &[Vec<[f64; 4]>],
    degree: [usize; 2],
    knots: [&[f64]; 2],
    resolution: [usize; 2],
) -> Result<Mesh, String> {
    let m = net.len();
    let n = net.first().map_or(0, Vec::len);
    if n > 64
        || m > 64
        || net.iter().any(|r| {
            r.len() != n
                || r.iter()
                    .any(|p| p[3] <= 0. || !p.iter().all(|x| x.is_finite()))
        })
    {
        return Err("invalid weighted control net".into());
    }
    for ((len, d), k) in [n, m].into_iter().zip(degree).zip(knots) {
        if d == 0
            || d >= len
            || k.len() != len + d + 1
            || !k.iter().all(|x| x.is_finite())
            || k.windows(2).any(|p| p[0] > p[1])
            || k[d] >= k[len]
            || k[0] != k[d]
            || k[len] != k[len + d]
            || k[d..=len].windows(d + 1).any(|s| s[0] == s[d])
        {
            return Err("invalid clamped knot vector".into());
        }
    }
    patch(resolution, |u, v| {
        let a = basis(knots[0], degree[0], n, u);
        let b = basis(knots[1], degree[1], m, v);
        let mut sum = [0.; 3];
        let mut denom = 0.;
        for (j, row) in net.iter().enumerate() {
            for (i, p) in row.iter().enumerate() {
                let w = a[i] * b[j] * p[3];
                denom += w;
                for k in 0..3 {
                    sum[k] += p[k] * w;
                }
            }
        }
        sum.map(|x| x / denom)
    })
}
pub fn bezier(net: [[P; 4]; 4], resolution: [usize; 2]) -> Result<Mesh, String> {
    let weighted = net.map(|row| row.map(|[x, y, z]| [x, y, z, 1.]).to_vec());
    nurbs(
        &weighted,
        [3, 3],
        [&[0., 0., 0., 0., 1., 1., 1., 1.]; 2],
        resolution,
    )
}
fn mix(v: &[Vertex], parts: impl IntoIterator<Item = (usize, f64)>) -> Vertex {
    let mut position = [0.; 3];
    let mut color = [0.; 4];
    for (i, w) in parts {
        for (x, y) in position.iter_mut().zip(v[i].position) {
            *x += w * y
        }
        for (x, y) in color.iter_mut().zip(v[i].color) {
            *x += w * f64::from(y)
        }
    }
    Vertex {
        position,
        normal: [0.; 3],
        color: color.map(|x| x.clamp(0., 1.) as f32),
    }
}
pub fn subdivide(mesh: Mesh, passes: u8) -> Result<Mesh, String> {
    let Mesh::Indexed {
        mut vertices,
        mut triangles,
    } = mesh
    else {
        return Err("expected indexed triangles".into());
    };
    if !(1..=6).contains(&passes) || triangles.len() > 65536 / 4usize.pow(passes.into()) {
        return Err("refinement budget".into());
    }
    rebuild(&mut vertices, &triangles)?;
    let edge = |a: usize, b: usize| (a.min(b), a.max(b));
    for _ in 0..passes {
        let mut sides = BTreeMap::new();
        let mut adj = vec![BTreeSet::new(); vertices.len()];
        let mut rim = vec![vec![]; vertices.len()];
        for &t in &triangles {
            let [a, b, c] = t.map(|x| x as usize);
            if a == b || b == c || a == c {
                return Err("collapsed triangle".into());
            }
            for (x, y, z) in [(a, b, c), (b, c, a), (c, a, b)] {
                sides.entry(edge(x, y)).or_insert_with(Vec::new).push(z);
                adj[x].insert(y);
                adj[y].insert(x);
            }
        }
        for (&(x, y), opposite) in &sides {
            if opposite.len() > 2 {
                return Err("nonmanifold edge".into());
            }
            if opposite.len() == 1 {
                rim[x].push(y);
                rim[y].push(x);
            }
        }
        let mut next = Vec::new();
        for (i, neighbors) in adj.iter().enumerate() {
            if let &[a, b] = rim[i].as_slice() {
                next.push(mix(&vertices, [(i, 0.75), (a, 0.125), (b, 0.125)]));
            } else if !rim[i].is_empty() || neighbors.len() < 3 {
                return Err("nonmanifold vertex".into());
            } else {
                let n = neighbors.len() as f64;
                let beta = (0.625 - (0.375 + 0.25 * (std::f64::consts::TAU / n).cos()).powi(2)) / n;
                next.push(mix(
                    &vertices,
                    std::iter::once((i, 1. - n * beta)).chain(neighbors.iter().map(|&j| (j, beta))),
                ));
            }
        }
        let mut mids = BTreeMap::new();
        for ((x, y), opp) in sides {
            mids.insert((x, y), next.len() as u32);
            next.push(if let &[a, b] = opp.as_slice() {
                mix(&vertices, [(x, 0.375), (y, 0.375), (a, 0.125), (b, 0.125)])
            } else {
                mix(&vertices, [(x, 0.5), (y, 0.5)])
            });
        }
        let mut faces = vec![];
        for [a, b, c] in triangles {
            let mid = |x, y| mids[&edge(x as usize, y as usize)];
            let (d, e, f) = (mid(a, b), mid(b, c), mid(c, a));
            faces.extend([[a, d, f], [b, e, d], [c, f, e], [d, e, f]]);
        }
        vertices = next;
        triangles = faces;
    }
    rebuild(&mut vertices, &triangles)?;
    Ok(Mesh::Indexed {
        vertices,
        triangles,
    })
}

pub fn noise(p: P, seed: u64) -> f64 {
    // Smooth lattice noise, independent of traversal order or platform RNG.
    let base = p.map(|x| x.floor() as i64 as u64);
    let t = p.map(|x| {
        let f = x - x.floor();
        f * f * (3. - 2. * f)
    });
    let mut sum = 0.;
    for i in 0..8 {
        let mut hash = seed;
        let mut w = 1.;
        for k in 0..3 {
            let bit = (i >> k) & 1u64;
            w *= if bit == 1 { t[k] } else { 1. - t[k] };
            hash = (hash ^ base[k].wrapping_add(bit)).wrapping_mul(0x9e3779b97f4a7c15);
            hash ^= hash >> 29;
        }
        sum += w * (hash >> 11) as f64 / (1u64 << 53) as f64;
    }
    sum
}
pub fn finish_mesh(
    mesh: Mesh,
    mut shader: impl FnMut(P, P) -> ([f32; 3], f64),
) -> Result<Mesh, String> {
    let Mesh::Indexed {
        mut vertices,
        triangles,
    } = mesh
    else {
        return Err("expected indexed mesh".into());
    };
    let mut moved = false;
    for p in &mut vertices {
        let (rgb, h) = shader(p.position, p.normal);
        if !h.is_finite() || rgb.iter().any(|x| !(0.0..=1.).contains(x)) {
            return Err("invalid procedural sample".into());
        }
        p.color[..3].copy_from_slice(&rgb);
        if h != 0. {
            moved = true;
            for k in 0..3 {
                p.position[k] += p.normal[k] * h;
            }
        }
    }
    if moved {
        rebuild(&mut vertices, &triangles)?;
    }
    Ok(Mesh::Indexed {
        vertices,
        triangles,
    })
}

/// Split selected indexed edges once per pass. Both incident faces use the same midpoint.
pub fn refine_edges(
    mesh: Mesh,
    passes: u8,
    mut select: impl FnMut(P, P) -> bool,
) -> Result<Mesh, String> {
    let Mesh::Indexed {
        mut vertices,
        mut triangles,
    } = mesh
    else {
        return Err("indexed mesh required".into());
    };
    if !(1..=6).contains(&passes) {
        return Err("refinement passes".into());
    }
    rebuild(&mut vertices, &triangles)?;
    for _ in 0..passes {
        let mut edges = BTreeMap::new();
        let mut next = Vec::new();
        for tri in triangles {
            let mut mid = [None; 3];
            for j in 0..3 {
                let a = tri[j];
                let b = tri[(j + 1) % 3];
                let key = (a.min(b) as usize, a.max(b) as usize);
                if !edges.contains_key(&key)
                    && select(vertices[key.0].position, vertices[key.1].position)
                {
                    if vertices.len() >= 131072 {
                        return Err("refined vertex budget".into());
                    }
                    let v = mix(&vertices, [(key.0, 0.5), (key.1, 0.5)]);
                    edges.insert(key, Some(vertices.len() as u32));
                    vertices.push(v);
                }
                mid[j] = *edges.entry(key).or_insert(None);
            }
            // Rotate the triangle so the first marked edge precedes any second one.
            match mid {
                [None, None, None] => next.push(tri),
                [Some(a), Some(b), Some(c)] => {
                    next.extend([[tri[0], a, c], [tri[1], b, a], [tri[2], c, b], [a, b, c]])
                }
                _ => {
                    let j = (0..3)
                        .find(|&i| mid[i].is_some() && mid[(i + 2) % 3].is_none())
                        .unwrap();
                    let [a, b, c] = [tri[j], tri[(j + 1) % 3], tri[(j + 2) % 3]];
                    let p = mid[j].unwrap();
                    next.push([a, p, c]);
                    if let Some(q) = mid[(j + 1) % 3] {
                        next.extend([[p, b, q], [p, q, c]])
                    } else {
                        next.push([p, b, c])
                    }
                }
            }
            if next.len() > 65536 {
                return Err("refined triangle budget".into());
            }
        }
        triangles = next;
    }
    rebuild(&mut vertices, &triangles)?;
    Ok(Mesh::Indexed {
        vertices,
        triangles,
    })
}
/// Localized blend controls sampled from the same rest pose, in mesh coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Pull {
    pub center: P,
    pub radii: P,
    pub offset: P,
    pub weight: f64,
}
pub fn sculpt(mesh: &Mesh, controls: &[Pull]) -> Result<Mesh, String> {
    let Mesh::Indexed {
        vertices,
        triangles,
    } = mesh
    else {
        return Err("indexed mesh required".into());
    };
    if controls.len() > 256
        || vertices.len() > 131072
        || triangles.len() > 65536
        || controls.iter().any(|p| {
            !p.weight.is_finite()
                || p.radii.iter().any(|x| !x.is_finite() || *x <= 0.)
                || p.center.iter().chain(&p.offset).any(|x| !x.is_finite())
        })
    {
        return Err("invalid sculpt controls or mesh budget".into());
    }
    let mut vertices = vertices.clone();
    for v in &mut vertices {
        let rest = v.position;
        for p in controls {
            let d: P = std::array::from_fn(|i| (rest[i] - p.center[i]) / p.radii[i]);
            let t = (1. - dot(d, d)).max(0.);
            // Smoothstep has zero slope at the support boundary.
            let amount = p.weight * t * t * (3. - 2. * t);
            for (x, dx) in v.position.iter_mut().zip(p.offset) {
                *x += amount * dx
            }
        }
    }
    rebuild(&mut vertices, triangles)?;
    Ok(Mesh::Indexed {
        vertices,
        triangles: triangles.clone(),
    })
}

/// Sweep a tapered round strand using a transported cross-section, leaving both ends open.
pub fn strand(nodes: &[[f64; 4]], sides: usize) -> Result<Mesh, String> {
    if !(3..=64).contains(&sides)
        || nodes.len() < 2
        || nodes.len() > 32768 / sides + 1
        || nodes
            .iter()
            .any(|p| p[3] <= 0. || p.iter().any(|x| !x.is_finite()))
    {
        return Err("invalid strand".into());
    }
    let cross = |[a, b, c]: P, [d, e, f]: P| [b * f - c * e, c * d - a * f, a * e - b * d];
    let norm = |v: P| {
        let len = dot(v, v).sqrt();
        if len > 1e-12 && len.is_finite() {
            Ok(v.map(|x| x / len))
        } else {
            Err("degenerate strand tangent".to_string())
        }
    };
    let point = |i: usize| [nodes[i][0], nodes[i][1], nodes[i][2]];
    let mut vertices = vec![];
    let mut triangles = vec![];
    let mut u = [0.; 3];
    for (i, node) in nodes.iter().enumerate() {
        let p = point(i);
        if i > 0 {
            norm(delta(p, point(i - 1)))?;
        }
        let t = norm(delta(
            point((i + 1).min(nodes.len() - 1)),
            point(i.saturating_sub(1)),
        ))?;
        if i == 0 {
            u = if t[0].abs() < 0.85 {
                [1., 0., 0.]
            } else {
                [0., 1., 0.]
            }
        }
        let v = norm(cross(t, u)).or_else(|_| norm(cross(t, [0., 0., 1.])))?;
        u = cross(v, t);
        for j in 0..sides {
            let (s, c) = (std::f64::consts::TAU * j as f64 / sides as f64).sin_cos();
            let normal: P = std::array::from_fn(|k| u[k] * c + v[k] * s);
            vertices.push(Vertex {
                position: std::array::from_fn(|k| p[k] + node[3] * normal[k]),
                normal,
                color: [1.; 4],
            });
            if i > 0 {
                let a = ((i - 1) * sides + j) as u32;
                let b = ((i - 1) * sides + (j + 1) % sides) as u32;
                let n = sides as u32;
                triangles.extend([[a, b, a + n], [a + n, b, b + n]]);
            }
        }
    }
    rebuild(&mut vertices, &triangles)?;
    Ok(Mesh::Indexed {
        vertices,
        triangles,
    })
}

#[cfg(test)]
mod detail_tests {
    use super::*;
    #[test]
    fn split_shared_diagonal_once() {
        let plane = patch([1, 1], |u, v| [u, v, 0.]).unwrap();
        let mut calls = 0;
        let Mesh::Indexed {
            vertices,
            triangles,
        } = refine_edges(plane, 1, |a, b| {
            calls += 1;
            dot(delta(a, b), delta(a, b)) > 1.
        })
        .unwrap()
        else {
            panic!()
        };
        assert_eq!((calls, vertices.len(), triangles.len()), (5, 5, 4));
        assert!(vertices.iter().all(|v| v.normal[2] > 0.999));
        assert!(triangles.iter().all(|t| t.contains(&4)));
    }
    #[test]
    fn local_pulls_keep_topology_and_rest_pose() {
        let plane = patch([2, 2], |u, v| [u, v, 0.]).unwrap();
        let p = Pull {
            center: [0.5, 0.5, 0.],
            radii: [0.5; 3],
            offset: [0., 0., 0.2],
            weight: 0.5,
        };
        let Mesh::Indexed {
            vertices,
            triangles,
        } = sculpt(&plane, &[p, p]).unwrap()
        else {
            panic!()
        };
        assert_eq!(vertices[4].position[2], 0.2);
        assert_eq!(vertices[1].position[2], 0.);
        assert_eq!(triangles.len(), 8);
        assert!(
            sculpt(
                &plane,
                &[Pull {
                    radii: [0.; 3],
                    ..p
                }]
            )
            .is_err()
        );
    }
    #[test]
    fn taper_preserves_ring_radius() {
        let Mesh::Indexed {
            vertices,
            triangles,
        } = strand(&[[0., 0., 0., 1.], [0., 1., 0., 0.1]], 6).unwrap()
        else {
            panic!()
        };
        assert_eq!(triangles.len(), 12);
        assert!((vertices[6].position[0] - 0.1).abs() < 1e-8);
        assert!(strand(&[[0.; 4]; 2], 8).is_err());
    }
}
