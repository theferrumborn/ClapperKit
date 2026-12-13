//! Captured GLB resolution shared by project opening, preview and export.
use crate::{CapturedProviders, Project, ProjectError, captured_io, input_declarations};
use rve_import3d::{
    ConvertLimits, GltfAnimationSelection, GltfImportOptions, prepared::PreparedModelCache,
};
use rve_render::{
    NativeModelProvider, NativeModelTextures, RenderError, RendererInputs, ResolvedNativeModel,
};
use rve_scene::{
    Asset, AssetKind, Content, FrameRate, ResourceLimits, Scene, scene3d::Scene3dAsset,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

// All model aliases in a project share these retained conversion and fitted-scene budgets.
const MAX_ENTRIES: usize = 4;
const MAX_RETAINED_BYTES: u64 = 16 * 1024 * 1024;

struct FittedEntry {
    source: Arc<[u8]>,
    model: Scene3dAsset,
    fps: FrameRate,
    scene: Arc<rve_scene::scene3d::Scene3d>,
    textures: Option<Arc<NativeModelTextures>>,
    animation_frames: Option<u64>,
    bytes: u64,
}

#[derive(Default)]
struct FittedCache {
    entries: Vec<FittedEntry>,
    bytes: u64,
}

pub(crate) struct SharedModels {
    pub(crate) conversion: PreparedModelCache,
    fitted: Mutex<FittedCache>,
    pub(crate) limits: ConvertLimits,
}

impl std::fmt::Debug for SharedModels {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedModels")
            .finish_non_exhaustive()
    }
}

pub(crate) fn context(limits: &ResourceLimits) -> Arc<SharedModels> {
    Arc::new(SharedModels {
        conversion: PreparedModelCache::new(MAX_ENTRIES, MAX_RETAINED_BYTES),
        fitted: Mutex::new(FittedCache::default()),
        limits: ConvertLimits {
            max_bytes: limits.max_asset_bytes.min(rve_scene::MAX_GLB_ASSET_BYTES),
            max_buffer_bytes: limits.max_asset_bytes.min(rve_scene::MAX_GLB_ASSET_BYTES),
            ..Default::default()
        },
    })
}

struct CapturedModel {
    source: Arc<[u8]>,
    digest: blake3::Hash,
    identity: blake3::Hash,
    requires_scene_lights: bool,
    requires_animation: bool,
    shared: Arc<SharedModels>,
}

impl NativeModelProvider for CapturedModel {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }

    fn source_digest(&self) -> blake3::Hash {
        self.digest
    }

    fn requires_scene_lights(&self) -> Option<bool> {
        Some(self.requires_scene_lights)
    }

    fn requires_animation(&self) -> Option<bool> {
        Some(self.requires_animation)
    }

    fn resolve(
        &self,
        model: &Scene3dAsset,
        fps: FrameRate,
    ) -> Result<Arc<rve_scene::scene3d::Scene3d>, RenderError> {
        Ok(self.resolve_native(model, fps)?.scene)
    }

    fn resolve_native(
        &self,
        model: &Scene3dAsset,
        fps: FrameRate,
    ) -> Result<ResolvedNativeModel, RenderError> {
        let mut cache =
            self.shared.fitted.lock().map_err(|_| {
                RenderError::InputSnapshot("captured model cache is poisoned".into())
            })?;
        if let Some(entry) = cache.entries.iter().find(|entry| {
            // Compare exact bytes as well as options, so digest collisions cannot select another model.
            (Arc::ptr_eq(&entry.source, &self.source)
                || entry.source.as_ref() == self.source.as_ref())
                && entry.model.width == model.width
                && entry.model.height == model.height
                && entry.model.clear_rgba == model.clear_rgba
                && entry.model.pbr == model.pbr
                && entry.model.scene_lights == model.scene_lights
                && entry.model.animation == model.animation
                && entry.fps == fps
        }) {
            return Ok(ResolvedNativeModel {
                scene: Arc::clone(&entry.scene),
                textures: entry.textures.clone(),
                animation_frames: entry.animation_frames,
            });
        }
        let options = GltfImportOptions {
            metallic_roughness_pbr: model.pbr,
            scene_lights: model.scene_lights,
            animation: model
                .animation
                .map_or(GltfAnimationSelection::Rest, |index| {
                    GltfAnimationSelection::Index(index as usize)
                }),
            fps,
            max_frames: 4096,
        };
        let prepared = if model.animation.is_some() {
            self.shared
                .conversion
                .prepare_animated_embedded_textured_glb(
                    Arc::clone(&self.source),
                    &self.shared.limits,
                    &options,
                )
        } else {
            self.shared.conversion.prepare_static_embedded_textured_glb(
                Arc::clone(&self.source),
                &self.shared.limits,
                &options,
            )
        }
        .map_err(|error| RenderError::InputSnapshot(format!("captured GLB: {error}")))?;
        let mut conversion = prepared.into_owned().conversion;
        let animation_frames = conversion.animation.as_ref().map(|info| info.output_frames);
        let content = rve_import3d::placement::fitted_content(
            &mut conversion,
            model.width,
            model.height,
            model.clear_rgba,
        )
        .map_err(RenderError::InputSnapshot)?;
        let (scene, bindings) = match content {
            Content::Scene3d { scene } => (scene, None),
            Content::Scene3dTextured { scene, textures } => (scene, Some(textures)),
            _ => {
                return Err(RenderError::InputSnapshot(
                    "unexpected captured GLB content".into(),
                ));
            }
        };
        let mut bytes = rve_scene::scene3d_memory::source_owned_bytes(&scene, "captured model")
            .map_err(|error| RenderError::InputSnapshot(error.to_string()))?
            .checked_add(model.asset.len() as u64)
            .and_then(|bytes| {
                bytes.checked_add(
                    self.source
                        .len()
                        .checked_next_multiple_of(std::mem::align_of::<usize>())?
                        as u64,
                )
            })
            // Both the scene and the retained source have independent Arc headers.
            .and_then(|bytes| bytes.checked_add((4 * std::mem::size_of::<usize>()) as u64))
            .ok_or(RenderError::ResourceLimit("captured model cache bytes"))?;
        let textures = if let Some(bindings) = bindings {
            let mut declarations = Vec::with_capacity(conversion.asset_files.len());
            let mut assets = BTreeMap::new();
            let mut png_total = 0_u64;
            for image in conversion.asset_files {
                let length = image.png.len() as u64;
                png_total = png_total
                    .checked_add(length)
                    .ok_or(RenderError::ResourceLimit("captured model PNG bytes"))?;
                if length > self.shared.limits.max_bytes
                    || png_total > self.shared.limits.max_buffer_bytes
                {
                    return Err(RenderError::ResourceLimit("captured model PNG bytes"));
                }
                let path = format!("rve-model-{}.png", blake3::hash(&image.png).to_hex());
                declarations.push(Asset {
                    id: image.id.clone(),
                    path,
                    kind: AssetKind::Png,
                });
                if assets
                    .insert(image.id, Arc::<[u8]>::from(image.png))
                    .is_some()
                {
                    return Err(RenderError::InputSnapshot(
                        "duplicate captured model PNG ID".into(),
                    ));
                }
            }
            let binding_bytes = bindings
                .validate(
                    &scene,
                    &declarations,
                    rve_scene::texture3d::MAX_TEXTURE_BINDING_BYTES_3D,
                )
                .map_err(|error| RenderError::InputSnapshot(error.to_string()))?;
            // Charge retained PNG bytes, binding owners, declarations and conservative map metadata.
            bytes = bytes
                .checked_add(binding_bytes)
                .and_then(|total| {
                    assets.values().try_fold(total, |sum, png| {
                        let aligned = png
                            .len()
                            .checked_next_multiple_of(std::mem::align_of::<usize>())?;
                        sum.checked_add(aligned as u64)?
                            .checked_add((2 * std::mem::size_of::<usize>()) as u64)
                    })
                })
                .and_then(|total| {
                    total.checked_add(
                        (declarations.capacity() * std::mem::size_of::<Asset>()) as u64,
                    )
                })
                .and_then(|total| {
                    total.checked_add(
                        (assets.len()
                            * (16 * std::mem::size_of::<(String, Arc<[u8]>)>()
                                + 16 * std::mem::size_of::<usize>()))
                            as u64,
                    )
                })
                .and_then(|total| {
                    declarations.iter().try_fold(total, |sum, asset| {
                        sum.checked_add((asset.id.capacity() + asset.path.capacity()) as u64)
                    })
                })
                .and_then(|total| {
                    assets
                        .keys()
                        .try_fold(total, |sum, id| sum.checked_add(id.capacity() as u64))
                })
                .and_then(|total| {
                    total.checked_add(
                        (std::mem::size_of::<NativeModelTextures>()
                            + 6 * std::mem::size_of::<usize>()) as u64,
                    )
                })
                .ok_or(RenderError::ResourceLimit(
                    "captured model texture cache bytes",
                ))?;
            Some(Arc::new(NativeModelTextures {
                bindings,
                declarations,
                bytes: assets,
            }))
        } else {
            if !conversion.asset_files.is_empty() {
                return Err(RenderError::InputSnapshot(
                    "unused captured model PNGs".into(),
                ));
            }
            None
        };
        // Account for the actual entry table capacity, including any unused allocated slots.
        if cache.entries.capacity() == 0 && cache.entries.try_reserve_exact(MAX_ENTRIES).is_err() {
            return Ok(ResolvedNativeModel {
                scene,
                textures,
                animation_frames,
            });
        }
        let overhead = (cache.entries.capacity() as u64)
            .checked_mul(std::mem::size_of::<FittedEntry>() as u64)
            .ok_or(RenderError::ResourceLimit("captured model cache metadata"))?;
        if let Some(budget) = MAX_RETAINED_BYTES.checked_sub(overhead)
            && bytes <= budget
        {
            // FIFO and a shared byte ceiling prevent one cache per asset from growing without bound.
            while cache.entries.len() >= MAX_ENTRIES || cache.bytes > budget - bytes {
                let removed = cache.entries.remove(0);
                cache.bytes -= removed.bytes;
            }
            cache.bytes += bytes;
            cache.entries.push(FittedEntry {
                source: Arc::clone(&self.source),
                model: model.clone(),
                fps,
                scene: Arc::clone(&scene),
                textures: textures.clone(),
                animation_frames,
                bytes,
            });
        }
        Ok(ResolvedNativeModel {
            scene,
            textures,
            animation_frames,
        })
    }
}

fn source_requirements(id: &str, source: &[u8]) -> Result<(bool, bool), ProjectError> {
    // Only the source-light extension broadens ordinary static GLB admission.
    let (report, required) = match rve_import3d::inspect_embedded_glb(source) {
        Ok(report) => (report, false),
        Err(_) => (
            rve_import3d::inspect_embedded_glb_with_scene_lights(source)
                .map_err(|error| ProjectError::Invalid(format!("model {id}: {error}")))?,
            true,
        ),
    };
    if !report.is_supported() {
        return Err(ProjectError::Invalid(format!(
            "model {id} must be a supported static GLB"
        )));
    }
    Ok((required, report.animations != 0 || report.skins != 0))
}

pub(crate) fn install(
    scene: &Scene,
    inputs: &mut RendererInputs,
    shared: &Arc<SharedModels>,
    limits: &ResourceLimits,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), ProjectError> {
    inputs.model_providers.retain(|id, _| {
        scene
            .assets
            .iter()
            .any(|asset| asset.id == *id && asset.kind == AssetKind::Glb)
    });
    for asset in scene
        .assets
        .iter()
        .filter(|asset| asset.kind == AssetKind::Glb)
    {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let source = inputs
            .asset_bytes
            .get(&asset.id)
            .ok_or_else(|| ProjectError::Invalid(format!("missing captured model {}", asset.id)))?;
        if source.len() as u64 > shared.limits.max_bytes {
            return Err(ProjectError::Invalid(format!(
                "model {} exceeds its byte budget",
                asset.id
            )));
        }
        let digest = blake3::hash(source);
        if inputs
            .model_providers
            .get(&asset.id)
            .is_some_and(|model| model.source_digest() == digest)
        {
            continue;
        }
        let (requires_scene_lights, requires_animation) = source_requirements(&asset.id, source)?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-linked-glb-provider-v3");
        hash.update(digest.as_bytes());
        let provider = CapturedModel {
            source: Arc::clone(source),
            digest,
            identity: hash.finalize(),
            requires_scene_lights,
            requires_animation,
            shared: Arc::clone(shared),
        };
        inputs
            .model_providers
            .insert(asset.id.clone(), Arc::new(provider));
    }
    validate_references(scene, inputs, limits, cancelled)
}

pub(crate) fn validate_references(
    scene: &Scene,
    inputs: &RendererInputs,
    limits: &ResourceLimits,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), ProjectError> {
    if inputs.model_providers.is_empty() {
        return Ok(());
    }
    // Classifications are captured once with each immutable source. Recheck only
    // the draft's use sites, including removal of its final opted-in layer.
    let mut required = HashMap::new();
    for (id, provider) in &inputs.model_providers {
        let (lights, animation) = match (
            provider.requires_scene_lights(),
            provider.requires_animation(),
        ) {
            (Some(lights), Some(animation)) => (lights, animation),
            // Preserve the contract of external providers predating animated GLBs.
            (Some(lights), None) => (lights, false),
            (None, _) => {
                let bytes = inputs
                    .asset_bytes
                    .get(id)
                    .ok_or_else(|| ProjectError::Invalid(format!("missing captured model {id}")))?;
                source_requirements(id, bytes)?
            }
        };
        if lights || animation {
            required.insert(id.as_str(), (false, true, lights, animation));
        }
    }
    if !required.is_empty() {
        for layer in scene.layers.iter().chain(
            scene
                .compositions
                .iter()
                .flat_map(|composition| composition.layers.iter()),
        ) {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            for content in
                std::iter::once(&layer.content).chain(layer.mask.as_ref().map(|mask| &mask.content))
            {
                if let Content::Scene3dAsset(model) = content
                    && let Some((referenced, opted_in, lights, animation)) =
                        required.get_mut(model.asset.as_str())
                {
                    *referenced = true;
                    *opted_in &= (!*lights || model.scene_lights)
                        && (!*animation || model.animation.is_some());
                }
            }
        }
    }
    // Iterate the ordered provider table when reporting errors for deterministic diagnostics.
    for id in inputs.model_providers.keys() {
        if let Some(&(referenced, opted_in, _, _)) = required.get(id.as_str())
            && !(referenced && opted_in)
        {
            return Err(ProjectError::Invalid(format!(
                "model {id} requires every reference to opt into its source lights and animation"
            )));
        }
    }
    // Linked and embedded sources consume the caller's aggregate 3D budget together.
    let mut was_cancelled = false;
    let validation = scene.validate_with_resolved_models(limits, &mut |model| {
        if cancelled() {
            was_cancelled = true;
            return Err("model admission cancelled".into());
        }
        let provider = inputs
            .model_providers
            .get(&model.asset)
            .ok_or_else(|| format!("model {} has no captured provider", model.asset))?;
        let resolved = provider
            .resolve_native(model, scene.fps)
            .map_err(|error| error.to_string())?;
        Ok(rve_scene::ResolvedScene3d {
            scene: resolved.scene,
            textures: resolved.textures.as_ref().map(|textures| {
                (
                    Arc::clone(&textures.bindings),
                    textures.declarations.clone(),
                )
            }),
            animation_frames: resolved.animation_frames,
        })
    });
    if was_cancelled {
        return Err(ProjectError::Cancelled);
    }
    validation
        .map_err(|errors| ProjectError::Invalid(format!("scene validation failed: {errors:?}")))
}

impl Project {
    /// Admit one already captured GLB without reopening the selected path.
    pub(crate) fn snapshot_with_admitted_model(
        &self,
        scene: Scene,
        asset_id: &str,
        bytes: Arc<[u8]>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Self, ProjectError> {
        let invalid = |message: &str| ProjectError::Invalid(message.into());
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        if self.in_memory
            || self.scene.authoring.is_some()
            || !self.scene.authoring_instances.is_empty()
            || scene.authoring.is_some()
            || !scene.authoring_instances.is_empty()
        {
            return Err(invalid(
                "model import requires an unmanaged file-backed scene",
            ));
        }
        self.render_inputs
            .validate(&self.scene, &self.captured_limits)
            .map_err(|error| invalid(&error.to_string()))?;
        scene
            .validate_with_limits(&self.captured_limits)
            .map_err(|errors| invalid(&format!("scene validation failed: {errors:?}")))?;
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
        if !self.captured_providers.matches(&self.render_inputs)
            || self.render_inputs.binding_fingerprint() != self.binding_fingerprint
            || input_declarations(&self.scene)? != self.captured_input_declarations
        {
            return Err(invalid("captured renderer inputs or declarations changed"));
        }
        let captured_hashes = |inputs: &std::collections::BTreeMap<String, Arc<[u8]>>| {
            inputs
                .iter()
                .map(|(id, data)| (id.clone(), blake3::hash(data).to_hex().to_string()))
                .collect::<Vec<_>>()
        };
        if self.asset_hashes != captured_hashes(&self.render_inputs.font_bytes)
            || self.media_asset_hashes != captured_hashes(&self.render_inputs.asset_bytes)
            || self.audio_asset_hashes != self.captured_audio_asset_hashes
            || self.audio_inputs.hashes() != self.captured_audio_asset_hashes
        {
            return Err(invalid("captured input hashes changed"));
        }
        if self.scene.assets.iter().any(|asset| asset.id == asset_id) {
            return Err(invalid("model asset ID is already in use"));
        }
        let mut prior_declarations = scene.clone();
        let before = prior_declarations.assets.len();
        prior_declarations
            .assets
            .retain(|asset| asset.id != asset_id);
        if before != prior_declarations.assets.len() + 1
            || !scene
                .assets
                .iter()
                .any(|asset| asset.id == asset_id && asset.kind == AssetKind::Glb)
            || input_declarations(&prior_declarations)? != self.captured_input_declarations
        {
            return Err(invalid("model import must add exactly one GLB declaration"));
        }
        let declaration = scene
            .assets
            .iter()
            .find(|asset| asset.id == asset_id)
            .ok_or_else(|| invalid("model declaration missing"))?;
        for asset in self
            .scene
            .assets
            .iter()
            .filter(|asset| asset.path == declaration.path)
        {
            if self
                .render_inputs
                .asset_bytes
                .get(&asset.id)
                .is_none_or(|old| old.as_ref() != bytes.as_ref())
            {
                return Err(invalid(
                    "an existing asset at this path has different captured bytes",
                ));
            }
        }
        let mut candidate = self.clone();
        candidate
            .render_inputs
            .asset_bytes
            .insert(asset_id.to_owned(), bytes);
        // Enforce aggregate asset budgets before hashing or converting the newly added source.
        candidate
            .render_inputs
            .validate_captured_bytes(&scene, &candidate.captured_limits)
            .map_err(|error| invalid(&error.to_string()))?;
        // The new provider and conversion consume only the immutable staged capture.
        install(
            &scene,
            &mut candidate.render_inputs,
            &candidate.model_context,
            &candidate.captured_limits,
            cancelled,
        )?;
        candidate
            .render_inputs
            .validate(&scene, &candidate.captured_limits)
            .map_err(|error| invalid(&error.to_string()))?;
        candidate.media_asset_hashes = captured_hashes(&candidate.render_inputs.asset_bytes);
        candidate.input_fingerprint = candidate.render_inputs.fingerprint();
        candidate.binding_fingerprint = candidate.render_inputs.binding_fingerprint();
        candidate.captured_providers = CapturedProviders::capture(&candidate.render_inputs);
        candidate.captured_input_declarations = input_declarations(&scene)?;
        candidate.snapshot_with_scene(scene)
    }
}
