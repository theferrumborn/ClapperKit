//! Strict versioned scenes with frozen legacy contracts and bounded visual compositions.

// Cache consumers need the actual dependency sources, including local path overrides.
#[doc(hidden)]
pub mod fingerprint_sources;

pub use rve_animation::{Easing, Keyframe, Property, TimelineChain, Track};
pub use rve_core::{FrameRate, FrameSample};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod audio;
mod exact_numbers;
mod exact_scene;
mod exact_tags;
pub use audio::{
    AudioAsset, AudioSampleRange, AudioTimeline, AudioTrack, AudioTransition, AudioWordCue,
};
pub use exact_scene::{
    SceneParseError, parse_exact_typed_json, parse_scene_bytes, parse_scene_bytes_with_limit,
};
pub mod audio_driver;
pub mod skin3d;
pub use audio_driver::{AudioEnvelopeDriver, AudioEnvelopeMeasure};
pub mod procedural;
pub use procedural::{
    MotionPathAnimation, ProceduralLimits, particle_emitter_with_scene_seed, validate_procedural,
};

pub mod brush;
pub use brush::{BrushGrain, BrushStroke, BrushTip};
pub mod vector;
pub use vector::{
    PathGeometryRef, VectorMorph, VectorMorphKeyframe, VectorReveal, VectorRevealKeyframe,
    VectorShape, VectorSource,
};
mod geometry;
pub use geometry::{GeometryModifiers, LineBoil, MAX_BOIL_CONTROL_VISITS, control_point_count};
mod camera;
pub mod scene3d;
pub mod scene3d_eval;
pub mod scene3d_memory;
// Binding validation is available for integration work; no scene version accepts it yet.
#[doc(hidden)]
pub mod texture3d;
pub use camera::{
    Camera, CameraOrder, CameraProjection, CameraProperty, CameraTrack, EvaluatedProjection,
    LayerDepth,
};
mod composition;
pub use composition::{Composition, EvaluatedLayer, EvaluatedVisual, VisualView};
mod sample;
use sample::SceneTime;
mod temporal;
pub use temporal::{ExposurePlan, ShutterFraction, TemporalBoundary, TemporalOutput};
mod canvas_text;
mod text;
pub use canvas_text::{CanvasTextAlign, CanvasTextBaseline, CanvasTextDirection, CanvasTextLayout};
pub use text::{
    ClusterAnchor, ClusterOrder, Karaoke, KaraokeClock, KaraokeMode, TextMotion, TextMotionUnit,
    WordBinding,
};
mod rig;
pub use rig::{
    Bone, BoneTransform, EvaluatedAffine, EvaluatedRigLayer, ExpressionPart, NamedExpression,
    NamedKeyframe, NamedPose, PoseBone, Rig, RigAttachment, RigMaskSpace, RigPlayback,
};
mod effects;
pub use effects::*;
mod liquid;
pub use liquid::*;
pub mod glyph_field;
pub use glyph_field::{
    EvaluatedGlyphBlob, EvaluatedGlyphField, GlyphField, GlyphFieldOperation, GlyphFieldSource,
};
mod pixel;
pub use pixel::*;
#[cfg(test)]
mod brush_tests;
#[cfg(test)]
mod effects_tests;
#[cfg(test)]
mod geometry_tests;
#[cfg(test)]
mod glyph_field_tests;
mod pixel_strict;
#[cfg(test)]
mod pixel_tests;
#[cfg(test)]
mod scene15_tests;
#[cfg(test)]
mod scene16_tests;
#[cfg(test)]
mod scene17_tests;
#[cfg(test)]
mod scene18_tests;
#[cfg(test)]
mod scene20_tests;
#[cfg(test)]
mod scene21_tests;
#[cfg(test)]
mod temporal_tests;
pub const SCHEMA_VERSION: u32 = 35;

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    #[schemars(range(min = 35, max = 35), extend("const" = 35))]
    /// Scene wire-format version selected for parsing.
    pub schema_version: u32,
    /// Human-readable scene label.
    pub name: String,
    #[schemars(range(min = 1))]
    /// Canvas width in pixels.
    pub width: u32,
    #[schemars(range(min = 1))]
    /// Canvas height in pixels.
    pub height: u32,
    /// Frame rate as positive numerator and denominator.
    pub fps: FrameRate,
    #[schemars(range(min = 1))]
    /// Number of frames in the scene.
    pub duration_frames: u64,
    #[serde(default)]
    /// Seed for deterministic procedural content.
    pub seed: u64,
    /// Canvas background in straight-alpha encoded-sRGB RGBA.
    pub background: [f32; 4],
    /// Declared font assets.
    pub fonts: Vec<FontAsset>,
    // None inherits every declared font; an explicit empty list disables font lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 64))]
    /// Ordered font IDs for fallback, or all declared fonts when omitted.
    pub font_scope: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// Declared visual assets and project-relative paths.
    pub assets: Vec<Asset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional audio timeline.
    pub audio: Option<AudioTimeline>,
    /// Visual layers in painter order.
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// Reusable nested canvases.
    pub compositions: Vec<Composition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional root 2D camera.
    pub camera: Option<Camera>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional root rig for attached layers.
    pub rig: Option<Rig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional output processing settings.
    pub output: Option<OutputSettings>,
    /// Authoring identity only; rendering does not read or load recipe sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authoring: Option<AuthoringReceipt>,
    /// Independent source-owned instances; these records do not alter rendering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 64))]
    pub authoring_instances: Vec<AuthoringInstance>,
}

/// Structural ownership metadata; staleness is checked by authoring operations, not rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthoringInstance {
    #[schemars(range(min = 1, max = 1))]
    /// Version of the managed instance record.
    pub version: u32,
    #[schemars(length(min = 1, max = 128), extend("pattern" = "^[A-Za-z0-9._-]+$"))]
    /// Identifier of the source recipe.
    pub recipe_id: String,
    #[schemars(range(min = 1))]
    /// Source recipe revision.
    pub recipe_revision: u32,
    #[schemars(length(min = 1, max = 128), extend("pattern" = "^[A-Za-z0-9._-]+$"))]
    /// Identifier of this recipe instance.
    pub instance_id: String,
    #[schemars(extend("const" = "rve-recipe-1"))]
    /// Identifier of the recipe compiler version.
    pub compiler_version: String,
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    /// Digest identifying the stored source recipe bytes.
    pub storage_hash: String,
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    /// Digest of the captured compiler input.
    pub compiler_source_hash: String,
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    /// Digest of the compiler-generated scene.
    pub compiler_generated_digest: String,
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    /// Digest of the managed instance subtree.
    pub subtree_digest: String,
    #[schemars(length(min = 1, max = 128), extend("pattern" = "^[A-Za-z0-9._-]+$"))]
    /// Layer ID that owns this instance.
    pub owner_layer_id: String,
    #[schemars(length(min = 1, max = 128), extend("pattern" = "^[A-Za-z0-9._-]+$"))]
    /// Root composition ID for this instance.
    pub root_composition_id: String,
    #[schemars(length(min = 1, max = 256))]
    /// IDs of compositions owned by this instance.
    pub composition_ids: Vec<String>,
    #[schemars(length(max = 4096))]
    /// Bindings from recipe roles to managed scene members.
    pub bindings: Vec<AuthoringBinding>,
}

/// Managed metadata has no runtime authority and does not contain the source itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthoringReceipt {
    #[schemars(length(min = 1, max = 128), extend("pattern" = "^[A-Za-z0-9._-]+$"))]
    /// Identifier of the source recipe.
    pub recipe_id: String,
    #[schemars(range(min = 1))]
    /// Source recipe revision.
    pub recipe_revision: u32,
    #[schemars(length(min = 1, max = 128), extend("pattern" = "^[A-Za-z0-9._-]+$"))]
    /// Identifier of this recipe instance.
    pub instance_id: String,
    #[schemars(extend("const" = "rve-recipe-1"))]
    /// Identifier of the recipe compiler version.
    pub compiler_version: String,
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    /// Digest identifying the stored source recipe bytes.
    pub storage_hash: String,
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    /// Digest of the captured compiler input.
    pub compiler_source_hash: String,
    /// Original Compiler1 digest remains separate from the expanded managed Scene17 digest.
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    pub compiler_generated_digest: String,
    /// Digest of the complete managed Scene17 with authoring removed; never hash this field itself.
    #[schemars(length(equal = 64), extend("pattern" = "^[a-f0-9]{64}$"))]
    pub managed_scene_digest: String,
    #[schemars(length(max = 4096))]
    /// Bindings from recipe roles to managed scene members.
    pub bindings: Vec<AuthoringBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthoringBinding {
    #[schemars(length(min = 1, max = 4096))]
    /// Role declared by the source recipe.
    pub role: String,
    #[schemars(length(min = 1, max = 128), extend("pattern" = "^[A-Za-z0-9._-]+$"))]
    /// ID of the scene member associated with the binding role.
    pub member_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontAsset {
    /// Font ID used by text layers.
    pub id: String,
    /// Project-relative font file path.
    pub path: String,
    /// Font family name used for resolution.
    pub family: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Svg,
    Png,
    /// One bounded AV1-in-MP4 video-clip source captured by the project.
    Clip,
    /// A captured Radiance HDR environment; this is not a 2D image asset.
    Hdr,
    /// One captured self-contained GLB model.
    Glb,
}

/// HDR input files have their own limit in addition to aggregate asset budgets.
pub const MAX_HDR_ASSET_BYTES: u64 = 16 * 1024 * 1024;
/// Captured GLB inputs have a separate single-file admission limit.
pub const MAX_GLB_ASSET_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    /// Asset ID referenced by layer content.
    pub id: String,
    /// Project-relative path to the asset.
    pub path: String,
    /// Declared visual asset type.
    pub kind: AssetKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// Unique layer identifier within its owning canvas.
    pub id: String,
    /// Visual content painted by the layer.
    pub content: Content,
    /// Straight-alpha encoded-sRGB tint multiplied by the content.
    pub color: [f32; 4],
    #[serde(default)]
    /// Placement, scale, rotation and opacity in the owner canvas.
    pub transform: Transform,
    #[serde(default)]
    /// Time-varying tracks for transform properties.
    pub animations: Vec<Track>,
    #[serde(default)]
    /// First visible owner frame, inclusive.
    pub start_frame: u64,
    /// First invisible owner frame, exclusive; omitted uses the owner duration.
    pub end_frame: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional paint gradient.
    pub gradient: Option<Gradient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional alpha mask in owner-canvas coordinates.
    pub mask: Option<Mask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// Effects applied in order before masking and opacity.
    pub effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional remapping of the layer-local clock.
    pub timeline: Option<TimelineChain>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional animated path added to the layer position.
    pub motion_path: Option<MotionPathAnimation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional layer depth and tracks for a 2D camera.
    pub depth: Option<LayerDepth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional shaped-cluster animation.
    pub text_motion: Option<TextMotion>,
    /// Optional Canvas-style single-line layout; direction and baselines require Scene30.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_layout: Option<CanvasTextLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional cue-driven word highlighting.
    pub karaoke: Option<Karaoke>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional bone attachment.
    pub rig_attachment: Option<RigAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional playback override for a child composition rig.
    pub rig_playback: Option<RigPlayback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional glass effect sampling layers below.
    pub backdrop: Option<BackdropGlass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional source and mask geometry modifiers.
    pub geometry: Option<GeometryModifiers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional source and mask raster sampling modes.
    pub sampling: Option<SamplingModifiers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional audio envelope driving a transform property.
    pub audio_driver: Option<AudioEnvelopeDriver>,
    /// Optional independent source clock rate for video clips; Scene25 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_clock: Option<FrameRate>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Content {
    /// A compact model reference resolved against the captured project input.
    Scene3dAsset(scene3d::Scene3dAsset),
    Scene3d {
        #[serde(with = "arc_scene3d")]
        #[schemars(with = "scene3d::Scene3d")]
        /// Embedded 3D scene rendered into a viewport.
        scene: Arc<scene3d::Scene3d>,
    },
    // A separate variant keeps every previously published scene3d wire shape frozen.
    Scene3dTextured {
        #[serde(with = "arc_scene3d")]
        #[schemars(with = "scene3d::Scene3d")]
        /// Embedded 3D scene rendered into a viewport.
        scene: Arc<scene3d::Scene3d>,
        #[serde(with = "arc_texture3d")]
        #[schemars(with = "texture3d::TextureBindings3d")]
        /// Texture bindings for the embedded scene.
        textures: Arc<texture3d::TextureBindings3d>,
    },
    /// One AV1-in-MP4 clip decoded as a bounded frame source.
    ///
    /// `source_fps` and the layer-local clock define the checked rational
    /// mapping used by the renderer; `source_frames` bounds the clip's
    /// declared source range. See `docs/CLIP_DECODE.md`.
    VideoClip {
        /// ID of the declared AV1-in-MP4 clip asset.
        asset: String,
        /// Destination box width in layer-local pixels.
        width: f64,
        /// Destination box height in layer-local pixels.
        height: f64,
        /// Source frame rate used to map the clip clock.
        source_fps: FrameRate,
        #[schemars(range(min = 0))]
        /// First selected source frame.
        source_start_frame: u64,
        #[schemars(range(min = 1))]
        /// Number of source frames in the selected range.
        source_frames: u64,
    },
    GlyphField {
        /// Glyph source and blobs for the signed-distance field.
        field: GlyphField,
    },
    BrushStroke {
        /// Editable brush stroke geometry and pigment settings.
        stroke: BrushStroke,
    },
    LiquidField {
        /// Blob geometry and blending settings.
        field: LiquidField,
    },
    Composition {
        /// ID of the child composition to draw.
        composition: String,
    },
    Vector {
        /// Vector path source and paint settings.
        shape: VectorShape,
    },
    Rect {
        /// Rectangle width in layer-local pixels.
        width: f64,
        /// Rectangle height in layer-local pixels.
        height: f64,
        #[serde(default)]
        /// Rounded corner radius in layer-local pixels.
        radius: f64,
    },
    Circle {
        /// Circle radius in layer-local pixels.
        radius: f64,
    },
    Text {
        /// Text to shape and render.
        text: String,
        /// ID of a declared font.
        font: String,
        /// Font size in layer-local pixels.
        size: f64,
        /// Maximum line width in layer-local pixels.
        max_width: f64,
    },
    Svg {
        /// ID of a declared SVG asset.
        asset: String,
        /// Destination box width in layer-local pixels.
        width: f64,
        /// Destination box height in layer-local pixels.
        height: f64,
    },
    Image {
        /// ID of a declared PNG asset.
        asset: String,
        /// Destination box width in layer-local pixels.
        width: f64,
        /// Destination box height in layer-local pixels.
        height: f64,
    },
    // Preserve the complete PNG for sampling across the crop boundary; dimensions are destination-local.
    ImageRegion {
        /// ID of a declared PNG asset.
        asset: String,
        /// Destination box width in layer-local pixels.
        width: f64,
        /// Destination box height in layer-local pixels.
        height: f64,
        // Ordered as source x, y, width and height in decoded PNG pixel coordinates.
        /// Source x, y, width and height in decoded PNG pixels.
        source_rect: [f64; 4],
    },
    IndexedImage {
        /// ID of a declared indexed PNG asset.
        asset: String,
        /// Destination box width in layer-local pixels.
        width: f64,
        /// Destination box height in layer-local pixels.
        height: f64,
        #[serde(default)]
        /// Palette source and optional cycle.
        palette: IndexedPalette,
    },
    Particles {
        /// Deterministic particle birth and trajectory settings.
        emitter: rve_animation::ParticleEmitter,
        /// Radius of each particle in layer-local pixels.
        radius: f64,
    },
}

// Share large native source payloads across scene/layer clones without changing their JSON shape.
mod arc_scene3d {
    use super::*;

    pub fn serialize<S: serde::Serializer>(
        source: &Arc<scene3d::Scene3d>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        source.as_ref().serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<scene3d::Scene3d>, D::Error> {
        scene3d::Scene3d::deserialize(deserializer).map(Arc::new)
    }
}

// Share binding payloads across cloned layers while retaining their JSON shape.
mod arc_texture3d {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        source: &Arc<texture3d::TextureBindings3d>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        source.as_ref().serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<texture3d::TextureBindings3d>, D::Error> {
        texture3d::TextureBindings3d::deserialize(deserializer).map(Arc::new)
    }
}

impl Content {
    /// Deterministic floor mapping from a layer-local scene frame to a source frame.
    ///
    /// The layer-local frame is converted with the scene frame rate, then
    /// mapped through the clip's declared source frame rate:
    /// `source_start_frame + floor(local_frame * scene_den * source_num /
    /// (scene_num * source_den))`. Returns `None` for non-clip content,
    /// invalid/zero frame rates, arithmetic overflow, or a mapped frame outside
    /// the declared `[source_start_frame, source_start_frame + source_frames)`
    /// range. The future renderer must use this same rule so edit and export
    /// agree.
    pub fn video_clip_source_frame(&self, scene_fps: FrameRate, local_frame: u64) -> Option<u64> {
        self.video_clip_source_sample(scene_fps, FrameSample::integer(local_frame))
    }

    /// Map the complete rational scene sample before flooring to a source frame index.
    pub fn video_clip_source_sample(
        &self,
        scene_fps: FrameRate,
        sample: FrameSample,
    ) -> Option<u64> {
        let Self::VideoClip {
            source_fps,
            source_start_frame,
            source_frames,
            ..
        } = self
        else {
            return None;
        };
        let offset = scene_fps
            .sample_ticks_floor_rational(sample, *source_fps)
            .ok()?;
        let source = u128::from(*source_start_frame).checked_add(offset)?;
        let source = u64::try_from(source).ok()?;
        let end = source_start_frame.checked_add(*source_frames)?;
        (source < end).then_some(source)
    }

    pub fn path_geometry(&self) -> Option<PathGeometryRef<'_>> {
        match self {
            Self::Vector { shape } => Some(shape.path_geometry()),
            Self::BrushStroke { stroke } => Some(stroke.path_geometry()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Gradient {
    Linear {
        /// Gradient start in layer-local pixels.
        start: [f64; 2],
        /// Gradient end in layer-local pixels.
        end: [f64; 2],
        #[schemars(length(min = 2, max = 16))]
        /// Ordered gradient colour stops.
        stops: Vec<GradientStop>,
    },
    /// Interpolate straight components in encoded sRGB before linear compositing.
    LinearSrgb {
        /// Gradient start in layer-local pixels.
        start: [f64; 2],
        /// Gradient end in layer-local pixels.
        end: [f64; 2],
        #[schemars(length(min = 2, max = 16))]
        /// Ordered gradient colour stops.
        stops: Vec<GradientStop>,
    },
    Radial {
        /// Gradient centre in layer-local pixels.
        center: [f64; 2],
        /// Gradient radius in layer-local pixels.
        radius: f64,
        #[schemars(length(min = 2, max = 16))]
        /// Ordered gradient colour stops.
        stops: Vec<GradientStop>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GradientStop {
    #[schemars(range(min = 0, max = 1))]
    /// Position along the gradient from zero to one.
    pub offset: f64,
    /// Straight-alpha encoded-sRGB RGBA stop colour.
    pub color: [f32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mask {
    /// Visual content whose coverage supplies the mask alpha.
    pub content: Content,
    #[serde(default)]
    /// Mask placement in owner-canvas coordinates, or bone space when selected.
    pub transform: Transform,
    #[serde(default)]
    /// Tracks for the mask transform.
    pub animations: Vec<Track>,
    #[serde(default)]
    /// Use the complement of the mask alpha.
    pub invert: bool,
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    /// Horizontal translation in owner pixels before anchor adjustment.
    pub x: f64,
    /// Vertical translation in owner pixels before anchor adjustment.
    pub y: f64,
    /// Horizontal scale about the local anchor.
    pub scale_x: f64,
    /// Vertical scale about the local anchor.
    pub scale_y: f64,
    /// Clockwise screen rotation in degrees about the local anchor.
    pub rotation_degrees: f64,
    /// Layer opacity multiplier from zero to one.
    pub opacity: f64,
    /// The pivot in local pixels. Scale and rotation leave this point at
    /// (x + anchor[0], y + anchor[1]) in the parent coordinate system.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_anchor"
    )]
    #[schemars(with = "[f64; 2]")]
    pub anchor: Option<[f64; 2]>,
}

fn deserialize_anchor<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<[f64; 2]>, D::Error> {
    // Explicit null is rejected so field presence has the same contract in every wire version.
    <[f64; 2]>::deserialize(deserializer).map(Some)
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
            anchor: None,
        }
    }
}

// Presence is distinct from value: a v1 `gradient: null` must not masquerade as an omitted field.
#[derive(Default)]
enum Presence<T> {
    #[default]
    Missing,
    Present(T),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Presence<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::Present)
    }
}

impl<T: Default> Presence<T> {
    fn present(&self) -> bool {
        matches!(self, Self::Present(_))
    }
    fn into_value(self) -> T {
        match self {
            Self::Missing => T::default(),
            Self::Present(value) => value,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneWire {
    schema_version: u32,
    name: String,
    width: u32,
    height: u32,
    fps: FrameRate,
    duration_frames: u64,
    #[serde(default)]
    seed: u64,
    background: [f32; 4],
    fonts: Vec<FontAsset>,
    #[serde(default)]
    font_scope: Presence<Option<Vec<String>>>,
    #[serde(default)]
    assets: Presence<Vec<Asset>>,
    #[serde(default)]
    audio: Presence<Option<audio::AudioTimelineWire>>,
    layers: Vec<LayerWire>,
    #[serde(default)]
    compositions: Presence<Vec<CompositionWire>>,
    #[serde(default)]
    camera: Presence<Option<Camera>>,
    #[serde(default)]
    rig: Presence<Option<Rig>>,
    #[serde(default)]
    output: Presence<Option<OutputSettingsWire>>,
    #[serde(default)]
    authoring: Presence<Option<AuthoringReceipt>>,
    #[serde(default)]
    authoring_instances: Presence<Vec<AuthoringInstance>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputSettingsWire {
    #[serde(default)]
    dither: Option<OutputDither>,
    #[serde(default)]
    temporal: Presence<Option<TemporalOutput>>,
    #[serde(default)]
    pixel_canvas: Presence<Option<PixelCanvas>>,
}
impl OutputSettingsWire {
    fn into_output(self, version: u32) -> Result<OutputSettings, String> {
        if version < 12 && self.pixel_canvas.present() {
            return Err("output.pixel_canvas requires schema v12, including null".into());
        }
        if version < 10 && self.temporal.present() {
            return Err("output.temporal requires schema v10, including null".into());
        }
        Ok(OutputSettings {
            dither: self.dither,
            temporal: self.temporal.into_value(),
            pixel_canvas: self.pixel_canvas.into_value(),
        })
    }
}

// Definitions must retain their enclosing scene version during nested layer conversion.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompositionWire {
    id: String,
    width: u32,
    height: u32,
    duration_frames: u64,
    #[serde(default)]
    seed: u64,
    background: [f32; 4],
    #[serde(default)]
    font_scope: Presence<Option<Vec<String>>>,
    layers: Vec<LayerWire>,
    #[serde(default)]
    camera: Presence<Option<Camera>>,
    #[serde(default)]
    rig: Presence<Option<Rig>>,
    #[serde(default)]
    pixel_canvas: Presence<Option<PixelCanvas>>,
}

// Expression deltas use Transform too, so the enclosing scene version must gate them.
fn reject_legacy_rig_anchors(rig: &Presence<Option<Rig>>, version: u32) -> Result<(), String> {
    if version < 34
        && matches!(rig, Presence::Present(Some(rig)) if rig.expressions.iter().flat_map(|expression| &expression.parts).any(|part| part.delta.anchor.is_some()))
    {
        return Err("rig expression anchor requires schema v34".into());
    }
    Ok(())
}

impl CompositionWire {
    fn into_composition(self, version: u32) -> Result<Composition, String> {
        reject_legacy_rig_anchors(&self.rig, version)?;
        if version < 19 && self.font_scope.present() {
            return Err("definition font_scope requires schema v19, including null".into());
        }
        if version < 12 && self.pixel_canvas.present() {
            return Err("definition pixel_canvas requires schema v12, including null".into());
        }
        if version < 8 && self.rig.present() {
            return Err("definition rig requires schema v8, including null".into());
        }
        if version < 6 && self.camera.present() {
            return Err("definition camera requires schema v6, including null".into());
        }
        Ok(Composition {
            id: self.id,
            width: self.width,
            height: self.height,
            duration_frames: self.duration_frames,
            seed: self.seed,
            background: self.background,
            font_scope: self.font_scope.into_value(),
            layers: self
                .layers
                .into_iter()
                .map(|layer| layer.into_layer(version))
                .collect::<Result<_, _>>()?,
            camera: self.camera.into_value(),
            rig: self.rig.into_value(),
            pixel_canvas: self.pixel_canvas.into_value(),
        })
    }
}

impl<'de> Deserialize<'de> for Composition {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        CompositionWire::deserialize(deserializer)?
            .into_composition(SCHEMA_VERSION)
            .map_err(serde::de::Error::custom)
    }
}

// Check all materials, including those unused by the visible object list.
fn native_content_uses_blend(content: &Content) -> bool {
    matches!(content, Content::Scene3d { scene } if scene.materials.iter().any(|material| matches!(material.alpha, scene3d::AlphaMode3d::Blend {})))
}

fn native_content_uses_pbr(content: &Content) -> bool {
    match content {
        Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => scene
            .materials
            .iter()
            .any(|material| material.pbr.is_some()),
        _ => false,
    }
}

fn native_content_uses_punctual_light(content: &Content) -> bool {
    match content {
        Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => scene
            .lights
            .iter()
            .any(|light| light.emitter.is_some() || !light.position_tracks.is_empty()),
        _ => false,
    }
}

fn native_content_uses_environment(content: &Content) -> bool {
    match content {
        Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => {
            scene.environment_asset.is_some()
        }
        _ => false,
    }
}

fn native_content_uses_lens(content: &Content) -> bool {
    match content {
        Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => {
            scene.camera.depth_of_field.is_some() || scene.camera.focus_object.is_some()
        }
        _ => false,
    }
}

fn native_content_uses_skin(content: &Content) -> bool {
    // Inspect all declared meshes, including unused sources in dormant compositions.
    matches!(content, Content::Scene3d { scene } if scene.meshes.iter().any(|mesh| matches!(mesh.source, scene3d::MeshSource3d::SkinnedIndexed { .. })))
}

// Keep presence until the enclosing scene version has been checked; null is a field too.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CanvasTextLayoutWire {
    alignment: CanvasTextAlign,
    #[serde(default)]
    max_width: Option<f64>,
    #[serde(default)]
    direction: Presence<Option<CanvasTextDirection>>,
    #[serde(default)]
    baseline: Presence<CanvasTextBaseline>,
}

impl CanvasTextLayoutWire {
    fn into_layout(self, version: u32) -> Result<CanvasTextLayout, String> {
        if version < 30
            && (self.direction.present()
                || self.baseline.present()
                || matches!(
                    self.alignment,
                    CanvasTextAlign::Start | CanvasTextAlign::End
                ))
        {
            return Err(
                "Canvas text direction, baseline and start/end alignment require schema v30".into(),
            );
        }
        Ok(CanvasTextLayout {
            alignment: self.alignment,
            max_width: self.max_width,
            direction: self.direction.into_value(),
            baseline: self.baseline.into_value(),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerWire {
    id: String,
    content: Content,
    color: [f32; 4],
    #[serde(default)]
    transform: Transform,
    #[serde(default)]
    animations: Vec<Track>,
    #[serde(default)]
    start_frame: u64,
    end_frame: Option<u64>,
    #[serde(default)]
    gradient: Presence<Option<Gradient>>,
    #[serde(default)]
    mask: Presence<Option<Mask>>,
    #[serde(default)]
    effects: Presence<Vec<Effect>>,
    #[serde(default)]
    timeline: Presence<Option<TimelineChain>>,
    #[serde(default)]
    motion_path: Presence<Option<MotionPathAnimation>>,
    #[serde(default)]
    depth: Presence<Option<LayerDepth>>,
    #[serde(default)]
    text_motion: Presence<Option<TextMotion>>,
    #[serde(default)]
    text_layout: Presence<Option<CanvasTextLayoutWire>>,
    #[serde(default)]
    karaoke: Presence<Option<Karaoke>>,
    #[serde(default)]
    rig_attachment: Presence<Option<RigAttachment>>,
    #[serde(default)]
    rig_playback: Presence<Option<RigPlayback>>,
    #[serde(default)]
    backdrop: Presence<Option<BackdropGlass>>,
    #[serde(default)]
    geometry: Presence<Option<GeometryModifiers>>,
    #[serde(default)]
    sampling: Presence<Option<SamplingModifiers>>,
    #[serde(default)]
    audio_driver: Presence<Option<AudioEnvelopeDriver>>,
    #[serde(default)]
    clip_clock: Presence<Option<FrameRate>>,
}

impl LayerWire {
    fn into_layer(self, version: u32) -> Result<Layer, String> {
        // The old schemas reject the field even when its numeric value is zero.
        if version < 34
            && (self.transform.anchor.is_some()
                || matches!(&self.mask, Presence::Present(Some(mask)) if mask.transform.anchor.is_some()))
        {
            return Err("transform anchor requires schema v34".into());
        }
        // Frozen scene versions must not silently acquire the newer color interpolation contract.
        if version < 32
            && matches!(
                &self.gradient,
                Presence::Present(Some(Gradient::LinearSrgb { .. }))
            )
        {
            return Err("sRGB gradient interpolation requires schema v32".into());
        }
        // Historical sRGB gradients accepted strictly increasing stops only.
        if version < 33
            && matches!(&self.gradient,
            Presence::Present(Some(Gradient::LinearSrgb { stops, .. }))
                if stops.windows(2).any(|pair| pair[0].offset == pair[1].offset))
        {
            return Err("coincident sRGB gradient stops require schema v33".into());
        }
        // Presence, including null, is a new text contract unavailable to old scenes.
        if version < 29 && self.text_layout.present() {
            return Err("text_layout requires schema v29, including null".into());
        }
        // Frozen scenes cannot acquire a new raster contract through layers or masks.
        if version < 28
            && (matches!(self.content, Content::ImageRegion { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::ImageRegion { .. })))
        {
            return Err("image region content requires schema v28".into());
        }
        if version < 25 && self.clip_clock.present() {
            return Err("clip_clock requires schema v25, including null".into());
        }
        if version < 24
            && (matches!(self.content, Content::VideoClip { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::VideoClip { .. })))
        {
            return Err("video clip content requires schema v24".into());
        }
        // PBR is absent from all frozen scene versions, including masks and nested layers.
        if version < 35
            && (matches!(self.content, Content::Scene3dAsset(_))
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::Scene3dAsset(_))))
        {
            return Err("model assets require schema v35".into());
        }
        if version < 35
            && (native_content_uses_pbr(&self.content)
                || matches!(&self.mask, Presence::Present(Some(mask)) if native_content_uses_pbr(&mask.content)))
        {
            return Err("native 3D PBR requires schema v35".into());
        }
        // Inspect masks as well as ordinary content before accepting a legacy wire version.
        if version < 35
            && (native_content_uses_punctual_light(&self.content)
                || matches!(&self.mask, Presence::Present(Some(mask)) if native_content_uses_punctual_light(&mask.content)))
        {
            return Err("native 3D punctual lights require schema v35".into());
        }
        // Environment references are a Scene35 wire feature even inside masks and compositions.
        if version < 35
            && (native_content_uses_environment(&self.content)
                || matches!(&self.mask, Presence::Present(Some(mask)) if native_content_uses_environment(&mask.content)))
        {
            return Err("HDR environment requires schema v35".into());
        }
        // Old scene versions cannot acquire the new camera wire contract.
        if version < 35
            && (native_content_uses_lens(&self.content)
                || matches!(&self.mask, Presence::Present(Some(mask)) if native_content_uses_lens(&mask.content)))
        {
            return Err("native 3D depth of field requires schema v35".into());
        }
        if version < 23
            && (matches!(self.content, Content::Scene3dTextured { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::Scene3dTextured { .. })))
        {
            return Err("textured native 3D content requires schema v23".into());
        }
        if version < 22
            && (native_content_uses_skin(&self.content)
                || matches!(&self.mask, Presence::Present(Some(mask)) if native_content_uses_skin(&mask.content)))
        {
            return Err("native 3D skinned meshes require schema v22".into());
        }
        // Frozen Scene15–20 wire formats reject blend even in dormant native sources.
        if version < 21
            && (native_content_uses_blend(&self.content)
                || matches!(&self.mask, Presence::Present(Some(mask)) if native_content_uses_blend(&mask.content)))
        {
            return Err("native 3D blend materials require schema v21".into());
        }
        // Presence is versioned even when the driver is explicitly null.
        if version < 16 && self.audio_driver.present() {
            return Err("audio_driver requires schema v16, including null".into());
        }
        if version < 15
            && (matches!(self.content, Content::Scene3d { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::Scene3d { .. })))
        {
            return Err("native 3D content requires schema v15".into());
        }
        if version < 14
            && (matches!(self.content, Content::GlyphField { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::GlyphField { .. })))
        {
            return Err("glyph distance fields require schema v14".into());
        }
        if version < 13
            && (matches!(self.content, Content::BrushStroke { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::BrushStroke { .. })))
        {
            return Err("brush strokes require schema v13".into());
        }
        if version < 12
            && (self.sampling.present()
                || matches!(self.content, Content::IndexedImage { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::IndexedImage { .. }))
                || matches!(&self.effects, Presence::Present(effects) if effects.iter().any(Effect::requires_v12)))
        {
            return Err("sampling, indexed content and pixel effects require schema v12".into());
        }
        // New fields are gated by presence, even when their value is an explicit null.
        if version < 11 && self.geometry.present() {
            return Err("geometry modifiers require schema v11, including null".into());
        }
        if version < 9
            && (self.backdrop.present()
                || matches!(self.content, Content::LiquidField { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::LiquidField { .. }))
                || matches!(&self.effects, Presence::Present(effects) if effects.iter().any(Effect::requires_v9)))
        {
            return Err("backdrop, liquid fields and new effects require schema v9".into());
        }
        if version < 8 && (self.rig_attachment.present() || self.rig_playback.present()) {
            return Err("rig_attachment and rig_playback require schema v8, including null".into());
        }
        // Presence, including null, is a new contract rather than a legacy no-op.
        if version < 7 && (self.text_motion.present() || self.karaoke.present()) {
            return Err("text_motion and karaoke require schema v7, including null".into());
        }
        if version < 6 && self.depth.present() {
            return Err("depth requires schema v6, including null and default values".into());
        }
        if version < 5
            && (matches!(self.content, Content::Composition { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::Composition { .. })))
        {
            return Err("composition content requires schema v5; migrate explicitly".into());
        }
        if version < 4
            && (matches!(self.content, Content::Vector { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::Vector { .. })))
        {
            return Err("schema v1/v2/v3 reject vector content; migrate explicitly to v4".into());
        }
        if version < 3
            && (self.timeline.present()
                || self.motion_path.present()
                || matches!(self.content, Content::Particles { .. })
                || matches!(&self.mask, Presence::Present(Some(mask)) if matches!(mask.content, Content::Particles {..})))
        {
            return Err("schema v1/v2 reject local timelines, motion paths and particles; migrate explicitly to v3".into());
        }
        if version == 1
            && (self.gradient.present()
                || self.mask.present()
                || self.effects.present()
                || new_content(&self.content))
        {
            return Err("schema v1 rejects gradient/mask/effects keys and SVG/image content; migrate explicitly to v2".into());
        }
        Ok(Layer {
            id: self.id,
            content: self.content,
            color: self.color,
            transform: self.transform,
            animations: self.animations,
            start_frame: self.start_frame,
            end_frame: self.end_frame,
            gradient: self.gradient.into_value(),
            mask: self.mask.into_value(),
            effects: self.effects.into_value(),
            timeline: self.timeline.into_value(),
            motion_path: self.motion_path.into_value(),
            depth: self.depth.into_value(),
            text_motion: self.text_motion.into_value(),
            text_layout: self
                .text_layout
                .into_value()
                .map(|layout| layout.into_layout(version))
                .transpose()?,
            karaoke: self.karaoke.into_value(),
            rig_attachment: self.rig_attachment.into_value(),
            rig_playback: self.rig_playback.into_value(),
            backdrop: self.backdrop.into_value(),
            geometry: self.geometry.into_value(),
            sampling: self.sampling.into_value(),
            audio_driver: self.audio_driver.into_value(),
            clip_clock: self.clip_clock.into_value(),
        })
    }
}

impl<'de> Deserialize<'de> for Layer {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        LayerWire::deserialize(deserializer)?
            .into_layer(SCHEMA_VERSION)
            .map_err(serde::de::Error::custom)
    }
}

/// Deserialize the layer vocabulary published before Scene25 for frozen integrations.
pub fn deserialize_layer_v24<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Layer, D::Error> {
    // Keep both the accepted fields and explicit-null rejection at the old wire version.
    LayerWire::deserialize(deserializer)?
        .into_layer(24)
        .map_err(serde::de::Error::custom)
}

impl<'de> Deserialize<'de> for Scene {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = SceneWire::deserialize(deserializer)?;
        // A generic deserializer may already have rounded numeric tokens using legacy policy.
        if wire.schema_version == 20 {
            return Err(serde::de::Error::custom(
                "Scene20 requires parse_scene_bytes",
            ));
        }
        if matches!(wire.schema_version, 21..=35) {
            return Err(serde::de::Error::custom(
                "Scene21 through Scene35 require parse_scene_bytes",
            ));
        }
        wire.into_scene().map_err(serde::de::Error::custom)
    }
}

impl SceneWire {
    // Both parser policies share every versioned presence gate and conversion.
    fn into_scene(self) -> Result<Scene, String> {
        let wire = self;
        if !matches!(wire.schema_version, 1..=35) {
            return Err("only schema versions 1 through 35 are supported".into());
        }
        if wire.schema_version < 24
            && matches!(&wire.assets, Presence::Present(assets) if assets.iter().any(|asset| asset.kind == AssetKind::Clip))
        {
            return Err("clip assets require schema v24".into());
        }
        if wire.schema_version < 35
            && matches!(&wire.assets, Presence::Present(assets) if assets.iter().any(|asset| asset.kind == AssetKind::Hdr))
        {
            return Err("HDR assets require schema v35".into());
        }
        if wire.schema_version < 35
            && matches!(&wire.assets, Presence::Present(assets) if assets.iter().any(|asset| asset.kind == AssetKind::Glb))
        {
            return Err("model assets require schema v35".into());
        }
        if wire.schema_version < 19 && wire.font_scope.present() {
            return Err("font_scope requires schema v19, including null".into());
        }
        if wire.schema_version < 18 && wire.authoring_instances.present() {
            return Err("authoring_instances requires schema v18, including empty arrays".into());
        }
        if wire.schema_version < 17 && wire.authoring.present() {
            return Err("authoring requires schema v17, including null".into());
        }
        if wire.schema_version < 9 && wire.output.present() {
            return Err("output requires schema v9, including null".into());
        }
        if wire.schema_version < 8 && wire.rig.present() {
            return Err("rig requires schema v8, including null".into());
        }
        if wire.schema_version < 6 && wire.camera.present() {
            return Err("camera requires schema v6, including null".into());
        }
        if wire.schema_version < 5 && wire.compositions.present() {
            return Err("compositions requires schema v5, including empty arrays".into());
        }
        if wire.schema_version == 1 && wire.assets.present() {
            return Err("schema v1 rejects the assets key, including an empty array".into());
        }
        if wire.schema_version < 3 && wire.audio.present() {
            return Err(
                "schema v1/v2 reject the audio key, including null; migrate explicitly to v3"
                    .into(),
            );
        }
        reject_legacy_rig_anchors(&wire.rig, wire.schema_version)?;
        let layers = wire
            .layers
            .into_iter()
            .map(|layer| layer.into_layer(wire.schema_version))
            .collect::<Result<_, _>>()?;
        Ok(Scene {
            schema_version: wire.schema_version,
            name: wire.name,
            width: wire.width,
            height: wire.height,
            fps: wire.fps,
            duration_frames: wire.duration_frames,
            seed: wire.seed,
            background: wire.background,
            fonts: wire.fonts,
            font_scope: wire.font_scope.into_value(),
            assets: wire.assets.into_value(),
            audio: wire
                .audio
                .into_value()
                .map(|audio| audio.into_timeline(wire.schema_version))
                .transpose()?,
            layers,
            compositions: wire
                .compositions
                .into_value()
                .into_iter()
                .map(|definition| definition.into_composition(wire.schema_version))
                .collect::<Result<_, _>>()?,
            camera: wire.camera.into_value(),
            rig: wire.rig.into_value(),
            output: wire
                .output
                .into_value()
                .map(|output| output.into_output(wire.schema_version))
                .transpose()?,
            authoring: wire.authoring.into_value(),
            authoring_instances: wire.authoring_instances.into_value(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationError {
    pub path: String,
    pub message: String,
}

/// Resource budgets constrain bytes, pixels and work, never timeline seconds.
#[derive(Debug, Clone)]
pub struct ResourceLimits {
    pub max_rig_bones: usize,
    pub max_total_rig_bones: usize,
    pub max_rig_depth: usize,
    pub max_rig_poses: usize,
    pub max_rig_expressions: usize,
    pub max_rig_pose_overrides: usize,
    pub max_rig_expression_overrides: usize,
    pub max_rig_work: u64,
    pub vector: rve_core::vector::VectorLimits,
    pub max_total_vector_commands: usize,
    pub max_declared_boil_control_slots: u64,
    pub max_boil_control_visits: u64,
    pub max_pixels: u64,
    pub max_layers: usize,
    pub max_compositions: usize,
    pub max_composition_depth: usize,
    pub max_expanded_layers: usize,
    pub max_composition_pixels: u64,
    pub max_nested_surface_bytes: u64,
    pub max_fonts: usize,
    pub max_keyframes: usize,
    pub max_total_scene3d_vertices: u64,
    pub max_total_scene3d_triangles: u64,
    pub max_scene3d_source_bytes: u64,
    pub max_text_bytes: usize,
    pub max_scene_bytes: u64,
    pub max_font_bytes: u64,
    pub max_abs_coordinate: f64,
    pub max_assets: usize,
    pub max_asset_bytes: u64,
    pub max_total_asset_bytes: u64,
    /// Shared native clip visible YUV, packet and RGBA/conversion payload allowance.
    pub max_clip_frame_bytes: u64,
    /// Shared native AV1 reference-pixel allowance; other codec heaps are separate.
    pub max_clip_reference_bytes: u64,
    pub max_effects_per_layer: usize,
    pub max_total_effects: usize,
    pub max_filter_work: u64,
    pub max_liquid_work: u64,
    pub max_timeline_depth: usize,
    pub max_audio_assets: usize,
    pub max_audio_tracks: usize,
    pub max_active_audio_tracks: usize,
    pub max_audio_asset_bytes: u64,
    pub max_total_audio_asset_bytes: u64,
    pub max_audio_cues: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_rig_bones: 256,
            max_total_rig_bones: 4096,
            max_rig_depth: 64,
            max_rig_poses: 128,
            max_rig_expressions: 128,
            max_rig_pose_overrides: 65536,
            max_rig_expression_overrides: 65536,
            max_rig_work: 65536,
            vector: rve_core::vector::VectorLimits::default(),
            max_total_vector_commands: 131_072,
            max_declared_boil_control_slots: MAX_BOIL_CONTROL_VISITS,
            max_boil_control_visits: MAX_BOIL_CONTROL_VISITS,
            max_pixels: 16_777_216,
            max_layers: 4_096,
            max_compositions: 256,
            max_composition_depth: 16,
            max_expanded_layers: 4_096,
            max_composition_pixels: 268_435_456,
            max_nested_surface_bytes: 1_073_741_824,
            max_fonts: 64,
            max_keyframes: 1_000_000,
            max_total_scene3d_vertices: 131_072,
            max_total_scene3d_triangles: 65_536,
            max_scene3d_source_bytes: 16 * 1_048_576,
            max_text_bytes: 1_048_576,
            max_scene_bytes: 16 * 1_048_576,
            max_font_bytes: 32 * 1_048_576,
            max_abs_coordinate: 1_000_000_000.0,
            max_assets: 256,
            max_asset_bytes: 32 * 1_048_576,
            max_total_asset_bytes: 128 * 1_048_576,
            // Bound retained snapshots and overlapping conversion scratch across clip providers.
            max_clip_frame_bytes: 128 * 1_048_576,
            // Reference pictures outlive a decoded output and use a separate shared gate.
            max_clip_reference_bytes: 256 * 1_048_576,
            max_effects_per_layer: 8,
            max_total_effects: 64,
            // Limit total active filter cost across the exposure. Wall time depends on the effect.
            max_filter_work: 4_000_000_000,
            max_liquid_work: 268_435_456,
            max_timeline_depth: 16,
            max_audio_assets: 32,
            max_audio_tracks: 64,
            max_active_audio_tracks: 16,
            max_audio_asset_bytes: 4 * 1024 * 1024 * 1024,
            max_total_audio_asset_bytes: 16 * 1024 * 1024 * 1024,
            max_audio_cues: 100_000,
        }
    }
}

struct Validator<'a> {
    limits: &'a ResourceLimits,
    scene_version: u32,
    errors: Vec<ValidationError>,
    font_ids: BTreeSet<&'a str>,
    assets: BTreeMap<&'a str, AssetKind>,
    asset_declarations: &'a [Asset],
    keyframes: usize,
    text_bytes: usize,
    vector_commands: usize,
    text_bindings: usize,
    scene3d_vertices: u64,
    scene3d_triangles: u64,
    scene3d_source_bytes: u64,
    scene3d_owners: BTreeSet<usize>,
    texture3d_owners: BTreeSet<usize>,
}

/// Native geometry and model-local PNG declarations supplied by a captured-model host.
pub struct ResolvedScene3d {
    pub scene: Arc<scene3d::Scene3d>,
    pub textures: Option<(Arc<texture3d::TextureBindings3d>, Vec<Asset>)>,
    /// Full sampled clip length; required for an explicitly animated model.
    pub animation_frames: Option<u64>,
}

impl Validator<'_> {
    fn fail(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.errors.push(ValidationError {
            path: path.into(),
            message: message.into(),
        });
    }
    fn coordinate(&self, value: f64) -> bool {
        value.is_finite() && value.abs() <= self.limits.max_abs_coordinate
    }
    fn positive(&self, value: f64) -> bool {
        self.coordinate(value) && value > 0.0
    }

    fn native_source(&mut self, source: &Arc<scene3d::Scene3d>, path: &str, duration: u64) {
        if self.scene_version < 35
            && source
                .lights
                .iter()
                .any(|light| light.emitter.is_some() || !light.position_tracks.is_empty())
        {
            self.fail(path, "native 3D punctual lights require schema v35");
        }
        if let Some(id) = &source.environment_asset {
            if self.scene_version < 35 {
                self.fail(path, "HDR environment requires schema v35");
            }
            if self.assets.get(id.as_str()) != Some(&AssetKind::Hdr) {
                self.fail(
                    format!("{path}.environment_asset"),
                    "environment must reference a declared HDR asset",
                );
            }
        }
        // Typed in-memory scenes obey the same frozen-version rule as serialized scenes.
        if self.scene_version < 22
            && source
                .meshes
                .iter()
                .any(|mesh| matches!(mesh.source, scene3d::MeshSource3d::SkinnedIndexed { .. }))
        {
            self.fail(path, "native 3D skinned meshes require schema v22");
        }
        // The in-memory API obeys the same frozen-version rule as wire admission.
        if self.scene_version < 21
            && source
                .materials
                .iter()
                .any(|material| matches!(material.alpha, scene3d::AlphaMode3d::Blend {}))
        {
            self.fail(path, "native 3D blend materials require schema v21");
        }
        // Validate each declaration against its owner duration, even when it shares retained data.
        let admitted =
            match source.validate_source(duration, &scene3d::SourceLimits3d::default(), path) {
                Ok(admitted) => admitted,
                Err(error) => {
                    self.errors.push(error.into());
                    return;
                }
            };
        self.scene3d_vertices = self
            .scene3d_vertices
            .saturating_add(admitted.declared_vertices);
        self.scene3d_triangles = self
            .scene3d_triangles
            .saturating_add(admitted.declared_triangles);
        self.keyframes = self
            .keyframes
            .saturating_add(usize::try_from(admitted.animation_keys).unwrap_or(usize::MAX));
        if self.scene3d_owners.insert(Arc::as_ptr(source) as usize) {
            match scene3d_memory::source_owned_bytes(source, path) {
                Ok(bytes) => {
                    // Reserve the two Arc counters plus alignment slack; allocator bookkeeping is opaque.
                    let control = (2 * std::mem::size_of::<usize>()
                        + std::mem::align_of::<scene3d::Scene3d>())
                        as u64;
                    self.scene3d_source_bytes = self
                        .scene3d_source_bytes
                        .saturating_add(bytes)
                        .saturating_add(control);
                }
                Err(error) => self.errors.push(error.into()),
            }
        }
    }

    fn native_textures(
        &mut self,
        scene: &scene3d::Scene3d,
        textures: &Arc<texture3d::TextureBindings3d>,
        declarations: &[Asset],
        path: &str,
    ) {
        // Typed scenes obey the same version gate as decoded wire scenes.
        if self.scene_version < 35 && !textures.metallic_roughness.is_empty() {
            self.fail(path, "metallic-roughness textures require schema v35");
        }
        if self.scene_version < 35 && !textures.emissive.is_empty() {
            self.fail(path, "emissive textures require schema v35");
        }
        if self.scene_version < 35 && !textures.normal_maps.is_empty() {
            self.fail(path, "normal textures require schema v35");
        }
        if self.scene_version < 35 && textures.mesh_uvs.iter().any(|uv| !uv.tangents.is_empty()) {
            self.fail(path, "mesh tangents require schema v35");
        }
        match textures.validate(scene, declarations, self.limits.max_scene3d_source_bytes) {
            Ok(bytes) => {
                // Count shared texture-binding owners once, independently of draw occurrences.
                if self.texture3d_owners.insert(Arc::as_ptr(textures) as usize) {
                    let control = (2 * std::mem::size_of::<usize>()
                        + std::mem::align_of::<texture3d::TextureBindings3d>())
                        as u64;
                    self.scene3d_source_bytes = self
                        .scene3d_source_bytes
                        .saturating_add(bytes)
                        .saturating_add(control);
                }
            }
            Err(error) => self.fail(format!("{path}.textures"), error.to_string()),
        }
    }

    fn text_source(&mut self, text: &str, font: &str, size: f64, max_width: f64, path: &str) {
        // Glyph fields and ordinary text share admission, not raster or animated text semantics.
        self.text_bytes = self.text_bytes.saturating_add(text.len());
        if text.is_empty() {
            self.fail(format!("{path}.text"), "text must not be empty");
        }
        if !self.font_ids.contains(font) {
            self.fail(format!("{path}.font"), "unknown font ID");
        }
        if !self.positive(size) {
            self.fail(
                format!("{path}.size"),
                "font size must be positive, finite and within coordinate budget",
            );
        }
        if !self.positive(max_width) {
            self.fail(
                format!("{path}.max_width"),
                "text width must be positive, finite and within coordinate budget",
            );
        }
    }

    fn content(&mut self, content: &Content, path: &str, duration: u64) {
        match content {
            Content::Scene3dAsset(model) => {
                if self.scene_version < 35 {
                    self.fail(path, "model assets require schema v35");
                }
                if let Err(error) = model.validate_source(&scene3d::SourceLimits3d::default(), path)
                {
                    self.errors.push(error.into());
                }
                if self.assets.get(model.asset.as_str()) != Some(&AssetKind::Glb) {
                    self.fail(
                        format!("{path}.asset"),
                        "model must reference a declared GLB asset",
                    );
                }
            }
            Content::Scene3d { scene } => {
                self.native_source(scene, &format!("{path}.scene"), duration)
            }
            Content::Scene3dTextured { scene, textures } => {
                if self.scene_version < 23 {
                    self.fail(path, "textured native 3D content requires schema v23");
                }
                self.native_source(scene, &format!("{path}.scene"), duration);
                self.native_textures(scene, textures, self.asset_declarations, path);
            }
            Content::VideoClip {
                asset,
                width,
                height,
                source_fps,
                source_start_frame,
                source_frames,
            } => {
                if self.scene_version < 24 {
                    self.fail(path, "video clip content requires schema v24");
                }
                self.dimensions(*width, *height, path);
                if source_fps.validate().is_err() {
                    self.fail(
                        format!("{path}.source_fps"),
                        "source frame rate numerator and denominator must be positive",
                    );
                }
                if *source_frames == 0 {
                    self.fail(
                        format!("{path}.source_frames"),
                        "source frame count must be positive",
                    );
                }
                if source_start_frame.checked_add(*source_frames).is_none() {
                    self.fail(
                        format!("{path}.source_start_frame"),
                        "source frame range overflows u64",
                    );
                }
                match self.assets.get(asset.as_str()) {
                    None => self.fail(format!("{path}.asset"), "unknown asset ID"),
                    Some(actual) if *actual != AssetKind::Clip => self.fail(
                        format!("{path}.asset"),
                        "asset kind does not match content type",
                    ),
                    _ => {}
                }
            }
            Content::GlyphField { field } => {
                self.glyph_field(field, duration, &format!("{path}.field"))
            }
            Content::LiquidField { field } => {
                self.liquid(field, duration, &format!("{path}.field"))
            }
            Content::Composition { composition } => {
                if !valid_id(composition) {
                    self.fail(format!("{path}.composition"), "invalid composition ID");
                }
            }
            Content::BrushStroke { stroke } => {
                let geometry = stroke.path_geometry();
                self.keyframes = self.keyframes.saturating_add(geometry.keyframe_count());
                self.vector_commands = self
                    .vector_commands
                    .saturating_add(geometry.command_count());
                self.errors.extend(stroke.validation_errors(
                    self.limits,
                    &self.assets,
                    duration,
                    &format!("{path}.stroke"),
                ));
            }
            Content::Vector { shape } => {
                self.keyframes = self.keyframes.saturating_add(shape.keyframe_count());
                self.vector_commands = self.vector_commands.saturating_add(shape.command_count());
                self.errors.extend(shape.validation_errors(
                    self.limits,
                    &self.assets,
                    duration,
                    &format!("{path}.shape"),
                ));
            }
            Content::Particles { radius, .. } => {
                if !self.positive(*radius) {
                    self.fail(
                        format!("{path}.radius"),
                        "particle radius must be positive, finite and within coordinate budget",
                    );
                }
            }
            Content::Rect {
                width,
                height,
                radius,
            } => {
                self.dimensions(*width, *height, path);
                if !radius.is_finite() || *radius < 0.0 || *radius > width.min(*height) * 0.5 {
                    self.fail(
                        format!("{path}.radius"),
                        "corner radius must be finite and between zero and half the smaller side",
                    );
                }
            }
            Content::Circle { radius } => {
                if !self.positive(*radius) {
                    self.fail(
                        format!("{path}.radius"),
                        "circle radius must be positive, finite and within coordinate budget",
                    );
                }
            }
            Content::Text {
                text,
                font,
                size,
                max_width,
            } => self.text_source(text, font, *size, *max_width, path),
            Content::Svg {
                asset,
                width,
                height,
            }
            | Content::Image {
                asset,
                width,
                height,
            }
            | Content::ImageRegion {
                asset,
                width,
                height,
                ..
            }
            | Content::IndexedImage {
                asset,
                width,
                height,
                ..
            } => {
                self.dimensions(*width, *height, path);
                let expected = if matches!(content, Content::Svg { .. }) {
                    AssetKind::Svg
                } else {
                    AssetKind::Png
                };
                match self.assets.get(asset.as_str()) {
                    None => self.fail(format!("{path}.asset"), "unknown asset ID"),
                    Some(actual) if *actual != expected => self.fail(
                        format!("{path}.asset"),
                        "asset kind does not match content type",
                    ),
                    _ => {}
                }
                if let Content::ImageRegion { source_rect, .. } = content {
                    if self.scene_version < 28 {
                        self.fail(path, "image region content requires schema v28");
                    }
                    // The endpoint must remain finite and distinct even for very small source spans.
                    for axis in 0..2 {
                        let start = source_rect[axis];
                        let span = source_rect[axis + 2];
                        let end = start + span;
                        if !self.coordinate(start)
                            || !self.positive(span)
                            || !self.coordinate(end)
                            || end <= start
                        {
                            self.fail(format!("{path}.source_rect"),
                                "source rectangle coordinates and endpoints must be finite, within budget, and have representable positive spans");
                            break;
                        }
                    }
                }
                if let Content::IndexedImage { palette, .. } = content {
                    match palette {
                        IndexedPalette::Embedded { cycle: Some(cycle) } => {
                            // Actual embedded PLTE cardinality is checked against decoded immutable asset metadata.
                            self.errors.extend(
                                cycle.validation_errors(256, &format!("{path}.palette.cycle")),
                            );
                        }
                        IndexedPalette::Embedded { cycle: None } => {}
                        IndexedPalette::Override { palette } => {
                            self.errors.extend(
                                palette
                                    .validation_errors(false, &format!("{path}.palette.palette")),
                            );
                        }
                    }
                }
            }
        }
    }

    fn dimensions(&mut self, width: f64, height: f64, path: &str) {
        if !self.positive(width) {
            self.fail(
                format!("{path}.width"),
                "width must be positive, finite and within coordinate budget",
            );
        }
        if !self.positive(height) {
            self.fail(
                format!("{path}.height"),
                "height must be positive, finite and within coordinate budget",
            );
        }
    }

    fn motion(&mut self, transform: Transform, tracks: &[Track], duration: u64, path: &str) {
        for (property, value) in transform_fields(transform) {
            if !self.coordinate(value) {
                self.fail(
                    format!("{path}.transform.{property}"),
                    "transform scalar must be finite and within coordinate budget",
                );
            }
        }
        if let Some(anchor) = transform.anchor {
            if self.scene_version < 34 {
                self.fail(
                    format!("{path}.transform.anchor"),
                    "anchor requires schema v34",
                );
            }
            if !anchor.into_iter().all(|value| self.coordinate(value)) {
                self.fail(
                    format!("{path}.transform.anchor"),
                    "anchor must be finite and within coordinate budget",
                );
            }
        }
        if !(0.0..=1.0).contains(&transform.opacity) {
            self.fail(
                format!("{path}.transform.opacity"),
                "opacity must be in [0,1]",
            );
        }
        let mut properties = BTreeSet::new();
        for (index, track) in tracks.iter().enumerate() {
            let track_path = format!("{path}.animations[{index}]");
            if !properties.insert(track.property) {
                self.fail(
                    format!("{track_path}.property"),
                    "duplicate animation property",
                );
            }
            if track.keyframes.is_empty() {
                self.fail(
                    format!("{track_path}.keyframes"),
                    "track requires at least one keyframe",
                );
            }
            self.keyframes = self.keyframes.saturating_add(track.keyframes.len());
            let mut previous = None;
            for (key_index, key) in track.keyframes.iter().enumerate() {
                let key_path = format!("{track_path}.keyframes[{key_index}]");
                if previous.is_some_and(|frame| key.frame <= frame) {
                    self.fail(
                        format!("{key_path}.frame"),
                        "keyframe positions must be strictly increasing",
                    );
                }
                previous = Some(key.frame);
                if key.frame > duration {
                    self.fail(
                        format!("{key_path}.frame"),
                        "keyframe lies beyond project duration",
                    );
                }
                if !self.coordinate(key.value) {
                    self.fail(
                        format!("{key_path}.value"),
                        "keyframe value must be finite and within coordinate budget",
                    );
                }
                if track.property == Property::Opacity && !(0.0..=1.0).contains(&key.value) {
                    self.fail(
                        format!("{key_path}.value"),
                        "opacity keyframe value must be in [0,1]",
                    );
                }
                if let Err(error) = key.easing.validate() {
                    self.fail(format!("{key_path}.easing"), error);
                }
            }
        }
    }

    fn gradient(&mut self, gradient: &Gradient, path: &str, allow_hard_stops: bool) {
        let stops = match gradient {
            Gradient::Linear { start, end, stops } | Gradient::LinearSrgb { start, end, stops } => {
                if !start.iter().chain(end).all(|value| self.coordinate(*value)) || start == end {
                    self.fail(path, "linear gradient endpoints must be finite, within coordinate budget and distinct");
                }
                stops
            }
            Gradient::Radial {
                center,
                radius,
                stops,
            } => {
                if !center.iter().all(|value| self.coordinate(*value)) || !self.positive(*radius) {
                    self.fail(path, "radial gradient center must be finite and radius positive within coordinate budget");
                }
                stops
            }
        };
        if !(2..=16).contains(&stops.len()) {
            self.fail(format!("{path}.stops"), "gradient requires 2–16 stops");
        }
        let mut previous = None;
        for (index, stop) in stops.iter().enumerate() {
            let stop_path = format!("{path}.stops[{index}]");
            if !stop.offset.is_finite()
                || !(0.0..=1.0).contains(&stop.offset)
                || previous.is_some_and(|offset| {
                    if allow_hard_stops {
                        stop.offset < offset
                    } else {
                        stop.offset <= offset
                    }
                })
            {
                self.fail(
                    format!("{stop_path}.offset"),
                    if allow_hard_stops {
                        "stop offsets must be finite, nondecreasing and in [0,1]"
                    } else {
                        "stop offsets must be finite, strictly increasing and in [0,1]"
                    },
                );
            }
            previous = Some(stop.offset);
            if !valid_color(&stop.color) {
                self.fail(
                    format!("{stop_path}.color"),
                    "RGBA channels must be finite and in [0,1]",
                );
            }
        }
    }
}

// Scope order controls fallback; sets here only validate identity and membership.
fn validate_font_scope(
    check: &mut Validator<'_>,
    scope: Option<&[String]>,
    global: &BTreeSet<&str>,
    path: &str,
    version: u32,
) {
    let Some(scope) = scope else { return };
    if version < 19 {
        check.fail(path, "font scopes require schema v19");
    }
    if scope.len() > 64 {
        check.fail(path, "at most 64 font IDs are permitted");
        return;
    }
    let mut seen = BTreeSet::new();
    for (index, id) in scope.iter().enumerate() {
        if !valid_id(id) || !global.contains(id.as_str()) {
            check.fail(
                format!("{path}[{index}]"),
                "font ID must reference a declared font",
            );
        }
        if !seen.insert(id) {
            check.fail(format!("{path}[{index}]"), "duplicate font ID");
        }
    }
}

fn validate_scoped_layers(
    check: &mut Validator<'_>,
    layers: &[Layer],
    scope: &BTreeSet<&str>,
    path: &str,
) {
    for (index, layer) in layers.iter().enumerate() {
        for (content, suffix) in std::iter::once((&layer.content, "content")).chain(
            layer
                .mask
                .iter()
                .map(|mask| (&mask.content, "mask.content")),
        ) {
            let font = match content {
                Content::Text { font, .. } => Some(font.as_str()),
                Content::GlyphField { field } => Some(field.glyph.font.as_str()),
                _ => None,
            };
            if font.is_some_and(|font| !scope.contains(font)) {
                check.fail(
                    format!("{path}[{index}].{suffix}"),
                    "primary font is outside the effective font scope",
                );
            }
        }
    }
}

mod schema_migrate;
mod validate;
pub use schema_migrate::safe_relative_path;
pub use schema_migrate::{
    migrate_to_v2, migrate_to_v3, migrate_to_v4, migrate_to_v5, migrate_to_v6, migrate_to_v7,
    migrate_to_v8, migrate_to_v9, migrate_to_v10, migrate_to_v11, migrate_to_v12, migrate_to_v13,
    migrate_to_v14, migrate_to_v15, migrate_to_v16, migrate_to_v17, migrate_to_v18, migrate_to_v19,
    migrate_to_v20, migrate_to_v21, migrate_to_v22, migrate_to_v23, migrate_to_v24, migrate_to_v25,
    migrate_to_v26, migrate_to_v27, migrate_to_v28, migrate_to_v29, migrate_to_v30, migrate_to_v31,
    migrate_to_v32, migrate_to_v33, migrate_to_v34, migrate_to_v35, schema_json,
    schema_json_for_version,
};
use schema_migrate::{new_content, transform_fields, valid_color, valid_id};
pub use validate::gaussian_filter_work;

#[cfg(test)]
mod lib_tests;
