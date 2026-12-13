//! Capture one project-local clip while retaining the project's existing inputs.

use crate::{Project, ProjectError};
use rve_scene::{FrameRate, Scene};
use std::path::Path;

/// Display size and source clock derived from the exact captured video bytes.
///
/// The sample count is container metadata, not a guarantee that every frame
/// will decode successfully. Embedded audio remains outside this clip path.
#[derive(Clone, Debug)]
pub struct CapturedVideoMetadata {
    pub width: u32,
    pub height: u32,
    pub source_fps: FrameRate,
    pub sample_count: u64,
}

impl Project {
    /// Add a project-local AV1/MP4 source to a captured draft without reopening its existing inputs.
    ///
    /// The returned project owns the new immutable source bytes and provider. Its
    /// existing providers and memory pools are shared with this project, including
    /// when either snapshot is retained in editor history. The caller may add an
    /// authored video layer afterwards using `snapshot_with_scene`.
    ///
    /// The scene stores a linked relative path; it does not pin bytes on disk or
    /// make future project reopens independent of later source changes. Callers
    /// publishing asynchronous edits must also verify the current draft identity.
    #[cfg(feature = "clip-decode")]
    pub fn snapshot_with_video_asset(
        &self,
        mut scene: Scene,
        selected: &Path,
        asset_id: &str,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(Self, CapturedVideoMetadata), ProjectError> {
        use crate::input_declarations;
        use rve_scene::{Asset, AssetKind};
        use std::{collections::BTreeMap, path::Component, sync::Arc};

        let invalid = |message: &str| ProjectError::Invalid(message.to_owned());
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if self.in_memory {
            return Err(invalid("memory-only projects cannot import files"));
        }
        if self.scene.authoring.is_some()
            || !self.scene.authoring_instances.is_empty()
            || scene.authoring.is_some()
            || !scene.authoring_instances.is_empty()
        {
            // Direct additions cannot alter recipe-owned input declarations.
            return Err(invalid(
                "video import requires an unmanaged scene; edit managed content through its source",
            ));
        }

        // Project-specific limits may be stricter than the defaults used by other hosts.
        let limits = &self.captured_limits;
        self.render_inputs
            .validate(&self.scene, limits)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        scene.validate_with_limits(limits).map_err(|errors| {
            ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
        })?;
        crate::captured_io::write_bounded_scene(
            &self.scene,
            self.captured_scene_byte_ceiling,
            std::io::sink(),
        )?;
        crate::captured_io::write_bounded_scene(
            &scene,
            self.captured_scene_byte_ceiling,
            std::io::sink(),
        )?;
        if input_declarations(&self.scene)? != self.captured_input_declarations
            || input_declarations(&scene)? != self.captured_input_declarations
        {
            return Err(invalid(
                "font, asset, audio, clock or analysis declarations differ from the captured project",
            ));
        }
        if !self.captured_providers.matches(&self.render_inputs)
            || self.render_inputs.binding_fingerprint() != self.binding_fingerprint
        {
            return Err(invalid(
                "captured renderer inputs changed since the project snapshot",
            ));
        }
        let captured_hashes = |inputs: &BTreeMap<String, Arc<[u8]>>| {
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
            return Err(invalid(
                "captured input identities no longer match their original snapshot",
            ));
        }
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if scene.assets.len() >= limits.max_assets {
            return Err(invalid("scene asset count budget exceeded"));
        }
        if asset_id.is_empty()
            || asset_id.len() > 128
            || !asset_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(invalid(
                "asset ID must contain 1–128 ASCII letters, digits, dots, underscores or hyphens",
            ));
        }
        if scene.assets.iter().any(|asset| asset.id == asset_id)
            || self.render_inputs.clip_providers.contains_key(asset_id)
        {
            return Err(invalid("asset ID is already in use"));
        }

        let root = self.root.canonicalize()?;
        let selected = if selected.is_absolute() {
            selected.to_path_buf()
        } else {
            root.join(selected)
        }
        .canonicalize()?;
        let relative = selected
            .strip_prefix(&root)
            .map_err(|_| invalid("select an MP4 inside the project directory"))?;
        // Canonical scene paths remain slash-separated on every supported host.
        let mut path = String::new();
        for component in relative.components() {
            let Component::Normal(part) = component else {
                return Err(invalid("video path must be project-relative"));
            };
            let part = part
                .to_str()
                .ok_or_else(|| invalid("video path must be UTF-8"))?;
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            if path.len() > 4096 {
                return Err(invalid("video path is too long"));
            }
        }
        if !rve_scene::safe_relative_path(&path) {
            return Err(invalid("video path is not a safe project-relative path"));
        }
        if !selected
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
        {
            return Err(invalid("only AV1 video in an MP4 file can be imported"));
        }
        scene.assets.push(Asset {
            id: asset_id.to_owned(),
            path: path.clone(),
            kind: AssetKind::Clip,
        });
        // This also rejects clip declarations in scene versions older than 24.
        scene.validate_with_limits(limits).map_err(|errors| {
            ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
        })?;
        // Admit the expanded declaration before allocating or decoding media bytes.
        crate::captured_io::write_bounded_scene(
            &scene,
            self.captured_scene_byte_ceiling,
            std::io::sink(),
        )?;

        let occupied =
            self.render_inputs
                .asset_bytes
                .values()
                .try_fold(0_u64, |total, bytes| {
                    total
                        .checked_add(bytes.len() as u64)
                        .ok_or_else(|| invalid("asset snapshot byte count overflow"))
                })?;
        let remaining = limits
            .max_total_asset_bytes
            .checked_sub(occupied)
            .ok_or_else(|| invalid("asset snapshot byte budget exceeded"))?;
        let file = rve_graphics::open_project_asset(&root, Path::new(&path))
            .map_err(|error| ProjectError::Invalid(format!("video asset {path}: {error}")))?;
        let opened_metadata = file.metadata()?;
        if !opened_metadata.is_file() {
            return Err(invalid("video asset must be a regular file"));
        }
        // Compare the opened file identity too, so a path replacement cannot hide a Unix hardlink alias.
        let aliases_selected = |existing: &Path| {
            crate::captured_io::aliases_opened_file(existing, &selected, &opened_metadata)
        };
        if aliases_selected(&self.scene_path)? {
            return Err(invalid("the scene file cannot also be a video asset"));
        }
        for font in &self.scene.fonts {
            if aliases_selected(&root.join(&font.path))? {
                return Err(invalid("a video asset cannot share a captured font file"));
            }
        }
        if let Some(audio) = &self.scene.audio {
            for asset in &audio.assets {
                if aliases_selected(&root.join(&asset.path))? {
                    return Err(invalid("a video asset cannot share a captured audio file"));
                }
            }
        }
        let bytes = crate::captured_io::read_captured_asset(
            file,
            &opened_metadata,
            limits.max_asset_bytes.min(remaining),
            &mut cancelled,
            "video",
        )?;
        for asset in &self.scene.assets {
            if (asset.path == path || aliases_selected(&root.join(&asset.path))?)
                && self
                    .render_inputs
                    .asset_bytes
                    .get(&asset.id)
                    .is_none_or(|captured| captured.as_ref() != bytes.as_slice())
            {
                return Err(invalid(
                    "an existing asset at this path has different captured bytes; reopen the project before importing",
                ));
            }
        }
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        self.snapshot_with_admitted_video(scene, asset_id, Arc::from(bytes), &mut cancelled)
    }

    // Reuse the captured provider admission without reopening the selected source.
    #[cfg(feature = "clip-decode")]
    pub(crate) fn snapshot_with_admitted_video(
        &self,
        scene: Scene,
        asset_id: &str,
        bytes: std::sync::Arc<[u8]>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(Self, CapturedVideoMetadata), ProjectError> {
        use crate::input_declarations;
        use std::{collections::BTreeMap, sync::Arc};
        let limits = &self.captured_limits;
        let captured_hashes = |inputs: &BTreeMap<String, Arc<[u8]>>| {
            inputs
                .iter()
                .map(|(id, bytes)| (id.clone(), blake3::hash(bytes).to_hex().to_string()))
                .collect::<Vec<_>>()
        };
        // The provider and renderer must hold the identical captured source allocation.
        let (provider, metadata) =
            self.native_clip_context
                .admit_clip(asset_id, Arc::clone(&bytes), cancelled)?;
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let mut snapshot = self.clone();
        snapshot
            .render_inputs
            .asset_bytes
            .insert(asset_id.to_owned(), bytes);
        snapshot
            .captured_providers
            .clips
            .insert(asset_id.to_owned(), Arc::clone(&provider));
        snapshot
            .render_inputs
            .clip_providers
            .insert(asset_id.to_owned(), provider);
        snapshot
            .render_inputs
            .validate(&scene, limits)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        snapshot.media_asset_hashes = captured_hashes(&snapshot.render_inputs.asset_bytes);
        snapshot.input_fingerprint = snapshot.render_inputs.fingerprint();
        snapshot.binding_fingerprint = snapshot.render_inputs.binding_fingerprint();
        snapshot.captured_input_declarations = input_declarations(&scene)?;
        let metadata = CapturedVideoMetadata {
            width: metadata.width,
            height: metadata.height,
            source_fps: metadata.source_fps,
            sample_count: metadata.sample_count,
        };
        Ok((snapshot.snapshot_with_scene(scene)?, metadata))
    }

    /// A build without the optional native decoder cannot inspect a video source.
    #[cfg(not(feature = "clip-decode"))]
    pub fn snapshot_with_video_asset(
        &self,
        _scene: Scene,
        _selected: &Path,
        _asset_id: &str,
        _cancelled: impl FnMut() -> bool,
    ) -> Result<(Self, CapturedVideoMetadata), ProjectError> {
        Err(ProjectError::Invalid(
            "video import requires the clip-decode feature".into(),
        ))
    }
}
