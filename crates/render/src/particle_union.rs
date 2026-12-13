//! Vector boolean boundary extraction; the GPU still rasterizes every resulting edge.
use crate::RenderError;
type Point = (f64, f64);
type Cut = (f64, Point);

const MAX_WORK: usize = 67_108_864;
const MAX_CUTS: usize = 1_048_576;

fn charge(work: &mut usize, count: usize) -> Result<(), RenderError> {
    *work += count;
    if *work > MAX_WORK {
        return Err(RenderError::ResourceLimit(
            "particle vector boolean work (67108864)",
        ));
    }
    Ok(())
}
fn cross(a: Point, b: Point) -> f64 {
    a.0 * b.1 - a.1 * b.0
}
fn sub(a: Point, b: Point) -> Point {
    (a.0 - b.0, a.1 - b.1)
}
fn edge(poly: &[Point], index: usize) -> (Point, Point) {
    (poly[index], poly[(index + 1) % poly.len()])
}
fn parameter(point: Point, a: Point, b: Point) -> f64 {
    if (b.0 - a.0).abs() >= (b.1 - a.1).abs() {
        (point.0 - a.0) / (b.0 - a.0)
    } else {
        (point.1 - a.1) / (b.1 - a.1)
    }
}

#[cfg(test)]
pub(super) fn boundary(contours: &[Vec<Point>]) -> Result<Vec<(Point, Point)>, RenderError> {
    boundary_budgeted(contours, &mut 0)
}

// Boolean extraction is still geometry-only; all raster coverage remains on the GPU.
pub(super) fn boundary_budgeted(
    contours: &[Vec<Point>],
    work: &mut usize,
) -> Result<Vec<(Point, Point)>, RenderError> {
    let bounds: Vec<_> = contours
        .iter()
        .map(|poly| {
            poly.iter().fold(
                [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ],
                |mut b, p| {
                    b[0] = b[0].min(p.0);
                    b[1] = b[1].min(p.1);
                    b[2] = b[2].max(p.0);
                    b[3] = b[3].max(p.1);
                    b
                },
            )
        })
        .collect();
    let mut cuts: Vec<Vec<Vec<Cut>>> = contours
        .iter()
        .map(|poly| {
            (0..poly.len())
                .map(|index| {
                    let (a, b) = edge(poly, index);
                    vec![(0.0, a), (1.0, b)]
                })
                .collect()
        })
        .collect();
    let mut cut_count = contours.iter().map(|poly| poly.len() * 2).sum::<usize>();
    let mut neighbors = vec![Vec::new(); contours.len()];
    let mut neighbor_count = 0usize;
    for first in 0..contours.len() {
        for second in first + 1..contours.len() {
            charge(work, 1)?;
            let a = bounds[first];
            let b = bounds[second];
            if a[0] > b[2] || b[0] > a[2] || a[1] > b[3] || b[1] > a[3] {
                continue;
            }
            neighbor_count += 2;
            if neighbor_count > 1_048_576 {
                return Err(RenderError::ResourceLimit(
                    "particle boolean neighbors (1048576)",
                ));
            }
            neighbors[first].push(second);
            neighbors[second].push(first);
            for i in 0..contours[first].len() {
                let (a, b) = edge(&contours[first], i);
                let r = sub(b, a);
                if r == (0.0, 0.0) {
                    continue;
                }
                for j in 0..contours[second].len() {
                    charge(work, 1)?;
                    let (c, d) = edge(&contours[second], j);
                    let s = sub(d, c);
                    if s == (0.0, 0.0) {
                        continue;
                    }
                    let denominator = cross(r, s);
                    let q = sub(c, a);
                    let mut intersections = Vec::new();
                    if denominator != 0.0 {
                        let t = cross(q, s) / denominator;
                        let u = cross(q, r) / denominator;
                        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                            intersections.push((t, u, (a.0 + t * r.0, a.1 + t * r.1)));
                        }
                    } else if cross(q, r).abs() <= 1e-12 * (1.0 + r.0.abs() + r.1.abs()) {
                        // Collinear overlaps need endpoint cuts before choosing one boundary owner.
                        for point in [a, b, c, d] {
                            let t = parameter(point, a, b);
                            let u = parameter(point, c, d);
                            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                                intersections.push((t, u, point));
                            }
                        }
                    }
                    for (t, u, point) in intersections {
                        cut_count += 2;
                        if cut_count > MAX_CUTS {
                            return Err(RenderError::ResourceLimit(
                                "particle boolean intersection cuts (1048576)",
                            ));
                        }
                        cuts[first][i].push((t, point));
                        cuts[second][j].push((u, point));
                    }
                }
            }
        }
    }
    let mut output = Vec::new();
    for (index, poly) in contours.iter().enumerate() {
        for (i, points) in cuts[index].iter_mut().enumerate() {
            points.sort_by(|a, b| a.0.total_cmp(&b.0));
            points.dedup_by(|a, b| a.0 == b.0);
            let (original_a, original_b) = edge(poly, i);
            let direction = sub(original_b, original_a);
            for pair in points.windows(2) {
                let (a, b) = (pair[0].1, pair[1].1);
                if a == b {
                    continue;
                }
                let middle = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
                let mut visible = true;
                for other in neighbors[index].iter().copied() {
                    let other_poly = &contours[other];
                    charge(work, 1)?;
                    let bb = bounds[other];
                    if middle.0 < bb[0] || middle.0 > bb[2] || middle.1 < bb[1] || middle.1 > bb[3]
                    {
                        continue;
                    }
                    match contains(other_poly, middle, work)? {
                        Containment::Outside => {}
                        Containment::Inside => {
                            visible = false;
                            break;
                        }
                        Containment::Boundary(other_direction) => {
                            let dot =
                                direction.0 * other_direction.0 + direction.1 * other_direction.1;
                            if dot < 0.0 || other < index {
                                visible = false;
                                break;
                            }
                        }
                    }
                }
                if visible {
                    if output.len() >= 262_144 {
                        return Err(RenderError::ResourceLimit(
                            "particle union boundary edges (262144)",
                        ));
                    }
                    output.push((a, b));
                }
            }
        }
    }
    Ok(output)
}

enum Containment {
    Outside,
    Inside,
    Boundary(Point),
}
fn contains(poly: &[Point], point: Point, work: &mut usize) -> Result<Containment, RenderError> {
    let (mut positive, mut negative, mut boundary) = (false, false, None);
    for index in 0..poly.len() {
        charge(work, 1)?;
        let (a, b) = edge(poly, index);
        let direction = sub(b, a);
        if direction == (0.0, 0.0) {
            continue;
        }
        let value = cross(direction, sub(point, a));
        let epsilon = 1e-10 * (1.0 + direction.0.abs() + direction.1.abs());
        if value > epsilon {
            positive = true;
        } else if value < -epsilon {
            negative = true;
        } else {
            boundary = Some(direction);
        }
        if positive && negative {
            return Ok(Containment::Outside);
        }
    }
    Ok(match boundary {
        Some(direction) => Containment::Boundary(direction),
        None => Containment::Inside,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rectangle(a: f64, b: f64) -> Vec<Point> {
        vec![(a, 0.0), (b, 0.0), (b, 1.0), (a, 1.0)]
    }
    fn signed_area(edges: &[(Point, Point)]) -> f64 {
        edges
            .iter()
            .map(|(a, b)| cross(*a, *b) * 0.5)
            .sum::<f64>()
            .abs()
    }
    #[test]
    fn vector_boolean_removes_occluded_and_coincident_edges() {
        for (polys, area) in [
            (vec![rectangle(0.0, 0.5), rectangle(0.0, 0.5)], 0.5),
            (vec![rectangle(0.0, 0.6), rectangle(0.4, 1.0)], 1.0),
            (vec![rectangle(0.0, 0.5), rectangle(0.5, 1.0)], 1.0),
            (vec![rectangle(0.0, 0.25), rectangle(0.75, 1.0)], 0.5),
        ] {
            assert!((signed_area(&boundary(&polys).unwrap()) - area).abs() < 1e-12);
        }
    }

    #[test]
    fn boolean_boundary_preserves_holes_and_matches_independent_circle_lens_area() {
        let rectangle =
            |x: f64, y: f64, w: f64, h: f64| vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
        let ring = vec![
            rectangle(0.0, 0.0, 3.0, 1.0),
            rectangle(0.0, 2.0, 3.0, 1.0),
            rectangle(0.0, 1.0, 1.0, 1.0),
            rectangle(2.0, 1.0, 1.0, 1.0),
        ];
        assert!((signed_area(&boundary(&ring).unwrap()) - 8.0).abs() < 1e-12);
        let circle = |x: f64| {
            (0..512)
                .map(|step| {
                    let angle = std::f64::consts::TAU * f64::from(step) / 512.0;
                    (x + angle.cos(), angle.sin())
                })
                .collect::<Vec<_>>()
        };
        let actual = signed_area(&boundary(&[circle(0.0), circle(1.0)]).unwrap());
        // Independent equal-radius circle lens formula for center distance one and radius one.
        let reference = 2.0 * std::f64::consts::PI - (2.0 * 0.5f64.acos() - 0.5 * 3.0f64.sqrt());
        assert!((actual - reference).abs() < 0.001, "{actual}/{reference}");
        let mut work = MAX_WORK;
        assert!(charge(&mut work, 1).is_err());
    }
}
