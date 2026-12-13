//! Convert a checked static SVG into independently editable native vector layers.
//!
//! Import is atomic: unsupported compositing and paint return a diagnostic before
//! the caller receives any layers. The normalized usvg tree remains unmodified.

use rve_graphics::SvgLimits;
use rve_graphics::svg_editable::{parse, tiny_skia, usvg};
use rve_scene::vector::{
    FillRule, LineCap, LineJoin, PathCommand, RevealRange, StrokeStyle, VectorLimits, VectorPath,
    VectorShape, VectorSource,
};
use rve_scene::{Composition, Content, Layer, Mask, Transform};
use serde_json::{Value, json};

/// Native layer IDs and their corresponding original SVG element IDs.
#[derive(Debug, Clone)]
pub struct SvgLayerOrigin {
    pub layer_id: String,
    pub source_id: String,
    pub paint: &'static str,
    /// None refers to the outer SVG composition supplied by the caller.
    pub composition: Option<String>,
}

/// The target surface and clock shared by all isolated SVG groups.
#[derive(Debug, Clone, Copy)]
pub struct SvgImportContext {
    pub width: u32,
    pub height: u32,
    pub duration_frames: u64,
}

/// Geometry is kept as inline paths so each imported draw can be edited directly.
#[derive(Debug, Clone)]
pub struct EditableSvg {
    pub viewport: [f64; 2],
    pub layers: Vec<Layer>,
    pub compositions: Vec<Composition>,
    pub origins: Vec<SvgLayerOrigin>,
}

/// Parse and convert the supported SVG subset without opening files or rendering.
/// `prefix` must be unique in the receiving composition.
pub fn import_svg(
    data: &[u8],
    prefix: &str,
    limits: &SvgLimits,
    context: SvgImportContext,
) -> Result<EditableSvg, String> {
    if prefix.is_empty()
        || prefix.len() > 96
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("SVG layer prefix must be 1–96 ASCII identifier characters".into());
    }
    let tree = parse(data, limits).map_err(|e| e.to_string())?;
    let viewport = [
        f64::from(tree.size().width()),
        f64::from(tree.size().height()),
    ];
    // Imported compositions must fit the same bounded surface admission as SVG previews.
    if viewport
        .iter()
        .any(|v| !v.is_finite() || *v <= 0.0 || *v > 16_384.0)
        || viewport[0].ceil() * viewport[1].ceil() > limits.max_pixels as f64
    {
        return Err("SVG viewport exceeds configured dimensions or pixel budget".into());
    }
    if context.width == 0
        || context.height == 0
        || context.width > 16_384
        || context.height > 16_384
        || u64::from(context.width) * u64::from(context.height) > limits.max_pixels
        || context.duration_frames == 0
    {
        return Err("SVG target dimensions, pixel budget or duration are invalid".into());
    }
    // Match the raster SVG route's centered contain fit, including its f32 arithmetic.
    let scale =
        (context.width as f32 / viewport[0] as f32).min(context.height as f32 / viewport[1] as f32);
    if !scale.is_finite() || scale <= 0.0 {
        return Err("SVG target contain fit is nonfinite".into());
    }
    let fit = tiny_skia::Transform::from_row(
        scale,
        0.0,
        0.0,
        scale,
        (context.width as f32 - viewport[0] as f32 * scale) * 0.5,
        (context.height as f32 - viewport[1] as f32 * scale) * 0.5,
    );
    let out = EditableSvg {
        viewport,
        layers: Vec::new(),
        compositions: Vec::new(),
        origins: Vec::new(),
    };
    let mut builder = Builder {
        prefix,
        context,
        fit,
        out,
        next_group: 0,
        layer_count: 0,
        command_count: 0,
        outline_work: 0,
    };
    builder.out.layers = walk(tree.root(), None, 0, &mut builder)?;
    Ok(builder.out)
}

struct Builder<'a> {
    prefix: &'a str,
    context: SvgImportContext,
    fit: tiny_skia::Transform,
    out: EditableSvg,
    next_group: usize,
    layer_count: usize,
    command_count: usize,
    // Bound the sum of all affine stroke expansion work, not just each path.
    outline_work: usize,
}

impl Builder<'_> {
    fn admit_layer(&mut self) -> Result<(), String> {
        if self.layer_count >= 4096 {
            return Err("SVG import exceeds native layer limit".into());
        }
        self.layer_count += 1;
        Ok(())
    }
}

fn walk(
    group: &usvg::Group,
    owner: Option<&str>,
    isolation_depth: usize,
    builder: &mut Builder<'_>,
) -> Result<Vec<Layer>, String> {
    if group.mask().is_some()
        || !group.filters().is_empty()
        || group.blend_mode() != usvg::BlendMode::Normal
    {
        return Err(format!(
            "SVG group {:?}: mask, filter or non-normal blend is not supported",
            group.id()
        ));
    }
    if group.children().is_empty() {
        return Ok(Vec::new());
    }
    let first_group = builder.next_group;
    let first_command = builder.command_count;
    let clips = match group.clip_path() {
        Some(clip) => {
            crate::svg_editable_clip::clip_paths(clip, group.abs_transform(), builder.fit)?
        }
        None => Vec::new(),
    };
    for path in clips.iter().flatten() {
        // Clip geometry participates in the same aggregate budget as visible vectors.
        builder.command_count = builder
            .command_count
            .checked_add(path.commands.len())
            .ok_or("SVG vector command budget overflow")?;
        if builder.command_count > rve_scene::ResourceLimits::default().max_total_vector_commands {
            return Err("SVG import exceeds total native vector command budget".into());
        }
    }
    // Opacity applies to the result of the group's children, not to each child.
    let isolated = group.opacity().get() != 1.0 || group.isolate() || !clips.is_empty();
    let wrappers = if isolated { clips.len().max(1) } else { 0 };
    // The caller adds one wrapper; ancestors in an existing project are checked separately.
    let child_depth = isolation_depth
        .checked_add(wrappers)
        .ok_or("SVG composition depth overflow")?;
    if child_depth >= rve_scene::ResourceLimits::default().max_composition_depth {
        return Err("SVG import exceeds native composition depth limit".into());
    }
    let mut ids = Vec::with_capacity(wrappers);
    for _ in 0..wrappers {
        // Leave one composition slot for the outer SVG wrapper.
        if builder.next_group >= 255 {
            return Err("SVG import exceeds native composition limit".into());
        }
        let id = format!("{}-group-{:04}", builder.prefix, builder.next_group);
        builder.next_group += 1;
        ids.push(id);
    }
    let child_owner = ids.first().map(String::as_str).or(owner);
    let mut layers = Vec::new();
    for node in group.children() {
        match node {
            usvg::Node::Group(child) => {
                layers.extend(walk(child, child_owner, child_depth, builder)?)
            }
            usvg::Node::Path(path) if path.is_visible() => {
                add_path(path, child_owner, builder, &mut layers)?
            }
            usvg::Node::Path(_) => {}
            _ => {
                return Err(format!(
                    "SVG node {:?}: non-vector content is not supported",
                    node.id()
                ));
            }
        }
    }
    if isolated {
        if layers.is_empty() {
            // Empty groups allocate no native composition or mask geometry.
            builder.next_group = first_group;
            builder.command_count = first_command;
            return Ok(Vec::new());
        }
        for (index, id) in ids.iter().enumerate() {
            builder.admit_layer()?;
            builder.out.compositions.push(Composition {
                id: id.clone(),
                width: builder.context.width,
                height: builder.context.height,
                duration_frames: builder.context.duration_frames,
                seed: 0,
                background: [0.0; 4],
                font_scope: None,
                layers,
                camera: None,
                rig: None,
                pixel_canvas: None,
            });
            let layer_id = format!("{id}-instance");
            let outermost = index + 1 == ids.len();
            // Apply group opacity once after every intersecting clip has been applied.
            let opacity = if outermost {
                group.opacity().get()
            } else {
                1.0
            };
            let mut layer: Layer = serde_json::from_value(json!({
                "id": layer_id, "content": {"type":"composition", "composition":id},
                "color":[1.0,1.0,1.0,1.0], "transform":{"opacity":opacity}, "end_frame":null
            }))
            .map_err(|error| {
                format!(
                    "SVG group {:?}: cannot create native layer: {error}",
                    group.id()
                )
            })?;
            if let Some(path) = clips.get(index) {
                let (content, transform) = match path {
                    Some(path) => (
                        Content::Vector {
                            shape: VectorShape {
                                source: VectorSource::Inline { path: path.clone() },
                                fill: true,
                                stroke: None,
                                reveal: None,
                                morph: None,
                            },
                        },
                        Transform::default(),
                    ),
                    // An empty clip must remain fully transparent, not become no clip.
                    None => (
                        Content::Rect {
                            width: 1.0,
                            height: 1.0,
                            radius: 0.0,
                        },
                        Transform {
                            opacity: 0.0,
                            ..Transform::default()
                        },
                    ),
                };
                layer.mask = Some(Mask {
                    content,
                    transform,
                    animations: Vec::new(),
                    invert: false,
                });
            }
            builder.out.origins.push(SvgLayerOrigin {
                layer_id,
                source_id: group.id().to_owned(),
                paint: if outermost { "group" } else { "clip" },
                composition: ids
                    .get(index + 1)
                    .map(String::as_str)
                    .or(owner)
                    .map(str::to_owned),
            });
            layers = vec![layer];
        }
        Ok(layers)
    } else {
        Ok(layers)
    }
}

fn point(mut p: tiny_skia::Point, transform: tiny_skia::Transform) -> [f64; 2] {
    transform.map_point(&mut p);
    [f64::from(p.x), f64::from(p.y)]
}

pub(super) fn geometry(
    path: &usvg::Path,
    fill_rule: FillRule,
    m: tiny_skia::Transform,
) -> Result<VectorPath, String> {
    let mut commands = Vec::new();
    let mut current = [0.0, 0.0];
    let mut start = current;
    for segment in path.data().segments() {
        let cmd = match segment {
            tiny_skia::PathSegment::MoveTo(p) => {
                current = point(p, m);
                start = current;
                PathCommand::Move { to: current }
            }
            tiny_skia::PathSegment::LineTo(p) => {
                current = point(p, m);
                PathCommand::Line { to: current }
            }
            tiny_skia::PathSegment::QuadTo(c, p) => {
                let control = point(c, m);
                let to = point(p, m);
                // Exact quadratic-to-cubic conversion preserves authored curve geometry.
                let control1 = [
                    current[0] + (control[0] - current[0]) * (2.0 / 3.0),
                    current[1] + (control[1] - current[1]) * (2.0 / 3.0),
                ];
                let control2 = [
                    to[0] + (control[0] - to[0]) * (2.0 / 3.0),
                    to[1] + (control[1] - to[1]) * (2.0 / 3.0),
                ];
                current = to;
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                }
            }
            tiny_skia::PathSegment::CubicTo(a, b, p) => {
                let to = point(p, m);
                current = to;
                PathCommand::Cubic {
                    control1: point(a, m),
                    control2: point(b, m),
                    to,
                }
            }
            tiny_skia::PathSegment::Close => {
                current = start;
                PathCommand::Close {}
            }
        };
        commands.push(cmd);
        if commands.len() > 16_384 {
            return Err(format!(
                "SVG path {:?} exceeds native vector command limit",
                path.id()
            ));
        }
    }
    if commands.iter().any(|command| {
        let finite = |p: &[f64; 2]| p.iter().all(|v| v.is_finite());
        match command {
            PathCommand::Move { to } | PathCommand::Line { to } => !finite(to),
            PathCommand::Cubic {
                control1,
                control2,
                to,
            } => !finite(control1) || !finite(control2) || !finite(to),
            PathCommand::Close {} => false,
        }
    }) {
        return Err(format!(
            "SVG path {:?}: nonfinite transformed coordinates",
            path.id()
        ));
    }
    let result = VectorPath {
        commands,
        fill_rule,
    };
    result
        .validate(&VectorLimits::default())
        .map_err(|e| format!("SVG path {:?}: {e}", path.id()))?;
    Ok(result)
}

// A transformed stroke is representable as a constant native width only when
// its transform is a similarity, including rotations and reflections.
fn similarity(m: tiny_skia::Transform) -> Option<f64> {
    let a = f64::from(m.sx);
    let b = f64::from(m.ky);
    let c = f64::from(m.kx);
    let d = f64::from(m.sy);
    let x = a * a + b * b;
    let y = c * c + d * d;
    let tolerance = 1e-6 * x.max(y);
    (x.is_finite()
        && y.is_finite()
        && x > 0.0
        && (x - y).abs() <= tolerance
        && (a * c + b * d).abs() <= tolerance)
        .then(|| x.sqrt())
}

fn linear_gradient_endpoints(
    gradient: &usvg::LinearGradient,
    transform: tiny_skia::Transform,
) -> Result<([f64; 2], [f64; 2]), String> {
    let start = point(
        tiny_skia::Point::from_xy(gradient.x1(), gradient.y1()),
        transform,
    );
    // Preserve the previously admitted path exactly for rotation, reflection and uniform scale.
    let end = if similarity(transform).is_some() {
        point(
            tiny_skia::Point::from_xy(gradient.x2(), gradient.y2()),
            transform,
        )
    } else {
        let [a, b, c, d] = [transform.sx, transform.ky, transform.kx, transform.sy].map(f64::from);
        let vx = f64::from(gradient.x2()) - f64::from(gradient.x1());
        let vy = f64::from(gradient.y2()) - f64::from(gradient.y1());
        let determinant = a * d - b * c;
        let squared_source_length = vx * vx + vy * vy;
        // A scalar gradient is a covector. Transforming both endpoints directly
        // changes its level sets under shear or nonuniform scaling.
        let nx = d * vx - b * vy;
        let ny = -c * vx + a * vy;
        let squared_normal_length = nx * nx + ny * ny;
        if !determinant.is_finite()
            || determinant == 0.0
            || !squared_source_length.is_finite()
            || squared_source_length == 0.0
            || !squared_normal_length.is_finite()
            || squared_normal_length == 0.0
        {
            return Err(format!(
                "SVG gradient {:?}: singular or nonfinite affine transform",
                gradient.id()
            ));
        }
        let scale = determinant * squared_source_length / squared_normal_length;
        [start[0] + nx * scale, start[1] + ny * scale]
    };
    let limit = rve_scene::ResourceLimits::default().max_abs_coordinate;
    let length = (end[0] - start[0]).hypot(end[1] - start[1]);
    // GPU gradient parameters store inverse extent in f32.
    let inverse_gpu = (1.0 / length) as f32;
    if start
        .iter()
        .chain(&end)
        .any(|value| !value.is_finite() || value.abs() > limit)
        || !length.is_finite()
        || length == 0.0
        || !inverse_gpu.is_finite()
        || inverse_gpu == 0.0
    {
        return Err(format!(
            "SVG gradient {:?}: transformed endpoints exceed native numerical limits",
            gradient.id()
        ));
    }
    Ok((start, end))
}

fn paint(
    paint: &usvg::Paint,
    opacity: f32,
    transform: tiny_skia::Transform,
) -> Result<([f32; 4], Option<Value>), String> {
    let rgba = |c: usvg::Color, alpha: f32| {
        [
            f32::from(c.red) / 255.0,
            f32::from(c.green) / 255.0,
            f32::from(c.blue) / 255.0,
            alpha,
        ]
    };
    match paint {
        usvg::Paint::Color(c) => Ok((rgba(*c, opacity), None)),
        usvg::Paint::LinearGradient(g) => {
            if g.spread_method() != usvg::SpreadMethod::Pad
                || g.stops().len() < 2
                || g.stops().len() > 16
            {
                return Err(format!(
                    "SVG gradient {:?}: native gradients require 2–16 pad stops",
                    g.id()
                ));
            }
            // tiny-skia 0.12 chooses the final pad stop for a degenerate source
            // gradient before applying its transform. A large affine scale must
            // not turn that solid fallback into a new visible gradient.
            let source_length = (tiny_skia::Point::from_xy(g.x2(), g.y2())
                - tiny_skia::Point::from_xy(g.x1(), g.y1()))
            .length();
            if !source_length.is_finite() {
                return Err(format!(
                    "SVG gradient {:?}: nonfinite source length",
                    g.id()
                ));
            }
            if source_length <= 1.0 / 32768.0 {
                let stop = g.stops().last().expect("admitted gradient has stops");
                return Ok((rgba(stop.color(), stop.opacity().get() * opacity), None));
            }
            let combined = transform.pre_concat(g.transform());
            let (start, end) = linear_gradient_endpoints(g, combined)?;
            let stops: Vec<_> = g.stops().iter().map(|s| json!({"offset":s.offset().get(),"color":rgba(s.color(), s.opacity().get()*opacity)})).collect();
            Ok((
                [1.0, 1.0, 1.0, 1.0],
                Some(json!({"type":"linear_srgb","start":start,"end":end,"stops":stops})),
            ))
        }
        usvg::Paint::RadialGradient(g) => Err(format!(
            "SVG gradient {:?}: radial SVG paint is not yet representable with matching sRGB interpolation",
            g.id()
        )),
        usvg::Paint::Pattern(_) => {
            Err("SVG pattern paint is not supported by native vector layers".into())
        }
    }
}

fn svg_stroke_style(stroke: &usvg::Stroke) -> Result<StrokeStyle, String> {
    let line_cap = match stroke.linecap() {
        usvg::LineCap::Butt => LineCap::Butt,
        usvg::LineCap::Round => LineCap::Round,
        usvg::LineCap::Square => LineCap::Square,
    };
    let line_join = match stroke.linejoin() {
        usvg::LineJoin::Miter => LineJoin::Miter,
        usvg::LineJoin::Round => LineJoin::Round,
        usvg::LineJoin::Bevel => LineJoin::Bevel,
        usvg::LineJoin::MiterClip => {
            return Err("SVG miter-clip stroke join is not supported".into());
        }
    };
    let style = StrokeStyle {
        width: f64::from(stroke.width().get()),
        line_cap,
        line_join,
        miter_limit: f64::from(stroke.miterlimit().get()),
        dash_array: stroke
            .dasharray()
            .unwrap_or_default()
            .iter()
            .map(|v| f64::from(*v))
            .collect(),
        dash_offset: f64::from(stroke.dashoffset()),
    };
    style
        .validate(&VectorLimits::default())
        .map_err(|error| format!("SVG stroke: {error}"))?;
    Ok(style)
}

fn affine_stroke_outline(
    path: &usvg::Path,
    style: &StrokeStyle,
    transform: tiny_skia::Transform,
    builder: &mut Builder<'_>,
) -> Result<Option<VectorPath>, String> {
    // The Frobenius norm bounds device-space curve error under any affine map.
    let scale = f64::from(transform.sx)
        .hypot(f64::from(transform.ky))
        .hypot(f64::from(transform.kx).hypot(f64::from(transform.sy)));
    if !scale.is_finite() || scale == 0.0 {
        return Err(format!(
            "SVG path {:?}: invalid stroke transform",
            path.id()
        ));
    }
    let mut limits = VectorLimits::default();
    limits.tolerance /= scale.max(1.0);
    let source = geometry(path, FillRule::NonZero, tiny_skia::Transform::identity())?;
    let compiled = source
        .compile(&limits)
        .map_err(|error| format!("SVG stroke {:?}: {error}", path.id()))?;
    let edges = compiled
        .polylines()
        .iter()
        .try_fold(0usize, |count, polyline| {
            count.checked_add(polyline.points.len().saturating_sub(1))
        })
        .ok_or("SVG stroke edge count overflow")?;
    let pattern_count = style.dash_array.len()
        * if style.dash_array.len() % 2 == 1 {
            2
        } else {
            1
        };
    let dash_intervals = if pattern_count == 0 {
        0
    } else {
        let period = style.dash_array.iter().sum::<f64>()
            * if style.dash_array.len() % 2 == 1 {
                2.0
            } else {
                1.0
            };
        let intervals = (compiled.length() / period).ceil() * pattern_count as f64
            + compiled.polylines().len() as f64 * pattern_count as f64;
        if !intervals.is_finite() || intervals > limits.max_work as f64 {
            return Err(format!(
                "SVG stroke {:?}: aggregate dash work exceeds limit",
                path.id()
            ));
        }
        intervals as usize
    };
    // Include the audited stroker's 128-commands-per-vertex allowance and dash phase scans.
    let work = edges
        .checked_add(dash_intervals)
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_mul(256 + pattern_count))
        .ok_or("SVG stroke expansion work overflow")?;
    builder.outline_work = builder
        .outline_work
        .checked_add(work)
        .ok_or("SVG stroke work overflow")?;
    if builder.outline_work > limits.max_work {
        return Err("SVG import exceeds aggregate affine stroke work budget".into());
    }
    let outline =
        rve_graphics::vector::stroke_outline(&compiled, style, RevealRange::default(), &limits)
            .map_err(|error| format!("SVG stroke {:?}: {error}", path.id()))?;
    let Some(outline) = outline else {
        return Ok(None);
    };
    // The geometry may be editable only if it fits the native path command budget.
    if outline.commands.len() > VectorLimits::default().max_commands {
        return Err(format!(
            "SVG stroke {:?}: outline exceeds native path command budget",
            path.id()
        ));
    }
    let (native, _) = rve_graphics::vector::to_tiny_skia(&outline, &limits)
        .map_err(|error| format!("SVG stroke {:?}: {error}", path.id()))?;
    let transformed = native
        .transform(transform)
        .ok_or_else(|| format!("SVG stroke {:?}: nonfinite outline transform", path.id()))?;
    let result =
        rve_graphics::vector::from_tiny_skia(&transformed, FillRule::NonZero, limits.max_commands)
            .map_err(|error| format!("SVG stroke {:?}: {error}", path.id()))?;
    result
        .validate(&VectorLimits::default())
        .map_err(|error| format!("SVG stroke {:?}: {error}", path.id()))?;
    let coordinate_limit = rve_scene::ResourceLimits::default().max_abs_coordinate;
    for command in &result.commands {
        let finite = |p: &[f64; 2]| {
            p.iter()
                .all(|v| v.is_finite() && v.abs() <= coordinate_limit)
        };
        let valid = match command {
            PathCommand::Move { to } | PathCommand::Line { to } => finite(to),
            PathCommand::Cubic {
                control1,
                control2,
                to,
            } => finite(control1) && finite(control2) && finite(to),
            PathCommand::Close {} => true,
        };
        if !valid {
            return Err(format!(
                "SVG stroke {:?}: outline exceeds coordinate budget",
                path.id()
            ));
        }
    }
    Ok(Some(result))
}

fn add_path(
    path: &usvg::Path,
    owner: Option<&str>,
    builder: &mut Builder<'_>,
    layers: &mut Vec<Layer>,
) -> Result<(), String> {
    let transform = builder.fit.pre_concat(path.abs_transform());
    let commands = path.data().segments().count();
    let draw_count = path.fill().is_some() as usize + path.stroke().is_some() as usize;
    // Bound the aggregate before allocating separately owned fill and stroke paths.
    let added = commands
        .checked_mul(draw_count)
        .ok_or("SVG vector command budget overflow")?;
    let total = builder
        .command_count
        .checked_add(added)
        .ok_or("SVG vector command budget overflow")?;
    if total > rve_scene::ResourceLimits::default().max_total_vector_commands {
        return Err("SVG import exceeds total native vector command budget".into());
    }
    builder.command_count = total;
    let mut draws: Vec<(&str, Value, &usvg::Paint, f32)> = Vec::new();
    if let Some(fill) = path.fill() {
        let rule = match fill.rule() {
            usvg::FillRule::NonZero => FillRule::NonZero,
            usvg::FillRule::EvenOdd => FillRule::EvenOdd,
        };
        draws.push((
            "fill",
            json!({"source":{"type":"inline","path":geometry(path, rule, transform)?},"fill":true}),
            fill.paint(),
            fill.opacity().get(),
        ));
    }
    if let Some(stroke) = path.stroke() {
        let mut style = svg_stroke_style(stroke)
            .map_err(|error| format!("SVG path {:?}: {error}", path.id()))?;
        if let Some(scale) = similarity(transform) {
            style.width *= scale;
            style.dash_offset *= scale;
            for dash in &mut style.dash_array {
                *dash *= scale;
            }
            style
                .validate(&VectorLimits::default())
                .map_err(|error| format!("SVG stroke {:?}: {error}", path.id()))?;
            draws.push(("stroke", json!({"source":{"type":"inline","path":geometry(path, FillRule::NonZero, transform)?},"fill":false,"stroke":style}), stroke.paint(), stroke.opacity().get()));
        } else if let Some(outline) = affine_stroke_outline(path, &style, transform, builder)? {
            // The reserved source count covers the replacement; account for expansion too.
            builder.command_count = builder
                .command_count
                .checked_add(outline.commands.len().saturating_sub(commands))
                .ok_or("SVG vector command budget overflow")?;
            if builder.command_count
                > rve_scene::ResourceLimits::default().max_total_vector_commands
            {
                return Err("SVG import exceeds total native vector command budget".into());
            }
            // An expanded affine stroke remains editable as fill geometry, not a live-width stroke.
            draws.push((
                "stroke_outline",
                json!({"source":{"type":"inline","path":outline},"fill":true}),
                stroke.paint(),
                stroke.opacity().get(),
            ));
        }
    }
    if path.paint_order() == usvg::PaintOrder::StrokeAndFill {
        draws.reverse();
    }
    for (kind, shape, source_paint, opacity) in draws {
        builder.admit_layer()?;
        let id = format!("{}-{:04}-{}", builder.prefix, builder.layer_count - 1, kind);
        let (color, gradient) = paint(source_paint, opacity, transform)?;
        let layer: Layer = serde_json::from_value(json!({"id":id,"content":{"type":"vector","shape":shape},"color":color,"gradient":gradient,"end_frame":null}))
            .map_err(|e| format!("SVG path {:?}: cannot construct native layer: {e}", path.id()))?;
        builder.out.origins.push(SvgLayerOrigin {
            layer_id: id,
            source_id: path.id().to_owned(),
            paint: kind,
            composition: owner.map(str::to_owned),
        });
        layers.push(layer);
    }
    Ok(())
}
