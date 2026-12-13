//! Add an immutable, project-local image capture to an existing project snapshot.

use crate::{Project, ProjectError, input_declarations};
use rve_scene::{Asset, AssetKind, Scene};
use std::{
    collections::BTreeMap,
    path::{Component, Path},
    sync::Arc,
};

impl Project {
    /// Capture one project-local PNG or SVG without reopening previously captured inputs.
    ///
    /// `scene` is the current editable draft and must retain the original input
    /// declarations. `asset_id` is a new scene asset ID. The result contains the
    /// additional declaration and its immutable bytes, together with the source
    /// dimensions. Callers must guard asynchronous publication against changes to
    /// their draft and can add a layer with `snapshot_with_scene` afterwards.
    ///
    /// The source path remains a project-relative file reference. This operation
    /// does not copy it or guarantee that its bytes remain unchanged on disk after
    /// capture; callers publishing a scene must account for that distinction.
    pub fn snapshot_with_image_asset(
        &self,
        mut scene: Scene,
        selected: &Path,
        asset_id: &str,
    ) -> Result<(Self, [f64; 2]), ProjectError> {
        let invalid = |message: &str| ProjectError::Invalid(message.to_owned());
        if self.in_memory {
            return Err(invalid("memory-only projects cannot import files"));
        }
        if self.scene.authoring.is_some()
            || !self.scene.authoring_instances.is_empty()
            || scene.authoring.is_some()
            || !scene.authoring_instances.is_empty()
        {
            // A plain asset addition cannot rewrite compiler-owned receipts.
            return Err(invalid(
                "image import requires an unmanaged scene; edit managed content through its source",
            ));
        }
        // Input edits retain the original host policy instead of raising custom admission limits.
        let limits = self.captured_limits.clone();
        self.render_inputs
            .validate(&self.scene, &limits)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        scene.validate_with_limits(&limits).map_err(|errors| {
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
        if scene.assets.iter().any(|asset| asset.id == asset_id) {
            return Err(invalid("asset ID is already in use"));
        }

        let root = self.root.canonicalize()?;
        let selected = if selected.is_absolute() {
            selected.to_path_buf()
        } else {
            root.join(selected)
        };
        let selected = selected.canonicalize()?;
        let relative = selected
            .strip_prefix(&root)
            .map_err(|_| invalid("select a PNG or SVG inside the project directory"))?;
        // Scene paths use portable slash-separated UTF-8 even on Windows.
        let mut path = String::new();
        for component in relative.components() {
            let Component::Normal(part) = component else {
                return Err(invalid("image path must be project-relative"));
            };
            let part = part
                .to_str()
                .ok_or_else(|| invalid("image path must be UTF-8"))?;
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            if path.len() > 4096 {
                return Err(invalid("image path is too long"));
            }
        }
        if !rve_scene::safe_relative_path(&path) {
            return Err(invalid("image path is not a safe project-relative path"));
        }
        let kind = match selected
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png") => AssetKind::Png,
            Some("svg") => AssetKind::Svg,
            _ => return Err(invalid("only PNG and SVG images can be imported")),
        };
        scene.assets.push(Asset {
            id: asset_id.to_owned(),
            path: path.clone(),
            kind,
        });
        scene.validate_with_limits(&limits).map_err(|errors| {
            ProjectError::Invalid(format!("scene validation failed: {errors:?}"))
        })?;
        // Include the new declaration in the budget before opening or parsing media.
        crate::captured_io::write_bounded_scene(
            &scene,
            self.captured_scene_byte_ceiling,
            std::io::sink(),
        )?;

        // Role checks bind to the file descriptor that will supply the captured bytes.
        let file = rve_graphics::open_project_asset(&root, Path::new(&path))
            .map_err(|error| ProjectError::Invalid(format!("image asset {path}: {error}")))?;
        let opened_metadata = file.metadata()?;
        if !opened_metadata.is_file() {
            return Err(invalid("image asset must be a regular file"));
        }
        let aliases_selected = |existing: &Path| {
            crate::captured_io::aliases_opened_file(existing, &selected, &opened_metadata)
        };
        if aliases_selected(&self.scene_path)? {
            return Err(invalid("the scene file cannot also be an image asset"));
        }
        for font in &self.scene.fonts {
            if aliases_selected(&root.join(&font.path))? {
                return Err(invalid("an image asset cannot share a captured font file"));
            }
        }
        if let Some(audio) = &self.scene.audio {
            for asset in &audio.assets {
                if aliases_selected(&root.join(&asset.path))? {
                    return Err(invalid("an image asset cannot share a captured audio file"));
                }
            }
        }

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
        // Read and bound the same descriptor that supplied the admitted metadata.
        let format_limit = match kind {
            AssetKind::Svg => rve_graphics::MAX_SVG_INPUT_BYTES as u64,
            _ => limits.max_asset_bytes,
        };
        let bytes = crate::captured_io::read_captured_asset(
            file,
            &opened_metadata,
            limits.max_asset_bytes.min(remaining).min(format_limit),
            &mut || false,
            "image",
        )
        .map_err(|error| ProjectError::Invalid(format!("image asset {path}: {error}")))?;
        for asset in &self.scene.assets {
            let same_path = asset.path == path || aliases_selected(&root.join(&asset.path))?;
            if same_path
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
        self.snapshot_with_admitted_image(scene, asset_id, &path, kind, Arc::from(bytes))
    }

    // The linked and staged importers validate and retain the same immutable bytes.
    pub(crate) fn snapshot_with_admitted_image(
        &self,
        scene: Scene,
        asset_id: &str,
        path: &str,
        kind: AssetKind,
        bytes: Arc<[u8]>,
    ) -> Result<(Self, [f64; 2]), ProjectError> {
        let limits = self.captured_limits.clone();
        let invalid = |message: &str| ProjectError::Invalid(message.to_owned());
        let captured_hashes = |inputs: &BTreeMap<String, Arc<[u8]>>| {
            inputs
                .iter()
                .map(|(id, bytes)| (id.clone(), blake3::hash(bytes).to_hex().to_string()))
                .collect::<Vec<_>>()
        };
        let dimensions = match kind {
            AssetKind::Png => {
                let image =
                    rve_graphics::rasterize_png(&bytes, &rve_graphics::PngLimits::default())
                        .map_err(|error| {
                            ProjectError::Invalid(format!("invalid PNG {path}: {error}"))
                        })?;
                [f64::from(image.width), f64::from(image.height)]
            }
            AssetKind::Svg => {
                rve_graphics::prepare_svg_raster(&bytes, 1, 1, &rve_graphics::SvgLimits::default())
                    .map_err(|error| ProjectError::Invalid(format!("invalid SVG {path}: {error}")))?
                    .source_viewport_size()
            }
            AssetKind::Clip | AssetKind::Hdr | AssetKind::Glb => {
                unreachable!("selected image kind is restricted above")
            }
        };
        if !dimensions
            .into_iter()
            .all(|value| value.is_finite() && value > 0.0)
        {
            return Err(invalid(
                "image source dimensions must be finite and positive",
            ));
        }

        let mut snapshot = self.clone();
        snapshot
            .render_inputs
            .asset_bytes
            .insert(asset_id.to_owned(), bytes);
        // Admission runs against the exact owned bytes, while the old provider Arcs remain shared.
        snapshot
            .render_inputs
            .validate(&scene, &limits)
            .map_err(|error| ProjectError::Invalid(error.to_string()))?;
        snapshot.media_asset_hashes = captured_hashes(&snapshot.render_inputs.asset_bytes);
        snapshot.input_fingerprint = snapshot.render_inputs.fingerprint();
        snapshot.binding_fingerprint = snapshot.render_inputs.binding_fingerprint();
        snapshot.captured_input_declarations = input_declarations(&scene)?;
        Ok((snapshot.snapshot_with_scene(scene)?, dimensions))
    }
}
