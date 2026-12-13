//! Allocation-free CPU reference coverage and perspective interpolation for canonical GPU vertices.
// This mathematical top-left reference does not claim identical edge quantization on every GPU.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterVertex3d<const N: usize> {
    pub clip: [f32; 4],
    pub attributes: [f32; N],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterError3d {
    Viewport,
    NonFiniteVertex,
    OutsideClip,
    NonPositiveW,
}
impl std::fmt::Display for RasterError3d {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "invalid canonical 3D raster input: {self:?}")
    }
}
impl std::error::Error for RasterError3d {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterFragment3d<const N: usize> {
    // Depth32Float/LessEqual consumes this value directly, without dividing by reciprocal W again.
    pub depth: f32,
    pub attributes: [f32; N],
    pub front_facing: bool,
}

#[derive(Debug)]
pub struct RasterTriangle3d<const N: usize> {
    vertices: [RasterVertex3d<N>; 3],
    screen: [[f64; 2]; 3],
    reciprocal_w: [f64; 3],
    depth: [f64; 3],
    area: f64,
    top_left: [bool; 3],
    // Half-open bounds contain integer pixel coordinates whose centers may be covered.
    bounds: [u32; 4],
    front_facing: bool,
}

// The GPU uploads setup metadata only; coverage, depth and shading still execute on-device.
#[cfg(feature = "gpu-canonical-raster")]
pub(super) struct RasterDescriptor3d<const N: usize> {
    pub vertices: [RasterVertex3d<N>; 3],
    pub screen: [[f64; 2]; 3],
    pub reciprocal_w: [f64; 3],
    pub depth: [f64; 3],
    pub area: f64,
    pub top_left: [bool; 3],
    pub bounds: [u32; 4],
    pub front_facing: bool,
}

fn edge(a: [f64; 2], b: [f64; 2], point: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0])
}

fn top_left(a: [f64; 2], b: [f64; 2]) -> bool {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    // With +Y-down screen coordinates and positive normalized area, these are top/left edges.
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

// Pixel cells around lattice samples are disjoint. Their union fits in the
// triangle expanded by a square of the given radius. The expanded area is
// triangle area + 2r*(width+height) + 4r². A small roundoff margin avoids
// undercounting at an integer boundary after projection and multiplication.
fn expanded_triangle_area_bound(screen: [[f64; 2]; 3], radius: f64) -> u64 {
    let min_x = screen.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let max_x = screen
        .iter()
        .map(|p| p[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let min_y = screen.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_y = screen
        .iter()
        .map(|p| p[1])
        .fold(f64::NEG_INFINITY, f64::max);
    (edge(screen[0], screen[1], screen[2]).abs() * 0.5
        + 2.0 * radius * ((max_x - min_x) + (max_y - min_y))
        + 4.0 * radius * radius
        + 0.01)
        .ceil() as u64
}

// Hardware fragment work also includes 2x2 helper lanes. Allow one additional
// pixel of vertex snapping as well as a neighboring lane and its unit cell.
#[cfg(any(feature = "gpu", test))]
pub(super) fn gpu_fragment_upper_bound(clip: [[f32; 4]; 3], size: [u32; 2]) -> u64 {
    let screen = clip.map(|vertex| {
        let [x, y, _, w] = vertex.map(f64::from);
        [
            f64::from(size[0]) * (1.0 + x / w) * 0.5,
            f64::from(size[1]) * (1.0 - y / w) * 0.5,
        ]
    });
    let mut extents = [0u64; 2];
    for axis in 0..2 {
        let low = screen.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min);
        let high = screen
            .iter()
            .map(|p| p[axis])
            .fold(f64::NEG_INFINITY, f64::max);
        // Odd viewports can have a helper lane just outside the final pixel.
        let helper_extent = (u64::from(size[axis]) + 1) & !1;
        let start = (low.floor() - 2.0).clamp(0.0, helper_extent as f64);
        let end = (high.ceil() + 2.0).clamp(0.0, helper_extent as f64);
        extents[axis] = (end - start).max(0.0) as u64;
    }
    (extents[0] * extents[1]).min(expanded_triangle_area_bound(screen, 2.5))
}

impl<const N: usize> RasterTriangle3d<N> {
    #[cfg(feature = "gpu-canonical-raster")]
    pub(super) fn into_descriptor(self) -> RasterDescriptor3d<N> {
        RasterDescriptor3d {
            vertices: self.vertices,
            screen: self.screen,
            reciprocal_w: self.reciprocal_w,
            depth: self.depth,
            area: self.area,
            top_left: self.top_left,
            bounds: self.bounds,
            front_facing: self.front_facing,
        }
    }

    pub fn new(
        mut vertices: [RasterVertex3d<N>; 3],
        size: [u32; 2],
        winding_reversed: bool,
        cull_back: bool,
    ) -> Result<Option<Self>, RasterError3d> {
        let [width, height] = size;
        if width == 0
            || height == 0
            || width > 4096
            || height > 4096
            || u64::from(width) * u64::from(height) > rve_scene::scene3d::MAX_NATIVE_PIXELS_3D
        {
            return Err(RasterError3d::Viewport);
        }
        for vertex in &vertices {
            if vertex
                .clip
                .iter()
                .chain(vertex.attributes.iter())
                .any(|value| !value.is_finite())
            {
                return Err(RasterError3d::NonFiniteVertex);
            }
            let [x, y, z, w] = vertex.clip;
            if w <= 0.0 {
                return Err(RasterError3d::NonPositiveW);
            }
            if x < -w || x > w || y < -w || y > w || z < 0.0 || z > w {
                // The bounded homogeneous clipper runs before perspective division and rasterization.
                return Err(RasterError3d::OutsideClip);
            }
        }
        let mut screen = vertices.map(|vertex| {
            let [x, y, _, w] = vertex.clip.map(f64::from);
            [
                f64::from(width) * (x / w + 1.0) * 0.5,
                f64::from(height) * (1.0 - y / w) * 0.5,
            ]
        });
        let signed_area = edge(screen[0], screen[1], screen[2]);
        if signed_area == 0.0 {
            // Source and instance work must already have charged this degenerate triangle.
            return Ok(None);
        }
        // CCW in clip XY becomes negative area after the viewport's Y reversal.
        let front_facing = (signed_area < 0.0) != winding_reversed;
        if cull_back && !front_facing {
            return Ok(None);
        }
        if signed_area < 0.0 {
            vertices.swap(1, 2);
            screen.swap(1, 2);
        }
        let bounds_for = |axis: usize, extent: u32| {
            let low = screen
                .iter()
                .map(|point| point[axis])
                .fold(f64::INFINITY, f64::min);
            let high = screen
                .iter()
                .map(|point| point[axis])
                .fold(f64::NEG_INFINITY, f64::max);
            let start = (low - 0.5).ceil().clamp(0.0, f64::from(extent)) as u32;
            let end = ((high - 0.5).floor() + 1.0).clamp(0.0, f64::from(extent)) as u32;
            [start, end.max(start)]
        };
        let [x0, x1] = bounds_for(0, width);
        let [y0, y1] = bounds_for(1, height);
        Ok(Some(Self {
            reciprocal_w: vertices.map(|vertex| f64::from(vertex.clip[3]).recip()),
            depth: vertices.map(|vertex| f64::from(vertex.clip[2]) / f64::from(vertex.clip[3])),
            vertices,
            screen,
            area: signed_area.abs(),
            top_left: [
                top_left(screen[1], screen[2]),
                top_left(screen[2], screen[0]),
                top_left(screen[0], screen[1]),
            ],
            bounds: [x0, y0, x1, y1],
            front_facing,
        }))
    }

    pub fn pixel_bounds(&self) -> [u32; 4] {
        self.bounds
    }

    pub fn candidate_samples(&self) -> u64 {
        let [x0, y0, x1, y1] = self.bounds;
        u64::from(x1 - x0) * u64::from(y1 - y0)
    }

    pub fn covered_samples_upper_bound(&self) -> u64 {
        self.candidate_samples()
            .min(expanded_triangle_area_bound(self.screen, 0.5))
    }

    pub fn sample(&self, x: u32, y: u32) -> Option<RasterFragment3d<N>> {
        let [x0, y0, x1, y1] = self.bounds;
        if x < x0 || x >= x1 || y < y0 || y >= y1 {
            return None;
        }
        // A Fixed4 pass must jitter homogeneous XY before clipping; every pass samples centers here.
        let point = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        let edges = [
            edge(self.screen[1], self.screen[2], point),
            edge(self.screen[2], self.screen[0], point),
            edge(self.screen[0], self.screen[1], point),
        ];
        if edges
            .iter()
            .zip(self.top_left)
            .any(|(&value, included)| value < 0.0 || (value == 0.0 && !included))
        {
            return None;
        }
        let lambda = edges.map(|value| value / self.area);
        let depth: f64 = lambda
            .iter()
            .zip(self.depth)
            .map(|(weight, z)| weight * z)
            .sum();
        let perspective = std::array::from_fn::<_, 3, _>(|i| lambda[i] * self.reciprocal_w[i]);
        let denominator: f64 = perspective.iter().sum();
        let attributes = std::array::from_fn(|attribute| {
            let values = self
                .vertices
                .map(|vertex| f64::from(vertex.attributes[attribute]));
            let numerator: f64 = perspective
                .iter()
                .zip(values)
                .map(|(weight, value)| weight * value)
                .sum();
            // Only repair interpolation arithmetic to the endpoints' convex hull, never authored values.
            let low = values.into_iter().fold(f64::INFINITY, f64::min);
            let high = values.into_iter().fold(f64::NEG_INFINITY, f64::max);
            (numerator / denominator).clamp(low, high) as f32
        });
        Some(RasterFragment3d {
            depth: depth.clamp(0.0, 1.0) as f32,
            attributes,
            front_facing: self.front_facing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32, depth: f32, w: f32, attribute: f32) -> RasterVertex3d<1> {
        RasterVertex3d {
            clip: [x * w, y * w, depth * w, w],
            attributes: [attribute],
        }
    }
    fn triangle(vertices: [RasterVertex3d<1>; 3]) -> RasterTriangle3d<1> {
        RasterTriangle3d::new(vertices, [4, 4], false, false)
            .unwrap()
            .unwrap()
    }
    fn full_lower_left() -> [RasterVertex3d<1>; 3] {
        [
            v(-1.0, 1.0, 0.5, 1.0, 0.0),
            v(1.0, 1.0, 0.5, 1.0, 1.0),
            v(-1.0, -1.0, 0.5, 1.0, 0.0),
        ]
    }

    #[test]
    fn area_bounds_cover_raster_samples_and_perturbed_gpu_helper_quads() {
        let [width, height] = [29, 23];
        let mut seed = 0x3219_71abu32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            f64::from(seed) / f64::from(u32::MAX)
        };
        let vertex = |x: f64, y: f64| {
            v(
                (x * 2.0 / f64::from(width) - 1.0) as f32,
                (1.0 - y * 2.0 / f64::from(height)) as f32,
                0.5,
                1.0,
                0.0,
            )
        };
        for _ in 0..1500 {
            let coords: [[f64; 2]; 3] = std::array::from_fn(|_| {
                [random() * f64::from(width), random() * f64::from(height)]
            });
            let vertices = coords.map(|[x, y]| vertex(x, y));
            let Some(raster) =
                RasterTriangle3d::new(vertices, [width, height], false, false).unwrap()
            else {
                continue;
            };
            let cpu_covered = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .filter(|&(x, y)| raster.sample(x, y).is_some())
                .count() as u64;
            assert!(cpu_covered <= raster.covered_samples_upper_bound());
            assert!(raster.covered_samples_upper_bound() <= raster.candidate_samples());

            // Simulate adversarial shifts of up to one pixel at each hardware vertex.
            let perturbed = coords.map(|[x, y]| {
                vertex(
                    (x + random() * 1.998 - 0.999).clamp(0.0, f64::from(width)),
                    (y + random() * 1.998 - 0.999).clamp(0.0, f64::from(height)),
                )
            });
            let Some(gpu_raster) =
                RasterTriangle3d::new(perturbed, [width, height], false, false).unwrap()
            else {
                continue;
            };
            let helper_width = (width + 1) & !1;
            let helper_height = (height + 1) & !1;
            let mut lanes = vec![false; (helper_width * helper_height) as usize];
            for y in 0..height {
                for x in 0..width {
                    if gpu_raster.sample(x, y).is_some() {
                        let base_x = x & !1;
                        let base_y = y & !1;
                        for dy in 0..2 {
                            for dx in 0..2 {
                                let (hx, hy) = (base_x + dx, base_y + dy);
                                if hx < helper_width && hy < helper_height {
                                    lanes[(hy * helper_width + hx) as usize] = true;
                                }
                            }
                        }
                    }
                }
            }
            let helper_count = lanes.into_iter().filter(|lane| *lane).count() as u64;
            let upper = gpu_fragment_upper_bound(vertices.map(|v| v.clip), [width, height]);
            assert!(
                helper_count <= upper,
                "helpers {helper_count}, bound {upper}, vertices {coords:?}"
            );
        }
    }

    #[test]
    fn area_bound_reduces_dense_and_thin_triangles_without_changing_bbox_work() {
        let size = [400, 400];
        for vertices in [
            [
                v(-1.0, 1.0, 0.5, 1.0, 0.0),
                v(1.0, 1.0, 0.5, 1.0, 0.0),
                v(-1.0, -1.0, 0.5, 1.0, 0.0),
            ],
            [
                v(-1.0, 1.0, 0.5, 1.0, 0.0),
                v(1.0, -0.98, 0.5, 1.0, 0.0),
                v(0.98, -1.0, 0.5, 1.0, 0.0),
            ],
        ] {
            let triangle = RasterTriangle3d::new(vertices, size, false, false)
                .unwrap()
                .unwrap();
            assert!(triangle.covered_samples_upper_bound() < triangle.candidate_samples());
            let actual = (0..size[1])
                .flat_map(|y| (0..size[0]).map(move |x| (x, y)))
                .filter(|&(x, y)| triangle.sample(x, y).is_some())
                .count() as u64;
            assert!(actual <= triangle.covered_samples_upper_bound());
            assert!(actual <= gpu_fragment_upper_bound(vertices.map(|v| v.clip), size));
        }
    }

    #[test]
    fn shared_diagonal_has_one_owner_and_covers_every_square_sample() {
        let first = triangle(full_lower_left());
        let second = triangle([
            v(1.0, 1.0, 0.5, 1.0, 0.0),
            v(1.0, -1.0, 0.5, 1.0, 0.0),
            v(-1.0, -1.0, 0.5, 1.0, 0.0),
        ]);
        for y in 0..4 {
            for x in 0..4 {
                assert_eq!(
                    u8::from(first.sample(x, y).is_some())
                        + u8::from(second.sample(x, y).is_some()),
                    1,
                    "{x},{y}"
                );
            }
        }
        assert_eq!(first.pixel_bounds(), [0, 0, 4, 4]);
        assert_eq!(first.candidate_samples(), 16);
    }

    #[test]
    fn orientation_normalization_preserves_coverage_attributes_and_cull_policy() {
        let vertices = full_lower_left();
        let original = triangle(vertices);
        let reversed = triangle([vertices[0], vertices[2], vertices[1]]);
        for y in 0..4 {
            for x in 0..4 {
                let a = original.sample(x, y);
                let b = reversed.sample(x, y);
                assert_eq!(
                    a.map(|f| (f.depth, f.attributes)),
                    b.map(|f| (f.depth, f.attributes))
                );
                assert_eq!(a.map(|f| f.front_facing), b.map(|f| !f.front_facing));
            }
        }
        assert!(
            RasterTriangle3d::new(vertices, [4, 4], false, true)
                .unwrap()
                .is_none()
        );
        assert!(
            RasterTriangle3d::new(vertices, [4, 4], true, true)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn unequal_w_uses_perspective_attributes_but_affine_ndc_depth() {
        let raster = triangle([
            v(-1.0, 1.0, 0.0, 1.0, 0.0),
            v(1.0, 1.0, 1.0, 2.0, 1.0),
            v(-1.0, -1.0, 0.5, 4.0, 0.0),
        ]);
        let fragment = raster.sample(0, 0).unwrap();
        // Screen barycentrics are (3/4,1/8,1/8), reciprocal-W sum 27/32.
        // Depth is 1/8+1/16=3/16; the attribute is (1/16)/(27/32)=2/27.
        assert_eq!(fragment.depth, 3.0 / 16.0);
        assert!((fragment.attributes[0] - 2.0 / 27.0).abs() < 1.0e-7);
        assert_ne!(fragment.depth, (3.0 / 16.0) / (27.0 / 32.0));
    }

    #[test]
    fn depth_crossing_cannot_be_resolved_by_one_painter_order() {
        let a = triangle([
            v(-1.0, 1.0, 0.0, 1.0, 0.0),
            v(1.0, 1.0, 1.0, 1.0, 0.0),
            v(-1.0, -1.0, 0.0, 1.0, 0.0),
        ]);
        let b = triangle([
            v(-1.0, 1.0, 0.5, 1.0, 0.0),
            v(1.0, 1.0, 0.5, 1.0, 0.0),
            v(-1.0, -1.0, 0.5, 1.0, 0.0),
        ]);
        assert!(a.sample(0, 0).unwrap().depth < b.sample(0, 0).unwrap().depth);
        assert!(a.sample(2, 0).unwrap().depth > b.sample(2, 0).unwrap().depth);
    }

    #[test]
    fn closed_far_depth_survives_less_equal_clear_and_later_exact_tie_wins() {
        let raster = triangle(full_lower_left().map(|mut value| {
            value.clip[2] = value.clip[3];
            value
        }));
        let depth = raster.sample(0, 0).unwrap().depth;
        assert_eq!(depth, 1.0);
        let mut stored = 1.0_f32;
        let mut winner = None;
        for id in [7, 11] {
            if depth <= stored {
                stored = depth;
                winner = Some(id);
            }
        }
        assert_eq!(winner, Some(11));
    }

    #[test]
    fn mask_discard_must_precede_depth_write() {
        let near = triangle(full_lower_left().map(|mut value| {
            value.clip[2] = 0.1;
            value.attributes[0] = 0.25;
            value
        }));
        let far = triangle(full_lower_left().map(|mut value| {
            value.clip[2] = 0.8;
            value.attributes[0] = 1.0;
            value
        }));
        let mut stored = 1.0;
        let mut winner = None;
        for (id, raster) in [(0, near), (1, far)] {
            let fragment = raster.sample(0, 0).unwrap();
            if fragment.attributes[0] < 0.5 {
                continue;
            }
            if fragment.depth <= stored {
                stored = fragment.depth;
                winner = Some(id);
            }
        }
        assert_eq!(winner, Some(1));
        assert_eq!(stored, 0.8);
    }

    #[test]
    fn invalid_payload_outside_vertex_and_nonpositive_w_are_rejected() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut vertices = full_lower_left();
            vertices[2].attributes[0] = bad;
            assert_eq!(
                RasterTriangle3d::new(vertices, [4, 4], false, false).unwrap_err(),
                RasterError3d::NonFiniteVertex
            );
        }
        let mut vertices = full_lower_left();
        vertices[2].clip[2] = -0.01;
        assert_eq!(
            RasterTriangle3d::new(vertices, [4, 4], false, false).unwrap_err(),
            RasterError3d::OutsideClip
        );
        vertices[2].clip = [0.0; 4];
        assert_eq!(
            RasterTriangle3d::new(vertices, [4, 4], false, false).unwrap_err(),
            RasterError3d::NonPositiveW
        );
    }

    #[test]
    fn exact_degenerate_and_empty_pixel_bounds_are_bounded_without_allocation() {
        assert!(
            RasterTriangle3d::new([v(0.0, 0.0, 0.5, 1.0, 0.0); 3], [4, 4], false, false)
                .unwrap()
                .is_none()
        );
        let raster = triangle([
            v(-1.0, 1.0, 0.5, 1.0, 0.0),
            v(-0.99, 1.0, 0.5, 1.0, 0.0),
            v(-1.0, 0.99, 0.5, 1.0, 0.0),
        ]);
        assert_eq!(raster.candidate_samples(), 0);
        assert!(raster.sample(0, 0).is_none());
    }

    #[test]
    fn viewport_and_sampling_bounds_do_not_wrap() {
        for size in [
            [0, 4],
            [4, 0],
            [4097, 1],
            [4096, 2049],
            [u32::MAX, u32::MAX],
        ] {
            assert_eq!(
                RasterTriangle3d::new(full_lower_left(), size, false, false).unwrap_err(),
                RasterError3d::Viewport
            );
        }
        // The exact shared native-pixel ceiling is still admissible.
        assert!(RasterTriangle3d::new(full_lower_left(), [4096, 2048], false, false).is_ok());
        let raster = triangle(full_lower_left());
        assert!(raster.sample(u32::MAX, 0).is_none());
        assert!(raster.sample(0, u32::MAX).is_none());
    }
}
