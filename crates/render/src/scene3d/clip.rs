//! Bounded homogeneous WebGPU clipping; no raster coverage or shading decisions.
//!
//! Smooth attributes stay in homogeneous edge parameter. Flat primitive IDs belong
//! to the caller. At rasterization, depth is sum(lambda * z / w), without a second
//! reciprocal-W denominator; smooth attributes need that denominator separately.

use std::{cmp::Ordering, fmt};

pub const MAX_CLIPPED_VERTICES: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipVertex<const N: usize> {
    pub clip: [f64; 4],
    pub attributes: [f64; N],
}

impl<const N: usize> ClipVertex<N> {
    const ZERO: Self = Self {
        clip: [0.0; 4],
        attributes: [0.0; N],
    };

    /// A clipped cone apex is legal geometry but cannot be projected.
    pub fn checked_ndc(&self) -> Result<[f64; 3], ClipError> {
        for (component, value) in self.clip.iter().enumerate() {
            if !value.is_finite() {
                return Err(ClipError::NonFiniteClip {
                    vertex: 0,
                    component,
                });
            }
        }
        if self.clip[3] <= 0.0 {
            return Err(ClipError::NonPositiveW);
        }
        let mut ndc = [0.0; 3];
        for (i, value) in ndc.iter_mut().enumerate() {
            *value = finite(self.clip[i] / self.clip[3], "projection division")?;
            if *value == 0.0 && self.clip[i] != 0.0 {
                return Err(ClipError::Arithmetic("projection underflow"));
            }
        }
        Ok(ndc)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipError {
    NonFiniteClip { vertex: usize, component: usize },
    NonFiniteAttribute { vertex: usize, attribute: usize },
    Arithmetic(&'static str),
    VertexCapacity,
    NonPositiveW,
}

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ClipError {}

#[derive(Clone, Copy, Debug)]
pub struct ClippedPolygon<const N: usize> {
    vertices: [ClipVertex<N>; MAX_CLIPPED_VERTICES],
    len: usize,
}

impl<const N: usize> ClippedPolygon<N> {
    const EMPTY: Self = Self {
        vertices: [ClipVertex::ZERO; MAX_CLIPPED_VERTICES],
        len: 0,
    };

    pub fn vertices(&self) -> &[ClipVertex<N>] {
        &self.vertices[..self.len]
    }
    pub fn vertex_count(&self) -> usize {
        self.len
    }
    pub fn triangle_count(&self) -> usize {
        self.len.saturating_sub(2)
    }
    pub fn triangles(&self) -> impl ExactSizeIterator<Item = [ClipVertex<N>; 3]> + '_ {
        (0..self.triangle_count())
            .map(|i| [self.vertices[0], self.vertices[i + 1], self.vertices[i + 2]])
    }

    fn push(&mut self, vertex: ClipVertex<N>, identity: usize) -> Result<(), ClipError> {
        // Suppress endpoint and closing repeats before checking the fixed bound.
        if (self.len > 0 && same_identity(&self.vertices[self.len - 1], &vertex, identity))
            || (self.len > 1 && same_identity(&self.vertices[0], &vertex, identity))
        {
            return Ok(());
        }
        if self.len == MAX_CLIPPED_VERTICES {
            return Err(ClipError::VertexCapacity);
        }
        self.vertices[self.len] = vertex;
        self.len += 1;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum Plane {
    Left,
    Right,
    Bottom,
    Top,
    Near,
    Far,
}
const PLANES: [Plane; 6] = [
    Plane::Left,
    Plane::Right,
    Plane::Bottom,
    Plane::Top,
    Plane::Near,
    Plane::Far,
];

impl Plane {
    fn inside(self, p: [f64; 4]) -> bool {
        // Finite comparisons avoid overflowing x+w merely to classify a point.
        match self {
            Self::Left => p[0] >= -p[3],
            Self::Right => p[0] <= p[3],
            Self::Bottom => p[1] >= -p[3],
            Self::Top => p[1] <= p[3],
            Self::Near => p[2] >= 0.0,
            Self::Far => p[2] <= p[3],
        }
    }
    fn on(self, p: [f64; 4]) -> bool {
        match self {
            Self::Left => p[0] == -p[3],
            Self::Right => p[0] == p[3],
            Self::Bottom => p[1] == -p[3],
            Self::Top => p[1] == p[3],
            Self::Near => p[2] == 0.0,
            Self::Far => p[2] == p[3],
        }
    }
    fn axis(self) -> usize {
        match self {
            Self::Left | Self::Right => 0,
            Self::Bottom | Self::Top => 1,
            Self::Near | Self::Far => 2,
        }
    }
    fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Bottom => Self::Top,
            Self::Top => Self::Bottom,
            Self::Near => Self::Far,
            Self::Far => Self::Near,
        }
    }
    fn snap(self, p: &mut [f64; 4]) {
        match self {
            Self::Left | Self::Bottom => p[self.axis()] = -p[3],
            Self::Right | Self::Top | Self::Far => p[self.axis()] = p[3],
            Self::Near => p[2] = 0.0,
        }
    }
    fn distance(self, p: [f64; 4], quarter: bool) -> Result<f64, ClipError> {
        let coordinate = scaled(p[self.axis()], quarter)?;
        if matches!(self, Self::Near) {
            return Ok(coordinate);
        }
        let w = scaled(p[3], quarter)?;
        finite(
            match self {
                Self::Left | Self::Bottom => coordinate + w,
                Self::Right | Self::Top | Self::Far => w - coordinate,
                Self::Near => unreachable!(),
            },
            "plane distance",
        )
    }
}

fn finite(value: f64, operation: &'static str) -> Result<f64, ClipError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ClipError::Arithmetic(operation))
    }
}

fn scaled(value: f64, quarter: bool) -> Result<f64, ClipError> {
    if !quarter {
        return Ok(value);
    }
    let result = finite(value * 0.25, "distance scaling")?;
    // A reversible binary scale avoids silently erasing tiny nonzero operands.
    if finite(result * 4.0, "distance scale reversal")? != value {
        return Err(ClipError::Arithmetic("distance scaling lost precision"));
    }
    Ok(result)
}

fn same_identity<const N: usize>(a: &ClipVertex<N>, b: &ClipVertex<N>, identity: usize) -> bool {
    a.clip == b.clip && a.attributes[..identity] == b.attributes[..identity]
}

#[cfg(test)]
fn compare<const N: usize>(a: &ClipVertex<N>, b: &ClipVertex<N>) -> Ordering {
    compare_prefix(a, b, N)
}

fn compare_prefix<const N: usize>(
    a: &ClipVertex<N>,
    b: &ClipVertex<N>,
    identity: usize,
) -> Ordering {
    a.clip
        .iter()
        .chain(a.attributes[..identity].iter())
        .zip(b.clip.iter().chain(b.attributes[..identity].iter()))
        .map(|(a, b)| a.total_cmp(b))
        .find(|order| *order != Ordering::Equal)
        .unwrap_or(Ordering::Equal)
}

fn lerp(a: f64, b: f64, t: f64) -> Result<f64, ClipError> {
    if t == 0.0 {
        return Ok(a);
    }
    if t == 1.0 {
        return Ok(b);
    }
    if a == b {
        return Ok(a);
    }
    // The same positive weighted expression for every coordinate is monotone.
    // Its convex-hull clamp bounds rounding, without expanding any clip plane.
    let u = finite(1.0 - t, "interpolation complement")?;
    let first = finite(u * a, "interpolation first product")?;
    let second = finite(t * b, "interpolation second product")?;
    Ok(finite(first + second, "interpolation sum")?.clamp(a.min(b), a.max(b)))
}

#[cfg(test)]
fn intersection<const N: usize>(
    a: ClipVertex<N>,
    b: ClipVertex<N>,
    plane: Plane,
) -> Result<ClipVertex<N>, ClipError> {
    intersection_prefix(a, b, plane, N)
}

fn intersection_prefix<const N: usize>(
    a: ClipVertex<N>,
    b: ClipVertex<N>,
    plane: Plane,
    identity: usize,
) -> Result<ClipVertex<N>, ClipError> {
    // Preserve exact endpoint payloads, including signed zero, without division.
    if plane.on(a.clip) {
        return Ok(a);
    }
    if plane.on(b.clip) {
        return Ok(b);
    }
    let (a, b) = if compare_prefix(&a, &b, identity) == Ordering::Greater {
        (b, a)
    } else {
        (a, b)
    };
    let axis = plane.axis();
    let mut magnitude = a.clip[axis].abs().max(b.clip[axis].abs());
    if !matches!(plane, Plane::Near) {
        magnitude = magnitude.max(a.clip[3].abs()).max(b.clip[3].abs());
    }
    // Each distance is <= MAX/2, and an opposite-sign difference is <= MAX.
    // Scale this edge's distance operands only; original clip coordinates stay intact.
    let quarter = magnitude > f64::MAX / 4.0;
    let da = plane.distance(a.clip, quarter)?;
    let db = plane.distance(b.clip, quarter)?;
    if (da >= 0.0) != plane.inside(a.clip) || (db >= 0.0) != plane.inside(b.clip) {
        return Err(ClipError::Arithmetic("distance classification changed"));
    }
    let denominator = finite(da - db, "intersection denominator")?;
    if denominator == 0.0 {
        return Err(ClipError::Arithmetic("zero intersection denominator"));
    }
    // Compute the smaller weight directly. da/(da-db) can round to one even
    // when the complementary weight is representable (notably behind the eye).
    // Interchanging the interpolation origin here is deterministic after the
    // canonical endpoint order; no independently rounded 1-near-one subtraction.
    let (a, b, t) = if da.abs() <= db.abs() {
        (a, b, finite(da / denominator, "intersection parameter")?)
    } else {
        (b, a, finite(-db / denominator, "intersection parameter")?)
    };
    // Only an unrepresentable genuinely small weight is rejected. Exact
    // on-plane endpoints have already returned their original payload above.
    if !(0.0 < t && t <= 0.5) {
        return Err(ClipError::Arithmetic("intersection parameter range"));
    }
    let mut result = ClipVertex::ZERO;
    for (i, value) in result.clip.iter_mut().enumerate() {
        *value = lerp(a.clip[i], b.clip[i], t)?;
    }
    for (i, value) in result.attributes.iter_mut().enumerate() {
        *value = lerp(a.attributes[i], b.attributes[i], t)?;
    }
    // An edge lying on the opposite plane intersects this plane only where
    // both its axis and W are exactly zero. Interpolating W independently can
    // round that shared boundary to the wrong side of the frustum.
    if plane.opposite().on(a.clip) && plane.opposite().on(b.clip) {
        result.clip[3] = 0.0;
        result.clip[plane.axis()] = 0.0;
    } else {
        plane.snap(&mut result.clip);
    }
    Ok(result)
}

/// Six closed planes, at most nine vertices and seven winding-preserving fans.
///
/// Reversing identical edge endpoint bits uses identical intersection arithmetic.
/// This does not prove universal watertightness across independently transformed
/// inputs, different clipping histories, or hardware raster precision. Arithmetic
/// range failures return errors; no epsilon or guessed projection is introduced.
pub fn clip_triangle<const N: usize>(
    triangle: [ClipVertex<N>; 3],
) -> Result<ClippedPolygon<N>, ClipError> {
    clip_triangle_with_identity(triangle, N)
}

// Extra transported attributes must not change the original primitive's edge order or fan topology.
pub(crate) fn clip_triangle_with_identity<const N: usize>(
    triangle: [ClipVertex<N>; 3],
    identity: usize,
) -> Result<ClippedPolygon<N>, ClipError> {
    if identity > N {
        return Err(ClipError::Arithmetic("clip identity exceeds attributes"));
    }
    for (vertex, p) in triangle.iter().enumerate() {
        for (component, value) in p.clip.iter().enumerate() {
            if !value.is_finite() {
                return Err(ClipError::NonFiniteClip { vertex, component });
            }
        }
        for (attribute, value) in p.attributes.iter().enumerate() {
            if !value.is_finite() {
                return Err(ClipError::NonFiniteAttribute { vertex, attribute });
            }
        }
    }
    let mut polygon = ClippedPolygon::EMPTY;
    for vertex in triangle {
        polygon.push(vertex, identity)?;
    }
    for plane in PLANES {
        if polygon.len == 0 {
            break;
        }
        // push already removed adjacent and closing duplicates. An all-inside
        // pass would only copy the same vertices, including their payloads.
        if polygon.vertices().iter().all(|v| plane.inside(v.clip)) {
            continue;
        }
        let mut next = ClippedPolygon::EMPTY;
        let mut previous = polygon.vertices[polygon.len - 1];
        let mut previous_inside = plane.inside(previous.clip);
        for &current in polygon.vertices() {
            let current_inside = plane.inside(current.clip);
            if current_inside != previous_inside {
                next.push(
                    intersection_prefix(previous, current, plane, identity)?,
                    identity,
                )?;
            }
            if current_inside {
                next.push(current, identity)?;
            }
            previous = current;
            previous_inside = current_inside;
        }
        polygon = next;
    }
    // If a rounded intersection violates a previous plane, reject rather than
    // silently expanding the frustum. Ordinary positive-near projections work.
    if polygon
        .vertices()
        .iter()
        .any(|v| PLANES.iter().any(|p| !p.inside(v.clip)))
    {
        return Err(ClipError::Arithmetic("rounded clipped boundary"));
    }
    Ok(polygon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appended_motion_payload_keeps_original_near_clipped_fan() {
        // The future pose may be outside the current frustum and must not change current clipping.
        let current = [
            ClipVertex {
                clip: [0.0, 0.0, -0.5625, 0.5],
                attributes: [2.0],
            },
            ClipVertex {
                clip: [1.0, 0.0, 1.125, 2.0],
                attributes: [8.0],
            },
            ClipVertex {
                clip: [0.0, 1.0, 1.125, 2.0],
                attributes: [14.0],
            },
        ];
        let future = [
            [4.0, -2.0, -3.0, -1.0],
            [7.0, 1.0, 4.0, 2.0],
            [-5.0, 4.0, 3.0, 3.0],
        ];
        let enriched = std::array::from_fn(|i| ClipVertex {
            clip: current[i].clip,
            attributes: [
                current[i].attributes[0],
                future[i][0],
                future[i][1],
                future[i][2],
                future[i][3],
            ],
        });
        let original = clip_triangle(current).unwrap();
        let carried = clip_triangle_with_identity(enriched, 1).unwrap();
        assert_eq!(original.vertex_count(), 4);
        assert_eq!(original.vertex_count(), carried.vertex_count());
        for (a, b) in original.vertices().iter().zip(carried.vertices()) {
            assert_eq!(a.clip.map(f64::to_bits), b.clip.map(f64::to_bits));
            assert_eq!(a.attributes[0].to_bits(), b.attributes[0].to_bits());
        }
        let intersection = carried
            .vertices()
            .iter()
            .find(|v| (v.clip[0] - 1.0 / 3.0).abs() < 1e-12 && v.clip[2] == 0.0)
            .unwrap();
        for axis in 0..4 {
            let expected = future[0][axis] * (2.0 / 3.0) + future[1][axis] / 3.0;
            assert!((intersection.attributes[axis + 1] - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn appended_payload_does_not_split_coincident_source_vertices() {
        let current = [
            ClipVertex {
                clip: [-0.5, 0.0, 0.5, 1.0],
                attributes: [0.25],
            },
            ClipVertex {
                clip: [-0.5, 0.0, 0.5, 1.0],
                attributes: [0.25],
            },
            ClipVertex {
                clip: [0.5, 0.0, 0.5, 1.0],
                attributes: [0.5],
            },
        ];
        let enriched = std::array::from_fn(|i| ClipVertex {
            clip: current[i].clip,
            attributes: [current[i].attributes[0], i as f64],
        });
        let original = clip_triangle(current).unwrap();
        let carried = clip_triangle_with_identity(enriched, 1).unwrap();
        assert_eq!(original.vertex_count(), 2);
        assert_eq!(carried.vertex_count(), original.vertex_count());
        assert_eq!(carried.triangle_count(), original.triangle_count());
        assert_eq!(carried.vertices()[0].attributes[1], 0.0);
        assert_eq!(clip_triangle(enriched).unwrap().vertex_count(), 3);
    }

    #[test]
    fn opposite_plane_edges_intersect_at_exact_zero_w() {
        for exp in [-1000, -256, -1, 0, 1, 256, 1000] {
            for ratio in 1..=32 {
                check_apex(2f64.powi(exp), f64::from(ratio));
            }
        }
    }

    fn check_apex(scale: f64, ratio: f64) {
        // On each opposite plane, a crossing of the current plane has W=0.
        for plane in PLANES {
            let axis = plane.axis();
            let mut a = ClipVertex {
                clip: [0.25, -0.1, 0.2, 3.0 * scale],
                attributes: [2.0],
            };
            let mut b = ClipVertex {
                clip: [-0.2, 0.1, -0.1, -ratio * scale],
                attributes: [7.0],
            };
            plane.opposite().snap(&mut a.clip);
            plane.opposite().snap(&mut b.clip);
            let x = intersection(a, b, plane).unwrap();
            let y = intersection(b, a, plane).unwrap();
            assert_eq!(x.clip[axis], 0.0);
            assert_eq!(x.clip[3], 0.0);
            assert_eq!(x, y);
            assert!((x.attributes[0] - (2.0 + 15.0 / (3.0 + ratio))).abs() < 1e-12);
            assert!(plane.inside(x.clip));
            assert!(plane.opposite().inside(x.clip));
        }
    }

    #[test]
    fn captured_camera_ground_triangle_clips_in_either_winding() {
        // Clip positions captured from the previously failing ground frame.
        let input = [
            [
                -9.580484218792362,
                3.6038468175673803,
                17.689025842786076,
                17.771336816943293,
            ],
            [
                -15.087577680917796,
                -7.019881416380113,
                -1.2654952255020688,
                -1.164229730276567,
            ],
            [
                9.57290508413916,
                -9.394566023769539,
                -5.502332654896428,
                -5.396830322241532,
            ],
        ]
        .map(|clip| ClipVertex {
            clip,
            attributes: [],
        });
        let clipped = clip_triangle(input).unwrap();
        let reversed = clip_triangle([input[0], input[2], input[1]]).unwrap();
        assert!(clipped.triangle_count() > 0);
        assert!(
            clipped
                .vertices()
                .iter()
                .all(|v| PLANES.iter().all(|p| p.inside(v.clip)))
        );
        let mut forward = clipped.vertices().to_vec();
        let mut backward = reversed.vertices().to_vec();
        forward.sort_by(compare);
        backward.sort_by(compare);
        assert_eq!(forward, backward);
    }

    fn v(clip: [f64; 4], attribute: f64) -> ClipVertex<1> {
        ClipVertex {
            clip,
            attributes: [attribute],
        }
    }
    fn approximately(a: f64, b: f64) -> bool {
        // This tolerance belongs only to independent test oracles, never clipping.
        (a - b).abs() <= 64.0 * f64::EPSILON * a.abs().max(b.abs()).max(1.0)
    }
    fn close(a: f64, b: f64) {
        assert!(approximately(a, b), "{a} != {b}");
    }
    fn contains(poly: &ClippedPolygon<1>, position: [f64; 4], attribute: f64) {
        let found = poly
            .vertices()
            .iter()
            .find(|v| {
                v.clip
                    .iter()
                    .zip(position)
                    .all(|(a, b)| approximately(*a, b))
            })
            .expect("expected independent intersection");
        close(found.attributes[0], attribute);
    }
    fn same_bits(a: ClipVertex<1>, b: ClipVertex<1>) {
        assert_eq!(a.clip.map(f64::to_bits), b.clip.map(f64::to_bits));
        assert_eq!(
            a.attributes.map(f64::to_bits),
            b.attributes.map(f64::to_bits)
        );
    }
    fn assert_closed<const N: usize>(polygon: &ClippedPolygon<N>) {
        assert!(polygon.vertex_count() <= 9);
        assert!(polygon.triangle_count() <= 7);
        assert_eq!(polygon.triangles().len(), polygon.triangle_count());
        for vertex in polygon.vertices() {
            assert!(
                vertex
                    .clip
                    .iter()
                    .chain(vertex.attributes.iter())
                    .all(|v| v.is_finite())
            );
            assert!(PLANES.iter().all(|plane| plane.inside(vertex.clip)));
        }
    }

    #[test]
    fn inside_preserves_payload_and_fan_winding() {
        let input = [
            v([-0.5, -0.5, 0.0, 1.0], 2.0),
            v([0.5, -0.5, 1.0, 1.0], 3.0),
            v([0.0, 0.5, 0.5, 1.0], 4.0),
        ];
        let clipped = clip_triangle(input).unwrap();
        assert_eq!(clipped.vertices(), input);
        assert_eq!(clipped.triangles().next(), Some(input));
        assert_closed(&clipped);
    }

    #[test]
    fn wholly_outside_each_plane_is_empty() {
        for position in [
            [-2.0, 0.0, 0.5, 1.0],
            [2.0, 0.0, 0.5, 1.0],
            [0.0, -2.0, 0.5, 1.0],
            [0.0, 2.0, 0.5, 1.0],
            [0.0, 0.0, -1.0, 1.0],
            [0.0, 0.0, 2.0, 1.0],
        ] {
            let clipped = clip_triangle([v(position, 1.0); 3]).unwrap();
            assert_eq!(clipped.vertex_count(), 0);
            assert_eq!(clipped.triangle_count(), 0);
        }
    }

    #[test]
    fn four_side_crossings_have_expected_positions_and_attributes() {
        for axis in 0..2 {
            for sign in [-1.0, 1.0] {
                let other = 1 - axis;
                let mut a = [0.0, 0.0, 0.5, 1.0];
                a[axis] = sign * 2.0;
                let mut b = [0.0, 0.0, 0.5, 1.0];
                b[other] = -0.5;
                let mut c = [0.0, 0.0, 0.5, 1.0];
                c[other] = 0.5;
                let clipped = clip_triangle([v(a, 2.0), v(b, 8.0), v(c, 14.0)]).unwrap();
                assert_eq!(clipped.vertex_count(), 4);
                let mut expected = [0.0, 0.0, 0.5, 1.0];
                expected[axis] = sign;
                expected[other] = -0.25;
                contains(&clipped, expected, 5.0);
                expected[other] = 0.25;
                contains(&clipped, expected, 8.0);
                assert_closed(&clipped);
            }
        }
    }

    #[test]
    fn perspective_near_crossing_uses_homogeneous_parameter() {
        // Independent 90-degree RH projection, near=1, far=9; view Z=-0.5,-2,-2.
        let clipped = clip_triangle([
            v([0.0, 0.0, -0.5625, 0.5], 2.0),
            v([1.0, 0.0, 1.125, 2.0], 8.0),
            v([0.0, 1.0, 1.125, 2.0], 14.0),
        ])
        .unwrap();
        assert_eq!(clipped.vertex_count(), 4);
        contains(&clipped, [1.0 / 3.0, 0.0, 0.0, 1.0], 4.0);
        contains(&clipped, [0.0, 1.0 / 3.0, 0.0, 1.0], 6.0);
        assert_closed(&clipped);
    }

    #[test]
    fn far_crossing_snaps_z_to_w() {
        let clipped = clip_triangle([
            v([0.0, 0.0, 2.0, 1.0], 2.0),
            v([0.5, 0.0, 0.0, 1.0], 8.0),
            v([0.0, 0.5, 0.0, 1.0], 14.0),
        ])
        .unwrap();
        contains(&clipped, [0.25, 0.0, 1.0, 1.0], 5.0);
        contains(&clipped, [0.0, 0.25, 1.0, 1.0], 8.0);
        assert_eq!(clipped.vertex_count(), 4);
        assert_closed(&clipped);
    }

    #[test]
    fn closed_boundaries_and_exact_endpoint_bits_do_not_duplicate() {
        let endpoint = v([-1.0, -0.0, 0.0, 1.0], -0.0);
        let outside = v([-2.0, 0.0, 0.5, 1.0], 9.0);
        same_bits(
            intersection(outside, endpoint, Plane::Left).unwrap(),
            endpoint,
        );
        same_bits(
            intersection(endpoint, outside, Plane::Left).unwrap(),
            endpoint,
        );
        let clipped = clip_triangle([endpoint, outside, v([0.0, 0.5, 0.5, 1.0], 3.0)]).unwrap();
        assert_eq!(clipped.vertex_count(), 3);
        assert_eq!(
            clipped
                .vertices()
                .iter()
                .filter(|v| **v == endpoint)
                .count(),
            1
        );
        let boundary = [
            v([-1.0, -1.0, 0.0, 1.0], 0.0),
            v([1.0, -1.0, 1.0, 1.0], 1.0),
            v([0.0, 1.0, 0.5, 1.0], 2.0),
        ];
        assert_eq!(clip_triangle(boundary).unwrap().vertices(), boundary);
    }

    #[test]
    fn behind_eye_crossing_is_clipped_before_projection() {
        // Same projection as above; the first input has view Z=+1, behind the eye.
        let clipped = clip_triangle([
            v([0.0, 0.0, -2.25, -1.0], 2.0),
            v([1.0, 0.0, 1.125, 2.0], 8.0),
            v([0.0, 1.0, 1.125, 2.0], 14.0),
        ])
        .unwrap();
        assert_eq!(clipped.vertex_count(), 4);
        contains(&clipped, [2.0 / 3.0, 0.0, 0.0, 1.0], 6.0);
        contains(&clipped, [0.0, 2.0 / 3.0, 0.0, 1.0], 10.0);
        assert_closed(&clipped);
        assert!(
            clipped
                .vertices()
                .iter()
                .all(|v| v.clip[3] > 0.0 && v.checked_ndc().is_ok())
        );
        assert_eq!(
            clip_triangle([v([0.0, 0.0, 0.0, -1.0], 0.0); 3])
                .unwrap()
                .vertex_count(),
            0
        );
    }

    #[test]
    fn cone_apex_is_retained_but_projection_rejects_it() {
        let apex = ClipVertex::<0> {
            clip: [0.0; 4],
            attributes: [],
        };
        let clipped = clip_triangle([apex; 3]).unwrap();
        assert_eq!(clipped.vertices(), [apex]);
        assert_eq!(clipped.triangle_count(), 0);
        assert_eq!(apex.checked_ndc(), Err(ClipError::NonPositiveW));
    }

    #[test]
    fn representable_small_weight_does_not_round_the_intersection_to_an_endpoint() {
        let small = f64::EPSILON / 2.0;
        let a = v([0.0, 1.0, 1.125, 2.0], 14.0);
        let b = v([small, 1.0 / 3.0, -1.125, -small], 6.0);
        let point = intersection(a, b, Plane::Right).unwrap();
        assert!(point.clip[3] > 0.0);
        assert_eq!(point.clip[0], point.clip[3]);
        same_bits(point, intersection(b, a, Plane::Right).unwrap());
    }

    #[test]
    fn finite_max_coordinates_do_not_overflow_plane_distances() {
        let m = f64::MAX;
        let clipped = clip_triangle([
            v([-m, 0.0, m / 4.0, m / 2.0], 0.0),
            v([m, -m / 8.0, m / 4.0, m / 2.0], 1.0),
            v([m, m / 8.0, m / 4.0, m / 2.0], 2.0),
        ])
        .unwrap();
        assert_eq!(clipped.vertex_count(), 4);
        assert_closed(&clipped);
        for vertex in clipped.vertices() {
            close(vertex.checked_ndc().unwrap()[2], 0.5);
        }
        let inside = [v([0.0, 0.0, m / 2.0, m], 3.0); 3];
        assert_eq!(clip_triangle(inside).unwrap().vertices(), [inside[0]]);
    }

    #[test]
    fn unrepresentable_distance_scaling_is_a_range_error() {
        let tiny = f64::from_bits(1);
        let result = clip_triangle([
            v([0.0, 0.0, 0.0, tiny], 0.0),
            v([-f64::MAX, 0.0, 0.0, 1.0], 1.0),
            v([0.0, 1.0, 0.0, 1.0], 2.0),
        ]);
        assert!(matches!(
            result,
            Err(ClipError::Arithmetic("distance scaling lost precision"))
        ));
    }

    #[test]
    fn reversed_shared_edges_use_identical_intersection_bits() {
        let a = v([-2.0, -0.25, 0.25, 1.0], 2.0);
        let b = v([0.25, 0.75, 0.75, 1.0], 8.0);
        let edge = intersection(a, b, Plane::Left).unwrap();
        same_bits(edge, intersection(b, a, Plane::Left).unwrap());
        for input in [
            [a, b, v([0.5, -0.75, 0.5, 1.0], 3.0)],
            [b, a, v([0.75, 0.75, 0.5, 1.0], 4.0)],
        ] {
            let clipped = clip_triangle(input).unwrap();
            let found = clipped
                .vertices()
                .iter()
                .find(|v| v.clip == edge.clip)
                .unwrap();
            same_bits(*found, edge);
        }
    }

    #[test]
    fn all_input_payloads_are_validated_even_when_outside() {
        let mut input = [v([2.0, 0.0, 0.5, 1.0], 0.0); 3];
        input[2].attributes[0] = f64::NAN;
        assert!(matches!(
            clip_triangle(input),
            Err(ClipError::NonFiniteAttribute {
                vertex: 2,
                attribute: 0
            })
        ));
        input[2].attributes[0] = 0.0;
        input[1].clip[3] = f64::INFINITY;
        assert!(matches!(
            clip_triangle(input),
            Err(ClipError::NonFiniteClip {
                vertex: 1,
                component: 3
            })
        ));
    }

    #[test]
    fn nine_vertex_seven_triangle_bound_is_attained() {
        // In the plane x+y+z=12, this triangle cuts three alternating corners
        // off the six-sided box cross-section. All nine results are independent.
        let clipped = clip_triangle([
            v([-4.0, 41.0, -25.0, 24.0], 1.0),
            v([-41.0, 4.0, 49.0, 24.0], 1.0),
            v([33.0, -33.0, 12.0, 24.0], 1.0),
        ])
        .unwrap();
        assert_eq!(clipped.vertex_count(), 9);
        assert_eq!(clipped.triangle_count(), 7);
        for position in [
            [24.0, -15.0, 3.0, 24.0],
            [21.0, -9.0, 0.0, 24.0],
            [-12.0, 24.0, 0.0, 24.0],
            [-21.0, 24.0, 9.0, 24.0],
            [-24.0, 21.0, 15.0, 24.0],
            [-24.0, 12.0, 24.0, 24.0],
            [9.0, -21.0, 24.0, 24.0],
            [15.0, -24.0, 21.0, 24.0],
            [24.0, -24.0, 12.0, 24.0],
        ] {
            contains(&clipped, position, 1.0);
        }
        assert_closed(&clipped);
    }

    #[test]
    fn endpoint_lerp_preserves_bits_and_positive_common_scale_preserves_geometry() {
        assert_eq!(
            lerp(-0.0, 0.0, 0.0).unwrap().to_bits(),
            (-0.0_f64).to_bits()
        );
        assert_eq!(lerp(-0.0, 0.0, 1.0).unwrap().to_bits(), 0.0_f64.to_bits());
        let input = [
            v([-2.0, -0.25, 0.25, 1.0], 2.0),
            v([0.25, 0.75, 0.75, 1.0], 8.0),
            v([0.5, -0.75, 0.5, 1.0], 3.0),
        ];
        let original = clip_triangle(input).unwrap();
        let scaled = clip_triangle(input.map(|v| ClipVertex {
            clip: v.clip.map(|c| c * 32.0),
            attributes: v.attributes,
        }))
        .unwrap();
        assert_eq!(original.vertex_count(), scaled.vertex_count());
        for (a, b) in original.vertices().iter().zip(scaled.vertices()) {
            assert_eq!(a.clip.map(|c| c * 32.0), b.clip);
            assert_eq!(a.attributes, b.attributes);
        }
    }

    #[test]
    fn deterministic_stress_bounds_and_idempotence() {
        let mut state = 0x6a09_e667_f3bc_c909_u64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            ((state >> 32) % 129) as f64 / 8.0 - 8.0
        };
        let mut expanded = 0;
        let mut accepted = 0;
        for _ in 0..16_384 {
            let input = std::array::from_fn(|_| v([next(), next(), next(), 1.0], 0.5));
            // A rounded genuine crossing indistinguishable from an endpoint is
            // conservatively rejected; capacity errors are never acceptable.
            let clipped = match clip_triangle(input) {
                Ok(clipped) => clipped,
                Err(ClipError::Arithmetic(_)) => continue,
                Err(error) => panic!("unexpected stress error: {error}"),
            };
            accepted += 1;
            assert_closed(&clipped);
            expanded += usize::from(clipped.vertex_count() > 3);
            for triangle in clipped.triangles() {
                let repeated = clip_triangle(triangle).unwrap();
                assert_eq!(repeated.vertices(), triangle);
            }
        }
        assert!(accepted > 12_000);
        assert!(expanded > 100);
    }
}
