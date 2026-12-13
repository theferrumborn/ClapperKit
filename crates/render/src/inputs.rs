//! Immutable, bounded input snapshots shared by hashing and actual rendering.

use crate::{MAX_FONT_BYTES, MAX_TOTAL_FONT_BYTES, RenderError};
use rve_scene::{ResourceLimits, Scene};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

/// Model-local texture assets retain their own declaration and captured-byte scope.
pub struct NativeModelTextures {
    pub bindings: Arc<rve_scene::texture3d::TextureBindings3d>,
    pub declarations: Vec<rve_scene::Asset>,
    pub bytes: BTreeMap<String, Arc<[u8]>>,
}

/// One resolved model and any immutable textures belonging to that model.
pub struct ResolvedNativeModel {
    pub scene: Arc<rve_scene::scene3d::Scene3d>,
    pub textures: Option<Arc<NativeModelTextures>>,
    pub animation_frames: Option<u64>,
}

/// Borrowed bytes for snapshot validation without cloning the project or model maps.
pub(crate) trait NativeTextureInputs {
    fn texture_bytes(&self) -> &BTreeMap<String, Arc<[u8]>>;
}
impl NativeTextureInputs for RendererInputs {
    fn texture_bytes(&self) -> &BTreeMap<String, Arc<[u8]>> {
        &self.asset_bytes
    }
}
impl NativeTextureInputs for NativeModelTextures {
    fn texture_bytes(&self) -> &BTreeMap<String, Arc<[u8]>> {
        &self.bytes
    }
}

/// Resolves one immutable captured GLB into the native render vocabulary.
pub trait NativeModelProvider: Send + Sync {
    /// Identity includes conversion behavior and captured source identity.
    fn identity(&self) -> blake3::Hash;
    /// Digest of the exact captured GLB bytes, before conversion.
    fn source_digest(&self) -> blake3::Hash;
    /// A project can cache the light policy of an immutable GLB, or inspect the captured bytes.
    fn requires_scene_lights(&self) -> Option<bool> {
        None
    }
    /// Captured providers can classify animation without reparsing their immutable source.
    fn requires_animation(&self) -> Option<bool> {
        None
    }
    fn resolve(
        &self,
        model: &rve_scene::scene3d::Scene3dAsset,
        fps: rve_scene::FrameRate,
    ) -> Result<Arc<rve_scene::scene3d::Scene3d>, RenderError>;

    /// Providers with textures override this while existing plain providers stay compatible.
    fn resolve_native(
        &self,
        model: &rve_scene::scene3d::Scene3dAsset,
        fps: rve_scene::FrameRate,
    ) -> Result<ResolvedNativeModel, RenderError> {
        Ok(ResolvedNativeModel {
            scene: self.resolve(model, fps)?,
            textures: None,
            animation_frames: None,
        })
    }
}

/// Immutable, host-supplied root-audio analysis; arbitrary scene code is never executed.
pub trait AudioEnvelopeProvider: Send + Sync {
    fn identity(&self) -> blake3::Hash;
    fn scene_signature(&self) -> blake3::Hash;
    fn resident_bytes(&self) -> u64;
    fn window_samples(&self) -> u32;
    fn measure(&self) -> rve_scene::AudioEnvelopeMeasure;
    fn sample_frame(
        &self,
        fps: rve_scene::FrameRate,
        sample: rve_scene::FrameSample,
    ) -> Result<f32, String>;
}

/// Identity of the root mix declaration, excluding word cues which do not affect PCM mixing.
pub fn audio_scene_signature(scene: &Scene) -> Result<blake3::Hash, RenderError> {
    let audio = scene
        .audio
        .as_ref()
        .ok_or_else(|| RenderError::InputSnapshot("audio timeline is missing".into()))?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-root-audio-declaration-v1");
    // Stream bounded declarations directly into the hash without a per-frame JSON buffer.
    serde_json::to_writer(
        &mut hash,
        &(
            scene.fps,
            scene.duration_frames,
            audio.sample_rate,
            audio.channels,
            &audio.assets,
            &audio.tracks,
        ),
    )
    .map_err(|error| RenderError::InputSnapshot(error.to_string()))?;
    Ok(hash.finalize())
}

#[derive(Clone)]
pub struct RendererInputs {
    pub font_bytes: BTreeMap<String, Arc<[u8]>>,
    pub asset_bytes: BTreeMap<String, Arc<[u8]>>,
    pub kernels: Arc<crate::kernels::TrustedKernelRegistry>,
    pub audio_envelope: Option<Arc<dyn AudioEnvelopeProvider>>,
    /// Captured clip sources, keyed by scene asset ID. Empty until a host
    /// supplies available clip decoding; rendering then fails explicitly.
    pub clip_providers: BTreeMap<String, Arc<dyn crate::ClipFrameProvider>>,
    /// Captured model converters keyed by the declared GLB asset ID.
    pub model_providers: BTreeMap<String, Arc<dyn NativeModelProvider>>,
}

impl Default for RendererInputs {
    fn default() -> Self {
        Self {
            font_bytes: BTreeMap::new(),
            asset_bytes: BTreeMap::new(),
            kernels: crate::kernels::TrustedKernelRegistry::builtin(),
            audio_envelope: None,
            clip_providers: BTreeMap::new(),
            model_providers: BTreeMap::new(),
        }
    }
}

impl fmt::Debug for RendererInputs {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lengths = |map: &BTreeMap<String, Arc<[u8]>>| {
            map.iter()
                .map(|(id, bytes)| (id.clone(), bytes.len()))
                .collect::<BTreeMap<_, _>>()
        };
        formatter
            .debug_struct("RendererInputs")
            .field("font_bytes", &lengths(&self.font_bytes))
            .field("asset_bytes", &lengths(&self.asset_bytes))
            .field("kernels", &self.kernels)
            .field(
                "audio_envelope",
                &self
                    .audio_envelope
                    .as_ref()
                    .map(|provider| provider.identity()),
            )
            .field(
                "clip_providers",
                &self.clip_providers.keys().collect::<Vec<_>>(),
            )
            .field(
                "model_providers",
                &self.model_providers.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl RendererInputs {
    pub(super) fn validate_audio_envelope(&self, scene: &Scene) -> Result<(), RenderError> {
        if self
            .audio_envelope
            .as_ref()
            .is_some_and(|provider| provider.resident_bytes() > 1_048_576)
        {
            return Err(RenderError::ResourceLimit(
                "audio envelope provider metadata",
            ));
        }
        if let Some((window, measure)) = scene.audio_envelope_spec() {
            let provider = self.audio_envelope.as_ref().ok_or_else(|| {
                RenderError::InputSnapshot("audio-driven scene requires a captured envelope".into())
            })?;
            // The source is admitted even if every driving layer is inactive on this frame.
            if provider.window_samples() != window || provider.measure() != measure {
                return Err(RenderError::InputSnapshot(
                    "captured envelope settings differ from scene".into(),
                ));
            }
            if provider.scene_signature() != audio_scene_signature(scene)? {
                return Err(RenderError::InputSnapshot(
                    "captured envelope belongs to a different root audio timeline".into(),
                ));
            }
        }
        Ok(())
    }
    /// The captured provider for one clip asset, if this host supplied decoding.
    pub fn clip_provider(&self, asset: &str) -> Option<&Arc<dyn crate::ClipFrameProvider>> {
        self.clip_providers.get(asset)
    }

    /// Identity of the exact immutable font, asset and trusted-program snapshots.
    pub fn fingerprint(&self) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-renderer-inputs-v1");
        for (tag, values) in [
            (b"font".as_slice(), &self.font_bytes),
            (b"asset".as_slice(), &self.asset_bytes),
        ] {
            // Sorted IDs and explicit lengths distinguish every input role and concatenation.
            hash.update(&(tag.len() as u64).to_le_bytes());
            hash.update(tag);
            hash.update(&(values.len() as u64).to_le_bytes());
            for (id, bytes) in values {
                hash.update(&(id.len() as u64).to_le_bytes());
                hash.update(id.as_bytes());
                hash.update(&(bytes.len() as u64).to_le_bytes());
                hash.update(bytes);
            }
        }
        hash.update(self.kernels.fingerprint().as_bytes());
        if let Some(envelope) = &self.audio_envelope {
            // A prepared frame cannot be reused with a different captured audio provider.
            hash.update(b"audio-envelope-v1");
            hash.update(envelope.identity().as_bytes());
        }
        for (id, provider) in &self.clip_providers {
            // Source bytes, decode configuration and color conversion are bound by identity.
            hash.update(b"clip-provider-v1");
            hash.update(&(id.len() as u64).to_le_bytes());
            hash.update(id.as_bytes());
            hash.update(provider.identity().as_bytes());
            hash.update(&provider.resident_bytes().to_le_bytes());
        }
        for (id, provider) in &self.model_providers {
            // An empty map contributes no bytes, preserving legacy input identities.
            hash.update(b"native-model-provider-v1");
            hash.update(&(id.len() as u64).to_le_bytes());
            hash.update(id.as_bytes());
            hash.update(provider.identity().as_bytes());
            hash.update(provider.source_digest().as_bytes());
        }
        hash.finalize()
    }

    /// Stable semantic bindings, independent of a clip provider's changing cache occupancy.
    pub fn binding_fingerprint(&self) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        // This domain must remain distinct from the full admission/owner fingerprint.
        hash.update(b"rve-renderer-bindings-v1");
        for (tag, values) in [
            (b"font".as_slice(), &self.font_bytes),
            (b"asset".as_slice(), &self.asset_bytes),
        ] {
            hash.update(&(tag.len() as u64).to_le_bytes());
            hash.update(tag);
            hash.update(&(values.len() as u64).to_le_bytes());
            for (id, bytes) in values {
                hash.update(&(id.len() as u64).to_le_bytes());
                hash.update(id.as_bytes());
                hash.update(&(bytes.len() as u64).to_le_bytes());
                hash.update(bytes);
            }
        }
        hash.update(self.kernels.fingerprint().as_bytes());
        if let Some(envelope) = &self.audio_envelope {
            hash.update(b"audio-envelope-v1");
            hash.update(envelope.identity().as_bytes());
        }
        for (id, provider) in &self.clip_providers {
            hash.update(b"clip-provider-v1");
            hash.update(&(id.len() as u64).to_le_bytes());
            hash.update(id.as_bytes());
            hash.update(provider.identity().as_bytes());
            // Resident bytes are mutable accounting, not the captured source binding.
        }
        for (id, provider) in &self.model_providers {
            hash.update(b"native-model-provider-v1");
            hash.update(&(id.len() as u64).to_le_bytes());
            hash.update(id.as_bytes());
            hash.update(provider.identity().as_bytes());
            hash.update(provider.source_digest().as_bytes());
        }
        hash.finalize()
    }

    pub fn load(scene: &Scene, project_root: &Path) -> Result<Self, RenderError> {
        Self::load_with_limits(scene, project_root, &ResourceLimits::default())
    }

    pub fn load_with_limits(
        scene: &Scene,
        project_root: &Path,
        limits: &ResourceLimits,
    ) -> Result<Self, RenderError> {
        Self::load_with_limits_and_kernels(
            scene,
            project_root,
            limits,
            crate::kernels::TrustedKernelRegistry::builtin(),
        )
    }

    pub fn load_with_kernels(
        scene: &Scene,
        project_root: &Path,
        kernels: Arc<crate::kernels::TrustedKernelRegistry>,
    ) -> Result<Self, RenderError> {
        Self::load_with_limits_and_kernels(scene, project_root, &ResourceLimits::default(), kernels)
    }

    pub fn load_with_limits_and_kernels(
        scene: &Scene,
        project_root: &Path,
        limits: &ResourceLimits,
        kernels: Arc<crate::kernels::TrustedKernelRegistry>,
    ) -> Result<Self, RenderError> {
        scene
            .validate_with_limits(limits)
            .map_err(crate::validation_error)?;
        let root = project_root.canonicalize()?;
        if !root.is_dir() {
            return Err(RenderError::FontPath(root.display().to_string()));
        }
        let mut result = Self {
            kernels,
            ..Self::default()
        };
        let mut font_total = 0_u64;
        for font in &scene.fonts {
            // Hashing and font parsing retain the exact same Arc-backed snapshot, never reopen paths.
            let bytes = rve_graphics::read_project_asset(
                &root,
                Path::new(&font.path),
                limits.max_font_bytes.min(MAX_FONT_BYTES),
            )
            .map_err(|error| RenderError::FontPath(format!("{}: {error}", font.path)))?;
            font_total = font_total
                .checked_add(bytes.len() as u64)
                .ok_or(RenderError::ResourceLimit("font snapshot bytes"))?;
            if bytes.is_empty() || font_total > MAX_TOTAL_FONT_BYTES {
                return Err(RenderError::InvalidFont(font.id.clone()));
            }
            result.font_bytes.insert(font.id.clone(), Arc::from(bytes));
        }
        let mut asset_total = 0_u64;
        for asset in &scene.assets {
            let bytes = rve_graphics::read_project_asset(
                &root,
                Path::new(&asset.path),
                // Bound HDR independently while retaining the aggregate captured-asset budget.
                if asset.kind == rve_scene::AssetKind::Hdr {
                    limits.max_asset_bytes.min(rve_scene::MAX_HDR_ASSET_BYTES)
                } else if asset.kind == rve_scene::AssetKind::Glb {
                    limits.max_asset_bytes.min(rve_scene::MAX_GLB_ASSET_BYTES)
                } else {
                    limits.max_asset_bytes
                },
            )
            .map_err(|error| RenderError::Asset(error.to_string()))?;
            asset_total = asset_total
                .checked_add(bytes.len() as u64)
                .ok_or(RenderError::ResourceLimit("asset snapshot bytes"))?;
            if asset_total > limits.max_total_asset_bytes {
                return Err(RenderError::ResourceLimit("aggregate asset snapshot bytes"));
            }
            result
                .asset_bytes
                .insert(asset.id.clone(), Arc::from(bytes));
        }
        result.validate(scene, limits)?;
        Ok(result)
    }

    /// Check the authored declarations and immutable byte ceilings before installing providers.
    pub fn validate_captured_bytes(
        &self,
        scene: &Scene,
        limits: &ResourceLimits,
    ) -> Result<(), RenderError> {
        // Public callers must not bypass declaration uniqueness or other scene admission rules.
        scene.validate_with_limits(limits).map_err(|errors| {
            RenderError::Validation(format!("scene validation failed: {errors:?}"))
        })?;
        if self.font_bytes.len() != scene.fonts.len()
            || self.asset_bytes.len() != scene.assets.len()
        {
            return Err(RenderError::InputSnapshot(
                "input IDs do not exactly match scene declarations".to_owned(),
            ));
        }
        let mut total = 0_u64;
        for font in &scene.fonts {
            let bytes = self
                .font_bytes
                .get(&font.id)
                .ok_or_else(|| RenderError::MissingFont(font.id.clone()))?;
            total = total
                .checked_add(bytes.len() as u64)
                .ok_or(RenderError::ResourceLimit("font snapshot bytes"))?;
            if bytes.is_empty()
                || bytes.len() as u64 > limits.max_font_bytes.min(MAX_FONT_BYTES)
                || total > MAX_TOTAL_FONT_BYTES
            {
                return Err(RenderError::InvalidFont(font.id.clone()));
            }
        }
        total = 0;
        for asset in &scene.assets {
            let bytes = self
                .asset_bytes
                .get(&asset.id)
                .ok_or_else(|| RenderError::InputSnapshot(format!("missing asset {}", asset.id)))?;
            total = total
                .checked_add(bytes.len() as u64)
                .ok_or(RenderError::ResourceLimit("asset snapshot bytes"))?;
            if (asset.kind == rve_scene::AssetKind::Hdr
                && bytes.len() as u64 > rve_scene::MAX_HDR_ASSET_BYTES)
                || (asset.kind == rve_scene::AssetKind::Glb
                    && bytes.len() as u64 > rve_scene::MAX_GLB_ASSET_BYTES)
                || bytes.len() as u64 > limits.max_asset_bytes
                || total > limits.max_total_asset_bytes
            {
                return Err(RenderError::ResourceLimit("asset snapshot bytes"));
            }
        }
        Ok(())
    }

    /// Admit captured bytes and their resolved renderer bindings.
    pub fn validate(&self, scene: &Scene, limits: &ResourceLimits) -> Result<(), RenderError> {
        self.validate_captured_bytes(scene, limits)?;
        for (id, provider) in &self.model_providers {
            let asset = scene.assets.iter().find(|asset| asset.id == *id);
            let source = self.asset_bytes.get(id);
            if !asset.is_some_and(|asset| asset.kind == rve_scene::AssetKind::Glb)
                || !source.is_some_and(|bytes| blake3::hash(bytes) == provider.source_digest())
            {
                return Err(RenderError::InputSnapshot(format!(
                    "model provider {id} does not match a captured GLB source"
                )));
            }
        }
        if !self.model_providers.is_empty() {
            // Raw project capture precedes provider attachment. Once any provider is installed,
            // validate every referenced model and the combined source budget before rendering.
            scene
                .validate_with_resolved_models(limits, &mut |model| {
                    let provider = self
                        .model_providers
                        .get(&model.asset)
                        .ok_or_else(|| format!("missing model provider for {}", model.asset))?;
                    let resolved = provider
                        .resolve_native(model, scene.fps)
                        .map_err(|error| error.to_string())?;
                    if resolved.scene.width != model.width
                        || resolved.scene.height != model.height
                        || resolved.scene.clear_rgba != model.clear_rgba
                    {
                        return Err(format!(
                            "model provider {} returned a different viewport",
                            model.asset
                        ));
                    }
                    let textures = resolved
                        .textures
                        .map(|scope| (Arc::clone(&scope.bindings), scope.declarations.clone()));
                    Ok(rve_scene::ResolvedScene3d {
                        scene: resolved.scene,
                        textures,
                        animation_frames: resolved.animation_frames,
                    })
                })
                .map_err(|errors| {
                    RenderError::Validation(format!("resolved model validation failed: {errors:?}"))
                })?;
        }
        self.kernels.validate_scene(scene)?;
        crate::vector::validate_inputs(scene, self, limits)?;
        crate::text_plan::validate_inputs(scene, self)?;
        Ok(())
    }
}

pub(super) struct SharedBytes(pub Arc<[u8]>);
impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
