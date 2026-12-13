//! Budgeted pure-safe-Rust polyhedral BSP CSG boolean operations (`Union`, `Subtract`, `Intersect`)
//! for `stage_3d` procedural solid modeling.

use rve_render::scene3d::mesh::generate_mesh;
use rve_scene::scene3d::{MeshSource3d, SourceLimits3d, Vertex3d};

/// Maximum admitted input triangles per operand.
pub const MAX_CSG_INPUT_TRIS: usize = 4_000;
/// Maximum emitted triangles after boolean splitting.
pub const MAX_CSG_POLYGONS: usize = 24_000;
/// Maximum BSP recursion depth to keep tree construction strictly bounded.
pub const MAX_BSP_DEPTH: usize = 48;

const PLANE_EPS: f64 = 1e-5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CsgOp {
    Union,
    Subtract,
    Intersect,
}

impl CsgOp {
    pub(crate) fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "union" | "add" => Ok(Self::Union),
            "subtract" | "difference" | "cut" => Ok(Self::Subtract),
            "intersect" | "intersection" => Ok(Self::Intersect),
            other => Err(format!(
                "unsupported CSG op `{other}` (expected union, subtract, intersect)"
            )),
        }
    }
}

#[inline]
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize(v: [f64; 3]) -> Option<[f64; 3]> {
    let len = dot(v, v).sqrt();
    if len <= 1e-12 || !len.is_finite() {
        None
    } else {
        Some([v[0] / len, v[1] / len, v[2] / len])
    }
}

#[derive(Debug, Clone, Copy)]
struct Plane {
    normal: [f64; 3],
    w: f64,
}

impl Plane {
    fn from_points(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<Self> {
        let normal = normalize(cross(sub(b, a), sub(c, a)))?;
        Some(Self {
            normal,
            w: dot(normal, a),
        })
    }

    fn flip(&mut self) {
        self.normal = [-self.normal[0], -self.normal[1], -self.normal[2]];
        self.w = -self.w;
    }

    fn split_polygon(
        &self,
        polygon: Polygon,
        coplanar_target: Option<&mut Vec<Polygon>>,
        front: &mut Vec<Polygon>,
        back: &mut Vec<Polygon>,
    ) {
        const COPLANAR: u8 = 0;
        const FRONT: u8 = 1;
        const BACK: u8 = 2;
        const SPANNING: u8 = 3;

        let mut poly_type = COPLANAR;
        let mut types = Vec::with_capacity(polygon.verts.len());
        for &v in &polygon.verts {
            let t = dot(self.normal, v) - self.w;
            let vt = if t < -PLANE_EPS {
                BACK
            } else if t > PLANE_EPS {
                FRONT
            } else {
                COPLANAR
            };
            poly_type |= vt;
            types.push(vt);
        }

        match poly_type {
            COPLANAR => {
                if let Some(target) = coplanar_target {
                    target.push(polygon);
                } else if dot(self.normal, polygon.plane.normal) > 0.0 {
                    front.push(polygon);
                } else {
                    back.push(polygon);
                }
            }
            FRONT => front.push(polygon),
            BACK => back.push(polygon),
            SPANNING => {
                let mut f_verts = Vec::new();
                let mut b_verts = Vec::new();
                let n = polygon.verts.len();
                for i in 0..n {
                    let j = (i + 1) % n;
                    let ti = types[i];
                    let tj = types[j];
                    let vi = polygon.verts[i];
                    let vj = polygon.verts[j];
                    if ti != BACK {
                        f_verts.push(vi);
                    }
                    if ti != FRONT {
                        b_verts.push(vi);
                    }
                    if (ti | tj) == SPANNING {
                        let denom = dot(self.normal, sub(vj, vi));
                        if denom.abs() > 1e-12 {
                            let t = ((self.w - dot(self.normal, vi)) / denom).clamp(0.0, 1.0);
                            let mid = add(vi, scale(sub(vj, vi), t));
                            f_verts.push(mid);
                            b_verts.push(mid);
                        }
                    }
                }
                if f_verts.len() >= 3 {
                    front.push(Polygon {
                        verts: f_verts,
                        plane: polygon.plane,
                    });
                }
                if b_verts.len() >= 3 {
                    back.push(Polygon {
                        verts: b_verts,
                        plane: polygon.plane,
                    });
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
struct Polygon {
    verts: Vec<[f64; 3]>,
    plane: Plane,
}

impl Polygon {
    fn flip(&mut self) {
        self.verts.reverse();
        self.plane.flip();
    }
}

#[derive(Debug, Default)]
struct BspNode {
    plane: Option<Plane>,
    front: Option<Box<BspNode>>,
    back: Option<Box<BspNode>>,
    polygons: Vec<Polygon>,
}

impl BspNode {
    fn build(&mut self, polygons: Vec<Polygon>, depth: usize, budget: &mut usize) {
        if polygons.is_empty() || *budget == 0 {
            return;
        }
        if depth >= MAX_BSP_DEPTH {
            let take = polygons.len().min(*budget);
            *budget = budget.saturating_sub(take);
            self.polygons.extend(polygons.into_iter().take(take));
            return;
        }
        let plane = match self.plane {
            Some(p) => p,
            None => {
                let p = polygons[0].plane;
                self.plane = Some(p);
                p
            }
        };
        let mut front = Vec::new();
        let mut back = Vec::new();
        for poly in polygons {
            if *budget == 0 {
                break;
            }
            plane.split_polygon(poly, Some(&mut self.polygons), &mut front, &mut back);
            *budget = budget.saturating_sub(1);
        }
        if !front.is_empty() && *budget > 0 {
            self.front
                .get_or_insert_with(|| Box::new(BspNode::default()))
                .build(front, depth + 1, budget);
        }
        if !back.is_empty() && *budget > 0 {
            self.back
                .get_or_insert_with(|| Box::new(BspNode::default()))
                .build(back, depth + 1, budget);
        }
    }

    fn invert(&mut self) {
        for p in &mut self.polygons {
            p.flip();
        }
        if let Some(plane) = &mut self.plane {
            plane.flip();
        }
        if let Some(front) = &mut self.front {
            front.invert();
        }
        if let Some(back) = &mut self.back {
            back.invert();
        }
        std::mem::swap(&mut self.front, &mut self.back);
    }

    fn clip_polygons(&self, polygons: Vec<Polygon>, budget: &mut usize) -> Vec<Polygon> {
        let Some(plane) = self.plane else {
            return polygons;
        };
        if *budget == 0 {
            return Vec::new();
        }
        let mut front = Vec::new();
        let mut back = Vec::new();
        for poly in polygons {
            if *budget == 0 {
                break;
            }
            plane.split_polygon(poly, None, &mut front, &mut back);
            *budget = budget.saturating_sub(1);
        }
        let mut out = if let Some(fnode) = &self.front {
            fnode.clip_polygons(front, budget)
        } else {
            front
        };
        if let Some(bnode) = &self.back {
            out.extend(bnode.clip_polygons(back, budget));
        }
        out
    }

    fn clip_to(&mut self, other: &BspNode, budget: &mut usize) {
        let polys = std::mem::take(&mut self.polygons);
        self.polygons = other.clip_polygons(polys, budget);
        if let Some(front) = &mut self.front {
            front.clip_to(other, budget);
        }
        if let Some(back) = &mut self.back {
            back.clip_to(other, budget);
        }
    }

    fn all_polygons(&self, out: &mut Vec<Polygon>) {
        out.extend(self.polygons.iter().cloned());
        if let Some(front) = &self.front {
            front.all_polygons(out);
        }
        if let Some(back) = &self.back {
            back.all_polygons(out);
        }
    }
}

fn mesh_to_polygons(
    source: &MeshSource3d,
    offset: [f64; 3],
    scl: [f64; 3],
) -> Result<Vec<Polygon>, String> {
    let generated = generate_mesh(source, &SourceLimits3d::default(), 16 * 1024 * 1024, "csg")
        .map_err(|e| format!("CSG mesh generation failed: {e}"))?;
    let tris = generated.triangles();
    let verts = generated.vertices();
    if tris.len() > MAX_CSG_INPUT_TRIS {
        return Err(format!(
            "CSG operand has {} triangles, exceeding limit {MAX_CSG_INPUT_TRIS}",
            tris.len()
        ));
    }
    let invert_winding = (scl[0] * scl[1] * scl[2]) < 0.0;
    let mut polys = Vec::with_capacity(tris.len());
    for tri in tris {
        let transform_pt = |idx: u32| -> [f64; 3] {
            let p = verts[idx as usize].position;
            [
                p[0] * scl[0] + offset[0],
                p[1] * scl[1] + offset[1],
                p[2] * scl[2] + offset[2],
            ]
        };
        let a = transform_pt(tri[0]);
        let (b, c) = if invert_winding {
            (transform_pt(tri[2]), transform_pt(tri[1]))
        } else {
            (transform_pt(tri[1]), transform_pt(tri[2]))
        };
        if let Some(plane) = Plane::from_points(a, b, c) {
            polys.push(Polygon {
                verts: vec![a, b, c],
                plane,
            });
        }
    }
    Ok(polys)
}

/// Apply a budgeted polyhedral BSP CSG boolean operation (`Union`, `Subtract`, `Intersect`)
/// between `base` and a positioned/scaled `tool` mesh, returning a valid `MeshSource3d::Indexed`.
pub(crate) fn apply_csg(
    base: &MeshSource3d,
    tool: &MeshSource3d,
    tool_offset: [f64; 3],
    tool_scale: [f64; 3],
    op: CsgOp,
) -> Result<MeshSource3d, String> {
    let polys_a = mesh_to_polygons(base, [0.0; 3], [1.0; 3])?;
    let polys_b = mesh_to_polygons(tool, tool_offset, tool_scale)?;
    if polys_a.is_empty() || polys_b.is_empty() {
        return Err("CSG operands must produce non-empty closed meshes".to_owned());
    }

    let mut budget = MAX_CSG_POLYGONS * 4;
    let mut a = BspNode::default();
    let mut b = BspNode::default();
    a.build(polys_a, 0, &mut budget);
    b.build(polys_b, 0, &mut budget);

    match op {
        CsgOp::Union => {
            a.clip_to(&b, &mut budget);
            b.clip_to(&a, &mut budget);
            b.invert();
            b.clip_to(&a, &mut budget);
            b.invert();
            let mut b_polys = Vec::new();
            b.all_polygons(&mut b_polys);
            a.build(b_polys, 0, &mut budget);
        }
        CsgOp::Subtract => {
            a.invert();
            a.clip_to(&b, &mut budget);
            b.clip_to(&a, &mut budget);
            b.invert();
            b.clip_to(&a, &mut budget);
            b.invert();
            let mut b_polys = Vec::new();
            b.all_polygons(&mut b_polys);
            a.build(b_polys, 0, &mut budget);
            a.invert();
        }
        CsgOp::Intersect => {
            a.invert();
            b.clip_to(&a, &mut budget);
            b.invert();
            a.clip_to(&b, &mut budget);
            b.clip_to(&a, &mut budget);
            let mut b_polys = Vec::new();
            b.all_polygons(&mut b_polys);
            a.build(b_polys, 0, &mut budget);
            a.invert();
        }
    }

    let mut result_polys = Vec::new();
    a.all_polygons(&mut result_polys);

    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for poly in result_polys {
        if poly.verts.len() < 3 {
            continue;
        }
        let n = poly.plane.normal;
        for i in 1..(poly.verts.len() - 1) {
            if triangles.len() >= MAX_CSG_POLYGONS {
                return Err(format!(
                    "CSG result exceeded maximum triangle budget ({MAX_CSG_POLYGONS})"
                ));
            }
            let p0 = poly.verts[0];
            let p1 = poly.verts[i];
            let p2 = poly.verts[i + 1];
            // Skip sliver triangles whose area is near zero.
            let area2 = cross(sub(p1, p0), sub(p2, p0));
            if dot(area2, area2) <= 1e-14 {
                continue;
            }
            let base_idx = vertices.len() as u32;
            for p in [p0, p1, p2] {
                vertices.push(Vertex3d {
                    position: p,
                    normal: n,
                    color: [1.0, 1.0, 1.0, 1.0],
                });
            }
            triangles.push([base_idx, base_idx + 1, base_idx + 2]);
        }
    }

    if triangles.is_empty() {
        return Err("CSG boolean produced an empty mesh".to_owned());
    }
    Ok(MeshSource3d::Indexed {
        vertices,
        triangles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_subtract_cylinder_creates_valid_holed_mesh() {
        let wall = MeshSource3d::Box {
            size: [2.0, 2.0, 0.5],
        };
        let hole = MeshSource3d::Cylinder {
            radius_bottom: 0.45,
            radius_top: 0.45,
            height: 1.5,
            radial_segments: 12,
        };
        let res = apply_csg(&wall, &hole, [0.0, 0.0, 0.0], [1.0; 3], CsgOp::Subtract).unwrap();
        let MeshSource3d::Indexed {
            vertices,
            triangles,
        } = res
        else {
            panic!("expected indexed mesh");
        };
        assert!(
            triangles.len() > 24,
            "expected cut mesh to have >24 tris, got {}",
            triangles.len()
        );
        for v in &vertices {
            let len = (v.normal[0].powi(2) + v.normal[1].powi(2) + v.normal[2].powi(2)).sqrt();
            assert!((len - 1.0).abs() < 1e-4, "non-unit normal: {:?}", v.normal);
        }
    }

    #[test]
    fn union_and_intersect_produce_valid_solids() {
        let a = MeshSource3d::Box {
            size: [1.0, 1.0, 1.0],
        };
        let b = MeshSource3d::Box {
            size: [1.0, 1.0, 1.0],
        };
        let u = apply_csg(&a, &b, [0.4, 0.0, 0.0], [1.0; 3], CsgOp::Union).unwrap();
        let i = apply_csg(&a, &b, [0.4, 0.0, 0.0], [1.0; 3], CsgOp::Intersect).unwrap();
        let MeshSource3d::Indexed { triangles: ut, .. } = u else {
            panic!("expected indexed union");
        };
        let MeshSource3d::Indexed { triangles: it, .. } = i else {
            panic!("expected indexed intersect");
        };
        assert!(ut.len() >= 12);
        assert!(it.len() >= 12);
    }
}
