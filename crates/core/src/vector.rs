//! Strict lightweight vector data and bounded stateless geometry; no raster backend dependency.
//!
//! Commands use existing `[f64;2]` coordinates. Each subpath begins with Move; Close ends that
//! subpath and a later drawing command needs another Move. Cubics compile with a conservative
//! control-hull-to-chord tolerance (default 0.01 local units), so arc length/reveal are approximations.
//! Integrations must adapt that tolerance to their output scale. Control-hull bounds are conservative.
//!
//! Reveal uses one normalized arc interval across all subpaths without joining gaps. Dash phase
//! resets at each subpath and is measured on the original path before reveal clipping. Odd dash
//! arrays repeat twice; entries must be positive and finite, with negative offsets wrapping.
//! Visible closed-path seam pieces join instead of acquiring two caps. Zero-length point contours
//! with round/square caps currently return an explicit unsupported-geometry diagnostic.
//!
//! Morph requires the same fill rule, command kinds and contour topology; it does not guess point
//! correspondence or resample paths. Endpoint clones retain exact source coordinates. All operations
//! are random-access and bounded by caller-supplied VectorLimits, independent of video duration.
//! Defaults: 16384 source commands, 262144 flattened segments, 24 subdivision depth, 64 dash entries,
//! 65536 output fragments, 524288 output vertices and 2097152 work steps. This is a standalone numeric
//! API: Scene/renderer/CLI path content, SVG named-path import and GPU fill integration are separate.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathCommand {
    Move {
        /// New subpath start in path-local coordinates.
        to: [f64; 2],
    },
    Line {
        /// Line endpoint in path-local coordinates.
        to: [f64; 2],
    },
    Cubic {
        /// First cubic control point in path-local coordinates.
        control1: [f64; 2],
        /// Second cubic control point in path-local coordinates.
        control2: [f64; 2],
        /// Cubic endpoint in path-local coordinates.
        to: [f64; 2],
    },
    // An empty struct variant rejects unknown fields, unlike an internally tagged unit variant.
    Close {},
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorPath {
    /// Ordered move, line, cubic and close path commands.
    pub commands: Vec<PathCommand>,
    #[serde(default)]
    /// Rule determining which path regions are filled.
    pub fill_rule: FillRule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StrokeStyle {
    /// Stroke width in path-local units.
    pub width: f64,
    /// Shape at the ends of open strokes.
    pub line_cap: LineCap,
    /// Shape at corners between stroke segments.
    pub line_join: LineJoin,
    /// Maximum miter length relative to stroke width before a join is beveled.
    pub miter_limit: f64,
    /// Alternating painted and unpainted lengths in local units.
    pub dash_array: Vec<f64>,
    /// Offset into the dash pattern in local units.
    pub dash_offset: f64,
}
impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            width: 1.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: 4.0,
            dash_array: Vec::new(),
            dash_offset: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevealRange {
    /// Start fraction of visible arc length.
    pub start: f64,
    /// End fraction of visible arc length.
    pub end: f64,
}
impl Default for RevealRange {
    fn default() -> Self {
        Self {
            start: 0.0,
            end: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VectorLimits {
    pub max_commands: usize,
    pub max_flattened_segments: usize,
    pub max_depth: u8,
    /// Local-coordinate curve-to-chord tolerance; renderer integrations must account for scaling.
    pub tolerance: f64,
    pub max_dash_entries: usize,
    pub max_dash_fragments: usize,
    pub max_output_vertices: usize,
    pub max_work: usize,
}
impl Default for VectorLimits {
    fn default() -> Self {
        Self {
            max_commands: 16384,
            max_flattened_segments: 262144,
            max_depth: 24,
            tolerance: 0.01,
            max_dash_entries: 64,
            max_dash_fragments: 65536,
            max_output_vertices: 524288,
            max_work: 2097152,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum VectorError {
    #[error("invalid vector geometry: {0}")]
    Invalid(&'static str),
    #[error("vector work limit: {0}")]
    Limit(&'static str),
    #[error("vector numerical range exceeded: {0}")]
    Numerical(&'static str),
    #[error("morph topology mismatch at command {command}: {reason}")]
    MorphTopology {
        command: usize,
        reason: &'static str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VectorBounds {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Polyline {
    pub points: Vec<[f64; 2]>,
    pub closed: bool,
}

#[derive(Debug, Clone)]
pub struct CompiledVectorPath {
    polylines: Vec<Polyline>,
    edges: Vec<MeasuredEdge>,
    length: f64,
    bounds: Option<VectorBounds>,
    fill_rule: FillRule,
    ranges: Vec<(f64, f64)>,
}

/// An authored drawing-command endpoint on the compiled, flattened path.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandLandmark {
    pub command_index: usize,
    pub subpath_index: usize,
    pub point: [f64; 2],
    /// Cumulative flattened arc length across earlier subpaths, excluding gaps.
    pub distance: f64,
    /// None means the complete path has zero length, so no reveal fraction exists.
    pub fraction: Option<f64>,
}
#[derive(Debug, Clone, Copy)]
struct MeasuredEdge {
    a: [f64; 2],
    b: [f64; 2],
    global: f64,
    local: f64,
    length: f64,
    subpath: usize,
}

impl VectorPath {
    pub fn validate(&self, limits: &VectorLimits) -> Result<(), VectorError> {
        validate_limits(limits)?;
        if self.commands.is_empty() {
            return Err(VectorError::Invalid("path needs commands"));
        }
        if self.commands.len() > limits.max_commands {
            return Err(VectorError::Limit("commands"));
        }
        let (mut started, mut drawable) = (false, false);
        let mut work = 0usize;
        for command in &self.commands {
            charge(&mut work, 1, limits)?;
            match command {
                PathCommand::Move { to } => {
                    finite(*to)?;
                    started = true;
                    drawable = false;
                }
                PathCommand::Line { to } => {
                    if !started {
                        return Err(VectorError::Invalid("line requires a preceding move"));
                    }
                    finite(*to)?;
                    drawable = true;
                }
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } => {
                    if !started {
                        return Err(VectorError::Invalid("cubic requires a preceding move"));
                    }
                    finite(*control1)?;
                    finite(*control2)?;
                    finite(*to)?;
                    drawable = true;
                }
                PathCommand::Close {} => {
                    if !started || !drawable {
                        return Err(VectorError::Invalid(
                            "close requires a nonempty open subpath",
                        ));
                    }
                    started = false;
                    drawable = false;
                }
            }
        }
        Ok(())
    }

    /// Control-hull bounds conservatively include every cubic extremum and every subpath.
    pub fn control_bounds(
        &self,
        limits: &VectorLimits,
    ) -> Result<Option<VectorBounds>, VectorError> {
        self.validate(limits)?;
        let mut bounds: Option<VectorBounds> = None;
        for command in &self.commands {
            let (points, count) = match *command {
                PathCommand::Move { to } | PathCommand::Line { to } => ([to, to, to], 1),
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } => ([control1, control2, to], 3),
                PathCommand::Close {} => continue,
            };
            for point in points.iter().take(count) {
                match &mut bounds {
                    Some(bounds) => {
                        for (axis, value) in point.iter().copied().enumerate() {
                            bounds.min[axis] = bounds.min[axis].min(value);
                            bounds.max[axis] = bounds.max[axis].max(value);
                        }
                    }
                    None => {
                        bounds = Some(VectorBounds {
                            min: *point,
                            max: *point,
                        })
                    }
                }
            }
        }
        Ok(bounds)
    }

    pub fn compile(&self, limits: &VectorLimits) -> Result<CompiledVectorPath, VectorError> {
        self.compile_internal(limits, false).map(|(path, _)| path)
    }

    /// Compile the same bounded geometry and report each Line/Cubic/Close endpoint.
    /// Cubic distances use the same flattening tolerance as reveal, not exact analytic arc length.
    pub fn compile_with_landmarks(
        &self,
        limits: &VectorLimits,
    ) -> Result<(CompiledVectorPath, Vec<CommandLandmark>), VectorError> {
        self.compile_internal(limits, true)
    }

    fn compile_internal(
        &self,
        limits: &VectorLimits,
        include_landmarks: bool,
    ) -> Result<(CompiledVectorPath, Vec<CommandLandmark>), VectorError> {
        self.validate(limits)?;
        let mut polylines: Vec<Polyline> = Vec::new();
        let (mut segments, mut work) = (0usize, 0usize);
        // Command indices are kept only for the opt-in authoring query, not ordinary rendering.
        let mut markers = Vec::<(usize, usize, usize)>::new();
        for (command_index, command) in self.commands.iter().enumerate() {
            charge(&mut work, 1, limits)?;
            match *command {
                PathCommand::Move { to } => polylines.push(Polyline {
                    points: vec![to],
                    closed: false,
                }),
                PathCommand::Line { to } => {
                    append(polylines.last_mut().unwrap(), to, &mut segments, limits)?
                }
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } => {
                    let polyline = polylines.last_mut().unwrap();
                    let start = *polyline.points.last().unwrap();
                    let mut pending = vec![([start, control1, control2, to], 0u8)];
                    while let Some((points, depth)) = pending.pop() {
                        charge(&mut work, 1, limits)?;
                        if flat(points, limits.tolerance)? {
                            append(polyline, points[3], &mut segments, limits)?;
                            continue;
                        }
                        if depth >= limits.max_depth {
                            return Err(VectorError::Limit("cubic subdivision depth"));
                        }
                        let a = midpoint(points[0], points[1]);
                        let b = midpoint(points[1], points[2]);
                        let c = midpoint(points[2], points[3]);
                        let d = midpoint(a, b);
                        let e = midpoint(b, c);
                        let middle = midpoint(d, e);
                        pending.push(([middle, e, c, points[3]], depth + 1));
                        pending.push(([points[0], a, d, middle], depth + 1));
                    }
                }
                PathCommand::Close {} => {
                    let polyline = polylines.last_mut().unwrap();
                    let first = polyline.points[0];
                    if polyline.points.last() != Some(&first) {
                        append(polyline, first, &mut segments, limits)?;
                    }
                    polyline.closed = true;
                }
            }
            if segments + polylines.len() > limits.max_output_vertices {
                return Err(VectorError::Limit("compiled vertices"));
            }
            if include_landmarks && !matches!(command, PathCommand::Move { .. }) {
                let subpath = polylines.len() - 1;
                markers.push((command_index, subpath, polylines[subpath].points.len() - 1));
            }
        }
        let mut edges = Vec::new();
        let mut length = 0.0;
        let mut ranges = Vec::new();
        let mut landmarks = Vec::with_capacity(markers.len());
        let mut marker_index = 0;
        for (subpath, polyline) in polylines.iter().enumerate() {
            let begin = length;
            let mut local = 0.0;
            for (point_index, pair) in polyline.points.windows(2).enumerate() {
                let distance = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
                if !distance.is_finite() || !(length + distance).is_finite() {
                    return Err(VectorError::Numerical("arc length"));
                }
                if distance > 0.0 && ((length + distance) == length || (local + distance) == local)
                {
                    return Err(VectorError::Numerical(
                        "arc length loses a positive segment to rounding",
                    ));
                }
                if distance > 0.0 {
                    edges.push(MeasuredEdge {
                        a: pair[0],
                        b: pair[1],
                        global: length,
                        local,
                        length: distance,
                        subpath,
                    });
                }
                length += distance;
                local += distance;
                // Repeated/zero-length commands can share one compiled endpoint.
                while let Some(&(command_index, marker_subpath, marker_point)) =
                    markers.get(marker_index)
                {
                    if marker_subpath != subpath || marker_point != point_index + 1 {
                        break;
                    }
                    landmarks.push(CommandLandmark {
                        command_index,
                        subpath_index: subpath,
                        point: pair[1],
                        distance: length,
                        fraction: None,
                    });
                    marker_index += 1;
                }
            }
            ranges.push((begin, length));
        }
        if length > 0.0 {
            for landmark in &mut landmarks {
                landmark.fraction = Some((landmark.distance / length).clamp(0.0, 1.0));
            }
        }
        debug_assert_eq!(marker_index, markers.len());
        Ok((
            CompiledVectorPath {
                polylines,
                edges,
                length,
                bounds: self.control_bounds(limits)?,
                fill_rule: self.fill_rule,
                ranges,
            },
            landmarks,
        ))
    }

    /// Exact command topology is required; no implicit contour matching, reversal or resampling.
    pub fn morph(
        &self,
        target: &Self,
        progress: f64,
        limits: &VectorLimits,
    ) -> Result<Self, VectorError> {
        self.validate(limits)?;
        target.validate(limits)?;
        if !progress.is_finite() {
            return Err(VectorError::Invalid("morph progress must be finite"));
        }
        if self.fill_rule != target.fill_rule {
            return Err(VectorError::MorphTopology {
                command: 0,
                reason: "fill rules differ",
            });
        }
        if self.commands.len() != target.commands.len() {
            return Err(VectorError::MorphTopology {
                command: self.commands.len().min(target.commands.len()),
                reason: "command counts differ",
            });
        }
        for (index, (a, b)) in self.commands.iter().zip(&target.commands).enumerate() {
            if std::mem::discriminant(a) != std::mem::discriminant(b) {
                return Err(VectorError::MorphTopology {
                    command: index,
                    reason: "command kinds differ",
                });
            }
        }
        let t = progress.clamp(0.0, 1.0);
        // Endpoint cloning preserves source bits and original topology, including signed zero.
        if t == 0.0 {
            return Ok(self.clone());
        }
        if t == 1.0 {
            return Ok(target.clone());
        }
        let mut commands = Vec::with_capacity(self.commands.len());
        for (a, b) in self.commands.iter().zip(&target.commands) {
            commands.push(match (a, b) {
                (PathCommand::Move { to: a }, PathCommand::Move { to: b }) => PathCommand::Move {
                    to: lerp(*a, *b, t)?,
                },
                (PathCommand::Line { to: a }, PathCommand::Line { to: b }) => PathCommand::Line {
                    to: lerp(*a, *b, t)?,
                },
                (
                    PathCommand::Cubic {
                        control1: a,
                        control2: b,
                        to: c,
                    },
                    PathCommand::Cubic {
                        control1: d,
                        control2: e,
                        to: f,
                    },
                ) => PathCommand::Cubic {
                    control1: lerp(*a, *d, t)?,
                    control2: lerp(*b, *e, t)?,
                    to: lerp(*c, *f, t)?,
                },
                (PathCommand::Close {}, PathCommand::Close {}) => PathCommand::Close {},
                _ => unreachable!("topology already checked"),
            });
        }
        Ok(Self {
            commands,
            fill_rule: self.fill_rule,
        })
    }
}

impl CompiledVectorPath {
    pub fn polylines(&self) -> &[Polyline] {
        &self.polylines
    }
    pub fn length(&self) -> f64 {
        self.length
    }
    pub fn bounds(&self) -> Option<VectorBounds> {
        self.bounds
    }
    pub fn fill_rule(&self) -> FillRule {
        self.fill_rule
    }

    /// Open fill contours are implicitly closed; boundary points are included for nondegenerate contours.
    pub fn contains(&self, point: [f64; 2], limits: &VectorLimits) -> Result<bool, VectorError> {
        finite(point)?;
        validate_limits(limits)?;
        let mut winding = 0i64;
        let mut work = 0usize;
        for poly in &self.polylines {
            if poly.points.len() < 3 {
                continue;
            }
            let origin = poly.points[0];
            let Some(other) = poly.points.iter().find(|point| **point != origin) else {
                continue;
            };
            let direction = [other[0] - origin[0], other[1] - origin[1]];
            let magnitude = direction[0].hypot(direction[1]);
            if !magnitude.is_finite() {
                return Err(VectorError::Numerical("fill contour extent"));
            }
            let mut noncollinear = false;
            for vertex in &poly.points {
                charge(&mut work, 1, limits)?;
                let cross = (direction[0] / magnitude) * (vertex[1] - origin[1])
                    - (direction[1] / magnitude) * (vertex[0] - origin[0]);
                if !cross.is_finite() {
                    return Err(VectorError::Numerical("fill contour area"));
                }
                if cross != 0.0 {
                    noncollinear = true;
                    break;
                }
            }
            if !noncollinear {
                continue;
            }
            let mut previous = *poly.points.last().unwrap();
            for current in poly.points.iter().copied() {
                charge(&mut work, 1, limits)?;
                let dx = current[0] - previous[0];
                let dy = current[1] - previous[1];
                let length = dx.hypot(dy);
                if !length.is_finite() {
                    return Err(VectorError::Numerical("fill edge"));
                }
                if length > 0.0 {
                    let px = point[0] - previous[0];
                    let py = point[1] - previous[1];
                    let cross = (dx / length) * py - (dy / length) * px;
                    let along = (dx / length) * px + (dy / length) * py;
                    if !cross.is_finite() || !along.is_finite() {
                        return Err(VectorError::Numerical("fill point crossing"));
                    }
                    if cross.abs() <= 1e-12 && along >= 0.0 && along <= length {
                        return Ok(true);
                    }
                    if previous[1] <= point[1] && current[1] > point[1] && cross > 0.0 {
                        winding += 1;
                    }
                    if previous[1] > point[1] && current[1] <= point[1] && cross < 0.0 {
                        winding -= 1;
                    }
                }
                previous = current;
            }
        }
        Ok(match self.fill_rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => !winding.unsigned_abs().is_multiple_of(2),
        })
    }

    pub fn reveal(
        &self,
        range: RevealRange,
        limits: &VectorLimits,
    ) -> Result<Vec<Polyline>, VectorError> {
        self.centerlines(None, range, limits)
    }
    pub fn stroke_centerlines(
        &self,
        style: &StrokeStyle,
        range: RevealRange,
        limits: &VectorLimits,
    ) -> Result<Vec<Polyline>, VectorError> {
        style.validate(limits)?;
        if style.line_cap != LineCap::Butt
            && self.polylines.iter().any(|poly| {
                poly.points.len() > 1 && poly.points.iter().all(|point| *point == poly.points[0])
            })
        {
            return Err(VectorError::Invalid(
                "round/square point caps on zero-length contours are not supported",
            ));
        }
        self.centerlines(Some(style), range, limits)
    }

    fn centerlines(
        &self,
        style: Option<&StrokeStyle>,
        range: RevealRange,
        limits: &VectorLimits,
    ) -> Result<Vec<Polyline>, VectorError> {
        validate_limits(limits)?;
        range.validate()?;
        if self.edges.len() > limits.max_flattened_segments {
            return Err(VectorError::Limit("compiled segments"));
        }
        if range.start == range.end || self.length == 0.0 {
            return Ok(Vec::new());
        }
        let pattern = style.map(|s| s.dash_array.as_slice()).unwrap_or(&[]);
        let period = if pattern.is_empty() {
            0.0
        } else {
            pattern.iter().sum::<f64>() * if pattern.len() % 2 == 1 { 2.0 } else { 1.0 }
        };
        let offset = style.map_or(0.0, |s| s.dash_offset);
        let (start, end) = (range.start * self.length, range.end * self.length);
        if !pattern.is_empty()
            && ((end - start) / period)
                * (pattern.len() * if pattern.len() % 2 == 1 { 2 } else { 1 }) as f64
                > limits.max_work as f64
        {
            return Err(VectorError::Limit("dash work admission"));
        }
        let mut output: Vec<Polyline> = Vec::new();
        let mut indices = Vec::new();
        let mut vertices = 0usize;
        let mut work = 0usize;
        let mut previous_subpath = None;
        for edge in &self.edges {
            charge(&mut work, 1, limits)?;
            let a = (start - edge.global).max(0.0);
            let b = (end - edge.global).min(edge.length);
            if b <= a {
                continue;
            }
            let mut at = a;
            while at < b {
                charge(&mut work, 1, limits)?;
                let (on, remaining) = if pattern.is_empty() {
                    (true, b - at)
                } else {
                    dash_phase(pattern, period, [edge.local, at, offset], &mut work, limits)?
                };
                let next = (at + remaining).min(b);
                if !next.is_finite() || next <= at {
                    return Err(VectorError::Numerical("dash interval advancement"));
                }
                if on {
                    let first = lerp(edge.a, edge.b, at / edge.length)?;
                    let last = lerp(edge.a, edge.b, next / edge.length)?;
                    let merge = previous_subpath == Some(edge.subpath)
                        && output
                            .last()
                            .is_some_and(|poly| poly.points.last() == Some(&first));
                    if merge {
                        output.last_mut().unwrap().points.push(last);
                        vertices += 1;
                    } else {
                        output.push(Polyline {
                            points: vec![first, last],
                            closed: false,
                        });
                        indices.push(edge.subpath);
                        vertices += 2;
                    }
                    if vertices > limits.max_output_vertices {
                        return Err(VectorError::Limit("revealed output vertices"));
                    }
                    if output.len() > limits.max_dash_fragments {
                        return Err(VectorError::Limit("dash/reveal fragments"));
                    }
                    previous_subpath = Some(edge.subpath);
                } else {
                    previous_subpath = None;
                }
                at = next;
            }
        }
        // Join visible pieces across a closed subpath's seam; open coincident endpoints stay open.
        let mut output: Vec<Option<Polyline>> = output.into_iter().map(Some).collect();
        let mut first = 0usize;
        while first < indices.len() {
            let subpath = indices[first];
            let mut last = first;
            while last + 1 < indices.len() && indices[last + 1] == subpath {
                last += 1;
            }
            let range = self.ranges[subpath];
            if self.polylines[subpath].closed && start <= range.0 && end >= range.1 {
                let touch = output[first].as_ref().unwrap().points.first()
                    == output[last].as_ref().unwrap().points.last();
                if touch && first == last {
                    output[first].as_mut().unwrap().closed = true;
                } else if touch {
                    let mut tail = output[last].take().unwrap();
                    let head = output[first].take().unwrap();
                    tail.points.extend(head.points.into_iter().skip(1));
                    output[first] = Some(tail);
                }
            }
            first = last + 1;
        }
        Ok(output.into_iter().flatten().collect())
    }
}

impl StrokeStyle {
    pub fn validate(&self, limits: &VectorLimits) -> Result<(), VectorError> {
        validate_limits(limits)?;
        if !self.width.is_finite()
            || self.width <= 0.0
            || !self.miter_limit.is_finite()
            || self.miter_limit < 1.0
            || !self.dash_offset.is_finite()
        {
            return Err(VectorError::Invalid("stroke width/miter/offset"));
        }
        if self.dash_array.len() > limits.max_dash_entries {
            return Err(VectorError::Limit("dash entries"));
        }
        if self.dash_array.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(VectorError::Invalid(
                "dash entries must be finite and positive",
            ));
        }
        let period = self.dash_array.iter().sum::<f64>()
            * if self.dash_array.len() % 2 == 1 {
                2.0
            } else {
                1.0
            };
        if !period.is_finite() {
            return Err(VectorError::Numerical("dash period"));
        }
        Ok(())
    }
}
impl RevealRange {
    pub fn validate(self) -> Result<(), VectorError> {
        if !self.start.is_finite()
            || !self.end.is_finite()
            || self.start < 0.0
            || self.end > 1.0
            || self.start > self.end
        {
            return Err(VectorError::Invalid(
                "reveal range must satisfy 0 <= start <= end <= 1",
            ));
        }
        Ok(())
    }
}

fn dash_phase(
    pattern: &[f64],
    period: f64,
    distances: [f64; 3],
    work: &mut usize,
    limits: &VectorLimits,
) -> Result<(bool, f64), VectorError> {
    let mut phase = 0.0;
    for distance in distances {
        if !distance.is_finite() {
            return Err(VectorError::Numerical("dash phase distance"));
        }
        let part = distance.rem_euclid(period);
        // Add remainders without overflowing when an otherwise valid offset is near f64::MAX.
        phase = if phase >= period - part {
            phase - (period - part)
        } else {
            phase + part
        };
    }
    let count = pattern.len() * if pattern.len() % 2 == 1 { 2 } else { 1 };
    for index in 0..count {
        charge(work, 1, limits)?;
        let length = pattern[index % pattern.len()];
        if phase < length {
            return Ok((index.is_multiple_of(2), length - phase));
        }
        phase -= length;
    }
    // A rounded remainder at the period endpoint represents the next pattern's origin.
    Ok((true, pattern[0]))
}
fn validate_limits(limits: &VectorLimits) -> Result<(), VectorError> {
    if !limits.tolerance.is_finite() || limits.tolerance <= 0.0 {
        return Err(VectorError::Invalid(
            "positive finite flatten tolerance required",
        ));
    }
    Ok(())
}
fn finite(point: [f64; 2]) -> Result<[f64; 2], VectorError> {
    if point.iter().all(|v| v.is_finite()) {
        Ok(point)
    } else {
        Err(VectorError::Numerical("point coordinates"))
    }
}
fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> Result<[f64; 2], VectorError> {
    if t == 0.0 {
        return Ok(a);
    }
    if t == 1.0 {
        return Ok(b);
    }
    finite([a[0] * (1.0 - t) + b[0] * t, a[1] * (1.0 - t) + b[1] * t])
}
fn midpoint(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] * 0.5 + b[0] * 0.5, a[1] * 0.5 + b[1] * 0.5]
}
fn append(
    polyline: &mut Polyline,
    point: [f64; 2],
    segments: &mut usize,
    limits: &VectorLimits,
) -> Result<(), VectorError> {
    *segments += 1;
    if *segments > limits.max_flattened_segments {
        return Err(VectorError::Limit("flattened segments"));
    }
    polyline.points.push(finite(point)?);
    Ok(())
}
fn charge(work: &mut usize, count: usize, limits: &VectorLimits) -> Result<(), VectorError> {
    *work = work
        .checked_add(count)
        .ok_or(VectorError::Limit("work counter overflow"))?;
    if *work > limits.max_work {
        return Err(VectorError::Limit("geometry work"));
    }
    Ok(())
}
fn flat(points: [[f64; 2]; 4], tolerance: f64) -> Result<bool, VectorError> {
    let (a, b) = (points[0], points[3]);
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length = dx.hypot(dy);
    if !length.is_finite() {
        return Err(VectorError::Numerical("curve chord"));
    }
    for point in [points[1], points[2]] {
        let x = point[0] - a[0];
        let y = point[1] - a[1];
        if !x.is_finite() || !y.is_finite() {
            return Err(VectorError::Numerical("curve hull"));
        }
        let distance = if length == 0.0 {
            x.hypot(y)
        } else {
            let projection = (x * (dx / length) + y * (dy / length)).clamp(0.0, length);
            (x - projection * (dx / length)).hypot(y - projection * (dy / length))
        };
        if !distance.is_finite() {
            return Err(VectorError::Numerical("curve flatness"));
        }
        if distance > tolerance {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn command_landmarks_share_reveal_arc_lengths_across_subpaths() {
        let path = VectorPath {
            commands: vec![
                PathCommand::Move { to: [0.0, 0.0] },
                PathCommand::Line { to: [3.0, 0.0] },
                PathCommand::Line { to: [3.0, 4.0] },
                PathCommand::Move { to: [100.0, 100.0] },
                PathCommand::Cubic {
                    control1: [101.0, 100.0],
                    control2: [102.0, 100.0],
                    to: [103.0, 100.0],
                },
                PathCommand::Close {},
            ],
            fill_rule: FillRule::NonZero,
        };
        let limits = VectorLimits::default();
        let (compiled, marks) = path.compile_with_landmarks(&limits).unwrap();
        let normal = path.compile(&limits).unwrap();
        assert_eq!(compiled.polylines(), normal.polylines());
        assert_eq!(compiled.length(), 13.0);
        assert_eq!(
            marks
                .iter()
                .map(|m| (m.command_index, m.subpath_index, m.distance))
                .collect::<Vec<_>>(),
            vec![(1, 0, 3.0), (2, 0, 7.0), (4, 1, 10.0), (5, 1, 13.0)]
        );
        assert_eq!(marks[0].fraction, Some(3.0 / 13.0));
        assert_eq!(marks[3].fraction, Some(1.0));
        // Disconnected moves contribute no length, while Close includes its actual closing edge.
        assert_eq!(marks[3].point, [100.0, 100.0]);
    }

    #[test]
    fn zero_length_and_coincident_close_landmarks_have_no_fraction() {
        let path = VectorPath {
            commands: vec![
                PathCommand::Move { to: [1.0, 1.0] },
                PathCommand::Line { to: [1.0, 1.0] },
                PathCommand::Close {},
            ],
            fill_rule: FillRule::NonZero,
        };
        let (compiled, marks) = path
            .compile_with_landmarks(&VectorLimits::default())
            .unwrap();
        assert_eq!(compiled.length(), 0.0);
        assert_eq!(marks.len(), 2);
        assert!(
            marks
                .iter()
                .all(|mark| mark.distance == 0.0 && mark.fraction.is_none())
        );
    }

    fn line(length: f64) -> VectorPath {
        VectorPath {
            commands: vec![
                PathCommand::Move { to: [0.0, 0.0] },
                PathCommand::Line { to: [length, 0.0] },
            ],
            fill_rule: FillRule::NonZero,
        }
    }
    fn square(x: f64, y: f64, size: f64, reverse: bool) -> Vec<PathCommand> {
        let mut points = [[x, y], [x + size, y], [x + size, y + size], [x, y + size]];
        if reverse {
            points.reverse();
        }
        let mut commands = vec![PathCommand::Move { to: points[0] }];
        commands.extend(
            points[1..]
                .iter()
                .map(|point| PathCommand::Line { to: *point }),
        );
        commands.push(PathCommand::Close {});
        commands
    }

    #[test]
    fn fill_rules_preserve_holes_and_open_fill_closure() {
        let limits = VectorLimits::default();
        let mut path = VectorPath {
            commands: square(0.0, 0.0, 10.0, false),
            fill_rule: FillRule::NonZero,
        };
        path.commands.extend(square(2.0, 2.0, 6.0, false));
        assert!(
            path.compile(&limits)
                .unwrap()
                .contains([5.0, 5.0], &limits)
                .unwrap()
        );
        path.fill_rule = FillRule::EvenOdd;
        let compiled = path.compile(&limits).unwrap();
        assert!(!compiled.contains([5.0, 5.0], &limits).unwrap());
        assert!(compiled.contains([1.0, 1.0], &limits).unwrap());
        assert!(!compiled.contains([20.0, 1.0], &limits).unwrap());
        assert_eq!(
            compiled.bounds(),
            Some(VectorBounds {
                min: [0.0, 0.0],
                max: [10.0, 10.0]
            })
        );
        path.commands = square(0.0, 0.0, 10.0, false);
        path.commands.extend(square(2.0, 2.0, 6.0, true));
        path.fill_rule = FillRule::NonZero;
        assert!(
            !path
                .compile(&limits)
                .unwrap()
                .contains([5.0, 5.0], &limits)
                .unwrap()
        );
        path.commands = square(0.0, 0.0, 10.0, false);
        path.commands.pop();
        let compiled = path.compile(&limits).unwrap();
        assert!(compiled.contains([5.0, 5.0], &limits).unwrap());
        assert!(!compiled.reveal(RevealRange::default(), &limits).unwrap()[0].closed);
    }

    #[test]
    fn reveal_uses_global_arc_without_connecting_subpaths() {
        let limits = VectorLimits::default();
        let mut path = line(10.0);
        path.commands.extend([
            PathCommand::Move { to: [100.0, 0.0] },
            PathCommand::Line { to: [110.0, 0.0] },
        ]);
        let compiled = path.compile(&limits).unwrap();
        assert_eq!(compiled.length(), 20.0);
        let output = compiled
            .reveal(
                RevealRange {
                    start: 0.25,
                    end: 0.75,
                },
                &limits,
            )
            .unwrap();
        assert_eq!(
            output,
            vec![
                Polyline {
                    points: vec![[5.0, 0.0], [10.0, 0.0]],
                    closed: false
                },
                Polyline {
                    points: vec![[100.0, 0.0], [105.0, 0.0]],
                    closed: false
                }
            ]
        );
        let _ = compiled.reveal(RevealRange::default(), &limits).unwrap();
        assert_eq!(
            compiled
                .reveal(
                    RevealRange {
                        start: 0.25,
                        end: 0.75
                    },
                    &limits
                )
                .unwrap(),
            output
        );
        assert!(
            compiled
                .reveal(
                    RevealRange {
                        start: 0.7,
                        end: 0.2
                    },
                    &limits
                )
                .is_err()
        );
    }

    #[test]
    fn dash_phases_odd_patterns_and_subpath_resets() {
        let limits = VectorLimits::default();
        let mut path = line(12.0);
        let style = StrokeStyle {
            dash_array: vec![3.0, 2.0],
            ..StrokeStyle::default()
        };
        let compiled = path.compile(&limits).unwrap();
        let output = compiled
            .stroke_centerlines(&style, RevealRange::default(), &limits)
            .unwrap();
        assert_eq!(
            output
                .iter()
                .map(|p| (p.points[0][0], p.points.last().unwrap()[0]))
                .collect::<Vec<_>>(),
            vec![(0.0, 3.0), (5.0, 8.0), (10.0, 12.0)]
        );
        let negative = StrokeStyle {
            dash_offset: -1.0,
            ..style.clone()
        };
        let output = compiled
            .stroke_centerlines(&negative, RevealRange::default(), &limits)
            .unwrap();
        assert_eq!(output[0].points, vec![[1.0, 0.0], [4.0, 0.0]]);
        path.commands.extend([
            PathCommand::Move { to: [100.0, 0.0] },
            PathCommand::Line { to: [112.0, 0.0] },
        ]);
        let output = path
            .compile(&limits)
            .unwrap()
            .stroke_centerlines(&style, RevealRange::default(), &limits)
            .unwrap();
        assert_eq!(output[3].points[0], [100.0, 0.0]);
        let odd = StrokeStyle {
            dash_array: vec![2.0],
            ..StrokeStyle::default()
        };
        assert_eq!(
            line(10.0)
                .compile(&limits)
                .unwrap()
                .stroke_centerlines(&odd, RevealRange::default(), &limits)
                .unwrap()
                .len(),
            3
        );
        let huge = StrokeStyle {
            dash_offset: f64::MAX,
            ..style
        };
        assert!(
            compiled
                .stroke_centerlines(&huge, RevealRange::default(), &limits)
                .is_ok()
        );
    }

    #[test]
    fn closed_seams_keep_joins_and_open_coincident_endpoints_keep_caps() {
        let limits = VectorLimits::default();
        let path = VectorPath {
            commands: square(0.0, 0.0, 2.0, false),
            fill_rule: FillRule::NonZero,
        };
        let compiled = path.compile(&limits).unwrap();
        assert!(compiled.reveal(RevealRange::default(), &limits).unwrap()[0].closed);
        let style = StrokeStyle {
            dash_array: vec![3.0, 1.0],
            dash_offset: 2.0,
            ..StrokeStyle::default()
        };
        assert_eq!(
            compiled
                .stroke_centerlines(&style, RevealRange::default(), &limits)
                .unwrap()
                .len(),
            2
        );
        let mut open = path;
        open.commands.pop();
        open.commands.push(PathCommand::Line { to: [0.0, 0.0] });
        assert!(
            !open
                .compile(&limits)
                .unwrap()
                .reveal(RevealRange::default(), &limits)
                .unwrap()[0]
                .closed
        );
    }

    #[test]
    fn cubic_bounds_length_morph_endpoints_and_topology() {
        let limits = VectorLimits::default();
        let path = VectorPath {
            commands: vec![
                PathCommand::Move { to: [-0.0, 0.0] },
                PathCommand::Cubic {
                    control1: [0.0, 10.0],
                    control2: [10.0, 10.0],
                    to: [10.0, 0.0],
                },
            ],
            fill_rule: FillRule::NonZero,
        };
        let compiled = path.compile(&limits).unwrap();
        assert!((compiled.length() - 20.0).abs() < 0.02);
        assert_eq!(compiled.bounds().unwrap().max, [10.0, 10.0]);
        let mut target = path.clone();
        target.commands[1] = PathCommand::Cubic {
            control1: [0.0, 20.0],
            control2: [20.0, 20.0],
            to: [20.0, 0.0],
        };
        let start = path.morph(&target, 0.0, &limits).unwrap();
        if let PathCommand::Move { to } = start.commands[0] {
            assert_eq!(to[0].to_bits(), (-0.0f64).to_bits());
        }
        assert_eq!(path.morph(&target, 1.0, &limits).unwrap(), target);
        assert_eq!(
            path.morph(&target, 0.5, &limits).unwrap().commands[1],
            PathCommand::Cubic {
                control1: [0.0, 15.0],
                control2: [15.0, 15.0],
                to: [15.0, 0.0]
            }
        );
        target.commands[1] = PathCommand::Line { to: [20.0, 0.0] };
        assert!(matches!(
            path.morph(&target, 0.5, &limits),
            Err(VectorError::MorphTopology { command: 1, .. })
        ));
    }

    #[test]
    fn numerical_and_work_admission_prevent_unbounded_geometry() {
        let mut path = line(10.0);
        let limits = VectorLimits::default();
        assert!(
            path.compile(&VectorLimits {
                max_flattened_segments: 0,
                ..limits
            })
            .is_err()
        );
        assert!(
            path.compile(&VectorLimits {
                max_work: 0,
                ..limits
            })
            .is_err()
        );
        assert!(
            path.compile(&VectorLimits {
                max_output_vertices: 1,
                ..limits
            })
            .is_err()
        );
        let compiled = path.compile(&limits).unwrap();
        let tiny = StrokeStyle {
            dash_array: vec![1e-300, 1e-300],
            ..StrokeStyle::default()
        };
        assert!(matches!(
            compiled.stroke_centerlines(&tiny, RevealRange::default(), &limits),
            Err(VectorError::Limit(_))
        ));
        let zero = StrokeStyle {
            dash_array: vec![0.0, 1.0],
            ..StrokeStyle::default()
        };
        assert!(zero.validate(&limits).is_err());
        path.commands[1] = PathCommand::Line {
            to: [f64::INFINITY, 0.0],
        };
        assert!(path.compile(&limits).is_err());
        path.commands[0] = PathCommand::Line { to: [0.0, 0.0] };
        assert!(path.validate(&limits).is_err());
        assert!(line(1.0).morph(&line(2.0), f64::NAN, &limits).is_err());
        let mut huge = line(f64::MAX);
        huge.commands.extend([
            PathCommand::Move { to: [0.0, 0.0] },
            PathCommand::Line { to: [1.0, 0.0] },
        ]);
        assert!(matches!(
            huge.compile(&limits),
            Err(VectorError::Numerical(_))
        ));
    }

    #[test]
    fn strict_serde_schema_boundaries_and_roundtrip() {
        let path:VectorPath=serde_json::from_str(r#"{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[1,0]},{"type":"close"}],"fill_rule":"even_odd"}"#).unwrap();
        assert_eq!(
            serde_json::from_str::<VectorPath>(&serde_json::to_string(&path).unwrap()).unwrap(),
            path
        );
        for wire in [
            r#"{"type":"close","unknown":1}"#,
            r#"{"type":"move","to":[0,0],"unknown":1}"#,
            r#"{"type":"line","to":[1,0],"unknown":1}"#,
            r#"{"type":"cubic","control1":[0,0],"control2":[1,1],"to":[2,2],"unknown":1}"#,
        ] {
            assert!(serde_json::from_str::<PathCommand>(wire).is_err());
        }
        assert!(serde_json::from_str::<StrokeStyle>(r#"{"unknown":1}"#).is_err());
        assert!(serde_json::from_str::<RevealRange>(r#"{"start":0,"end":1,"unknown":1}"#).is_err());
        let schema = serde_json::to_value(schemars::schema_for!(VectorPath)).unwrap();
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["$defs"]["PathCommand"]["oneOf"][3]["additionalProperties"],
            false
        );
    }

    proptest! {
        #[test]
        fn dash_period_shift_and_random_seeks_are_exact(length in 1u32..10000,on in 1u32..100,off in 1u32..100,offset in -100i32..100,cycles in -100i32..100) {
            let limits=VectorLimits::default();let compiled=line(f64::from(length)).compile(&limits).unwrap();
            let style=StrokeStyle{dash_array:vec![f64::from(on),f64::from(off)],dash_offset:f64::from(offset),..StrokeStyle::default()};
            let expected=compiled.stroke_centerlines(&style,RevealRange::default(),&limits).unwrap();
            let shifted=StrokeStyle{dash_offset:f64::from(offset)+f64::from(on+off)*f64::from(cycles),..style.clone()};
            prop_assert_eq!(compiled.stroke_centerlines(&shifted,RevealRange::default(),&limits).unwrap(),expected.clone());
            let _=compiled.reveal(RevealRange{start:0.2,end:0.8},&limits).unwrap();
            prop_assert_eq!(compiled.stroke_centerlines(&style,RevealRange::default(),&limits).unwrap(),expected);
        }

        #[test]
        fn random_access_reveal_and_morph_are_affine_and_seek_independent(length in 1.0f64..10000.0,progress in 0.0f64..1.0) {
            let limits=VectorLimits::default();let path=line(length);let compiled=path.compile(&limits).unwrap();
            let range=RevealRange{start:0.0,end:progress};let expected=compiled.reveal(range,&limits).unwrap();
            let _=compiled.reveal(RevealRange::default(),&limits).unwrap();
            prop_assert_eq!(compiled.reveal(range,&limits).unwrap(),expected.clone());
            if progress>0.0 {prop_assert!((expected[0].points.last().unwrap()[0]-length*progress).abs()<1e-8);}
            let target=line(length*2.0);let morph=path.morph(&target,progress,&limits).unwrap();
            let reversed=target.morph(&path,1.0-progress,&limits).unwrap();
            let a=morph.compile(&limits).unwrap().length();let b=reversed.compile(&limits).unwrap().length();
            prop_assert!((a-b).abs()<1e-8);prop_assert!((a-length*(1.0+progress)).abs()<1e-8);
        }
    }
}
