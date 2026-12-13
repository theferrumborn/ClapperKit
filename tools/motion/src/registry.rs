//! Editable composition registrations and deterministic variant planning.
//!
//! Registrations use the existing Motion variable/binding language. Plans do
//! not launch renders or capture media bytes; they identify the authoring and
//! generated scene snapshots so a later worker can check them before use.
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
const MAX_EXPANDED_BYTES: usize = 16 * 1024 * 1024;
const MAX_SCENE_BYTES: usize = 16 * 1024 * 1024;
const MAX_BATCH_BYTES: usize = 96 * 1024 * 1024;
const MAX_BATCH_ANALYSIS_BYTES: u64 = 96 * 1024 * 1024;
const MAX_ANALYSIS_FRAMES: u64 = 1_000_000;
const MAX_BATCH_KEYFRAMES: usize = 500_000;
const MAX_BATCH_LAYERS: usize = 100_000;
const MAX_COMPOSITIONS: usize = 128;
const MAX_PROPERTIES: usize = 256;
const MAX_VARIANTS: usize = 128;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub version: u32,
    pub compositions: Vec<Registration>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub id: String,
    pub source: MotionSource,
    #[serde(default)]
    pub properties: Vec<Property>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_source_hash: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MotionSource {
    File { path: String },
    Inline { document: Value },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyKind {
    String,
    Color,
    Number,
    Boolean,
    Enum,
    Font,
    Image,
}

impl PropertyKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Color => "color",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Enum => "enum",
            Self::Font => "font",
            Self::Image => "image",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Property {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: PropertyKind,
    pub default: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BatchRequest {
    pub composition_id: String,
    pub variant_id: String,
    #[serde(default)]
    pub props: Map<String, Value>,
    pub scene_file: String,
    pub video_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_source_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_expanded_hash: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BatchRequests {
    pub version: u32,
    pub jobs: Vec<BatchRequest>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Metadata {
    pub width: u64,
    pub height: u64,
    pub fps_numerator: u64,
    pub fps_denominator: u64,
    pub duration_frames: u64,
    pub requires_long_render_authorization: bool,
}

pub struct Compiled {
    pub scene: Value,
    pub summary: super::Summary,
    pub metadata: Metadata,
    pub props: Map<String, Value>,
    pub source_blake3: String,
    pub expanded_source_blake3: String,
    pub scene_blake3: String,
    pub source_root: PathBuf,
    pub relative_source_root: String,
    pub analysis_inputs: Vec<AnalysisInput>,
    work_bytes: usize,
    scene_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalysisInput {
    pub path: String,
    pub bytes: u64,
    pub blake3: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlannedJob {
    pub composition_id: String,
    pub variant_id: String,
    pub props: Map<String, Value>,
    pub source_root: String,
    pub scene_file: String,
    pub video_file: String,
    pub source_blake3: String,
    pub expanded_source_blake3: String,
    pub scene_blake3: String,
    pub metadata: Metadata,
    pub summary: super::Summary,
    pub analysis_inputs: Vec<AnalysisInput>,
    /// Counts include reusable composition definitions, unlike the root-only summary layer count.
    pub compiled_layer_count: usize,
    pub compiled_keyframe_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchPlan {
    pub version: u32,
    pub registry_blake3: String,
    pub jobs: Vec<PlannedJob>,
    pub external_media_captured: bool,
}

// Encoded scenes correspond by index to the plan and retain its exact scene hashes.
pub struct PreparedBatch {
    pub plan: BatchPlan,
    pub scenes: Vec<Vec<u8>>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

// Bound serialization before allocation, including caller-constructed JSON values.
fn encode_bounded(value: &impl Serialize, limit: usize, pretty: bool) -> Result<Vec<u8>, String> {
    struct Limited {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for Limited {
        fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
            if chunk.len() > self.limit.saturating_sub(self.bytes.len()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "JSON exceeds byte limit",
                ));
            }
            self.bytes.extend_from_slice(chunk);
            Ok(chunk.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Limited {
        bytes: Vec::new(),
        limit,
    };
    if pretty {
        serde_json::to_writer_pretty(&mut sink, value)
    } else {
        serde_json::to_writer(&mut sink, value)
    }
    .map_err(|error| format!("bounded JSON encoding: {error}"))?;
    Ok(sink.bytes)
}

fn plain_relative(path: &str) -> bool {
    rve_scene::safe_relative_path(path)
        && path.trim() == path
        && !path
            .chars()
            .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
}

// Count the emitted document itself, including nested definitions and mask tracks.
fn scene_work(scene: &Value) -> Result<(usize, usize), String> {
    let mut layers = scene
        .get("layers")
        .and_then(Value::as_array)
        .ok_or("compiled scene has no layers")?
        .len();
    if let Some(definitions) = scene.get("compositions").and_then(Value::as_array) {
        for definition in definitions {
            layers = layers
                .checked_add(
                    definition
                        .get("layers")
                        .and_then(Value::as_array)
                        .ok_or("compiled composition has no layers")?
                        .len(),
                )
                .ok_or("compiled layer count overflow")?;
        }
    }
    let mut keys = 0usize;
    let mut pending = vec![scene];
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(items) => pending.extend(items),
            Value::Object(object) => {
                if let Some(frames) = object.get("keyframes").and_then(Value::as_array) {
                    keys = keys
                        .checked_add(frames.len())
                        .ok_or("compiled keyframe count overflow")?;
                }
                pending.extend(object.values());
            }
            _ => {}
        }
    }
    Ok((layers, keys))
}

fn output_name(name: &str, extension: &str) -> Result<(), String> {
    let mut parts = Path::new(name).components();
    if !plain_relative(name)
        || !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        )
        || name.contains('\\')
        || !name.to_ascii_lowercase().ends_with(extension)
    {
        return Err(format!(
            "output `{name}` must be a plain {extension} filename"
        ));
    }
    Ok(())
}

// Compare through the admitted file handle without allocating another scene-sized buffer.
fn verify_existing_scene(root: &Path, name: &str, expected: &[u8]) -> Result<(), String> {
    let path = root.join(name);
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| format!("scene destination metadata: {error}"))?;
    if !metadata.file_type().is_file() || metadata.len() != expected.len() as u64 {
        return Err(format!(
            "existing scene differs from prepared scene: {}",
            path.display()
        ));
    }
    let mut file = rve_graphics::open_project_asset(root, Path::new(name))
        .map_err(|error| format!("open existing scene: {error}"))?;
    let opened = file
        .metadata()
        .map_err(|error| format!("opened scene metadata: {error}"))?;
    if !opened.is_file() || opened.len() != expected.len() as u64 {
        return Err(format!(
            "existing scene differs from prepared scene: {}",
            path.display()
        ));
    }
    let mut offset = 0;
    let mut buffer = [0_u8; 8192];
    while offset < expected.len() {
        let count = (expected.len() - offset).min(buffer.len());
        file.read_exact(&mut buffer[..count])
            .map_err(|error| format!("read existing scene: {error}"))?;
        if buffer[..count] != expected[offset..offset + count] {
            return Err(format!(
                "existing scene differs from prepared scene: {}",
                path.display()
            ));
        }
        offset += count;
    }
    // A concurrently growing file must not be accepted as an exact match.
    if file
        .read(&mut buffer[..1])
        .map_err(|error| format!("read existing scene: {error}"))?
        != 0
    {
        return Err(format!(
            "existing scene differs from prepared scene: {}",
            path.display()
        ));
    }
    Ok(())
}

fn validate_property_value(spec: &Property, value: &Value) -> Result<(), String> {
    let valid = match spec.kind {
        PropertyKind::String | PropertyKind::Color => value.is_string(),
        PropertyKind::Number => value.as_f64().is_some_and(|number| {
            number.is_finite()
                && spec.min.is_none_or(|min| number >= min)
                && spec.max.is_none_or(|max| number <= max)
        }),
        PropertyKind::Boolean => value.is_boolean(),
        PropertyKind::Enum => value
            .as_str()
            .is_some_and(|value| spec.options.iter().any(|option| option == value)),
        PropertyKind::Font | PropertyKind::Image => value.is_string() || value.is_object(),
    };
    if !valid {
        return Err(format!(
            "property `{}` does not satisfy its type or range",
            spec.id
        ));
    }
    encode_bounded(value, spec.max_bytes.unwrap_or(64 * 1024), false)
        .map_err(|error| format!("property `{}`: {error}", spec.id))?;
    Ok(())
}

impl Registry {
    /// Parse a bounded manifest and validate its structural contract.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err("registry exceeds 1 MiB".into());
        }
        let registry: Self =
            serde_json::from_slice(bytes).map_err(|error| format!("registry JSON: {error}"))?;
        registry.validate()?;
        Ok(registry)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("unsupported composition registry version".into());
        }
        if self.compositions.is_empty() || self.compositions.len() > MAX_COMPOSITIONS {
            return Err("registry needs 1–128 compositions".into());
        }
        let mut ids = BTreeSet::new();
        for registration in &self.compositions {
            if !valid_id(&registration.id) || !ids.insert(&registration.id) {
                return Err(format!(
                    "invalid or duplicate composition id `{}`",
                    registration.id
                ));
            }
            if registration
                .expected_source_hash
                .as_deref()
                .is_some_and(|hash| !valid_hash(hash))
            {
                return Err("expected source hash must be lowercase BLAKE3 hex".into());
            }
            match &registration.source {
                MotionSource::File { path } if !plain_relative(path) => {
                    return Err(format!("source path `{path}` must be project-relative"));
                }
                MotionSource::Inline { document }
                    if !document.is_object()
                        || encode_bounded(document, MAX_DOCUMENT_BYTES, false).is_err() =>
                {
                    return Err("inline Motion source must be a bounded object".into());
                }
                _ => {}
            }
            if registration.properties.len() > MAX_PROPERTIES {
                return Err("too many composition properties".into());
            }
            let mut properties = BTreeSet::new();
            for spec in &registration.properties {
                if !valid_id(&spec.id) || !properties.insert(&spec.id) {
                    return Err(format!("invalid or duplicate property id `{}`", spec.id));
                }
                if spec.min.is_some_and(|v| !v.is_finite())
                    || spec.max.is_some_and(|v| !v.is_finite())
                    || matches!((spec.min, spec.max), (Some(a), Some(b)) if a > b)
                    || (spec.kind != PropertyKind::Number
                        && (spec.min.is_some() || spec.max.is_some()))
                {
                    return Err(format!("property `{}` has invalid numeric bounds", spec.id));
                }
                if spec.max_bytes.is_some_and(|v| v == 0 || v > 64 * 1024) {
                    return Err(format!("property `{}` has invalid byte limit", spec.id));
                }
                if spec.kind == PropertyKind::Enum {
                    let unique: BTreeSet<_> = spec.options.iter().collect();
                    if unique.len() != spec.options.len()
                        || unique.is_empty()
                        || unique.len() > 256
                        || spec.options.iter().any(|v| v.is_empty() || v.len() > 1024)
                    {
                        return Err(format!("property `{}` has invalid enum options", spec.id));
                    }
                } else if !spec.options.is_empty() {
                    return Err(format!("property `{}` is not an enum", spec.id));
                }
                validate_property_value(spec, &spec.default)?;
            }
        }
        Ok(())
    }

    pub fn list(&self) -> Value {
        json!({"version": self.version, "compositions": self.compositions.iter().map(|r| json!({"id":r.id,"properties":r.properties,"source":r.source})).collect::<Vec<_>>()})
    }

    fn registration(&self, id: &str) -> Result<&Registration, String> {
        self.compositions
            .iter()
            .find(|item| item.id == id)
            .ok_or_else(|| format!("unknown composition `{id}`"))
    }

    /// Compile one variant with the existing Motion variable and component pipeline.
    pub fn compile(
        &self,
        root: &Path,
        id: &str,
        overrides: &Map<String, Value>,
        expected_source: Option<&str>,
        expected_expanded: Option<&str>,
    ) -> Result<Compiled, String> {
        self.validate()?;
        let mut analysis = super::analysis_budget::AnalysisBudget::new(
            super::analysis_budget::DEFAULT_ANALYSIS_BYTES,
            MAX_ANALYSIS_FRAMES,
        );
        self.compile_validated(
            root,
            id,
            overrides,
            expected_source,
            expected_expanded,
            &mut analysis,
        )
    }

    fn compile_validated(
        &self,
        root: &Path,
        id: &str,
        overrides: &Map<String, Value>,
        expected_source: Option<&str>,
        expected_expanded: Option<&str>,
        analysis: &mut super::analysis_budget::AnalysisBudget,
    ) -> Result<Compiled, String> {
        let registration = self.registration(id)?;
        let root = root
            .canonicalize()
            .map_err(|error| format!("registry root: {error}"))?;
        let (source, relative_root) = match &registration.source {
            MotionSource::Inline { document } => (
                encode_bounded(document, MAX_DOCUMENT_BYTES, false)?,
                PathBuf::new(),
            ),
            MotionSource::File { path } => {
                let bytes = rve_graphics::read_project_asset(
                    &root,
                    Path::new(path),
                    MAX_DOCUMENT_BYTES as u64,
                )
                .map_err(|error| format!("Motion source `{path}`: {error}"))?;
                (
                    bytes,
                    Path::new(path)
                        .parent()
                        .unwrap_or(Path::new(""))
                        .to_path_buf(),
                )
            }
        };
        let source_hash = rve_project::import_source::hash_bytes(&source);
        for expected in [
            registration.expected_source_hash.as_deref(),
            expected_source,
        ]
        .into_iter()
        .flatten()
        {
            if !valid_hash(expected) || expected != source_hash {
                return Err(format!("composition `{id}` source hash does not match"));
            }
        }
        let source_root = root
            .join(&relative_root)
            .canonicalize()
            .map_err(|error| format!("Motion source root: {error}"))?;
        if !source_root.starts_with(&root) {
            return Err("Motion source root escapes the registry root".into());
        }
        let mut document: Value = serde_json::from_slice(&source)
            .map_err(|error| format!("Motion source JSON: {error}"))?;
        let declarations = document
            .get("variables")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut props = Map::new();
        for spec in &registration.properties {
            let matching: Vec<_> = declarations
                .iter()
                .filter(|decl| decl.get("id").and_then(Value::as_str) == Some(spec.id.as_str()))
                .collect();
            if matching.len() != 1
                || matching[0].get("type").and_then(Value::as_str) != Some(spec.kind.as_str())
            {
                return Err(format!(
                    "property `{}` must name exactly one Motion variable of the same type",
                    spec.id
                ));
            }
            let value = overrides.get(&spec.id).unwrap_or(&spec.default);
            validate_property_value(spec, value)?;
            props.insert(spec.id.clone(), value.clone());
        }
        if let Some(key) = overrides.keys().find(|key| !props.contains_key(*key)) {
            return Err(format!("undeclared property `{key}`"));
        }
        // Select imports before expansion so the expanded hash includes the chosen definitions.
        let mut selected_imports = Vec::new();
        if let Some(files) = document.get_mut("component_files") {
            let files = files
                .as_array_mut()
                .ok_or("component_files must be an array")?;
            for entry in files {
                if let Value::Object(selector) = entry {
                    if selector.len() != 1 {
                        return Err("component import selector must contain only property".into());
                    }
                    let name = selector
                        .get("property")
                        .and_then(Value::as_str)
                        .ok_or("component import selector needs a property")?;
                    let spec = registration
                        .properties
                        .iter()
                        .find(|spec| spec.id == name)
                        .ok_or_else(|| {
                            format!("component import references undeclared property `{name}`")
                        })?;
                    if !matches!(spec.kind, PropertyKind::String | PropertyKind::Enum) {
                        return Err(format!(
                            "component import property `{name}` must be string or enum"
                        ));
                    }
                    let path = props
                        .get(name)
                        .and_then(Value::as_str)
                        .ok_or("component import property must be a string")?;
                    if !plain_relative(path) {
                        return Err(format!(
                            "component import path `{path}` must be project-relative"
                        ));
                    }
                    selected_imports.push(path.to_owned());
                    *entry = Value::String(path.to_owned());
                }
            }
        }
        // Retain the exact expanded definitions used for this compilation in its identity.
        let (expanded, import_evidence) =
            super::component_files::load_with_evidence(document, &source_root)?;
        let expanded_bytes = encode_bounded(&expanded, MAX_EXPANDED_BYTES, false)
            .map_err(|error| format!("expanded Motion source: {error}"))?;
        // Preserve legacy hashes; parameterized imports additionally pin every parsed file's bytes and path.
        let expanded_hash = if selected_imports.is_empty() {
            rve_project::import_source::hash_bytes(&expanded_bytes)
        } else {
            let identity = (&expanded, &selected_imports, &import_evidence);
            let bytes = encode_bounded(&identity, MAX_EXPANDED_BYTES, false)
                .map_err(|error| format!("expanded Motion identity: {error}"))?;
            rve_project::import_source::hash_bytes(&bytes)
        };
        if expected_expanded.is_some_and(|hash| !valid_hash(hash) || hash != expanded_hash) {
            return Err(format!(
                "composition `{id}` expanded source hash does not match"
            ));
        }
        // A batch shares captured WAVs while reporting each job's own inputs.
        analysis.clear_usage();
        let (scene, summary) = super::compile_cli_value_with_analysis(
            expanded,
            &source_root,
            &source_root,
            &props,
            analysis,
        )?;
        let mut analysis_inputs = Vec::new();
        for input in analysis.used_inputs() {
            if input.root != source_root {
                return Err("analysis input root differs from the Motion source root".into());
            }
            analysis_inputs.push(AnalysisInput {
                path: input.relative,
                bytes: input.bytes,
                blake3: input.blake3,
            });
        }
        // The hash names the exact pretty-printed bytes written by the CLI.
        let scene_bytes = encode_bounded(&scene, MAX_SCENE_BYTES, true)
            .map_err(|error| format!("scene serialization: {error}"))?;
        let fps = scene.get("fps").ok_or("compiled scene has no frame rate")?;
        let numerator = fps
            .get("numerator")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or("invalid compiled fps numerator")?;
        let denominator = fps
            .get("denominator")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or("invalid compiled fps denominator")?;
        let duration = scene
            .get("duration_frames")
            .and_then(Value::as_u64)
            .ok_or("invalid compiled duration")?;
        let metadata = Metadata {
            width: scene
                .get("width")
                .and_then(Value::as_u64)
                .ok_or("invalid compiled width")?,
            height: scene
                .get("height")
                .and_then(Value::as_u64)
                .ok_or("invalid compiled height")?,
            fps_numerator: numerator,
            fps_denominator: denominator,
            duration_frames: duration,
            // Planning longer projects is allowed; rendering them needs separate authorization.
            requires_long_render_authorization: u128::from(duration) * u128::from(denominator)
                > 300 * u128::from(numerator),
        };
        let relative_source_root = if relative_root.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            relative_root
                .to_str()
                .ok_or("source root is not UTF-8")?
                .to_owned()
        };
        let work_bytes = source
            .len()
            .checked_add(expanded_bytes.len())
            .and_then(|n| n.checked_add(scene_bytes.len()))
            .ok_or("compilation byte count overflow")?;
        Ok(Compiled {
            scene,
            summary,
            metadata,
            props,
            source_blake3: source_hash,
            expanded_source_blake3: expanded_hash,
            scene_blake3: rve_project::import_source::hash_bytes(&scene_bytes),
            source_root,
            relative_source_root,
            analysis_inputs,
            work_bytes,
            scene_bytes,
        })
    }

    /// Resolve variants and reserve distinct destination identities without writing files.
    pub fn plan(
        &self,
        root: &Path,
        registry_bytes: &[u8],
        requests: &BatchRequests,
    ) -> Result<BatchPlan, String> {
        Ok(self
            .plan_internal(root, registry_bytes, requests, false, false)?
            .plan)
    }

    /// Prepare the exact hashed scene bytes without writing any output files.
    pub fn prepare_batch(
        &self,
        root: &Path,
        registry_bytes: &[u8],
        requests: &BatchRequests,
    ) -> Result<PreparedBatch, String> {
        self.plan_internal(root, registry_bytes, requests, true, false)
    }

    /// Prepare a batch for resumption, admitting only existing scenes with identical bytes.
    pub fn prepare_batch_resume(
        &self,
        root: &Path,
        registry_bytes: &[u8],
        requests: &BatchRequests,
    ) -> Result<PreparedBatch, String> {
        self.plan_internal(root, registry_bytes, requests, true, true)
    }

    fn plan_internal(
        &self,
        root: &Path,
        registry_bytes: &[u8],
        requests: &BatchRequests,
        retain_scenes: bool,
        resume: bool,
    ) -> Result<PreparedBatch, String> {
        self.validate()?;
        let captured = Self::parse(registry_bytes)?;
        if encode_bounded(&captured, MAX_DOCUMENT_BYTES, false)?
            != encode_bounded(self, MAX_DOCUMENT_BYTES, false)?
        {
            return Err("registry bytes do not match the parsed registry".into());
        }
        if requests.version != 1 || requests.jobs.is_empty() || requests.jobs.len() > MAX_VARIANTS {
            return Err("batch needs version 1 and 1–128 jobs".into());
        }
        let mut destinations = BTreeSet::new();
        let mut variants = BTreeSet::new();
        let mut work = 0usize;
        let mut keys = 0usize;
        let mut layers = 0usize;
        // A single budget pins analysis bytes and amortizes repeated windows for all variants.
        let mut analysis = super::analysis_budget::AnalysisBudget::new(
            MAX_BATCH_ANALYSIS_BYTES,
            MAX_ANALYSIS_FRAMES,
        );
        let mut jobs = Vec::with_capacity(requests.jobs.len());
        let mut retained_bytes = 0usize;
        let mut scenes = Vec::new();
        if retain_scenes {
            scenes
                .try_reserve_exact(requests.jobs.len())
                .map_err(|_| "batch scene allocation failed")?;
        }
        for request in &requests.jobs {
            if !valid_id(&request.variant_id)
                || !variants.insert((&request.composition_id, &request.variant_id))
            {
                return Err("invalid or duplicate variant id".into());
            }
            output_name(&request.scene_file, ".json")?;
            output_name(&request.video_file, ".mp4")?;
            // Registry validation happens once above, not once per variant.
            let compiled = self.compile_validated(
                root,
                &request.composition_id,
                &request.props,
                request.expected_source_hash.as_deref(),
                request.expected_expanded_hash.as_deref(),
                &mut analysis,
            )?;
            for name in [&request.scene_file, &request.video_file] {
                // Case-folding is conservative across the supported desktop filesystems.
                let destination = compiled.source_root.join(name);
                if !destinations.insert(destination.to_string_lossy().to_lowercase()) {
                    return Err(format!("batch output collision at `{name}`"));
                }
                match std::fs::symlink_metadata(&destination) {
                    Ok(_) if resume && name == &request.scene_file => {
                        verify_existing_scene(&compiled.source_root, name, &compiled.scene_bytes)?;
                    }
                    Ok(_) => {
                        return Err(format!(
                            "batch output already exists: {}",
                            destination.display()
                        ));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(format!("batch output metadata: {error}")),
                }
            }
            let (job_layers, job_keys) = scene_work(&compiled.scene)?;
            work = work
                .checked_add(compiled.work_bytes)
                .ok_or("batch work budget overflow")?;
            keys = keys
                .checked_add(job_keys)
                .ok_or("batch keyframe count overflow")?;
            layers = layers
                .checked_add(job_layers)
                .ok_or("batch layer count overflow")?;
            if work > MAX_BATCH_BYTES || keys > MAX_BATCH_KEYFRAMES || layers > MAX_BATCH_LAYERS {
                return Err("batch compilation exceeds aggregate resource limits".into());
            }
            if retain_scenes {
                // Count allocated capacity, not just JSON length, when retaining multiple scenes.
                retained_bytes = retained_bytes
                    .checked_add(compiled.scene_bytes.capacity())
                    .ok_or("batch scene memory overflow")?;
                if retained_bytes > MAX_BATCH_BYTES {
                    return Err("batch scene memory exceeds aggregate resource limit".into());
                }
                scenes.push(compiled.scene_bytes);
            }
            jobs.push(PlannedJob {
                composition_id: request.composition_id.clone(),
                variant_id: request.variant_id.clone(),
                props: compiled.props,
                source_root: compiled.relative_source_root,
                scene_file: request.scene_file.clone(),
                video_file: request.video_file.clone(),
                source_blake3: compiled.source_blake3,
                expanded_source_blake3: compiled.expanded_source_blake3,
                scene_blake3: compiled.scene_blake3,
                metadata: compiled.metadata,
                summary: compiled.summary,
                analysis_inputs: compiled.analysis_inputs,
                compiled_layer_count: job_layers,
                compiled_keyframe_count: job_keys,
            });
        }
        Ok(PreparedBatch {
            plan: BatchPlan {
                version: 1,
                registry_blake3: rve_project::import_source::hash_bytes(registry_bytes),
                jobs,
                external_media_captured: false,
            },
            scenes,
        })
    }
}
