// Transport-neutral typed operations: paths are relative to one explicitly granted engine root.
use rve_scene::{Effect, Layer, Scene, Track};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    InvalidScene,
    UnsafePath,
    Conflict,
    NotFound,
    Capacity,
    Busy,
    Io,
    Render,
    Cancelled,
    Interrupted,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[error("{code:?}: {message}")]
#[serde(deny_unknown_fields)]
pub struct AgentError {
    pub code: ErrorCode,
    pub message: String,
    pub path: Option<String>,
}

impl AgentError {
    pub(crate) fn new(code: ErrorCode, message: impl ToString) -> Self {
        // Persisted errors remain bounded even when an upstream parser reports a huge input string.
        let text = message.to_string();
        let message: String = text.chars().take(2048).collect();
        Self {
            code,
            message,
            path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub id: String,
    pub name: String,
    pub description: String,
    pub palette: [[f32; 4]; 3],
    pub capabilities: Vec<String>,
}

impl From<rve_project::Style> for Style {
    fn from(value: rve_project::Style) -> Self {
        Self {
            id: value.id,
            name: value.name,
            description: value.description,
            palette: value.palette,
            capabilities: value.capabilities,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogueVersion {
    V2,
}

impl Serialize for CatalogueVersion {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(2)
    }
}

impl<'de> Deserialize<'de> for CatalogueVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct VersionVisitor;
        impl serde::de::Visitor<'_> for VersionVisitor {
            type Value = CatalogueVersion;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("numeric catalogue_version 2")
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
                match value {
                    2 => Ok(CatalogueVersion::V2),
                    _ => Err(E::custom("supported catalogue_version is 2")),
                }
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
                match value {
                    2 => Ok(CatalogueVersion::V2),
                    _ => Err(E::custom("supported catalogue_version is 2")),
                }
            }

            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
                // JSON Schema integer/const2 includes 2.0; strings and other values stay invalid.
                if value == 2.0 {
                    Ok(CatalogueVersion::V2)
                } else {
                    Err(E::custom("supported catalogue_version is 2"))
                }
            }
        }
        deserializer.deserialize_any(VersionVisitor)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListStyles {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_catalogue_version"
    )]
    pub catalogue_version: Option<CatalogueVersion>,
}

fn deserialize_catalogue_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<CatalogueVersion>, D::Error> {
    // Missing selects the legacy array; a present value must be numeric version2.
    CatalogueVersion::deserialize(deserializer).map(Some)
}

impl JsonSchema for ListStyles {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ListStyles".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        // This fixed request contract intentionally excludes nullable Option serialization.
        schemars::Schema::try_from(serde_json::json!({
            "type":"object", "additionalProperties":false,
            "properties":{"catalogue_version":{"type":"integer","const":2}}
        }))
        .expect("fixed catalogue selection schema is an object")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ListStylesResult {
    Legacy(Vec<Style>),
    CatalogueV2(rve_project::style::catalogue::StyleCatalogue),
}

impl From<std::io::Error> for AgentError {
    fn from(error: std::io::Error) -> Self {
        let code = match error.kind() {
            std::io::ErrorKind::NotFound => ErrorCode::NotFound,
            std::io::ErrorKind::AlreadyExists => ErrorCode::Conflict,
            _ => ErrorCode::Io,
        };
        Self::new(code, error)
    }
}

impl From<serde_json::Error> for AgentError {
    fn from(error: serde_json::Error) -> Self {
        Self::new(ErrorCode::InvalidScene, error)
    }
}

impl From<rve_project::ProjectError> for AgentError {
    fn from(error: rve_project::ProjectError) -> Self {
        match error {
            rve_project::ProjectError::Io(error) => error.into(),
            rve_project::ProjectError::Cancelled => Self::new(ErrorCode::Cancelled, error),
            error => Self::new(ErrorCode::InvalidScene, error),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectRequest {
    pub scene: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectProject {
    pub scene: PathBuf,
    // Explicit opt-in keeps older inspect requests and metadata responses unchanged.
    #[serde(default)]
    pub include_document: bool,
    /// Optional bounded root-audio analysis; omitted requests preserve legacy responses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_analysis: Option<AudioAnalysisRequest>,
    /// Retrieve a verified stored recipe source by its storage hash; this does not imply scene ownership.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nonnull_optional"
    )]
    #[schemars(with = "String", length(equal = 64))]
    pub recipe_storage_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioAnalysisRequest {
    /// Maximum analyzed sample frames, from 1 through 100 million.
    #[schemars(range(min = 1, max = 100000000))]
    pub max_samples: u64,
    /// Power-of-two FFT window and hop, from 16 through 65536.
    #[schemars(range(min = 16, max = 65536))]
    pub fft_size: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateProject {
    pub directory: PathBuf,
    pub style: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddScene {
    pub scene: PathBuf,
    #[schemars(schema_with = "readable_scene_schema")]
    pub document: Scene,
}

/// Accept either a complete scene document or a bounded typed recipe, never both.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("oneOf" = serde_json::json!([
    {"required":["document"],"properties":{"persist_source":{"const":false},"managed":{"const":false}}},
    {"required":["recipe"]}
])))]
pub struct AddSceneView {
    pub scene: PathBuf,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nonnull_optional"
    )]
    #[schemars(schema_with = "readable_scene_schema")]
    pub document: Option<Scene>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nonnull_optional"
    )]
    #[schemars(with = "RecipeBuild")]
    pub recipe: Option<RecipeBuild>,
    /// Persist a typed recipe source before publishing the new scene.
    #[serde(default, skip_serializing_if = "is_false")]
    pub persist_source: bool,
    /// Create Scene17 with a verified whole-scene ownership receipt and persist its source.
    #[serde(default, skip_serializing_if = "is_false")]
    pub managed: bool,
}

fn nonnull_optional<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    // Omission selects None; an explicit null must not masquerade as an absent branch.
    T::deserialize(deserializer).map(Some)
}

// The compiler and adapter share the same frozen typed input contract.
pub use rve_project::style::RecipeBuild;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RecipeProvenance {
    Compiler1 {
        receipt: rve_project::style::RecipeReceipt,
        timing_source_hash: Option<String>,
        diagnostics: Vec<rve_project::style::RecipeDiagnostic>,
    },
    Boil {
        receipt: rve_project::style::BoilReceipt,
        diagnostics: Vec<rve_project::style::RecipeDiagnostic>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AddedScene {
    #[serde(flatten)]
    pub project: ProjectInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeProvenance>,
    /// Hash of stored exact source bytes, distinct from compiler receipt hashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateScene {
    pub scene: PathBuf,
    pub expected_hash: String,
    #[schemars(schema_with = "readable_scene_schema")]
    pub document: Scene,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddLayer {
    pub scene: PathBuf,
    pub expected_hash: String,
    /// Omitted means root; a definition ID selects that visual composition's local layer list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<String>,
    #[schemars(schema_with = "frozen_agent_layer_schema")]
    #[serde(deserialize_with = "rve_scene::deserialize_layer_v24")]
    pub layer: Layer,
}

/// The CLI's `rve edit` request version 1, committed in place under the hash guard.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditScene {
    pub scene: PathBuf,
    pub expected_hash: String,
    /// 1–128 ordered objects tagged by `type` (for example `set_scoped_layer_transform`,
    /// `add_scoped_track`, `set_scoped_layer_window`, `add_asset`); see docs/SCENE_EDIT.md.
    // ponytail: untyped here; the project crate's exact decoder is the single contract.
    pub operations: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddAnimation {
    pub scene: PathBuf,
    pub expected_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<String>,
    pub layer_id: String,
    pub animation: Track,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyEffect {
    pub scene: PathBuf,
    pub expected_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<String>,
    pub layer_id: String,
    pub effect: Effect,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyStyle {
    pub scene: PathBuf,
    pub expected_hash: String,
    pub style: String,
}

/// Existing palette requests and explicitly versioned managed authoring share one tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ApplyStyleView {
    Legacy(ApplyStyle),
    Managed(Box<ManagedStyleRequest>),
    Instances(Box<ManagedInstanceRequest>),
}

impl JsonSchema for ApplyStyleView {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ApplyStyleView".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        // Root properties enumerate both forms; strict branches enforce their exclusive fields.
        let legacy = generator.subschema_for::<ApplyStyle>();
        let managed = generator.subschema_for::<ManagedStyleRequest>();
        let action = generator.subschema_for::<ManagedStyleAction>();
        let instances = generator.subschema_for::<ManagedInstanceRequest>();
        let instance_action = generator.subschema_for::<ManagedInstanceAction>();
        schemars::Schema::try_from(serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["scene", "expected_hash"],
            "properties": {
                "scene": {"type": "string"},
                "expected_hash": {"type": "string"},
                "style": {"type": "string"},
                "authoring_version": {"type": "integer", "minimum": 1, "maximum": 2},
                "authoring": {"oneOf": [action, instance_action]}
            },
            "oneOf": [legacy, managed, instances]
        }))
        .expect("managed style root schema is a valid object")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagedStyleRequest {
    pub scene: PathBuf,
    pub expected_hash: String,
    /// Managed authoring request contract version.
    #[schemars(range(min = 1, max = 1))]
    pub authoring_version: u32,
    pub authoring: ManagedStyleAction,
}

/// Compose replaces the complete generated scene; unrelated manual changes cause conflict.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManagedStyleAction {
    Attach { storage_hash: String },
    Compose { recipe: Box<RecipeBuild> },
    Detach,
}

/// Version two manages isolated instances without replacing unrelated host content.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagedInstanceRequest {
    pub scene: PathBuf,
    pub expected_hash: String,
    #[schemars(range(min = 2, max = 2))]
    pub authoring_version: u32,
    pub authoring: ManagedInstanceAction,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManagedInstanceAction {
    AttachInstance {
        recipe: Box<RecipeBuild>,
    },
    ComposeInstance {
        instance_id: String,
        recipe: Box<RecipeBuild>,
    },
    DetachInstance {
        instance_id: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RenderBackend {
    #[default]
    Cpu,
    Gpu,
}

impl From<RenderBackend> for rve_render::Backend {
    fn from(value: RenderBackend) -> Self {
        match value {
            RenderBackend::Cpu => Self::Cpu,
            RenderBackend::Gpu => Self::Gpu,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RenderSettings {
    pub speed: u8,
    pub quantizer: usize,
    pub threads: usize,
    pub fragment_frames: usize,
    /// False bypasses frame-cache lookup and storage for every rendered frame.
    #[serde(
        default = "default_frame_cache",
        skip_serializing_if = "frame_cache_enabled"
    )]
    #[schemars(extend("default" = true))]
    pub frame_cache: bool,
    /// Overlap frame production with encoding using a bounded queue.
    #[serde(default, skip_serializing_if = "is_false")]
    #[schemars(extend("default" = false))]
    pub pipeline: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_frame_cache() -> bool {
    true
}

fn frame_cache_enabled(value: &bool) -> bool {
    *value
}

impl Default for RenderSettings {
    fn default() -> Self {
        let value = rve_media::ExportOptions::default();
        Self {
            speed: value.speed,
            quantizer: value.quantizer,
            threads: value.threads,
            fragment_frames: value.fragment_frames,
            frame_cache: true,
            pipeline: false,
        }
    }
}

impl From<&RenderSettings> for rve_media::ExportOptions {
    fn from(value: &RenderSettings) -> Self {
        Self {
            speed: value.speed,
            quantizer: value.quantizer,
            threads: value.threads,
            fragment_frames: value.fragment_frames,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewFrame {
    pub scene: PathBuf,
    pub frame: u64,
    pub output: PathBuf,
    #[serde(default)]
    pub backend: RenderBackend,
    #[serde(default)]
    pub cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderVideo {
    pub scene: PathBuf,
    pub output: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_output: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_manifest: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_job_id: Option<String>,
    #[serde(default)]
    pub backend: RenderBackend,
    #[serde(default)]
    pub options: RenderSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobRequest {
    pub job_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectInfo {
    pub scene: PathBuf,
    pub content_hash: String,
    pub schema_version: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub total_frames: u64,
    pub layers: usize,
    pub fonts: usize,
    pub assets: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleFormat {
    Srt,
    Vtt,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportSubtitles {
    pub scene: PathBuf,
    pub format: SubtitleFormat,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubtitleExport {
    pub content_hash: String,
    pub cues: usize,
    /// The complete SRT or WebVTT document.
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageProject {
    pub scene: PathBuf,
    /// New archive path under the engine root; an existing file is never replaced.
    pub output: PathBuf,
    #[schemars(range(min = 1))]
    pub max_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackagedProject {
    pub output: PathBuf,
    pub bytes: u64,
    pub content_hash: String,
    /// Always `RVEDECL1`: scene plus declared font, visual and audio inputs.
    pub format: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneVersionInfo {
    /// Lexical order is creation order.
    pub id: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneVersionList {
    pub versions: Vec<SceneVersionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreSceneVersion {
    pub scene: PathBuf,
    pub expected_hash: String,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectInspection {
    #[serde(flatten)]
    pub project: ProjectInfo,
    // Only validated scene data is exposed; renderer input bytes stay inside the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "readable_scene_schema")]
    pub document: Option<Scene>,
    /// The bounded analysis is only present when explicitly requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_analysis: Option<crate::audio_analysis::AudioAnalysis>,
    /// Verified source selected by the caller, without asserting a relationship to this scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_source: Option<RecipeSourceInspection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RecipeSourceInspection {
    pub storage_hash: String,
    pub source: rve_project::style::RecipeSourceEnvelope,
}

fn frozen_agent_layer_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // Keep the advertised `add_layer` vocabulary strictly pinned to `deserialize_layer_v24`.
    let schema = generator.subschema_for::<Layer>();
    let frozen_layer = rve_scene::schema_json_for_version(24)
        .expect("published Scene24 schema is valid JSON")
        .get("$defs")
        .and_then(|defs| defs.get("Layer"))
        .cloned()
        .expect("published Scene24 schema defines Layer");
    let previous = generator
        .definitions_mut()
        .insert("Layer".to_string(), frozen_layer);
    assert!(previous.is_some(), "agent layer schema could not be frozen");
    schema
}

fn readable_scene_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // Each frozen contract keeps its own definitions so versions cannot borrow newer content types.
    let mut alternatives = Vec::with_capacity(crate::MAX_AGENT_SCENE_VERSION as usize);
    // Independent published-schema tests guard every branch, including the current generated version.
    for version in 1..=crate::MAX_AGENT_SCENE_VERSION {
        let name = format!("ReadableSceneV{version}");
        let prefix = format!(
            "#{}/{name}",
            generator
                .settings()
                .definitions_path
                .trim_start_matches('#')
                .trim_end_matches('/')
        );
        let mut schema = rve_scene::schema_json_for_version(version)
            .expect("supported scene schemas are valid JSON");
        // Embedded resources must resolve rewritten refs against the advertised tool schema.
        let object = schema
            .as_object_mut()
            .expect("published scene schemas are objects");
        object.remove("$id");
        object.remove("$schema");
        rebase_schema_refs(&mut schema, &prefix);
        generator.definitions_mut().insert(name, schema);
        alternatives.push(serde_json::json!({"$ref": prefix}));
    }
    schemars::Schema::try_from(serde_json::json!({"oneOf": alternatives}))
        .expect("inspection schema is an object")
}

fn rebase_schema_refs(value: &mut serde_json::Value, prefix: &str) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(serde_json::Value::String(reference)) = object.get_mut("$ref")
                && let Some(local) = reference.strip_prefix('#')
            {
                *reference = format!("{prefix}{local}");
            }
            for child in object.values_mut() {
                rebase_schema_refs(child, prefix);
            }
        }
        serde_json::Value::Array(array) => {
            for child in array {
                rebase_schema_refs(child, prefix);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ValidationReport {
    pub valid: bool,
    pub project: ProjectInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewResult {
    pub output: PathBuf,
    pub frame: u64,
    pub width: u32,
    pub height: u32,
    pub content_hash: String,
    pub frame_hash: String,
    pub cache_hit: bool,
    pub backend: String,
    pub gpu_adapter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<std::collections::BTreeMap<String, u64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Completed,
    Cancelled,
    Failed,
    Interrupted,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobProgress {
    pub frames_encoded: u64,
    pub total_frames: u64,
    #[serde(default)]
    pub frames_requested: u64,
    #[serde(default)]
    pub cache_hits: u64,
    #[serde(default)]
    pub cache_misses: u64,
    #[serde(default)]
    pub rendered_output_frames: u64,
    #[serde(default)]
    pub temporal_samples_rendered: u64,
    #[serde(default)]
    pub gpu_readbacks: u64,
    #[serde(default)]
    pub max_temporal_buffer_bytes: u64,
    #[serde(default)]
    pub max_prepared_metadata_bytes: u64,
    #[serde(default)]
    pub renderer_peak_admitted_gpu_bytes: u64,
}

impl From<rve_media::ExportProgress> for JobProgress {
    fn from(value: rve_media::ExportProgress) -> Self {
        Self {
            frames_encoded: value.frames_encoded,
            total_frames: value.total_frames,
            frames_requested: value.source.frames_requested,
            cache_hits: value.source.cache_hits,
            cache_misses: value.source.cache_misses,
            rendered_output_frames: value.source.rendered_output_frames,
            temporal_samples_rendered: value.source.temporal_samples_rendered,
            gpu_readbacks: value.source.gpu_readbacks,
            max_temporal_buffer_bytes: value.source.max_temporal_buffer_bytes,
            max_prepared_metadata_bytes: value.source.max_prepared_metadata_bytes,
            renderer_peak_admitted_gpu_bytes: value.source.renderer_peak_admitted_gpu_bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobStats {
    pub frames_submitted: u64,
    pub frames_encoded: u64,
    pub bytes_written: u64,
    pub elapsed_seconds: f64,
    pub fragments_written: u64,
    pub max_fragment_payload_bytes: usize,
    pub max_buffered_fragment_samples: usize,
    pub max_in_flight_frames: u64,
    #[serde(default)]
    pub frames_requested: u64,
    #[serde(default)]
    pub cache_hits: u64,
    #[serde(default)]
    pub cache_misses: u64,
    #[serde(default)]
    pub rendered_output_frames: u64,
    #[serde(default)]
    pub temporal_samples_rendered: u64,
    #[serde(default)]
    pub gpu_readbacks: u64,
    #[serde(default)]
    pub max_temporal_buffer_bytes: u64,
    #[serde(default)]
    pub max_prepared_metadata_bytes: u64,
    #[serde(default)]
    pub renderer_peak_admitted_gpu_bytes: u64,
    pub render_seconds: f64,
    pub pixel_conversion_seconds: f64,
    pub encoder_seconds: f64,
    pub mux_seconds: f64,
}

impl From<rve_media::ExportStats> for JobStats {
    fn from(v: rve_media::ExportStats) -> Self {
        Self {
            frames_submitted: v.frames_submitted,
            frames_encoded: v.frames_encoded,
            bytes_written: v.bytes_written,
            elapsed_seconds: v.elapsed_seconds,
            fragments_written: v.fragments_written,
            max_fragment_payload_bytes: v.max_fragment_payload_bytes,
            max_buffered_fragment_samples: v.max_buffered_fragment_samples,
            max_in_flight_frames: v.max_in_flight_frames,
            frames_requested: v.source.frames_requested,
            cache_hits: v.source.cache_hits,
            cache_misses: v.source.cache_misses,
            rendered_output_frames: v.source.rendered_output_frames,
            temporal_samples_rendered: v.source.temporal_samples_rendered,
            gpu_readbacks: v.source.gpu_readbacks,
            max_temporal_buffer_bytes: v.source.max_temporal_buffer_bytes,
            max_prepared_metadata_bytes: v.source.max_prepared_metadata_bytes,
            renderer_peak_admitted_gpu_bytes: v.source.renderer_peak_admitted_gpu_bytes,
            render_seconds: v.render_seconds,
            pixel_conversion_seconds: v.pixel_conversion_seconds,
            encoder_seconds: v.encoder_seconds,
            mux_seconds: v.mux_seconds,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobStatus {
    pub job_id: String,
    pub state: JobState,
    pub scene: PathBuf,
    pub output: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_output: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_manifest: Option<PathBuf>,
    pub content_hash: String,
    pub backend: RenderBackend,
    #[serde(default)]
    pub options: RenderSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<ExportCheckpoint>,
    pub progress: JobProgress,
    pub stats: Option<JobStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_stats: Option<JobAudioStats>,
    pub error: Option<AgentError>,
    pub cancellation_requested: bool,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportCheckpoint {
    pub version: u32,
    pub engine_build_identity: String,
    pub source_identity: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub duration_frames: u64,
    pub frames_encoded: u64,
    pub frames_requested: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobAudioStats {
    pub sample_frames: u64,
    pub channels: u16,
    pub sample_rate: u32,
    pub clipped_samples: u64,
    pub data_bytes: u64,
}

impl From<rve_audio::WavStats> for JobAudioStats {
    fn from(value: rve_audio::WavStats) -> Self {
        Self {
            sample_frames: value.sample_frames,
            channels: value.channels,
            sample_rate: value.sample_rate,
            clipped_samples: value.clipped_samples,
            data_bytes: value.data_bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct AgentLimits {
    pub max_active_jobs: usize,
    pub max_snapshot_bytes: u64,
    pub max_records: usize,
    pub max_registry_bytes: u64,
    pub preview_cache_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryUsage {
    pub active_jobs: usize,
    pub queued_jobs: usize,
    pub snapshot_bytes: u64,
    pub retained_records: usize,
    pub reserved_record_bytes: u64,
}

impl Default for AgentLimits {
    fn default() -> Self {
        Self {
            max_active_jobs: 2,
            max_snapshot_bytes: 256 * 1024 * 1024,
            max_records: 256,
            max_registry_bytes: 16 * 1024 * 1024,
            preview_cache_bytes: 128 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectMiracle {
    /// Root-relative current-schema scene path.
    pub scene: PathBuf,
    #[serde(default)]
    pub frame: u64,
    #[serde(default = "miracle_max_layers")]
    #[schemars(range(min = 1))]
    pub max_layers: usize,
}

fn miracle_max_layers() -> usize {
    64
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecomposeMiracle {
    /// Root-relative current-schema scene path.
    pub scene: PathBuf,
    pub frame: u64,
    /// Root-relative output directory; it must not already exist.
    pub output: PathBuf,
    #[serde(default)]
    pub backend: RenderBackend,
    #[serde(default = "miracle_max_layers")]
    #[schemars(range(min = 1, max = 256))]
    pub max_layers: usize,
    #[serde(default = "miracle_max_pixels")]
    #[schemars(range(min = 1))]
    pub max_pixels: u64,
    #[serde(default = "miracle_alpha_threshold")]
    #[schemars(range(min = 1, max = 255))]
    pub alpha_threshold: u8,
}

fn miracle_max_pixels() -> u64 {
    33_554_432
}

fn miracle_alpha_threshold() -> u8 {
    8
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyMiracleEdit {
    /// Root-relative current-schema scene path.
    pub scene: PathBuf,
    /// The exact project content hash observed by inspect_project/inspect_miracle.
    pub expected_hash: String,
    /// Local edits applied to exact authored layer paths.
    pub plan: rve_miracle::MiracleEditPlan,
    /// Root-relative sibling scene output; must not already exist.
    pub output: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleInspection {
    pub manifest: rve_miracle::MiracleManifest,
    pub occurrence_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleBundleSummary {
    pub output: PathBuf,
    pub manifest: PathBuf,
    pub composite: PathBuf,
    pub depth: PathBuf,
    pub layers: Vec<PathBuf>,
    pub frame: u64,
    pub width: u32,
    pub height: u32,
    pub layer_count: usize,
    pub active_layer_count: usize,
    pub captured_layers: usize,
    pub near: f64,
    pub far: f64,
    pub backend: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleEditResult {
    pub output: PathBuf,
    pub schema_version: u32,
    pub source_content_hash: String,
    pub content_hash: String,
    pub changed: bool,
    pub operations: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompileMotion {
    /// Compact motion composition document (format_version 1).
    #[schemars(schema_with = "readable_motion_schema")]
    pub composition: serde_json::Value,
    /// Root-relative Scene24 output path.
    pub output: std::path::PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompileStoryboard {
    /// Deterministic storyboard IR (title/statement/end/duel shots).
    #[schemars(schema_with = "readable_storyboard_schema")]
    pub storyboard: serde_json::Value,
    /// Root-relative Scene18 output path.
    pub output: std::path::PathBuf,
    /// Output width; defaults to 1920.
    pub width: Option<u32>,
    /// Output height; defaults to 1080.
    pub height: Option<u32>,
    /// Output fps; defaults to 60.
    pub fps: Option<u32>,
    /// Root-relative font path; defaults to assets/NotoSans-Regular.ttf.
    pub font: Option<String>,
    /// Font family; defaults to Noto Sans.
    pub family: Option<String>,
}

fn readable_storyboard_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "description": "Deterministic storyboard IR; see docs/COMPOSE.md",
        "additionalProperties": true
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StoryboardCompilation {
    pub scene: std::path::PathBuf,
    pub duration_frames: u32,
    pub shots: usize,
    pub layer_count: usize,
    pub schema_version: u32,
    pub diagnostics: Vec<String>,
}

fn readable_motion_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "description": "Compact motion composition; see docs/MOTION.md",
        "additionalProperties": true
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MotionCompilation {
    pub scene: std::path::PathBuf,
    pub duration_frames: u32,
    pub scene_count: usize,
    pub layer_count: usize,
    pub keyframe_count: usize,
    pub diagnostics: Vec<String>,
}
