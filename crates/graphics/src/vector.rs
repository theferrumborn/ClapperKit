//! Existing tiny-skia 0.12 stroke geometry adapter; no rasterization or external renderer.
//!
//! Named SVG paths use the same bounded XML/usvg admission as static SVG rendering. Import returns
//! geometry in SVG viewport coordinates with ancestor/viewBox transforms baked in; it preserves
//! Close and fill rule and elevates quadratics to cubics. Paint, opacity and source stroke styling
//! are deliberately absent from this geometry API: the consuming scene supplies paint and stroke.
//! Clipped geometry, missing/non-path IDs and non-renderable paths are rejected. Resource resolvers
//! stay disabled. SVG animation is provided by the consuming versioned scene, not by executing SVG.

use crate::{SvgError, SvgLimits, checked_svg_document, isolated_svg_options, valid_id};
use resvg::{tiny_skia, usvg};
use rve_core::vector::{
    CompiledVectorPath, FillRule, LineCap, LineJoin, PathCommand, RevealRange, StrokeStyle,
    VectorError, VectorLimits, VectorPath,
};

#[cfg(test)]
#[path = "vector_import_tests.rs"]
mod import_tests;

/// Imports a uniquely named `<path>` as geometry; source paint is replaced by the caller's style.
pub fn import_svg_path(
    data: &[u8],
    path_id: &str,
    svg_limits: &SvgLimits,
    vector_limits: &VectorLimits,
) -> Result<VectorPath, SvgError> {
    if !valid_id(path_id) {
        return Err(SvgError::Invalid("invalid named path ID".into()));
    }
    let document = checked_svg_document(data, svg_limits)?;
    let selected = document
        .descendants()
        .find(|node| node.is_element() && node.attribute("id") == Some(path_id))
        .ok_or_else(|| SvgError::Invalid(format!("missing SVG path #{path_id}")))?;
    if selected.tag_name().name() != "path" {
        return Err(SvgError::Unsupported(format!(
            "named geometry #{path_id} must be a <path>"
        )));
    }
    for ancestor in selected.ancestors().filter(|node| node.is_element()) {
        if matches!(ancestor.tag_name().name(), "defs" | "clipPath") {
            return Err(SvgError::Unsupported(
                "named path must belong to the visible SVG tree".into(),
            ));
        }
        if ancestor
            .attribute("clip-path")
            .is_some_and(|value| value.trim() != "none")
        {
            return Err(SvgError::Unsupported(
                "named path import cannot represent ancestor or path clipping".into(),
            ));
        }
    }
    // fill-rule is inherited even on a stroke-only path whose usvg Fill is absent.
    let mut fill_rule = FillRule::NonZero;
    for ancestor in selected.ancestors().filter(|node| node.is_element()) {
        match ancestor.attribute("fill-rule").map(str::trim) {
            None | Some("inherit") => continue,
            Some("nonzero") => fill_rule = FillRule::NonZero,
            Some("evenodd") => fill_rule = FillRule::EvenOdd,
            Some(_) => return Err(SvgError::Invalid("unsupported fill-rule value".into())),
        }
        break;
    }
    let tree = usvg::Tree::from_xmltree(&document, &isolated_svg_options())
        .map_err(|error| SvgError::Invalid(error.to_string()))?;
    let Some(usvg::Node::Path(path)) = tree.node_by_id(path_id) else {
        return Err(SvgError::Unsupported(
            "named SVG path is not a renderable path".into(),
        ));
    };
    if !path.is_visible() {
        return Err(SvgError::Unsupported("named SVG path is hidden".into()));
    }
    let commands = path.data().segments().count();
    if commands > vector_limits.max_commands {
        return Err(SvgError::Limit(
            "converted named path command budget".into(),
        ));
    }
    // usvg resolves the root viewBox and every ancestor transform without filesystem access.
    let transformed = path
        .data()
        .clone()
        .transform(path.abs_transform())
        .ok_or_else(|| SvgError::Invalid("named path transform is not finite".into()))?;
    let path = from_tiny_skia(&transformed, fill_rule, vector_limits.max_commands)
        .map_err(import_vector_error)?;
    path.validate(vector_limits).map_err(import_vector_error)?;
    Ok(path)
}

fn import_vector_error(error: VectorError) -> SvgError {
    match error {
        VectorError::Limit(_) => SvgError::Limit(error.to_string()),
        _ => SvgError::Invalid(error.to_string()),
    }
}

pub fn to_tiny_skia(
    path: &VectorPath,
    limits: &VectorLimits,
) -> Result<(tiny_skia::Path, tiny_skia::FillRule), VectorError> {
    path.validate(limits)?;
    let mut builder = tiny_skia::PathBuilder::new();
    for command in &path.commands {
        match *command {
            PathCommand::Move { to } => builder.move_to(number(to[0])?, number(to[1])?),
            PathCommand::Line { to } => builder.line_to(number(to[0])?, number(to[1])?),
            PathCommand::Cubic {
                control1,
                control2,
                to,
            } => builder.cubic_to(
                number(control1[0])?,
                number(control1[1])?,
                number(control2[0])?,
                number(control2[1])?,
                number(to[0])?,
                number(to[1])?,
            ),
            PathCommand::Close {} => builder.close(),
        }
    }
    let fill = match path.fill_rule {
        FillRule::NonZero => tiny_skia::FillRule::Winding,
        FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
    };
    Ok((
        builder.finish().ok_or(VectorError::Invalid(
            "backend path requires drawable geometry",
        ))?,
        fill,
    ))
}

/// Produces a reusable filled outline. No dash, stroke or reveal work remains for the renderer.
pub fn stroke_outline(
    path: &CompiledVectorPath,
    style: &StrokeStyle,
    reveal: RevealRange,
    limits: &VectorLimits,
) -> Result<Option<VectorPath>, VectorError> {
    let polylines = path.stroke_centerlines(style, reveal, limits)?;
    if polylines.is_empty() {
        return Ok(None);
    }
    let vertices = polylines
        .iter()
        .try_fold(0usize, |sum, poly| sum.checked_add(poly.points.len()))
        .ok_or(VectorError::Limit("stroke input vertices"))?;
    // Audited 0.12 line stroker: at most five conics/join, at most16 quads/conic, plus caps/sides.
    // 128 commands per input vertex+contour conservatively bounds allocation BEFORE calling it.
    let admission = vertices
        .checked_add(polylines.len())
        .and_then(|n| n.checked_mul(128))
        .ok_or(VectorError::Limit("stroke expansion admission"))?;
    if admission > limits.max_output_vertices || admission > limits.max_work {
        return Err(VectorError::Limit("stroke expansion admission"));
    }
    let width = number(style.width)?;
    if width <= 0.0 {
        return Err(VectorError::Numerical(
            "stroke width underflows backend precision",
        ));
    }
    let miter_limit = number(style.miter_limit)?;
    let mut builder = tiny_skia::PathBuilder::new();
    for polyline in &polylines {
        let Some(first) = polyline.points.first() else {
            continue;
        };
        builder.move_to(number(first[0])?, number(first[1])?);
        let end = polyline.points.len()
            - usize::from(polyline.closed && polyline.points.first() == polyline.points.last());
        for point in &polyline.points[1..end] {
            builder.line_to(number(point[0])?, number(point[1])?);
        }
        if polyline.closed {
            builder.close();
        }
    }
    let source = builder
        .finish()
        .ok_or(VectorError::Invalid("empty stroke backend geometry"))?;
    let stroke = tiny_skia::Stroke {
        width,
        miter_limit,
        line_cap: match style.line_cap {
            LineCap::Butt => tiny_skia::LineCap::Butt,
            LineCap::Round => tiny_skia::LineCap::Round,
            LineCap::Square => tiny_skia::LineCap::Square,
        },
        line_join: match style.line_join {
            LineJoin::Miter => tiny_skia::LineJoin::Miter,
            LineJoin::Round => tiny_skia::LineJoin::Round,
            LineJoin::Bevel => tiny_skia::LineJoin::Bevel,
        },
        dash: None,
    };
    // tiny-skia's stroker tolerance is 1/(4*resolution_scale); keep the caller's scaled tolerance.
    let resolution_scale = number(0.25 / limits.tolerance)?;
    if resolution_scale <= 0.0 {
        return Err(VectorError::Numerical("stroke resolution scale underflow"));
    }
    let outline = source
        .stroke(&stroke, resolution_scale)
        .ok_or(VectorError::Numerical("stroke outline generation"))?;
    from_tiny_skia(&outline, FillRule::NonZero, limits.max_output_vertices).map(Some)
}

pub fn from_tiny_skia(
    path: &tiny_skia::Path,
    fill_rule: FillRule,
    max_commands: usize,
) -> Result<VectorPath, VectorError> {
    let mut commands = Vec::new();
    let mut current = [0.0; 2];
    let mut start = current;
    let point = |p: tiny_skia::Point| [f64::from(p.x), f64::from(p.y)];
    for segment in path.segments() {
        if commands.len() >= max_commands {
            return Err(VectorError::Limit("converted path commands"));
        }
        commands.push(match segment {
            tiny_skia::PathSegment::MoveTo(p) => {
                current = point(p);
                start = current;
                PathCommand::Move { to: current }
            }
            tiny_skia::PathSegment::LineTo(p) => {
                current = point(p);
                PathCommand::Line { to: current }
            }
            tiny_skia::PathSegment::QuadTo(control, end) => {
                let control = point(control);
                let end = point(end);
                // Exact degree elevation preserves quadratic geometry in the public cubic-only format.
                let control1 = [
                    current[0] / 3.0 + control[0] * 2.0 / 3.0,
                    current[1] / 3.0 + control[1] * 2.0 / 3.0,
                ];
                let control2 = [
                    end[0] / 3.0 + control[0] * 2.0 / 3.0,
                    end[1] / 3.0 + control[1] * 2.0 / 3.0,
                ];
                current = end;
                PathCommand::Cubic {
                    control1,
                    control2,
                    to: end,
                }
            }
            tiny_skia::PathSegment::CubicTo(a, b, end) => {
                current = point(end);
                PathCommand::Cubic {
                    control1: point(a),
                    control2: point(b),
                    to: current,
                }
            }
            tiny_skia::PathSegment::Close => {
                current = start;
                PathCommand::Close {}
            }
        });
    }
    Ok(VectorPath {
        commands,
        fill_rule,
    })
}

fn number(value: f64) -> Result<f32, VectorError> {
    let result = value as f32;
    if value.is_finite() && result.is_finite() {
        Ok(result)
    } else {
        Err(VectorError::Numerical("backend f32 coordinates"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line() -> VectorPath {
        VectorPath {
            commands: vec![
                PathCommand::Move { to: [0.0, 0.0] },
                PathCommand::Line { to: [10.0, 0.0] },
            ],
            fill_rule: FillRule::NonZero,
        }
    }
    fn outline(style: StrokeStyle) -> rve_core::vector::CompiledVectorPath {
        let limits = VectorLimits::default();
        let output = stroke_outline(
            &line().compile(&limits).unwrap(),
            &style,
            RevealRange::default(),
            &limits,
        )
        .unwrap()
        .unwrap();
        output
            .compile(&VectorLimits {
                max_commands: limits.max_output_vertices,
                ..limits
            })
            .unwrap()
    }
    #[test]
    fn butt_round_square_caps_have_distinct_geometry() {
        let limits = VectorLimits::default();
        let butt = outline(StrokeStyle {
            width: 2.0,
            ..StrokeStyle::default()
        });
        assert!(butt.contains([5.0, 0.5], &limits).unwrap());
        assert!(!butt.contains([-0.5, 0.0], &limits).unwrap());
        let round = outline(StrokeStyle {
            width: 2.0,
            line_cap: LineCap::Round,
            ..StrokeStyle::default()
        });
        assert!(round.contains([-0.75, 0.0], &limits).unwrap());
        assert!(!round.contains([-0.9, 0.9], &limits).unwrap());
        let square = outline(StrokeStyle {
            width: 2.0,
            line_cap: LineCap::Square,
            ..StrokeStyle::default()
        });
        assert!(square.contains([-0.9, 0.9], &limits).unwrap());
    }

    #[test]
    fn reveal_dash_and_closed_stroke_holes_preserve_geometry() {
        let limits = VectorLimits::default();
        let path = line().compile(&limits).unwrap();
        let style = StrokeStyle {
            width: 2.0,
            dash_array: vec![2.0, 2.0],
            ..StrokeStyle::default()
        };
        let output = stroke_outline(
            &path,
            &style,
            RevealRange {
                start: 0.1,
                end: 0.9,
            },
            &limits,
        )
        .unwrap()
        .unwrap();
        let compiled = output.compile(&limits).unwrap();
        assert!(compiled.contains([1.5, 0.0], &limits).unwrap());
        assert!(!compiled.contains([3.0, 0.0], &limits).unwrap());
        assert!(compiled.contains([8.5, 0.0], &limits).unwrap());
        assert!(!compiled.contains([9.5, 0.0], &limits).unwrap());
        let path = VectorPath {
            commands: vec![
                PathCommand::Move { to: [0.0, 0.0] },
                PathCommand::Line { to: [10.0, 0.0] },
                PathCommand::Line { to: [10.0, 10.0] },
                PathCommand::Line { to: [0.0, 10.0] },
                PathCommand::Close {},
            ],
            fill_rule: FillRule::NonZero,
        };
        let output = stroke_outline(
            &path.compile(&limits).unwrap(),
            &StrokeStyle {
                width: 2.0,
                ..StrokeStyle::default()
            },
            RevealRange::default(),
            &limits,
        )
        .unwrap()
        .unwrap()
        .compile(&limits)
        .unwrap();
        assert!(!output.contains([5.0, 5.0], &limits).unwrap());
        assert!(output.contains([0.5, 5.0], &limits).unwrap());
    }

    #[test]
    fn adapter_keeps_even_odd_fill_and_rejects_numeric_or_expansion_limits() {
        let limits = VectorLimits::default();
        let mut path = line();
        path.commands = vec![
            PathCommand::Move { to: [0.0, 0.0] },
            PathCommand::Line { to: [10.0, 0.0] },
            PathCommand::Line { to: [10.0, 10.0] },
            PathCommand::Line { to: [0.0, 10.0] },
            PathCommand::Close {},
            PathCommand::Move { to: [2.0, 2.0] },
            PathCommand::Line { to: [8.0, 2.0] },
            PathCommand::Line { to: [8.0, 8.0] },
            PathCommand::Line { to: [2.0, 8.0] },
            PathCommand::Close {},
        ];
        path.fill_rule = FillRule::EvenOdd;
        let (backend, fill) = to_tiny_skia(&path, &limits).unwrap();
        let mut pixmap = tiny_skia::Pixmap::new(12, 12).unwrap();
        pixmap.fill_path(
            &backend,
            &tiny_skia::Paint::default(),
            fill,
            tiny_skia::Transform::identity(),
            None,
        );
        assert_eq!(pixmap.pixel(5, 5).unwrap().alpha(), 0);
        assert_eq!(pixmap.pixel(1, 1).unwrap().alpha(), 255);
        assert_eq!(
            from_tiny_skia(&backend, FillRule::EvenOdd, 100).unwrap(),
            path
        );
        assert!(
            stroke_outline(
                &line().compile(&limits).unwrap(),
                &StrokeStyle::default(),
                RevealRange::default(),
                &VectorLimits {
                    max_output_vertices: 100,
                    ..limits
                }
            )
            .is_err()
        );
        let mut huge = line();
        huge.commands[1] = PathCommand::Line {
            to: [f64::MAX, 0.0],
        };
        assert!(to_tiny_skia(&huge, &limits).is_err());
    }

    #[test]
    fn miter_bevel_round_joins_and_miter_limit_are_distinct() {
        let limits = VectorLimits::default();
        let mut path = line();
        path.commands[1] = PathCommand::Line { to: [5.0, 0.0] };
        path.commands.push(PathCommand::Line { to: [5.0, 5.0] });
        let compiled = path.compile(&limits).unwrap();
        let build = |join, miter_limit| {
            stroke_outline(
                &compiled,
                &StrokeStyle {
                    width: 2.0,
                    line_join: join,
                    miter_limit,
                    ..StrokeStyle::default()
                },
                RevealRange::default(),
                &limits,
            )
            .unwrap()
            .unwrap()
            .compile(&limits)
            .unwrap()
        };
        assert!(
            build(LineJoin::Miter, 4.0)
                .contains([5.9, -0.9], &limits)
                .unwrap()
        );
        assert!(
            !build(LineJoin::Miter, 1.0)
                .contains([5.9, -0.9], &limits)
                .unwrap()
        );
        assert!(
            !build(LineJoin::Bevel, 4.0)
                .contains([5.6, -0.6], &limits)
                .unwrap()
        );
        assert!(
            build(LineJoin::Round, 4.0)
                .contains([5.6, -0.6], &limits)
                .unwrap()
        );
        assert!(
            !build(LineJoin::Round, 4.0)
                .contains([5.9, -0.9], &limits)
                .unwrap()
        );
    }
}
