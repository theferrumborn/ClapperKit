// Shared engine operations: adapters supply typed data, never shell commands or provider identities.
pub mod audio_analysis;
pub mod bundle;
pub mod export_cache;
// Export accounting is shared by native editors and CLI clients without GUI dependencies.
pub mod export_history;
pub mod parallel_render;
pub use export_cache::engine_build_identity;
mod jobs;
mod types;

pub use types::*;

use jobs::{Registry, SnapshotLease};
use rve_project::{EnvelopeCache, FrameCache, Project};
use rve_render::Renderer;
use rve_scene::{ResourceLimits, Scene};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

// Full document retrieval is opt-in and deliberately smaller than local scene file admission.
pub const MAX_INSPECTION_DOCUMENT_BYTES: usize = 1024 * 1024;

#[cfg(all(test, unix))]
static FAIL_MANAGED_SCENE_PUBLICATION: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(unix)]
fn managed_error(error: rve_project::style::ManagedRecipeError) -> AgentError {
    use rve_project::style::{ManagedRecipeError, RecipeError};
    let code = match error {
        ManagedRecipeError::Compile(RecipeError::Limit { .. })
        | ManagedRecipeError::InvalidEncoding => ErrorCode::Capacity,
        ManagedRecipeError::Compile(_) | ManagedRecipeError::InvalidScene => {
            ErrorCode::InvalidRequest
        }
        _ => ErrorCode::Conflict,
    };
    AgentError::new(code, error)
}

fn miracle_error(error: rve_miracle::MiracleError) -> AgentError {
    use rve_miracle::MiracleError;
    match error {
        MiracleError::Cancelled => AgentError::new(ErrorCode::Cancelled, error),
        MiracleError::OutputExists(_) | MiracleError::OutputNotEmpty(_) => {
            AgentError::new(ErrorCode::Conflict, error)
        }
        MiracleError::PathEscape(_) => AgentError::new(ErrorCode::UnsafePath, error),
        MiracleError::LayerLimit { .. } => AgentError::new(ErrorCode::Capacity, error),
        MiracleError::Project(error) => AgentError::from(error),
        MiracleError::Render(error) => AgentError::new(ErrorCode::Render, error),
        MiracleError::Json(error) => AgentError::new(ErrorCode::InvalidScene, error),
        MiracleError::Io(error) => AgentError::from(error),
        MiracleError::Png(error) => AgentError::new(ErrorCode::Internal, error),
        MiracleError::LayerNotFound(_)
        | MiracleError::LayerHasNoCamera(_)
        | MiracleError::FrameOutsideScene { .. }
        | MiracleError::Scene(_) => AgentError::new(ErrorCode::InvalidRequest, error),
    }
}

fn lock_cancellable<'a, T>(
    mutex: &'a Mutex<T>,
    cancelled: &impl Fn() -> bool,
) -> Result<MutexGuard<'a, T>, AgentError> {
    loop {
        if cancelled() {
            return Err(AgentError::new(ErrorCode::Cancelled, "operation cancelled"));
        }
        match mutex.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(AgentError::new(ErrorCode::Internal, "engine lock poisoned"));
            }
        }
    }
}

fn source_storage_hash(
    envelope: &rve_project::style::RecipeSourceEnvelope,
) -> Result<String, AgentError> {
    struct HashSink {
        hash: blake3::Hasher,
        remaining: usize,
    }
    impl std::io::Write for HashSink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.remaining {
                return Err(std::io::Error::other("source exceeds byte limit"));
            }
            self.remaining -= bytes.len();
            self.hash.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // Hash the same bounded canonical representation used by the immutable store.
    let mut sink = HashSink {
        hash: blake3::Hasher::new(),
        remaining: rve_project::style::MAX_SOURCE_BYTES,
    };
    serde_json::to_writer(&mut sink, envelope)
        .map_err(|_| AgentError::new(ErrorCode::Capacity, "recipe source exceeds byte limit"))?;
    Ok(sink.hash.finalize().to_hex().to_string())
}

pub struct Engine {
    root: PathBuf,
    limits: AgentLimits,
    registry: Registry,
    envelope_cache: Arc<EnvelopeCache>,
    operations: Mutex<()>,
    render_lane: Arc<Mutex<()>>,
}

pub(crate) struct Snapshot {
    // Struct fields drop in declaration order: release payloads before releasing their byte lease.
    pub(crate) project: Project,
    pub(crate) lease: SnapshotLease,
}

impl Engine {
    pub fn open(root: &Path, limits: AgentLimits) -> Result<Self, AgentError> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(AgentError::new(
                ErrorCode::UnsafePath,
                "engine root must be a directory",
            ));
        }
        let render_lane = Arc::new(Mutex::new(()));
        let registry = Registry::open(&root, limits.clone(), render_lane.clone())?;
        // Retained envelope stages have a separate fixed 64 MiB / eight-entry budget per engine.
        let envelope_cache = Arc::new(EnvelopeCache::new(64 * 1024 * 1024, 8)?);
        Ok(Self {
            root,
            limits,
            registry,
            envelope_cache,
            operations: Mutex::new(()),
            render_lane,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dispatch(
        &self,
        operation: &str,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, AgentError> {
        // Decode the same typed operations without interpreting code or commands.
        macro_rules! call {
            ($method:ident, $request:ty) => {{
                let request: $request = serde_json::from_value(arguments)
                    .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
                serde_json::to_value(self.$method(request)?)
                    .map_err(|error| AgentError::new(ErrorCode::Internal, error))
            }};
        }
        match operation {
            "create_project" => call!(create_project, CreateProject),
            "inspect_project" => call!(inspect_project_view, InspectProject),
            "validate_project" => call!(validate_project, ProjectRequest),
            "list_styles" => call!(list_styles_view, ListStyles),
            "add_scene" => call!(add_scene_view, AddSceneView),
            "update_scene" => call!(update_scene, UpdateScene),
            "add_layer" => call!(add_layer, AddLayer),
            "edit_scene" => call!(edit_scene, EditScene),
            "scene_info" => call!(scene_info, ProjectRequest),
            "export_subtitles" => call!(export_subtitles, ExportSubtitles),
            "save_scene_version" => call!(save_scene_version, ProjectRequest),
            "list_scene_versions" => call!(list_scene_versions, ProjectRequest),
            "restore_scene_version" => call!(restore_scene_version, RestoreSceneVersion),
            "package_project" => call!(package_project, PackageProject),
            "add_animation" => call!(add_animation, AddAnimation),
            "apply_effect" => call!(apply_effect, ApplyEffect),
            "apply_style" => call!(apply_style_view, ApplyStyleView),
            "preview_frame" => call!(preview_frame, PreviewFrame),
            "render_video" => call!(render_video, RenderVideo),
            "get_render_status" => call!(get_render_status, JobRequest),
            "cancel_render" => call!(cancel_render, JobRequest),
            "compile_motion" => call!(compile_motion, CompileMotion),
            "compile_storyboard" => call!(compile_storyboard, CompileStoryboard),
            "inspect_miracle" => call!(inspect_miracle, InspectMiracle),
            "decompose_miracle" => call!(decompose_miracle, DecomposeMiracle),
            "apply_miracle_edit" => call!(apply_miracle_edit, ApplyMiracleEdit),
            _ => Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "unknown shared operation",
            )),
        }
    }

    /// Compile a deterministic storyboard IR into a root-relative Scene18 file.
    pub fn compile_storyboard(
        &self,
        request: CompileStoryboard,
    ) -> Result<StoryboardCompilation, AgentError> {
        let _operation = lock(&self.operations)?;
        let output = self.path(&request.output, false)?;
        let storyboard: rve_compose::storyboard::Storyboard =
            serde_json::from_value(request.storyboard)
                .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
        let font = request
            .font
            .unwrap_or_else(|| "assets/NotoSans-Regular.ttf".into());
        let family = request.family.unwrap_or_else(|| "Noto Sans".into());
        let film = storyboard
            .compile(
                request.width.unwrap_or(1920),
                request.height.unwrap_or(1080),
                request.fps.unwrap_or(60),
                rve_compose::Font::new("sans", font, family),
            )
            .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
        let mut document = film
            .compile()
            .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
        // The frozen storyboard protocol publishes Scene18 documents.
        document["schema_version"] = serde_json::json!(18);
        let bytes = serde_json::to_vec_pretty(&document)
            .map_err(|error| AgentError::new(ErrorCode::Internal, error))?;
        fs::write(&output, bytes)?;
        let layer_count = document["layers"].as_array().map_or(0, Vec::len);
        let duration_frames = document["duration_frames"]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0);
        Ok(StoryboardCompilation {
            scene: self.relative(&output)?,
            duration_frames,
            shots: storyboard.shots.len(),
            layer_count,
            schema_version: 18,
            diagnostics: storyboard
                .diagnostics()
                .into_iter()
                .map(|diagnostic| diagnostic.message)
                .collect(),
        })
    }

    /// Compile a compact motion composition into a root-relative Scene24 file.
    pub fn compile_motion(&self, request: CompileMotion) -> Result<MotionCompilation, AgentError> {
        let _operation = lock(&self.operations)?;
        let output = self.path(&request.output, false)?;
        let composition: rve_motion::Composition = serde_json::from_value(request.composition)
            .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
        let (document, summary) =
            rve_motion::compile_frozen_agent_with_base(&composition, &self.root)
                .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error))?;
        let bytes = serde_json::to_vec_pretty(&document)
            .map_err(|error| AgentError::new(ErrorCode::Internal, error))?;
        fs::write(&output, bytes)?;
        Ok(MotionCompilation {
            scene: self.relative(&output)?,
            duration_frames: summary.duration_frames,
            scene_count: summary.scene_count,
            layer_count: summary.layer_count,
            keyframe_count: summary.keyframe_count,
            diagnostics: summary
                .diagnostics
                .into_iter()
                .map(|diagnostic| {
                    format!(
                        "{}:{}: {}",
                        diagnostic.severity, diagnostic.code, diagnostic.message
                    )
                })
                .collect(),
        })
    }

    /// Inspect Miracle layer metadata without rendering or writing artifacts.
    pub fn inspect_miracle(
        &self,
        request: InspectMiracle,
    ) -> Result<MiracleInspection, AgentError> {
        let snapshot = self.capture_current_scene(&request.scene)?;
        let analysis =
            rve_miracle::analyze(&snapshot.project, request.frame).map_err(miracle_error)?;
        if analysis.manifest.layers.len() > request.max_layers {
            return Err(AgentError::new(
                ErrorCode::Capacity,
                format!(
                    "miracle layer limit {} exceeded by {}",
                    request.max_layers,
                    analysis.manifest.layers.len()
                ),
            ));
        }
        Ok(MiracleInspection {
            manifest: analysis.manifest,
            occurrence_count: analysis.occurrences.len(),
        })
    }

    pub fn decompose_miracle(
        &self,
        request: DecomposeMiracle,
    ) -> Result<MiracleBundleSummary, AgentError> {
        self.decompose_miracle_cancellable(request, || false)
    }

    /// Render and write a verified layer/depth bundle. The target directory is
    /// never overwritten and the engine's render lane is shared with exports.
    pub fn decompose_miracle_cancellable(
        &self,
        request: DecomposeMiracle,
        cancelled: impl Fn() -> bool,
    ) -> Result<MiracleBundleSummary, AgentError> {
        let _operation = lock(&self.operations)?;
        let _lane = self.render_lane.try_lock().map_err(|error| match error {
            std::sync::TryLockError::WouldBlock => {
                AgentError::new(ErrorCode::Busy, "another render or decomposition is active")
            }
            std::sync::TryLockError::Poisoned(_) => {
                AgentError::new(ErrorCode::Internal, "render lane poisoned")
            }
        })?;
        let snapshot = self.capture_current_scene(&request.scene)?;
        let output = self.path(&request.output, false)?;
        if output.exists() {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "miracle output directory already exists",
            ));
        }
        rve_project::prepare_public_parent(&output)?;
        if request.alpha_threshold == 0 {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "miracle alpha threshold must be at least 1",
            ));
        }
        let options = rve_miracle::MiracleOptions {
            backend: request.backend.into(),
            limits: rve_miracle::MiracleLimits {
                max_layers: request.max_layers,
                max_pixels: request.max_pixels,
                alpha_threshold: request.alpha_threshold,
            },
        };
        let decomposition = rve_miracle::decompose_cancellable(
            &snapshot.project,
            request.frame,
            &options,
            &cancelled,
        )
        .map_err(miracle_error)?;
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "miracle decomposition cancelled",
            ));
        }
        let bundle =
            rve_miracle::write_bundle(&decomposition, &output, false).map_err(miracle_error)?;
        Ok(MiracleBundleSummary {
            output: self.relative(&bundle.root)?,
            manifest: self.relative(&bundle.manifest_path)?,
            composite: self.relative(&bundle.composite_path)?,
            depth: self.relative(&bundle.depth_path)?,
            layers: bundle
                .layer_paths
                .iter()
                .map(|path| self.relative(path))
                .collect::<Result<Vec<_>, _>>()?,
            frame: decomposition.manifest.frame,
            width: decomposition.manifest.width,
            height: decomposition.manifest.height,
            layer_count: decomposition.manifest.layers.len(),
            active_layer_count: decomposition
                .manifest
                .layers
                .iter()
                .filter(|layer| layer.active_at_frame)
                .count(),
            captured_layers: decomposition.captures.len(),
            near: decomposition.near,
            far: decomposition.far,
            backend: format!("{:?}", decomposition.backend).to_lowercase(),
        })
    }

    /// Apply deterministic local edits and publish a sibling scene file.
    pub fn apply_miracle_edit(
        &self,
        request: ApplyMiracleEdit,
    ) -> Result<MiracleEditResult, AgentError> {
        let _operation = lock(&self.operations)?;
        let snapshot = self.capture_current_scene(&request.scene)?;
        let project = &snapshot.project;
        if project.content_hash != request.expected_hash {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "project changed; inspect again and supply its current content_hash",
            ));
        }
        let output = self.path(&request.output, false)?;
        if output.exists() {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "miracle edit output already exists",
            ));
        }
        let source_parent = project
            .scene_path
            .parent()
            .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "scene has no parent"))?;
        let output_parent = output
            .parent()
            .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "output has no parent"))?;
        if source_parent != output_parent {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "miracle edit output must be a sibling of the source scene",
            ));
        }
        let candidate =
            rve_miracle::apply_edits(&project.scene, &request.plan).map_err(miracle_error)?;
        rve_project::validate_inputs(&candidate, &project.root)?;
        let bytes = serde_json::to_vec_pretty(&candidate)?;
        rve_project::prepare_public_parent(&output)?;
        rve_project::atomic_write_new(&output, &bytes)?;
        let updated = Project::open(&output)?;
        Ok(MiracleEditResult {
            output: self.relative(&output)?,
            schema_version: updated.scene.schema_version,
            source_content_hash: project.content_hash.clone(),
            content_hash: updated.content_hash,
            changed: candidate != project.scene,
            operations: request.plan.edits.len(),
        })
    }

    fn capture_current_scene(&self, relative: &Path) -> Result<Snapshot, AgentError> {
        let path = self.path(relative, true)?;
        let mut lease = self.registry.reserve_snapshot()?;
        let project = Project::open_with_envelope_cache_cancellable(
            &path,
            &ResourceLimits::default(),
            rve_render::kernels::TrustedKernelRegistry::builtin(),
            Some(self.envelope_cache.clone()),
            &mut || false,
        )?;
        lease.shrink(snapshot_bytes(&project)?)?;
        Ok(Snapshot { project, lease })
    }

    pub fn create_project(&self, request: CreateProject) -> Result<ProjectInfo, AgentError> {
        let _operation = lock(&self.operations)?;
        let destination = self.path(&request.directory, false)?;
        let scene = rve_project::create_agent_project(&destination, &request.style)?;
        self.inspect_project(ProjectRequest {
            scene: self.relative(&scene)?,
        })
    }

    pub fn inspect_project(&self, request: ProjectRequest) -> Result<ProjectInfo, AgentError> {
        let snapshot = self.capture(&request.scene)?;
        self.info(&snapshot.project)
    }

    pub fn inspect_project_view(
        &self,
        request: InspectProject,
    ) -> Result<ProjectInspection, AgentError> {
        self.inspect_project_view_cancellable(request, || false)
    }

    /// Stop bounded audio admission when the inspection request is abandoned.
    pub fn inspect_project_view_cancellable(
        &self,
        request: InspectProject,
        cancelled: impl Fn() -> bool,
    ) -> Result<ProjectInspection, AgentError> {
        if let Some(hash) = &request.recipe_storage_hash {
            // Only canonical lowercase content hashes select an existing source.
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "invalid recipe storage hash",
                ));
            }
        }
        if let Some(options) = &request.audio_analysis {
            // Reject invalid work budgets before opening the project or staging audio.
            if !(1..=100_000_000).contains(&options.max_samples)
                || !(16..=65_536).contains(&options.fft_size)
                || !options.fft_size.is_power_of_two()
            {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "invalid audio analysis budget or FFT size",
                ));
            }
        }
        let snapshot = self.capture_cancellable(&request.scene, &cancelled)?;
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "inspection cancelled",
            ));
        }
        // Count the borrowed immutable document before cloning it or allocating response JSON.
        if request.include_document {
            let mut budget = InspectionBudget(MAX_INSPECTION_DOCUMENT_BYTES);
            serde_json::to_writer(&mut budget, &snapshot.project.scene).map_err(|error| {
                AgentError::new(
                    if error.is_io() { ErrorCode::Capacity } else { ErrorCode::Internal },
                    "inspection document exceeds 1 MiB; use CLI or the local scene file for larger documents",
                )
            })?;
        }
        let recipe_source = if let Some(hash) = request.recipe_storage_hash {
            // Never create a namespace while inspecting; each scene uses its own project parent.
            let store =
                rve_project::style::RecipeSourceStore::open_existing(&snapshot.project.root)?
                    .ok_or_else(|| {
                        AgentError::new(ErrorCode::NotFound, "recipe source not found")
                    })?;
            let source = store
                .load_envelope_cancellable(&hash, &cancelled)?
                .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "recipe source not found"))?;
            let mut budget = InspectionBudget(MAX_INSPECTION_DOCUMENT_BYTES);
            serde_json::to_writer(&mut budget, &source).map_err(|error| {
                AgentError::new(
                    if error.is_io() {
                        ErrorCode::Capacity
                    } else {
                        ErrorCode::Internal
                    },
                    "recipe source exceeds inspection byte budget",
                )
            })?;
            Some(RecipeSourceInspection {
                storage_hash: hash,
                source,
            })
        } else {
            None
        };
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "inspection cancelled",
            ));
        }
        let audio_analysis = if let Some(options) = request.audio_analysis {
            if snapshot.project.scene.audio.is_none() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "scene has no root audio timeline",
                ));
            }
            let mut source = snapshot
                .project
                .audio_inputs
                .timeline_source_cancellable(&snapshot.project.scene, &cancelled)?;
            let total = source.total_samples();
            Some(
                audio_analysis::analyze_cancellable(
                    &mut source,
                    total,
                    options.max_samples,
                    options.fft_size,
                    &mut || cancelled(),
                )
                .map_err(|error| {
                    AgentError::new(
                        if matches!(error, rve_audio::AudioError::Cancelled) {
                            ErrorCode::Cancelled
                        } else {
                            ErrorCode::InvalidScene
                        },
                        error,
                    )
                })?,
            )
        } else {
            None
        };
        Ok(ProjectInspection {
            project: self.info(&snapshot.project)?,
            document: request
                .include_document
                .then(|| snapshot.project.scene.clone()),
            audio_analysis,
            recipe_source,
        })
    }

    pub fn validate_project(
        &self,
        request: ProjectRequest,
    ) -> Result<ValidationReport, AgentError> {
        // Invalid syntax/resources return typed errors; a successful report always means valid.
        Ok(ValidationReport {
            valid: true,
            project: self.inspect_project(request)?,
        })
    }

    pub fn list_styles(&self) -> Result<Vec<Style>, AgentError> {
        Ok(rve_project::styles()?.into_iter().map(Into::into).collect())
    }

    pub fn list_styles_view(&self, request: ListStyles) -> Result<ListStylesResult, AgentError> {
        match request.catalogue_version {
            None => self.list_styles().map(ListStylesResult::Legacy),
            Some(CatalogueVersion::V2) => Ok(ListStylesResult::CatalogueV2(
                rve_project::style::catalogue::catalogue_v2()?,
            )),
        }
    }

    pub fn add_scene(&self, request: AddScene) -> Result<ProjectInfo, AgentError> {
        let _operation = lock(&self.operations)?;
        let path = self.path(&request.scene, false)?;
        self.validate_document(&request.document, &path)?;
        rve_project::atomic_write_new(&path, &serde_json::to_vec_pretty(&request.document)?)?;
        self.inspect_project(ProjectRequest {
            scene: request.scene,
        })
    }

    pub fn add_scene_view(&self, request: AddSceneView) -> Result<AddedScene, AgentError> {
        self.add_scene_view_cancellable(request, || false)
    }

    /// Create a new scene from one typed input; never replace an existing file.
    pub fn add_scene_view_cancellable(
        &self,
        request: AddSceneView,
        cancelled: impl Fn() -> bool,
    ) -> Result<AddedScene, AgentError> {
        match (request.document, request.recipe) {
            (Some(document), None) => {
                if request.persist_source || request.managed {
                    return Err(AgentError::new(
                        ErrorCode::InvalidRequest,
                        "persist_source and managed require a recipe",
                    ));
                }
                if cancelled() {
                    return Err(AgentError::new(
                        ErrorCode::Cancelled,
                        "scene creation cancelled",
                    ));
                }
                Ok(AddedScene {
                    project: self.add_scene(AddScene {
                        scene: request.scene,
                        document,
                    })?,
                    recipe: None,
                    storage_hash: None,
                })
            }
            (None, Some(recipe)) => self.add_recipe_scene(
                request.scene,
                recipe,
                request.persist_source,
                request.managed,
                &cancelled,
            ),
            _ => Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "provide exactly one of document or recipe",
            )),
        }
    }

    fn add_recipe_scene(
        &self,
        relative: PathBuf,
        mut recipe: RecipeBuild,
        persist_source: bool,
        managed: bool,
        cancelled: &impl Fn() -> bool,
    ) -> Result<AddedScene, AgentError> {
        use rve_project::style::{self, LiquidTimingInput, TimingSource};
        let _operation = lock_cancellable(&self.operations, cancelled)?;
        let path = self.path(&relative, false)?;
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "recipe compilation cancelled",
            ));
        }
        // Temporarily move liquid overlays without cloning the potentially large input graph.
        let liquid = match (recipe.liquid_timing.take(), recipe.liquid_timing_v2.take()) {
            (Some(_), Some(_)) => {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "choose one liquid timing version",
                ));
            }
            (Some(value), None) => Some(LiquidTimingInput::V1(value)),
            (None, Some(value)) => Some(LiquidTimingInput::V2(value)),
            (None, None) => None,
        };
        let timing = match (recipe.timing.as_ref(), liquid.as_ref()) {
            (None, None) => TimingSource::None,
            (Some(vector), None) => TimingSource::Vector(vector),
            (None, Some(LiquidTimingInput::V1(value))) => TimingSource::Liquid(value),
            (None, Some(LiquidTimingInput::V2(value))) => TimingSource::LiquidV2(value),
            (Some(vector), Some(liquid)) => TimingSource::Combined(vector, liquid),
        };
        let error = |error: style::RecipeError| {
            let code = if matches!(error, style::RecipeError::Limit { .. }) {
                ErrorCode::Capacity
            } else {
                ErrorCode::InvalidRequest
            };
            AgentError::new(code, error)
        };
        let (scene, provenance) = if let Some(boil) = &recipe.boil {
            let result = style::compile_with_boil_and_timing(
                &recipe.definition,
                &recipe.request,
                boil,
                timing,
            )
            .map_err(error)?;
            let receipt = result.receipt();
            (
                result.scene,
                RecipeProvenance::Boil {
                    receipt,
                    diagnostics: result.diagnostics,
                },
            )
        } else {
            let (result, timing_hash) = match timing {
                TimingSource::None => (
                    style::compile(&recipe.definition, &recipe.request).map_err(error)?,
                    None,
                ),
                TimingSource::Vector(value) => {
                    let result =
                        style::compile_with_timing(&recipe.definition, &recipe.request, value)
                            .map_err(error)?;
                    (result.result, Some(result.timing_source_hash))
                }
                TimingSource::Liquid(value) => {
                    let result = style::compile_with_liquid_timing(
                        &recipe.definition,
                        &recipe.request,
                        value,
                    )
                    .map_err(error)?;
                    (result.result, Some(result.timing_source_hash))
                }
                TimingSource::LiquidV2(value) => {
                    let result = style::compile_with_liquid_timing_v2(
                        &recipe.definition,
                        &recipe.request,
                        value,
                    )
                    .map_err(error)?;
                    (result.result, Some(result.timing_source_hash))
                }
                TimingSource::Combined(vector, liquid) => {
                    let result = style::compile_with_combined_timing(
                        &recipe.definition,
                        &recipe.request,
                        vector,
                        liquid,
                    )
                    .map_err(error)?;
                    (result.result, Some(result.timing_source_hash))
                }
            };
            (
                result.scene,
                RecipeProvenance::Compiler1 {
                    receipt: result.receipt,
                    timing_source_hash: timing_hash,
                    diagnostics: result.diagnostics,
                },
            )
        };
        // Bound returned receipt and caller-controlled metadata before any output publication.
        let mut budget = InspectionBudget(256 * 1024);
        serde_json::to_writer(&mut budget, &(&provenance, &scene.name, &relative)).map_err(
            |_| {
                AgentError::new(
                    ErrorCode::Capacity,
                    "recipe result exceeds 256 KiB response budget",
                )
            },
        )?;
        if persist_source || managed {
            // The optional storage identity is a fixed 64-byte lowercase BLAKE3 hash.
            serde_json::to_writer(&mut budget, &"0".repeat(64)).map_err(|_| {
                AgentError::new(
                    ErrorCode::Capacity,
                    "recipe result exceeds 256 KiB response budget",
                )
            })?;
        }
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "recipe compilation cancelled",
            ));
        }
        // Preserve all overlays before hashing the versioned source envelope.
        let envelope = if persist_source || managed {
            match liquid {
                Some(LiquidTimingInput::V1(value)) => recipe.liquid_timing = Some(value),
                Some(LiquidTimingInput::V2(value)) => recipe.liquid_timing_v2 = Some(value),
                None => {}
            }
            Some(style::RecipeSourceEnvelope::compiler1(recipe))
        } else {
            None
        };
        let expected_storage_hash = envelope.as_ref().map(source_storage_hash).transpose()?;
        #[cfg(unix)]
        let scene = if managed {
            style::compile_managed_scene(
                envelope.as_ref().expect("managed requires source"),
                expected_storage_hash
                    .as_deref()
                    .expect("managed requires source hash"),
            )
            .map_err(managed_error)?
        } else {
            scene
        };
        #[cfg(not(unix))]
        if managed {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "managed recipes are unavailable on this platform",
            ));
        }
        self.validate_document_cancellable(&scene, &path, cancelled)?;
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "recipe validation cancelled",
            ));
        }
        let storage_hash = if let Some(envelope) = envelope {
            // Publish the immutable source first. A later failure may leave a valid orphan.
            let parent = path.parent().ok_or_else(|| {
                AgentError::new(ErrorCode::UnsafePath, "scene output has no parent")
            })?;
            if path.try_exists()? {
                return Err(AgentError::new(
                    ErrorCode::Conflict,
                    "scene output already exists",
                ));
            }
            let store = style::RecipeSourceStore::new(parent)?;
            let hash = store.store_envelope_cancellable(&envelope, cancelled)?;
            if expected_storage_hash.as_deref() != Some(hash.as_str()) {
                return Err(AgentError::new(
                    ErrorCode::Internal,
                    "stored source hash changed",
                ));
            }
            if cancelled() {
                return Err(AgentError::new(
                    ErrorCode::Cancelled,
                    "recipe publication cancelled",
                ));
            }
            Some(hash)
        } else {
            None
        };
        rve_project::atomic_write_new(&path, &serde_json::to_vec_pretty(&scene)?)?;
        let project = self.inspect_project(ProjectRequest { scene: relative })?;
        Ok(AddedScene {
            project,
            recipe: Some(provenance),
            storage_hash,
        })
    }

    pub fn update_scene(&self, request: UpdateScene) -> Result<ProjectInfo, AgentError> {
        self.mutate(&request.scene, &request.expected_hash, move |scene| {
            *scene = request.document;
            Ok(())
        })
    }

    pub fn add_layer(&self, request: AddLayer) -> Result<ProjectInfo, AgentError> {
        self.mutate(&request.scene, &request.expected_hash, move |scene| {
            layers_mut(scene, request.composition.as_deref())?.push(request.layer);
            Ok(())
        })
    }

    /// Apply the CLI's ordered edit operations as one transaction on the existing scene file.
    pub fn edit_scene(&self, request: EditScene) -> Result<ProjectInfo, AgentError> {
        use rve_project::scene_edit::{
            EDIT_REQUEST_VERSION, apply_edit_operations, parse_edit_request,
        };
        // Reuse the CLI's bounded exact decoder so both adapters accept identical requests.
        let bytes = serde_json::to_vec(&serde_json::json!({
            "version": EDIT_REQUEST_VERSION,
            "operations": request.operations,
        }))?;
        let edit = parse_edit_request(&bytes)?;
        self.mutate_scoped(&request.scene, &request.expected_hash, true, move |scene| {
            *scene = apply_edit_operations(scene, &edit)?;
            Ok(())
        })
    }

    /// Identity of a scene at any supported schema version, for the current-schema tools.
    pub fn scene_info(&self, request: ProjectRequest) -> Result<ProjectInfo, AgentError> {
        self.current_info(&request.scene)
    }

    pub fn export_subtitles(&self, request: ExportSubtitles) -> Result<SubtitleExport, AgentError> {
        use rve_project::subtitle_cues::{SubtitleFormat as Format, export_subtitle_cues};
        let snapshot = self.capture_cancellable_with_scope(&request.scene, || false, true, None)?;
        let scene = &snapshot.project.scene;
        let format = match request.format {
            SubtitleFormat::Srt => Format::Srt,
            SubtitleFormat::Vtt => Format::Vtt,
        };
        Ok(SubtitleExport {
            text: export_subtitle_cues(scene, format)?,
            cues: scene
                .audio
                .as_ref()
                .map_or(0, |audio| audio.word_cues.len()),
            content_hash: snapshot.project.content_hash.clone(),
        })
    }

    /// Write the CLI's `package-captured` declared-input archive without extras.
    // ponytail: v1 scope only; extras and managed sources stay CLI flags until an MCP client needs them.
    pub fn package_project(&self, request: PackageProject) -> Result<PackagedProject, AgentError> {
        use rve_project::project_package::{
            CapturedPackageOptions, prepare_captured_declared_inputs,
        };
        let _operation = lock(&self.operations)?;
        let output = self.path(&request.output, false)?;
        let snapshot = self.capture_cancellable_with_scope(&request.scene, || false, true, None)?;
        let project = &snapshot.project;
        let bytes = prepare_captured_declared_inputs(
            project,
            project.scene.clone(),
            &output,
            &ResourceLimits::default(),
            &CapturedPackageOptions {
                archive_byte_budget: request.max_bytes,
                extras: None,
                managed_source_budget: None,
            },
            || false,
        )?
        .publish()?;
        Ok(PackagedProject {
            output: request.output,
            bytes,
            content_hash: project.content_hash.clone(),
            format: "RVEDECL1".into(),
        })
    }

    /// Copy the scene file into its reserved version store; the scene is not changed.
    pub fn save_scene_version(
        &self,
        request: ProjectRequest,
    ) -> Result<SceneVersionInfo, AgentError> {
        let _operation = lock(&self.operations)?;
        let path = self.path(&request.scene, true)?;
        let saved =
            rve_project::versions::save_version(&path, ResourceLimits::default().max_scene_bytes)?;
        Ok(SceneVersionInfo {
            id: saved.id,
            bytes: saved.bytes,
        })
    }

    pub fn list_scene_versions(
        &self,
        request: ProjectRequest,
    ) -> Result<SceneVersionList, AgentError> {
        let path = self.path(&request.scene, true)?;
        Ok(SceneVersionList {
            versions: rve_project::versions::list_versions(&path)?
                .into_iter()
                .map(|version| SceneVersionInfo {
                    id: version.id,
                    bytes: version.bytes,
                })
                .collect(),
        })
    }

    /// Replace the scene with a saved version under the hash guard and full validation.
    pub fn restore_scene_version(
        &self,
        request: RestoreSceneVersion,
    ) -> Result<ProjectInfo, AgentError> {
        let limit = ResourceLimits::default().max_scene_bytes;
        let path = self.path(&request.scene, true)?;
        let bytes = rve_project::versions::read_version(&path, &request.id, limit)?;
        let restored = rve_scene::parse_scene_bytes_with_limit(&bytes, limit)
            .map_err(|error| AgentError::new(ErrorCode::InvalidScene, error))?;
        self.mutate_scoped(&request.scene, &request.expected_hash, true, move |scene| {
            *scene = restored;
            Ok(())
        })
    }

    pub fn add_animation(&self, request: AddAnimation) -> Result<ProjectInfo, AgentError> {
        self.mutate(&request.scene, &request.expected_hash, move |scene| {
            layer_mut(scene, request.composition.as_deref(), &request.layer_id)?
                .animations
                .push(request.animation);
            Ok(())
        })
    }

    pub fn apply_effect(&self, request: ApplyEffect) -> Result<ProjectInfo, AgentError> {
        self.mutate(&request.scene, &request.expected_hash, move |scene| {
            layer_mut(scene, request.composition.as_deref(), &request.layer_id)?
                .effects
                .push(request.effect);
            Ok(())
        })
    }

    pub fn apply_style(&self, request: ApplyStyle) -> Result<ProjectInfo, AgentError> {
        self.mutate(&request.scene, &request.expected_hash, move |scene| {
            rve_project::apply_style(scene, &request.style)?;
            Ok(())
        })
    }

    /// Dispatch legacy palette changes or explicitly managed whole-scene authoring.
    pub fn apply_style_view(&self, request: ApplyStyleView) -> Result<ProjectInfo, AgentError> {
        self.apply_style_view_cancellable(request, || false)
    }

    pub fn apply_style_view_cancellable(
        &self,
        request: ApplyStyleView,
        cancelled: impl Fn() -> bool,
    ) -> Result<ProjectInfo, AgentError> {
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "style request cancelled",
            ));
        }
        match request {
            ApplyStyleView::Legacy(request) => self.apply_style(request),
            ApplyStyleView::Managed(request) => self.apply_managed_style(*request, &cancelled),
            ApplyStyleView::Instances(request) => self.apply_managed_instance(*request, &cancelled),
        }
    }

    fn apply_managed_instance(
        &self,
        request: ManagedInstanceRequest,
        cancelled: &impl Fn() -> bool,
    ) -> Result<ProjectInfo, AgentError> {
        if request.authoring_version != 2 {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "unsupported instance authoring version",
            ));
        }
        #[cfg(not(unix))]
        {
            let _ = (request, cancelled);
            Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "managed instances are unavailable on this platform",
            ))
        }
        #[cfg(unix)]
        {
            use rve_project::style::{
                self, ManagedInstanceError, RecipeSourceEnvelope, RecipeSourceStore,
            };
            let convert = |error| match error {
                ManagedInstanceError::Recipe(error) => managed_error(error),
                ManagedInstanceError::Conflict(message) => {
                    AgentError::new(ErrorCode::Conflict, message)
                }
                ManagedInstanceError::InvalidScene => {
                    AgentError::new(ErrorCode::InvalidScene, "invalid managed instance scene")
                }
            };
            let _operation = lock_cancellable(&self.operations, cancelled)?;
            let path = self.path(&request.scene, true)?;
            let parent = path
                .parent()
                .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "scene has no parent"))?;
            // The same cooperative lease protects capture, validation and atomic replacement.
            let _writer = rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
                .ok_or_else(|| {
                    AgentError::new(ErrorCode::Busy, "another scene writer is active")
                })?;
            let snapshot = self.capture_cancellable(&request.scene, cancelled)?;
            if snapshot.project.content_hash != request.expected_hash {
                return Err(AgentError::new(
                    ErrorCode::Conflict,
                    "project changed; inspect again",
                ));
            }
            let current = &snapshot.project.scene;
            let mut pending_source = None;
            let document = match request.authoring {
                ManagedInstanceAction::AttachInstance { recipe } => {
                    let source = RecipeSourceEnvelope::compiler1(*recipe);
                    let hash = source_storage_hash(&source)?;
                    let next =
                        style::attach_managed_instance(current, &source, &hash).map_err(convert)?;
                    pending_source = Some((source, hash));
                    next
                }
                ManagedInstanceAction::ComposeInstance {
                    instance_id,
                    recipe,
                } => {
                    let record = current
                        .authoring_instances
                        .iter()
                        .find(|record| record.instance_id == instance_id)
                        .ok_or_else(|| {
                            AgentError::new(ErrorCode::Conflict, "managed instance not found")
                        })?;
                    let store = RecipeSourceStore::open_existing(parent)?.ok_or_else(|| {
                        AgentError::new(ErrorCode::NotFound, "recipe source not found")
                    })?;
                    let old = store
                        .load_envelope_cancellable(&record.storage_hash, cancelled)?
                        .ok_or_else(|| {
                            AgentError::new(ErrorCode::NotFound, "recipe source not found")
                        })?;
                    // A stale or forged record must never redirect this request to another instance.
                    if old.recipe.request.instance_id != instance_id
                        || recipe.request.instance_id != instance_id
                    {
                        return Err(AgentError::new(
                            ErrorCode::Conflict,
                            "source or replacement does not match the selected instance",
                        ));
                    }
                    let source = RecipeSourceEnvelope::compiler1(*recipe);
                    let hash = source_storage_hash(&source)?;
                    let next = style::recompose_managed_instance(
                        current,
                        &instance_id,
                        &old,
                        &record.storage_hash,
                        &source,
                        &hash,
                    )
                    .map_err(convert)?;
                    pending_source = Some((source, hash));
                    next
                }
                // Detach does not read source bytes and leaves the owned graph untouched.
                ManagedInstanceAction::DetachInstance { instance_id } => {
                    style::detach_managed_instance(current, &instance_id).map_err(convert)?
                }
            };
            drop(snapshot);
            if cancelled() {
                return Err(AgentError::new(
                    ErrorCode::Cancelled,
                    "style request cancelled",
                ));
            }
            serde_json::to_writer(
                &mut InspectionBudget(256 * 1024),
                &(&document.name, &request.scene),
            )
            .map_err(|_| {
                AgentError::new(
                    ErrorCode::Capacity,
                    "managed result exceeds 256 KiB response budget",
                )
            })?;
            self.validate_document_cancellable(&document, &path, cancelled)?;
            let snapshot = self.capture_cancellable(&request.scene, cancelled)?;
            let observed_hash = snapshot.project.content_hash.clone();
            drop(snapshot);
            if observed_hash != request.expected_hash {
                return Err(AgentError::new(
                    ErrorCode::Conflict,
                    "project changed during mutation",
                ));
            }
            if let Some((source, expected)) = pending_source {
                // Publish immutable source first; later failure may leave a quota-counted orphan.
                let actual = RecipeSourceStore::new(parent)?
                    .store_envelope_cancellable(&source, cancelled)?;
                if actual != expected {
                    return Err(AgentError::new(
                        ErrorCode::Internal,
                        "stored source hash changed",
                    ));
                }
            }
            if cancelled() {
                return Err(AgentError::new(
                    ErrorCode::Cancelled,
                    "style request cancelled",
                ));
            }
            rve_project::atomic_write(&path, &serde_json::to_vec_pretty(&document)?)?;
            self.inspect_project(ProjectRequest {
                scene: request.scene,
            })
        }
    }

    fn apply_managed_style(
        &self,
        request: ManagedStyleRequest,
        cancelled: &impl Fn() -> bool,
    ) -> Result<ProjectInfo, AgentError> {
        if request.authoring_version != 1 {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "unsupported managed authoring version",
            ));
        }
        #[cfg(not(unix))]
        {
            let _ = (request, cancelled);
            Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "managed recipes are unavailable on this platform",
            ))
        }
        #[cfg(unix)]
        {
            use rve_project::style::{self, RecipeSourceEnvelope, RecipeSourceStore};
            let _operation = lock_cancellable(&self.operations, cancelled)?;
            let path = self.path(&request.scene, true)?;
            let parent = path
                .parent()
                .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "scene has no parent"))?;
            // Hold the cooperative writer lease from expected-hash capture through publication.
            let _writer = rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
                .ok_or_else(|| {
                    AgentError::new(ErrorCode::Busy, "another scene writer is active")
                })?;
            if cancelled() {
                return Err(AgentError::new(
                    ErrorCode::Cancelled,
                    "style request cancelled",
                ));
            }
            let snapshot = self.capture_cancellable(&request.scene, cancelled)?;
            if snapshot.project.content_hash != request.expected_hash {
                return Err(AgentError::new(
                    ErrorCode::Conflict,
                    "project changed; inspect again",
                ));
            }
            let current = &snapshot.project.scene;
            let mut pending_source: Option<(RecipeSourceEnvelope, String)> = None;
            let document = match request.authoring {
                ManagedStyleAction::Detach => {
                    style::detach_managed_scene(current).map_err(managed_error)?
                }
                ManagedStyleAction::Attach { storage_hash } => {
                    if current.authoring.is_some() {
                        return Err(AgentError::new(
                            ErrorCode::Conflict,
                            "scene already has authoring ownership",
                        ));
                    }
                    let store = RecipeSourceStore::open_existing(parent)?.ok_or_else(|| {
                        AgentError::new(ErrorCode::NotFound, "recipe source not found")
                    })?;
                    let source = store
                        .load_envelope_cancellable(&storage_hash, cancelled)?
                        .ok_or_else(|| {
                            AgentError::new(ErrorCode::NotFound, "recipe source not found")
                        })?;
                    let owned = style::compile_managed_scene(&source, &storage_hash)
                        .map_err(managed_error)?;
                    let mut normalized = current.clone();
                    normalized.schema_version = 17;
                    let mut expected = owned.clone();
                    expected.authoring = None;
                    // Byte equality preserves signed zeros and rejects every manual change.
                    if serde_json::to_vec(&normalized)? != serde_json::to_vec(&expected)? {
                        return Err(AgentError::new(
                            ErrorCode::Conflict,
                            "scene differs from source output",
                        ));
                    }
                    owned
                }
                ManagedStyleAction::Compose { recipe } => {
                    let old_hash = current
                        .authoring
                        .as_ref()
                        .ok_or_else(|| {
                            AgentError::new(ErrorCode::Conflict, "scene is not managed")
                        })?
                        .storage_hash
                        .clone();
                    let store = RecipeSourceStore::open_existing(parent)?.ok_or_else(|| {
                        AgentError::new(ErrorCode::NotFound, "recipe source not found")
                    })?;
                    let old = store
                        .load_envelope_cancellable(&old_hash, cancelled)?
                        .ok_or_else(|| {
                            AgentError::new(ErrorCode::NotFound, "recipe source not found")
                        })?;
                    let next = RecipeSourceEnvelope::compiler1(*recipe);
                    let next_hash = source_storage_hash(&next)?;
                    let prepared = style::prepare_managed_recompose(
                        current, &old, &old_hash, &next, &next_hash,
                    )
                    .map_err(managed_error)?;
                    pending_source = Some((next, next_hash));
                    prepared
                }
            };
            drop(snapshot);
            if cancelled() {
                return Err(AgentError::new(
                    ErrorCode::Cancelled,
                    "style request cancelled",
                ));
            }
            // Keep caller-controlled reply fields below the MCP prepublication response reserve.
            serde_json::to_writer(
                &mut InspectionBudget(256 * 1024),
                &(&document.name, &request.scene),
            )
            .map_err(|_| {
                AgentError::new(
                    ErrorCode::Capacity,
                    "managed result exceeds 256 KiB response budget",
                )
            })?;
            self.validate_document_cancellable(&document, &path, cancelled)?;
            // Recheck the captured project with the same cancellation token before publication.
            let current_snapshot = self.capture_cancellable(&request.scene, cancelled)?;
            let current = self.info(&current_snapshot.project)?;
            drop(current_snapshot);
            if current.content_hash != request.expected_hash {
                return Err(AgentError::new(
                    ErrorCode::Conflict,
                    "project changed during mutation",
                ));
            }
            if let Some((source, expected)) = pending_source {
                // Source-first publication can retain a harmless quota-counted orphan on failure.
                let actual = RecipeSourceStore::new(parent)?
                    .store_envelope_cancellable(&source, cancelled)?;
                if actual != expected {
                    return Err(AgentError::new(
                        ErrorCode::Internal,
                        "stored source hash changed",
                    ));
                }
            }
            if cancelled() {
                return Err(AgentError::new(
                    ErrorCode::Cancelled,
                    "style request cancelled",
                ));
            }
            #[cfg(test)]
            if lock(&FAIL_MANAGED_SCENE_PUBLICATION)?.as_ref() == Some(&path) {
                // Exercise the transaction boundary after source publication, before Scene replacement.
                return Err(AgentError::new(
                    ErrorCode::Internal,
                    "injected managed scene publication failure",
                ));
            }
            rve_project::atomic_write(&path, &serde_json::to_vec_pretty(&document)?)?;
            self.inspect_project(ProjectRequest {
                scene: request.scene,
            })
        }
    }

    pub fn preview_frame(&self, request: PreviewFrame) -> Result<PreviewResult, AgentError> {
        self.preview_frame_cancellable(request, || false)
    }

    /// Cancel admission and envelope analysis before publishing the preview destination.
    pub fn preview_frame_cancellable(
        &self,
        request: PreviewFrame,
        cancelled: impl Fn() -> bool,
    ) -> Result<PreviewResult, AgentError> {
        let check_cancel = || {
            if cancelled() {
                Err(AgentError::new(ErrorCode::Cancelled, "preview cancelled"))
            } else {
                Ok(())
            }
        };
        check_cancel()?;
        // Reject reserved source/output names before any filesystem lookup or input admission.
        validate_request_path(&request.scene)?;
        validate_request_path(&request.output)?;
        // Coordinate exclusive preview publication with job admission for the same destination.
        let _operation = loop {
            check_cancel()?;
            match self.operations.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(AgentError::new(ErrorCode::Internal, "engine lock poisoned"));
                }
            }
        };
        self.registry.check_output_available(&request.output)?;
        // Reject an occupied lane before Project::open can copy or validate large audio snapshots.
        let _lane = self.render_lane.try_lock().map_err(|error| match error {
            std::sync::TryLockError::WouldBlock => AgentError::new(
                ErrorCode::Busy,
                "render device is occupied; retry preview after the active export",
            ),
            std::sync::TryLockError::Poisoned(_) => {
                AgentError::new(ErrorCode::Internal, "render lane poisoned")
            }
        })?;
        let snapshot = self.capture_cancellable(&request.scene, &cancelled)?;
        let project = &snapshot.project;
        let output = self.path(&request.output, false)?;
        project.check_output(&output)?;
        if output.try_exists()? {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "preview destination exists",
            ));
        }
        if request.frame >= project.scene.duration_frames {
            return Err(render_error(rve_render::RenderError::FrameOutside {
                frame: request.frame,
                duration: project.scene.duration_frames,
            }));
        }
        // Prepare once with the request token; the renderer's subsequent lookup reuses the result.
        project.prepare_audio_envelope(&cancelled)?;
        check_cancel()?;
        let mut renderer = Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            request.backend.into(),
        )
        .map_err(render_error)?;
        let backend = match request.backend {
            RenderBackend::Cpu => "cpu-linear-v1",
            RenderBackend::Gpu => "vello-linear-v1",
        }
        .to_string();
        let adapter = renderer.gpu_adapter_info().map(str::to_owned);
        let identity = format!(
            "{backend}:{}:{}:{}:{}",
            rve_render::renderer_fingerprint(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            adapter.as_deref().unwrap_or("none")
        );
        let cache = request
            .cache
            .then(|| FrameCache::new(&project.root, self.limits.preview_cache_bytes))
            .transpose()?;
        // All shutter samples and their text plans are admitted before any cache payload is accepted.
        let prepared = renderer
            .prepare_frame(&project.scene, request.frame)
            .map_err(render_error)?;
        let key = cache
            .as_ref()
            .map(|cache| cache.key_with_prepared(project, &prepared, &identity))
            .transpose()?;
        let cached = match (&cache, &key) {
            (Some(cache), Some(key)) => {
                cache.load(key, project.scene.width, project.scene.height)?
            }
            _ => None,
        };
        let cache_hit = cached.is_some();
        let frame = match cached {
            Some(frame) => frame,
            None => renderer
                .render_prepared(&project.scene, &prepared)
                .map_err(render_error)?,
        };
        check_cancel()?;
        if !cache_hit && let (Some(cache), Some(key)) = (&cache, &key) {
            cache.store(key, &frame)?;
        }
        // Frame::save_png permits replacement; an owned sibling plus hard-link finalization does not.
        let temporary = jobs::owned_temporary(&output)?;
        let result: Result<(), AgentError> = (|| {
            frame.save_png(&temporary).map_err(render_error)?;
            // Once the hard link succeeds the output is committed, even if cancellation races afterward.
            check_cancel()?;
            fs::hard_link(&temporary, &output)?;
            Ok(())
        })();
        let _ = fs::remove_file(&temporary);
        result?;
        Ok(PreviewResult {
            output: request.output,
            frame: request.frame,
            width: frame.width,
            height: frame.height,
            content_hash: project.content_hash.clone(),
            frame_hash: blake3::hash(&frame.rgba).to_hex().to_string(),
            cache_hit,
            backend,
            gpu_adapter: adapter,
            diagnostics: renderer.last_render_diagnostics().map(|diagnostics| {
                diagnostics
                    .to_counters()
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect()
            }),
        })
    }

    pub fn render_video(&self, request: RenderVideo) -> Result<JobStatus, AgentError> {
        self.render_video_cancellable(request, || false)
    }

    /// Resume with an opt-in cache hint that can preserve unread older frames.
    /// The hint is per attempt and must be explicitly selected again after another restart.
    pub fn render_video_with_recovery_preservation(
        &self,
        request: RenderVideo,
    ) -> Result<JobStatus, AgentError> {
        self.render_video_cancellable_with_policy(request, || false, true, false, None, 0, 1)
    }

    /// Submit a local CLI job using the current byte-oriented scene contract.
    /// This is not exposed by the frozen agent dispatch protocol.
    pub fn render_video_cli(
        &self,
        request: RenderVideo,
        preserve_recovery_cache: bool,
    ) -> Result<JobStatus, AgentError> {
        self.render_video_cli_cancellable(request, || false, preserve_recovery_cache)
    }

    /// Cancel local CLI admission before a durable job has been submitted.
    pub fn render_video_cli_cancellable(
        &self,
        request: RenderVideo,
        cancelled: impl FnMut() -> bool,
        preserve_recovery_cache: bool,
    ) -> Result<JobStatus, AgentError> {
        self.render_video_cancellable_with_policy(
            request,
            cancelled,
            preserve_recovery_cache,
            true,
            None,
            0,
            1,
        )
    }

    /// Admit RF64 inputs only for a local CLI attempt with an explicit snapshot-store budget.
    pub fn render_video_cli_with_rf64_cancellable(
        &self,
        request: RenderVideo,
        cancelled: impl FnMut() -> bool,
        preserve_recovery_cache: bool,
        max_bytes: u64,
    ) -> Result<JobStatus, AgentError> {
        if max_bytes == 0 {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "RF64 input byte budget must be positive",
            ));
        }
        self.render_video_cancellable_with_policy(
            request,
            cancelled,
            preserve_recovery_cache,
            true,
            Some(max_bytes),
            0,
            1,
        )
    }

    /// Submit local-only tile tuning without extending the frozen dispatch schema.
    pub fn render_video_cli_with_tuning_cancellable(
        &self,
        request: RenderVideo,
        cancelled: impl FnMut() -> bool,
        preserve_recovery_cache: bool,
        rf64_input_max_bytes: Option<u64>,
        requested_tiles: usize,
    ) -> Result<JobStatus, AgentError> {
        self.render_video_cli_with_recovery_batch_cancellable(
            request,
            cancelled,
            preserve_recovery_cache,
            rf64_input_max_bytes,
            requested_tiles,
            1,
        )
    }

    /// Select a local per-attempt cache batch without changing the job wire schema.
    #[allow(clippy::too_many_arguments)]
    pub fn render_video_cli_with_recovery_batch_cancellable(
        &self,
        request: RenderVideo,
        cancelled: impl FnMut() -> bool,
        preserve_recovery_cache: bool,
        rf64_input_max_bytes: Option<u64>,
        requested_tiles: usize,
        cache_batch_size: usize,
    ) -> Result<JobStatus, AgentError> {
        if !(1..=32).contains(&cache_batch_size)
            || (cache_batch_size != 1 && !preserve_recovery_cache)
        {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "recovery batch size must be 1..=32 and requires cache preservation",
            ));
        }
        if rf64_input_max_bytes == Some(0) {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "RF64 input byte budget must be positive",
            ));
        }
        rve_media::ExportTuning::default()
            .with_tile_target(requested_tiles)
            .map_err(|error| AgentError::new(ErrorCode::InvalidRequest, error.to_string()))?;
        self.render_video_cancellable_with_policy(
            request,
            cancelled,
            preserve_recovery_cache,
            true,
            rf64_input_max_bytes,
            requested_tiles,
            cache_batch_size,
        )
    }

    /// Cancellation before job submission releases admission and all partial input snapshots.
    pub fn render_video_cancellable(
        &self,
        request: RenderVideo,
        cancelled: impl FnMut() -> bool,
    ) -> Result<JobStatus, AgentError> {
        self.render_video_cancellable_with_policy(request, cancelled, false, false, None, 0, 1)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_video_cancellable_with_policy(
        &self,
        request: RenderVideo,
        mut cancelled: impl FnMut() -> bool,
        preserve_recovery_cache: bool,
        cli_scene_contract: bool,
        rf64_input_max_bytes: Option<u64>,
        cli_tiles: usize,
        cache_batch_size: usize,
    ) -> Result<JobStatus, AgentError> {
        // The policy must never implicitly turn a fresh or uncached job into a resume.
        if preserve_recovery_cache
            && (request.resume_job_id.is_none() || !request.options.frame_cache)
        {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "recovery cache preservation requires an explicit cached resume",
            ));
        }
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "render admission cancelled",
            ));
        }
        for path in std::iter::once(&request.scene)
            .chain(std::iter::once(&request.output))
            .chain(request.audio_output.iter())
            .chain(request.sync_manifest.iter())
        {
            validate_request_path(path)?;
        }
        // Serialize admission captures, while the byte lease also bounds preview/inspection snapshots.
        let _operation = loop {
            if cancelled() {
                return Err(AgentError::new(
                    ErrorCode::Cancelled,
                    "render admission cancelled",
                ));
            }
            match self.operations.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(AgentError::new(ErrorCode::Internal, "engine lock poisoned"));
                }
            }
        };
        self.registry.check_admission()?;
        if let Some(id) = &request.resume_job_id {
            self.registry.check_resume_tiles(id, cli_tiles)?;
        }
        // Check the explicit separate-WAV contract before loading large disk-backed audio inputs.
        let scene_path = self.path(&request.scene, true)?;
        let scene_limit = ResourceLimits::default().max_scene_bytes;
        let scene_bytes = read_record(&scene_path, scene_limit)?;
        let scene: Scene = if cli_scene_contract {
            // Scene20 must retain decimal tokens; legacy versions retain their historical decoder.
            rve_scene::parse_scene_bytes_with_limit(&scene_bytes, scene_limit)
                .map_err(|error| AgentError::new(ErrorCode::InvalidScene, error))?
        } else {
            // Preserve the frozen agent protocol's existing byte decoder.
            serde_json::from_slice(&scene_bytes)?
        };
        let audio = match (&scene.audio, &request.audio_output, &request.sync_manifest) {
            (None, None, None) => None,
            (Some(_), Some(wav), Some(manifest)) => Some(bundle::BundleAudioPaths {
                wav: self.path(wav, false)?,
                manifest: self.path(manifest, false)?,
            }),
            _ => {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "audio scenes require both audio_output and sync_manifest; silent scenes accept neither",
                ));
            }
        };
        let snapshot = self.capture_cancellable_with_scope(
            &request.scene,
            &mut cancelled,
            cli_scene_contract,
            rf64_input_max_bytes,
        )?;
        let project = &snapshot.project;
        if project.scene.audio.is_some() != audio.is_some() {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "scene audio changed during admission; inspect and retry",
            ));
        }
        let output = self.path(&request.output, false)?;
        let mut outputs = vec![output.clone()];
        if let Some(audio) = &audio {
            outputs.extend([audio.wav.clone(), audio.manifest.clone()]);
        }
        outputs.sort();
        if outputs.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "bundle output paths must be distinct",
            ));
        }
        for path in outputs {
            project.check_output(&path)?;
            if path.try_exists()? {
                return Err(AgentError::new(
                    ErrorCode::Conflict,
                    "render bundle destination exists",
                ));
            }
        }
        if request.options.speed > 10
            || request.options.quantizer > 255
            || !(1..=64).contains(&request.options.threads)
            || request.options.fragment_frames == 0
            || request.options.fragment_frames > 4096
        {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "invalid bounded encoder settings",
            ));
        }
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "render admission cancelled",
            ));
        }
        self.registry.submit(
            request,
            snapshot,
            output,
            audio,
            jobs::JobPolicies {
                preserve_recovery_cache,
                allow_rf64: cli_scene_contract,
                cli_tiles,
                cache_batch_size,
            },
        )
    }

    pub fn get_render_status(&self, request: JobRequest) -> Result<JobStatus, AgentError> {
        self.registry.status(&request.job_id)
    }
    pub fn cancel_render(&self, request: JobRequest) -> Result<JobStatus, AgentError> {
        self.registry.cancel(&request.job_id)
    }
    pub fn job_usage(&self) -> Result<RegistryUsage, AgentError> {
        self.registry.usage()
    }

    fn capture(&self, relative: &Path) -> Result<Snapshot, AgentError> {
        self.capture_cancellable(relative, || false)
    }

    fn capture_cancellable(
        &self,
        relative: &Path,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Snapshot, AgentError> {
        self.capture_cancellable_with_scope(relative, cancelled, false, None)
    }

    fn capture_cancellable_with_scope(
        &self,
        relative: &Path,
        mut cancelled: impl FnMut() -> bool,
        cli_scene_contract: bool,
        rf64_input_max_bytes: Option<u64>,
    ) -> Result<Snapshot, AgentError> {
        let path = self.path(relative, true)?;
        let mut lease = self.registry.reserve_snapshot()?;
        let mut limits = ResourceLimits::default();
        if let Some(max_bytes) = rf64_input_max_bytes {
            // The explicit quota bounds both each input and the aggregate disk snapshot store.
            limits.max_audio_asset_bytes = max_bytes;
            limits.max_total_audio_asset_bytes = max_bytes;
        }
        let kernels = rve_render::kernels::TrustedKernelRegistry::builtin();
        let cache = Some(self.envelope_cache.clone());
        let project = if rf64_input_max_bytes.is_some() {
            Project::open_with_rf64_input_and_cache_cancellable(
                &path,
                &limits,
                kernels,
                cache,
                &mut cancelled,
            )?
        } else {
            Project::open_with_envelope_cache_cancellable(
                &path,
                &limits,
                kernels,
                cache,
                &mut cancelled,
            )?
        };
        // Keep the existing agent protocol frozen while the CLI uses current scene schemas.
        if !cli_scene_contract {
            ensure_agent_scene_version(&project.scene)?;
        }
        lease.shrink(snapshot_bytes(&project)?)?;
        Ok(Snapshot { project, lease })
    }

    fn validate_document(&self, scene: &Scene, path: &Path) -> Result<(), AgentError> {
        self.validate_document_scoped(scene, path, || false, false)
    }

    fn validate_document_cancellable(
        &self,
        scene: &Scene,
        path: &Path,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), AgentError> {
        self.validate_document_scoped(scene, path, cancelled, false)
    }

    fn validate_document_scoped(
        &self,
        scene: &Scene,
        path: &Path,
        cancelled: impl Fn() -> bool,
        current_schemas: bool,
    ) -> Result<(), AgentError> {
        if cancelled() {
            return Err(AgentError::new(
                ErrorCode::Cancelled,
                "validation cancelled",
            ));
        }
        if !current_schemas {
            ensure_agent_scene_version(scene)?;
        }
        let bytes = serde_json::to_vec_pretty(scene)?;
        if bytes.len() as u64 > ResourceLimits::default().max_scene_bytes {
            return Err(AgentError::new(
                ErrorCode::Capacity,
                "scene exceeds serialized byte budget",
            ));
        }
        if let Err(errors) = scene.validate() {
            let mut error = AgentError::new(
                ErrorCode::InvalidScene,
                errors
                    .iter()
                    .map(|error| format!("{}: {}", error.path, error.message))
                    .collect::<Vec<_>>()
                    .join("; "),
            );
            error.path = errors.first().map(|error| error.path.clone());
            return Err(error);
        }
        let _lease = self.registry.reserve_snapshot()?;
        rve_project::validate_inputs_cancellable(
            scene,
            path.parent()
                .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "scene has no parent"))?,
            cancelled,
        )?;
        Ok(())
    }

    fn mutate(
        &self,
        relative: &Path,
        expected_hash: &str,
        change: impl FnOnce(&mut Scene) -> Result<(), AgentError>,
    ) -> Result<ProjectInfo, AgentError> {
        self.mutate_scoped(relative, expected_hash, false, change)
    }

    fn current_info(&self, relative: &Path) -> Result<ProjectInfo, AgentError> {
        let snapshot = self.capture_cancellable_with_scope(relative, || false, true, None)?;
        self.info(&snapshot.project)
    }

    /// `current_schemas` admits scenes newer than the frozen legacy tool contract.
    fn mutate_scoped(
        &self,
        relative: &Path,
        expected_hash: &str,
        current_schemas: bool,
        change: impl FnOnce(&mut Scene) -> Result<(), AgentError>,
    ) -> Result<ProjectInfo, AgentError> {
        let _operation = lock(&self.operations)?;
        #[cfg(unix)]
        let _scene_writer = {
            // Independent engine roots can address the same scene; lock its real parent.
            let path = self.path(relative, true)?;
            let parent = path
                .parent()
                .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "scene has no parent"))?;
            rve_project::scene_writer::SceneWriterLease::try_acquire(parent)?
                .ok_or_else(|| AgentError::new(ErrorCode::Busy, "another scene writer is active"))?
        };
        let mut snapshot =
            self.capture_cancellable_with_scope(relative, || false, current_schemas, None)?;
        let project = &mut snapshot.project;
        if project.content_hash != expected_hash {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "project changed; inspect again and supply its current content_hash",
            ));
        }
        change(&mut project.scene)?;
        // Release captured bytes before loading the replacement input snapshot under its own lease.
        let path = project.scene_path.clone();
        let document = project.scene.clone();
        drop(snapshot);
        self.validate_document_scoped(&document, &path, || false, current_schemas)?;
        // Cooperative writers hold the scene lease; external file swaps remain outside it.
        let inspect = |engine: &Self| {
            if current_schemas {
                engine.current_info(relative)
            } else {
                engine.inspect_project(ProjectRequest {
                    scene: relative.to_path_buf(),
                })
            }
        };
        if inspect(self)?.content_hash != expected_hash {
            return Err(AgentError::new(
                ErrorCode::Conflict,
                "project changed during mutation",
            ));
        }
        rve_project::atomic_write(&path, &serde_json::to_vec_pretty(&document)?)?;
        inspect(self)
    }

    fn info(&self, project: &Project) -> Result<ProjectInfo, AgentError> {
        Ok(ProjectInfo {
            scene: self.relative(&project.scene_path)?,
            content_hash: project.content_hash.clone(),
            schema_version: project.scene.schema_version,
            name: project.scene.name.clone(),
            width: project.scene.width,
            height: project.scene.height,
            total_frames: project.scene.duration_frames,
            layers: project.scene.layers.len(),
            fonts: project.scene.fonts.len(),
            assets: project.scene.assets.len(),
        })
    }

    fn relative(&self, path: &Path) -> Result<PathBuf, AgentError> {
        path.strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .map_err(|_| AgentError::new(ErrorCode::UnsafePath, "path escapes engine root"))
    }

    fn path(&self, relative: &Path, existing: bool) -> Result<PathBuf, AgentError> {
        validate_request_path(relative)?;
        let path = checked_path(&self.root, relative, existing)?;
        Ok(path)
    }
}

// Scene19 is available through direct engine interfaces, not the frozen agent protocol.
const MAX_AGENT_SCENE_VERSION: u32 = 18;

fn ensure_agent_scene_version(scene: &Scene) -> Result<(), AgentError> {
    if scene.schema_version > MAX_AGENT_SCENE_VERSION {
        return Err(AgentError::new(
            ErrorCode::InvalidScene,
            "scene version exceeds the frozen agent protocol",
        ));
    }
    Ok(())
}

fn validate_request_path(relative: &Path) -> Result<(), AgentError> {
    let text = relative
        .to_str()
        .ok_or_else(|| AgentError::new(ErrorCode::UnsafePath, "path must be UTF-8"))?;
    if !rve_scene::safe_relative_path(text) || rve_project::contains_internal_component(relative) {
        return Err(AgentError::new(
            ErrorCode::UnsafePath,
            "only safe root-relative non-internal paths are accepted",
        ));
    }
    Ok(())
}

pub(crate) fn checked_path(
    root: &Path,
    relative: &Path,
    existing: bool,
) -> Result<PathBuf, AgentError> {
    let mut path = root.to_path_buf();
    let count = relative.components().count();
    for (index, component) in relative.components().enumerate() {
        path.push(component.as_os_str());
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(AgentError::new(
                    ErrorCode::UnsafePath,
                    "symlink paths are not accepted",
                ));
            }
            Ok(metadata) if index + 1 < count && !metadata.is_dir() => {
                return Err(AgentError::new(
                    ErrorCode::UnsafePath,
                    "path ancestor is not a directory",
                ));
            }
            Ok(_) => {}
            Err(error)
                if !existing
                    && index + 1 == count
                    && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, AgentError> {
    mutex
        .lock()
        .map_err(|_| AgentError::new(ErrorCode::Internal, "engine lock poisoned"))
}

fn layers_mut<'a>(
    scene: &'a mut Scene,
    composition: Option<&str>,
) -> Result<&'a mut Vec<rve_scene::Layer>, AgentError> {
    // Explicit definition scope prevents duplicate local IDs from editing an unrelated instance.
    match composition {
        None => Ok(&mut scene.layers),
        Some(id) => scene
            .compositions
            .iter_mut()
            .find(|definition| definition.id == id)
            .map(|definition| &mut definition.layers)
            .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "unknown visual composition")),
    }
}

fn layer_mut<'a>(
    scene: &'a mut Scene,
    composition: Option<&str>,
    id: &str,
) -> Result<&'a mut rve_scene::Layer, AgentError> {
    layers_mut(scene, composition)?
        .iter_mut()
        .find(|layer| layer.id == id)
        .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "layer ID not found"))
}

pub(crate) fn render_error(error: rve_render::RenderError) -> AgentError {
    AgentError::new(ErrorCode::Render, error)
}

pub(crate) fn snapshot_bytes(project: &Project) -> Result<u64, AgentError> {
    let mut count = serde_json::to_vec(&project.scene)?.len() as u64;
    for bytes in project
        .render_inputs
        .font_bytes
        .values()
        .chain(project.render_inputs.asset_bytes.values())
    {
        count = count
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| AgentError::new(ErrorCode::Capacity, "snapshot byte overflow"))?;
    }
    // Each snapshot charges its installed immutable code conservatively, even when Arcs share it.
    count = count
        .checked_add(project.render_inputs.kernels.retained_bytes())
        .ok_or_else(|| AgentError::new(ErrorCode::Capacity, "kernel metadata charge overflow"))?;
    count = count
        .checked_add(project.audio_inputs.resident_bytes())
        .ok_or_else(|| AgentError::new(ErrorCode::Capacity, "audio metadata charge overflow"))?;
    if let Some(provider) = &project.render_inputs.audio_envelope {
        // Charge the provider metadata, while its payload is bounded in the disk store.
        count = count
            .checked_add(provider.resident_bytes())
            .ok_or_else(|| {
                AgentError::new(
                    ErrorCode::Capacity,
                    "audio envelope metadata charge overflow",
                )
            })?;
    }
    Ok(count)
}

pub(crate) fn read_record(path: &Path, maximum: u64) -> Result<Vec<u8>, AgentError> {
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > maximum {
        return Err(AgentError::new(
            ErrorCode::Capacity,
            "registry record is oversized or not a file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(maximum + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > maximum {
        return Err(AgentError::new(
            ErrorCode::Capacity,
            "registry record grew beyond budget",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod adapter_boil_tests;
#[cfg(test)]
mod adapter_brush_tests;
#[cfg(test)]
mod adapter_glyph_tests;
#[cfg(test)]
mod adapter_pixel_tests;
#[cfg(test)]
mod camera_tests;
#[cfg(test)]
mod composition_tests;
#[cfg(test)]
mod inspection_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod tests;

struct InspectionBudget(usize);

impl std::io::Write for InspectionBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        // A rejected write retains no payload and stops the serializer immediately.
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| std::io::Error::other("inspection document byte budget exceeded"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
