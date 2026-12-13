//! Experimental CPU-only carrier-strip coverage and overdraw investigation.
// This is not a production rasterizer or a GPU coverage/performance proof.
use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
use rve_render::scene3d::raster::RasterTriangle3d;
use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
use std::{error::Error, fs};

#[derive(Clone, Copy)]
struct Interval {
    lo: f64,
    hi: f64,
}

impl Interval {
    fn sub(self, rhs: Self) -> Self {
        // Expand both rounded endpoints by one representable value.
        Self {
            lo: (self.lo - rhs.hi).next_down(),
            hi: (self.hi - rhs.lo).next_up(),
        }
    }
    fn mul(self, rhs: Self) -> Self {
        let p = [
            self.lo * rhs.lo,
            self.lo * rhs.hi,
            self.hi * rhs.lo,
            self.hi * rhs.hi,
        ];
        Self {
            lo: p.into_iter().fold(f64::INFINITY, f64::min).next_down(),
            hi: p.into_iter().fold(f64::NEG_INFINITY, f64::max).next_up(),
        }
    }
    fn point(value: f64) -> Self {
        Self {
            lo: value,
            hi: value,
        }
    }
}

fn maybe_covered(points: [[f64; 2]; 3], x0: u32, x1: u32, y0: u32, y1: u32) -> bool {
    let x = Interval {
        lo: f64::from(x0) + 0.5,
        hi: f64::from(x1 - 1) + 0.5,
    };
    let y = Interval {
        lo: f64::from(y0) + 0.5,
        hi: f64::from(y1 - 1) + 0.5,
    };
    for i in 0..3 {
        let a = points[i];
        let b = points[(i + 1) % 3];
        // These deltas are the same once-rounded f64 inputs used by CPU edge().
        let dx = Interval::point(b[0] - a[0]);
        let dy = Interval::point(b[1] - a[1]);
        let edge = dx
            .mul(y.sub(Interval::point(a[1])))
            .sub(dy.mul(x.sub(Interval::point(a[0]))));
        if edge.hi < 0.0 {
            return false;
        }
    }
    true
}

fn boundary(
    points: [[f64; 2]; 3],
    range: [u32; 4],
    reverse: bool,
    budget: &mut u32,
) -> Result<Option<u32>, ()> {
    if *budget == 0 {
        return Err(());
    }
    *budget -= 1;
    let [x0, y0, x1, y1] = range;
    if x0 == x1 || !maybe_covered(points, x0, x1, y0, y1) {
        return Ok(None);
    }
    if x1 - x0 == 1 {
        return Ok(Some(x0));
    }
    let mid = x0 + (x1 - x0) / 2;
    let (first, second) = if reverse {
        ([mid, y0, x1, y1], [x0, y0, mid, y1])
    } else {
        ([x0, y0, mid, y1], [mid, y0, x1, y1])
    };
    match boundary(points, first, reverse, budget)? {
        Some(value) => Ok(Some(value)),
        None => boundary(points, second, reverse, budget),
    }
}

struct WorkBudget {
    remaining: u64,
    consumed: u64,
}

fn strips(
    points: [[f64; 2]; 3],
    bounds: [u32; 4],
    count: u32,
    work: &mut WorkBudget,
) -> (Vec<[u32; 4]>, u64, u64) {
    strips_with_budget(points, bounds, count, 256, work)
}

fn strips_with_budget(
    mut points: [[f64; 2]; 3],
    bounds: [u32; 4],
    count: u32,
    limit: u32,
    work: &mut WorkBudget,
) -> (Vec<[u32; 4]>, u64, u64) {
    // Match RasterTriangle3d's winding normalization before bounding its edges.
    let area = (points[1][0] - points[0][0]) * (points[2][1] - points[0][1])
        - (points[1][1] - points[0][1]) * (points[2][0] - points[0][0]);
    if area < 0.0 {
        points.swap(1, 2);
    }
    let [x0, y0, x1, y1] = bounds;
    let mut boxes = Vec::new();
    let mut searches = 0_u64;
    let mut fallbacks = 0_u64;
    for band in 0..count {
        let a = y0 + (y1 - y0) * band / count;
        let b = y0 + (y1 - y0) * (band + 1) / count;
        if a == b {
            continue;
        }
        // A global per-frame bound complements the per-band recursion cap.
        let permitted = u64::from(limit).min(work.remaining) as u32;
        let mut budget = permitted;
        let left = boundary(points, [x0, a, x1, b], false, &mut budget);
        let right = boundary(points, [x0, a, x1, b], true, &mut budget);
        let spent = u64::from(permitted - budget);
        work.remaining -= spent;
        work.consumed += spent;
        searches += spent;
        match (left, right) {
            (Ok(Some(left)), Ok(Some(right))) => boxes.push([left, a, right + 1, b]),
            (Ok(None), Ok(None)) => {}
            // Never reject content because this optional search exhausted its budget.
            _ => {
                fallbacks += 1;
                boxes.push([x0, a, x1, b]);
            }
        }
    }
    (boxes, searches, fallbacks)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let scene = rve_scene::parse_scene_bytes(&fs::read(args.next().ok_or("scene path")?)?)?;
    let frame: u64 = args.next().ok_or("frame")?.to_string_lossy().parse()?;
    let native = scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::Scene3d { scene } => Some(scene),
            _ => None,
        })
        .ok_or("missing native scene")?;
    let state = sample_scene3d(
        native,
        FrameSample::integer(frame),
        scene.duration_frames,
        &SourceLimits3d::default(),
        "strip-probe",
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    let [width, height] = prepared.size();
    let mut triangles = 0u64;
    let mut old_area = 0u64;
    let mut new_area = 0u64;
    let mut sampled = 0u64;
    let mut covered = 0u64;
    let mut missed = 0u64;
    let mut searches = 0u64;
    let mut fallbacks = 0u64;
    let mut work = WorkBudget {
        remaining: 1_000_000,
        consumed: 0,
    };
    for pass in prepared.camera_passes() {
        for draw in pass.draws() {
            let begin = draw.first_vertex as usize;
            let end = begin + draw.vertex_count as usize;
            for vertices in pass.vertices()[begin..end].chunks_exact(3) {
                let raster: [_; 3] = vertices
                    .iter()
                    .map(|v| v.raster_vertex())
                    .collect::<Vec<_>>()
                    .try_into()
                    .map_err(|_| "invalid triangle")?;
                let Some(triangle) = RasterTriangle3d::new(
                    raster,
                    [width, height],
                    draw.winding_reversed,
                    draw.cull_back,
                )?
                else {
                    continue;
                };
                let points: Vec<_> = vertices
                    .iter()
                    .map(|v| {
                        let [x, y, _, w] = v.clip.map(f64::from);
                        [
                            f64::from(width) * (x / w + 1.0) * 0.5,
                            f64::from(height) * (1.0 - y / w) * 0.5,
                        ]
                    })
                    .collect();
                let points: [[f64; 2]; 3] = points.try_into().map_err(|_| "invalid positions")?;
                let axis = |axis: usize, extent: u32| {
                    let lo = points.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min);
                    let hi = points
                        .iter()
                        .map(|p| p[axis])
                        .fold(f64::NEG_INFINITY, f64::max);
                    [
                        (lo - 0.5).ceil().clamp(0.0, f64::from(extent)) as u32,
                        ((hi - 0.5).floor() + 1.0).clamp(0.0, f64::from(extent)) as u32,
                    ]
                };
                let [x0, x1] = axis(0, width);
                let [y0, y1] = axis(1, height);
                let bounds = [x0, y0, x1.max(x0), y1.max(y0)];
                let (boxes, search_work, fallback_work) = strips(points, bounds, 8, &mut work);
                searches += search_work;
                fallbacks += fallback_work;
                triangles += 1;
                old_area += u64::from(bounds[2] - x0) * u64::from(bounds[3] - y0);
                new_area += boxes
                    .iter()
                    .map(|b| u64::from(b[2] - b[0]) * u64::from(b[3] - b[1]))
                    .sum::<u64>();
                for y in y0..bounds[3] {
                    for x in x0..bounds[2] {
                        sampled += 1;
                        if triangle.sample(x, y).is_some() {
                            covered += 1;
                            if !boxes
                                .iter()
                                .any(|b| x >= b[0] && x < b[2] && y >= b[1] && y < b[3])
                            {
                                missed += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    println!(
        "triangles={triangles} old_carrier_samples={old_area} strip_carrier_samples={new_area} examined={sampled} covered={covered} missed={missed} interval_regions={searches} fallbacks={fallbacks}"
    );
    if missed != 0 {
        return Err("candidate excluded a reference sample".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_render::scene3d::raster::RasterVertex3d;

    fn check(clip: [[f32; 2]; 3], w: [f32; 3], shrink: bool) -> usize {
        let vertices = std::array::from_fn::<_, 3, _>(|i| RasterVertex3d::<0> {
            clip: [clip[i][0] * w[i], clip[i][1] * w[i], 0.5 * w[i], w[i]],
            attributes: [],
        });
        let Some(triangle) = RasterTriangle3d::new(vertices, [32, 32], false, false).unwrap()
        else {
            return 0;
        };
        // Exactly mirror the CPU reference's projection from the admitted f32 vertices.
        let points = vertices.map(|v| {
            [
                16.0 * (f64::from(v.clip[0]) / f64::from(v.clip[3]) + 1.0),
                16.0 * (1.0 - f64::from(v.clip[1]) / f64::from(v.clip[3])),
            ]
        });
        let mut work = WorkBudget {
            remaining: 1_000_000,
            consumed: 0,
        };
        let (mut boxes, _, _) = strips(points, [0, 0, 32, 32], 8, &mut work);
        if shrink {
            // Negative control: intentionally remove carrier coverage from the left edge.
            for b in &mut boxes {
                b[0] = b[0].saturating_add(8).min(b[2]);
            }
        }
        let mut missed = 0;
        for y in 0..32 {
            for x in 0..32 {
                if triangle.sample(x, y).is_some()
                    && !boxes
                        .iter()
                        .any(|b| x >= b[0] && x < b[2] && y >= b[1] && y < b[3])
                {
                    missed += 1;
                }
            }
        }
        missed
    }

    #[test]
    fn selected_corner_thin_and_seeded_triangles_cover_the_reference() {
        let cases = [
            [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]],
            [[-1.0, 0.0], [1.0, 0.0], [1.0, f32::EPSILON]],
            [[0.0, -1.0], [f32::EPSILON, 1.0], [-f32::EPSILON, 1.0]],
            [
                [-1.0, -1.0],
                [1.0, 1.0],
                [1.0, f32::from_bits(1.0f32.to_bits() - 1)],
            ],
        ];
        for case in cases {
            assert_eq!(check(case, [1.0; 3], false), 0);
        }
        assert!(
            check(cases[0], [1.0; 3], true) > 0,
            "negative control must exclude covered centers"
        );
        let mut random = 0x6a09_e667u32;
        for _ in 0..500 {
            let mut case = [[0.0; 2]; 3];
            for p in &mut case {
                for v in p {
                    random ^= random << 13;
                    random ^= random >> 17;
                    random ^= random << 5;
                    *v = (random as f64 / u32::MAX as f64 * 2.0 - 1.0) as f32;
                }
            }
            for w in [[1.0; 3], [1e-20, 1.0, 1e20], [1e20, 1e-20, 1.0]] {
                assert_eq!(check(case, w, false), 0, "clip={case:?}, w={w:?}");
            }
        }
    }

    #[test]
    fn exhausted_search_budget_falls_back_to_full_disjoint_bands() {
        let mut work = WorkBudget {
            remaining: 3,
            consumed: 0,
        };
        let (boxes, searches, fallbacks) = strips_with_budget(
            [[0.0, 0.0], [32.0, 0.0], [0.0, 32.0]],
            [0, 0, 32, 32],
            8,
            256,
            &mut work,
        );
        assert_eq!(searches, 3);
        assert_eq!(work.consumed, 3);
        assert_eq!(work.remaining, 0);
        assert_eq!(fallbacks, 8);
        assert_eq!(
            boxes,
            (0..8)
                .map(|i| [0, i * 4, 32, i * 4 + 4])
                .collect::<Vec<_>>()
        );
    }
}
