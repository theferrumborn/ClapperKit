//! Typed, provider-independent source data for the bounded recipe compiler.

use rve_animation::ParticleEmitter;
use rve_scene::{
    Asset, AudioTimeline, BackdropGlass, Easing, Effect, FontAsset, FrameRate, Gradient, Karaoke,
    LayerDepth, Mask, MotionPathAnimation, OutputSettings, Property, TextMotion, VectorShape,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Public source fields stay source-compatible; frozen_v1 owns their wire and schema implementations.
pub const AUTHORING_VERSION: u32 = 1;
pub const COMPILER_VERSION: &str = "rve-recipe-1";
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeRef {
    pub id: String,
    pub revision: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NumberParameter {
    pub default: f64,
    pub minimum: f64,
    pub maximum: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeDefinition {
    pub authoring_version: u32,
    pub id: String,
    pub revision: u32,
    pub name: String,
    pub description: String,
    pub parameters: BTreeMap<String, NumberParameter>,
    pub required_capabilities: Vec<Capability>,
    pub background: ColorExpr,
    pub nodes: Vec<RecipeNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeCanvas {
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeTimeline {
    pub duration_frames: u64,
    /// Exact integer-frame values interpreted in the owner visual's clock wherever referenced.
    /// A group's own tracks/windows use its parent's clock; children use the group's local clock.
    /// These values are not automatically retimed from root time. Karaoke's explicit
    /// `RootAudioWordCues` clock remains a separate root audio clock.
    pub events: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeItem {
    pub id: String,
    pub text: BTreeMap<String, String>,
    pub numbers: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecipeContentInputs {
    pub text: BTreeMap<String, String>,
    pub items: BTreeMap<String, Vec<RecipeItem>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeRequest {
    pub authoring_version: u32,
    pub recipe: RecipeRef,
    pub instance_id: String,
    pub name: String,
    pub canvas: RecipeCanvas,
    pub timeline: RecipeTimeline,
    pub content: RecipeContentInputs,
    pub theme: BTreeMap<String, [f32; 4]>,
    pub parameters: BTreeMap<String, f64>,
    pub seed: u64,
    pub fonts: Vec<FontAsset>,
    pub assets: Vec<Asset>,
    pub audio: Option<AudioTimeline>,
    pub output: Option<OutputSettings>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasAxis {
    Width,
    Height,
}

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
pub enum ColorExpr {
    Literal { value: [f32; 4] },
    Token { name: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TextExpr {
    Literal { value: String },
    Slot { name: String },
    ItemText { field: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// An exact owner-local frame expression, without implicit conversion from root time.
/// `EndBefore` subtracts from the request's shared `duration_frames`; it does not infer a
/// group's visible length. Nested ordinary Scene composition clocks retain their existing semantics.
pub enum FrameExpr {
    Frame { frame: u64 },
    Event { name: String, offset: i64 },
    EndBefore { frames: u64 },
}

impl Default for FrameExpr {
    fn default() -> Self {
        Self::Frame { frame: 0 }
    }
}

/// A separately versioned timing overlay; it does not widen frozen authoring 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeTimingOverlay {
    #[schemars(range(min = 1, max = 1))]
    pub timing_version: u32,
    #[schemars(length(min = 1, max = 64))]
    pub bindings: Vec<VectorRevealTiming>,
}

/// Independently versioned modifiers for concrete Compiler1-expanded members.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoilOverlay {
    #[schemars(range(min = 1, max = 1))]
    pub overlay_version: u32,
    #[schemars(length(min = 1, max = 64))]
    pub bindings: Vec<BoilBinding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoilBinding {
    /// Concrete path below the recipe instance, including explicit repeated item IDs.
    #[schemars(length(min = 1, max = 32))]
    pub member_path: Vec<String>,
    pub geometry: rve_scene::GeometryModifiers,
}

/// Scene11 output and separately identified Compiler1 and overlay provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct BoilRecipeResult {
    pub scene: rve_scene::Scene,
    pub compiler1_receipt: RecipeReceipt,
    pub overlay_source_hash: String,
    /// Original timing inputs, when timing was applied before the geometry overlay.
    pub timing_source_hash: Option<String>,
    pub scene_digest: String,
    pub diagnostics: Vec<RecipeDiagnostic>,
}

/// Captured compile report fields needed to verify a previous Scene11 output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BoilReceipt {
    pub compiler1_receipt: RecipeReceipt,
    pub boil_source_hash: String,
    #[serde(default)]
    pub timing_source_hash: Option<String>,
    pub scene_digest: String,
}

impl BoilRecipeResult {
    pub fn receipt(&self) -> BoilReceipt {
        BoilReceipt {
            compiler1_receipt: self.compiler1_receipt.clone(),
            boil_source_hash: self.overlay_source_hash.clone(),
            timing_source_hash: self.timing_source_hash.clone(),
            scene_digest: self.scene_digest.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorRevealTiming {
    /// Definition role path, including group/repeat roles and the target layer role.
    #[schemars(length(min = 1, max = 32))]
    pub role_path: Vec<String>,
    pub start: FrameExpr,
    pub end: FrameExpr,
}

/// A separate input contract for retiming all animated blob tracks in selected liquid layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidTimingOverlay {
    #[schemars(range(min = 1, max = 1))]
    pub timing_version: u32,
    #[schemars(length(min = 1, max = 64))]
    pub bindings: Vec<LiquidTrackTiming>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidTrackTiming {
    #[schemars(length(min = 1, max = 32))]
    pub role_path: Vec<String>,
    #[schemars(length(min = 2, max = 64))]
    pub frames: Vec<FrameExpr>,
}

/// Version 2 binds individual blob properties without changing version 1's contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidTimingOverlayV2 {
    #[schemars(range(min = 2, max = 2))]
    pub timing_version: u32,
    #[schemars(length(min = 1, max = 64))]
    pub bindings: Vec<LiquidTrackTimingV2>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiquidTrackTimingV2 {
    #[schemars(length(min = 1, max = 32))]
    pub role_path: Vec<String>,
    #[schemars(range(min = 0, max = 31))]
    pub blob_index: u32,
    pub property: rve_scene::LiquidProperty,
    #[schemars(length(min = 2, max = 64))]
    pub frames: Vec<FrameExpr>,
}

pub enum LiquidTimingInput {
    V1(LiquidTimingOverlay),
    V2(LiquidTimingOverlayV2),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecipeWindow {
    pub start: FrameExpr,
    pub end: Option<FrameExpr>,
}

fn one() -> NumberExpr {
    NumberExpr::Literal { value: 1.0 }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeTransform {
    pub x: NumberExpr,
    pub y: NumberExpr,
    pub rotation: NumberExpr,
    pub scale_x: NumberExpr,
    pub scale_y: NumberExpr,
    pub opacity: NumberExpr,
}

impl Default for RecipeTransform {
    fn default() -> Self {
        Self {
            x: NumberExpr::default(),
            y: NumberExpr::default(),
            rotation: NumberExpr::default(),
            scale_x: one(),
            scale_y: one(),
            opacity: one(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeKeyframe {
    pub at: FrameExpr,
    pub value: NumberExpr,
    pub easing: Easing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeTrack {
    pub property: Property,
    pub keyframes: Vec<RecipeKeyframe>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecipeContent {
    Rect {
        width: NumberExpr,
        height: NumberExpr,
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
        field: rve_scene::LiquidField,
    },
    // This is approved analytic emitter data; no shader or callback is accepted.
    Particles {
        emitter: ParticleEmitter,
        radius: NumberExpr,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeLayer {
    pub role: String,
    pub content: RecipeContent,
    pub color: ColorExpr,
    pub transform: RecipeTransform,
    pub window: RecipeWindow,
    pub animations: Vec<RecipeTrack>,
    pub gradient: Option<Gradient>,
    pub mask: Option<Mask>,
    pub effects: Vec<Effect>,
    pub motion_path: Option<MotionPathAnimation>,
    pub depth: Option<LayerDepth>,
    pub text_motion: Option<TextMotion>,
    pub karaoke: Option<Karaoke>,
    pub backdrop: Option<BackdropGlass>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeRect {
    pub x: NumberExpr,
    pub y: NumberExpr,
    pub width: NumberExpr,
    pub height: NumberExpr,
}

#[derive(Debug, Clone, PartialEq)]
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
        transform: RecipeTransform,
        window: RecipeWindow,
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
        gap: NumberExpr,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SemanticBinding {
    pub role: String,
    pub member_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeReceipt {
    pub recipe: RecipeRef,
    pub compiler_version: String,
    pub source_hash: String,
    pub instance_id: String,
    /// BLAKE3 of the full serialized expanded Scene, including metadata, font/asset records,
    /// audio and output settings. This is not a subtree-only digest or an ownership claim.
    /// External asset bytes are not included here; Project captures and hashes them separately.
    pub generated_members_digest: String,
    pub bindings: Vec<SemanticBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeDiagnostic {
    // Character count and the authored leaf window are review aids, not readability proof.
    TextRequiresReview {
        member_id: String,
        characters: usize,
        /// Length of this text layer's authored window in its owner visual's local frames.
        /// Ancestor group windows/clipping are not intersected; this is not visible root time.
        authored_window_frames: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeResult {
    #[schemars(schema_with = "compiler_scene_schema")]
    pub scene: rve_scene::Scene,
    pub receipt: RecipeReceipt,
    pub diagnostics: Vec<RecipeDiagnostic>,
}

/// Compiler1 output and a separate hash of the original sources plus timing overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedRecipeResult {
    pub result: RecipeResult,
    pub timing_source_hash: String,
}

fn compiler_scene_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // Compiler1 still emits Scene10 even when the runtime's default schema advances.
    let name = "RecipeCompilerSceneV10";
    let prefix = format!(
        "#{}/{name}",
        generator
            .settings()
            .definitions_path
            .trim_start_matches('#')
            .trim_end_matches('/')
    );
    let mut schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../../schema/scene-v10.schema.json"))
            .expect("published Scene10 schema is valid JSON");
    let object = schema.as_object_mut().expect("Scene10 schema is an object");
    object.remove("$id");
    object.remove("$schema");
    rebase_compiler_scene_refs(&mut schema, &prefix);
    generator.definitions_mut().insert(name.into(), schema);
    schemars::Schema::try_from(serde_json::json!({"$ref":prefix}))
        .expect("compiler scene reference schema is an object")
}

fn rebase_compiler_scene_refs(value: &mut serde_json::Value, prefix: &str) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(serde_json::Value::String(reference)) = object.get_mut("$ref")
                && let Some(local) = reference.strip_prefix('#')
            {
                *reference = format!("{prefix}{local}");
            }
            for child in object.values_mut() {
                rebase_compiler_scene_refs(child, prefix);
            }
        }
        serde_json::Value::Array(array) => {
            for child in array {
                rebase_compiler_scene_refs(child, prefix);
            }
        }
        _ => {}
    }
}
