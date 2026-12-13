//! Bounded triangle checks for indexed meshes in their authored pose.
use super::rotate_quat_xyzw;
use rve_scene::scene3d::{MeshSource3d, Transform3d};

type Point = [f64; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Relation {
    Separated,
    Touch,
    Crossing,
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn cross([a, b, c]: Point, [x, y, z]: Point) -> Point {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

struct Triangle {
    p: [Point; 3],
    min: Point,
    max: Point,
}

impl Triangle {
    fn new([a, b, c]: [Point; 3]) -> Self {
        Self {
            p: [a, b, c],
            min: std::array::from_fn(|i| a[i].min(b[i]).min(c[i])),
            max: std::array::from_fn(|i| a[i].max(b[i]).max(c[i])),
        }
    }

    fn edges(&self) -> [Point; 3] {
        let [a, b, c] = self.p;
        [sub(b, a), sub(c, b), sub(a, c)]
    }

    fn relation(&self, other: &Self) -> Relation {
        if (0..3).any(|i| self.min[i] > other.max[i] || other.min[i] > self.max[i]) {
            return Relation::Separated;
        }
        let a = self.edges();
        let b = other.edges();
        let na = cross(a[0], a[1]);
        let nb = cross(b[0], b[1]);
        // Edge cross products alone miss disjoint coplanar triangles. Extra
        // in-plane axes test them without dividing by near-zero normals.
        let axes = [na, nb]
            .into_iter()
            .chain(a.into_iter().flat_map(|u| b.map(|v| cross(u, v))))
            .chain(a.map(|e| cross(na, e)))
            .chain(b.map(|e| cross(nb, e)));
        let mut relation = Relation::Crossing;
        for axis in axes {
            let magnitude = dot(axis, axis).sqrt();
            if magnitude == 0. {
                continue;
            }
            let interval = |tri: &Self| {
                let [x, y, z] = tri.p.map(|p| dot(sub(p, self.p[0]), axis));
                (x.min(y).min(z), x.max(y).max(z))
            };
            let (lo, hi) = interval(self);
            let (other_lo, other_hi) = interval(other);
            let tolerance = 1e-10 * magnitude;
            // For a flat triangle, its zero-width projection must fall
            // strictly inside the other interval for a transverse crossing.
            let margin = (other_hi - lo).min(hi - other_lo);
            if margin < -tolerance {
                return Relation::Separated;
            }
            if margin <= tolerance {
                relation = Relation::Touch;
            }
        }
        relation
    }
}

const LEAF: usize = 32;
pub(super) struct Surface {
    faces: Vec<Triangle>,
    bounds: Vec<(Point, Point)>,
}

impl Surface {
    pub(super) fn from_mesh(
        source: &MeshSource3d,
        tr: &Transform3d,
        remaining: &mut usize,
    ) -> Option<Self> {
        let MeshSource3d::Indexed {
            vertices,
            triangles,
        } = source
        else {
            return None;
        };
        // Instancing must not let one shared mesh exhaust the QA process.
        *remaining = remaining.checked_sub(triangles.len())?;
        let mut faces = Vec::with_capacity(triangles.len());
        for triangle in triangles {
            let mut points = [[0.; 3]; 3];
            for (point, index) in points.iter_mut().zip(triangle) {
                let v = vertices.get(*index as usize)?.position;
                let scaled = std::array::from_fn(|i| v[i] * tr.scale[i]);
                let rotated = rotate_quat_xyzw(tr.rotation_xyzw, scaled);
                *point = std::array::from_fn(|i| rotated[i] + tr.translation[i]);
            }
            faces.push(Triangle::new(points));
        }
        // Min-X ordering lets a binary search cheaply cull entire suffixes.
        faces.sort_unstable_by(|a, b| a.min[0].total_cmp(&b.min[0]));
        // Adjacent triangles often share a small extent on two or three axes.
        // Cull whole leaves before charging triangle comparisons.
        let bounds = faces
            .chunks(LEAF)
            .map(|chunk| {
                let min = std::array::from_fn(|i| {
                    chunk.iter().map(|t| t.min[i]).fold(f64::INFINITY, f64::min)
                });
                let max = std::array::from_fn(|i| {
                    chunk
                        .iter()
                        .map(|t| t.max[i])
                        .fold(f64::NEG_INFINITY, f64::max)
                });
                (min, max)
            })
            .collect();
        Some(Self { faces, bounds })
    }

    pub(super) fn relation(&self, other: &Self, remaining: &mut usize) -> Option<Relation> {
        let mut relation = Relation::Separated;
        for a in &self.faces {
            let end = other.faces.partition_point(|b| b.min[0] <= a.max[0]);
            *remaining = remaining.checked_sub(end.div_ceil(LEAF) + 1)?;
            for (chunk, (min, max)) in other.faces[..end].chunks(LEAF).zip(&other.bounds) {
                if (0..3).any(|i| a.max[i] < min[i] || a.min[i] > max[i]) {
                    continue;
                }
                *remaining = remaining.checked_sub(chunk.len())?;
                for b in chunk {
                    match a.relation(b) {
                        Relation::Crossing => return Some(Relation::Crossing),
                        Relation::Touch => relation = Relation::Touch,
                        Relation::Separated => (),
                    }
                }
            }
        }
        Some(relation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_bounds_are_not_surface_evidence() {
        let face = Triangle::new([[0., 0., 0.], [2., 0., 0.], [0., 2., 0.]]);
        let disjoint = Triangle::new([[1.5, 1.5, 0.], [2., 1.5, 0.], [1.5, 2., 0.]]);
        let crossing = Triangle::new([[0.2, 0.2, -1.], [0.2, 0.2, 1.], [2., 1., 1.]]);
        assert_eq!(face.relation(&disjoint), Relation::Separated);
        assert_eq!(face.relation(&crossing), Relation::Crossing);
        assert_eq!(face.relation(&face), Relation::Touch);
        let mesh = Surface {
            bounds: vec![(face.min, face.max)],
            faces: vec![face],
        };
        assert_eq!(mesh.relation(&mesh, &mut 0), None);
    }
}
