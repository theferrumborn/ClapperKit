//! Frozen authoring1 wire graph. Deliberately independent of mutable scene and animation DTOs.
// Preserve names, attributes and documentation: the published schema snapshots are immutable.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Column-vector affine coefficients [a,b,c,d,tx,ty]: x'=ax+cy+tx, y'=bx+dy+ty.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Affine2 {
    pub matrix: [f64; 6],
}

impl Default for Affine2 {
    fn default() -> Self {
        Self {
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    pub id: String,
    pub path: String,
    pub kind: AssetKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Svg,
    Png,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioAsset {
    pub id: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioTimeline {
    pub sample_rate: u32,
    pub channels: u16,
    pub assets: Vec<AudioAsset>,
    pub tracks: Vec<AudioTrack>,
    #[serde(default)]
    pub word_cues: Vec<AudioWordCue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioTrack {
    pub id: String,
    pub asset: String,
    pub start_frame: u64,
    pub end_frame: u64,
    #[serde(default)]
    pub source_start_sample: u64,
    pub source_end_sample: Option<u64>,
    #[serde(default = "unit_gain")]
    pub gain: f32,
    #[serde(default)]
    pub fade_in_samples: u64,
    #[serde(default)]
    pub fade_out_samples: u64,
    #[serde(default, rename = "loop")]
    pub looped: bool,
    pub channel_map: Vec<Vec<f32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioWordCue {
    pub text: String,
    pub start_sample: u64,
    pub end_sample: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackdropGlass {
    #[schemars(range(min = 0, max = 64))]
    pub sigma: f64,
    pub tint: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refraction: Option<DisplacementConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasAxis {
    Width,
    Height,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Shapes,
    Vectors,
    Text,
    ClusterMotion,
    Karaoke,
    NestedComposition,
    Camera2d5,
    Rigs,
    Particles,
    Materials,
    LiquidFields,
    TemporalExposure,
    ColorTokens,
    ContentSubstitution,
    DataCharts,
    TransformTracks,
    Images,
    Svg,
    LineBoil,
    BrushPaint,
    AlphaOutline,
    PixelSampling,
    PaletteCycle,
    AudioEnvelopeDriver,
    GlyphDistanceField,
    Native3d,
    ProceduralTexture,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClusterAnchor {
    #[default]
    BaselineCenter,
    InkCenter,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClusterOrder {
    #[default]
    Logical,
    VisualLeftToRight,
    VisualRightToLeft,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ColorExpr {
    Literal { value: [f32; 4] },
    Token { name: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Content {
    LiquidField {
        field: LiquidField,
    },
    Composition {
        composition: String,
    },
    Vector {
        shape: VectorShape,
    },
    Rect {
        width: f64,
        height: f64,
        #[serde(default)]
        radius: f64,
    },
    Circle {
        radius: f64,
    },
    Text {
        text: String,
        font: String,
        size: f64,
        max_width: f64,
    },
    Svg {
        asset: String,
        width: f64,
        height: f64,
    },
    Image {
        asset: String,
        width: f64,
        height: f64,
    },
    Particles {
        emitter: ParticleEmitter,
        radius: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DisplacementConfig {
    pub amplitude_px: [f64; 2],
    #[schemars(range(min = 1, max = 4096))]
    pub cell_size_px: f64,
    #[serde(default)]
    pub seed: u64,
    #[serde(default = "hold_one")]
    #[schemars(range(min = 1))]
    pub hold_frames: u64,
    #[serde(default)]
    pub clock: EffectClock,
    #[serde(default)]
    pub edge: SampleEdge,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema, Default)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Easing {
    #[default]
    Linear,
    Step,
    CubicBezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Spring {
        mass: f64,
        stiffness: f64,
        damping: f64,
        initial_velocity: f64,
    },
    Elastic,
    Bounce,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Effect {
    Blur {
        #[schemars(range(min = 0, max = 64))]
        sigma: f64,
    },
    Glow {
        #[schemars(range(min = 0, max = 64))]
        sigma: f64,
        color: [f32; 4],
        #[serde(default = "scalar_one")]
        #[schemars(range(min = 0, max = 16))]
        intensity: f64,
    },
    DropShadow {
        offset: [f64; 2],
        #[schemars(range(min = 0, max = 64))]
        sigma: f64,
        color: [f32; 4],
    },
    Bloom {
        #[schemars(range(min = 0, max = 1))]
        threshold: f64,
        #[schemars(range(min = 0, max = 1))]
        knee: f64,
        #[schemars(range(min = 0, max = 64))]
        sigma: f64,
        #[schemars(range(min = 0, max = 16))]
        intensity: f64,
    },
    Grain {
        #[schemars(range(min = 0, max = 1))]
        amount: f64,
        #[serde(default)]
        seed: u64,
        #[serde(default = "hold_one")]
        #[schemars(range(min = 1))]
        hold_frames: u64,
        #[serde(default)]
        clock: EffectClock,
        #[serde(default)]
        chromatic: bool,
    },
    Displacement {
        amplitude_px: [f64; 2],
        #[schemars(range(min = 1, max = 4096))]
        cell_size_px: f64,
        #[serde(default)]
        seed: u64,
        #[serde(default = "hold_one")]
        #[schemars(range(min = 1))]
        hold_frames: u64,
        #[serde(default)]
        clock: EffectClock,
        #[serde(default)]
        edge: SampleEdge,
    },
    Kernel {
        kernel: String,
        #[schemars(length(max = 16))]
        parameters: Vec<f32>,
        #[serde(default)]
        seed: u64,
        #[serde(default = "hold_one")]
        #[schemars(range(min = 1))]
        hold_frames: u64,
        #[serde(default)]
        clock: EffectClock,
    },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectClock {
    #[default]
    Owner,
    Layer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontAsset {
    pub id: String,
    pub path: String,
    pub family: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
/// An exact owner-local frame expression, without implicit conversion from root time.
/// `EndBefore` subtracts from the request's shared `duration_frames`; it does not infer a
/// group's visible length. Nested ordinary Scene composition clocks retain their existing semantics.
pub enum FrameExpr {
    Frame {
        frame: u64,
    },
    Event {
        name: String,
        #[serde(default)]
        offset: i64,
    },
    EndBefore {
        frames: u64,
    },
}

impl Default for FrameExpr {
    fn default() -> Self {
        Self::Frame { frame: 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameRate {
    #[schemars(range(min = 1))]
    pub numerator: u32,
    #[schemars(range(min = 1))]
    pub denominator: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Gradient {
    Linear {
        start: [f64; 2],
        end: [f64; 2],
        #[schemars(length(min = 2, max = 16))]
        stops: Vec<GradientStop>,
    },
    Radial {
        center: [f64; 2],
        radius: f64,
        #[schemars(length(min = 2, max = 16))]
        stops: Vec<GradientStop>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GradientStop {
    #[schemars(range(min = 0, max = 1))]
    pub offset: f64,
    pub color: [f32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Karaoke {
    pub clock: KaraokeClock,
    #[schemars(length(min = 1, max = 100_000))]
    pub bindings: Vec<WordBinding>,
    pub mode: KaraokeMode,
    pub before_color: [f32; 4],
    pub active_color: [f32; 4],
    pub after_color: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum KaraokeClock {
    // Empty struct variants reject extra clock fields instead of ignoring them.
    RootAudioWordCues {},
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KaraokeMode {
    Step,
    ClusterSweep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    pub frame: u64,
    pub value: f64,
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerDepth {
    #[serde(default)]
    pub z: f64,
    #[serde(default)]
    pub keyframes: Vec<Keyframe>,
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
#[serde(deny_unknown_fields)]
pub struct LiquidBlob {
    pub center: [f64; 2],
    pub radius: f64,
    #[serde(default)]
    pub animations: Vec<LiquidTrack>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidField {
    #[schemars(length(min = 1, max = 32))]
    pub blobs: Vec<LiquidBlob>,
    #[schemars(range(min = 0, max = 4096))]
    pub smoothness: f64,
    #[schemars(range(min = 0, max = 64))]
    pub soft_edge: f64,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiquidProperty {
    X,
    Y,
    Radius,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidTrack {
    pub property: LiquidProperty,
    pub keyframes: Vec<Keyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mask {
    pub content: Content,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub animations: Vec<Track>,
    #[serde(default)]
    pub invert: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MotionPath {
    pub segments: Vec<PathSegment>,
    #[serde(default)]
    pub transform: Affine2,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MotionPathAnimation {
    pub path: MotionPath,
    pub start_frame: u64,
    pub end_frame: u64,
    #[serde(default)]
    pub easing: Easing,
    #[serde(default)]
    pub orient_to_path: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NumberExpr {
    Literal {
        value: f64,
    },
    Parameter {
        name: String,
    },
    Canvas {
        axis: CanvasAxis,
        fraction: f64,
    },
    Ordinal {},
    ItemNumber {
        field: String,
    },
    Add {
        left: Box<Self>,
        right: Box<Self>,
    },
    Multiply {
        left: Box<Self>,
        right: Box<Self>,
    },
    Min {
        left: Box<Self>,
        right: Box<Self>,
    },
    Max {
        left: Box<Self>,
        right: Box<Self>,
    },
    Clamp {
        value: Box<Self>,
        minimum: Box<Self>,
        maximum: Box<Self>,
    },
    Map {
        value: Box<Self>,
        input: [f64; 2],
        output: [f64; 2],
        clamp: bool,
    },
}

impl Default for NumberExpr {
    fn default() -> Self {
        Self::Literal { value: 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NumberParameter {
    pub default: f64,
    pub minimum: f64,
    pub maximum: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum OutputDither {
    OrderedBayer8 {},
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dither: Option<OutputDither>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temporal: Option<TemporalOutput>,
}

/// Analytical particles use frame units: velocity is units/frame and acceleration units/frame².
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParticleEmitter {
    pub seed: u64,
    pub start_frame: u64,
    pub interval_frames: u64,
    pub burst_count: u32,
    pub lifetime_frames: u64,
    /// None emits indefinitely; no maximum composition duration is imposed.
    pub emissions: Option<u64>,
    pub origin: [f64; 2],
    /// Each axis is a symmetric uniform offset around origin, sampled once at birth.
    pub position_spread: [f64; 2],
    pub velocity_min: [f64; 2],
    pub velocity_max: [f64; 2],
    pub acceleration: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathCommand {
    Move {
        to: [f64; 2],
    },
    Line {
        to: [f64; 2],
    },
    Cubic {
        control1: [f64; 2],
        control2: [f64; 2],
        to: [f64; 2],
    },
    // An empty struct variant rejects unknown fields, unlike an internally tagged unit variant.
    Close {},
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathSegment {
    Line {
        start: [f64; 2],
        end: [f64; 2],
    },
    CubicBezier {
        start: [f64; 2],
        control1: [f64; 2],
        control2: [f64; 2],
        end: [f64; 2],
    },
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Property {
    X,
    Y,
    ScaleX,
    ScaleY,
    RotationDegrees,
    Opacity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeCanvas {
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeContent {
    Rect {
        width: NumberExpr,
        height: NumberExpr,
        #[serde(default)]
        radius: NumberExpr,
    },
    Circle {
        radius: NumberExpr,
    },
    Text {
        text: TextExpr,
        font: String,
        size: NumberExpr,
        max_width: NumberExpr,
    },
    Image {
        asset: String,
        width: NumberExpr,
        height: NumberExpr,
    },
    Svg {
        asset: String,
        width: NumberExpr,
        height: NumberExpr,
    },
    Vector {
        shape: VectorShape,
    },
    LiquidField {
        field: LiquidField,
    },
    // This is approved analytic emitter data; no shader or callback is accepted.
    Particles {
        emitter: ParticleEmitter,
        radius: NumberExpr,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeContentInputs {
    #[serde(default)]
    pub text: BTreeMap<String, String>,
    #[serde(default)]
    pub items: BTreeMap<String, Vec<RecipeItem>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeDefinition {
    #[schemars(range(min = 1, max = 1))]
    pub authoring_version: u32,
    pub id: String,
    pub revision: u32,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, NumberParameter>,
    #[serde(default)]
    pub required_capabilities: Vec<Capability>,
    pub background: ColorExpr,
    pub nodes: Vec<RecipeNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeItem {
    pub id: String,
    #[serde(default)]
    pub text: BTreeMap<String, String>,
    #[serde(default)]
    pub numbers: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeKeyframe {
    pub at: FrameExpr,
    pub value: NumberExpr,
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeLayer {
    pub role: String,
    pub content: RecipeContent,
    pub color: ColorExpr,
    #[serde(default)]
    pub transform: RecipeTransform,
    #[serde(default)]
    pub window: RecipeWindow,
    #[serde(default)]
    pub animations: Vec<RecipeTrack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<Gradient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_path: Option<MotionPathAnimation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<LayerDepth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_motion: Option<TextMotion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub karaoke: Option<Karaoke>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<BackdropGlass>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeNode {
    Layer {
        // Indirection bounds the recursive enum size without changing its serialized data.
        layer: Box<RecipeLayer>,
    },
    /// An isolated ordinary Scene composition. Its window and own animation tracks use the
    /// parent visual's clock; child nodes use local time starting at this group's window start.
    /// For example, start10 plus child event15 gives root25, while this group's own event15
    /// gives root15. Each further group start adds another exact local-time offset.
    Group {
        role: String,
        #[serde(default)]
        transform: RecipeTransform,
        #[serde(default)]
        window: RecipeWindow,
        #[serde(default)]
        animations: Vec<RecipeTrack>,
        nodes: Vec<Self>,
    },
    ForEach {
        role: String,
        items: String,
        nodes: Vec<Self>,
    },
    BarChart {
        role: String,
        items: String,
        value_field: String,
        bounds: RecipeRect,
        domain: [f64; 2],
        color: ColorExpr,
        #[serde(default)]
        gap: NumberExpr,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeRect {
    pub x: NumberExpr,
    pub y: NumberExpr,
    pub width: NumberExpr,
    pub height: NumberExpr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeRef {
    pub id: String,
    pub revision: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeRequest {
    #[schemars(range(min = 1, max = 1))]
    pub authoring_version: u32,
    pub recipe: RecipeRef,
    pub instance_id: String,
    pub name: String,
    pub canvas: RecipeCanvas,
    pub timeline: RecipeTimeline,
    #[serde(default)]
    pub content: RecipeContentInputs,
    pub theme: BTreeMap<String, [f32; 4]>,
    #[serde(default)]
    pub parameters: BTreeMap<String, f64>,
    #[serde(default)]
    pub seed: u64,
    #[serde(default)]
    pub fonts: Vec<FontAsset>,
    #[serde(default)]
    pub assets: Vec<Asset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioTimeline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<OutputSettings>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeTimeline {
    pub duration_frames: u64,
    /// Exact integer-frame values interpreted in the owner visual's clock wherever referenced.
    /// A group's own tracks/windows use its parent's clock; children use the group's local clock.
    /// These values are not automatically retimed from root time. Karaoke's explicit
    /// `RootAudioWordCues` clock remains a separate root audio clock.
    #[serde(default)]
    pub events: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeTrack {
    pub property: Property,
    pub keyframes: Vec<RecipeKeyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeTransform {
    #[serde(default)]
    pub x: NumberExpr,
    #[serde(default)]
    pub y: NumberExpr,
    #[serde(default)]
    pub rotation: NumberExpr,
    #[serde(default = "recipe_one")]
    pub scale_x: NumberExpr,
    #[serde(default = "recipe_one")]
    pub scale_y: NumberExpr,
    #[serde(default = "recipe_one")]
    pub opacity: NumberExpr,
}

impl Default for RecipeTransform {
    fn default() -> Self {
        Self {
            x: NumberExpr::default(),
            y: NumberExpr::default(),
            rotation: NumberExpr::default(),
            scale_x: recipe_one(),
            scale_y: recipe_one(),
            opacity: recipe_one(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeWindow {
    #[serde(default)]
    pub start: FrameExpr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<FrameExpr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevealRange {
    pub start: f64,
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SampleEdge {
    #[default]
    Transparent,
    Clamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShutterFraction {
    #[schemars(range(min = 0, max = 1024))]
    pub numerator: u32,
    #[schemars(range(min = 1, max = 1024))]
    pub denominator: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StrokeStyle {
    pub width: f64,
    pub line_cap: LineCap,
    pub line_join: LineJoin,
    pub miter_limit: f64,
    pub dash_array: Vec<f64>,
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TemporalBoundary {
    #[default]
    Clamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TemporalOutput {
    MotionBlur {
        #[schemars(range(min = 2, max = 16))]
        samples: u8,
        shutter: ShutterFraction,
        #[serde(default)]
        boundary: TemporalBoundary,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextExpr {
    Literal { value: String },
    Slot { name: String },
    ItemText { field: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextMotion {
    pub unit: TextMotionUnit,
    #[serde(default)]
    pub order: ClusterOrder,
    #[serde(default)]
    pub anchor: ClusterAnchor,
    #[serde(default)]
    pub start_frame: u64,
    #[serde(default)]
    pub stagger_frames: u64,
    #[serde(default)]
    #[schemars(length(max = 6))]
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextMotionUnit {
    ShapedCluster,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub property: Property,
    pub keyframes: Vec<Keyframe>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub rotation_degrees: f64,
    pub opacity: f64,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation_degrees: 0.0,
            opacity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorMorph {
    pub target: VectorSource,
    #[schemars(length(min = 1))]
    pub keyframes: Vec<VectorMorphKeyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorMorphKeyframe {
    pub frame: u64,
    #[schemars(range(min = 0, max = 1))]
    pub progress: f64,
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorPath {
    pub commands: Vec<PathCommand>,
    #[serde(default)]
    pub fill_rule: FillRule,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorReveal {
    #[schemars(length(min = 1))]
    pub keyframes: Vec<VectorRevealKeyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorRevealKeyframe {
    pub frame: u64,
    pub range: RevealRange,
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorShape {
    pub source: VectorSource,
    #[serde(default = "filled")]
    pub fill: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<StrokeStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reveal: Option<VectorReveal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub morph: Option<VectorMorph>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum VectorSource {
    Inline { path: VectorPath },
    SvgPath { asset: String, path_id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WordBinding {
    pub cue_index: u32,
    pub byte_start: u32,
    pub byte_end: u32,
}

// Serde's internally tagged unit variants ignore extra fields; empty struct variants do not.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum StrictEasing {
    Linear {},
    Step {},
    CubicBezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Spring {
        mass: f64,
        stiffness: f64,
        damping: f64,
        initial_velocity: f64,
    },
    Elastic {},
    Bounce {},
}

impl<'de> Deserialize<'de> for Easing {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match StrictEasing::deserialize(deserializer)? {
            StrictEasing::Linear {} => Self::Linear,
            StrictEasing::Step {} => Self::Step,
            StrictEasing::CubicBezier { x1, y1, x2, y2 } => Self::CubicBezier { x1, y1, x2, y2 },
            StrictEasing::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            } => Self::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            },
            StrictEasing::Elastic {} => Self::Elastic,
            StrictEasing::Bounce {} => Self::Bounce,
        })
    }
}

// Frozen defaults are local, rather than calls into mutable runtime implementations.
fn recipe_one() -> NumberExpr {
    NumberExpr::Literal { value: 1.0 }
}
fn scalar_one() -> f64 {
    1.0
}
fn filled() -> bool {
    true
}
fn hold_one() -> u64 {
    1
}
fn unit_gain() -> f32 {
    1.0
}
