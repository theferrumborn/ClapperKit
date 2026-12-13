//! Bounded source-space mesh generation for native 3D preparation.
// Geometry retains f64 coordinates until checked renderer preparation.
use rve_core::math3d::Mat4;
use rve_core::math3d::Vec3;
use rve_core::skinning::{SkinVertex, skin_vertex};
use rve_scene::scene3d::{MeshSource3d, SourceError3d, SourceLimits3d, admit_mesh_source};
use std::mem::size_of;

type Result3d<T> = Result<T, SourceError3d>;
const WHITE: [f32; 4] = [1.0; 4];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshVertex3d {
    pub position: [f64; 3],
    pub normal: [f64; 3],
    // Authored straight encoded-sRGB values; generic preparation performs any color conversion.
    pub color: [f32; 4],
}

#[derive(Debug)]
pub struct GeneratedMesh3d {
    // Read-only access prevents a caller from invalidating this object's capacity receipt.
    vertices: Vec<MeshVertex3d>,
    triangles: Vec<[u32; 3]>,
    vertex_count: u64,
    triangle_count: u64,
    actual_owned_bytes: u64,
}

impl GeneratedMesh3d {
    pub fn vertices(&self) -> &[MeshVertex3d] {
        &self.vertices
    }
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }
    pub fn counts(&self) -> (u64, u64) {
        (self.vertex_count, self.triangle_count)
    }
    pub fn capacities(&self) -> (usize, usize) {
        (self.vertices.capacity(), self.triangles.capacity())
    }
    pub fn actual_owned_bytes(&self) -> u64 {
        self.actual_owned_bytes
    }
}

fn mesh_error(path: &str, message: impl Into<String>) -> SourceError3d {
    SourceError3d {
        path: path.into(),
        message: message.into(),
    }
}

fn storage_bytes(vertices: u64, triangles: u64, path: &str) -> Result3d<u64> {
    // The receipt includes this owner header and reported Vec capacities, not allocator/Arc overhead.
    vertices
        .checked_mul(size_of::<MeshVertex3d>() as u64)
        .and_then(|n| {
            triangles
                .checked_mul(size_of::<[u32; 3]>() as u64)
                .and_then(|m| n.checked_add(m))
        })
        .and_then(|n| n.checked_add(size_of::<GeneratedMesh3d>() as u64))
        .ok_or_else(|| mesh_error(path, "mesh storage arithmetic overflow"))
}

fn vertex(
    position: [f64; 3],
    normal: [f64; 3],
    color: [f32; 4],
    path: &str,
) -> Result3d<MeshVertex3d> {
    // Preserve the admitted position/color values and normalize normals through the shared core math.
    Vec3::new(position).map_err(|e| mesh_error(path, format!("mesh position: {e}")))?;
    let normal = Vec3::new(normal)
        .and_then(Vec3::normalized)
        .map_err(|e| mesh_error(path, format!("mesh normal: {e}")))?
        .to_array();
    Ok(MeshVertex3d {
        position,
        normal,
        color,
    })
}

struct Builder<'a> {
    vertices: Vec<MeshVertex3d>,
    triangles: Vec<[u32; 3]>,
    expected: (usize, usize),
    budget: u64,
    path: &'a str,
}

impl<'a> Builder<'a> {
    fn new(vertices: u64, triangles: u64, budget: u64, path: &'a str) -> Result3d<Self> {
        if storage_bytes(vertices, triangles, path)? > budget {
            return Err(mesh_error(
                path,
                "mesh owned-byte budget exceeded before vector reservation",
            ));
        }
        let expected = (
            usize::try_from(vertices)
                .map_err(|_| mesh_error(path, "vertex count exceeds usize"))?,
            usize::try_from(triangles)
                .map_err(|_| mesh_error(path, "triangle count exceeds usize"))?,
        );
        let mut vertex_data = Vec::new();
        vertex_data
            .try_reserve_exact(expected.0)
            .map_err(|e| mesh_error(path, format!("mesh vertex reservation: {e}")))?;
        let vertex_capacity = u64::try_from(vertex_data.capacity())
            .map_err(|_| mesh_error(path, "vertex capacity exceeds u64"))?;
        // Check any extra capacity before asking for the other vector's storage.
        if storage_bytes(vertex_capacity, triangles, path)? > budget {
            return Err(mesh_error(
                path,
                "actual vertex capacity exceeds mesh owned-byte budget",
            ));
        }
        let mut triangle_data = Vec::new();
        triangle_data
            .try_reserve_exact(expected.1)
            .map_err(|e| mesh_error(path, format!("mesh triangle reservation: {e}")))?;
        let triangle_capacity = u64::try_from(triangle_data.capacity())
            .map_err(|_| mesh_error(path, "triangle capacity exceeds u64"))?;
        if storage_bytes(vertex_capacity, triangle_capacity, path)? > budget {
            return Err(mesh_error(
                path,
                "actual vector capacities exceed mesh owned-byte budget",
            ));
        }
        Ok(Self {
            vertices: vertex_data,
            triangles: triangle_data,
            expected,
            budget,
            path,
        })
    }

    fn push_vertex(&mut self, value: MeshVertex3d) -> Result3d<u32> {
        if self.vertices.len() >= self.expected.0 {
            return Err(mesh_error(
                self.path,
                "generated vertex count exceeds source admission",
            ));
        }
        let index = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "mesh index exceeds u32"))?;
        self.vertices.push(value);
        Ok(index)
    }

    fn push_triangle(&mut self, value: [u32; 3]) -> Result3d<()> {
        if self.triangles.len() >= self.expected.1
            || value.iter().any(|i| match usize::try_from(*i) {
                Ok(index) => index >= self.vertices.len(),
                Err(_) => true,
            })
        {
            return Err(mesh_error(
                self.path,
                "generated triangle count or index differs from admission",
            ));
        }
        self.triangles.push(value);
        Ok(())
    }

    fn quad(&mut self, positions: [[f64; 3]; 4], normal: [f64; 3]) -> Result3d<()> {
        let mut indices = [0; 4];
        for (index, position) in indices.iter_mut().zip(positions) {
            *index = self.push_vertex(vertex(position, normal, WHITE, self.path)?)?;
        }
        self.push_triangle([indices[0], indices[1], indices[2]])?;
        self.push_triangle([indices[0], indices[2], indices[3]])
    }

    fn sphere(&mut self, radius: f64, longitudes: u32, latitudes: u32) -> Result3d<()> {
        self.push_vertex(vertex(
            [0.0, radius, 0.0],
            [0.0, 1.0, 0.0],
            WHITE,
            self.path,
        )?)?;
        self.push_vertex(vertex(
            [0.0, -radius, 0.0],
            [0.0, -1.0, 0.0],
            WHITE,
            self.path,
        )?)?;
        for latitude in 1..latitudes {
            let theta = std::f64::consts::PI * f64::from(latitude) / f64::from(latitudes);
            let (sine, cosine) = theta.sin_cos();
            let start = self.vertices.len();
            for longitude in 0..longitudes {
                let phi = std::f64::consts::TAU * f64::from(longitude) / f64::from(longitudes);
                let (sin_phi, cos_phi) = phi.sin_cos();
                let normal = Vec3::new([sine * cos_phi, cosine, sine * sin_phi])
                    .and_then(Vec3::normalized)
                    .map_err(|e| mesh_error(self.path, format!("sphere normal: {e}")))?;
                let position = normal
                    .checked_scale(radius)
                    .map_err(|e| mesh_error(self.path, format!("sphere position: {e}")))?
                    .to_array();
                self.push_vertex(MeshVertex3d {
                    position,
                    normal: normal.to_array(),
                    color: WHITE,
                })?;
            }
            // Copy the first ring vertex, rather than evaluating trig at 2π and leaving a tiny seam.
            let seam = self
                .vertices
                .get(start)
                .copied()
                .ok_or_else(|| mesh_error(self.path, "sphere ring is empty"))?;
            self.push_vertex(seam)?;
        }
        let stride = longitudes
            .checked_add(1)
            .ok_or_else(|| mesh_error(self.path, "sphere stride overflow"))?;
        let ring = |row: u32, column: u32| {
            row.checked_mul(stride)
                .and_then(|n| n.checked_add(column))
                .and_then(|n| n.checked_add(2))
                .ok_or_else(|| mesh_error(self.path, "sphere index overflow"))
        };
        let last = latitudes
            .checked_sub(2)
            .ok_or_else(|| mesh_error(self.path, "sphere latitude admission mismatch"))?;
        for longitude in 0..longitudes {
            self.push_triangle([0, ring(0, longitude + 1)?, ring(0, longitude)?])?;
        }
        for row in 0..last {
            for longitude in 0..longitudes {
                let (a, b, c, d) = (
                    ring(row, longitude)?,
                    ring(row, longitude + 1)?,
                    ring(row + 1, longitude)?,
                    ring(row + 1, longitude + 1)?,
                );
                self.push_triangle([a, b, c])?;
                self.push_triangle([b, d, c])?;
            }
        }
        for longitude in 0..longitudes {
            self.push_triangle([1, ring(last, longitude)?, ring(last, longitude + 1)?])?;
        }
        Ok(())
    }

    fn cylinder(
        &mut self,
        radius_top: f64,
        radius_bottom: f64,
        height: f64,
        radial_segments: u32,
    ) -> Result3d<()> {
        let half_h = height * 0.5;
        let slope = (radius_bottom - radius_top) / height;
        let n = radial_segments;
        // Side wall: top ring (row 0) and bottom ring (row 1), seam-duplicated at col == n.
        let side_base = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "cylinder index overflow"))?;
        for (row_y, row_r) in [(half_h, radius_top), (-half_h, radius_bottom)] {
            let start = self.vertices.len();
            for col in 0..n {
                let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
                let (sin_phi, cos_phi) = phi.sin_cos();
                let normal = Vec3::new([cos_phi, slope, sin_phi])
                    .and_then(Vec3::normalized)
                    .map_err(|e| mesh_error(self.path, format!("cylinder normal: {e}")))?
                    .to_array();
                self.push_vertex(MeshVertex3d {
                    position: [row_r * cos_phi, row_y, row_r * sin_phi],
                    normal,
                    color: WHITE,
                })?;
            }
            let seam = self
                .vertices
                .get(start)
                .copied()
                .ok_or_else(|| mesh_error(self.path, "cylinder ring is empty"))?;
            self.push_vertex(seam)?;
        }
        let stride = n + 1;
        for col in 0..n {
            let a = side_base + col;
            let b = side_base + col + 1;
            let c = side_base + stride + col;
            let d = side_base + stride + col + 1;
            self.push_triangle([a, b, c])?;
            self.push_triangle([b, d, c])?;
        }
        if radius_top > 0.0 {
            let center = self.push_vertex(vertex(
                [0.0, half_h, 0.0],
                [0.0, 1.0, 0.0],
                WHITE,
                self.path,
            )?)?;
            let rim_base = u32::try_from(self.vertices.len())
                .map_err(|_| mesh_error(self.path, "cylinder cap index overflow"))?;
            for col in 0..n {
                let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
                let (sin_phi, cos_phi) = phi.sin_cos();
                self.push_vertex(vertex(
                    [radius_top * cos_phi, half_h, radius_top * sin_phi],
                    [0.0, 1.0, 0.0],
                    WHITE,
                    self.path,
                )?)?;
            }
            for col in 0..n {
                let next = (col + 1) % n;
                self.push_triangle([center, rim_base + next, rim_base + col])?;
            }
        }
        if radius_bottom > 0.0 {
            let center = self.push_vertex(vertex(
                [0.0, -half_h, 0.0],
                [0.0, -1.0, 0.0],
                WHITE,
                self.path,
            )?)?;
            let rim_base = u32::try_from(self.vertices.len())
                .map_err(|_| mesh_error(self.path, "cylinder cap index overflow"))?;
            for col in 0..n {
                let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
                let (sin_phi, cos_phi) = phi.sin_cos();
                self.push_vertex(vertex(
                    [radius_bottom * cos_phi, -half_h, radius_bottom * sin_phi],
                    [0.0, -1.0, 0.0],
                    WHITE,
                    self.path,
                )?)?;
            }
            for col in 0..n {
                let next = (col + 1) % n;
                self.push_triangle([center, rim_base + col, rim_base + next])?;
            }
        }
        Ok(())
    }

    fn torus(
        &mut self,
        major_radius: f64,
        minor_radius: f64,
        major_segments: u32,
        minor_segments: u32,
    ) -> Result3d<()> {
        let base = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "torus index overflow"))?;
        let stride = minor_segments + 1;
        for i in 0..=major_segments {
            let u = if i == major_segments {
                0.0
            } else {
                std::f64::consts::TAU * f64::from(i) / f64::from(major_segments)
            };
            let (sin_u, cos_u) = u.sin_cos();
            for j in 0..=minor_segments {
                let v = if j == minor_segments {
                    0.0
                } else {
                    std::f64::consts::TAU * f64::from(j) / f64::from(minor_segments)
                };
                let (sin_v, cos_v) = v.sin_cos();
                let ring_r = major_radius + minor_radius * cos_v;
                let position = [ring_r * cos_u, minor_radius * sin_v, ring_r * sin_u];
                let normal = [cos_v * cos_u, sin_v, cos_v * sin_u];
                self.push_vertex(vertex(position, normal, WHITE, self.path)?)?;
            }
        }
        for i in 0..major_segments {
            for j in 0..minor_segments {
                let a = base + i * stride + j;
                let b = base + (i + 1) * stride + j;
                let c = base + i * stride + (j + 1);
                let d = base + (i + 1) * stride + (j + 1);
                self.push_triangle([a, c, b])?;
                self.push_triangle([c, d, b])?;
            }
        }
        Ok(())
    }

    fn capsule(
        &mut self,
        radius: f64,
        cylinder_height: f64,
        radial_segments: u32,
        rings: u32,
    ) -> Result3d<()> {
        let half_h = cylinder_height * 0.5;
        let n = radial_segments;
        self.push_vertex(vertex(
            [0.0, half_h + radius, 0.0],
            [0.0, 1.0, 0.0],
            WHITE,
            self.path,
        )?)?;
        self.push_vertex(vertex(
            [0.0, -(half_h + radius), 0.0],
            [0.0, -1.0, 0.0],
            WHITE,
            self.path,
        )?)?;
        // Top hemisphere rings (1..=rings) then bottom hemisphere rings (0..rings).
        let total_rings = 2 * rings;
        for ring_idx in 0..total_rings {
            let (ring_y, ring_r, ny, nr) = if ring_idx < rings {
                let k = ring_idx + 1;
                let theta = std::f64::consts::FRAC_PI_2 * f64::from(k) / f64::from(rings);
                let (sin_t, cos_t) = theta.sin_cos();
                (half_h + radius * cos_t, radius * sin_t, cos_t, sin_t)
            } else {
                let k = ring_idx - rings;
                let alpha = std::f64::consts::FRAC_PI_2 * f64::from(k) / f64::from(rings);
                let (sin_a, cos_a) = alpha.sin_cos();
                (-half_h - radius * sin_a, radius * cos_a, -sin_a, cos_a)
            };
            let start = self.vertices.len();
            for col in 0..n {
                let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
                let (sin_phi, cos_phi) = phi.sin_cos();
                let normal = Vec3::new([nr * cos_phi, ny, nr * sin_phi])
                    .and_then(Vec3::normalized)
                    .map_err(|e| mesh_error(self.path, format!("capsule normal: {e}")))?
                    .to_array();
                self.push_vertex(MeshVertex3d {
                    position: [ring_r * cos_phi, ring_y, ring_r * sin_phi],
                    normal,
                    color: WHITE,
                })?;
            }
            let seam = self
                .vertices
                .get(start)
                .copied()
                .ok_or_else(|| mesh_error(self.path, "capsule ring is empty"))?;
            self.push_vertex(seam)?;
        }
        let stride = n + 1;
        let ring = |row: u32, col: u32| -> u32 { 2 + row * stride + col };
        for col in 0..n {
            self.push_triangle([0, ring(0, col + 1), ring(0, col)])?;
        }
        for row in 0..(total_rings - 1) {
            for col in 0..n {
                let (a, b, c, d) = (
                    ring(row, col),
                    ring(row, col + 1),
                    ring(row + 1, col),
                    ring(row + 1, col + 1),
                );
                self.push_triangle([a, b, c])?;
                self.push_triangle([b, d, c])?;
            }
        }
        let last = total_rings - 1;
        for col in 0..n {
            self.push_triangle([1, ring(last, col), ring(last, col + 1)])?;
        }
        Ok(())
    }

    fn revolve(&mut self, profile: &[[f64; 2]], radial_segments: u32) -> Result3d<()> {
        let n = radial_segments;
        let count = profile.len();
        let top_to_bottom = profile[count - 1][1] < profile[0][1];
        let sign = if top_to_bottom { -1.0 } else { 1.0 };
        let base = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "revolve index overflow"))?;
        for (p, &[r, y]) in profile.iter().enumerate() {
            let prev = profile[p.saturating_sub(1)];
            let next = profile[(p + 1).min(count - 1)];
            let dr = next[0] - prev[0];
            let dy = next[1] - prev[1];
            let (nr, ny) = if dr * dr + dy * dy > 1e-18 {
                (sign * dy, -sign * dr)
            } else {
                (1.0, 0.0)
            };
            let start = self.vertices.len();
            for col in 0..n {
                let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
                let (sin_phi, cos_phi) = phi.sin_cos();
                let normal = Vec3::new([nr * cos_phi, ny, nr * sin_phi])
                    .and_then(Vec3::normalized)
                    .map_err(|e| mesh_error(self.path, format!("revolve normal: {e}")))?
                    .to_array();
                self.push_vertex(MeshVertex3d {
                    position: [r * cos_phi, y, r * sin_phi],
                    normal,
                    color: WHITE,
                })?;
            }
            let seam = self
                .vertices
                .get(start)
                .copied()
                .ok_or_else(|| mesh_error(self.path, "revolve ring is empty"))?;
            self.push_vertex(seam)?;
        }
        let stride = n + 1;
        for p in 0..(count as u32 - 1) {
            for col in 0..n {
                let a = base + p * stride + col;
                let b = base + p * stride + col + 1;
                let c = base + (p + 1) * stride + col;
                let d = base + (p + 1) * stride + col + 1;
                if top_to_bottom {
                    self.push_triangle([a, b, c])?;
                    self.push_triangle([b, d, c])?;
                } else {
                    self.push_triangle([a, c, b])?;
                    self.push_triangle([b, c, d])?;
                }
            }
        }
        Ok(())
    }

    fn bevel_box(&mut self, size: [f64; 3], bevel: f64, segments: u32) -> Result3d<()> {
        let half = size.map(|v| v * 0.5);
        let inner = half.map(|h| (h - bevel).max(0.0));
        let res = 2 * segments + 1;
        let stride = res + 1;

        // Helper mapping grid index i in 0..=res to a coordinate in [-half_axis, +half_axis]
        // with `segments` subdivisions on each bevel margin and one flat interior span.
        let axis_coord = |i: u32, h: f64, inn: f64| -> f64 {
            if i <= segments {
                let t = f64::from(i) / f64::from(segments);
                -h + t * (h - inn)
            } else {
                let t = f64::from(i - (segments + 1)) / f64::from(segments);
                inn + t * (h - inn)
            }
        };

        // Six faces defined by (face_normal, u_axis, v_axis) where u × v = face_normal (CCW outward).
        let faces: [([f64; 3], [f64; 3], [f64; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ];

        for (n_dir, u_dir, v_dir) in faces {
            let base = u32::try_from(self.vertices.len())
                .map_err(|_| mesh_error(self.path, "bevel_box index overflow"))?;
            let u_axis = u_dir.iter().position(|&c| c != 0.0).unwrap_or(0);
            let v_axis = v_dir.iter().position(|&c| c != 0.0).unwrap_or(1);
            let n_axis = n_dir.iter().position(|&c| c != 0.0).unwrap_or(2);
            for iv in 0..=res {
                let cv = axis_coord(iv, half[v_axis], inner[v_axis]);
                for iu in 0..=res {
                    let cu = axis_coord(iu, half[u_axis], inner[u_axis]);
                    let mut p = [0.0_f64; 3];
                    for k in 0..3 {
                        p[k] = n_dir[k] * half[n_axis] + u_dir[k] * cu + v_dir[k] * cv;
                    }
                    let clamped = [
                        p[0].clamp(-inner[0], inner[0]),
                        p[1].clamp(-inner[1], inner[1]),
                        p[2].clamp(-inner[2], inner[2]),
                    ];
                    let off = [p[0] - clamped[0], p[1] - clamped[1], p[2] - clamped[2]];
                    let len = (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt();
                    let (pos, normal) = if len > 1e-12 {
                        let inv = 1.0 / len;
                        let n = [off[0] * inv, off[1] * inv, off[2] * inv];
                        (
                            [
                                clamped[0] + n[0] * bevel,
                                clamped[1] + n[1] * bevel,
                                clamped[2] + n[2] * bevel,
                            ],
                            n,
                        )
                    } else {
                        (p, n_dir)
                    };
                    self.push_vertex(vertex(pos, normal, WHITE, self.path)?)?;
                }
            }
            for iv in 0..res {
                for iu in 0..res {
                    let a = base + iv * stride + iu;
                    let b = a + 1;
                    let c = base + (iv + 1) * stride + iu;
                    let d = c + 1;
                    self.push_triangle([a, b, d])?;
                    self.push_triangle([a, d, c])?;
                }
            }
        }
        Ok(())
    }

    fn sweep(&mut self, pts: &[[f64; 3]], radius: f64, radial_segments: u32) -> Result3d<()> {
        let count = pts.len();
        let n = radial_segments;
        let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let norm_or = |v: [f64; 3], fallback: [f64; 3]| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if l > 1e-12 {
                [v[0] / l, v[1] / l, v[2] / l]
            } else {
                fallback
            }
        };

        // Compute per-point tangents and parallel-transport (rotation-minimizing) frames.
        let mut tangents = Vec::with_capacity(count);
        for i in 0..count {
            let prev = pts[i.saturating_sub(1)];
            let next = pts[(i + 1).min(count - 1)];
            tangents.push(norm_or(sub(next, prev), [0.0, 1.0, 0.0]));
        }
        let mut normals = Vec::with_capacity(count);
        let mut binormals = Vec::with_capacity(count);
        let ref_up = if tangents[0][1].abs() < 0.9 {
            [0.0, 1.0, 0.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let mut cur_n = norm_or(cross(tangents[0], ref_up), [1.0, 0.0, 0.0]);
        for &t in &tangents {
            // Project previous normal orthogonal to current tangent.
            let proj = dot(cur_n, t);
            let orth = [
                cur_n[0] - t[0] * proj,
                cur_n[1] - t[1] * proj,
                cur_n[2] - t[2] * proj,
            ];
            cur_n = norm_or(orth, cur_n);
            let cur_b = norm_or(cross(t, cur_n), [0.0, 0.0, 1.0]);
            normals.push(cur_n);
            binormals.push(cur_b);
        }

        let side_base = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "sweep index overflow"))?;
        for i in 0..count {
            let c = pts[i];
            let nr = normals[i];
            let bn = binormals[i];
            let start = self.vertices.len();
            for col in 0..n {
                let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
                let (sin_p, cos_p) = phi.sin_cos();
                let rad = norm_or(
                    [
                        nr[0] * cos_p + bn[0] * sin_p,
                        nr[1] * cos_p + bn[1] * sin_p,
                        nr[2] * cos_p + bn[2] * sin_p,
                    ],
                    nr,
                );
                let pos = [
                    c[0] + rad[0] * radius,
                    c[1] + rad[1] * radius,
                    c[2] + rad[2] * radius,
                ];
                self.push_vertex(vertex(pos, rad, WHITE, self.path)?)?;
            }
            let seam = self
                .vertices
                .get(start)
                .copied()
                .ok_or_else(|| mesh_error(self.path, "sweep ring is empty"))?;
            self.push_vertex(seam)?;
        }
        let stride = n + 1;
        for i in 0..(count as u32 - 1) {
            for col in 0..n {
                let a = side_base + i * stride + col;
                let b = a + 1;
                let c = side_base + (i + 1) * stride + col;
                let d = c + 1;
                self.push_triangle([a, c, b])?;
                self.push_triangle([b, c, d])?;
            }
        }

        // Start cap (-tangent[0]) and end cap (+tangent[last]).
        let start_n = [-tangents[0][0], -tangents[0][1], -tangents[0][2]];
        let start_center = self.push_vertex(vertex(pts[0], start_n, WHITE, self.path)?)?;
        let start_rim = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "sweep cap index overflow"))?;
        for col in 0..n {
            let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
            let (sin_p, cos_p) = phi.sin_cos();
            let pos = [
                pts[0][0] + (normals[0][0] * cos_p + binormals[0][0] * sin_p) * radius,
                pts[0][1] + (normals[0][1] * cos_p + binormals[0][1] * sin_p) * radius,
                pts[0][2] + (normals[0][2] * cos_p + binormals[0][2] * sin_p) * radius,
            ];
            self.push_vertex(vertex(pos, start_n, WHITE, self.path)?)?;
        }
        for col in 0..n {
            let next = (col + 1) % n;
            self.push_triangle([start_center, start_rim + next, start_rim + col])?;
        }

        let last = count - 1;
        let end_n = tangents[last];
        let end_center = self.push_vertex(vertex(pts[last], end_n, WHITE, self.path)?)?;
        let end_rim = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "sweep cap index overflow"))?;
        for col in 0..n {
            let phi = std::f64::consts::TAU * f64::from(col) / f64::from(n);
            let (sin_p, cos_p) = phi.sin_cos();
            let pos = [
                pts[last][0] + (normals[last][0] * cos_p + binormals[last][0] * sin_p) * radius,
                pts[last][1] + (normals[last][1] * cos_p + binormals[last][1] * sin_p) * radius,
                pts[last][2] + (normals[last][2] * cos_p + binormals[last][2] * sin_p) * radius,
            ];
            self.push_vertex(vertex(pos, end_n, WHITE, self.path)?)?;
        }
        for col in 0..n {
            let next = (col + 1) % n;
            self.push_triangle([end_center, end_rim + col, end_rim + next])?;
        }
        Ok(())
    }

    fn loft(&mut self, rings: &[Vec<[f64; 3]>]) -> Result3d<()> {
        let r_count = rings.len();
        let m = rings[0].len();
        let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let base = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "loft index overflow"))?;
        for r in 0..r_count {
            let start = self.vertices.len();
            for c in 0..m {
                let p = rings[r][c];
                let p_prev_c = rings[r][(c + m - 1) % m];
                let p_next_c = rings[r][(c + 1) % m];
                let p_prev_r = rings[r.saturating_sub(1)][c];
                let p_next_r = rings[(r + 1).min(r_count - 1)][c];
                let du = sub(p_next_c, p_prev_c);
                let dv = sub(p_next_r, p_prev_r);
                let n = cross(dv, du);
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                let normal = if len > 1e-12 {
                    [n[0] / len, n[1] / len, n[2] / len]
                } else {
                    [0.0, 1.0, 0.0]
                };
                self.push_vertex(vertex(p, normal, WHITE, self.path)?)?;
            }
            let seam = self
                .vertices
                .get(start)
                .copied()
                .ok_or_else(|| mesh_error(self.path, "loft ring is empty"))?;
            self.push_vertex(seam)?;
        }
        let stride = (m + 1) as u32;
        for r in 0..(r_count as u32 - 1) {
            for c in 0..(m as u32) {
                let a = base + r * stride + c;
                let b = a + 1;
                let c0 = base + (r + 1) * stride + c;
                let d = c0 + 1;
                self.push_triangle([a, c0, b])?;
                self.push_triangle([b, c0, d])?;
            }
        }
        Ok(())
    }

    fn heightfield(
        &mut self,
        size: [f64; 2],
        subdivisions: [u32; 2],
        amplitude: f64,
        frequency: f64,
        seed: u64,
    ) -> Result3d<()> {
        let hash2 = |ix: i32, iz: i32, s: u64| -> f64 {
            let mut h = (ix as u32 as u64)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add((iz as u32 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
                .wrapping_add(s.wrapping_mul(0x94D0_49BB_1331_11EB));
            h ^= h >> 30;
            h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h ^= h >> 27;
            h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
            h ^= h >> 31;
            ((h >> 11) as f64) / ((1_u64 << 53) as f64)
        };
        let vnoise = |x: f64, z: f64, s: u64| -> f64 {
            let ix = x.floor() as i32;
            let iz = z.floor() as i32;
            let fx = x - x.floor();
            let fz = z - z.floor();
            let ux = fx * fx * (3.0 - 2.0 * fx);
            let uz = fz * fz * (3.0 - 2.0 * fz);
            let n00 = hash2(ix, iz, s);
            let n10 = hash2(ix + 1, iz, s);
            let n01 = hash2(ix, iz + 1, s);
            let n11 = hash2(ix + 1, iz + 1, s);
            let nx0 = n00 + (n10 - n00) * ux;
            let nx1 = n01 + (n11 - n01) * ux;
            nx0 + (nx1 - nx0) * uz
        };
        let fbm = |u: f64, v: f64| -> f64 {
            let mut sum = 0.0;
            let mut amp = 0.5;
            let mut norm = 0.0;
            let mut f = frequency;
            for oct in 0..4u64 {
                sum += amp * vnoise(u * f, v * f, seed.wrapping_add(oct * 131));
                norm += amp;
                amp *= 0.5;
                f *= 2.0;
            }
            (sum / norm - 0.5) * 2.0 * amplitude
        };

        let nx = subdivisions[0] as usize;
        let nz = subdivisions[1] as usize;
        let cols = nx + 1;
        let rows = nz + 1;
        let mut ys = vec![0.0_f64; cols * rows];
        for iz in 0..rows {
            let v = (iz as f64) / (nz as f64);
            for ix in 0..cols {
                let u = (ix as f64) / (nx as f64);
                ys[iz * cols + ix] = fbm(u, v);
            }
        }
        let dx = size[0] / (nx as f64);
        let dz = size[1] / (nz as f64);
        let base = u32::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "heightfield index overflow"))?;
        for iz in 0..rows {
            let z = (iz as f64) * dz - size[1] * 0.5;
            let zm = iz.saturating_sub(1);
            let zp = (iz + 1).min(nz);
            for ix in 0..cols {
                let x = (ix as f64) * dx - size[0] * 0.5;
                let xm = ix.saturating_sub(1);
                let xp = (ix + 1).min(nx);
                let dydx = (ys[iz * cols + xp] - ys[iz * cols + xm]) / ((xp - xm) as f64 * dx);
                let dydz = (ys[zp * cols + ix] - ys[zm * cols + ix]) / ((zp - zm) as f64 * dz);
                let normal = [-dydx, 1.0, -dydz];
                self.push_vertex(vertex(
                    [x, ys[iz * cols + ix], z],
                    normal,
                    WHITE,
                    self.path,
                )?)?;
            }
        }
        let stride = cols as u32;
        for iz in 0..(nz as u32) {
            for ix in 0..(nx as u32) {
                let a = base + iz * stride + ix;
                let b = a + 1;
                let c = base + (iz + 1) * stride + ix;
                let d = c + 1;
                // +Y facing CCW in XZ (z increases downward/forward): [a, c, b], [b, c, d].
                self.push_triangle([a, c, b])?;
                self.push_triangle([b, c, d])?;
            }
        }
        Ok(())
    }

    fn finish(self) -> Result3d<GeneratedMesh3d> {
        if (self.vertices.len(), self.triangles.len()) != self.expected {
            return Err(mesh_error(
                self.path,
                "emitted topology differs from admitted counts",
            ));
        }
        let vertex_count = u64::try_from(self.vertices.len())
            .map_err(|_| mesh_error(self.path, "vertex length exceeds u64"))?;
        let triangle_count = u64::try_from(self.triangles.len())
            .map_err(|_| mesh_error(self.path, "triangle length exceeds u64"))?;
        let vertex_capacity = u64::try_from(self.vertices.capacity())
            .map_err(|_| mesh_error(self.path, "vertex capacity exceeds u64"))?;
        let triangle_capacity = u64::try_from(self.triangles.capacity())
            .map_err(|_| mesh_error(self.path, "triangle capacity exceeds u64"))?;
        let actual_owned_bytes = storage_bytes(vertex_capacity, triangle_capacity, self.path)?;
        if actual_owned_bytes > self.budget {
            return Err(mesh_error(
                self.path,
                "completed mesh exceeds owned-byte budget",
            ));
        }
        Ok(GeneratedMesh3d {
            vertices: self.vertices,
            triangles: self.triangles,
            vertex_count,
            triangle_count,
            actual_owned_bytes,
        })
    }
}

pub fn generate_mesh(
    source: &MeshSource3d,
    limits: &SourceLimits3d,
    max_owned_bytes: u64,
    path: &str,
) -> Result3d<GeneratedMesh3d> {
    // Admission checks all input fields and topology counts before either output vector reserves storage.
    let admitted = admit_mesh_source(source, limits, path)?;
    if matches!(source, MeshSource3d::SkinnedIndexed { .. }) {
        return Err(mesh_error(
            path,
            "skinned mesh requires animated preparation",
        ));
    }
    let mut out = Builder::new(admitted.vertices, admitted.triangles, max_owned_bytes, path)?;
    match source {
        MeshSource3d::Box { size } => {
            let half = size.map(|value| value / 2.0);
            // These six world-space CCW faces own independent vertices for their hard face normals.
            let faces = [
                (
                    [1.0, 0.0, 0.0],
                    [[1, -1, -1], [1, 1, -1], [1, 1, 1], [1, -1, 1]],
                ),
                (
                    [-1.0, 0.0, 0.0],
                    [[-1, -1, 1], [-1, 1, 1], [-1, 1, -1], [-1, -1, -1]],
                ),
                (
                    [0.0, 1.0, 0.0],
                    [[-1, 1, 1], [1, 1, 1], [1, 1, -1], [-1, 1, -1]],
                ),
                (
                    [0.0, -1.0, 0.0],
                    [[-1, -1, -1], [1, -1, -1], [1, -1, 1], [-1, -1, 1]],
                ),
                (
                    [0.0, 0.0, 1.0],
                    [[-1, -1, 1], [1, -1, 1], [1, 1, 1], [-1, 1, 1]],
                ),
                (
                    [0.0, 0.0, -1.0],
                    [[1, -1, -1], [-1, -1, -1], [-1, 1, -1], [1, 1, -1]],
                ),
            ];
            for (normal, corners) in faces {
                out.quad(
                    corners.map(|corner| {
                        std::array::from_fn(|axis| half[axis] * f64::from(corner[axis]))
                    }),
                    normal,
                )?;
            }
        }
        MeshSource3d::Plane { size } => {
            let (x, z) = (size[0] / 2.0, size[1] / 2.0);
            out.quad(
                [[-x, 0.0, z], [x, 0.0, z], [x, 0.0, -z], [-x, 0.0, -z]],
                [0.0, 1.0, 0.0],
            )?;
        }
        MeshSource3d::UvSphere {
            radius,
            longitudes,
            latitudes,
        } => out.sphere(*radius, *longitudes, *latitudes)?,
        MeshSource3d::Cylinder {
            radius_top,
            radius_bottom,
            height,
            radial_segments,
        } => out.cylinder(*radius_top, *radius_bottom, *height, *radial_segments)?,
        MeshSource3d::Torus {
            major_radius,
            minor_radius,
            major_segments,
            minor_segments,
        } => out.torus(
            *major_radius,
            *minor_radius,
            *major_segments,
            *minor_segments,
        )?,
        MeshSource3d::Capsule {
            radius,
            cylinder_height,
            radial_segments,
            rings,
        } => out.capsule(*radius, *cylinder_height, *radial_segments, *rings)?,
        MeshSource3d::Revolve {
            profile,
            radial_segments,
        } => out.revolve(profile, *radial_segments)?,
        MeshSource3d::BevelBox {
            size,
            bevel,
            segments,
        } => out.bevel_box(*size, *bevel, *segments)?,
        MeshSource3d::Sweep {
            path: pts,
            radius,
            radial_segments,
        } => out.sweep(pts, *radius, *radial_segments)?,
        MeshSource3d::Loft { rings } => out.loft(rings)?,
        MeshSource3d::Heightfield {
            size,
            subdivisions,
            amplitude,
            frequency,
            seed,
        } => out.heightfield(*size, *subdivisions, *amplitude, *frequency, *seed)?,
        MeshSource3d::Indexed {
            vertices,
            triangles,
        } => {
            for value in vertices {
                out.push_vertex(vertex(value.position, value.normal, value.color, path)?)?;
            }
            // Preserve declaration order and degenerate triangles; later preparation charges then skips them.
            for value in triangles {
                out.push_triangle(*value)?;
            }
        }
        MeshSource3d::SkinnedIndexed { .. } => unreachable!("checked before allocation"),
    }
    out.finish()
}

/// Generate indexed mesh geometry from caller-sampled skin matrices.
///
/// This programmatic preparation boundary does not sample animation or expose
/// a scene-format feature. Skin normal approximation and its numerical limits
/// are inherited from `rve_core::skinning::skin_vertex`. The caller owns the
/// source, influences and palette; this budget covers the generated mesh.
pub fn generate_skinned_mesh(
    source: &MeshSource3d,
    influences: &[SkinVertex],
    palette: &[Mat4],
    limits: &SourceLimits3d,
    max_owned_bytes: u64,
    path: &str,
) -> Result3d<GeneratedMesh3d> {
    // Admit all source vertices and topology before allocating output geometry.
    let admitted = admit_mesh_source(source, limits, path)?;
    let (vertices, triangles) = match source {
        MeshSource3d::Indexed {
            vertices,
            triangles,
        }
        | MeshSource3d::SkinnedIndexed {
            vertices,
            triangles,
            ..
        } => (vertices, triangles),
        _ => return Err(mesh_error(path, "skinning requires an indexed source")),
    };
    if vertices.len() != influences.len() {
        return Err(mesh_error(path, "skin influence count must match vertices"));
    }
    if palette.len() > 1_024 {
        return Err(mesh_error(path, "skin palette exceeds joint limit"));
    }
    // Reject mismatched duplicated positions before reserving the output vectors.
    if vertices
        .iter()
        .zip(influences)
        .any(|(vertex, influence)| vertex.position != influence.position)
    {
        return Err(mesh_error(
            path,
            "skin source positions differ from mesh vertices",
        ));
    }
    let mut out = Builder::new(admitted.vertices, admitted.triangles, max_owned_bytes, path)?;
    for (index, (source_vertex, influence)) in vertices.iter().zip(influences).enumerate() {
        let (position, normal) = skin_vertex(influence, source_vertex.normal, palette)
            .map_err(|cause| mesh_error(&format!("{path}.vertices[{index}]"), cause.to_string()))?;
        out.push_vertex(vertex(position, normal, source_vertex.color, path)?)?;
    }
    // Retain index order and authored vertex colors for the shared renderer path.
    for triangle in triangles {
        out.push_triangle(*triangle)?;
    }
    out.finish()
}

/// Sample and deform an indexed source without allocating a duplicate influence table.
///
/// The allowance covers the palette and its overlapping sampling scratch or the
/// palette and generated mesh, whichever is larger. Source, validation/diagnostic
/// temporaries and allocator metadata are excluded. Allocator over-reservation can
/// transiently exceed the allowance before rejection. The returned mesh receipt
/// does not include palette or sampling scratch peaks. This programmatic entry
/// point is not yet used by native Scene3d traversal.
pub fn generate_animated_skinned_mesh(
    source: &MeshSource3d,
    binding: &rve_scene::skin3d::SkinBinding3d,
    sample: rve_core::FrameSample,
    duration: u64,
    limits: &SourceLimits3d,
    max_owned_bytes: u64,
    path: &str,
) -> Result3d<GeneratedMesh3d> {
    generate_animated_skinned_mesh_with_peak(
        source,
        binding,
        sample,
        duration,
        limits,
        max_owned_bytes,
        path,
    )
    .map(|(mesh, _)| mesh)
}

/// Return generated mesh and peak managed temporary capacities for traversal admission.
pub fn generate_animated_skinned_mesh_with_peak(
    source: &MeshSource3d,
    binding: &rve_scene::skin3d::SkinBinding3d,
    sample: rve_core::FrameSample,
    duration: u64,
    limits: &SourceLimits3d,
    max_owned_bytes: u64,
    path: &str,
) -> Result3d<(GeneratedMesh3d, u64)> {
    let admitted = admit_mesh_source(source, limits, path)?;
    let (vertices, triangles) = match source {
        MeshSource3d::Indexed {
            vertices,
            triangles,
        }
        | MeshSource3d::SkinnedIndexed {
            vertices,
            triangles,
            ..
        } => (vertices, triangles),
        _ => return Err(mesh_error(path, "skinning requires an indexed source")),
    };
    let mut counts = rve_scene::scene3d::SourceAdmission3d::default();
    rve_scene::skin3d::validate_skin_binding(
        binding,
        vertices.len(),
        duration,
        limits,
        &mut counts,
        path,
    )?;
    let budget = usize::try_from(max_owned_bytes).unwrap_or(usize::MAX);
    let (palette, palette_peak) = rve_scene::scene3d_eval::sample_skin_palette3d_with_peak(
        &binding.joints,
        sample,
        duration,
        limits,
        budget,
        path,
    )
    .map_err(|cause| mesh_error(&cause.path, cause.message))?;
    // Palette capacity remains live while output vertices and triangles are built.
    let palette_bytes = u64::try_from(palette.capacity())
        .ok()
        .and_then(|count| count.checked_mul(size_of::<Mat4>() as u64))
        .ok_or_else(|| mesh_error(path, "palette byte count overflow"))?;
    let mesh_budget = max_owned_bytes
        .checked_sub(palette_bytes)
        .ok_or_else(|| mesh_error(path, "palette exceeds mesh preparation budget"))?;
    let mut out = Builder::new(admitted.vertices, admitted.triangles, mesh_budget, path)?;
    for (index, (source_vertex, influence)) in vertices.iter().zip(&binding.influences).enumerate()
    {
        // The core helper consumes one stack-local influence at a time.
        let skin_vertex_data = SkinVertex {
            position: source_vertex.position,
            joints: influence.joints,
            weights: influence.weights,
        };
        let (position, normal) = skin_vertex(&skin_vertex_data, source_vertex.normal, &palette)
            .map_err(|cause| mesh_error(&format!("{path}.vertices[{index}]"), cause.to_string()))?;
        out.push_vertex(vertex(position, normal, source_vertex.color, path)?)?;
    }
    for triangle in triangles {
        out.push_triangle(*triangle)?;
    }
    let mesh = out.finish()?;
    // Sampling scratch is gone when mesh allocation starts, but the palette remains live.
    let mesh_peak = mesh
        .actual_owned_bytes()
        .checked_add(palette_bytes)
        .ok_or_else(|| mesh_error(path, "mesh peak byte count overflow"))?;
    let palette_peak =
        u64::try_from(palette_peak).map_err(|_| mesh_error(path, "palette peak exceeds u64"))?;
    Ok((mesh, palette_peak.max(mesh_peak)))
}

// The skin palette transforms tangents with its blended linear matrix, unlike normals.
pub(crate) fn deform_skinned_tangents_with_peak(
    binding: &rve_scene::skin3d::SkinBinding3d,
    tangents: &[[f32; 4]],
    sample: rve_core::FrameSample,
    duration: u64,
    max_owned_bytes: u64,
) -> Result3d<(Vec<[f64; 4]>, u64)> {
    let path = "native.mesh.tangents";
    if tangents.len() != binding.influences.len() {
        return Err(mesh_error(path, "tangent and influence counts differ"));
    }
    let budget = usize::try_from(max_owned_bytes).unwrap_or(usize::MAX);
    let (palette, palette_peak) = rve_scene::scene3d_eval::sample_skin_palette3d_with_peak(
        &binding.joints,
        sample,
        duration,
        &SourceLimits3d::default(),
        budget,
        path,
    )
    .map_err(|cause| mesh_error(&cause.path, cause.message))?;
    let palette_bytes = palette
        .capacity()
        .checked_mul(size_of::<Mat4>())
        .ok_or_else(|| mesh_error(path, "palette byte overflow"))?;
    let requested = tangents
        .len()
        .checked_mul(size_of::<[f64; 4]>())
        .and_then(|n| n.checked_add(palette_bytes))
        .ok_or_else(|| mesh_error(path, "tangent byte overflow"))?;
    if requested > budget {
        return Err(mesh_error(path, "tangent stream exceeds mesh allowance"));
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(tangents.len())
        .map_err(|e| mesh_error(path, e.to_string()))?;
    let owned = output
        .capacity()
        .checked_mul(size_of::<[f64; 4]>())
        .and_then(|n| n.checked_add(palette_bytes))
        .ok_or_else(|| mesh_error(path, "tangent capacity overflow"))?;
    if owned > budget {
        return Err(mesh_error(path, "tangent capacity exceeds mesh allowance"));
    }
    for (tangent, influence) in tangents.iter().zip(&binding.influences) {
        let maximum_weight = influence.weights.iter().copied().fold(0.0_f64, f64::max);
        if !maximum_weight.is_finite()
            || maximum_weight <= 0.0
            || influence
                .weights
                .iter()
                .any(|weight| !weight.is_finite() || *weight < 0.0)
        {
            return Err(mesh_error(path, "invalid skin weights"));
        }
        let scaled = influence.weights.map(|weight| weight / maximum_weight);
        let sum: f64 = scaled.iter().sum();
        let weights = scaled.map(|weight| weight / sum);
        let mut matrices = [[0.0_f64; 9]; 4];
        let mut maximum = 0.0_f64;
        for (i, weight) in weights.iter().enumerate() {
            if influence.weights[i] > 0.0 && *weight == 0.0 {
                return Err(mesh_error(path, "skin weight underflow"));
            }
            if *weight == 0.0 {
                continue;
            }
            let columns = palette
                .get(usize::from(influence.joints[i]))
                .ok_or_else(|| mesh_error(path, "joint index is out of bounds"))?
                .to_columns();
            for col in 0..3 {
                for row in 0..3 {
                    let value = columns[col * 4 + row];
                    matrices[i][col * 3 + row] = value;
                    maximum = maximum.max(value.abs());
                }
            }
        }
        if maximum == 0.0 || !maximum.is_finite() {
            return Err(mesh_error(path, "degenerate joint transform"));
        }
        let mut blend = [0.0_f64; 9];
        for (i, weight) in weights.iter().enumerate() {
            if *weight == 0.0 {
                continue;
            }
            for (value, source) in blend.iter_mut().zip(matrices[i]) {
                let scaled = source / maximum;
                let contribution = scaled * weight;
                if (source != 0.0 && scaled == 0.0) || (scaled != 0.0 && contribution == 0.0) {
                    return Err(mesh_error(path, "skin transform underflow"));
                }
                *value += contribution;
            }
        }
        let a = [blend[0], blend[1], blend[2]];
        let b = [blend[3], blend[4], blend[5]];
        let c = [blend[6], blend[7], blend[8]];
        let cross = [
            b[1] * c[2] - b[2] * c[1],
            b[2] * c[0] - b[0] * c[2],
            b[0] * c[1] - b[1] * c[0],
        ];
        let determinant: f64 = a.into_iter().zip(cross).map(|(x, y)| x * y).sum();
        if !determinant.is_finite() || determinant.abs() <= 64.0 * f64::EPSILON {
            return Err(mesh_error(path, "singular blended tangent transform"));
        }
        let t = [tangent[0], tangent[1], tangent[2]].map(f64::from);
        let direction =
            std::array::from_fn(|row| (0..3).map(|col| blend[col * 3 + row] * t[col]).sum());
        let direction = Vec3::new(direction)
            .and_then(Vec3::normalized)
            .map_err(|e| mesh_error(path, format!("deformed tangent: {e}")))?
            .to_array();
        output.push([
            direction[0],
            direction[1],
            direction[2],
            f64::from(tangent[3]) * determinant.signum(),
        ]);
    }
    let peak =
        u64::try_from(palette_peak.max(owned)).map_err(|_| mesh_error(path, "peak exceeds u64"))?;
    Ok((output, peak))
}

#[cfg(test)]
#[path = "mesh_skin_tests.rs"]
mod skin_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::scene3d::Vertex3d;
    const ROOM: u64 = 32 * 1024 * 1024;
    fn generated(source: &MeshSource3d) -> GeneratedMesh3d {
        generate_mesh(source, &SourceLimits3d::default(), ROOM, "mesh.source").unwrap()
    }
    fn cross(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 3] {
        let u = std::array::from_fn::<_, 3, _>(|i| b[i] - a[i]);
        let v = std::array::from_fn::<_, 3, _>(|i| c[i] - a[i]);
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    }
    fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a.into_iter().zip(b).map(|(a, b)| a * b).sum()
    }
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() <= 2.0e-12, "{a} versus {b}");
    }
    fn outward(mesh: &GeneratedMesh3d, sphere: bool) {
        for triangle in mesh.triangles() {
            let [a, b, c] = triangle.map(|i| mesh.vertices()[i as usize]);
            let normal = cross(a.position, b.position, c.position);
            let reference = if sphere {
                std::array::from_fn(|i| a.position[i] + b.position[i] + c.position[i])
            } else {
                a.normal
            };
            assert!(
                dot(normal, reference) > 0.0,
                "inward or degenerate triangle {triangle:?}"
            );
        }
    }
    #[test]
    fn box_has_face_local_normals_exact_bounds_and_outward_faces() {
        let mesh = generated(&MeshSource3d::Box {
            size: [2.0, 4.0, 6.0],
        });
        assert_eq!(mesh.counts(), (24, 12));
        for value in mesh.vertices() {
            assert_eq!(value.position.map(f64::abs), [1.0, 2.0, 3.0]);
            assert_eq!(value.normal.iter().filter(|v| **v != 0.0).count(), 1);
            close(dot(value.normal, value.normal), 1.0);
            assert!(dot(value.position, value.normal) > 0.0);
            assert_eq!(value.color, WHITE);
        }
        for face in mesh.vertices().chunks_exact(4) {
            assert!(face.iter().all(|v| v.normal == face[0].normal));
        }
        outward(&mesh, false);
    }
    #[test]
    fn plane_is_xz_with_positive_y_front() {
        let mesh = generated(&MeshSource3d::Plane { size: [4.0, 6.0] });
        assert_eq!(mesh.counts(), (4, 2));
        for value in mesh.vertices() {
            assert_eq!(value.position.map(f64::abs), [2.0, 0.0, 3.0]);
            assert_eq!(value.normal, [0.0, 1.0, 0.0]);
        }
        outward(&mesh, false);
    }
    #[test]
    fn sphere_has_unique_poles_bit_exact_seams_radial_normals_and_outward_fans() {
        let mesh = generated(&MeshSource3d::UvSphere {
            radius: 3.0,
            longitudes: 8,
            latitudes: 4,
        });
        assert_eq!(mesh.counts(), (29, 48));
        assert_eq!(mesh.vertices()[0].position, [0.0, 3.0, 0.0]);
        assert_eq!(mesh.vertices()[1].position, [0.0, -3.0, 0.0]);
        assert_eq!(mesh.vertices()[0].normal, [0.0, 1.0, 0.0]);
        assert_eq!(mesh.vertices()[1].normal, [0.0, -1.0, 0.0]);
        for value in mesh.vertices() {
            close(dot(value.position, value.position), 9.0);
            close(dot(value.normal, value.normal), 1.0);
            close(dot(value.position, value.normal), 3.0);
        }
        for ring in mesh.vertices()[2..].chunks_exact(9) {
            assert_eq!(
                ring[0].position.map(f64::to_bits),
                ring[8].position.map(f64::to_bits)
            );
            assert_eq!(
                ring[0].normal.map(f64::to_bits),
                ring[8].normal.map(f64::to_bits)
            );
        }
        outward(&mesh, true);
    }
    #[test]
    fn minimum_sphere_has_two_valid_polar_fans_without_body_rows() {
        let mesh = generated(&MeshSource3d::UvSphere {
            radius: 1.0,
            longitudes: 3,
            latitudes: 2,
        });
        assert_eq!(mesh.counts(), (6, 6));
        outward(&mesh, true);
    }
    #[test]
    fn indexed_order_colors_degenerates_and_extreme_normal_magnitudes_are_preserved() {
        let vertices = vec![
            Vertex3d {
                position: [1.0, 2.0, 3.0],
                normal: [f64::MAX, f64::MAX, 0.0],
                color: [0.2, 0.4, 0.6, 0.25],
            },
            Vertex3d {
                position: [4.0, 5.0, 6.0],
                normal: [0.0, f64::from_bits(1), 0.0],
                color: [1.0, 0.0, 0.5, 0.75],
            },
            Vertex3d {
                position: [-0.0, 8.0, 9.0],
                normal: [0.0, 0.0, -1.0],
                color: [0.0; 4],
            },
        ];
        let triangles = vec![[2, 0, 1], [1, 1, 1]];
        let mesh = generated(&MeshSource3d::Indexed {
            vertices: vertices.clone(),
            triangles: triangles.clone(),
        });
        assert_eq!(mesh.counts(), (3, 2));
        assert_eq!(mesh.triangles(), triangles.as_slice());
        for (actual, source) in mesh.vertices().iter().zip(&vertices) {
            assert_eq!(
                actual.position.map(f64::to_bits),
                source.position.map(f64::to_bits)
            );
            assert_eq!(
                actual.color.map(f32::to_bits),
                source.color.map(f32::to_bits)
            );
            close(dot(actual.normal, actual.normal), 1.0);
        }
        close(
            mesh.vertices()[0].normal[0],
            std::f64::consts::FRAC_1_SQRT_2,
        );
        assert_eq!(mesh.vertices()[1].normal, [0.0, 1.0, 0.0]);
    }
    #[test]
    fn output_capacity_receipt_and_budget_boundary_include_owner_header() {
        let source = MeshSource3d::Box { size: [1.0; 3] };
        let mesh = generated(&source);
        let (vertices, triangles) = mesh.capacities();
        let expected = size_of::<GeneratedMesh3d>()
            + vertices * size_of::<MeshVertex3d>()
            + triangles * size_of::<[u32; 3]>();
        assert_eq!(mesh.actual_owned_bytes(), expected as u64);
        assert!(
            generate_mesh(
                &source,
                &SourceLimits3d::default(),
                mesh.actual_owned_bytes() - 1,
                "mesh"
            )
            .is_err()
        );
        let exact = generate_mesh(
            &source,
            &SourceLimits3d::default(),
            mesh.actual_owned_bytes(),
            "mesh",
        )
        .unwrap();
        assert!(exact.actual_owned_bytes() <= mesh.actual_owned_bytes());
        assert!(generate_mesh(&source, &SourceLimits3d::default(), 0, "mesh").is_err());
    }
    #[test]
    fn overflow_and_bad_or_tightened_source_admission_fail_before_geometry() {
        assert!(Builder::new(u64::MAX, 1, u64::MAX, "mesh").is_err());
        let limits = SourceLimits3d {
            max_declared_vertices: 3,
            ..SourceLimits3d::default()
        };
        assert!(
            generate_mesh(&MeshSource3d::Box { size: [1.0; 3] }, &limits, ROOM, "mesh").is_err()
        );
        for source in [
            MeshSource3d::Box {
                size: [-1.0, 1.0, 1.0],
            },
            MeshSource3d::Plane { size: [0.0, 1.0] },
            MeshSource3d::UvSphere {
                radius: 1.0,
                longitudes: 2,
                latitudes: 2,
            },
        ] {
            assert!(generate_mesh(&source, &SourceLimits3d::default(), ROOM, "mesh").is_err());
        }
        let bad = MeshSource3d::Indexed {
            vertices: vec![Vertex3d {
                position: [0.0; 3],
                normal: [0.0; 3],
                color: WHITE,
            }],
            triangles: vec![[0, 0, 0]],
        };
        let error = generate_mesh(&bad, &SourceLimits3d::default(), 0, "mesh").unwrap_err();
        assert!(
            error.path.contains("normal"),
            "source admission must precede the byte-budget check"
        );
    }
    #[test]
    fn f64_geometry_is_not_prematurely_packed_or_degenerate_pruned() {
        for (source, counts) in [
            (
                MeshSource3d::Box {
                    size: [f64::MAX; 3],
                },
                (24, 12),
            ),
            (
                MeshSource3d::UvSphere {
                    radius: f64::from_bits(1),
                    longitudes: 3,
                    latitudes: 2,
                },
                (6, 6),
            ),
        ] {
            let mesh = generated(&source);
            assert!(
                mesh.vertices()
                    .iter()
                    .all(|v| v.position.iter().all(|p| p.is_finite()))
            );
            assert_eq!(mesh.counts(), counts);
        }
    }
    #[test]
    fn repeated_generation_has_identical_vertices_indices_and_capacity_receipts() {
        for source in [
            MeshSource3d::Box {
                size: [1.0, 2.0, 3.0],
            },
            MeshSource3d::Plane { size: [3.0, 4.0] },
            MeshSource3d::UvSphere {
                radius: 2.0,
                longitudes: 9,
                latitudes: 5,
            },
        ] {
            let (a, b) = (generated(&source), generated(&source));
            assert_eq!(a.vertices(), b.vertices());
            assert_eq!(a.triangles(), b.triangles());
            assert_eq!(a.counts(), b.counts());
            assert_eq!(a.actual_owned_bytes(), b.actual_owned_bytes());
        }
    }

    #[test]
    fn cylinder_torus_capsule_and_revolve_generate_valid_unit_normal_meshes() {
        let sources = [
            MeshSource3d::Cylinder {
                radius_top: 0.5,
                radius_bottom: 0.5,
                height: 2.0,
                radial_segments: 16,
            },
            MeshSource3d::Cylinder {
                radius_top: 0.0,
                radius_bottom: 0.8,
                height: 1.5,
                radial_segments: 12,
            },
            MeshSource3d::Torus {
                major_radius: 1.0,
                minor_radius: 0.3,
                major_segments: 24,
                minor_segments: 12,
            },
            MeshSource3d::Capsule {
                radius: 0.4,
                cylinder_height: 1.2,
                radial_segments: 16,
                rings: 6,
            },
            MeshSource3d::Revolve {
                profile: vec![[0.0, 0.0], [0.5, 0.0], [0.6, 0.8], [0.3, 1.4], [0.0, 1.4]],
                radial_segments: 16,
            },
            MeshSource3d::BevelBox {
                size: [1.2, 0.8, 1.0],
                bevel: 0.12,
                segments: 3,
            },
            MeshSource3d::Sweep {
                path: vec![[0.0, 0.0, 0.0], [0.5, 0.6, 0.0], [1.2, 0.8, 0.4]],
                radius: 0.12,
                radial_segments: 12,
            },
            MeshSource3d::Loft {
                rings: vec![
                    vec![
                        [0.5, 0.0, 0.0],
                        [0.0, 0.0, 0.5],
                        [-0.5, 0.0, 0.0],
                        [0.0, 0.0, -0.5],
                    ],
                    vec![
                        [0.3, 1.0, 0.0],
                        [0.0, 1.0, 0.3],
                        [-0.3, 1.0, 0.0],
                        [0.0, 1.0, -0.3],
                    ],
                ],
            },
            MeshSource3d::Heightfield {
                size: [4.0, 4.0],
                subdivisions: [12, 12],
                amplitude: 0.5,
                frequency: 3.0,
                seed: 7,
            },
        ];
        for source in &sources {
            let mesh = generated(source);
            assert!(!mesh.vertices().is_empty());
            assert!(!mesh.triangles().is_empty());
            for v in mesh.vertices() {
                assert!(v.position.iter().all(|c| c.is_finite()));
                let len = (v.normal[0] * v.normal[0]
                    + v.normal[1] * v.normal[1]
                    + v.normal[2] * v.normal[2])
                    .sqrt();
                assert!(
                    (len - 1.0).abs() < 1e-6,
                    "expected unit normal, got length {len}"
                );
            }
            let mesh2 = generated(source);
            assert_eq!(mesh.vertices(), mesh2.vertices());
            assert_eq!(mesh.triangles(), mesh2.triangles());
        }
    }
}
