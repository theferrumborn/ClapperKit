//! Staged copies of externally selected media, with captured project inputs retained.

use crate::{
    Project, ProjectError, captured_io, input_declarations,
    staging::{OwnedStage, SweepLimits},
    video_import::CapturedVideoMetadata,
};
use rve_scene::{Asset, AssetKind, Scene};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Media types supported by the native captured-copy workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopiedMediaKind {
    Image,
    Video,
    Model {
        pbr: bool,
    },
    ModelWithSceneLights {
        pbr: bool,
    },
    /// Explicit source clip, sampled at the host scene's frame rate.
    AnimatedModel {
        pbr: bool,
        scene_lights: bool,
        animation: u32,
    },
}

/// Facts derived from the immutable bytes retained by the candidate Project.
#[derive(Debug, Clone)]
pub enum CopiedMediaMetadata {
    Image { width: f64, height: f64 },
    Video(CapturedVideoMetadata),
    Model,
}

/// A private staged file and an editable Project proposal, not yet published.
pub struct PreparedMediaImport {
    candidate: Project,
    metadata: CopiedMediaMetadata,
    animation: Option<rve_import3d::GltfAnimationInfo>,
    animation_warnings: Vec<String>,
    relative_path: String,
    asset_id: String,
    root: PathBuf,
    root_identity: captured_io::FileIdentity,
    storage: CopyStorage,
}

// The identity precedes the stage so Windows handles close before stage cleanup.
enum CopyStorage {
    Staged {
        identity: captured_io::FileIdentity,
        stage: OwnedStage,
    },
    Existing {
        identity: captured_io::FileIdentity,
    },
}

impl PreparedMediaImport {
    pub fn candidate(&self) -> &Project {
        &self.candidate
    }

    pub fn metadata(&self) -> &CopiedMediaMetadata {
        &self.metadata
    }

    /// Clip facts come from the same captured bytes used by the model provider.
    pub fn animation(&self) -> Option<&rve_import3d::GltfAnimationInfo> {
        self.animation.as_ref()
    }

    pub fn animation_warnings(&self) -> &[String] {
        &self.animation_warnings
    }

    pub fn relative_path(&self) -> &str {
        &self.relative_path
    }

    /// Whether publication will retain an already identical project file.
    pub fn reuses_existing(&self) -> bool {
        matches!(self.storage, CopyStorage::Existing { .. })
    }

    /// Apply edits without changing the captured inputs or the staged file.
    pub fn with_scene(mut self, scene: Scene) -> Result<Self, ProjectError> {
        self.candidate = self.candidate.snapshot_with_scene(scene)?;
        Ok(self)
    }

    /// Publish the complete file exclusively, then return the candidate Project.
    ///
    /// Callers must first recheck the live draft and stage their renderer. A
    /// successful copy remains on disk through undo and must not be auto-deleted.
    pub fn publish(self) -> Result<Project, ProjectError> {
        ensure_same_root(&self.root, &self.root_identity)?;
        if self.candidate.root != self.root {
            return Err(ProjectError::Invalid(
                "media candidate project root changed".into(),
            ));
        }
        let expected = self
            .candidate
            .render_inputs
            .asset_bytes
            .get(&self.asset_id)
            .ok_or_else(|| ProjectError::Invalid("captured media bytes are missing".into()))?;
        let declaration = self
            .candidate
            .scene
            .assets
            .iter()
            .find(|asset| asset.id == self.asset_id)
            .ok_or_else(|| ProjectError::Invalid("captured media declaration is missing".into()))?;
        if declaration.path != self.relative_path {
            return Err(ProjectError::Invalid(
                "captured media destination changed".into(),
            ));
        }
        let destination = self.root.join(&self.relative_path);
        let (path, identity) = match &self.storage {
            CopyStorage::Staged { identity, stage } => (stage.payload(), identity),
            CopyStorage::Existing { identity } => (destination.as_path(), identity),
        };
        let mut file = open_regular(path)?;
        let current = captured_io::FileIdentity::from_file(&file)?;
        if !identity.matches(&current) || !file_equals(&mut file, expected)? {
            return Err(ProjectError::Invalid(
                "prepared media identity or bytes changed".into(),
            ));
        }
        drop(file);
        drop(current);
        // Recheck after reading: a moved root or payload cannot redirect publication.
        ensure_same_root(&self.root, &self.root_identity)?;
        if !identity.matches_path(path)? {
            return Err(ProjectError::Invalid("prepared media path changed".into()));
        }
        if let CopyStorage::Staged { stage, .. } = &self.storage {
            // hard_link publishes complete bytes atomically and fails on any existing target.
            fs::hard_link(stage.payload(), &destination).map_err(|error| {
                ProjectError::Invalid(format!(
                    "cannot publish copied media {}: {error}",
                    destination.display()
                ))
            })?;
        }
        // No fallible work follows publication; Drop cleans only a private owned stage.
        Ok(self.candidate)
    }
}

impl Project {
    /// Prepare a compact model layer and stage its original GLB for atomic publication.
    pub fn prepare_linked_model_import(
        &self,
        scene: Scene,
        source: &Path,
        pbr: bool,
    ) -> Result<PreparedMediaImport, ProjectError> {
        if scene.schema_version < 35 {
            return Err(ProjectError::Invalid(
                "linked models require Scene35".into(),
            ));
        }
        let id = free_model_id(
            "model-source",
            scene.assets.iter().map(|asset| asset.id.as_str()),
        );
        self.prepare_copied_media_asset(scene, source, &id, CopiedMediaKind::Model { pbr }, || {
            false
        })
    }

    /// Preserve the authored punctual lights when staging a linked static GLB.
    pub fn prepare_linked_model_import_with_scene_lights(
        &self,
        scene: Scene,
        source: &Path,
        pbr: bool,
    ) -> Result<PreparedMediaImport, ProjectError> {
        if scene.schema_version < 35 {
            return Err(ProjectError::Invalid(
                "linked models require Scene35".into(),
            ));
        }
        let id = free_model_id(
            "model-source",
            scene.assets.iter().map(|asset| asset.id.as_str()),
        );
        self.prepare_copied_media_asset(
            scene,
            source,
            &id,
            CopiedMediaKind::ModelWithSceneLights { pbr },
            || false,
        )
    }

    /// Prepare a static GLB while enforcing the caller's source-byte ceiling.
    pub fn prepare_linked_model_import_bounded(
        &self,
        scene: Scene,
        source: &Path,
        pbr: bool,
        scene_lights: bool,
        max_bytes: u64,
    ) -> Result<PreparedMediaImport, ProjectError> {
        if scene.schema_version < 35 {
            return Err(ProjectError::Invalid(
                "linked models require Scene35".into(),
            ));
        }
        let id = free_model_id(
            "model-source",
            scene.assets.iter().map(|asset| asset.id.as_str()),
        );
        let kind = if scene_lights {
            CopiedMediaKind::ModelWithSceneLights { pbr }
        } else {
            CopiedMediaKind::Model { pbr }
        };
        self.prepare_copied_media_asset_bounded(scene, source, &id, kind, max_bytes, || false)
    }

    /// Capture a selected GLB animation without embedding geometry in the scene.
    pub fn prepare_linked_animated_model_import_bounded(
        &self,
        scene: Scene,
        source: &Path,
        pbr: bool,
        scene_lights: bool,
        animation: u32,
        max_bytes: u64,
    ) -> Result<PreparedMediaImport, ProjectError> {
        if scene.schema_version < 35 {
            return Err(ProjectError::Invalid(
                "linked models require Scene35".into(),
            ));
        }
        let id = free_model_id(
            "model-source",
            scene.assets.iter().map(|asset| asset.id.as_str()),
        );
        let kind = CopiedMediaKind::AnimatedModel {
            pbr,
            scene_lights,
            animation,
        };
        self.prepare_copied_media_asset_bounded(scene, source, &id, kind, max_bytes, || false)
    }

    /// Prepare a bounded copy of a selected still image or silent AV1/MP4 clip.
    ///
    /// The original input remains untouched; the staged copy is not published
    /// until `PreparedMediaImport::publish`. Existing Project inputs and clip
    /// pools are retained, and the target is always the current project root.
    pub fn prepare_copied_media_asset(
        &self,
        scene: Scene,
        selected: &Path,
        asset_id: &str,
        kind: CopiedMediaKind,
        cancelled: impl FnMut() -> bool,
    ) -> Result<PreparedMediaImport, ProjectError> {
        self.prepare_copied_media_asset_bounded(
            scene,
            selected,
            asset_id,
            kind,
            u64::MAX,
            cancelled,
        )
    }

    fn prepare_copied_media_asset_bounded(
        &self,
        mut scene: Scene,
        selected: &Path,
        asset_id: &str,
        kind: CopiedMediaKind,
        max_source_bytes: u64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<PreparedMediaImport, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if self.in_memory {
            return Err(ProjectError::Invalid(
                "memory-only projects cannot import files".into(),
            ));
        }
        if self.scene.authoring.is_some()
            || !self.scene.authoring_instances.is_empty()
            || scene.authoring.is_some()
            || !scene.authoring_instances.is_empty()
        {
            return Err(ProjectError::Invalid(
                "media import requires an unmanaged scene; edit managed content through its source"
                    .into(),
            ));
        }
        #[cfg(not(feature = "clip-decode"))]
        if kind == CopiedMediaKind::Video {
            return Err(ProjectError::Invalid(
                "video import requires the clip-decode feature".into(),
            ));
        }
        let limits = &self.captured_limits;
        self.render_inputs
            .validate(&self.scene, limits)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        scene.validate_with_limits(limits).map_err(|errors| {
            ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
        })?;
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
        if input_declarations(&self.scene)? != self.captured_input_declarations
            || input_declarations(&scene)? != self.captured_input_declarations
        {
            return Err(ProjectError::Invalid("font, asset, audio, clock or analysis declarations differ from the captured project".into()));
        }
        if !self.captured_providers.matches(&self.render_inputs)
            || self.render_inputs.binding_fingerprint() != self.binding_fingerprint
        {
            return Err(ProjectError::Invalid(
                "captured renderer inputs changed since the project snapshot".into(),
            ));
        }
        let hashes = |map: &BTreeMap<String, Arc<[u8]>>| {
            map.iter()
                .map(|(id, bytes)| (id.clone(), blake3::hash(bytes).to_hex().to_string()))
                .collect::<Vec<_>>()
        };
        if self.asset_hashes != hashes(&self.render_inputs.font_bytes)
            || self.media_asset_hashes != hashes(&self.render_inputs.asset_bytes)
            || self.audio_asset_hashes != self.captured_audio_asset_hashes
            || self.audio_inputs.hashes() != self.captured_audio_asset_hashes
            || self.render_inputs.font_bytes.len() != self.scene.fonts.len()
        {
            return Err(ProjectError::Invalid(
                "captured input identities no longer match their original snapshot".into(),
            ));
        }
        let is_model = matches!(
            kind,
            CopiedMediaKind::Model { .. }
                | CopiedMediaKind::ModelWithSceneLights { .. }
                | CopiedMediaKind::AnimatedModel { .. }
        );
        if !is_model && scene.assets.len() >= limits.max_assets {
            return Err(ProjectError::Invalid(
                "scene asset count budget exceeded".into(),
            ));
        }
        if asset_id.is_empty()
            || asset_id.len() > 128
            || !asset_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(ProjectError::Invalid(
                "asset ID must contain 1–128 ASCII letters, digits, dots, underscores or hyphens"
                    .into(),
            ));
        }
        if scene.assets.iter().any(|asset| asset.id == asset_id)
            || self.render_inputs.clip_providers.contains_key(asset_id)
        {
            return Err(ProjectError::Invalid("asset ID is already in use".into()));
        }
        let root = self.root.canonicalize()?;
        if root != self.root || !root.is_dir() {
            return Err(ProjectError::Invalid(
                "project root changed since capture".into(),
            ));
        }
        let root_identity = captured_io::FileIdentity::from_path(&root)?;
        let source = if selected.is_absolute() {
            selected.to_path_buf()
        } else {
            root.join(selected)
        };
        // Keep the final GLB path component intact so open_regular can reject a symlink.
        let source = if is_model {
            source
        } else {
            source.canonicalize()?
        };
        let (asset_kind, extension) = match (
            kind,
            source
                .extension()
                .and_then(|part| part.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
        ) {
            (CopiedMediaKind::Image, Some("png")) => (AssetKind::Png, "png"),
            (CopiedMediaKind::Image, Some("svg")) => (AssetKind::Svg, "svg"),
            (CopiedMediaKind::Video, Some("mp4")) => (AssetKind::Clip, "mp4"),
            (
                CopiedMediaKind::Model { .. }
                | CopiedMediaKind::ModelWithSceneLights { .. }
                | CopiedMediaKind::AnimatedModel { .. },
                Some("glb"),
            ) => (AssetKind::Glb, "glb"),
            (
                CopiedMediaKind::Model { .. }
                | CopiedMediaKind::ModelWithSceneLights { .. }
                | CopiedMediaKind::AnimatedModel { .. },
                _,
            ) => {
                return Err(ProjectError::Invalid(
                    "select a self-contained .glb file".into(),
                ));
            }
            (CopiedMediaKind::Image, _) => {
                return Err(ProjectError::Invalid(
                    "only PNG and SVG images can be copied".into(),
                ));
            }
            (CopiedMediaKind::Video, _) => {
                return Err(ProjectError::Invalid(
                    "only AV1 video in an MP4 file can be copied".into(),
                ));
            }
        };
        let file = open_regular(&source)?;
        let opened_metadata = file.metadata()?;
        let source_identity = captured_io::FileIdentity::from_file(&file)?;
        let alias = |path: &Path| source_identity.matches_path(path);
        if alias(&self.scene_path)? {
            return Err(ProjectError::Invalid(
                "the scene file cannot also be imported media".into(),
            ));
        }
        for font in &self.scene.fonts {
            if alias(&root.join(&font.path))? {
                return Err(ProjectError::Invalid(
                    "imported media cannot share a captured font file".into(),
                ));
            }
        }
        if let Some(audio) = &self.scene.audio {
            for asset in &audio.assets {
                if alias(&root.join(&asset.path))? {
                    return Err(ProjectError::Invalid(
                        "imported media cannot share a captured audio file".into(),
                    ));
                }
            }
        }
        let occupied = self
            .render_inputs
            .asset_bytes
            .values()
            .try_fold(0u64, |sum, bytes| {
                sum.checked_add(bytes.len() as u64).ok_or_else(|| {
                    ProjectError::Invalid("asset snapshot byte count overflow".into())
                })
            })?;
        let remaining = limits
            .max_total_asset_bytes
            .checked_sub(occupied)
            .ok_or_else(|| ProjectError::Invalid("asset snapshot byte budget exceeded".into()))?;
        let format_limit = match asset_kind {
            // A second placement reuses an already captured GLB without consuming another asset.
            AssetKind::Glb => rve_scene::MAX_GLB_ASSET_BYTES.min(limits.max_total_asset_bytes),
            AssetKind::Svg => (rve_graphics::MAX_SVG_INPUT_BYTES as u64).min(remaining),
            _ => remaining,
        };
        let bytes: Arc<[u8]> = Arc::from(captured_io::read_captured_asset(
            file,
            &opened_metadata,
            limits
                .max_asset_bytes
                .min(format_limit)
                .min(max_source_bytes),
            &mut cancelled,
            "media",
        )?);
        for asset in &self.scene.assets {
            if alias(&root.join(&asset.path))?
                && self
                    .render_inputs
                    .asset_bytes
                    .get(&asset.id)
                    .is_none_or(|captured| captured.as_ref() != bytes.as_ref())
            {
                return Err(ProjectError::Invalid("an existing asset at this path has different captured bytes; reopen the project before importing".into()));
            }
        }
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let (relative_path, existing_identity) = choose_destination(
            self,
            &root,
            blake3::hash(&bytes),
            extension,
            &bytes,
            &source_identity,
            &source,
        )?;
        let existing_id = is_model
            .then(|| {
                scene
                    .assets
                    .iter()
                    .find(|asset| asset.kind == AssetKind::Glb && asset.path == relative_path)
                    .map(|asset| asset.id.clone())
            })
            .flatten();
        let asset_id = existing_id.as_deref().unwrap_or(asset_id);
        if existing_id.is_none() {
            if bytes.len() as u64 > remaining {
                return Err(ProjectError::Invalid(
                    "asset snapshot byte budget exceeded".into(),
                ));
            }
            scene.assets.push(Asset {
                id: asset_id.to_owned(),
                path: relative_path.clone(),
                kind: asset_kind,
            });
        }
        let (animation, animation_warnings) = if let CopiedMediaKind::AnimatedModel {
            pbr,
            scene_lights,
            animation,
        } = kind
        {
            let options = rve_import3d::GltfImportOptions {
                metallic_roughness_pbr: pbr,
                scene_lights,
                animation: rve_import3d::GltfAnimationSelection::Index(animation as usize),
                fps: scene.fps,
                max_frames: 4096,
            };
            let prepared = self
                .model_context
                .conversion
                .prepare_animated_embedded_textured_glb(
                    Arc::clone(&bytes),
                    &self.model_context.limits,
                    &options,
                )
                .map_err(|error| ProjectError::Invalid(format!("captured GLB: {error}")))?;
            let conversion = &prepared.model.conversion;
            let info = conversion
                .animation
                .clone()
                .ok_or_else(|| ProjectError::Invalid("selected GLB animation is missing".into()))?;
            if info.output_frames > scene.duration_frames {
                return Err(ProjectError::Invalid(format!(
                    "model animation requires {} frames but the scene has {}",
                    info.output_frames, scene.duration_frames
                )));
            }
            // The conversion report already includes warnings from the model and its textures.
            (Some(info), conversion.warnings.clone())
        } else {
            (None, Vec::new())
        };
        if let CopiedMediaKind::Model { pbr }
        | CopiedMediaKind::ModelWithSceneLights { pbr }
        | CopiedMediaKind::AnimatedModel { pbr, .. } = kind
        {
            let layer_id =
                free_model_id("model", scene.layers.iter().map(|layer| layer.id.as_str()));
            let content = rve_scene::Content::Scene3dAsset(rve_scene::scene3d::Scene3dAsset {
                asset: asset_id.to_owned(),
                width: scene.width,
                height: scene.height,
                // Model imports overlay the existing composition with a transparent clear.
                clear_rgba: [0.0; 4],
                pbr,
                scene_lights: matches!(
                    kind,
                    CopiedMediaKind::ModelWithSceneLights { .. }
                        | CopiedMediaKind::AnimatedModel {
                            scene_lights: true,
                            ..
                        }
                ),
                animation: match kind {
                    CopiedMediaKind::AnimatedModel { animation, .. } => Some(animation),
                    _ => None,
                },
            });
            scene.layers.push(rve_scene::Layer::for_duration(
                layer_id,
                content,
                scene.duration_frames,
            ));
        }
        scene.validate_with_limits(limits).map_err(|errors| {
            ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
        })?;
        captured_io::write_bounded_scene(
            &scene,
            self.captured_scene_byte_ceiling,
            std::io::sink(),
        )?;
        let (candidate, metadata) = match asset_kind {
            AssetKind::Glb => {
                let candidate = if existing_id.is_some() {
                    self.snapshot_with_scene(scene)?
                } else {
                    self.snapshot_with_admitted_model(
                        scene,
                        asset_id,
                        Arc::clone(&bytes),
                        &mut cancelled,
                    )?
                };
                (candidate, CopiedMediaMetadata::Model)
            }
            AssetKind::Png | AssetKind::Svg => {
                let (candidate, [width, height]) = self.snapshot_with_admitted_image(
                    scene,
                    asset_id,
                    &relative_path,
                    asset_kind,
                    Arc::clone(&bytes),
                )?;
                (candidate, CopiedMediaMetadata::Image { width, height })
            }
            AssetKind::Hdr => {
                return Err(ProjectError::Invalid(
                    "HDR is not an image or video import".into(),
                ));
            }
            AssetKind::Clip => {
                #[cfg(feature = "clip-decode")]
                {
                    let (candidate, metadata) = self.snapshot_with_admitted_video(
                        scene,
                        asset_id,
                        Arc::clone(&bytes),
                        &mut cancelled,
                    )?;
                    (candidate, CopiedMediaMetadata::Video(metadata))
                }
                #[cfg(not(feature = "clip-decode"))]
                return Err(ProjectError::Invalid(
                    "video import requires the clip-decode feature".into(),
                ));
            }
        };
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        ensure_same_root(&root, &root_identity)?;
        let storage = if let Some(identity) = existing_identity {
            CopyStorage::Existing { identity }
        } else {
            let (parent, parent_identity) =
                private_stage_parent(&root, &root_identity, MEDIA_NAMESPACE, NAMESPACE_MAGIC)?;
            let stage =
                OwnedStage::new_media_import(&parent, &parent_identity, &SweepLimits::default())
                    .map_err(|error| {
                        ProjectError::Invalid(format!("media staging failed: {error}"))
                    })?;
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                // Private imports retain owner-only permissions after hard-link publication.
                options.mode(0o600);
            }
            let mut file = options.open(stage.payload())?;
            for chunk in bytes.chunks(64 * 1024) {
                if cancelled() {
                    return Err(ProjectError::Cancelled);
                }
                file.write_all(chunk)?;
            }
            file.sync_all()?;
            let identity = captured_io::FileIdentity::from_file(&file)?;
            drop(file);
            CopyStorage::Staged { identity, stage }
        };
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        Ok(PreparedMediaImport {
            candidate,
            metadata,
            animation,
            animation_warnings,
            relative_path,
            asset_id: asset_id.to_owned(),
            root,
            root_identity,
            storage,
        })
    }
}

fn free_model_id<'a>(base: &str, ids: impl Iterator<Item = &'a str>) -> String {
    let used: std::collections::HashSet<_> = ids.collect();
    let mut id = base.to_owned();
    let mut suffix = 2usize;
    while used.contains(id.as_str()) {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

pub(crate) fn open_regular(path: &Path) -> Result<File, ProjectError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A replaced FIFO or symlink must not block or redirect the selected descriptor.
        let flags = nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK;
        #[cfg(not(target_os = "redox"))]
        let flags = flags | nix::libc::O_NOCTTY;
        options.custom_flags(flags);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT opens the selected entry itself on Windows.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(ProjectError::Invalid(
                "selected media is a reparse point".into(),
            ));
        }
    }
    if !metadata.is_file() {
        return Err(ProjectError::Invalid(
            "selected media must be a regular file".into(),
        ));
    }
    Ok(file)
}

fn ensure_same_root(root: &Path, captured: &captured_io::FileIdentity) -> Result<(), ProjectError> {
    if root.canonicalize()? != root || !root.is_dir() || !captured.matches_path(root)? {
        return Err(ProjectError::Invalid(
            "project root identity changed during media import".into(),
        ));
    }
    Ok(())
}

const MEDIA_NAMESPACE: &str = ".rve-media-import-stages";
const NAMESPACE_MARKER: &str = "namespace.owner";
const NAMESPACE_MAGIC: &[u8] = b"RVE_MEDIA_IMPORT_NAMESPACE_V1\n";

pub(crate) fn private_stage_parent(
    root: &Path,
    identity: &captured_io::FileIdentity,
    namespace: &str,
    magic: &[u8],
) -> Result<(PathBuf, captured_io::FileIdentity), ProjectError> {
    ensure_same_root(root, identity)?;
    let parent = root.join(namespace);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    let created = match builder.create(&parent) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error.into()),
    };
    ensure_same_root(root, identity)?;
    let metadata = fs::symlink_metadata(&parent)?;
    if !metadata.file_type().is_dir() || parent.canonicalize()? != parent {
        return Err(ProjectError::Invalid(
            "media staging namespace is not a private project directory".into(),
        ));
    }
    let parent_identity = captured_io::FileIdentity::from_path(&parent)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Windows volume mount points and junctions are reparse points, not ordinary children.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ProjectError::Invalid(
                "media staging namespace cannot be a Windows reparse point".into(),
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.permissions().mode() & 0o077 != 0 || metadata.dev() != root.metadata()?.dev() {
            return Err(ProjectError::Invalid(
                "media staging namespace permissions or filesystem are unsafe".into(),
            ));
        }
    }
    let marker = parent.join(NAMESPACE_MARKER);
    if created {
        initialize_namespace_marker(root, identity, &parent, &marker, magic)?;
    }
    // Existing user directories are never adopted without our exact bounded marker.
    let marker_metadata = fs::symlink_metadata(&marker).map_err(|error| {
        ProjectError::Invalid(format!(
            "media staging namespace marker missing or unreadable: {error}"
        ))
    })?;
    if !marker_metadata.file_type().is_file() {
        return Err(ProjectError::Invalid(
            "media staging namespace marker is invalid".into(),
        ));
    }
    let file = open_regular(&marker)?;
    let mut data = Vec::new();
    file.take((magic.len() + 1) as u64).read_to_end(&mut data)?;
    if data != magic {
        return Err(ProjectError::Invalid(
            "media staging namespace is not owned by RustVideo".into(),
        ));
    }
    ensure_same_root(root, identity)?;
    if !parent_identity.matches_path(&parent)? {
        return Err(ProjectError::Invalid(
            "media staging namespace identity changed".into(),
        ));
    }
    Ok((parent, parent_identity))
}

fn initialize_namespace_marker(
    root: &Path,
    root_identity: &captured_io::FileIdentity,
    parent: &Path,
    marker: &Path,
    magic: &[u8],
) -> Result<(), ProjectError> {
    let parent_identity = captured_io::FileIdentity::from_path(parent)?;
    let temporary = parent.join(".namespace.owner.partial");
    let mut temporary_identity = None;
    let result = (|| -> Result<(), ProjectError> {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        temporary_identity = Some(captured_io::FileIdentity::from_file(&file)?);
        file.write_all(magic)?;
        file.sync_all()?;
        drop(file);
        ensure_same_root(root, root_identity)?;
        if !parent_identity.matches_path(parent)? {
            return Err(ProjectError::Invalid(
                "media staging namespace moved during creation".into(),
            ));
        }
        // The complete marker appears exclusively; another importer never sees a partial marker.
        fs::hard_link(&temporary, marker)?;
        Ok(())
    })();
    let same_root = ensure_same_root(root, root_identity).is_ok();
    let same_parent = parent_identity.matches_path(parent).unwrap_or(false);
    let same_temporary = temporary_identity
        .as_ref()
        .is_some_and(|saved| saved.matches_path(&temporary).unwrap_or(false));
    // On Windows the identity owns a file handle; close it before removing our temporary link.
    drop(temporary_identity);
    if same_root && same_parent && same_temporary {
        let _ = fs::remove_file(&temporary);
    }
    if result.is_err() && same_root && same_parent {
        // This succeeds only when the namespace we created is still empty.
        let _ = fs::remove_dir(parent);
    }
    result
}

fn file_equals(file: &mut File, expected: &[u8]) -> Result<bool, ProjectError> {
    if file.metadata()?.len() != expected.len() as u64 {
        return Ok(false);
    }
    let mut offset = 0usize;
    let mut buffer = [0u8; 8192];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(offset == expected.len());
        }
        let Some(end) = offset.checked_add(count) else {
            return Ok(false);
        };
        if expected.get(offset..end) != Some(&buffer[..count]) {
            return Ok(false);
        }
        offset = end;
    }
}

fn protected_alias(
    project: &Project,
    root: &Path,
    identity: &captured_io::FileIdentity,
    bytes: &[u8],
) -> Result<bool, ProjectError> {
    if identity.matches_path(&project.scene_path)? {
        return Ok(true);
    }
    for font in &project.scene.fonts {
        if identity.matches_path(&root.join(&font.path))? {
            return Ok(true);
        }
    }
    if let Some(audio) = &project.scene.audio {
        for asset in &audio.assets {
            if identity.matches_path(&root.join(&asset.path))? {
                return Ok(true);
            }
        }
    }
    for asset in &project.scene.assets {
        if identity.matches_path(&root.join(&asset.path))?
            && project
                .render_inputs
                .asset_bytes
                .get(&asset.id)
                .is_none_or(|captured| captured.as_ref() != bytes)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn choose_destination(
    project: &Project,
    root: &Path,
    hash: blake3::Hash,
    extension: &str,
    bytes: &[u8],
    source_identity: &captured_io::FileIdentity,
    selected: &Path,
) -> Result<(String, Option<captured_io::FileIdentity>), ProjectError> {
    let paths = project
        .scene
        .fonts
        .iter()
        .map(|font| font.path.as_str())
        .chain(project.scene.assets.iter().map(|asset| asset.path.as_str()))
        .chain(
            project
                .scene
                .audio
                .iter()
                .flat_map(|audio| audio.assets.iter().map(|asset| asset.path.as_str())),
        )
        .map(|path| {
            let configured = root.join(path);
            // Existing symlinked parents can alias an otherwise missing destination.
            configured
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .zip(configured.file_name())
                .map_or(configured.clone(), |(parent, name)| parent.join(name))
        })
        .collect::<Vec<_>>();
    // At most two full same-sized comparisons keep duplicate detection bounded.
    let mut comparisons = 0u8;
    for index in 0..=project
        .captured_limits
        .max_assets
        .min(4096)
        .saturating_add(16)
    {
        let name = if extension == "glb" {
            if index > 0 {
                return Err(ProjectError::Invalid(
                    "content-addressed GLB destination is occupied".into(),
                ));
            }
            format!("rve-model-{}.glb", hash.to_hex())
        } else {
            format!("rve-import-{}-{index}.{extension}", hash.to_hex())
        };
        let destination = root.join(&name);
        let scene_path_match = project.scene_path.parent() == destination.parent()
            && project
                .scene_path
                .file_name()
                .and_then(|part| part.to_str())
                .is_some_and(|part| part.eq_ignore_ascii_case(&name));
        if scene_path_match || crate::contains_internal_component(&destination) {
            continue;
        }
        let configured_match = paths.iter().any(|path| {
            path.parent() == destination.parent()
                && path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|v| v.eq_ignore_ascii_case(&name))
        });
        match fs::symlink_metadata(&destination) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !configured_match => {
                return Ok((name, None));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(metadata)
                if metadata.file_type().is_file()
                    && metadata.len() == bytes.len() as u64
                    && comparisons < 2 =>
            {
                comparisons += 1;
                let mut file = open_regular(&destination)?;
                let identity = captured_io::FileIdentity::from_file(&file)?;
                // A hard link to the external source is not an independent project copy.
                if (!identity.matches(source_identity)
                    || (extension == "glb" && selected == destination))
                    && !protected_alias(project, root, &identity, bytes)?
                    && file_equals(&mut file, bytes)?
                {
                    return Ok((name, Some(identity)));
                }
            }
            Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(ProjectError::Invalid(
        "cannot reserve a unique copied media name".into(),
    ))
}
