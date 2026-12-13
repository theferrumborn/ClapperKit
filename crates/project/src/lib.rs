//! Project-root storage and verified content-addressed previews shared by clients.

use rve_render::{
    Backend, Frame, PreparedFrame, Renderer, RendererInputs, kernels::TrustedKernelRegistry,
};
use rve_scene::{Content, ResourceLimits, Scene};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use thiserror::Error;

mod animated_clip;
#[cfg(feature = "gif-decode")]
mod animated_gif;
mod animated_sources;
pub use animated_sources::{AnimatedMediaInfo, animated_media_info};
pub mod audio_cues;
mod audio_inputs;
pub mod camera_probe;
pub mod canvas_edit;
pub mod canvas_scene;
mod captured_io;
pub use captured_io::write_bounded_pretty_scene;
#[cfg(feature = "clip-decode")]
mod clip_decode;
mod copied_media;
pub mod ecproj;
pub mod ecproj_audio;
pub mod ecproj_media;
pub mod ecproj_text;
pub mod font_cleanup;
mod lottie_clip;
mod lottie_path;
mod native_models;
pub mod png_sequence;
// Generated typed JSON must use the version-aware exact scene parser.
mod generated_scene;
pub mod hyperframes;
mod hyperframes_css;
pub mod hyperframes_gsap;
pub mod hyperframes_import;
pub mod hyperframes_video;
pub mod image_box;
mod image_import;
pub mod import_source;
mod video_import;
pub use video_import::CapturedVideoMetadata;
pub mod karaoke_cues;
pub mod layer_stagger;
pub mod managed_migration;
pub mod native_camera_orbit;
pub mod perspective_grid;
pub mod project_package;
pub mod recanvas;
pub mod rig_cues;
pub mod rig_instance_cues;
pub mod rig_instance_transitions;
pub mod scene_edit;
pub mod subtitle_cues;
pub mod subtitle_review;
pub mod svg_editable;
mod svg_editable_clip;
pub mod svg_layer_edit;
pub mod text_box;
pub mod versions;
pub use copied_media::{CopiedMediaKind, CopiedMediaMetadata, PreparedMediaImport};
mod visual_state;
pub use audio_inputs::{
    AudioInputs, EnvelopeCache, EnvelopeCacheStats, EnvelopeLimits, EnvelopeSnapshot,
};
#[cfg(test)]
mod audio_tests;
#[cfg(test)]
mod camera_tests;
#[cfg(test)]
mod composition_tests;
#[cfg(test)]
mod effects_tests;
#[cfg(test)]
mod mask_namespace_tests;
#[cfg(test)]
mod rig_tests;
#[cfg(test)]
mod scene17_cache_tests;
pub mod scene_writer;
pub mod staging;
pub mod style;
#[cfg(test)]
mod subtree_parity_tests;
#[cfg(test)]
mod temporal_tests;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod vector_tests;

const CACHE_VERSION: &str = "rve-rational-exposure-v10-2026-10-30";
static TEMP_ID: AtomicU64 = AtomicU64::new(0);
const FONT: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");
const FONT_LICENSE: &str = include_str!("../../../assets/fonts/OFL.txt");

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("operation cancelled")]
    Cancelled,
    #[error("{0}")]
    Invalid(String),
    #[cfg(feature = "clip-decode")]
    #[error("clip asset {0} exceeds the shared AV1 reference memory budget")]
    ClipReferenceMemoryBudget(String),
    #[error("filesystem: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub id: String,
    pub name: String,
    pub description: String,
    pub palette: [[f32; 4]; 3],
    pub capabilities: Vec<String>,
}

pub fn styles() -> Result<Vec<Style>, ProjectError> {
    Ok(serde_json::from_str(include_str!(
        "../../../presets/styles.json"
    ))?)
}

// Provider identities describe content; the captured Arc also seals the actual implementation.
#[derive(Clone, Default)]
struct CapturedProviders {
    audio: Option<Arc<dyn rve_render::AudioEnvelopeProvider>>,
    clips: std::collections::BTreeMap<String, Arc<dyn rve_render::ClipFrameProvider>>,
    models: std::collections::BTreeMap<String, Arc<dyn rve_render::NativeModelProvider>>,
}

impl std::fmt::Debug for CapturedProviders {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CapturedProviders")
            .field("has_audio", &self.audio.is_some())
            .field("clip_count", &self.clips.len())
            .field("model_count", &self.models.len())
            .finish()
    }
}

impl CapturedProviders {
    fn capture(inputs: &RendererInputs) -> Self {
        Self {
            audio: inputs.audio_envelope.clone(),
            clips: inputs.clip_providers.clone(),
            models: inputs.model_providers.clone(),
        }
    }

    fn matches(&self, inputs: &RendererInputs) -> bool {
        let audio_matches = match (&self.audio, &inputs.audio_envelope) {
            (None, None) => true,
            (Some(captured), Some(current)) => Arc::ptr_eq(captured, current),
            _ => false,
        };
        audio_matches
            && self.clips.len() == inputs.clip_providers.len()
            && self.clips.iter().all(|(id, captured)| {
                inputs
                    .clip_providers
                    .get(id)
                    .is_some_and(|current| Arc::ptr_eq(captured, current))
            })
            && self.models.len() == inputs.model_providers.len()
            && self.models.iter().all(|(id, captured)| {
                inputs
                    .model_providers
                    .get(id)
                    .is_some_and(|current| Arc::ptr_eq(captured, current))
            })
    }
}

#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub scene_path: PathBuf,
    pub scene: Scene,
    pub asset_hashes: Vec<(String, String)>,
    pub media_asset_hashes: Vec<(String, String)>,
    pub render_inputs: RendererInputs,
    pub audio_inputs: AudioInputs,
    pub audio_asset_hashes: Vec<(String, String)>,
    pub content_hash: String,
    // A mutable public digest list cannot itself certify the original audio capture.
    captured_audio_asset_hashes: Vec<(String, String)>,
    deferred_audio_envelope: Option<Arc<audio_inputs::DeferredEnvelope>>,
    // Prepared cache keys must refer to the captured bytes, not another renderer's same-named IDs.
    input_fingerprint: blake3::Hash,
    // Binding identity is stable when a captured provider fills or evicts its cache.
    binding_fingerprint: blake3::Hash,
    captured_providers: CapturedProviders,
    model_context: Arc<native_models::SharedModels>,
    captured_animated_media: animated_sources::CapturedMedia,
    // Freeze declarations separately because clients can edit `scene` in place.
    captured_input_declarations: Vec<u8>,
    // Future snapshots must preserve the policy used at original admission.
    captured_limits: ResourceLimits,
    // A legal source may normalize to more bytes than its short on-disk JSON.
    captured_scene_byte_ceiling: u64,
    // Captured project variants share one set of native clip allocation pools.
    #[cfg(feature = "clip-decode")]
    native_clip_context: clip_decode::NativeClipContext,
    // A transient document has no project directory and cannot publish filesystem outputs.
    in_memory: bool,
}

fn input_declarations(scene: &Scene) -> Result<Vec<u8>, ProjectError> {
    input_declarations_with_fonts(scene, &scene.fonts)
}

fn input_declarations_with_fonts(
    scene: &Scene,
    fonts: &[rve_scene::FontAsset],
) -> Result<Vec<u8>, ProjectError> {
    // Cue annotations affect scene evaluation but not captured audio bytes or the mix.
    // Audio-envelope snapshots still depend on mix parameters and the timeline clock.
    let audio_mix = scene.audio.as_ref().map(|audio| {
        (
            audio.sample_rate,
            audio.channels,
            &audio.assets,
            &audio.tracks,
        )
    });
    Ok(serde_json::to_vec(&(
        fonts,
        &scene.assets,
        audio_mix,
        scene.fps,
        scene.duration_frames,
        scene.audio_envelope_spec(),
    ))?)
}

impl Project {
    /// Capture an asset-free scene entirely in memory for a read-only editor preview.
    ///
    /// This does not open a project directory, read files, or create a cache. The empty
    /// paths are sentinels, not locations to open; callers must disable file operations.
    pub fn in_memory(scene: Scene) -> Result<Self, ProjectError> {
        if !scene.fonts.is_empty() || !scene.assets.is_empty() || scene.audio.is_some() {
            return Err(ProjectError::Invalid(
                "memory-only scenes cannot declare files or audio".into(),
            ));
        }
        scene.validate().map_err(|errors| {
            ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
        })?;
        // Bound the serialized scene before retaining its captured declarations.
        captured_io::write_bounded_scene(
            &scene,
            ResourceLimits::default().max_scene_bytes,
            std::io::sink(),
        )?;
        let render_inputs = RendererInputs::default();
        let input_fingerprint = render_inputs.fingerprint();
        let binding_fingerprint = render_inputs.binding_fingerprint();
        let captured_providers = CapturedProviders::capture(&render_inputs);
        let captured_input_declarations = input_declarations(&scene)?;
        let project = Self {
            root: PathBuf::new(),
            scene_path: PathBuf::new(),
            scene: scene.clone(),
            asset_hashes: Vec::new(),
            media_asset_hashes: Vec::new(),
            render_inputs,
            audio_inputs: AudioInputs::default(),
            audio_asset_hashes: Vec::new(),
            content_hash: String::new(),
            captured_audio_asset_hashes: Vec::new(),
            deferred_audio_envelope: None,
            input_fingerprint,
            binding_fingerprint,
            captured_providers,
            model_context: native_models::context(&ResourceLimits::default()),
            captured_input_declarations,
            captured_animated_media: Default::default(),
            captured_limits: ResourceLimits::default(),
            captured_scene_byte_ceiling: ResourceLimits::default().max_scene_bytes,
            #[cfg(feature = "clip-decode")]
            native_clip_context: clip_decode::NativeClipContext::new(&ResourceLimits::default()),
            in_memory: true,
        };
        // Reuse the normal identity contract without touching a filesystem path.
        project.snapshot_with_scene(scene)
    }

    pub fn is_in_memory(&self) -> bool {
        self.in_memory
    }

    pub fn open(path: &Path) -> Result<Self, ProjectError> {
        Self::open_with_kernels(path, TrustedKernelRegistry::builtin())
    }

    /// Capture an edited scene with the exact immutable inputs already held by this project.
    ///
    /// `max_scene_bytes` bounds the original source file. Compact snapshots use
    /// the greater of that limit and the original normalized scene size, so a
    /// short source that expands on serialization can still be snapshotted
    /// without permitting growth beyond its original normalized size. Reading
    /// any saved file remains subject to the original raw file byte limit.
    pub fn snapshot_with_scene(&self, scene: Scene) -> Result<Self, ProjectError> {
        scene
            .validate_with_limits(&self.captured_limits)
            .map_err(|errors| {
                ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
            })?;
        // Hash the compact scene in its original order while bounding bytes before allocation.
        let mut hasher = blake3::Hasher::new();
        hasher.update(CACHE_VERSION.as_bytes());
        captured_io::write_bounded_scene(&scene, self.captured_scene_byte_ceiling, &mut hasher)?;
        animated_sources::validate_ranges(&scene, &self.captured_animated_media)?;
        if input_declarations(&scene)? != self.captured_input_declarations {
            return Err(ProjectError::Invalid("edited font, asset, audio, clock or audio-analysis declarations require saving and reopening the project".into()));
        }
        if self
            .scene
            .assets
            .iter()
            .any(|asset| asset.kind == rve_scene::AssetKind::Glb)
        {
            // A scene edit may change its model options, but cannot replace captured providers or bytes.
            if !self.captured_providers.matches(&self.render_inputs)
                || self.render_inputs.binding_fingerprint() != self.binding_fingerprint
            {
                return Err(ProjectError::Invalid(
                    "captured model inputs changed".into(),
                ));
            }
            self.render_inputs
                .validate(&scene, &self.captured_limits)
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
            native_models::validate_references(
                &scene,
                &self.render_inputs,
                &self.captured_limits,
                &mut || false,
            )?;
        }
        if self.audio_asset_hashes != self.captured_audio_asset_hashes
            || self.audio_inputs.hashes() != self.captured_audio_asset_hashes
        {
            return Err(ProjectError::Invalid(
                "captured audio identities changed since the project snapshot".into(),
            ));
        }
        // Use the same content-hash inputs and order as `open`, but with the edited scene.
        hasher.update(self.render_inputs.kernels.fingerprint().as_bytes());
        for (id, digest) in &self.asset_hashes {
            hasher.update(b"font:");
            hasher.update(id.as_bytes());
            hasher.update(digest.as_bytes());
        }
        for (id, digest) in &self.media_asset_hashes {
            hasher.update(b"asset:");
            hasher.update(id.as_bytes());
            hasher.update(digest.as_bytes());
        }
        for (id, provider) in &self.render_inputs.clip_providers {
            hasher.update(b"clip-provider:");
            hasher.update(id.as_bytes());
            hasher.update(provider.identity().as_bytes());
        }
        for (id, provider) in &self.render_inputs.model_providers {
            hasher.update(b"model-provider:");
            hasher.update(id.as_bytes());
            hasher.update(provider.identity().as_bytes());
        }
        for (id, digest) in &self.audio_asset_hashes {
            hasher.update(b"audio:");
            hasher.update(id.as_bytes());
            hasher.update(digest.as_bytes());
        }
        // The old public draft can be arbitrarily changed; do not clone it just to replace it.
        Ok(Self {
            root: self.root.clone(),
            scene_path: self.scene_path.clone(),
            scene,
            asset_hashes: self.asset_hashes.clone(),
            media_asset_hashes: self.media_asset_hashes.clone(),
            render_inputs: self.render_inputs.clone(),
            audio_inputs: self.audio_inputs.clone(),
            audio_asset_hashes: self.audio_asset_hashes.clone(),
            content_hash: hasher.finalize().to_hex().to_string(),
            captured_audio_asset_hashes: self.captured_audio_asset_hashes.clone(),
            deferred_audio_envelope: self.deferred_audio_envelope.clone(),
            input_fingerprint: self.input_fingerprint,
            binding_fingerprint: self.binding_fingerprint,
            captured_providers: self.captured_providers.clone(),
            model_context: Arc::clone(&self.model_context),
            captured_animated_media: self.captured_animated_media.clone(),
            captured_input_declarations: self.captured_input_declarations.clone(),
            captured_limits: self.captured_limits.clone(),
            captured_scene_byte_ceiling: self.captured_scene_byte_ceiling,
            #[cfg(feature = "clip-decode")]
            native_clip_context: self.native_clip_context.clone(),
            in_memory: self.in_memory,
        })
    }

    /// Capture a scene that adds aliases for already captured font bytes.
    ///
    /// This does not verify recipe ownership; a source-aware caller must do so
    /// before presenting a migration as authorized. Other input declarations
    /// and every previously captured font descriptor must remain unchanged.
    pub fn snapshot_with_font_aliases(&self, scene: Scene) -> Result<Self, ProjectError> {
        scene
            .validate_with_limits(&self.captured_limits)
            .map_err(|errors| {
                ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
            })?;
        // Either public draft can be changed independently of the captured byte policy.
        captured_io::write_bounded_scene(
            &self.scene,
            self.captured_scene_byte_ceiling,
            std::io::sink(),
        )?;
        captured_io::write_bounded_scene(
            &scene,
            self.captured_scene_byte_ceiling,
            std::io::sink(),
        )?;
        // Public draft fields can change after capture, so establish the original declaration boundary first.
        if input_declarations(&self.scene)? != self.captured_input_declarations
            || input_declarations_with_fonts(&scene, &self.scene.fonts)?
                != self.captured_input_declarations
        {
            return Err(ProjectError::Invalid("font, asset, audio, clock or analysis declarations differ from the captured project".into()));
        }
        if !scene.fonts.starts_with(&self.scene.fonts) {
            return Err(ProjectError::Invalid(
                "font aliases must retain all captured font declarations in their original order"
                    .into(),
            ));
        }
        // Bound even caller-replaced public input maps before hashing or comparing their bytes.
        self.render_inputs
            .validate(&self.scene, &self.captured_limits)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        if !self.captured_providers.matches(&self.render_inputs)
            || self.render_inputs.binding_fingerprint() != self.binding_fingerprint
        {
            return Err(ProjectError::Invalid(
                "captured renderer inputs changed since the project snapshot".into(),
            ));
        }
        let captured_hashes = |inputs: &std::collections::BTreeMap<String, Arc<[u8]>>| {
            inputs
                .iter()
                .map(|(id, bytes)| (id.clone(), blake3::hash(bytes).to_hex().to_string()))
                .collect::<Vec<_>>()
        };
        if self.asset_hashes != captured_hashes(&self.render_inputs.font_bytes)
            || self.media_asset_hashes != captured_hashes(&self.render_inputs.asset_bytes)
            || self.audio_asset_hashes != self.captured_audio_asset_hashes
            || self.audio_inputs.hashes() != self.captured_audio_asset_hashes
            || self.render_inputs.font_bytes.len() != self.scene.fonts.len()
        {
            return Err(ProjectError::Invalid(
                "captured input identities no longer match their original snapshot".into(),
            ));
        }
        // Multiple IDs may describe the same path and family; only identical captured bytes can authorize aliases.
        let mut sources = std::collections::BTreeMap::<(&str, &str), Arc<[u8]>>::new();
        for font in &self.scene.fonts {
            let bytes = self.render_inputs.font_bytes.get(&font.id).ok_or_else(|| {
                ProjectError::Invalid(format!("captured font {} is missing", font.id))
            })?;
            match sources.entry((&font.path, &font.family)) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(Arc::clone(bytes));
                }
                std::collections::btree_map::Entry::Occupied(entry)
                    if entry.get().as_ref() != bytes.as_ref() =>
                {
                    return Err(ProjectError::Invalid(
                        "captured fonts with the same path and family have different bytes".into(),
                    ));
                }
                std::collections::btree_map::Entry::Occupied(_) => {}
            }
        }
        let mut font_bytes = std::collections::BTreeMap::new();
        for font in &scene.fonts {
            let source = sources
                .get(&(font.path.as_str(), font.family.as_str()))
                .ok_or_else(|| {
                    ProjectError::Invalid(format!("font alias {} has no captured source", font.id))
                })?;
            // Retain existing Arc bindings and let only newly introduced IDs share an existing capture.
            let bytes = self
                .render_inputs
                .font_bytes
                .get(&font.id)
                .unwrap_or(source);
            font_bytes.insert(font.id.clone(), Arc::clone(bytes));
        }
        let mut snapshot = self.clone();
        snapshot.render_inputs.font_bytes = font_bytes;
        // Renderer admission enforces its authoritative per-font and aggregate budgets, plus kernel and asset checks.
        snapshot
            .render_inputs
            .validate(&scene, &self.captured_limits)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        snapshot.asset_hashes = captured_hashes(&snapshot.render_inputs.font_bytes);
        snapshot.input_fingerprint = snapshot.render_inputs.fingerprint();
        snapshot.binding_fingerprint = snapshot.render_inputs.binding_fingerprint();
        snapshot.captured_input_declarations = input_declarations(&scene)?;
        // Reuse the normal content-hash contract, including audio and clip identities.
        snapshot.snapshot_with_scene(scene)
    }

    /// Return the exact bounded scene bytes parsed for this project capture.
    ///
    /// The returned vector is an additional retained allocation. Its byte length is
    /// limited by `snapshot_byte_budget` and `limits.max_scene_bytes`; callers must
    /// include its capacity in their aggregate retained-memory accounting. The ordinary
    /// open path does not retain this allocation. Assets remain in the project's existing
    /// captured input stores; this is not a complete portable-project manifest. The
    /// bytes represent the scene at open time and do not track later scene mutations.
    pub fn open_with_scene_snapshot(
        path: &Path,
        limits: &ResourceLimits,
        snapshot_byte_budget: u64,
    ) -> Result<(Self, Vec<u8>), ProjectError> {
        let mut snapshot = Vec::new();
        let project = Self::open_with_audio_policy(
            path,
            limits,
            TrustedKernelRegistry::builtin(),
            None,
            false,
            Some((&mut snapshot, snapshot_byte_budget)),
            || false,
        )?;
        Ok((project, snapshot))
    }

    pub fn open_with_kernels(
        path: &Path,
        kernels: Arc<TrustedKernelRegistry>,
    ) -> Result<Self, ProjectError> {
        Self::open_with_limits_and_kernels(path, &ResourceLimits::default(), kernels)
    }

    pub fn open_with_limits_and_kernels(
        path: &Path,
        limits: &ResourceLimits,
        kernels: Arc<TrustedKernelRegistry>,
    ) -> Result<Self, ProjectError> {
        Self::open_with_limits_and_kernels_cancellable(path, limits, kernels, || false)
    }

    /// Cooperative cancellation is checked before and during any audio envelope analysis.
    pub fn open_with_limits_and_kernels_cancellable(
        path: &Path,
        limits: &ResourceLimits,
        kernels: Arc<TrustedKernelRegistry>,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        Self::open_with_envelope_cache_cancellable(path, limits, kernels, None, cancelled)
    }

    /// An optional bounded in-process cache shares completed audio analysis across project captures.
    pub fn open_with_envelope_cache_cancellable(
        path: &Path,
        limits: &ResourceLimits,
        kernels: Arc<TrustedKernelRegistry>,
        cache: Option<Arc<EnvelopeCache>>,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        Self::open_with_audio_policy(path, limits, kernels, cache, false, None, cancelled)
    }

    /// Admit bounded PCM16 RF64 inputs only when explicitly requested by a local caller.
    pub fn open_with_rf64_input(
        path: &Path,
        limits: &ResourceLimits,
    ) -> Result<Self, ProjectError> {
        Self::open_with_rf64_input_cancellable(path, limits, || false)
    }

    /// Cooperatively cancel an explicitly admitted RF64 snapshot and its validation.
    pub fn open_with_rf64_input_cancellable(
        path: &Path,
        limits: &ResourceLimits,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        Self::open_with_rf64_input_and_cache_cancellable(
            path,
            limits,
            TrustedKernelRegistry::builtin(),
            None,
            cancelled,
        )
    }

    /// Carry explicit RF64 admission through the caller's existing trusted snapshot context.
    pub fn open_with_rf64_input_and_cache_cancellable(
        path: &Path,
        limits: &ResourceLimits,
        kernels: Arc<TrustedKernelRegistry>,
        cache: Option<Arc<EnvelopeCache>>,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        Self::open_with_audio_policy(path, limits, kernels, cache, true, None, cancelled)
    }

    fn open_with_audio_policy(
        path: &Path,
        limits: &ResourceLimits,
        kernels: Arc<TrustedKernelRegistry>,
        cache: Option<Arc<EnvelopeCache>>,
        allow_rf64: bool,
        scene_snapshot: Option<(&mut Vec<u8>, u64)>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let scene_path = fs::canonicalize(path)?;
        let root = scene_path
            .parent()
            .ok_or_else(|| ProjectError::Invalid("scene has no parent".into()))?
            .to_path_buf();
        // Apply the opt-in byte budget only to the read, not to scene validation policy.
        let read_limit = scene_snapshot
            .as_ref()
            .map_or(limits.max_scene_bytes, |(_, budget)| {
                limits.max_scene_bytes.min(*budget)
            });
        let bytes = read_limited(&scene_path, read_limit)?;
        // Scene20 needs its byte-level exact number parser; older versions keep
        // the historical parser and its existing JSON error classification.
        let scene = rve_scene::parse_scene_bytes_with_limit(&bytes, limits.max_scene_bytes)
            .map_err(|error| match error {
                rve_scene::SceneParseError::Legacy(error) => ProjectError::Json(error),
                error => ProjectError::Invalid(error.to_string()),
            })?;
        scene.validate_with_limits(limits).map_err(|errors| {
            ProjectError::Invalid(
                errors
                    .into_iter()
                    .map(|error| format!("{}: {}", error.path, error.message))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(CACHE_VERSION.as_bytes());
        // A legal short input may normalize to a larger scene; preserve that exact initial size as a ceiling.
        let initial_compact_bytes =
            captured_io::write_bounded_scene(&scene, u64::MAX, &mut hasher)?;
        let captured_scene_byte_ceiling = initial_compact_bytes.max(limits.max_scene_bytes);
        // Hash exactly the immutable bytes supplied to rendering, avoiding a second file read.
        let mut render_inputs =
            RendererInputs::load_with_limits_and_kernels(&scene, &root, limits, kernels)
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        let model_context = native_models::context(limits);
        native_models::install(
            &scene,
            &mut render_inputs,
            &model_context,
            limits,
            &mut cancelled,
        )?;
        // Raster sources and on-demand vector/AV1 adapters share the project's captured bytes and budgets.
        let animated =
            animated_sources::install(&scene, &mut render_inputs, limits, &mut cancelled)?;
        #[cfg(feature = "clip-decode")]
        let native_clip_context =
            clip_decode::NativeClipContext::from_pools(animated.frames, animated.references);
        #[cfg(feature = "clip-decode")]
        {
            render_inputs
                .clip_providers
                .extend(clip_decode::load_clip_providers_with_context(
                    &scene,
                    &render_inputs.asset_bytes,
                    &native_clip_context,
                    &mut cancelled,
                )?);
        }
        preflight_text_paint(&scene, &render_inputs)?;
        // Installed trusted code is an immutable input, including for static pixel scenes.
        hasher.update(render_inputs.kernels.fingerprint().as_bytes());
        let asset_hashes = render_inputs
            .font_bytes
            .iter()
            .map(|(id, bytes)| (id.clone(), blake3::hash(bytes).to_hex().to_string()))
            .collect::<Vec<_>>();
        let media_asset_hashes = render_inputs
            .asset_bytes
            .iter()
            .map(|(id, bytes)| (id.clone(), blake3::hash(bytes).to_hex().to_string()))
            .collect::<Vec<_>>();
        for (id, digest) in &asset_hashes {
            hasher.update(b"font:");
            hasher.update(id.as_bytes());
            hasher.update(digest.as_bytes());
        }
        for (id, digest) in &media_asset_hashes {
            hasher.update(b"asset:");
            hasher.update(id.as_bytes());
            hasher.update(digest.as_bytes());
        }
        for (id, provider) in &render_inputs.clip_providers {
            hasher.update(b"clip-provider:");
            hasher.update(id.as_bytes());
            hasher.update(provider.identity().as_bytes());
        }
        for (id, provider) in &render_inputs.model_providers {
            hasher.update(b"model-provider:");
            hasher.update(id.as_bytes());
            hasher.update(provider.identity().as_bytes());
        }
        let audio_inputs =
            AudioInputs::load_with_rf64_policy(&scene, &root, limits, allow_rf64, &mut cancelled)?;
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if scene.audio.is_some() {
            // Admission validates source trim/matrices/rate pairs before any render job is queued.
            let _ = audio_inputs.timeline_source_cancellable(&scene, &mut cancelled)?;
        }
        let audio_asset_hashes = audio_inputs.hashes();
        let captured_audio_asset_hashes = audio_asset_hashes.clone();
        for (id, digest) in &audio_asset_hashes {
            hasher.update(b"audio:");
            hasher.update(id.as_bytes());
            hasher.update(digest.as_bytes());
        }
        let deferred_audio_envelope = if let Some((window, measure)) = scene.audio_envelope_spec() {
            let measure = match measure {
                rve_scene::AudioEnvelopeMeasure::Rms => rve_audio::envelope::EnvelopeMeasure::Rms,
                rve_scene::AudioEnvelopeMeasure::Peak => rve_audio::envelope::EnvelopeMeasure::Peak,
            };
            // Pin source identity now; analysis waits for preview or an active render job.
            let deferred = Arc::new(audio_inputs::DeferredEnvelope::new(
                &audio_inputs,
                &scene,
                &root,
                window,
                measure,
                cache,
            )?);
            render_inputs.audio_envelope = Some(deferred.clone());
            Some(deferred)
        } else {
            None
        };
        let input_fingerprint = render_inputs.fingerprint();
        let binding_fingerprint = render_inputs.binding_fingerprint();
        let captured_providers = CapturedProviders::capture(&render_inputs);
        if let Some((snapshot, _)) = scene_snapshot {
            // Move the already-parsed allocation: never reopen a potentially changed source.
            *snapshot = bytes;
        }
        let captured_input_declarations = input_declarations(&scene)?;
        Ok(Self {
            root,
            scene_path,
            scene,
            asset_hashes,
            media_asset_hashes,
            render_inputs,
            audio_inputs,
            audio_asset_hashes,
            content_hash: hasher.finalize().to_hex().to_string(),
            captured_audio_asset_hashes,
            deferred_audio_envelope,
            input_fingerprint,
            binding_fingerprint,
            captured_providers,
            model_context,
            captured_input_declarations,
            captured_animated_media: animated.media,
            captured_limits: limits.clone(),
            captured_scene_byte_ceiling,
            #[cfg(feature = "clip-decode")]
            native_clip_context,
            in_memory: false,
        })
    }

    /// Prepare audio analysis outside a renderer while honoring job cancellation.
    pub fn prepare_audio_envelope(&self, cancelled: impl Fn() -> bool) -> Result<(), ProjectError> {
        if let Some(envelope) = &self.deferred_audio_envelope {
            envelope.prepare(&cancelled)?;
        } else if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        Ok(())
    }

    pub fn check_output(&self, output: &Path) -> Result<(), ProjectError> {
        if self.in_memory {
            return Err(ProjectError::Invalid(
                "memory-only projects cannot publish output files".into(),
            ));
        }
        if contains_internal_component(output) {
            return Err(ProjectError::Invalid(
                "public outputs cannot target reserved engine storage names".into(),
            ));
        }
        // Compare canonical destinations before export can replace any project input.
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let canonical_parent = fs::canonicalize(parent)?;
        if contains_internal_component(&canonical_parent) {
            return Err(ProjectError::Invalid(
                "output parent resolves into reserved engine storage".into(),
            ));
        }
        let name = output
            .file_name()
            .ok_or_else(|| ProjectError::Invalid("output needs a filename".into()))?;
        let destination = canonical_parent.join(name);
        if destination.starts_with(self.root.join(".rve")) {
            return Err(ProjectError::Invalid(
                "outputs cannot target internal project storage".into(),
            ));
        }
        let resolved = if destination.exists() {
            fs::canonicalize(&destination)?
        } else {
            destination
        };
        let mut protected = same_file(&resolved, &self.scene_path)?;
        for font in &self.scene.fonts {
            let configured = self.root.join(&font.path);
            protected |= configured == resolved;
            let input = safe_asset(&self.root, Path::new(&font.path))?;
            protected |= same_file(&resolved, &input)?;
        }
        for asset in &self.scene.assets {
            let configured = self.root.join(&asset.path);
            protected |= configured == resolved;
            let input = safe_asset(&self.root, Path::new(&asset.path))?;
            protected |= same_file(&resolved, &input)?;
        }
        if let Some(audio) = &self.scene.audio {
            for asset in &audio.assets {
                let configured = self.root.join(&asset.path);
                protected |= configured == resolved;
                protected |=
                    same_file(&resolved, &safe_asset(&self.root, Path::new(&asset.path))?)?;
            }
        }
        protected |= self.audio_inputs.protects(&resolved)?;
        if protected {
            return Err(ProjectError::Invalid(
                "output would overwrite the scene or an input asset".into(),
            ));
        }
        if output
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(ProjectError::Invalid(
                "output symlinks are not accepted".into(),
            ));
        }
        Ok(())
    }
}

/// Report the per-exposure text paint allowance at validation instead of at the first render.
fn preflight_text_paint(scene: &Scene, inputs: &RendererInputs) -> Result<(), ProjectError> {
    rve_render::preflight_text_paint(scene, inputs)
        .map_err(|overrun| ProjectError::Invalid(format!("layers.text_motion: {overrun}")))
}

pub fn validate(scene: &Scene) -> Result<(), ProjectError> {
    scene.validate().map_err(|errors| {
        ProjectError::Invalid(
            errors
                .into_iter()
                .map(|e| format!("{}: {}", e.path, e.message))
                .collect::<Vec<_>>()
                .join("; "),
        )
    })
}

/// Check every declared native textured layer against its captured PNG bytes.
/// This validates texture inputs, not GPU support or the rendered appearance.
pub fn validate_native_texture_inputs(
    scene: &Scene,
    inputs: &RendererInputs,
) -> Result<(), ProjectError> {
    // Public callers may supply an unvalidated scene; bound the traversal first.
    validate(scene)?;
    validate_native_texture_inputs_cancellable(scene, inputs, || false)
}

fn validate_native_texture_inputs_cancellable(
    scene: &Scene,
    inputs: &RendererInputs,
    mut cancelled: impl FnMut() -> bool,
) -> Result<(), ProjectError> {
    // The same PNG may participate in both opaque color and alpha-independent data roles.
    let mut assets = std::collections::BTreeMap::<&str, (bool, bool)>::new();
    for layer in scene
        .layers
        .iter()
        .chain(scene.compositions.iter().flat_map(|c| c.layers.iter()))
    {
        // Check masks and dormant composition declarations as well as root layers.
        for content in std::iter::once(&layer.content).chain(layer.mask.iter().map(|m| &m.content))
        {
            if let rve_scene::Content::Scene3dTextured { textures, .. } = content {
                for binding in &textures.materials {
                    assets.entry(&binding.asset).or_default().0 = true;
                }
                for binding in textures
                    .metallic_roughness
                    .iter()
                    .chain(&textures.emissive)
                    .chain(&textures.normal_maps)
                {
                    assets.entry(&binding.asset).or_default().1 = true;
                }
            }
        }
    }
    let mut remaining = 1_000_000_000u64;
    for (id, (opaque, data)) in assets {
        // A decode is bounded but cannot be interrupted in the middle of a PNG.
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let bytes = inputs.asset_bytes.get(id).ok_or_else(|| {
            ProjectError::Invalid(format!("missing native texture snapshot {id}"))
        })?;
        for is_opaque in [true, false] {
            if (is_opaque && !opaque) || (!is_opaque && !data) {
                continue;
            }
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            let result = if is_opaque {
                rve_render::scene3d::texture::validate_opaque_png3d(bytes, remaining)
            } else {
                rve_render::scene3d::texture::validate_data_png3d(bytes, remaining)
            };
            let work = result
                .map_err(|cause| ProjectError::Invalid(format!("native texture {id}: {cause}")))?;
            remaining = remaining
                .checked_sub(work)
                .ok_or_else(|| ProjectError::Invalid("native texture validation work".into()))?;
        }
    }
    Ok(())
}

pub fn validate_inputs(scene: &Scene, root: &Path) -> Result<(), ProjectError> {
    validate_inputs_cancellable(scene, root, || false)
}

/// Validate imported Canvas image snapshots before publishing their scene.
pub fn validate_canvas_import_inputs(scene: &Scene, root: &Path) -> Result<(), ProjectError> {
    validate_inputs(scene, root)?;
    let limits = ResourceLimits::default();
    let inputs = RendererInputs::load_with_limits(scene, root, &limits)
        .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    for asset in scene
        .assets
        .iter()
        .filter(|asset| asset.kind == rve_scene::AssetKind::Png)
    {
        let bytes = inputs
            .asset_bytes
            .get(&asset.id)
            .ok_or_else(|| ProjectError::Invalid(format!("missing canvas image {}", asset.id)))?;
        // Validate the actual bounded PNG payload, not merely its extension or existence.
        rve_graphics::rasterize_png(bytes, &rve_graphics::PngLimits::default()).map_err(
            |error| ProjectError::Invalid(format!("invalid canvas image {}: {error}", asset.path)),
        )?;
    }
    for asset in scene
        .assets
        .iter()
        .filter(|asset| asset.kind == rve_scene::AssetKind::Svg)
    {
        let bytes = inputs
            .asset_bytes
            .get(&asset.id)
            .ok_or_else(|| ProjectError::Invalid(format!("missing canvas image {}", asset.id)))?;
        // The bounded isolated parser admits SVG content; actual render dimensions are checked later.
        let prepared =
            rve_graphics::prepare_svg_raster(bytes, 1, 1, &rve_graphics::SvgLimits::default())
                .map_err(|error| {
                    ProjectError::Invalid(format!("invalid canvas SVG {}: {error}", asset.path))
                })?;
        let viewport = prepared.source_viewport_size();
        for layer in &scene.layers {
            if let Content::Svg {
                asset: layer_asset,
                width,
                height,
            } = &layer.content
                && layer_asset == &asset.id
                && width * viewport[1] != height * viewport[0]
            {
                // The current SVG raster path contains rather than stretches different aspect ratios.
                return Err(ProjectError::Invalid(format!(
                    "canvas SVG {} requires matching source and destination aspect ratios",
                    asset.path
                )));
            }
        }
    }
    Ok(())
}

/// Recheck the font bytes whose metadata was used by HTML font-family admission.
pub fn validate_hyperframes_font_inputs(
    scene: &Scene,
    root: &Path,
    expected: &std::collections::BTreeMap<String, String>,
) -> Result<(), ProjectError> {
    let paths: BTreeSet<&str> = scene.fonts.iter().map(|font| font.path.as_str()).collect();
    if paths.len() != expected.len() || expected.keys().any(|path| !paths.contains(path.as_str())) {
        return Err(ProjectError::Invalid(
            "font probe identities do not match scene fonts".into(),
        ));
    }
    let limits = ResourceLimits::default();
    let mut remaining = 64_u64 * 1024 * 1024;
    for path in paths {
        // Charge unique source paths before reading another potentially large font container.
        let bytes = rve_graphics::read_project_asset(
            root,
            Path::new(path),
            limits.max_font_bytes.min(remaining),
        )
        .map_err(|error| ProjectError::Invalid(format!("HTML font {path}: {error}")))?;
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| ProjectError::Invalid("HTML font byte budget exceeded".into()))?;
        if expected.get(path).map(String::as_str) != Some(blake3::hash(&bytes).to_hex().as_str()) {
            return Err(ProjectError::Invalid(format!(
                "font source changed during HTML import: {path}"
            )));
        }
    }
    Ok(())
}

/// Apply the renderer's clip-provider admission before publishing an imported scene.
pub fn validate_hyperframes_import_inputs(
    scene: &Scene,
    root: &Path,
    video_hashes: &std::collections::BTreeMap<String, String>,
    audio_hashes: &std::collections::BTreeMap<String, String>,
) -> Result<(), ProjectError> {
    validate_inputs(scene, root)?;
    let audio_assets = scene
        .audio
        .as_ref()
        .map(|audio| audio.assets.as_slice())
        .unwrap_or(&[]);
    let audio_paths: BTreeSet<&str> = audio_assets
        .iter()
        .map(|asset| asset.path.as_str())
        .collect();
    if audio_paths.len() != audio_hashes.len()
        || audio_hashes
            .keys()
            .any(|path| !audio_paths.contains(path.as_str()))
    {
        return Err(ProjectError::Invalid(
            "audio probe identities do not match scene audio assets".into(),
        ));
    }
    if !audio_assets.is_empty() {
        let root = fs::canonicalize(root)?;
        let captured = AudioInputs::load(scene, &root, &ResourceLimits::default())?;
        let identities: std::collections::BTreeMap<String, String> =
            captured.hashes().into_iter().collect();
        for asset in audio_assets {
            let expected = audio_hashes.get(&asset.path).ok_or_else(|| {
                ProjectError::Invalid(format!("missing audio probe identity for {}", asset.path))
            })?;
            if identities.get(&asset.id) != Some(expected) {
                return Err(ProjectError::Invalid(format!(
                    "audio source changed during import: {}",
                    asset.path
                )));
            }
        }
        // Validate the same captured audio snapshot whose hash was compared above.
        let _timeline = captured.timeline_source_cancellable(scene, &mut || false)?;
    }
    let clip_paths: BTreeSet<&str> = scene
        .assets
        .iter()
        .filter(|asset| asset.kind == rve_scene::AssetKind::Clip)
        .map(|asset| asset.path.as_str())
        .collect();
    if clip_paths.len() != video_hashes.len()
        || video_hashes
            .keys()
            .any(|path| !clip_paths.contains(path.as_str()))
    {
        return Err(ProjectError::Invalid(
            "video probe identities do not match scene clip assets".into(),
        ));
    }
    if !scene.fonts.is_empty() {
        // Renderer construction parses font bytes and verifies their declared families without rendering.
        let _renderer =
            Renderer::new(scene, root).map_err(|error| ProjectError::Invalid(error.to_string()))?;
    }
    if scene
        .assets
        .iter()
        .any(|asset| asset.kind == rve_scene::AssetKind::Clip)
    {
        #[cfg(feature = "clip-decode")]
        {
            let root = fs::canonicalize(root)?;
            let limits = ResourceLimits::default();
            let inputs = RendererInputs::load_with_limits(scene, &root, &limits)
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
            for asset in scene
                .assets
                .iter()
                .filter(|asset| asset.kind == rve_scene::AssetKind::Clip)
            {
                let expected = video_hashes.get(&asset.path).ok_or_else(|| {
                    ProjectError::Invalid(format!("missing probe identity for {}", asset.path))
                })?;
                let captured = inputs.asset_bytes.get(&asset.id).ok_or_else(|| {
                    ProjectError::Invalid(format!("missing captured clip {}", asset.id))
                })?;
                // The provider must inspect the same immutable bytes used to derive the scene clock.
                if blake3::hash(captured).to_hex().as_str() != expected.as_str() {
                    return Err(ProjectError::Invalid(format!(
                        "video source changed during import: {}",
                        asset.path
                    )));
                }
            }
            // Use the same provider admission as Project::open, including frame range and colour checks.
            let _providers =
                clip_decode::load_clip_providers(scene, &inputs.asset_bytes, &limits, &mut || {
                    false
                })?;
        }
        #[cfg(not(feature = "clip-decode"))]
        return Err(ProjectError::Invalid(
            "video import requires the clip-decode feature".into(),
        ));
    }
    Ok(())
}

/// Validate inputs while allowing audio lock waits and bounded reads to be cancelled.
pub fn validate_inputs_cancellable(
    scene: &Scene,
    root: &Path,
    mut cancelled: impl FnMut() -> bool,
) -> Result<(), ProjectError> {
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    validate(scene)?;
    // Audio staging checks canonical descendants, so normalize relative roots before loading.
    let root = fs::canonicalize(root)?;
    let limits = ResourceLimits::default();
    let mut render_inputs = RendererInputs::load_with_limits(scene, &root, &limits)
        .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    native_models::install(
        scene,
        &mut render_inputs,
        &native_models::context(&limits),
        &limits,
        &mut cancelled,
    )?;
    animated_sources::install(scene, &mut render_inputs, &limits, &mut cancelled)?;
    validate_native_texture_inputs_cancellable(scene, &render_inputs, &mut cancelled)?;
    preflight_text_paint(scene, &render_inputs)?;
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    let audio = AudioInputs::load_cancellable(scene, &root, &limits, &mut cancelled)?;
    if scene.audio.is_some() {
        let _ = audio.timeline_source_cancellable(scene, &mut cancelled)?;
    }
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    Ok(())
}

pub fn safe_asset(root: &Path, relative: &Path) -> Result<PathBuf, ProjectError> {
    rve_graphics::resolve_project_asset(root, relative)
        .map_err(|error| ProjectError::Invalid(error.to_string()))
}

pub fn contains_internal_component(path: &Path) -> bool {
    path.components().any(|component| {
        let std::path::Component::Normal(name) = component else {
            return false;
        };
        // Portable reservation prevents case aliases on APFS/exFAT/Windows from reaching state/locks.
        let name = name.to_string_lossy().to_ascii_lowercase();
        name == ".rve" || name.starts_with(".rve-")
    })
}

pub fn prepare_public_parent(path: &Path) -> Result<(), ProjectError> {
    if contains_internal_component(path) {
        return Err(ProjectError::Invalid(
            "public destination uses a reserved engine storage name".into(),
        ));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut existing = parent;
    loop {
        match fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                existing = match existing
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    Some(parent) => parent,
                    None if existing != Path::new(".") => Path::new("."),
                    None => return Err(error.into()),
                };
            }
            Err(error) => return Err(error.into()),
        }
    }
    // Check the nearest existing ancestor before creating descendants through a directory alias.
    if contains_internal_component(&fs::canonicalize(existing)?) {
        return Err(ProjectError::Invalid(
            "public parent resolves into reserved engine storage".into(),
        ));
    }
    fs::create_dir_all(parent)?;
    if contains_internal_component(&fs::canonicalize(parent)?) {
        return Err(ProjectError::Invalid(
            "public parent resolves into reserved engine storage".into(),
        ));
    }
    Ok(())
}

/// Read a bounded regular file without blocking on a FIFO on supported Unix hosts.
pub fn read_bounded_file(path: &Path, limit: u64) -> Result<Vec<u8>, ProjectError> {
    read_limited(path, limit)
}

/// Capture a selected regular file without following a final symlink or reading past its initial size.
pub fn read_bounded_regular_nofollow(path: &Path, limit: u64) -> Result<Vec<u8>, ProjectError> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.len() > limit {
        return Err(ProjectError::Invalid(
            "selected file is not regular or exceeds its input byte budget".into(),
        ));
    }
    let file = copied_media::open_regular(path)?;
    let identity = captured_io::FileIdentity::from_file(&file)?;
    let opened = file.metadata()?;
    let modified = opened.modified()?;
    if before.len() != opened.len()
        || before.modified()? != modified
        || !identity.matches_path(path)?
    {
        return Err(ProjectError::Invalid(
            "selected file changed before capture".into(),
        ));
    }
    // Read a single admitted descriptor. A growing file cannot make us consume a larger buffer.
    let bytes = read_opened_limited(&file, opened.len())?;
    let after = fs::symlink_metadata(path)?;
    if !after.is_file()
        || bytes.len() as u64 != opened.len()
        || after.len() != opened.len()
        || after.modified()? != modified
        || !identity.matches_path(path)?
    {
        return Err(ProjectError::Invalid(
            "selected file changed during capture".into(),
        ));
    }
    Ok(bytes)
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, ProjectError> {
    // Avoid FIFO blocking and controlling-terminal acquisition before the handle check.
    #[cfg(unix)]
    let flags =
        nix::fcntl::OFlag::O_RDONLY | nix::fcntl::OFlag::O_NONBLOCK | nix::fcntl::OFlag::O_CLOEXEC;
    // nix does not expose O_NOCTTY on Redox.
    #[cfg(all(unix, not(target_os = "redox")))]
    let flags = flags | nix::fcntl::OFlag::O_NOCTTY;
    #[cfg(unix)]
    let file = fs::File::from(
        nix::fcntl::open(path, flags, nix::sys::stat::Mode::empty())
            .map_err(|error| ProjectError::Io(error.into()))?,
    );
    // Keep existing behavior on platforms without the Unix open flags.
    #[cfg(not(unix))]
    let file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(ProjectError::Invalid(format!(
            "{} exceeds input limit {limit} bytes or is not a regular file",
            path.display()
        )));
    }
    read_opened_limited(file, limit)
}

fn read_opened_limited(file: impl Read, limit: u64) -> Result<Vec<u8>, ProjectError> {
    // A capped read also protects against growth between metadata inspection and reading.
    let mut data = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(ProjectError::Invalid(
            "input grew beyond byte budget".into(),
        ));
    }
    Ok(data)
}

#[cfg(test)]
mod bounded_growth_tests {
    use super::read_opened_limited;
    use std::{fs, io::Write, path::PathBuf};

    struct OwnedFile(PathBuf);
    impl Drop for OwnedFile {
        fn drop(&mut self) {
            // Only the file exclusively created by this test is removed.
            let _ = fs::remove_file(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn selected_regular_file_rejects_aliases_and_respects_measured_size() {
        let dir = std::env::temp_dir().join(format!("rve-selected-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("source.glb");
        fs::write(&source, b"bytes").unwrap();
        let alias = dir.join("alias.glb");
        std::os::unix::fs::symlink(&source, &alias).unwrap();
        assert!(super::read_bounded_regular_nofollow(&alias, 5).is_err());
        assert!(super::read_bounded_regular_nofollow(&dir, 5).is_err());
        assert!(super::read_bounded_regular_nofollow(&source, 4).is_err());
        assert_eq!(
            super::read_bounded_regular_nofollow(&source, 5).unwrap(),
            b"bytes"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opened_file_growth_respects_the_actual_read_budget() {
        let path = std::env::temp_dir().join(format!("rve-project-growth-{}", std::process::id()));
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let owned = OwnedFile(path);
        writer.write_all(b"ab").unwrap();
        drop(writer);
        let reader = fs::File::open(&owned.0).unwrap();
        assert_eq!(reader.metadata().unwrap().len(), 2);
        fs::OpenOptions::new()
            .append(true)
            .open(&owned.0)
            .unwrap()
            .write_all(b"cd")
            .unwrap();
        // A real append after the metadata snapshot is accepted up to the limit.
        assert_eq!(read_opened_limited(reader, 4).unwrap(), b"abcd");
        let reader = fs::File::open(&owned.0).unwrap();
        assert_eq!(reader.metadata().unwrap().len(), 4);
        fs::OpenOptions::new()
            .append(true)
            .open(&owned.0)
            .unwrap()
            .write_all(b"e")
            .unwrap();
        let error = read_opened_limited(reader, 4).unwrap_err();
        assert!(error.to_string().contains("input grew beyond byte budget"));
    }
}

pub fn create_project(directory: &Path, style_id: &str) -> Result<PathBuf, ProjectError> {
    create_starter_project(directory, style_id, rve_scene::SCHEMA_VERSION)
}

/// Write a starter readable through the frozen agent adapter.
pub fn create_agent_project(directory: &Path, style_id: &str) -> Result<PathBuf, ProjectError> {
    create_starter_project(directory, style_id, 18)
}

fn create_starter_project(
    directory: &Path,
    style_id: &str,
    version: u32,
) -> Result<PathBuf, ProjectError> {
    if contains_internal_component(directory) {
        return Err(ProjectError::Invalid(
            "project destination uses a reserved engine storage name".into(),
        ));
    }
    let scene = example_scene_at_version(style_id, version)?;
    let scene_bytes = serde_json::to_vec_pretty(&scene)?;
    prepare_public_parent(directory)?;
    // Reserve the final directory exclusively: rename could replace another empty directory.
    match fs::create_dir(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(ProjectError::Invalid(
                "project destination already exists".into(),
            ));
        }
        Err(error) => return Err(error.into()),
    }
    fs::create_dir(directory.join("assets"))?;
    fs::create_dir(directory.join("assets/fonts"))?;
    write_new(&directory.join("assets/fonts/NotoSans-Regular.ttf"), FONT)?;
    write_new(
        &directory.join("assets/fonts/OFL.txt"),
        FONT_LICENSE.as_bytes(),
    )?;
    write_new(&directory.join("scene.json"), &scene_bytes)?;
    // On I/O failure a partial directory remains; never recursively delete concurrent user files.
    Ok(directory.join("scene.json"))
}

fn write_new(path: &Path, data: &[u8]) -> Result<(), ProjectError> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

fn same_file(left: &Path, right: &Path) -> Result<bool, ProjectError> {
    if left == right {
        return Ok(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let left = match fs::metadata(left) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let right = fs::metadata(right)?;
        Ok(left.dev() == right.dev() && left.ino() == right.ino())
    }
    #[cfg(not(unix))]
    Ok(false)
}

pub fn example_scene(style_id: &str) -> Result<Scene, ProjectError> {
    example_scene_at_version(style_id, rve_scene::SCHEMA_VERSION)
}

fn example_scene_at_version(style_id: &str, version: u32) -> Result<Scene, ProjectError> {
    let style = styles()?
        .into_iter()
        .find(|s| s.id == style_id)
        .ok_or_else(|| ProjectError::Invalid(format!("unknown style: {style_id}")))?;
    // Content is an independently authored editable scene; palettes stay declarative.
    let [background, primary, accent] = style.palette;
    let document = json!({
        "schema_version":version,"name":"Independent motion study","width":1920,"height":1080,
        "fps":{"numerator":60,"denominator":1},"duration_frames":600,"seed":42,"background":background,
        "fonts":[{"id":"sans","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}],
        "layers":[
            {"id":"orb","content":{"type":"circle","radius":185.0},"color":primary,
             "transform":{"x":1510.0,"y":500.0},"animations":[
                {"property":"y","keyframes":[{"frame":0,"value":570.0,"easing":{"type":"cubic_bezier","x1":0.42,"y1":0.0,"x2":0.58,"y2":1.0}},{"frame":300,"value":390.0},{"frame":599,"value":570.0}]},
                {"property":"scale_x","keyframes":[{"frame":0,"value":0.5},{"frame":90,"value":1.0},{"frame":510,"value":1.0},{"frame":599,"value":0.5}]},
                {"property":"scale_y","keyframes":[{"frame":0,"value":0.5},{"frame":90,"value":1.0},{"frame":510,"value":1.0},{"frame":599,"value":0.5}]}]},
            {"id":"accent","content":{"type":"rect","width":280.0,"height":32.0,"radius":16.0},"color":accent,
             "transform":{"x":152.0,"y":224.0},"animations":[{"property":"scale_x","keyframes":[{"frame":0,"value":0.01},{"frame":60,"value":1.0}]}]},
            {"id":"title","content":{"type":"text","text":"RUST VIDEO\nENGINE","font":"sans","size":138.0,"max_width":1120.0},"color":primary,
             "transform":{"x":144.0,"y":302.0},"animations":[{"property":"x","keyframes":[{"frame":0,"value":50.0,"easing":{"type":"cubic_bezier","x1":0.2,"y1":0.8,"x2":0.2,"y2":1.0}},{"frame":90,"value":144.0}]}]},
            {"id":"caption","content":{"type":"text","text":"OFFLINE  /  RUST  /  YOUR TIMELINE","font":"sans","size":31.0,"max_width":1200.0},"color":accent,"transform":{"x":152.0,"y":768.0}}
        ]
    });
    // Parse the starter through the same numeric contract as a saved project.
    let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document)?)
        .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    validate(&scene)?;
    Ok(scene)
}

pub fn apply_style(scene: &mut Scene, style_id: &str) -> Result<(), ProjectError> {
    let style = styles()?
        .into_iter()
        .find(|s| s.id == style_id)
        .ok_or_else(|| ProjectError::Invalid(format!("unknown style: {style_id}")))?;
    scene.background = style.palette[0];
    for (index, layer) in scene.layers.iter_mut().enumerate() {
        layer.color = style.palette[1 + index % 2];
    }
    validate(scene)
}

pub fn migrate_project(
    scene_path: &Path,
    output: &Path,
    target_version: u32,
) -> Result<Project, ProjectError> {
    if !matches!(target_version, 2..=35) {
        return Err(ProjectError::Invalid(
            "only explicit migration to scene version 2 through 35 is supported".into(),
        ));
    }
    let project = Project::open(scene_path)?;
    project.check_output(output)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if fs::canonicalize(parent)? != project.root {
        return Err(ProjectError::Invalid("migration output must remain in the same project directory so asset paths keep their meaning".into()));
    }
    let migrated = match target_version {
        2 => rve_scene::migrate_to_v2(&project.scene),
        3 => rve_scene::migrate_to_v3(&project.scene),
        4 => rve_scene::migrate_to_v4(&project.scene),
        5 => rve_scene::migrate_to_v5(&project.scene),
        6 => rve_scene::migrate_to_v6(&project.scene),
        7 => rve_scene::migrate_to_v7(&project.scene),
        8 => rve_scene::migrate_to_v8(&project.scene),
        9 => rve_scene::migrate_to_v9(&project.scene),
        10 => rve_scene::migrate_to_v10(&project.scene),
        11 => rve_scene::migrate_to_v11(&project.scene),
        12 => rve_scene::migrate_to_v12(&project.scene),
        13 => rve_scene::migrate_to_v13(&project.scene),
        14 => rve_scene::migrate_to_v14(&project.scene),
        15 => rve_scene::migrate_to_v15(&project.scene),
        16 => rve_scene::migrate_to_v16(&project.scene),
        17 => rve_scene::migrate_to_v17(&project.scene),
        18 => rve_scene::migrate_to_v18(&project.scene),
        // Migration leaves scopes absent so existing fallback behavior is preserved.
        19 => rve_scene::migrate_to_v19(&project.scene),
        // Scene20 retains evaluated legacy values while opting into exact future reads.
        20 => rve_scene::migrate_to_v20(&project.scene),
        // Scene21 enables ordered 3D blending without changing existing materials.
        21 => rve_scene::migrate_to_v21(&project.scene),
        // Scene22 permits skinned meshes without changing existing mesh declarations.
        22 => rve_scene::migrate_to_v22(&project.scene),
        // Textures remain absent when migrating an existing scene without authoring changes.
        23 => rve_scene::migrate_to_v23(&project.scene),
        // Scene24 adds the clip contract; legacy scenes carry no clip assets or content.
        24 => rve_scene::migrate_to_v24(&project.scene),
        25 => rve_scene::migrate_to_v25(&project.scene),
        26 => rve_scene::migrate_to_v26(&project.scene),
        27 => rve_scene::migrate_to_v27(&project.scene),
        // Migration preserves whole-image content while enabling new source windows.
        28 => rve_scene::migrate_to_v28(&project.scene),
        // Text anchoring is opt-in; existing text geometry remains unchanged.
        29 => rve_scene::migrate_to_v29(&project.scene),
        // Baselines and direction remain opt-in, preserving existing text.
        30 => rve_scene::migrate_to_v30(&project.scene),
        31 => rve_scene::migrate_to_v31(&project.scene),
        32 => rve_scene::migrate_to_v32(&project.scene),
        33 => rve_scene::migrate_to_v33(&project.scene),
        // Existing transforms retain their origin when opting into Scene34.
        34 => rve_scene::migrate_to_v34(&project.scene),
        35 => rve_scene::migrate_to_v35(&project.scene),
        _ => unreachable!("target was validated"),
    }
    .map_err(|errors| {
        ProjectError::Invalid(
            errors
                .into_iter()
                .map(|e| format!("{}: {}", e.path, e.message))
                .collect::<Vec<_>>()
                .join("; "),
        )
    })?;
    // Publishing a migration never replaces the original scene or a racing destination.
    atomic_write_new(output, &serde_json::to_vec_pretty(&migrated)?)?;
    Project::open(output)
}

fn unique_sibling(path: &Path, suffix: &str) -> Result<PathBuf, ProjectError> {
    let name = path
        .file_name()
        .ok_or_else(|| ProjectError::Invalid("destination requires filename".into()))?
        .to_string_lossy();
    Ok(path.with_file_name(format!(
        ".{name}.{}-{}.{suffix}.partial",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    )))
}

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), ProjectError> {
    let temporary = unique_sibling(path, "write")?;
    atomic_write_with_temporary(path, &temporary, data)
}

pub fn atomic_write_new(path: &Path, data: &[u8]) -> Result<(), ProjectError> {
    let temporary = unique_sibling(path, "new")?;
    atomic_write_mode(path, &temporary, data, true)
}

fn atomic_write_with_temporary(
    path: &Path,
    temporary: &Path,
    data: &[u8],
) -> Result<(), ProjectError> {
    atomic_write_mode(path, temporary, data, false)
}

fn atomic_write_mode(
    path: &Path,
    temporary: &Path,
    data: &[u8],
    new_only: bool,
) -> Result<(), ProjectError> {
    let mut created = false;
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(temporary)?;
        created = true;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        if new_only {
            // A hard-link publication is atomic and fails if a destination appeared meanwhile.
            fs::hard_link(temporary, path)?;
        } else {
            fs::rename(temporary, path)?;
        }
        Ok(())
    })();
    // A failed exclusive open never grants ownership of an existing temporary file.
    if created && (result.is_err() || new_only) {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub struct FrameCache {
    root: PathBuf,
    project_root: PathBuf,
    budget: u64,
}

fn open_cache_payload(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A replaced FIFO must not block, and a terminal must not become controlling.
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY);
    }
    options.open(path)
}

mod frame_cache;
#[cfg(test)]
use frame_cache::{
    frame_sizes, open_cache_writer_lock, read_cache_frame, scoped_font_dependencies,
    write_cache_frame,
};
use frame_cache::{record_content_dependencies, storage_directory};

#[cfg(test)]
mod lib_tests;
