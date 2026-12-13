//! Bounded Canvas 2D path/state compilation to ordered native vector draws.
//!
//! This does not execute JavaScript or rasterize. It implements solid fills and
//! strokes, restricted gradients and bounded PNG/SVG image draws. Image
//! transforms must have an exactly representable native translation/rotation/scale;
//! PNG source regions retain sampling coordinates. Solid single-line text keeps
//! its baseline anchor for the native text renderer; general shear, destination
//! compositing, gradient text and stroked text remain unsupported.

use rve_core::{
    Affine2D,
    vector::{FillRule, LineCap, LineJoin, PathCommand, StrokeStyle, VectorLimits, VectorPath},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_COMMANDS: usize = 32_768;
const MAX_PATH_COMMANDS: usize = 16_384;
const MAX_DRAW_PATH_COMMANDS: usize = 262_144;
const MAX_DRAWS: usize = 16_384;
const MAX_STATE_DEPTH: usize = 128;
const MAX_COORDINATE: f64 = 1_000_000.0;
// Match the native scene's aggregate text and per-layer shaping admission.
const MAX_TEXT_BYTES: usize = 1_048_576;
const MAX_TEXT_SCALARS: usize = 16_384;
const MAX_FONT_SIZE: f64 = 1_024.0;

/// Ordered source operations. Coordinates are transformed when paths are built.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "op",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum CanvasCommand {
    /// Attach a stable authoring identity to the next emitted paint operation.
    LabelNextDraw {
        id: String,
    },
    Save,
    Restore,
    // The variant codec also covers missing-content handling without admitting Affine2D globally.
    #[serde(with = "affine_wire")]
    SetTransform(Affine2D),
    #[serde(with = "affine_wire")]
    Transform(Affine2D),
    ResetTransform,
    /// Compose a local translation with the current transform.
    Translate {
        x: f64,
        y: f64,
    },
    /// Compose a local scale; zero components intentionally allow a singular transform.
    Scale {
        x: f64,
        y: f64,
    },
    /// Compose a local clockwise rotation in radians, as in Canvas 2D.
    Rotate {
        radians: f64,
    },
    SetFill([f32; 4]),
    SetStroke([f32; 4]),
    SetFillLinearGradient(CanvasLinearGradient),
    SetStrokeLinearGradient(CanvasLinearGradient),
    SetGlobalAlpha(f32),
    /// Bind subsequent text to an explicitly declared project font.
    SetFont {
        font: String,
        size: f64,
    },
    SetTextAlign(CanvasTextAlign),
    /// Set the vertical anchor for subsequent text draws.
    SetTextBaseline(CanvasTextBaseline),
    /// Select the paragraph base direction without consulting a browser DOM.
    SetDirection(CanvasTextDirection),
    SetStrokeStyle(StrokeStyle),
    /// Incremental stroke properties retain the rest of the saved Canvas state.
    SetLineWidth(f64),
    SetLineCap(LineCap),
    SetLineJoin(LineJoin),
    SetMiterLimit(f64),
    SetLineDash(Vec<f64>),
    SetLineDashOffset(f64),
    BeginPath,
    MoveTo([f64; 2]),
    LineTo([f64; 2]),
    /// Append a motion-canvas-rs-style anchored line as an open subpath.
    AnchoredLine {
        position: [f64; 2],
        start: [f64; 2],
        end: [f64; 2],
        #[serde(default)]
        rotation: f64,
        #[serde(default = "unit_scale")]
        scale: [f64; 2],
        #[serde(default)]
        anchor: [f64; 2],
    },
    /// Append a motion-canvas-rs-style anchored circle as a closed subpath.
    AnchoredCircle {
        position: [f64; 2],
        radius: f64,
        #[serde(default)]
        rotation: f64,
        #[serde(default = "unit_scale")]
        scale: [f64; 2],
        #[serde(default)]
        anchor: [f64; 2],
    },
    BezierCurveTo {
        control1: [f64; 2],
        control2: [f64; 2],
        to: [f64; 2],
    },
    QuadraticCurveTo {
        control: [f64; 2],
        to: [f64; 2],
    },
    /// Circular arc, approximated by bounded cubic segments in transformed space.
    Arc {
        x: f64,
        y: f64,
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        #[serde(default)]
        counterclockwise: bool,
    },
    /// Tangent arc defined by the current point, corner, next point and radius.
    ArcTo {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        radius: f64,
    },
    /// Rotated elliptical arc, approximated by bounded cubic segments.
    Ellipse {
        x: f64,
        y: f64,
        radius_x: f64,
        radius_y: f64,
        rotation: f64,
        start_angle: f64,
        end_angle: f64,
        #[serde(default)]
        counterclockwise: bool,
    },
    ClosePath,
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Native authoring convenience: append a regular polygon as a closed subpath.
    RegularPolygon {
        x: f64,
        y: f64,
        radius: f64,
        sides: u32,
        #[serde(default)]
        rotation: f64,
    },
    /// Append a centered, anchored arbitrary polygon as a closed subpath.
    Polygon {
        position: [f64; 2],
        points: Vec<[f64; 2]>,
        #[serde(default)]
        rotation: f64,
        #[serde(default = "unit_scale")]
        scale: [f64; 2],
        #[serde(default)]
        anchor: [f64; 2],
    },
    /// Append a centered grid of independent line subpaths for a later stroke.
    Grid {
        x: f64,
        y: f64,
        columns: u32,
        rows: u32,
        spacing_x: f64,
        spacing_y: f64,
    },
    /// Rounded rectangle with one to four circular or elliptical corner radii.
    RoundRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        #[serde(default)]
        radii: CanvasRadii,
    },
    /// Intersect an integer-aligned rectangle or set a single vector clip path.
    Clip {
        rule: FillRule,
    },
    Fill {
        rule: FillRule,
    },
    Stroke,
    FillRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Stroke a rectangle immediately, without changing the current path.
    StrokeRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Draw a complete project-relative PNG or SVG into a destination rectangle.
    DrawImage {
        source: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Draw a PNG source rectangle; negative extents grow backward without reflection.
    DrawImageRegion {
        source: String,
        sx: f64,
        sy: f64,
        sw: f64,
        sh: f64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// The position denotes the current baseline anchor in local Canvas coordinates.
    FillText {
        text: String,
        x: f64,
        y: f64,
        #[serde(default)]
        max_width: Option<f64>,
    },
    /// Explicitly surface operations requiring destination-dependent semantics.
    Unsupported {
        operation: String,
    },
}

fn unit_scale() -> [f64; 2] {
    [1.0, 1.0]
}

// The graphics wire format stays below the scene/model layer in the dependency graph.
// The project bridge validates these serialized values against the native layout policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTextAlign {
    Left,
    Center,
    Right,
    Start,
    End,
}

/// Explicit paragraph direction; absence uses native automatic direction rather than DOM inheritance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTextDirection {
    Ltr,
    Rtl,
}

/// Canvas vertical anchor; alphabetic is the pre-Scene30 native behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTextBaseline {
    Top,
    Hanging,
    Middle,
    #[default]
    Alphabetic,
    Ideographic,
    Bottom,
}

impl CanvasTextBaseline {
    pub fn is_alphabetic(&self) -> bool {
        *self == Self::Alphabetic
    }
}

/// The Canvas API accepts either a single radius or a CSS-ordered radius list.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CanvasRadii {
    Single(CanvasRadius),
    List(Vec<CanvasRadius>),
}

impl Default for CanvasRadii {
    fn default() -> Self {
        Self::Single(CanvasRadius::Circular(0.0))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CanvasRadius {
    Circular(f64),
    Elliptical { x: f64, y: f64 },
}

impl CanvasRadius {
    fn axes(self) -> [f64; 2] {
        match self {
            Self::Circular(radius) => [radius, radius],
            Self::Elliptical { x, y } => [x, y],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum CanvasPaint {
    Fill,
    Stroke(StrokeStyle),
}

/// Each item retains source order and straight-alpha color in canvas coordinates.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasDraw {
    pub path: VectorPath,
    pub color: [f32; 4],
    pub paint: CanvasPaint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<CanvasLinearGradient>,
    /// Device-space rectangular clip, preserved independently of later transforms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<CanvasClipRect>,
    /// Vector mask in device coordinates; coverage is renderer-dependent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_path: Option<VectorPath>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasClipRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Draw order must survive the conversion from Canvas operations into scene layers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum CanvasOutput {
    Vector(CanvasDraw),
    Image {
        source: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        opacity: f32,
        clip: Option<CanvasClipRect>,
        clip_path: Option<VectorPath>,
    },
    /// Preserve an image's local dimensions and native placement under rotation or reflection.
    TransformedImage {
        source: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        scale_x: f64,
        scale_y: f64,
        rotation_degrees: f64,
        opacity: f32,
        clip: Option<CanvasClipRect>,
        clip_path: Option<VectorPath>,
    },
    /// Keep source pixels separate from destination placement until the image is decoded.
    ImageRegion {
        source: String,
        source_rect: [f64; 4],
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        scale_x: f64,
        scale_y: f64,
        rotation_degrees: f64,
        opacity: f32,
        clip: Option<CanvasClipRect>,
        clip_path: Option<VectorPath>,
    },
    /// Text remains editable; the renderer resolves its anchor using captured-font metrics.
    Text {
        text: String,
        font: String,
        size: f64,
        x: f64,
        y: f64,
        scale_x: f64,
        scale_y: f64,
        rotation_degrees: f64,
        color: [f32; 4],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<CanvasLinearGradient>,
        alignment: CanvasTextAlign,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<CanvasTextDirection>,
        #[serde(default, skip_serializing_if = "CanvasTextBaseline::is_alphabetic")]
        baseline: CanvasTextBaseline,
        max_width: Option<f64>,
        clip: Option<CanvasClipRect>,
        clip_path: Option<VectorPath>,
    },
}

/// Gradient geometry is evaluated under the current transform when painted.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasLinearGradient {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub stops: Vec<CanvasGradientStop>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasGradientStop {
    pub offset: f64,
    pub color: [f32; 4],
}

#[derive(Clone)]
enum CanvasBrush {
    Solid([f32; 4]),
    Linear(CanvasLinearGradient),
}

// Affine2D is intentionally not deserializable globally; admit its coefficients only at this boundary.
mod affine_wire {
    use rve_core::Affine2D;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Coefficients {
        a: f64,
        b: f64,
        c: f64,
        d: f64,
        x: f64,
        y: f64,
    }

    pub fn serialize<S: Serializer>(value: &Affine2D, serializer: S) -> Result<S::Ok, S::Error> {
        Coefficients {
            a: value.a,
            b: value.b,
            c: value.c,
            d: value.d,
            x: value.x,
            y: value.y,
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Affine2D, D::Error> {
        let value = Coefficients::deserialize(deserializer)?;
        Ok(Affine2D {
            a: value.a,
            b: value.b,
            c: value.c,
            d: value.d,
            x: value.x,
            y: value.y,
        })
    }
}

#[derive(Clone)]
struct State {
    transform: Affine2D,
    fill: CanvasBrush,
    stroke: CanvasBrush,
    alpha: f32,
    font: Option<(String, f64)>,
    text_align: CanvasTextAlign,
    text_direction: Option<CanvasTextDirection>,
    text_baseline: CanvasTextBaseline,
    stroke_style: StrokeStyle,
    // Canvas permits zero-length dash entries even when the vector backend cannot draw them.
    pending_zero_dash: Option<Vec<f64>>,
    clip: ClipState,
}

#[derive(Clone)]
enum ClipState {
    Unbounded,
    Rect(CanvasClipRect),
    Path(Arc<VectorPath>),
    Empty,
}

impl Default for State {
    fn default() -> Self {
        Self {
            transform: Affine2D::identity(),
            fill: CanvasBrush::Solid([0.0, 0.0, 0.0, 1.0]),
            stroke: CanvasBrush::Solid([0.0, 0.0, 0.0, 1.0]),
            alpha: 1.0,
            font: None,
            text_align: CanvasTextAlign::Left,
            // The native document has no DOM direction to inherit.
            text_direction: None,
            text_baseline: CanvasTextBaseline::Alphabetic,
            stroke_style: StrokeStyle {
                miter_limit: 10.0,
                ..StrokeStyle::default()
            },
            pending_zero_dash: None,
            clip: ClipState::Unbounded,
        }
    }
}

/// Compile one bounded display list. A failed command never returns partial output.
pub fn compile(commands: &[CanvasCommand]) -> Result<Vec<CanvasDraw>, String> {
    compile_ordered(commands)?
        .into_iter()
        .map(|draw| match draw {
            CanvasOutput::Vector(draw) => Ok(draw),
            CanvasOutput::Image { .. }
            | CanvasOutput::TransformedImage { .. }
            | CanvasOutput::ImageRegion { .. } => {
                Err("image draw requires the ordered Canvas output API".into())
            }
            CanvasOutput::Text { .. } => {
                Err("text draw requires the ordered Canvas output API".into())
            }
        })
        .collect()
}

/// Compile vectors and images without losing their original paint order.
pub fn compile_ordered(commands: &[CanvasCommand]) -> Result<Vec<CanvasOutput>, String> {
    compile_labeled(commands).map(|(draws, _)| draws)
}

/// Return draw identities alongside the unchanged paint order.
pub fn compile_labeled(
    commands: &[CanvasCommand],
) -> Result<(Vec<CanvasOutput>, BTreeMap<String, usize>), String> {
    if commands.len() > MAX_COMMANDS {
        return Err("canvas command budget exceeded".into());
    }
    let mut state = State::default();
    let mut stack = Vec::new();
    let mut path = Vec::new();
    let mut current: Option<[f64; 2]> = None;
    let mut subpath: Option<[f64; 2]> = None;
    let mut closed = false;
    let mut output = Vec::new();
    let mut output_commands = 0usize;
    let mut text_bytes = 0usize;
    let mut pending_label: Option<String> = None;
    let mut seen_labels = BTreeSet::new();
    let mut labels = BTreeMap::new();
    for command in commands {
        let before = output.len();
        match command {
            CanvasCommand::LabelNextDraw { id } => {
                if id.is_empty()
                    || id.len() > 128
                    || !id.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
                    })
                {
                    return Err("canvas draw label must contain 1–128 ASCII letters, digits, '.', '_' or '-'".into());
                }
                if pending_label.is_some() || !seen_labels.insert(id.clone()) {
                    return Err("duplicate canvas draw label or unconsumed prior label".into());
                }
                pending_label = Some(id.clone());
            }
            CanvasCommand::Save => {
                if stack.len() == MAX_STATE_DEPTH {
                    return Err("canvas state depth exceeded".into());
                }
                stack.push(state.clone());
            }
            // Canvas restore with an empty stack leaves state unchanged.
            CanvasCommand::Restore => {
                if let Some(previous) = stack.pop() {
                    state = previous;
                }
            }
            CanvasCommand::SetTransform(transform) => {
                validate_transform(*transform)?;
                state.transform = *transform;
            }
            CanvasCommand::Transform(transform) => {
                apply_transform(&mut state, *transform)?;
            }
            CanvasCommand::ResetTransform => state.transform = Affine2D::identity(),
            CanvasCommand::Translate { x, y } => {
                apply_transform(
                    &mut state,
                    Affine2D {
                        x: *x,
                        y: *y,
                        ..Affine2D::identity()
                    },
                )?;
            }
            CanvasCommand::Scale { x, y } => {
                apply_transform(
                    &mut state,
                    Affine2D {
                        a: *x,
                        d: *y,
                        ..Affine2D::identity()
                    },
                )?;
            }
            CanvasCommand::Rotate { radians } => {
                if !radians.is_finite() || radians.abs() > MAX_COORDINATE {
                    return Err("canvas rotation exceeds finite angle limits".into());
                }
                let (sin, cos) = radians.sin_cos();
                apply_transform(
                    &mut state,
                    Affine2D {
                        a: cos,
                        b: sin,
                        c: -sin,
                        d: cos,
                        x: 0.0,
                        y: 0.0,
                    },
                )?;
            }
            CanvasCommand::SetFill(color) => {
                validate_color(*color)?;
                state.fill = CanvasBrush::Solid(*color);
            }
            CanvasCommand::SetStroke(color) => {
                validate_color(*color)?;
                state.stroke = CanvasBrush::Solid(*color);
            }
            CanvasCommand::SetFillLinearGradient(gradient) => {
                validate_gradient(gradient)?;
                state.fill = CanvasBrush::Linear(gradient.clone());
            }
            CanvasCommand::SetStrokeLinearGradient(gradient) => {
                validate_gradient(gradient)?;
                state.stroke = CanvasBrush::Linear(gradient.clone());
            }
            CanvasCommand::SetGlobalAlpha(alpha) => {
                // Canvas ignores invalid assignments instead of resetting the prior state.
                if alpha.is_finite() && (0.0..=1.0).contains(alpha) {
                    state.alpha = *alpha;
                }
            }
            CanvasCommand::SetFont { font, size } => {
                if font.is_empty()
                    || font.len() > 128
                    || !font.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                    })
                {
                    return Err("canvas font must be a valid declared font ID".into());
                }
                if !size.is_finite()
                    || *size <= 0.0
                    || *size > MAX_FONT_SIZE
                    || (*size as f32) <= 0.0
                {
                    return Err("canvas font size exceeds native text limits".into());
                }
                state.font = Some((font.clone(), *size));
            }
            CanvasCommand::SetTextAlign(alignment) => state.text_align = *alignment,
            CanvasCommand::SetTextBaseline(baseline) => state.text_baseline = *baseline,
            CanvasCommand::SetDirection(direction) => state.text_direction = Some(*direction),
            CanvasCommand::SetStrokeStyle(style) => {
                style
                    .validate(&VectorLimits::default())
                    .map_err(|error| error.to_string())?;
                state.stroke_style = style.clone();
                state.pending_zero_dash = None;
            }
            CanvasCommand::SetLineWidth(width) => {
                if !width.is_finite() || *width <= 0.0 {
                    continue;
                }
                let mut style = state.stroke_style.clone();
                style.width = *width;
                style
                    .validate(&VectorLimits::default())
                    .map_err(|error| error.to_string())?;
                state.stroke_style = style;
            }
            CanvasCommand::SetLineCap(cap) => state.stroke_style.line_cap = *cap,
            CanvasCommand::SetLineJoin(join) => state.stroke_style.line_join = *join,
            CanvasCommand::SetMiterLimit(limit) => {
                if !limit.is_finite() || *limit <= 0.0 {
                    continue;
                }
                let mut style = state.stroke_style.clone();
                style.miter_limit = *limit;
                style
                    .validate(&VectorLimits::default())
                    .map_err(|error| error.to_string())?;
                state.stroke_style = style;
            }
            CanvasCommand::SetLineDash(pattern) => {
                if pattern.len() > VectorLimits::default().max_dash_entries {
                    return Err("canvas dash entry budget exceeded".into());
                }
                if pattern
                    .iter()
                    .any(|value| !value.is_finite() || *value < 0.0)
                {
                    continue;
                }
                if pattern.iter().all(|value| *value == 0.0) {
                    // Canvas treats a dash cycle of zero total length as a solid stroke.
                    state.stroke_style.dash_array.clear();
                    state.pending_zero_dash = None;
                    continue;
                }
                if pattern.contains(&0.0) {
                    // Keep valid Canvas state until a stroke actually requires backend support.
                    state.pending_zero_dash = Some(pattern.clone());
                    continue;
                }
                let mut style = state.stroke_style.clone();
                // The vector engine repeats odd-length dash arrays using Canvas's alternating pattern.
                style.dash_array = pattern.clone();
                style
                    .validate(&VectorLimits::default())
                    .map_err(|error| error.to_string())?;
                state.stroke_style = style;
                state.pending_zero_dash = None;
            }
            CanvasCommand::SetLineDashOffset(offset) => {
                if !offset.is_finite() {
                    continue;
                }
                let mut style = state.stroke_style.clone();
                style.dash_offset = *offset;
                style
                    .validate(&VectorLimits::default())
                    .map_err(|error| error.to_string())?;
                state.stroke_style = style;
            }
            CanvasCommand::BeginPath => {
                path.clear();
                current = None;
                subpath = None;
                closed = false;
            }
            CanvasCommand::MoveTo(point) => {
                let point = transform_point(state.transform, *point)?;
                push_path(&mut path, PathCommand::Move { to: point })?;
                current = Some(point);
                subpath = Some(point);
                closed = false;
            }
            CanvasCommand::LineTo(point) => {
                let point = transform_point(state.transform, *point)?;
                let had_current = current.is_some();
                ensure_current(&mut path, &mut current, &mut subpath, &mut closed, point)?;
                if had_current {
                    push_path(&mut path, PathCommand::Line { to: point })?;
                }
                current = Some(point);
            }
            CanvasCommand::AnchoredLine {
                position,
                start,
                end,
                rotation,
                scale,
                anchor,
            } => {
                if !rotation.is_finite()
                    || position
                        .iter()
                        .chain(start)
                        .chain(end)
                        .chain(scale)
                        .chain(anchor)
                        .any(|value| !value.is_finite())
                {
                    return Err("anchored line requires finite points and transform".into());
                }
                // The upstream line's anchor uses the bounding-box size without recentering its endpoints.
                let offset = [
                    anchor[0] * (end[0] - start[0]).abs() / 2.0,
                    anchor[1] * (end[1] - start[1]).abs() / 2.0,
                ];
                let (sin, cos) = rotation.sin_cos();
                let map_point = |point: &[f64; 2]| {
                    let x = (point[0] - offset[0]) * scale[0];
                    let y = (point[1] - offset[1]) * scale[1];
                    transform_point(
                        state.transform,
                        [
                            position[0] + x * cos - y * sin,
                            position[1] + x * sin + y * cos,
                        ],
                    )
                };
                let from = map_point(start)?;
                let to = map_point(end)?;
                push_path(&mut path, PathCommand::Move { to: from })?;
                push_path(&mut path, PathCommand::Line { to })?;
                current = Some(to);
                subpath = Some(from);
                closed = false;
            }
            CanvasCommand::AnchoredCircle {
                position,
                radius,
                rotation,
                scale,
                anchor,
            } => {
                if !radius.is_finite()
                    || *radius <= 0.0
                    || *radius > MAX_COORDINATE
                    || !rotation.is_finite()
                    || position
                        .iter()
                        .chain(scale)
                        .chain(anchor)
                        .any(|value| !value.is_finite())
                {
                    return Err(
                        "anchored circle requires a positive bounded radius and finite transform"
                            .into(),
                    );
                }
                let (sin, cos) = rotation.sin_cos();
                let (a, b, c, d) = (
                    cos * scale[0],
                    sin * scale[0],
                    -sin * scale[1],
                    cos * scale[1],
                );
                let (ox, oy) = (anchor[0] * *radius, anchor[1] * *radius);
                // Upstream applies the anchor before scale and rotation, then the parent transform.
                let local = Affine2D {
                    a,
                    b,
                    c,
                    d,
                    x: position[0] - a * ox - c * oy,
                    y: position[1] - b * ox - d * oy,
                };
                validate_transform(local)?;
                let transform = state.transform.compose(local);
                validate_transform(transform)?;
                current = None;
                subpath = None;
                closed = false;
                append_ellipse(
                    &mut path,
                    &mut current,
                    &mut subpath,
                    &mut closed,
                    transform,
                    [0.0, 0.0],
                    [*radius, *radius],
                    0.0,
                    0.0,
                    std::f64::consts::TAU,
                    false,
                )?;
                push_path(&mut path, PathCommand::Close {})?;
                current = subpath;
                closed = true;
            }
            CanvasCommand::BezierCurveTo {
                control1,
                control2,
                to,
            } => {
                let c1 = transform_point(state.transform, *control1)?;
                let c2 = transform_point(state.transform, *control2)?;
                let end = transform_point(state.transform, *to)?;
                ensure_current(&mut path, &mut current, &mut subpath, &mut closed, c1)?;
                push_path(
                    &mut path,
                    PathCommand::Cubic {
                        control1: c1,
                        control2: c2,
                        to: end,
                    },
                )?;
                current = Some(end);
            }
            CanvasCommand::QuadraticCurveTo { control, to } => {
                let control = transform_point(state.transform, *control)?;
                let end = transform_point(state.transform, *to)?;
                ensure_current(&mut path, &mut current, &mut subpath, &mut closed, control)?;
                let start = current.ok_or("canvas quadratic missing start")?;
                // Elevating the quadratic preserves its geometry without introducing a new vector primitive.
                let c1 = [
                    start[0] + (control[0] - start[0]) * (2.0 / 3.0),
                    start[1] + (control[1] - start[1]) * (2.0 / 3.0),
                ];
                let c2 = [
                    end[0] + (control[0] - end[0]) * (2.0 / 3.0),
                    end[1] + (control[1] - end[1]) * (2.0 / 3.0),
                ];
                validate_point(c1)?;
                validate_point(c2)?;
                push_path(
                    &mut path,
                    PathCommand::Cubic {
                        control1: c1,
                        control2: c2,
                        to: end,
                    },
                )?;
                current = Some(end);
            }
            CanvasCommand::Arc {
                x,
                y,
                radius,
                start_angle,
                end_angle,
                counterclockwise,
            } => {
                append_ellipse(
                    &mut path,
                    &mut current,
                    &mut subpath,
                    &mut closed,
                    state.transform,
                    [*x, *y],
                    [*radius, *radius],
                    0.0,
                    *start_angle,
                    *end_angle,
                    *counterclockwise,
                )?;
            }
            CanvasCommand::ArcTo {
                x1,
                y1,
                x2,
                y2,
                radius,
            } => {
                append_arc_to(
                    &mut path,
                    &mut current,
                    &mut subpath,
                    &mut closed,
                    state.transform,
                    [*x1, *y1],
                    [*x2, *y2],
                    *radius,
                )?;
            }
            CanvasCommand::Ellipse {
                x,
                y,
                radius_x,
                radius_y,
                rotation,
                start_angle,
                end_angle,
                counterclockwise,
            } => {
                append_ellipse(
                    &mut path,
                    &mut current,
                    &mut subpath,
                    &mut closed,
                    state.transform,
                    [*x, *y],
                    [*radius_x, *radius_y],
                    *rotation,
                    *start_angle,
                    *end_angle,
                    *counterclockwise,
                )?;
            }
            CanvasCommand::ClosePath => {
                if let Some(start) = subpath {
                    // Native Close rejects a move-only subpath; Canvas closePath is a no-op there.
                    if !closed && !matches!(path.last(), Some(PathCommand::Move { .. })) {
                        push_path(&mut path, PathCommand::Close {})?;
                    }
                    current = Some(start);
                    closed = true;
                }
            }
            CanvasCommand::Rect {
                x,
                y,
                width,
                height,
            } => {
                let points = rect_points(state.transform, *x, *y, *width, *height)?;
                append_rect(&mut path, points)?;
                current = Some(points[0]);
                subpath = Some(points[0]);
                closed = true;
            }
            CanvasCommand::RegularPolygon {
                x,
                y,
                radius,
                sides,
                rotation,
            } => {
                if !x.is_finite()
                    || !y.is_finite()
                    || !radius.is_finite()
                    || !rotation.is_finite()
                    || *radius <= 0.0
                    || !(3..=4096).contains(sides)
                {
                    return Err("regular polygon requires finite coordinates, positive radius and 3–4096 sides".into());
                }
                let mut first = None;
                // Match motion-canvas-rs: the first vertex points up before rotation.
                for index in 0..*sides {
                    let angle = std::f64::consts::TAU * f64::from(index) / f64::from(*sides)
                        - std::f64::consts::FRAC_PI_2
                        + *rotation;
                    let point = transform_point(
                        state.transform,
                        [*x + *radius * angle.cos(), *y + *radius * angle.sin()],
                    )?;
                    if index == 0 {
                        push_path(&mut path, PathCommand::Move { to: point })?;
                        first = Some(point);
                    } else {
                        push_path(&mut path, PathCommand::Line { to: point })?;
                    }
                }
                push_path(&mut path, PathCommand::Close {})?;
                current = first;
                subpath = first;
                closed = true;
            }
            CanvasCommand::Polygon {
                position,
                points,
                rotation,
                scale,
                anchor,
            } => {
                if !(2..=4096).contains(&points.len())
                    || !rotation.is_finite()
                    || position
                        .iter()
                        .chain(scale)
                        .chain(anchor)
                        .any(|v| !v.is_finite())
                    || points.iter().flatten().any(|v| !v.is_finite())
                {
                    return Err(
                        "canvas polygon requires 2–4096 finite points and a finite transform"
                            .into(),
                    );
                }
                let (mut min, mut max) = (points[0], points[0]);
                for point in points.iter().skip(1) {
                    for axis in 0..2 {
                        min[axis] = min[axis].min(point[axis]);
                        max[axis] = max[axis].max(point[axis]);
                    }
                }
                // Match the upstream node's bounding-box center and anchor before rotation and scaling.
                let center = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0];
                let anchor_offset = [
                    anchor[0] * (max[0] - min[0]) / 2.0,
                    anchor[1] * (max[1] - min[1]) / 2.0,
                ];
                let (sin, cos) = rotation.sin_cos();
                let mut first = None;
                for (index, point) in points.iter().enumerate() {
                    let x = (point[0] - center[0] - anchor_offset[0]) * scale[0];
                    let y = (point[1] - center[1] - anchor_offset[1]) * scale[1];
                    let to = transform_point(
                        state.transform,
                        [
                            position[0] + x * cos - y * sin,
                            position[1] + x * sin + y * cos,
                        ],
                    )?;
                    if index == 0 {
                        push_path(&mut path, PathCommand::Move { to })?;
                        first = Some(to);
                    } else {
                        push_path(&mut path, PathCommand::Line { to })?;
                    }
                }
                push_path(&mut path, PathCommand::Close {})?;
                current = first;
                subpath = first;
                closed = true;
            }
            CanvasCommand::Grid {
                x,
                y,
                columns,
                rows,
                spacing_x,
                spacing_y,
            } => {
                if !x.is_finite()
                    || !y.is_finite()
                    || !spacing_x.is_finite()
                    || !spacing_y.is_finite()
                    || *spacing_x <= 0.0
                    || *spacing_y <= 0.0
                    || *columns == 0
                    || *rows == 0
                    || u64::from(*columns) + u64::from(*rows) > 4094
                {
                    return Err("canvas grid requires finite coordinates, positive spacing and 1–4094 rows/columns within the line budget".into());
                }
                let width = f64::from(*columns) * *spacing_x;
                let height = f64::from(*rows) * *spacing_y;
                let left = *x - width / 2.0;
                let top = *y - height / 2.0;
                // Each line is a separate subpath, so stroke joins never connect adjacent grid lines.
                for column in 0..=*columns {
                    let px = left + f64::from(column) * *spacing_x;
                    let from = transform_point(state.transform, [px, top])?;
                    let to = transform_point(state.transform, [px, top + height])?;
                    push_path(&mut path, PathCommand::Move { to: from })?;
                    push_path(&mut path, PathCommand::Line { to })?;
                    current = Some(to);
                    subpath = Some(from);
                    closed = false;
                }
                for row in 0..=*rows {
                    let py = top + f64::from(row) * *spacing_y;
                    let from = transform_point(state.transform, [left, py])?;
                    let to = transform_point(state.transform, [left + width, py])?;
                    push_path(&mut path, PathCommand::Move { to: from })?;
                    push_path(&mut path, PathCommand::Line { to })?;
                    current = Some(to);
                    subpath = Some(from);
                    closed = false;
                }
            }
            CanvasCommand::RoundRect {
                x,
                y,
                width,
                height,
                radii,
            } => {
                append_round_rect(
                    &mut path,
                    &mut current,
                    &mut subpath,
                    &mut closed,
                    state.transform,
                    *x,
                    *y,
                    *width,
                    *height,
                    radii,
                )?;
            }
            CanvasCommand::Clip { rule } => {
                if !path_has_segments(&path) || matches!(state.clip, ClipState::Empty) {
                    state.clip = ClipState::Empty;
                } else if let Ok(Some(rect)) = clip_rect_from_path(&path) {
                    // Rectangle intersections remain exact and bounded without extra masks.
                    state.clip = intersect_clip(state.clip.clone(), Some(rect))?;
                } else {
                    if !matches!(state.clip, ClipState::Unbounded) {
                        return Err("intersections involving vector clips are unsupported".into());
                    }
                    let mask = VectorPath {
                        commands: path.clone(),
                        fill_rule: *rule,
                    };
                    mask.validate(&VectorLimits::default())
                        .map_err(|error| format!("canvas clip path is unsupported: {error}"))?;
                    state.clip = ClipState::Path(Arc::new(mask));
                }
            }
            CanvasCommand::Fill { rule } => emit(
                &mut output,
                &mut output_commands,
                &path,
                *rule,
                &state.fill,
                &state,
                CanvasPaint::Fill,
            )?,
            CanvasCommand::Stroke => {
                // An empty or fully clipped stroke never reaches the backend and needs no stroke conversion.
                if path_has_segments(&path) && !matches!(state.clip, ClipState::Empty) {
                    let style = scaled_stroke(&state)?;
                    emit(
                        &mut output,
                        &mut output_commands,
                        &path,
                        FillRule::NonZero,
                        &state.stroke,
                        &state,
                        CanvasPaint::Stroke(style),
                    )?;
                }
            }
            CanvasCommand::FillRect {
                x,
                y,
                width,
                height,
            } => {
                // fillRect does not modify the current path.
                let points = rect_points(state.transform, *x, *y, *width, *height)?;
                if *width != 0.0 && *height != 0.0 {
                    let mut rect = Vec::new();
                    append_rect(&mut rect, points)?;
                    emit(
                        &mut output,
                        &mut output_commands,
                        &rect,
                        FillRule::NonZero,
                        &state.fill,
                        &state,
                        CanvasPaint::Fill,
                    )?;
                }
            }
            CanvasCommand::StrokeRect {
                x,
                y,
                width,
                height,
            } => {
                // Immediate rectangle painting must not replace the currently authored path.
                let points = rect_points(state.transform, *x, *y, *width, *height)?;
                if (*width != 0.0 || *height != 0.0) && !matches!(state.clip, ClipState::Empty) {
                    let mut rect = Vec::new();
                    if *width == 0.0 || *height == 0.0 {
                        // Canvas traces a single open segment when exactly one dimension is zero.
                        push_path(&mut rect, PathCommand::Move { to: points[0] })?;
                        push_path(&mut rect, PathCommand::Line { to: points[2] })?;
                    } else {
                        append_rect(&mut rect, points)?;
                    }
                    let style = scaled_stroke(&state)?;
                    emit(
                        &mut output,
                        &mut output_commands,
                        &rect,
                        FillRule::NonZero,
                        &state.stroke,
                        &state,
                        CanvasPaint::Stroke(style),
                    )?;
                }
            }
            CanvasCommand::DrawImage {
                source,
                x,
                y,
                width,
                height,
            } => {
                if source.is_empty() || source.len() > 4096 {
                    return Err("canvas image requires a source of at most 4096 bytes".into());
                }
                // No image sampling is needed for an empty rectangle or empty clip.
                validate_point([*x, *y])?;
                validate_point([*width, *height])?;
                if *width != 0.0 && *height != 0.0 && !matches!(state.clip, ClipState::Empty) {
                    let t = state.transform;
                    if t.b == 0.0 && t.c == 0.0 && t.a > 0.0 && t.d > 0.0 {
                        let start = transform_point(t, [*x, *y])?;
                        let end = transform_point(t, [*x + *width, *y + *height])?;
                        // Keep the original output for the previously supported axis-aligned case.
                        let (x, y) = (start[0].min(end[0]), start[1].min(end[1]));
                        let (width, height) =
                            ((end[0] - start[0]).abs(), (end[1] - start[1]).abs());
                        if width > 0.0 && height > 0.0 {
                            if output.len() >= MAX_DRAWS {
                                return Err("canvas draw budget exceeded".into());
                            }
                            let (clip, clip_path) = copy_clip(&state.clip, &mut output_commands)?;
                            output.push(CanvasOutput::Image {
                                source: source.clone(),
                                x,
                                y,
                                width,
                                height,
                                opacity: state.alpha,
                                clip,
                                clip_path,
                            });
                        }
                    } else if (t.a == 0.0 || t.d == 0.0) && (t.b == 0.0 || t.c == 0.0) {
                        // An exactly zero row or column proves a zero-area image without relying on an underflowed determinant.
                    } else {
                        // Ambiguous zero determinants may be underflow or cancellation; report them instead of dropping a draw.
                        t.checked(false).map_err(|error| {
                            format!("canvas image transform exceeds raster limits: {error}")
                        })?;
                        // Negative destination extents grow backward without flipping; the CTM may still reflect.
                        let left = (*x).min(*x + *width);
                        let top = (*y).min(*y + *height);
                        let right = (*x).max(*x + *width);
                        let bottom = (*y).max(*y + *height);
                        let origin = transform_point(t, [left, top])?;
                        for point in [[right, top], [right, bottom], [left, bottom]] {
                            transform_point(t, point)?;
                        }
                        let (rotation_degrees, scale_x, scale_y) = exact_image_trs(t)?;
                        if output.len() >= MAX_DRAWS {
                            return Err("canvas draw budget exceeded".into());
                        }
                        let (clip, clip_path) = copy_clip(&state.clip, &mut output_commands)?;
                        output.push(CanvasOutput::TransformedImage {
                            source: source.clone(),
                            x: origin[0],
                            y: origin[1],
                            width: right - left,
                            height: bottom - top,
                            scale_x,
                            scale_y,
                            rotation_degrees,
                            opacity: state.alpha,
                            clip,
                            clip_path,
                        });
                    }
                }
            }
            CanvasCommand::DrawImageRegion {
                source,
                sx,
                sy,
                sw,
                sh,
                x,
                y,
                width,
                height,
            } => {
                if source.is_empty() || source.len() > 4096 {
                    return Err("canvas image requires a source of at most 4096 bytes".into());
                }
                if !source.to_ascii_lowercase().ends_with(".png") {
                    return Err("canvas source-region draw currently requires a PNG file".into());
                }
                // Normalize both rectangles before applying the CTM; negative lengths do not reflect pixels.
                let (left, source_width) = normalized_image_axis(*sx, *sw)?;
                let (top, source_height) = normalized_image_axis(*sy, *sh)?;
                let (dest_x, dest_width) = normalized_image_axis(*x, *width)?;
                let (dest_y, dest_height) = normalized_image_axis(*y, *height)?;
                if source_width != 0.0
                    && source_height != 0.0
                    && dest_width != 0.0
                    && dest_height != 0.0
                    && !matches!(state.clip, ClipState::Empty)
                {
                    let t = state.transform;
                    if (t.a == 0.0 || t.d == 0.0) && (t.b == 0.0 || t.c == 0.0) {
                        // An exactly zero row or column is known to cover no area.
                    } else {
                        if !(t.b == 0.0 && t.c == 0.0 && t.a > 0.0 && t.d > 0.0) {
                            // A rounded zero determinant is not enough evidence to discard a draw.
                            t.checked(false).map_err(|error| {
                                format!("canvas image transform exceeds raster limits: {error}")
                            })?;
                        }
                        let origin = transform_point(t, [dest_x, dest_y])?;
                        for point in [
                            [dest_x + dest_width, dest_y],
                            [dest_x + dest_width, dest_y + dest_height],
                            [dest_x, dest_y + dest_height],
                        ] {
                            transform_point(t, point)?;
                        }
                        let (rotation_degrees, scale_x, scale_y) = exact_image_trs(t)?;
                        if output.len() >= MAX_DRAWS {
                            return Err("canvas draw budget exceeded".into());
                        }
                        let (clip, clip_path) = copy_clip(&state.clip, &mut output_commands)?;
                        output.push(CanvasOutput::ImageRegion {
                            source: source.clone(),
                            source_rect: [left, top, source_width, source_height],
                            x: origin[0],
                            y: origin[1],
                            width: dest_width,
                            height: dest_height,
                            scale_x,
                            scale_y,
                            rotation_degrees,
                            opacity: state.alpha,
                            clip,
                            clip_path,
                        });
                    }
                }
            }
            CanvasCommand::FillText {
                text,
                x,
                y,
                max_width,
            } => {
                validate_point([*x, *y])?;
                if let Some(width) = max_width {
                    validate_point([*width, 0.0])?;
                }
                text_bytes = text_bytes
                    .checked_add(text.len())
                    .ok_or("canvas text byte budget overflow")?;
                if text_bytes > MAX_TEXT_BYTES
                    || text.chars().take(MAX_TEXT_SCALARS + 1).count() > MAX_TEXT_SCALARS
                {
                    return Err("canvas text exceeds native text limits".into());
                }
                // Empty draws consume labels, but do not need a declared font or paint.
                if !text.is_empty()
                    && max_width.is_none_or(|width| width > 0.0)
                    && !matches!(state.clip, ClipState::Empty)
                {
                    let t = state.transform;
                    if (t.a == 0.0 || t.d == 0.0) && (t.b == 0.0 || t.c == 0.0) {
                        // Exact zero rows or columns have no drawable area.
                    } else {
                        t.checked(false).map_err(|error| {
                            format!("canvas text transform exceeds raster limits: {error}")
                        })?;
                        let (font, size) = state
                            .font
                            .as_ref()
                            .ok_or("canvas text requires an explicitly declared font")?;
                        let (mut color, gradient) = match &state.fill {
                            CanvasBrush::Solid(color) => (*color, None),
                            CanvasBrush::Linear(value)
                                if value.start == value.end || value.stops.is_empty() =>
                            {
                                ([0.0; 4], None)
                            }
                            CanvasBrush::Linear(value) if value.stops.len() == 1 => {
                                (value.stops[0].color, None)
                            }
                            CanvasBrush::Linear(_) => {
                                let CanvasBrush::Linear(value) = &state.fill else {
                                    return Err("invalid paint".into());
                                };
                                let mut value = value.clone();
                                // Glyph anchoring is independent of the paint's owner-local coordinates.
                                value.start = [value.start[0] - x, value.start[1] - y];
                                value.end = [value.end[0] - x, value.end[1] - y];
                                validate_gradient(&value)?;
                                ([1.0, 1.0, 1.0, 1.0], Some(value))
                            }
                        };
                        color[3] *= state.alpha;
                        // Canvas replaces ASCII whitespace before shaping, without mutating the source document.
                        let normalized = text
                            .chars()
                            .map(|ch| match ch {
                                '\t' | '\n' | '\u{000c}' | '\r' => ' ',
                                other => other,
                            })
                            .collect();
                        let origin = transform_point(t, [*x, *y])?;
                        let (rotation_degrees, scale_x, scale_y) = exact_image_trs(t)?;
                        if output.len() >= MAX_DRAWS {
                            return Err("canvas draw budget exceeded".into());
                        }
                        let (clip, clip_path) = copy_clip(&state.clip, &mut output_commands)?;
                        output.push(CanvasOutput::Text {
                            text: normalized,
                            font: font.clone(),
                            size: *size,
                            x: origin[0],
                            y: origin[1],
                            scale_x,
                            scale_y,
                            rotation_degrees,
                            color,
                            gradient,
                            alignment: state.text_align,
                            direction: state.text_direction,
                            baseline: state.text_baseline,
                            max_width: *max_width,
                            clip,
                            clip_path,
                        });
                    }
                }
            }
            CanvasCommand::Unsupported { operation } => {
                return Err(format!(
                    "unsupported canvas operation: {}",
                    operation.chars().take(128).collect::<String>()
                ));
            }
        }
        if matches!(
            command,
            CanvasCommand::Fill { .. }
                | CanvasCommand::Stroke
                | CanvasCommand::FillRect { .. }
                | CanvasCommand::StrokeRect { .. }
                | CanvasCommand::DrawImage { .. }
                | CanvasCommand::DrawImageRegion { .. }
                | CanvasCommand::FillText { .. }
        ) && let Some(id) = pending_label.take()
        {
            // A clipped or empty draw cannot silently bind the following draw instead.
            if output.len() != before + 1 {
                return Err(format!("labeled canvas draw {id} produced no output"));
            }
            labels.insert(id, before);
        }
    }
    if pending_label.is_some() {
        return Err("canvas draw label has no following paint operation".into());
    }
    Ok((output, labels))
}

// Preserve a positive representable interval, rejecting arithmetic that would silently collapse an edge.
fn normalized_image_axis(start: f64, length: f64) -> Result<(f64, f64), String> {
    validate_point([start, length])?;
    let end = start + length;
    validate_point([end, 0.0])?;
    if length == 0.0 {
        return Ok((start, 0.0));
    }
    if end == start {
        return Err("canvas image rectangle extent is not representable".into());
    }
    let minimum = start.min(end);
    let extent = length.abs();
    // Reverse addition can round differently; require a usable interval, not bitwise reversibility.
    let maximum = minimum + extent;
    if !extent.is_finite() || extent == 0.0 || maximum <= minimum {
        return Err("canvas image rectangle extent is not representable".into());
    }
    validate_point([maximum, 0.0])?;
    Ok((minimum, extent))
}

// Recreate the exact coefficients the renderer will compute; a tolerance would silently erase shear.
fn exact_image_trs(transform: Affine2D) -> Result<(f64, f64, f64), String> {
    if transform.b == 0.0 && transform.c == 0.0 {
        return Ok((0.0, transform.a, transform.d));
    }
    // Both signed X scales are necessary: adding π and negating a scale need not round identically.
    for angle in [
        transform.b.atan2(transform.a).to_degrees(),
        (-transform.b).atan2(-transform.a).to_degrees(),
    ] {
        // The nearest degree value can fall on either side of the original radian value.
        let angles = [
            angle,
            angle.next_down(),
            angle.next_up(),
            angle.next_down().next_down(),
            angle.next_up().next_up(),
        ];
        for degrees in angles {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let x_candidates = [
                transform.a / cos,
                transform.b / sin,
                transform.a.hypot(transform.b),
                -transform.a.hypot(transform.b),
            ];
            let y_candidates = [transform.d / cos, -transform.c / sin];
            for x_candidate in x_candidates {
                // Division can round one ULP away even when the original multiplier is exact.
                for scale_x in [x_candidate, x_candidate.next_down(), x_candidate.next_up()] {
                    if !scale_x.is_finite()
                        || scale_x == 0.0
                        || scale_x * cos != transform.a
                        || scale_x * sin != transform.b
                    {
                        continue;
                    }
                    for y_candidate in y_candidates {
                        for scale_y in [y_candidate, y_candidate.next_down(), y_candidate.next_up()]
                        {
                            if scale_y.is_finite()
                                && scale_y != 0.0
                                && -scale_y * sin == transform.c
                                && scale_y * cos == transform.d
                            {
                                return Ok((degrees, scale_x, scale_y));
                            }
                        }
                    }
                }
            }
        }
    }
    Err(
        "canvas image transform has shear or cannot be represented exactly by a native layer"
            .into(),
    )
}

fn apply_transform(state: &mut State, local: Affine2D) -> Result<(), String> {
    validate_transform(local)?;
    let combined = state.transform.compose(local);
    validate_transform(combined)?;
    state.transform = combined;
    Ok(())
}

fn scaled_stroke(state: &State) -> Result<StrokeStyle, String> {
    if state.pending_zero_dash.is_some() {
        return Err(
            "canvas stroke with zero-length dash entries is unsupported by the vector backend"
                .into(),
        );
    }
    let mut style = state.stroke_style.clone();
    let t = state.transform;
    let x2 = t.a * t.a + t.b * t.b;
    let y2 = t.c * t.c + t.d * t.d;
    let dot = t.a * t.c + t.b * t.d;
    // A scalar native stroke cannot reproduce nonuniform or skewed Canvas outlines.
    if !x2.is_finite() || x2 <= 0.0 || x2 != y2 || dot != 0.0 {
        return Err("canvas stroke under nonuniform or singular transform is unsupported".into());
    }
    let scale = x2.sqrt();
    style.width *= scale;
    style.dash_offset *= scale;
    for value in &mut style.dash_array {
        *value *= scale;
    }
    style
        .validate(&VectorLimits::default())
        .map_err(|error| error.to_string())?;
    Ok(style)
}

fn validate_color(color: [f32; 4]) -> Result<(), String> {
    if color
        .iter()
        .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
    {
        return Err("canvas color must contain finite components in 0..=1".into());
    }
    Ok(())
}

fn validate_gradient(gradient: &CanvasLinearGradient) -> Result<(), String> {
    validate_point(gradient.start)?;
    validate_point(gradient.end)?;
    if gradient.stops.len() > 16 {
        return Err("linear gradient requires distinct endpoints and at most 16 stops".into());
    }
    let mut previous = None;
    for stop in &gradient.stops {
        validate_color(stop.color)?;
        if !stop.offset.is_finite()
            || !(0.0..=1.0).contains(&stop.offset)
            || previous.is_some_and(|value| stop.offset < value)
        {
            return Err("gradient offsets must not decrease within 0..=1".into());
        }
        previous = Some(stop.offset);
    }
    Ok(())
}

fn validate_transform(transform: Affine2D) -> Result<(), String> {
    if [
        transform.a,
        transform.b,
        transform.c,
        transform.d,
        transform.x,
        transform.y,
    ]
    .iter()
    .any(|value| !value.is_finite() || value.abs() > MAX_COORDINATE)
    {
        return Err("canvas transform exceeds finite coordinate limits".into());
    }
    Ok(())
}

fn validate_point(point: [f64; 2]) -> Result<(), String> {
    if point
        .iter()
        .any(|value| !value.is_finite() || value.abs() > MAX_COORDINATE)
    {
        return Err("canvas point exceeds finite coordinate limits".into());
    }
    Ok(())
}

fn transform_point(transform: Affine2D, point: [f64; 2]) -> Result<[f64; 2], String> {
    validate_point(point)?;
    let mapped = transform.point(point[0], point[1]);
    validate_point(mapped)?;
    Ok(mapped)
}

fn push_path(path: &mut Vec<PathCommand>, command: PathCommand) -> Result<(), String> {
    if path.len() == MAX_PATH_COMMANDS {
        return Err("canvas path command budget exceeded".into());
    }
    path.push(command);
    Ok(())
}

fn path_has_segments(path: &[PathCommand]) -> bool {
    // Move-only subpaths have no stroke or fill coverage in Canvas.
    path.iter().any(|command| {
        matches!(
            command,
            PathCommand::Line { .. } | PathCommand::Cubic { .. }
        )
    })
}

fn ensure_current(
    path: &mut Vec<PathCommand>,
    current: &mut Option<[f64; 2]>,
    subpath: &mut Option<[f64; 2]>,
    closed: &mut bool,
    fallback: [f64; 2],
) -> Result<(), String> {
    if current.is_none() || *closed {
        let point = current.unwrap_or(fallback);
        // Native paths require a new Move after Close while Canvas keeps its current point.
        push_path(path, PathCommand::Move { to: point })?;
        *current = Some(point);
        *subpath = Some(point);
        *closed = false;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append_ellipse(
    path: &mut Vec<PathCommand>,
    current: &mut Option<[f64; 2]>,
    subpath: &mut Option<[f64; 2]>,
    closed: &mut bool,
    transform: Affine2D,
    center: [f64; 2],
    radii: [f64; 2],
    rotation: f64,
    start: f64,
    end: f64,
    counterclockwise: bool,
) -> Result<(), String> {
    use std::f64::consts::{PI, TAU};
    validate_point(center)?;
    if radii
        .iter()
        .any(|radius| !radius.is_finite() || *radius < 0.0 || *radius > MAX_COORDINATE)
    {
        return Err("canvas ellipse requires nonnegative bounded radii".into());
    }
    if [rotation, start, end]
        .iter()
        .any(|angle| !angle.is_finite() || angle.abs() > MAX_COORDINATE)
    {
        return Err("canvas ellipse angle exceeds finite limits".into());
    }
    let raw = end - start;
    let sweep = if !counterclockwise && raw >= TAU {
        TAU
    } else if counterclockwise && raw <= -TAU {
        -TAU
    } else if counterclockwise {
        -(-raw).rem_euclid(TAU)
    } else {
        raw.rem_euclid(TAU)
    };
    let (sin_r, cos_r) = rotation.sin_cos();
    let point_and_tangent = |angle: f64| {
        let (sin_a, cos_a) = angle.sin_cos();
        let x = radii[0] * cos_a;
        let y = radii[1] * sin_a;
        let dx = -radii[0] * sin_a;
        let dy = radii[1] * cos_a;
        (
            [
                center[0] + cos_r * x - sin_r * y,
                center[1] + sin_r * x + cos_r * y,
            ],
            [cos_r * dx - sin_r * dy, sin_r * dx + cos_r * dy],
        )
    };
    let (first, _) = point_and_tangent(start);
    let first = transform_point(transform, first)?;
    let had_current = current.is_some();
    ensure_current(path, current, subpath, closed, first)?;
    if had_current && *current != Some(first) {
        push_path(path, PathCommand::Line { to: first })?;
    }
    *current = Some(first);
    // A zero-radius circle reduces to its center after connecting the current path.
    if radii[0] == 0.0 && radii[1] == 0.0 {
        return Ok(());
    }
    // Small fixed angular segments bound cubic approximation error without unbounded work.
    let segments = (sweep.abs() / (PI / 16.0)).ceil() as usize;
    if segments == 0 {
        return Ok(());
    }
    let step = sweep / segments as f64;
    for index in 0..segments {
        let a = start + step * index as f64;
        let b = if index + 1 == segments {
            start + sweep
        } else {
            a + step
        };
        let (p0, d0) = point_and_tangent(a);
        let (p1, d1) = point_and_tangent(b);
        let factor = (4.0 / 3.0) * ((b - a) / 4.0).tan();
        let c1 = transform_point(transform, [p0[0] + factor * d0[0], p0[1] + factor * d0[1]])?;
        let c2 = transform_point(transform, [p1[0] - factor * d1[0], p1[1] - factor * d1[1]])?;
        // A full revolution ends at its exact starting point without closing the subpath.
        let target = if index + 1 == segments && sweep.abs() == TAU {
            first
        } else {
            transform_point(transform, p1)?
        };
        push_path(
            path,
            PathCommand::Cubic {
                control1: c1,
                control2: c2,
                to: target,
            },
        )?;
        *current = Some(target);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append_arc_to(
    path: &mut Vec<PathCommand>,
    current: &mut Option<[f64; 2]>,
    subpath: &mut Option<[f64; 2]>,
    closed: &mut bool,
    transform: Affine2D,
    corner: [f64; 2],
    next: [f64; 2],
    radius: f64,
) -> Result<(), String> {
    validate_point(corner)?;
    validate_point(next)?;
    if !radius.is_finite() || !(0.0..=MAX_COORDINATE).contains(&radius) {
        return Err("canvas arc_to requires a finite nonnegative bounded radius".into());
    }
    let mapped_corner = transform_point(transform, corner)?;
    let Some(mapped_current) = *current else {
        // An empty path starts at the first control point, without drawing an arc.
        ensure_current(path, current, subpath, closed, mapped_corner)?;
        return Ok(());
    };
    if radius == 0.0 {
        ensure_current(path, current, subpath, closed, mapped_corner)?;
        push_path(path, PathCommand::Line { to: mapped_corner })?;
        *current = Some(mapped_corner);
        return Ok(());
    }
    let determinant = transform.determinant();
    if !determinant.is_finite() || determinant.abs() < f64::MIN_POSITIVE {
        return Err("canvas arc_to requires an invertible current transform".into());
    }
    // Paths store transformed points; recover the current point in this command's coordinates.
    let dx = mapped_current[0] - transform.x;
    let dy = mapped_current[1] - transform.y;
    let start = [
        (transform.d * dx - transform.c * dy) / determinant,
        (-transform.b * dx + transform.a * dy) / determinant,
    ];
    validate_point(start)?;
    let a = [start[0] - corner[0], start[1] - corner[1]];
    let b = [next[0] - corner[0], next[1] - corner[1]];
    let a_length = a[0].hypot(a[1]);
    let b_length = b[0].hypot(b[1]);
    let mut line_to_corner = || -> Result<(), String> {
        ensure_current(path, current, subpath, closed, mapped_corner)?;
        push_path(path, PathCommand::Line { to: mapped_corner })?;
        *current = Some(mapped_corner);
        Ok(())
    };
    if a_length == 0.0 || b_length == 0.0 {
        return line_to_corner();
    }
    let a = [a[0] / a_length, a[1] / a_length];
    let b = [b[0] / b_length, b[1] / b_length];
    let cross = a[0] * b[1] - a[1] * b[0];
    if cross == 0.0 {
        return line_to_corner();
    }
    let dot = (a[0] * b[0] + a[1] * b[1]).clamp(-1.0, 1.0);
    let distance = radius * (1.0 + dot) / cross.abs();
    let first = [corner[0] + distance * a[0], corner[1] + distance * a[1]];
    let last = [corner[0] + distance * b[0], corner[1] + distance * b[1]];
    let sign = cross.signum();
    let center = [
        first[0] - sign * a[1] * radius,
        first[1] + sign * a[0] * radius,
    ];
    validate_point(first)?;
    validate_point(last)?;
    validate_point(center)?;
    let start_angle = (first[1] - center[1]).atan2(first[0] - center[0]);
    let end_angle = (last[1] - center[1]).atan2(last[0] - center[0]);
    append_ellipse(
        path,
        current,
        subpath,
        closed,
        transform,
        center,
        [radius, radius],
        0.0,
        start_angle,
        end_angle,
        cross > 0.0,
    )
}

fn rect_points(
    transform: Affine2D,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<[[f64; 2]; 4], String> {
    Ok([
        transform_point(transform, [x, y])?,
        transform_point(transform, [x + width, y])?,
        transform_point(transform, [x + width, y + height])?,
        transform_point(transform, [x, y + height])?,
    ])
}

fn append_rect(path: &mut Vec<PathCommand>, points: [[f64; 2]; 4]) -> Result<(), String> {
    push_path(path, PathCommand::Move { to: points[0] })?;
    for point in points.iter().skip(1) {
        push_path(path, PathCommand::Line { to: *point })?;
    }
    push_path(path, PathCommand::Close {})
}

#[allow(clippy::too_many_arguments)]
fn append_round_rect(
    path: &mut Vec<PathCommand>,
    current: &mut Option<[f64; 2]>,
    subpath: &mut Option<[f64; 2]>,
    closed: &mut bool,
    transform: Affine2D,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radii: &CanvasRadii,
) -> Result<(), String> {
    use std::f64::consts::PI;
    if !width.is_finite() || !height.is_finite() {
        return Err("canvas round_rect dimensions must be finite".into());
    }
    validate_point([x, y])?;
    let values: Vec<CanvasRadius> = match radii {
        CanvasRadii::Single(value) => vec![*value],
        CanvasRadii::List(values) => values.clone(),
    };
    let mut corners = match values.as_slice() {
        [a] => [a.axes(), a.axes(), a.axes(), a.axes()],
        [a, b] => [a.axes(), b.axes(), a.axes(), b.axes()],
        [a, b, c] => [a.axes(), b.axes(), c.axes(), b.axes()],
        [a, b, c, d] => [a.axes(), b.axes(), c.axes(), d.axes()],
        _ => return Err("canvas round_rect requires one to four radii".into()),
    };
    if corners
        .iter()
        .flatten()
        .any(|radius| !radius.is_finite() || *radius < 0.0 || *radius > MAX_COORDINATE)
    {
        return Err("canvas round_rect radii must be finite, nonnegative and bounded".into());
    }
    if width == 0.0 || height == 0.0 {
        // Corner radii collapse with either zero axis; retain the degenerate closed contour.
        let points = rect_points(transform, x, y, width, height)?;
        append_rect(path, points)?;
        *current = Some(points[0]);
        *subpath = Some(points[0]);
        *closed = true;
        return Ok(());
    }
    let (w, h) = (width.abs(), height.abs());
    if w > MAX_COORDINATE || h > MAX_COORDINATE {
        return Err("canvas round_rect exceeds coordinate limits".into());
    }
    let mut scale: f64 = 1.0;
    for (length, sum) in [
        (w, corners[0][0] + corners[1][0]),
        (w, corners[3][0] + corners[2][0]),
        (h, corners[0][1] + corners[3][1]),
        (h, corners[1][1] + corners[2][1]),
    ] {
        if sum > length {
            scale = scale.min(length / sum);
        }
    }
    for corner in &mut corners {
        corner[0] *= scale;
        corner[1] *= scale;
    }
    // Reflect the local rectangle rather than rearranging corners; this preserves winding for negative sizes.
    let oriented = transform.compose(Affine2D {
        a: width.signum(),
        b: 0.0,
        c: 0.0,
        d: height.signum(),
        x,
        y,
    });
    validate_transform(oriented)?;
    let first = transform_point(oriented, [corners[0][0], 0.0])?;
    push_path(path, PathCommand::Move { to: first })?;
    *current = Some(first);
    *subpath = Some(first);
    *closed = false;
    let line = |point: [f64; 2],
                path: &mut Vec<PathCommand>,
                current: &mut Option<[f64; 2]>|
     -> Result<(), String> {
        let point = transform_point(oriented, point)?;
        push_path(path, PathCommand::Line { to: point })?;
        *current = Some(point);
        Ok(())
    };
    line([w - corners[1][0], 0.0], path, current)?;
    round_corner(
        path,
        current,
        subpath,
        closed,
        oriented,
        [w - corners[1][0], corners[1][1]],
        corners[1],
        -PI / 2.0,
        0.0,
        [w, corners[1][1]],
    )?;
    line([w, h - corners[2][1]], path, current)?;
    round_corner(
        path,
        current,
        subpath,
        closed,
        oriented,
        [w - corners[2][0], h - corners[2][1]],
        corners[2],
        0.0,
        PI / 2.0,
        [w - corners[2][0], h],
    )?;
    line([corners[3][0], h], path, current)?;
    round_corner(
        path,
        current,
        subpath,
        closed,
        oriented,
        [corners[3][0], h - corners[3][1]],
        corners[3],
        PI / 2.0,
        PI,
        [0.0, h - corners[3][1]],
    )?;
    line([0.0, corners[0][1]], path, current)?;
    round_corner(
        path,
        current,
        subpath,
        closed,
        oriented,
        [corners[0][0], corners[0][1]],
        corners[0],
        PI,
        PI * 1.5,
        [corners[0][0], 0.0],
    )?;
    push_path(path, PathCommand::Close {})?;
    *current = Some(first);
    *subpath = Some(first);
    *closed = true;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn round_corner(
    path: &mut Vec<PathCommand>,
    current: &mut Option<[f64; 2]>,
    subpath: &mut Option<[f64; 2]>,
    closed: &mut bool,
    transform: Affine2D,
    center: [f64; 2],
    radii: [f64; 2],
    start: f64,
    end: f64,
    degenerate_end: [f64; 2],
) -> Result<(), String> {
    if radii[0] == 0.0 || radii[1] == 0.0 {
        // A zero axis collapses the elliptical corner to a line segment.
        let point = transform_point(transform, degenerate_end)?;
        push_path(path, PathCommand::Line { to: point })?;
        *current = Some(point);
        Ok(())
    } else {
        append_ellipse(
            path, current, subpath, closed, transform, center, radii, 0.0, start, end, false,
        )
    }
}

fn clip_rect_from_path(path: &[PathCommand]) -> Result<Option<CanvasClipRect>, String> {
    if path.is_empty() {
        return Ok(None);
    }
    let [
        PathCommand::Move { to: a },
        PathCommand::Line { to: b },
        PathCommand::Line { to: c },
        PathCommand::Line { to: d },
        PathCommand::Close {},
    ] = path
    else {
        return Err("canvas clip currently requires one closed rectangular path".into());
    };
    let points = [*a, *b, *c, *d];
    if points
        .iter()
        .flatten()
        .any(|value| !value.is_finite() || value.fract() != 0.0)
    {
        return Err("canvas clip rectangle must be integer-aligned".into());
    }
    for index in 0..4 {
        let p = points[index];
        let q = points[(index + 1) % 4];
        if points[..index].contains(&p) {
            return Err("canvas clip rectangle corners must be distinct".into());
        }
        if (p[0] == q[0]) == (p[1] == q[1]) {
            return Err("canvas clip rectangle must have nonzero axis-aligned edges".into());
        }
    }
    let min_x = points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let max_x = points
        .iter()
        .map(|p| p[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let min_y = points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_y = points
        .iter()
        .map(|p| p[1])
        .fold(f64::NEG_INFINITY, f64::max);
    if points
        .iter()
        .any(|p| !(p[0] == min_x || p[0] == max_x) || !(p[1] == min_y || p[1] == max_y))
    {
        return Err("canvas clip path must be a rectangle".into());
    }
    Ok(Some(CanvasClipRect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }))
}

fn intersect_clip(existing: ClipState, next: Option<CanvasClipRect>) -> Result<ClipState, String> {
    Ok(match (existing, next) {
        (ClipState::Empty, _) | (_, None) => ClipState::Empty,
        (ClipState::Unbounded, Some(rect)) => ClipState::Rect(rect),
        (ClipState::Path(_), Some(_)) => {
            return Err("intersections involving vector clips are unsupported".into());
        }
        (ClipState::Rect(old), Some(rect)) => {
            let x = old.x.max(rect.x);
            let y = old.y.max(rect.y);
            let right = (old.x + old.width).min(rect.x + rect.width);
            let bottom = (old.y + old.height).min(rect.y + rect.height);
            if right <= x || bottom <= y {
                ClipState::Empty
            } else {
                ClipState::Rect(CanvasClipRect {
                    x,
                    y,
                    width: right - x,
                    height: bottom - y,
                })
            }
        }
    })
}

fn copy_clip(
    clip: &ClipState,
    total: &mut usize,
) -> Result<(Option<CanvasClipRect>, Option<VectorPath>), String> {
    match clip {
        ClipState::Rect(rect) => Ok((Some(*rect), None)),
        ClipState::Path(path) => {
            // Every emitted mask owns geometry; charge all copies against the shared work budget.
            *total = total
                .checked_add(path.commands.len())
                .ok_or("canvas clip work overflow")?;
            if *total > MAX_DRAW_PATH_COMMANDS {
                return Err("canvas draw path budget exceeded".into());
            }
            Ok((None, Some(path.as_ref().clone())))
        }
        ClipState::Unbounded | ClipState::Empty => Ok((None, None)),
    }
}

fn emit(
    output: &mut Vec<CanvasOutput>,
    total: &mut usize,
    path: &[PathCommand],
    rule: FillRule,
    brush: &CanvasBrush,
    state: &State,
    paint: CanvasPaint,
) -> Result<(), String> {
    if !path_has_segments(path) || matches!(state.clip, ClipState::Empty) {
        return Ok(());
    }
    if output.len() == MAX_DRAWS {
        return Err("canvas draw budget exceeded".into());
    }
    *total = total
        .checked_add(path.len())
        .ok_or("canvas draw path budget overflow")?;
    if *total > MAX_DRAW_PATH_COMMANDS {
        return Err("canvas draw path budget exceeded".into());
    }
    let path = VectorPath {
        commands: path.to_vec(),
        fill_rule: rule,
    };
    path.validate(&VectorLimits::default())
        .map_err(|error| format!("canvas path is unsupported: {error}"))?;
    let (color, gradient) = match brush {
        CanvasBrush::Solid(color) => {
            let mut color = *color;
            color[3] *= state.alpha;
            (color, None)
        }
        CanvasBrush::Linear(gradient)
            if gradient.start == gradient.end || gradient.stops.is_empty() =>
        {
            ([0.0; 4], None)
        }
        CanvasBrush::Linear(gradient) if gradient.stops.len() == 1 => {
            let mut color = gradient.stops[0].color;
            color[3] *= state.alpha;
            (color, None)
        }
        CanvasBrush::Linear(gradient) => {
            // Use the same transform snapshot as the clip and alpha for this draw.
            let transform = state.transform;
            let x2 = transform.a * transform.a + transform.b * transform.b;
            let y2 = transform.c * transform.c + transform.d * transform.d;
            let dot = transform.a * transform.c + transform.b * transform.d;
            // Arbitrary affine transforms change the projection direction, not just the endpoints.
            if !x2.is_finite() || x2 <= 0.0 || x2 != y2 || dot != 0.0 {
                return Err(
                    "linear gradient under nonuniform or singular transform is unsupported".into(),
                );
            }
            let mut value = gradient.clone();
            value.start = transform_point(transform, value.start)?;
            value.end = transform_point(transform, value.end)?;
            if value.start == value.end {
                return Err("transformed gradient endpoints coincide".into());
            }
            ([1.0, 1.0, 1.0, state.alpha], Some(value))
        }
    };
    let (clip, clip_path) = copy_clip(&state.clip, total)?;
    output.push(CanvasOutput::Vector(CanvasDraw {
        path,
        color,
        paint,
        gradient,
        clip,
        clip_path,
    }));
    Ok(())
}
