//! Bounded shared line geometry with output-pixel accuracy for both raster backends.

use crate::{Affine, RenderError};
type Point = (f64, f64);

/// Exact area union of the bounded shared convex line contours, quantized only once per pixel.
#[cfg(test)]
pub(super) fn fill_union_coverage(
    contours: &[Vec<Point>],
    mask: &mut tiny_skia::Mask,
) -> Result<(), RenderError> {
    fill_union_coverage_budgeted(contours, mask, &mut crate::FrameWork::default())
}

// Preparation, raster visits and boolean intersections share one allowance across nested instances.
pub(super) fn fill_union_coverage_budgeted(
    contours: &[Vec<Point>],
    mask: &mut tiny_skia::Mask,
    budget: &mut crate::FrameWork,
) -> Result<(), RenderError> {
    const MAX_VISITS: usize = 16_777_216;
    const MAX_BOUNDARY_VERTICES: usize = 1_048_576;
    let mut boundary: std::collections::HashMap<usize, Vec<Vec<Point>>> =
        std::collections::HashMap::new();
    let (width, height) = (mask.width(), mask.height());
    mask.data_mut().fill(0);
    let mut vertices = 0usize;
    let (mut lower, mut strip, mut left, mut clipped) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for polygon in contours {
        let min_y = polygon
            .iter()
            .map(|p| p.1)
            .fold(f64::INFINITY, f64::min)
            .floor()
            .clamp(0.0, f64::from(height)) as u32;
        let max_y = polygon
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil()
            .clamp(0.0, f64::from(height)) as u32;
        for y in min_y..max_y {
            budget.particle_prepare += polygon.len() * 8;
            if budget.particle_prepare > 67_108_864 {
                return Err(RenderError::ResourceLimit(
                    "particle union preparation work (67108864 per frame)",
                ));
            }
            clip(polygon, &mut lower, 1, f64::from(y), true);
            clip(&lower, &mut strip, 1, f64::from(y) + 1.0, false);
            if strip.len() < 3 {
                continue;
            }
            let start = strip
                .iter()
                .map(|p| p.0)
                .fold(f64::INFINITY, f64::min)
                .floor()
                .clamp(0.0, f64::from(width)) as u32;
            let end = strip
                .iter()
                .map(|p| p.0)
                .fold(f64::NEG_INFINITY, f64::max)
                .ceil()
                .clamp(0.0, f64::from(width)) as u32;
            budget.particle_visits += (end - start) as usize;
            if budget.particle_visits > MAX_VISITS {
                return Err(RenderError::ResourceLimit(
                    "particle union raster visits (16777216 per frame)",
                ));
            }
            let interior = span(&strip, f64::from(y))
                .zip(span(&strip, f64::from(y) + 1.0))
                .map(|(a, b)| (a.0.max(b.0).ceil(), a.1.min(b.1).floor()));
            for x in start..end {
                let index = y as usize * width as usize + x as usize;
                if mask.data()[index] == 255 {
                    continue;
                }
                if interior.is_some_and(|(a, b)| f64::from(x) >= a && f64::from(x) < b) {
                    mask.data_mut()[index] = 255;
                    boundary.remove(&index);
                    continue;
                }
                clip(&strip, &mut left, 0, f64::from(x), true);
                clip(&left, &mut clipped, 0, f64::from(x) + 1.0, false);
                if clipped.len() < 3 || area(&clipped) == 0.0 {
                    continue;
                }
                let local: Vec<_> = clipped
                    .iter()
                    .map(|point| (point.0 - f64::from(x), point.1 - f64::from(y)))
                    .collect();
                let pieces = boundary.entry(index).or_default();
                // Coincident births are one geometric region, including their fractional boundary.
                budget.particle_prepare += pieces.len() * local.len();
                if budget.particle_prepare > 67_108_864 {
                    return Err(RenderError::ResourceLimit(
                        "particle union preparation work (67108864 per frame)",
                    ));
                }
                if pieces.contains(&local) {
                    continue;
                }
                vertices += local.len();
                if vertices > MAX_BOUNDARY_VERTICES {
                    return Err(RenderError::ResourceLimit(
                        "particle union boundary vertices (1048576 per content)",
                    ));
                }
                pieces.push(local);
            }
        }
    }
    for (index, pieces) in boundary {
        mask.data_mut()[index] =
            crate::quantize(union_area(&pieces, &mut budget.particle_boolean)? as f32);
    }
    Ok(())
}

fn union_area(polygons: &[Vec<Point>], work: &mut usize) -> Result<f64, RenderError> {
    if polygons.len() == 1 {
        return Ok(area(&polygons[0]));
    }
    let mut events = vec![0.0, 1.0];
    let mut edges = Vec::new();
    for polygon in polygons {
        let mut previous = *polygon.last().unwrap();
        for point in polygon {
            events.push(point.0);
            edges.push((previous, *point));
            previous = *point;
        }
    }
    // Between vertices and edge intersections, every boundary is linear and interval order is fixed.
    for (index, (a, b)) in edges.iter().copied().enumerate() {
        for (c, d) in edges[index + 1..].iter().copied() {
            *work += 1;
            if *work > 16_777_216 {
                return Err(RenderError::ResourceLimit(
                    "particle union intersection work (16777216 per frame)",
                ));
            }
            let r = (b.0 - a.0, b.1 - a.1);
            let s = (d.0 - c.0, d.1 - c.1);
            let denominator = r.0 * s.1 - r.1 * s.0;
            if denominator == 0.0 {
                continue;
            }
            let q = (c.0 - a.0, c.1 - a.1);
            let t = (q.0 * s.1 - q.1 * s.0) / denominator;
            let u = (q.0 * r.1 - q.1 * r.0) / denominator;
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                events.push((a.0 + t * r.0).clamp(0.0, 1.0));
            }
        }
    }
    events.sort_by(f64::total_cmp);
    events.dedup();
    let mut total = 0.0;
    let mut intervals = Vec::new();
    for pair in events.windows(2) {
        let middle = (pair[0] + pair[1]) * 0.5;
        let length_a = union_length(polygons, pair[0], middle, &mut intervals, work)?;
        let length_b = union_length(polygons, pair[1], middle, &mut intervals, work)?;
        total += (pair[1] - pair[0]) * (length_a + length_b) * 0.5;
    }
    Ok(total.clamp(0.0, 1.0))
}

fn union_length(
    polygons: &[Vec<Point>],
    x: f64,
    active_x: f64,
    intervals: &mut Vec<(f64, f64)>,
    work: &mut usize,
) -> Result<f64, RenderError> {
    intervals.clear();
    for polygon in polygons {
        *work += polygon.len();
        if *work > 16_777_216 {
            return Err(RenderError::ResourceLimit(
                "particle union sweep work (16777216 per frame)",
            ));
        }
        // Use the slab interior to select active polygons; a vertical endpoint edge has zero exterior area.
        let min_x = polygon.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let max_x = polygon
            .iter()
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max);
        if active_x <= min_x || active_x >= max_x {
            continue;
        }
        let mut previous = *polygon.last().unwrap();
        let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
        for point in polygon {
            if (previous.0 <= x && point.0 >= x) || (point.0 <= x && previous.0 >= x) {
                if point.0 == previous.0 {
                    min = min.min(point.1).min(previous.1);
                    max = max.max(point.1).max(previous.1);
                } else {
                    let t = (x - previous.0) / (point.0 - previous.0);
                    let y = previous.1 + (point.1 - previous.1) * t;
                    min = min.min(y);
                    max = max.max(y);
                }
            }
            previous = *point;
        }
        if min.is_finite() && max.is_finite() {
            intervals.push((min, max));
        }
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut total, mut end) = (0.0, f64::NEG_INFINITY);
    for (a, b) in intervals.iter().copied() {
        if b > end {
            total += b - a.max(end);
            end = b;
        }
    }
    Ok(total)
}
pub(super) enum Segment {
    Move(Point),
    Line(Point),
    Close,
}

pub(super) fn flatten(
    source: &tiny_skia::Path,
    affine: Affine,
) -> Result<Vec<Segment>, RenderError> {
    let point = |point: tiny_skia::Point| affine.point(f64::from(point.x), f64::from(point.y));
    let mut path = Vec::new();
    let mut current = (0.0, 0.0);
    let mut start = current;
    let mut count = 0;
    for segment in source.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(value) => {
                current = point(value);
                start = current;
                path.push(Segment::Move(current));
            }
            tiny_skia::PathSegment::LineTo(value) => {
                current = point(value);
                line(&mut path, current, &mut count)?;
            }
            tiny_skia::PathSegment::QuadTo(control, end) => {
                let control = point(control);
                let end = point(end);
                let first = (
                    current.0 + (control.0 - current.0) * 2.0 / 3.0,
                    current.1 + (control.1 - current.1) * 2.0 / 3.0,
                );
                let second = (
                    end.0 + (control.0 - end.0) * 2.0 / 3.0,
                    end.1 + (control.1 - end.1) * 2.0 / 3.0,
                );
                cubic(&mut path, [current, first, second, end], &mut count)?;
                current = end;
            }
            tiny_skia::PathSegment::CubicTo(first, second, end) => {
                let end = point(end);
                cubic(
                    &mut path,
                    [current, point(first), point(second), end],
                    &mut count,
                )?;
                current = end;
            }
            tiny_skia::PathSegment::Close => {
                path.push(Segment::Close);
                current = start;
            }
        }
    }
    Ok(path)
}

pub(super) fn fill_coverage(
    source: &tiny_skia::Path,
    affine: Affine,
    mask: &mut tiny_skia::Mask,
) -> Result<(), RenderError> {
    let mut polygon = Vec::new();
    for segment in flatten(source, affine)? {
        match segment {
            Segment::Move(point) | Segment::Line(point) => polygon.push(point),
            Segment::Close => {}
        }
    }
    mask.data_mut().fill(0);
    if polygon.len() < 3 {
        return Ok(());
    }
    let min_y = polygon
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min);
    let max_y = polygon
        .iter()
        .map(|point| point.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let width = mask.width();
    let height = mask.height();
    let start = min_y.floor().clamp(0.0, f64::from(height)) as u32;
    let end = max_y.ceil().clamp(0.0, f64::from(height)) as u32;
    let mut row_lower = Vec::new();
    let mut strip = Vec::new();
    let mut left = Vec::new();
    let mut clipped = Vec::new();
    for y in start..end {
        clip(&polygon, &mut row_lower, 1, f64::from(y), true);
        clip(&row_lower, &mut strip, 1, f64::from(y) + 1.0, false);
        if strip.len() < 3 {
            continue;
        }
        let x_start = strip
            .iter()
            .map(|point| point.0)
            .fold(f64::INFINITY, f64::min)
            .floor()
            .clamp(0.0, f64::from(width)) as u32;
        let x_end = strip
            .iter()
            .map(|point| point.0)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil()
            .clamp(0.0, f64::from(width)) as u32;
        let top = span(&strip, f64::from(y));
        let bottom = span(&strip, f64::from(y) + 1.0);
        let interior = top.zip(bottom).map(|(top, bottom)| {
            (
                top.0.max(bottom.0).ceil().clamp(0.0, f64::from(width)) as u32,
                top.1.min(bottom.1).floor().clamp(0.0, f64::from(width)) as u32,
            )
        });
        // Rectangles/circles stay convex under an affine transform: full-height interior spans are exact.
        for x in x_start..x_end {
            let alpha = if interior.is_some_and(|(start, end)| x >= start && x < end) {
                255
            } else {
                clip(&strip, &mut left, 0, f64::from(x), true);
                clip(&left, &mut clipped, 0, f64::from(x) + 1.0, false);
                crate::quantize(area(&clipped) as f32)
            };
            mask.data_mut()[y as usize * width as usize + x as usize] = alpha;
        }
    }
    Ok(())
}

fn coordinate(point: Point, axis: usize) -> f64 {
    if axis == 0 { point.0 } else { point.1 }
}

pub(super) fn clip(
    source: &[Point],
    target: &mut Vec<Point>,
    axis: usize,
    bound: f64,
    greater: bool,
) {
    target.clear();
    let Some(mut previous) = source.last().copied() else {
        return;
    };
    let inside = |point| {
        if greater {
            coordinate(point, axis) >= bound
        } else {
            coordinate(point, axis) <= bound
        }
    };
    let mut previous_inside = inside(previous);
    for current in source.iter().copied() {
        let current_inside = inside(current);
        if current_inside != previous_inside {
            let t = (bound - coordinate(previous, axis))
                / (coordinate(current, axis) - coordinate(previous, axis));
            let mut intersection = (
                previous.0 + (current.0 - previous.0) * t,
                previous.1 + (current.1 - previous.1) * t,
            );
            if axis == 0 {
                intersection.0 = bound;
            } else {
                intersection.1 = bound;
            }
            target.push(intersection);
        }
        if current_inside {
            target.push(current);
        }
        previous = current;
        previous_inside = current_inside;
    }
}

fn span(polygon: &[Point], y: f64) -> Option<(f64, f64)> {
    let mut left = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut previous = *polygon.last()?;
    for current in polygon.iter().copied() {
        if (previous.1 <= y && current.1 >= y) || (current.1 <= y && previous.1 >= y) {
            if current.1 == previous.1 {
                left = left.min(previous.0).min(current.0);
                right = right.max(previous.0).max(current.0);
            } else {
                let t = (y - previous.1) / (current.1 - previous.1);
                let x = previous.0 + (current.0 - previous.0) * t;
                left = left.min(x);
                right = right.max(x);
            }
        }
        previous = current;
    }
    if left.is_finite() && right.is_finite() {
        Some((left, right))
    } else {
        None
    }
}

pub(super) fn area(polygon: &[Point]) -> f64 {
    let Some(origin) = polygon.first().copied() else {
        return 0.0;
    };
    let mut previous = *polygon.last().unwrap();
    let mut sum = 0.0;
    for current in polygon.iter().copied() {
        sum += (previous.0 - origin.0) * (current.1 - origin.1)
            - (previous.1 - origin.1) * (current.0 - origin.0);
        previous = current;
    }
    (sum * 0.5).abs().clamp(0.0, 1.0)
}

fn line(path: &mut Vec<Segment>, point: Point, count: &mut usize) -> Result<(), RenderError> {
    *count += 1;
    if *count > 4096 {
        return Err(RenderError::ResourceLimit(
            "vector geometry segments per primitive",
        ));
    }
    if !point.0.is_finite()
        || !point.1.is_finite()
        || !(point.0 as f32).is_finite()
        || !(point.1 as f32).is_finite()
    {
        return Err(RenderError::InvalidGeometry);
    }
    path.push(Segment::Line(point));
    Ok(())
}

fn cubic(
    path: &mut Vec<Segment>,
    points: [Point; 4],
    count: &mut usize,
) -> Result<(), RenderError> {
    // Convex-hull distance bounds the curve-to-chord error to 0.01 output pixels.
    let mut pending = vec![(points, 0_u8)];
    while let Some((p, depth)) = pending.pop() {
        let flat =
            distance_squared(p[1], p[0], p[3]).max(distance_squared(p[2], p[0], p[3])) <= 0.0001;
        if flat {
            line(path, p[3], count)?;
            continue;
        }
        if depth >= 24 {
            return Err(RenderError::ResourceLimit(
                "vector geometry precision/depth",
            ));
        }
        let a = midpoint(p[0], p[1]);
        let b = midpoint(p[1], p[2]);
        let c = midpoint(p[2], p[3]);
        let d = midpoint(a, b);
        let e = midpoint(b, c);
        let middle = midpoint(d, e);
        pending.push(([middle, e, c, p[3]], depth + 1));
        pending.push(([p[0], a, d, middle], depth + 1));
    }
    Ok(())
}
fn midpoint(a: Point, b: Point) -> Point {
    ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5)
}
fn distance_squared(point: Point, start: Point, end: Point) -> f64 {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        ((point.0 - start.0) * dx + (point.1 - start.1) * dy) / length
    } else {
        0.0
    }
    .clamp(0.0, 1.0);
    (point.0 - start.0 - t * dx).powi(2) + (point.1 - start.1 - t * dy).powi(2)
}

#[cfg(test)]
mod union_tests {
    use super::*;

    fn rectangle(a: f64, b: f64) -> Vec<Point> {
        vec![(a, 0.0), (b, 0.0), (b, 1.0), (a, 1.0)]
    }

    #[test]
    fn union_is_geometric_not_maximum_or_alpha_over() {
        let mut mask = tiny_skia::Mask::new(1, 1).unwrap();
        fill_union_coverage(&[rectangle(0.0, 0.25), rectangle(0.75, 1.0)], &mut mask).unwrap();
        assert_eq!(mask.data(), &[128]);
        fill_union_coverage(&[rectangle(0.0, 0.6), rectangle(0.4, 1.0)], &mut mask).unwrap();
        assert_eq!(mask.data(), &[255]);
        fill_union_coverage(&[rectangle(0.0, 0.5), rectangle(0.0, 0.5)], &mut mask).unwrap();
        assert_eq!(mask.data(), &[128]);
    }

    #[test]
    fn crossing_edges_partition_a_pixel_and_work_is_bounded() {
        let triangles = vec![
            vec![(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)],
            vec![(1.0, 1.0), (1.0, 0.0), (0.0, 1.0)],
        ];
        let mut mask = tiny_skia::Mask::new(1, 1).unwrap();
        fill_union_coverage(&triangles, &mut mask).unwrap();
        assert_eq!(mask.data(), &[255]);
        let mut work = 16_777_216;
        assert!(union_area(&triangles, &mut work).is_err());
        // Vertical boundary limits do not add phantom area on either side of a narrow rectangle.
        let mut work = 0;
        assert!(
            (union_area(&[rectangle(0.2, 0.3), rectangle(0.7, 0.8)], &mut work).unwrap() - 0.2)
                .abs()
                < 1e-12
        );
    }
}
