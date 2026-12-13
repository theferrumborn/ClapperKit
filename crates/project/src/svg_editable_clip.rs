//! Convert bounded SVG clip unions and intersections into native vector masks.
//!
//! Each returned path describes one intersection; the caller must apply them in
//! separate isolated layers. None denotes an empty clip, not an absent clip.

use kurbo::{BezPath, PathEl, Point, Shape};
use linesweeper::sweep::Correctness;
use linesweeper::topology::{Topology, WindingNumber};
use rve_graphics::svg_editable::{tiny_skia, usvg};
use rve_scene::vector::{FillRule, PathCommand, VectorLimits, VectorPath};
use std::ops::{Add, AddAssign};

// A low input bound limits topology expansion before invoking the sweep algorithm.
const MAX_UNION_SHAPES: usize = 16;
const MAX_UNION_SEGMENTS: usize = 128;
const MAX_CLIP_INTERSECTIONS: usize = 16;
const MAX_CLIP_VISITS: usize = 10_000;
const MAX_CLIP_TREE_DEPTH: usize = 64;
const MAX_EXPRESSION_NODES: usize = 256;

/// Convert a clip chain into target-pixel paths, preserving individual fill rules.
/// Multi-shape clips are unioned; linked and common nested clips are intersections.
pub(super) fn clip_paths(
    clip: &usvg::ClipPath,
    owner_abs: tiny_skia::Transform,
    fit: tiny_skia::Transform,
) -> Result<Vec<Option<VectorPath>>, String> {
    let mut state = ClipState {
        paths: Vec::new(),
        visits: 0,
    };
    // resvg applies the referring group's complete transform before clip units.
    state.convert_clip(clip, fit.pre_concat(owner_abs), 0)?;
    Ok(state.paths)
}

struct ClipState {
    paths: Vec<Option<VectorPath>>,
    visits: usize,
}

struct NestedClip<'a> {
    clip: &'a usvg::ClipPath,
    owner: tiny_skia::Transform,
    first: usize,
    end: usize,
}

impl ClipState {
    fn visit(&mut self, depth: usize) -> Result<(), String> {
        self.visits = self
            .visits
            .checked_add(1)
            .ok_or("SVG clip traversal overflow")?;
        if self.visits > MAX_CLIP_VISITS || depth > MAX_CLIP_TREE_DEPTH {
            return Err("SVG clip traversal exceeds its work or depth budget".into());
        }
        Ok(())
    }

    fn convert_clip(
        &mut self,
        clip: &usvg::ClipPath,
        owner_transform: tiny_skia::Transform,
        depth: usize,
    ) -> Result<(), String> {
        self.visit(depth)?;
        // usvg has already incorporated objectBoundingBox units into this transform.
        let clip_transform = owner_transform.pre_concat(clip.transform());
        let mut shapes = Vec::new();
        let mut nested = Vec::new();
        self.collect_shapes(
            clip.root(),
            clip_transform,
            depth + 1,
            &mut shapes,
            &mut nested,
        )?;
        // Branch-local intersections must be evaluated before sibling union.
        let has_branch_clip = nested
            .iter()
            .any(|item| item.first != 0 || item.end != shapes.len());
        let shape = if has_branch_clip {
            // The bounded expression pass owns its own paths; release the scan copies.
            drop(shapes);
            let mut expression = ExpressionGeometry::default();
            let root =
                self.expression_group(clip.root(), clip_transform, depth + 1, &mut expression)?;
            evaluate_expression(&expression.shapes, &root)?
        } else {
            match shapes.len() {
                0 => None,
                1 => shapes.pop(),
                _ => union(&shapes)?,
            }
        };
        self.push(shape)?;
        if self.paths.last().is_some_and(Option::is_none) {
            // Further intersections cannot make an empty clipping region visible.
            return Ok(());
        }
        if !has_branch_clip {
            for item in nested {
                self.convert_clip(item.clip, item.owner, depth + 1)?;
            }
        }
        if let Some(next) = clip.clip_path() {
            // Linked clip paths use the referring owner transform, not this clip's transform.
            self.convert_clip(next, owner_transform, depth + 1)?;
        }
        Ok(())
    }

    fn collect_shapes<'a>(
        &mut self,
        group: &'a usvg::Group,
        clip_transform: tiny_skia::Transform,
        depth: usize,
        shapes: &mut Vec<VectorPath>,
        nested: &mut Vec<NestedClip<'a>>,
    ) -> Result<(), String> {
        self.visit(depth)?;
        let first = shapes.len();
        for node in group.children() {
            // Hidden nodes still consume traversal work when a clip is referenced repeatedly.
            self.visit(depth + 1)?;
            match node {
                usvg::Node::Path(path) if path.is_visible() => {
                    let Some(fill) = path.fill() else { continue };
                    // resvg skips fill geometry with zero two-dimensional extent.
                    if path.data().bounds().width() == 0.0 || path.data().bounds().height() == 0.0 {
                        continue;
                    }
                    if shapes.len() >= MAX_UNION_SHAPES {
                        return Err("SVG clip union exceeds the 16-shape budget".into());
                    }
                    let limits = VectorLimits::default();
                    if path.data().segments().count() > limits.max_commands {
                        return Err("SVG clip exceeds native vector command limit".into());
                    }
                    shapes.push(convert_shape(path, fill, clip_transform)?);
                }
                usvg::Node::Path(_) => {}
                usvg::Node::Group(child) => {
                    self.collect_shapes(child, clip_transform, depth + 1, shapes, nested)?
                }
                _ => return Err("SVG clip contains a non-vector child".into()),
            }
        }
        if first < shapes.len()
            && let Some(clip) = group.clip_path()
        {
            // This clip is relative to its clip-subtree group, not to the SVG root.
            nested.push(NestedClip {
                clip,
                owner: clip_transform.pre_concat(group.abs_transform()),
                first,
                end: shapes.len(),
            });
        }
        Ok(())
    }

    // This fallback constructs one bounded Boolean expression, avoiding the
    // exponential path expansion of repeatedly distributing intersections.
    fn expression_clip(
        &mut self,
        clip: &usvg::ClipPath,
        owner_transform: tiny_skia::Transform,
        depth: usize,
        geometry: &mut ExpressionGeometry,
    ) -> Result<ClipExpression, String> {
        self.visit(depth)?;
        let transform = owner_transform.pre_concat(clip.transform());
        let mut result = self.expression_group(clip.root(), transform, depth + 1, geometry)?;
        if !matches!(result, ClipExpression::Empty)
            && let Some(next) = clip.clip_path()
        {
            let next = self.expression_clip(next, owner_transform, depth + 1, geometry)?;
            result = geometry.intersect(result, next)?;
        }
        Ok(result)
    }

    fn expression_group(
        &mut self,
        group: &usvg::Group,
        clip_transform: tiny_skia::Transform,
        depth: usize,
        geometry: &mut ExpressionGeometry,
    ) -> Result<ClipExpression, String> {
        self.visit(depth)?;
        let mut children = Vec::new();
        for node in group.children() {
            // The expression pass shares the same visit budget as the initial scan.
            self.visit(depth + 1)?;
            let child = match node {
                usvg::Node::Path(path) if path.is_visible() => {
                    let Some(fill) = path.fill() else { continue };
                    if path.data().bounds().width() == 0.0 || path.data().bounds().height() == 0.0 {
                        continue;
                    }
                    // Count original commands before cloning or transforming the path.
                    geometry.admit_path(path.data().segments().count())?;
                    let index = geometry.shapes.len();
                    geometry
                        .shapes
                        .push(convert_shape(path, fill, clip_transform)?);
                    geometry.node()?;
                    ClipExpression::Shape(index)
                }
                usvg::Node::Path(_) => continue,
                usvg::Node::Group(child) => {
                    self.expression_group(child, clip_transform, depth + 1, geometry)?
                }
                _ => return Err("SVG clip contains a non-vector child".into()),
            };
            if !matches!(child, ClipExpression::Empty) {
                children.push(child);
            }
        }
        let mut result = match children.len() {
            0 => ClipExpression::Empty,
            1 => children.remove(0),
            _ => {
                geometry.node()?;
                ClipExpression::Union(children)
            }
        };
        if !matches!(result, ClipExpression::Empty)
            && let Some(clip) = group.clip_path()
        {
            let owner = clip_transform.pre_concat(group.abs_transform());
            let clip = self.expression_clip(clip, owner, depth + 1, geometry)?;
            result = geometry.intersect(result, clip)?;
        }
        Ok(result)
    }

    fn push(&mut self, path: Option<VectorPath>) -> Result<(), String> {
        if self.paths.len() >= MAX_CLIP_INTERSECTIONS {
            return Err("SVG clip intersections exceed native composition depth budget".into());
        }
        self.paths.push(path);
        Ok(())
    }
}

fn convert_shape(
    path: &usvg::Path,
    fill: &usvg::Fill,
    clip_transform: tiny_skia::Transform,
) -> Result<VectorPath, String> {
    let limits = VectorLimits::default();
    let transform = clip_transform.pre_concat(path.abs_transform());
    let transformed = path.data().clone().transform(transform).ok_or_else(|| {
        format!(
            "SVG clip path {:?} has invalid transformed geometry",
            path.id()
        )
    })?;
    let rule = match fill.rule() {
        usvg::FillRule::NonZero => FillRule::NonZero,
        usvg::FillRule::EvenOdd => FillRule::EvenOdd,
    };
    let result = rve_graphics::vector::from_tiny_skia(&transformed, rule, limits.max_commands)
        .map_err(|error| format!("SVG clip path conversion: {error}"))?;
    result
        .validate(&limits)
        .map_err(|error| format!("SVG clip path: {error}"))?;
    Ok(result)
}

enum ClipExpression {
    Empty,
    Shape(usize),
    Union(Vec<ClipExpression>),
    Intersect(Box<ClipExpression>, Box<ClipExpression>),
}

impl ClipExpression {
    fn contains(&self, winding: &Windings, shapes: &[VectorPath]) -> bool {
        match self {
            Self::Empty => false,
            Self::Shape(index) => match shapes[*index].fill_rule {
                FillRule::NonZero => winding.0[*index] != 0,
                FillRule::EvenOdd => winding.0[*index] % 2 != 0,
            },
            Self::Union(children) => children.iter().any(|child| child.contains(winding, shapes)),
            Self::Intersect(a, b) => a.contains(winding, shapes) && b.contains(winding, shapes),
        }
    }
}

#[derive(Default)]
struct ExpressionGeometry {
    shapes: Vec<VectorPath>,
    segments: usize,
    nodes: usize,
}

impl ExpressionGeometry {
    fn admit_path(&mut self, commands: usize) -> Result<(), String> {
        if self.shapes.len() >= MAX_UNION_SHAPES {
            return Err("SVG clip expression exceeds the 16-shape topology budget".into());
        }
        self.segments = self
            .segments
            .checked_add(commands)
            .ok_or("SVG clip expression command count overflow")?;
        if self.segments > MAX_UNION_SEGMENTS {
            return Err("SVG clip expression exceeds the 128-segment topology budget".into());
        }
        Ok(())
    }
    fn node(&mut self) -> Result<(), String> {
        self.nodes = self
            .nodes
            .checked_add(1)
            .ok_or("SVG clip expression node overflow")?;
        if self.nodes > MAX_EXPRESSION_NODES {
            return Err("SVG clip expression exceeds its node budget".into());
        }
        Ok(())
    }
    fn intersect(
        &mut self,
        a: ClipExpression,
        b: ClipExpression,
    ) -> Result<ClipExpression, String> {
        if matches!(a, ClipExpression::Empty) || matches!(b, ClipExpression::Empty) {
            return Ok(ClipExpression::Empty);
        }
        self.node()?;
        Ok(ClipExpression::Intersect(Box::new(a), Box::new(b)))
    }
}

fn evaluate_expression(
    shapes: &[VectorPath],
    expression: &ClipExpression,
) -> Result<Option<VectorPath>, String> {
    if matches!(expression, ClipExpression::Empty) {
        return Ok(None);
    }
    topology(shapes, |winding| expression.contains(winding, shapes))
}

// Per-shape winding values retain mixed even-odd/nonzero clip rules during union.
// This approach follows EffectCraft's MIT/Apache-2.0 `path::boolean` implementation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Windings([i32; MAX_UNION_SHAPES]);
impl Add for Windings {
    type Output = Self;
    fn add(mut self, rhs: Self) -> Self {
        self += rhs;
        self
    }
}
impl AddAssign for Windings {
    fn add_assign(&mut self, rhs: Self) {
        for (left, right) in self.0.iter_mut().zip(rhs.0) {
            *left += right;
        }
    }
}
impl WindingNumber for Windings {
    type Tag = usize;
    fn single(tag: usize, positive: bool) -> Self {
        let mut out = Self::default();
        out.0[tag] = if positive { 1 } else { -1 };
        out
    }
    fn of_tag(&self, tag: usize) -> Self {
        let mut out = Self::default();
        out.0[tag] = self.0[tag];
        out
    }
}

fn union(shapes: &[VectorPath]) -> Result<Option<VectorPath>, String> {
    topology(shapes, |winding| {
        shapes
            .iter()
            .enumerate()
            .any(|(index, shape)| match shape.fill_rule {
                FillRule::NonZero => winding.0[index] != 0,
                FillRule::EvenOdd => winding.0[index] % 2 != 0,
            })
    })
}

fn topology(
    shapes: &[VectorPath],
    inside: impl Fn(&Windings) -> bool,
) -> Result<Option<VectorPath>, String> {
    let mut segments = 0_usize;
    let mut paths = Vec::with_capacity(shapes.len());
    let mut magnitude = 0.0_f64;
    for shape in shapes {
        // Every move may require an implicit closing segment; count before allocating.
        segments = segments
            .checked_add(shape.commands.len())
            .ok_or("SVG clip union segment count overflow")?;
        if segments > MAX_UNION_SEGMENTS {
            return Err("SVG clip union exceeds the 128-segment topology budget".into());
        }
        let path = close_path(shape);
        let bbox = path.bounding_box();
        magnitude = magnitude
            .max(bbox.x0.abs())
            .max(bbox.y0.abs())
            .max(bbox.x1.abs())
            .max(bbox.y1.abs());
        if !magnitude.is_finite()
            || magnitude > rve_scene::ResourceLimits::default().max_abs_coordinate
        {
            return Err("SVG clip union coordinates exceed the scene coordinate budget".into());
        }
        paths.push(path);
    }
    let eps = (magnitude * f64::EPSILON * 64.0).max(1e-6);
    // ReallyCorrect preserves contour ordering; the algorithm still uses finite epsilon.
    let topology = Topology::<Windings>::from_paths_with_correctness(
        paths.iter().enumerate().map(|(index, path)| (path, index)),
        eps,
        Correctness::ReallyCorrect,
    )
    .map_err(|error| format!("SVG clip union topology: {error}"))?;
    let contours = topology.contours(inside);
    let mut commands = Vec::new();
    let mut current = [0.0, 0.0];
    for contour in contours.contours() {
        for element in contour.path.elements() {
            if commands.len() >= VectorLimits::default().max_commands {
                return Err("SVG clip union exceeds the native output command budget".into());
            }
            let point = |p: Point| [p.x, p.y];
            let command = match *element {
                PathEl::MoveTo(p) => {
                    current = point(p);
                    PathCommand::Move { to: current }
                }
                PathEl::LineTo(p) => {
                    current = point(p);
                    PathCommand::Line { to: current }
                }
                PathEl::QuadTo(c, p) => {
                    let c = point(c);
                    let to = point(p);
                    let control1 = [
                        current[0] + (c[0] - current[0]) * (2.0 / 3.0),
                        current[1] + (c[1] - current[1]) * (2.0 / 3.0),
                    ];
                    let control2 = [
                        to[0] + (c[0] - to[0]) * (2.0 / 3.0),
                        to[1] + (c[1] - to[1]) * (2.0 / 3.0),
                    ];
                    current = to;
                    PathCommand::Cubic {
                        control1,
                        control2,
                        to,
                    }
                }
                PathEl::CurveTo(a, b, p) => {
                    current = point(p);
                    PathCommand::Cubic {
                        control1: point(a),
                        control2: point(b),
                        to: current,
                    }
                }
                PathEl::ClosePath => PathCommand::Close {},
            };
            commands.push(command);
        }
    }
    if commands.is_empty() {
        return Ok(None);
    }
    // The sweep emits consistently oriented contours for either fill rule.
    let path = VectorPath {
        commands,
        fill_rule: FillRule::NonZero,
    };
    path.validate(&VectorLimits::default())
        .map_err(|error| format!("SVG clip union output: {error}"))?;
    Ok(Some(path))
}

fn close_path(shape: &VectorPath) -> BezPath {
    let mut path = BezPath::new();
    let mut drawing = false;
    let mut pending_start = None;
    for command in &shape.commands {
        match *command {
            PathCommand::Move { to } => {
                if drawing {
                    path.close_path();
                }
                // Empty subpaths do not contribute to fill and need no sweep events.
                pending_start = Some(to);
                drawing = false;
            }
            PathCommand::Line { to } => {
                if let Some(start) = pending_start.take() {
                    path.move_to((start[0], start[1]));
                }
                path.line_to((to[0], to[1]));
                drawing = true;
            }
            PathCommand::Cubic {
                control1,
                control2,
                to,
            } => {
                if let Some(start) = pending_start.take() {
                    path.move_to((start[0], start[1]));
                }
                path.curve_to(
                    (control1[0], control1[1]),
                    (control2[0], control2[1]),
                    (to[0], to[1]),
                );
                drawing = true;
            }
            PathCommand::Close {} => {
                path.close_path();
                drawing = false;
                pending_start = None;
            }
        }
    }
    if drawing {
        path.close_path();
    }
    path
}
