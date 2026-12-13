//! One bounded exposure owns the exact scene states used by cache, graph and draw execution.
use crate::Backend;
use crate::{Affine, Content, FrameWork, RenderError, Renderer, Scene, scoped_layer_key};
use rve_scene::{EvaluatedVisual, FrameSample};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::Arc;

pub(crate) type Contours = Vec<Vec<(f64, f64)>>;
#[cfg(feature = "gpu")]
type Boundary = Vec<((f64, f64), (f64, f64))>;
pub(super) const MAX_PREPARED_BYTES: usize = 128 * 1024 * 1024;

/// Admitted work-model counters, including repeated instance/source/mask/shutter visits.
/// These are not measured GPU instruction counts or hardware utilization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushPreparationStats {
    pub potential_dab_visits: u64,
    pub tile_reference_visits: u64,
    pub control_visits: u64,
    pub brush_model_work: u64,
    pub filter_model_work: u64,
    pub unique_prepared_plans: u64,
}

/// Conservative glyph-field admission counts; these do not measure GPU instructions or VRAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphFieldPreparationStats {
    pub native_sample_visits: u64,
    pub glyph_pixel_visits: u64,
    pub glyph_field_model_work: u64,
    pub filter_model_work: u64,
    pub unique_prepared_plans: u64,
    pub unique_native_fields: u64,
}

struct LayerPlan {
    placement: crate::camera::LayerPlacement,
    placement_digest: String,
    text: Option<Arc<crate::text_plan::PreparedText>>,
    canvas_text: Option<Arc<crate::text_plan::CanvasTextPlan>>,
    legacy_text: Option<Arc<Vec<crate::GlyphBitmap>>>,
    text_digest: Option<String>,
    vector: Option<Arc<crate::vector::PreparedVector>>,
    brush: Option<Arc<crate::brush::PreparedBrush>>,
    glyph_field: Option<Arc<crate::glyph_field::PreparedGlyphField>>,
    native3d: Option<Arc<crate::scene3d::prepare::PreparedScene3d>>,
    native_clock: Option<(rve_core::FrameSample, u64)>,
    // Texture owners pin the asset snapshot for the lifetime of this exposure.
    native3d_texture: Option<Arc<crate::scene3d::prepared_texture::PreparedTextureOwner3d>>,
    // Provider-local PNG declarations and bytes remain pinned across preflight and drawing.
    native3d_scope: Option<Arc<crate::NativeModelTextures>>,
    #[cfg(feature = "experimental-native3d-mip-cpu")]
    native3d_filtered: Option<
        Arc<
            crate::scene3d::prepared_texture::PreparedTextureOwner3d<
                crate::scene3d::prepare::FootprintPreparedScene3d,
            >,
        >,
    >,
    #[cfg(feature = "experimental-native3d-mip-cpu")]
    native3d_filtered_admission: Option<crate::scene3d::prepared_texture::CpuFilteredAdmission3d>,
    #[cfg(any(feature = "gpu", feature = "experimental-native3d-mip-cpu"))]
    native3d_texture_bindings: Option<Arc<rve_scene::texture3d::TextureBindings3d>>,
    #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
    native3d_texture_work: u64,
    particles: Option<Arc<Contours>>,
    #[cfg(feature = "gpu")]
    boundary: Option<Arc<Boundary>>,
    liquid: Option<Arc<crate::fx::PreparedLiquid>>,
    geometry_digest: Option<String>,
    raster: Option<crate::pixel::PreparedRaster>,
    effect_palettes: Vec<Option<crate::pixel::PreparedPalette>>,
}

pub struct PreparedFrame<'a> {
    scene: &'a Scene,
    frame: u64,
    samples: Vec<FrameSample>,
    audio_values: Vec<f32>,
    trees: Vec<EvaluatedVisual<'a, FrameSample>>,
    temporal: bool,
    owner: u64,
    input_fingerprint: blake3::Hash,
    binding_fingerprint: blake3::Hash,
    plans: Vec<HashMap<String, LayerPlan>>,
    bytes: usize,
    work: FrameWork,
    // Any eviction while preparing makes later raster accesses candidates for another PNG decode.
    asset_generation: u64,
    asset_evicted_in_preparation: bool,
    raster_accesses: u64,
    runtime_png_max: usize,
    runtime_svg_max: usize,
    legacy_retained: HashSet<usize>,
    graph: Option<crate::graph::RenderGraph>,
    /// Snapshotted clip frames for each exposure sample, keyed by scoped layer key.
    clip_frames: Vec<HashMap<String, crate::ClipFrameSnapshot>>,
    owner_palettes: Vec<HashMap<String, crate::pixel::PreparedPalette>>,
    indexed_retained: HashSet<usize>,
    brush_retained: HashSet<usize>,
    glyph_retained: HashSet<usize>,
    glyph_grids_retained: HashSet<usize>,
    #[cfg(feature = "gpu")]
    native3d_gpu_peak: u64,
    #[cfg(feature = "gpu")]
    native3d_gpu_bands: bool,
    #[cfg(feature = "gpu")]
    native3d_gpu_empty_cull: bool,
}

impl<'a> PreparedFrame<'a> {
    /// Snapshot the source frame for every declared clip layer of this exposure.
    ///
    /// Providers are host-supplied immutable sources; their identity is part of
    /// the input fingerprint. Missing providers fail closed rather than drawing
    /// a transparent or stale clip.
    fn prepare_clip_frames(
        &mut self,
        scene: &Scene,
        inputs: &crate::RendererInputs,
    ) -> Result<(), RenderError> {
        let mut frames = Vec::with_capacity(self.trees.len());
        for _ in &self.trees {
            frames.push(HashMap::new());
        }
        for (index, tree) in self.trees.iter().enumerate() {
            collect_clip_frames(scene, inputs, tree, "root", index, &mut frames)?;
        }
        let mut control = frames
            .capacity()
            .checked_mul(std::mem::size_of::<HashMap<String, crate::ClipFrameSnapshot>>())
            .ok_or(RenderError::ResourceLimit("clip snapshot metadata"))?;
        let mut external_storage = HashSet::new();
        for map in &frames {
            control = control
                .checked_add(
                    map.capacity()
                        .checked_mul(
                            std::mem::size_of::<(String, crate::ClipFrameSnapshot)>()
                                + 2 * std::mem::size_of::<usize>(),
                        )
                        .ok_or(RenderError::ResourceLimit("clip snapshot metadata"))?,
                )
                .ok_or(RenderError::ResourceLimit("clip snapshot metadata"))?;
            for (key, snapshot) in map {
                control = control
                    .checked_add(key.capacity())
                    .ok_or(RenderError::ResourceLimit("clip snapshot key bytes"))?;
                if snapshot.frame_memory_budget().is_none()
                    && external_storage.insert(snapshot.pixel_storage_key())
                {
                    // Foreign allocations have no native lease. Charge retained payloads
                    // conservatively, without claiming to bound the provider's earlier work.
                    control = control
                        .checked_add(snapshot.rgba().len())
                        .ok_or(RenderError::ResourceLimit("external clip snapshot bytes"))?;
                }
            }
        }
        control = control
            .checked_add(
                external_storage
                    .capacity()
                    .checked_mul(2 * std::mem::size_of::<usize>())
                    .ok_or(RenderError::ResourceLimit(
                        "external clip snapshot bookkeeping",
                    ))?,
            )
            .ok_or(RenderError::ResourceLimit(
                "external clip snapshot bookkeeping",
            ))?;
        // Native pixels remain covered by the shared ceiling even after cache eviction.
        // Map storage, keys and legacy external payloads also occupy prepared memory.
        self.charge(control)?;
        self.clip_frames = frames;
        Ok(())
    }

    /// The captured frame for one clip layer in one exposure sample.
    pub(crate) fn clip_frame(
        &self,
        sample_index: usize,
        key: &str,
    ) -> Option<&crate::ClipFrameSnapshot> {
        self.clip_frames.get(sample_index)?.get(key)
    }

    /// Stable source-frame identities included in the frame-cache key.
    pub fn clip_identities(&self) -> Vec<(String, blake3::Hash)> {
        let mut identities = Vec::new();
        for map in &self.clip_frames {
            for (key, snapshot) in map {
                identities.push((key.clone(), snapshot.identity()));
            }
        }
        identities.sort_unstable_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.to_hex().cmp(&right.1.to_hex()))
        });
        identities
    }

    /// Frame identities retain their exposure-sample association for cache keys.
    pub fn sampled_clip_identities(&self) -> Vec<(usize, String, blake3::Hash)> {
        let mut identities = Vec::new();
        for (sample_index, map) in self.clip_frames.iter().enumerate() {
            for (key, snapshot) in map {
                identities.push((sample_index, key.clone(), snapshot.identity()));
            }
        }
        identities.sort_unstable_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| left.2.to_hex().cmp(&right.2.to_hex()))
        });
        identities
    }

    pub(crate) fn runtime_raster_reserve(&self, cache: &crate::paint::AssetCache) -> usize {
        let reserve = self.runtime_png_max.max(self.runtime_svg_max);
        let repeat_decode = if reserve != 0
            && (self.asset_generation == u64::MAX
                || self.asset_evicted_in_preparation
                || cache.eviction_generation() != self.asset_generation)
        {
            reserve
        } else {
            0
        };
        // Clip conversion creates a separate temporary f32 RGBA surface even on
        // cache hits. Layer/sample painting is sequential, so reserve its peak once.
        let clip_linear = self
            .clip_frames
            .iter()
            .flat_map(|map| map.values())
            .map(|snapshot| snapshot.rgba().len().saturating_mul(4))
            .max()
            .unwrap_or(0);
        repeat_decode.max(clip_linear)
    }

    fn note_runtime_raster(&mut self, content: &Content, inputs: &crate::RendererInputs) {
        if matches!(
            content,
            Content::Image { .. }
                | Content::ImageRegion { .. }
                | Content::Svg { .. }
                | Content::IndexedImage { .. }
        ) {
            self.raster_accesses = self.raster_accesses.saturating_add(1);
            // Indexed images stay pinned, but their preparation can evict a prior PNG.
            if matches!(content, Content::Image { .. } | Content::ImageRegion { .. })
                && let Some(bytes) = crate::paint::AssetCache::png_decoder_bytes(content, inputs)
            {
                self.runtime_png_max = self.runtime_png_max.max(bytes);
            }
        }
    }

    pub(crate) fn has_audio_envelope(&self) -> bool {
        !self.audio_values.is_empty()
    }
    pub(crate) fn native3d_source_allowance(&self) -> usize {
        // Reserve the admitted source ceiling even for inactive definitions and masks.
        let has_source = self
            .scene
            .layers
            .iter()
            .chain(
                self.scene
                    .compositions
                    .iter()
                    .flat_map(|composition| composition.layers.iter()),
            )
            .any(|layer| {
                matches!(
                    layer.content,
                    Content::Scene3d { .. }
                        | Content::Scene3dTextured { .. }
                        | Content::Scene3dAsset(_)
                ) || layer.mask.as_ref().is_some_and(|mask| {
                    matches!(
                        mask.content,
                        Content::Scene3d { .. }
                            | Content::Scene3dTextured { .. }
                            | Content::Scene3dAsset(_)
                    )
                })
            });
        if has_source {
            rve_scene::ResourceLimits::default().max_scene3d_source_bytes as usize
        } else {
            0
        }
    }

    /// The exact admitted 3D geometry and sampled state used by the selected backend.
    pub fn native3d_digest(&self, index: usize, key: &str) -> Option<String> {
        let plan = self.plans.get(index)?.get(key)?;
        #[cfg(feature = "experimental-native3d-mip-cpu")]
        if let Some(native) = &plan.native3d_filtered {
            return Some(native.digest().to_hex().to_string());
        }
        let digest = match &plan.native3d_texture {
            Some(native) => native.digest(),
            None => plan.native3d.as_ref()?.digest(),
        };
        Some(digest.to_hex().to_string())
    }

    #[cfg(any(
        not(feature = "experimental-native3d-mip-cpu"),
        all(
            feature = "gpu",
            any(
                not(feature = "experimental-native3d-mip-gpu"),
                feature = "gpu-canonical-raster"
            )
        )
    ))]
    pub(crate) fn native3d_texture(
        &self,
        index: usize,
        key: &str,
    ) -> Result<&crate::scene3d::prepared_texture::PreparedTextureOwner3d, RenderError> {
        self.plan(index, key)?
            .native3d_texture
            .as_deref()
            .ok_or_else(|| {
                RenderError::Graph(format!("missing prepared textured 3D scene {index}:{key}"))
            })
    }

    #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
    pub(crate) fn native3d_texture_work(
        &self,
        index: usize,
        key: &str,
    ) -> Result<u64, RenderError> {
        Ok(self.plan(index, key)?.native3d_texture_work)
    }

    #[cfg(feature = "experimental-native3d-mip-cpu")]
    pub(crate) fn native3d_filtered(
        &self,
        index: usize,
        key: &str,
    ) -> Result<
        (
            &crate::scene3d::prepared_texture::PreparedTextureOwner3d<
                crate::scene3d::prepare::FootprintPreparedScene3d,
            >,
            crate::scene3d::prepared_texture::CpuFilteredAdmission3d,
        ),
        RenderError,
    > {
        let plan = self.plan(index, key)?;
        Ok((
            plan.native3d_filtered
                .as_deref()
                .ok_or_else(|| RenderError::Graph("missing filtered native 3D owner".into()))?,
            plan.native3d_filtered_admission
                .ok_or_else(|| RenderError::Graph("missing filtered native 3D admission".into()))?,
        ))
    }

    // GPU plans carry the same captured texture owner as the CPU filtered reference.
    #[cfg(all(
        feature = "experimental-native3d-mip-gpu",
        not(feature = "gpu-canonical-raster")
    ))]
    pub(crate) fn native3d_filtered_gpu(
        &self,
        index: usize,
        key: &str,
    ) -> Result<
        &crate::scene3d::prepared_texture::PreparedTextureOwner3d<
            crate::scene3d::prepare::FootprintPreparedScene3d,
        >,
        RenderError,
    > {
        self.plan(index, key)?
            .native3d_filtered
            .as_deref()
            .ok_or_else(|| RenderError::Graph("missing filtered GPU owner".into()))
    }

    #[cfg(all(
        feature = "experimental-native3d-mip-gpu",
        not(feature = "gpu-canonical-raster")
    ))]
    pub(crate) fn native3d_filtered_gpu_plans(
        &self,
    ) -> impl Iterator<
        Item = (
            &crate::scene3d::prepared_texture::PreparedTextureOwner3d<
                crate::scene3d::prepare::FootprintPreparedScene3d,
            >,
            &rve_scene::texture3d::TextureBindings3d,
            Option<&crate::NativeModelTextures>,
        ),
    > {
        self.plans
            .iter()
            .flat_map(|plans| plans.values())
            .filter_map(|plan| {
                Some((
                    plan.native3d_filtered.as_deref()?,
                    plan.native3d_texture_bindings.as_deref()?,
                    plan.native3d_scope.as_deref(),
                ))
            })
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn native3d_texture_plans(
        &self,
    ) -> impl Iterator<
        Item = (
            &crate::scene3d::prepared_texture::PreparedTextureOwner3d,
            &rve_scene::texture3d::TextureBindings3d,
            Option<&crate::NativeModelTextures>,
        ),
    > {
        self.plans
            .iter()
            .flat_map(|plans| plans.values())
            .filter_map(|plan| {
                Some((
                    plan.native3d_texture.as_deref()?,
                    plan.native3d_texture_bindings.as_deref()?,
                    plan.native3d_scope.as_deref(),
                ))
            })
    }

    pub(crate) fn native3d(
        &self,
        index: usize,
        key: &str,
    ) -> Result<&Arc<crate::scene3d::prepare::PreparedScene3d>, RenderError> {
        self.plan(index, key)?.native3d.as_ref().ok_or_else(|| {
            RenderError::Graph(format!("missing prepared native 3D scene {index}:{key}"))
        })
    }

    pub(crate) fn native_clock(
        &self,
        index: usize,
        key: &str,
    ) -> Result<(rve_core::FrameSample, u64), RenderError> {
        self.plan(index, key)?
            .native_clock
            .ok_or_else(|| RenderError::Graph("missing native clock".into()))
    }
    pub(crate) fn native3d_scope(
        &self,
        index: usize,
        key: &str,
    ) -> Result<Option<&crate::NativeModelTextures>, RenderError> {
        Ok(self.plan(index, key)?.native3d_scope.as_deref())
    }

    pub(crate) fn preflight_cpu_native3d(
        &self,
        headroom: u64,
        _inputs: &crate::RendererInputs,
    ) -> Result<(), RenderError> {
        // Every exposure sample and mask is checked before a CPU target is allocated or painted.
        for plan in self.plans.iter().flat_map(|plans| plans.values()) {
            if let Some(native) = &plan.native3d {
                crate::scene3d::cpu::CpuViewport3d::preflight(native, headroom)
                    .map_err(|cause| RenderError::Validation(cause.to_string()))?;
            }
            if let Some(native) = &plan.native3d_texture {
                crate::scene3d::cpu::CpuViewport3d::preflight(native.geometry().scene(), headroom)
                    .map_err(|cause| RenderError::Validation(cause.to_string()))?;
            }
            #[cfg(feature = "experimental-native3d-mip-cpu")]
            if let Some(native) = &plan.native3d_filtered {
                let bindings = plan
                    .native3d_texture_bindings
                    .as_ref()
                    .ok_or_else(|| RenderError::Graph("missing filtered bindings".into()))?;
                let admission = plan
                    .native3d_filtered_admission
                    .ok_or_else(|| RenderError::Graph("missing filtered admission".into()))?;
                // The retained owner is already included in prepared metadata, so add it back once.
                let room = headroom
                    .checked_add(native.retained_bytes())
                    .ok_or(RenderError::ResourceLimit("filtered native CPU headroom"))?;
                native.preflight_cpu_filtered(
                    bindings,
                    plan.native3d_scope.as_deref().map_or(
                        _inputs as &dyn crate::inputs::NativeTextureInputs,
                        |scope| scope,
                    ),
                    crate::scene3d::prepare::PreparationBudget3d::default(),
                    room,
                    admission.total_work,
                )?;
            }
        }
        Ok(())
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn native3d_plans(
        &self,
    ) -> impl Iterator<Item = &crate::scene3d::prepare::PreparedScene3d> {
        self.plans
            .iter()
            .flat_map(|plans| plans.values())
            .filter_map(|plan| plan.native3d.as_deref())
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn native3d_gpu_peak(&self) -> u64 {
        self.native3d_gpu_peak
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn native3d_gpu_bands(&self) -> bool {
        self.native3d_gpu_bands
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn native3d_gpu_empty_cull(&self) -> bool {
        self.native3d_gpu_empty_cull
    }
    #[cfg(all(test, feature = "gpu-canonical-bands"))]
    pub(crate) fn force_full_native3d_carriers_for_test(&mut self) {
        self.native3d_gpu_bands = false;
        self.native3d_gpu_empty_cull = false;
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn native3d_shared_work(&self) -> Result<u64, RenderError> {
        // This is the same shared exposure accounting used during preparation.
        self.work
            .visual_filter_work
            .checked_add(self.work.brush_work)
            .and_then(|work| work.checked_add(self.work.glyph_field_work))
            .and_then(|work| work.checked_add(self.work.native3d_work))
            .ok_or(RenderError::ResourceLimit(
                "native 3D GPU exposure work arithmetic",
            ))
    }
    /// Exact model totals include every source/mask/instance/shutter visit, including cached plans.
    pub fn glyph_field_stats(&self) -> Option<GlyphFieldPreparationStats> {
        (!self.glyph_retained.is_empty()).then_some(GlyphFieldPreparationStats {
            native_sample_visits: self.work.glyph_native_samples,
            glyph_pixel_visits: self.work.glyph_pixel_visits,
            glyph_field_model_work: self.work.glyph_field_work,
            filter_model_work: self.work.visual_filter_work,
            unique_prepared_plans: self.glyph_retained.len() as u64,
            unique_native_fields: self.glyph_grids_retained.len() as u64,
        })
    }

    /// Identity of the actual native scalar samples and canonical per-sample geometry.
    pub fn glyph_field_digest(&self, index: usize, key: &str) -> Option<String> {
        Some(
            self.plans
                .get(index)?
                .get(key)?
                .glyph_field
                .as_ref()?
                .digest(),
        )
    }

    pub(crate) fn glyph_field(
        &self,
        index: usize,
        key: &str,
    ) -> Result<&Arc<crate::glyph_field::PreparedGlyphField>, RenderError> {
        self.plan(index, key)?.glyph_field.as_ref().ok_or_else(|| {
            RenderError::Graph(format!("missing prepared glyph field {index}:{key}"))
        })
    }

    /// Exposes the same admitted counters used before any frame-cache reuse or draw submission.
    pub fn brush_stats(&self) -> Option<BrushPreparationStats> {
        (!self.brush_retained.is_empty()).then_some(BrushPreparationStats {
            potential_dab_visits: self.work.brush_dabs as u64,
            tile_reference_visits: self.work.brush_references as u64,
            control_visits: self.work.brush_controls as u64,
            brush_model_work: self.work.brush_work,
            filter_model_work: self.work.visual_filter_work,
            unique_prepared_plans: self.brush_retained.len() as u64,
        })
    }
    /// Identity of the exact ordered dabs, sampling matrices and grain used by both backends.
    pub fn brush_digest(&self, index: usize, key: &str) -> Option<String> {
        Some(
            self.plans
                .get(index)?
                .get(key)?
                .brush
                .as_ref()?
                .digest()
                .to_hex()
                .to_string(),
        )
    }
    pub(crate) fn brush(
        &self,
        index: usize,
        key: &str,
    ) -> Result<&Arc<crate::brush::PreparedBrush>, RenderError> {
        self.plan(index, key)?
            .brush
            .as_ref()
            .ok_or_else(|| RenderError::Graph(format!("missing prepared brush {index}:{key}")))
    }
    /// Canonical effective raster state; absent legacy bilinear sampling preserves its old identity.
    pub fn pixel_raster_digest(&self, index: usize, key: &str) -> Option<String> {
        self.raster(index, key)?.digest()
    }
    /// Quantizer classification and effective lookup share the exact admitted rational sample.
    pub fn pixel_effect_palette_digest(
        &self,
        index: usize,
        key: &str,
        effect: usize,
    ) -> Option<String> {
        Some(self.effect_palette(index, key, effect)?.digest(true))
    }
    /// Owner-final selection retains its base palette because nearest classification uses its order.
    pub fn pixel_owner_palette_digest(&self, index: usize, path: &str) -> Option<String> {
        Some(self.owner_palette(index, path)?.digest(true))
    }
    pub(crate) fn raster(&self, index: usize, key: &str) -> Option<&crate::pixel::PreparedRaster> {
        self.plans.get(index)?.get(key)?.raster.as_ref()
    }
    pub(crate) fn effect_palette(
        &self,
        index: usize,
        key: &str,
        effect: usize,
    ) -> Option<&crate::pixel::PreparedPalette> {
        self.plans
            .get(index)?
            .get(key)?
            .effect_palettes
            .get(effect)?
            .as_ref()
    }
    pub(crate) fn owner_palette(
        &self,
        index: usize,
        path: &str,
    ) -> Option<&crate::pixel::PreparedPalette> {
        self.owner_palettes.get(index)?.get(path)
    }
    pub fn frame(&self) -> u64 {
        self.frame
    }
    pub fn samples(&self) -> &[FrameSample] {
        &self.samples
    }
    pub fn trees(&self) -> &[EvaluatedVisual<'a, FrameSample>] {
        &self.trees
    }
    pub fn is_temporal(&self) -> bool {
        self.temporal
    }
    pub fn metadata_bytes(&self) -> usize {
        self.bytes
    }
    pub fn input_fingerprint(&self) -> blake3::Hash {
        self.input_fingerprint
    }
    /// Semantic input identity; renderer ownership still uses the full fingerprint.
    pub fn binding_fingerprint(&self) -> blake3::Hash {
        self.binding_fingerprint
    }
    pub fn matches_scene(&self, scene: &Scene) -> bool {
        std::ptr::eq(self.scene, scene)
    }
    pub fn layer_is_empty(&self, index: usize, key: &str) -> bool {
        self.plans
            .get(index)
            .and_then(|map| map.get(key))
            .is_none_or(|plan| plan.placement.is_empty())
    }
    pub fn placement_digest(&self, index: usize, key: &str) -> Option<&str> {
        self.plans
            .get(index)?
            .get(key)
            .map(|plan| plan.placement_digest.as_str())
    }
    pub fn geometry_digest(&self, index: usize, key: &str) -> Option<&str> {
        self.plans.get(index)?.get(key)?.geometry_digest.as_deref()
    }
    pub fn text_digest(&self, index: usize, key: &str) -> Option<&str> {
        self.plans.get(index)?.get(key)?.text_digest.as_deref()
    }
    fn plan(&self, index: usize, key: &str) -> Result<&LayerPlan, RenderError> {
        self.plans
            .get(index)
            .and_then(|map| map.get(key))
            .ok_or_else(|| RenderError::Graph(format!("missing prepared layer {index}:{key}")))
    }
    pub(crate) fn placement(
        &self,
        index: usize,
        key: &str,
    ) -> Result<&crate::camera::LayerPlacement, RenderError> {
        Ok(&self.plan(index, key)?.placement)
    }
    pub(crate) fn prepared_text(
        &self,
        index: usize,
        key: &str,
    ) -> Result<Arc<crate::text_plan::PreparedText>, RenderError> {
        self.plan(index, key)?
            .text
            .clone()
            .ok_or_else(|| RenderError::Graph(format!("missing prepared text {index}:{key}")))
    }
    pub(crate) fn canvas_text(
        &self,
        index: usize,
        key: &str,
    ) -> Option<&crate::text_plan::CanvasTextPlan> {
        self.plans.get(index)?.get(key)?.canvas_text.as_deref()
    }
    pub(crate) fn legacy_text(
        &self,
        index: usize,
        key: &str,
    ) -> Result<Arc<Vec<crate::GlyphBitmap>>, RenderError> {
        self.plan(index, key)?.legacy_text.clone().ok_or_else(|| {
            RenderError::Graph(format!("missing prepared legacy text {index}:{key}"))
        })
    }
    pub(crate) fn vector(
        &self,
        index: usize,
        key: &str,
    ) -> Result<Arc<crate::vector::PreparedVector>, RenderError> {
        self.plan(index, key)?
            .vector
            .clone()
            .ok_or_else(|| RenderError::Graph(format!("missing prepared vector {index}:{key}")))
    }
    pub(crate) fn particle_contours(
        &self,
        index: usize,
        key: &str,
    ) -> Result<Arc<Contours>, RenderError> {
        self.plan(index, key)?
            .particles
            .clone()
            .ok_or_else(|| RenderError::Graph(format!("missing prepared particles {index}:{key}")))
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn particle_boundary(
        &self,
        index: usize,
        key: &str,
    ) -> Result<Arc<Boundary>, RenderError> {
        self.plan(index, key)?.boundary.clone().ok_or_else(|| {
            RenderError::Graph(format!("missing prepared particle boundary {index}:{key}"))
        })
    }
    pub(crate) fn liquid(
        &self,
        index: usize,
        key: &str,
    ) -> Result<Arc<crate::fx::PreparedLiquid>, RenderError> {
        self.plan(index, key)?
            .liquid
            .clone()
            .ok_or_else(|| RenderError::Graph(format!("missing prepared liquid {index}:{key}")))
    }
    fn charge(&mut self, bytes: usize) -> Result<(), RenderError> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|bytes| *bytes <= MAX_PREPARED_BYTES)
            .ok_or(RenderError::ResourceLimit(
                "prepared exposure metadata (128 MiB)",
            ))?;
        Ok(())
    }
}

/// Borrow-checked proof that `scene` passed `rve_scene::Scene::validate()` once and cannot be
/// mutated while this handle is alive. Eliminates redundant full-scene/3D-mesh re-validation
/// across multi-frame exports without any `unsafe` code.
pub struct ValidatedScene<'a> {
    scene: &'a Scene,
}

impl<'a> ValidatedScene<'a> {
    pub fn new(scene: &'a Scene) -> Result<Self, RenderError> {
        crate::validate(scene)?;
        Ok(Self { scene })
    }

    pub fn scene(&self) -> &'a Scene {
        self.scene
    }
}

impl Renderer {
    pub fn prepare_frame<'a>(
        &mut self,
        scene: &'a Scene,
        frame: u64,
    ) -> Result<PreparedFrame<'a>, RenderError> {
        let validated = ValidatedScene::new(scene)?;
        self.prepare_frame_validated(&validated, frame)
    }

    pub fn prepare_frame_validated<'a>(
        &mut self,
        validated: &ValidatedScene<'a>,
        frame: u64,
    ) -> Result<PreparedFrame<'a>, RenderError> {
        let scene = validated.scene;
        // Validate captured audio even for dormant drivers and before frame-cache lookup.
        self.inputs.validate_audio_envelope(scene)?;
        if frame >= scene.duration_frames {
            return Err(RenderError::FrameOutside {
                frame,
                duration: scene.duration_frames,
            });
        }
        if self.font_signature != crate::font_signature(scene)
            || self.asset_signature != crate::asset_signature(scene)
        {
            return Err(RenderError::SceneInputsChanged);
        }
        self.inputs.kernels.validate_scene(scene)?;
        let exposure = scene
            .exposure_plan(frame)
            .map_err(crate::validation_error)?;
        // Drop obsolete backend planes before indexed or linear asset decoding can allocate.
        if let Some(cpu) = self.cpu.as_mut() {
            cpu.release_obsolete_preparation_targets(
                scene.width,
                scene.height,
                exposure.enabled,
                !crate::cpu::scene_needs_no_optional_scratch(scene),
                crate::cpu::scene_uses_compact_paint(scene),
            );
        }
        #[cfg(feature = "gpu")]
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.release_obsolete_preparation_targets(scene.width, scene.height, exposure.enabled)?;
        }
        self.frame_work = FrameWork::default();
        self.vectors.begin_frame();
        self.vectors.admit_scene_inputs(scene, &self.inputs)?;
        // Validate inactive text bindings too; temporal cache reuse cannot weaken input admission.
        self.admit_text_features(scene)?;
        // Every indexed binding is checked, including inactive layers and unused definitions.
        admit_indexed_bindings(self, scene)?;
        let mut audio_values = Vec::new();
        if scene.audio_envelope_spec().is_some() {
            let provider = self.inputs.audio_envelope.as_ref().ok_or_else(|| {
                RenderError::InputSnapshot("audio-driven scene requires a captured envelope".into())
            })?;
            // One shared configuration needs only one bounded disk read per root shutter sample.
            audio_values.reserve_exact(exposure.samples.len());
            for sample in &exposure.samples {
                let value = provider
                    .sample_frame(scene.fps, *sample)
                    .map_err(RenderError::InputSnapshot)?;
                if !value.is_finite() || value < 0.0 {
                    return Err(RenderError::InputSnapshot(
                        "invalid sampled audio envelope".into(),
                    ));
                }
                audio_values.push(value);
            }
        }
        let trees = scene
            .evaluate_exposure(&exposure)
            .map_err(crate::validation_error)?;
        let mut prepared = PreparedFrame {
            scene,
            frame,
            samples: exposure.samples,
            audio_values,
            trees,
            temporal: exposure.enabled,
            owner: self.preparation_id,
            input_fingerprint: self.input_fingerprint,
            binding_fingerprint: self.binding_fingerprint,
            plans: Vec::new(),
            bytes: std::mem::size_of::<PreparedFrame<'_>>(),
            work: FrameWork::default(),
            asset_generation: self.asset_cache.eviction_generation(),
            asset_evicted_in_preparation: false,
            raster_accesses: 0,
            runtime_png_max: 0,
            runtime_svg_max: 0,
            legacy_retained: HashSet::new(),
            graph: None,
            clip_frames: Vec::new(),
            owner_palettes: Vec::new(),
            indexed_retained: HashSet::new(),
            brush_retained: HashSet::new(),
            glyph_retained: HashSet::new(),
            glyph_grids_retained: HashSet::new(),
            #[cfg(feature = "gpu")]
            native3d_gpu_peak: 0,
            #[cfg(feature = "gpu")]
            native3d_gpu_bands: false,
            #[cfg(feature = "gpu")]
            native3d_gpu_empty_cull: false,
        };
        prepared.charge(prepared.samples.capacity() * std::mem::size_of::<FrameSample>())?;
        prepared.charge(prepared.audio_values.capacity() * std::mem::size_of::<f32>())?;
        prepared.charge(
            prepared.trees.capacity() * std::mem::size_of::<EvaluatedVisual<'_, FrameSample>>(),
        )?;
        let mut layouts = HashSet::new();
        let mut vectors = HashSet::new();
        let mut boil_plans = HashSet::new();
        // Temporarily move trees out so immutable evaluation can accompany mutable metadata admission.
        let trees = std::mem::take(&mut prepared.trees);
        for (index, tree) in trees.iter().enumerate() {
            prepared.plans.push(HashMap::new());
            prepared.owner_palettes.push(HashMap::new());
            prepare_visual(
                self,
                &mut prepared,
                index,
                tree,
                "root",
                &mut layouts,
                &mut vectors,
                &mut boil_plans,
            )?;
        }
        prepared.trees = trees;
        if !self.inputs.clip_providers.is_empty() {
            // Reserve shared clip payload ceilings beside already-live CPU/GPU targets before
            // a provider starts conversion. This does not admit unbounded codec/parser internals.
            self.admit_raster_preparation_bytes(0, 1024 * 1024 * 1024)?;
        }
        prepared.prepare_clip_frames(scene, &self.inputs)?;
        // The same admitted graph survives cache lookup; its control memory shares the metadata cap.
        let graph = crate::graph::RenderGraph::for_prepared(
            &prepared,
            self.backend,
            MAX_PREPARED_BYTES - prepared.bytes,
        )?;
        graph.validate().map_err(RenderError::Graph)?;
        prepared.charge(graph.metadata_reservation_bytes)?;
        prepared.graph = Some(graph);
        prepared.work = self.frame_work.clone();
        // With one raster access the last preparation lookup left that image resident.
        // Multiple accesses can evict an earlier layer even if the final one is cached.
        let final_generation = self.asset_cache.eviction_generation();
        prepared.asset_evicted_in_preparation |= prepared.raster_accesses > 1
            && (final_generation != prepared.asset_generation || final_generation == u64::MAX);
        prepared.asset_generation = final_generation;
        if self.backend != Backend::Gpu && prepared.native3d_source_allowance() != 0 {
            // Run the complete CPU admission before callers can use a cached frame.
            let empty = crate::cpu::CpuResources::default();
            self.cpu
                .as_ref()
                .unwrap_or(&empty)
                .preflight_prepared(self, scene, &prepared)?;
        }
        #[cfg(feature = "gpu")]
        if let Some(gpu) = self.gpu.as_mut() {
            // Adapter format/limit admission runs even when a later frame cache can reuse pixels.
            let (peak, bands, empty_cull) = gpu.preflight_native3d(&prepared, &self.inputs)?;
            prepared.native3d_gpu_peak = peak;
            prepared.native3d_gpu_bands = bands;
            prepared.native3d_gpu_empty_cull = empty_cull;
        }
        #[cfg(feature = "gpu")]
        if self.backend == Backend::Gpu && prepared.native3d_source_allowance() != 0 {
            // Include nested 2D targets and native GPU attachments before cache lookup as well.
            let mut gpu = self
                .gpu
                .take()
                .ok_or_else(|| RenderError::Graph("missing GPU renderer".into()))?;
            let result = gpu.preflight_prepared(self, scene, &prepared);
            self.gpu = Some(gpu);
            result?;
        }
        Ok(prepared)
    }

    pub fn render_prepared(
        &mut self,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
    ) -> Result<crate::Frame, RenderError> {
        self.draw_prepared(scene, prepared, DeliveryMode::Sync)?
            .rgba()?
            .wait()
    }

    /// Submit one frame. The encoder may wait on another thread while the renderer advances.
    pub fn submit_prepared(
        &mut self,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
    ) -> Result<FrameTicket, RenderError> {
        self.draw_prepared(scene, prepared, DeliveryMode::Async)?
            .rgba()
    }

    /// Request limited-range BT.709 planar bytes for a video pipe. Check for RGBA fallback.
    #[cfg(feature = "gpu")]
    pub fn submit_yuv420_prepared(
        &mut self,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
    ) -> Result<VideoOutput, RenderError> {
        self.draw_prepared(scene, prepared, DeliveryMode::Planar)
    }

    /// Prefer a hardware encoder surface, with RGBA fallback for incompatible inputs.
    #[cfg(all(feature = "gpu", target_os = "macos"))]
    pub fn submit_video_prepared(
        &mut self,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
    ) -> Result<VideoOutput, RenderError> {
        self.draw_prepared(scene, prepared, DeliveryMode::Native)
    }

    fn draw_prepared(
        &mut self,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
        mode: DeliveryMode,
    ) -> Result<VideoOutput, RenderError> {
        self.draw_optional(scene, prepared, mode)?
            .ok_or_else(|| RenderError::Graph("missing independent video output".into()))
    }

    /// After a native frame on this renderer, None repeats that surface at a new timestamp.
    /// Start each stream and restart after any fallback or error with submit_video_prepared.
    #[cfg(all(feature = "gpu", target_os = "macos"))]
    pub fn submit_video_continuation(
        &mut self,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
    ) -> Result<Option<VideoOutput>, RenderError> {
        self.draw_optional(scene, prepared, DeliveryMode::Continuation)
    }

    fn draw_optional(
        &mut self,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
        mode: DeliveryMode,
    ) -> Result<Option<VideoOutput>, RenderError> {
        self.last_diagnostics = None;
        if !prepared.matches_scene(scene)
            || prepared.owner != self.preparation_id
            || prepared.input_fingerprint != self.input_fingerprint
        {
            return Err(RenderError::PreparedFrameMismatch);
        }
        // Drawing starts with preparation costs already charged across every shutter sample.
        self.frame_work = prepared.work.clone();
        let graph = prepared
            .graph
            .as_ref()
            .ok_or_else(|| RenderError::Graph("missing admitted exposure graph".into()))?;
        // CPU drawing uses the prepared plans after the same graph admission check.
        #[cfg(not(feature = "gpu"))]
        let _ = (graph, mode);
        #[cfg(feature = "gpu")]
        if self.backend == Backend::Gpu {
            let mut gpu = self
                .gpu
                .take()
                .ok_or_else(|| RenderError::Gpu("backend unavailable".into()))?;
            let before_readbacks = gpu.readback_count();
            let result = gpu.render_prepared(self, scene, prepared, graph, mode);
            if result.is_ok() {
                self.last_diagnostics = Some(crate::RenderDiagnostics {
                    output_frame: prepared.frame(),
                    exposure_samples: prepared.samples().len() as u64,
                    completed_root_draws: gpu.last_sample_count(),
                    gpu_readbacks: gpu.readback_count().saturating_sub(before_readbacks),
                    temporal_buffer_bytes: gpu.temporal_bytes(),
                    prepared_metadata_bytes: prepared.metadata_bytes() as u64,
                    renderer_peak_admitted_gpu_bytes: gpu.peak_owned_bytes(),
                });
            }
            self.gpu = Some(gpu);
            return result;
        }
        let mut cpu = self.cpu.take().unwrap_or_default();
        // Cinema resolves compute buffers before CPU layer composition.
        crate::scene3d::cinema::take_transfers();
        let result = cpu.render_prepared(self, scene, prepared);
        let (readbacks, peak) = crate::scene3d::cinema::take_transfers();
        if result.is_ok() {
            self.last_diagnostics = Some(crate::RenderDiagnostics {
                output_frame: prepared.frame(),
                exposure_samples: prepared.samples().len() as u64,
                completed_root_draws: cpu.temporal_sample_count(),
                gpu_readbacks: readbacks,
                temporal_buffer_bytes: cpu.temporal_bytes() as u64,
                prepared_metadata_bytes: prepared.metadata_bytes() as u64,
                renderer_peak_admitted_gpu_bytes: peak,
            });
        }
        self.cpu = Some(cpu);
        result
            .map(FrameTicket::ready)
            .map(VideoOutput::Rgba)
            .map(Some)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryMode {
    Sync,
    Async,
    #[cfg(feature = "gpu")]
    Planar,
    #[cfg(all(feature = "gpu", target_os = "macos"))]
    Native,
    #[cfg(all(feature = "gpu", target_os = "macos"))]
    Continuation,
}

pub enum VideoOutput {
    Rgba(FrameTicket),
    #[cfg(feature = "gpu")]
    Yuv420(Yuv420Ticket),
    #[cfg(all(feature = "gpu", target_os = "macos"))]
    Native(crate::NativeFrame),
}

impl VideoOutput {
    fn rgba(self) -> Result<FrameTicket, RenderError> {
        match self {
            Self::Rgba(ticket) => Ok(ticket),
            #[cfg(feature = "gpu")]
            Self::Yuv420(_) => Err(RenderError::Graph("unexpected planar frame".into())),
            #[cfg(all(feature = "gpu", target_os = "macos"))]
            Self::Native(_) => Err(RenderError::Graph("unexpected native frame".into())),
        }
    }
}

// Keep packed video bytes out of the public RGBA frame type.
#[cfg(feature = "gpu")]
pub struct Yuv420Ticket(pub(crate) Box<dyn FnOnce() -> Result<Arc<Vec<u8>>, RenderError> + Send>);

#[cfg(feature = "gpu")]
impl Yuv420Ticket {
    pub fn wait(self) -> Result<Vec<u8>, RenderError> {
        self.wait_shared().map(Arc::unwrap_or_clone)
    }

    // The encoder can borrow a complete immutable frame while the next update is pending.
    pub fn wait_shared(self) -> Result<Arc<Vec<u8>>, RenderError> {
        (self.0)()
    }
}

/// One owned output. Dropping a ticket never prevents reuse of a GPU staging slot.
pub struct FrameTicket(pub(crate) Box<dyn FnOnce() -> Result<crate::Frame, RenderError> + Send>);

impl FrameTicket {
    pub(crate) fn ready(frame: crate::Frame) -> Self {
        Self(Box::new(move || Ok(frame)))
    }

    pub fn wait(self) -> Result<crate::Frame, RenderError> {
        (self.0)()
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_visual(
    renderer: &mut Renderer,
    prepared: &mut PreparedFrame<'_>,
    index: usize,
    tree: &EvaluatedVisual<'_, FrameSample>,
    path: &str,
    layouts: &mut HashSet<usize>,
    vectors: &mut HashSet<usize>,
    boil_plans: &mut HashSet<usize>,
) -> Result<(), RenderError> {
    let fps = prepared.scene.fps;
    let scene_seed = prepared.scene.seed;
    charge_visual_filters(renderer, tree)?;
    if let Some(canvas) = tree.visual.pixel_canvas {
        let palette = crate::pixel::PreparedPalette::new(
            &canvas.palette.colors,
            canvas.palette.cycle.as_ref(),
            fps,
            tree.frame,
            tree.frame,
        )?;
        prepared.charge(
            palette.entries.capacity() * std::mem::size_of::<crate::pixel::PaletteEntry>()
                + path.len()
                + 256,
        )?;
        prepared.owner_palettes[index].insert(path.to_owned(), palette);
    }
    prepared.charge(
        tree.layers.capacity() * std::mem::size_of::<rve_scene::EvaluatedLayer<'_, FrameSample>>(),
    )?;
    for item in &tree.layers {
        let layer = item.layer;
        if layer.text_layout.is_some() && tree.visual.pixel_canvas.is_some() {
            // Glyph-local condensation is not yet admitted by the strict pixel grid contract.
            return Err(RenderError::Validation(
                "Canvas text layout is not supported inside a strict pixel canvas".into(),
            ));
        }
        // A nested visual can switch databases; restore this owner before shaping its content.
        if matches!(
            layer.content,
            Content::Text { .. } | Content::GlyphField { .. }
        ) || layer.mask.as_ref().is_some_and(|mask| {
            matches!(
                mask.content,
                Content::Text { .. } | Content::GlyphField { .. }
            )
        }) {
            renderer.select_font_scope(prepared.scene, tree.scope)?;
        }
        if matches!(layer.content, Content::Composition { .. }) && item.child.is_none() {
            continue;
        }
        let key = scoped_layer_key(path, &layer.id);
        let driven = if let Some(driver) = layer.audio_driver {
            if tree.visual.pixel_canvas.is_some() {
                return Err(RenderError::Validation(
                    "audio-driven strict pixel placement is unsupported".into(),
                ));
            }
            // Values use the root shutter clock even when nested owner clocks reverse or loop.
            let amplitude = *prepared.audio_values.get(index).ok_or_else(|| {
                RenderError::InputSnapshot("missing sampled audio envelope".into())
            })?;
            let value = f64::from(amplitude) * driver.gain + driver.bias;
            if !value.is_finite() {
                return Err(RenderError::Validation(
                    "audio-driven transform overflow".into(),
                ));
            }
            let value = value.clamp(driver.min, driver.max);
            let mut transform = renderer.layer_transform_key_sample(layer, tree.frame, &key)?;
            match driver.property {
                rve_scene::Property::X => transform.x = value,
                rve_scene::Property::Y => transform.y = value,
                rve_scene::Property::ScaleX => transform.scale_x = value,
                rve_scene::Property::ScaleY => transform.scale_y = value,
                rve_scene::Property::RotationDegrees => transform.rotation_degrees = value,
                rve_scene::Property::Opacity => transform.opacity = value,
            }
            Some(transform)
        } else {
            None
        };
        let placement = if tree.visual.pixel_canvas.is_some() {
            renderer.strict_layer_placement_sample(item, tree.frame, &key)?
        } else if driven.is_some() {
            renderer.layer_placement_driven_sample(item, tree.frame, &key, driven)?
        } else {
            renderer.layer_placement_sample(item, tree.frame, &key)?
        };
        if let Some(canvas) = tree.visual.pixel_canvas {
            validate_strict_placement(placement.affine, canvas.cell_px, &key)?;
            if let Some((_, affine)) = placement.mask {
                validate_strict_placement(affine, canvas.cell_px, &crate::scoped_mask_key(&key))?;
            }
        }
        let empty = placement.is_empty();
        let source = placement.affine;
        let mask_placement = placement.mask;
        let digest = placement_hash(&placement);
        let mut plan = empty_plan(placement, digest);
        prepared.charge(std::mem::size_of::<LayerPlan>() + key.capacity() + 512)?;
        for field in [item.liquid.as_ref(), item.mask_liquid.as_ref()]
            .into_iter()
            .flatten()
        {
            prepared.charge(
                field.blobs.capacity() * std::mem::size_of::<rve_scene::EvaluatedLiquidBlob>(),
            )?;
        }
        for field in [item.glyph_field.as_ref(), item.mask_glyph_field.as_ref()]
            .into_iter()
            .flatten()
        {
            // Evaluated f64 circle storage survives with its exact retained exposure tree.
            prepared.charge(
                field.blobs.capacity() * std::mem::size_of::<rve_scene::EvaluatedGlyphBlob>(),
            )?;
        }
        if !empty {
            let local = if layer.content.path_geometry().is_some() {
                layer.vector_sample(tree.frame)
            } else {
                layer.local_sample(tree.frame)
            }
            .ok_or_else(|| RenderError::Validation("inactive sampled content clock".into()))?;
            prepared.note_runtime_raster(&layer.content, &renderer.inputs);
            plan.raster = prepare_raster(
                renderer,
                prepared.scene,
                &layer.content,
                source,
                tree.visual,
                layer.sampling.as_ref().and_then(|sampling| sampling.source),
                tree.frame,
                local,
                &mut prepared.runtime_svg_max,
                &mut prepared.asset_evicted_in_preparation,
            )?;
            charge_raster(prepared, plan.raster.as_ref())?;
            // Vector reveal has its own origin; layer-clock effects retain the ordinary local timeline.
            let effect_local = layer
                .local_sample(tree.frame)
                .ok_or_else(|| RenderError::Validation("inactive palette effect clock".into()))?;
            plan.effect_palettes.reserve_exact(layer.effects.len());
            prepared.charge(
                layer.effects.len() * std::mem::size_of::<Option<crate::pixel::PreparedPalette>>(),
            )?;
            for effect in &layer.effects {
                let palette = if let rve_scene::Effect::PaletteQuantize { palette, .. } = effect {
                    let palette = crate::pixel::PreparedPalette::new(
                        &palette.colors,
                        palette.cycle.as_ref(),
                        fps,
                        tree.frame,
                        effect_local,
                    )?;
                    prepared.charge(
                        palette.entries.capacity()
                            * std::mem::size_of::<crate::pixel::PaletteEntry>(),
                    )?;
                    Some(palette)
                } else {
                    None
                };
                plan.effect_palettes.push(palette);
            }
            source.raster_transform()?;
            let _ = crate::paint::inverse(source)?;
            if layer.text_layout.is_none()
                && (!matches!(layer.content, Content::Text { .. })
                    || !(layer.text_motion.is_some() || layer.karaoke.is_some()))
            {
                let duration = layer
                    .content_duration(prepared.scene.schema_version, tree.visual.duration_frames);
                prepare_content(
                    renderer,
                    prepared,
                    &mut plan,
                    index,
                    tree,
                    &key,
                    &layer.content,
                    source,
                    (local, duration),
                    item.liquid.as_ref(),
                    item.glyph_field.as_ref(),
                    layer.gradient.as_ref(),
                    layer
                        .geometry
                        .as_ref()
                        .and_then(|geometry| geometry.source_boil.as_ref())
                        .map(|modifier| crate::vector_boil::BoilContext {
                            modifier,
                            fps,
                            scene_seed,
                            visual_seed: tree.visual.seed,
                            role: crate::vector_boil::BoilRole::Source,
                        }),
                    vectors,
                    boil_plans,
                )?;
            }
            if layer.text_motion.is_some() || layer.karaoke.is_some() {
                let text = crate::text_plan::prepared_for_renderer_sample(
                    renderer,
                    prepared.scene,
                    layer,
                    &key,
                    local,
                    prepared.samples[index],
                )?;
                charge_text(
                    renderer,
                    &text,
                    source,
                    tree.visual.width,
                    tree.visual.height,
                )?;
                prepared.charge(
                    text.draws.capacity() * std::mem::size_of::<crate::text_plan::ClusterDraw>(),
                )?;
                if layouts.insert(Arc::as_ptr(&text.layout) as usize) {
                    prepared.charge(text.layout.bytes)?;
                }
                // Check composed matrices before a cache hit, including shear/rank and empty clusters.
                for draw in &text.draws {
                    let matrix = crate::text_plan::compose_affines(source, draw.affine);
                    // Individually valid owner/cluster matrices can lose rank after f32 composition.
                    rve_core::Affine2D {
                        a: matrix.a,
                        b: matrix.b,
                        c: matrix.c,
                        d: matrix.d,
                        x: matrix.x,
                        y: matrix.y,
                    }
                    .checked(draw.affine.determinant().abs() < f64::MIN_POSITIVE)
                    .map_err(|_| RenderError::TextGeometry {
                        path: key.clone(),
                        sample: tree.frame,
                    })?;
                    matrix.raster_transform()?;
                    let _ = crate::paint::inverse(matrix)?;
                }
                plan.text_digest = Some(crate::text_plan::digest_plan(&text));
                plan.text = Some(Arc::new(text));
            }
            if layer.text_layout.is_some() {
                let canvas = crate::text_plan::canvas_for_renderer(renderer, layer, &key)?;
                let matrix = crate::text_plan::compose_affines(source, canvas.affine);
                rve_core::Affine2D {
                    a: matrix.a,
                    b: matrix.b,
                    c: matrix.c,
                    d: matrix.d,
                    x: matrix.x,
                    y: matrix.y,
                }
                .checked(false)
                .map_err(|_| RenderError::TextGeometry {
                    path: key.clone(),
                    sample: tree.frame,
                })?;
                matrix.raster_transform()?;
                let _ = crate::paint::inverse(matrix)?;
                charge_canvas_text(
                    renderer,
                    &canvas,
                    matrix,
                    tree.visual.width,
                    tree.visual.height,
                )?;
                if layouts.insert(Arc::as_ptr(&canvas.layout) as usize) {
                    prepared.charge(canvas.layout.bytes)?;
                }
                prepared.charge(
                    std::mem::size_of::<crate::text_plan::CanvasTextPlan>()
                        + 2 * std::mem::size_of::<usize>(),
                )?;
                plan.text_digest = Some(crate::text_plan::digest_canvas(&canvas));
                plan.canvas_text = Some(Arc::new(canvas));
            }
            if let Some(mask) = &layer.mask {
                let (transform, affine) = mask_placement
                    .ok_or_else(|| RenderError::Graph("missing sampled mask placement".into()))?;
                let mask_key = crate::scoped_mask_key(&key);
                let mask_place = crate::camera::LayerPlacement {
                    transform,
                    affine,
                    mask: None,
                };
                let mut mask_plan = empty_plan(mask_place, String::new());
                mask_plan.placement_digest = placement_hash(&mask_plan.placement);
                prepared.charge(std::mem::size_of::<LayerPlan>() + mask_key.capacity() + 512)?;
                if !mask_plan.placement.is_empty() {
                    prepared.note_runtime_raster(&mask.content, &renderer.inputs);
                    mask_plan.raster = prepare_raster(
                        renderer,
                        prepared.scene,
                        &mask.content,
                        affine,
                        tree.visual,
                        layer.sampling.as_ref().and_then(|sampling| sampling.mask),
                        tree.frame,
                        tree.frame,
                        &mut prepared.runtime_svg_max,
                        &mut prepared.asset_evicted_in_preparation,
                    )?;
                    charge_raster(prepared, mask_plan.raster.as_ref())?;
                    prepare_content(
                        renderer,
                        prepared,
                        &mut mask_plan,
                        index,
                        tree,
                        &mask_key,
                        &mask.content,
                        affine,
                        (tree.frame, tree.visual.duration_frames),
                        item.mask_liquid.as_ref(),
                        item.mask_glyph_field.as_ref(),
                        None,
                        layer
                            .geometry
                            .as_ref()
                            .and_then(|geometry| geometry.mask_boil.as_ref())
                            .map(|modifier| crate::vector_boil::BoilContext {
                                modifier,
                                fps,
                                scene_seed,
                                visual_seed: tree.visual.seed,
                                role: crate::vector_boil::BoilRole::Mask,
                            }),
                        vectors,
                        boil_plans,
                    )?;
                }
                prepared.plans[index].insert(mask_key, mask_plan);
            }
            if let Some(child) = &item.child {
                prepare_visual(
                    renderer, prepared, index, child, &key, layouts, vectors, boil_plans,
                )?;
            }
        }
        prepared.plans[index].insert(key, plan);
    }
    Ok(())
}

fn empty_plan(placement: crate::camera::LayerPlacement, placement_digest: String) -> LayerPlan {
    LayerPlan {
        placement,
        placement_digest,
        text: None,
        canvas_text: None,
        legacy_text: None,
        text_digest: None,
        vector: None,
        brush: None,
        glyph_field: None,
        native3d: None,
        native_clock: None,
        native3d_texture: None,
        native3d_scope: None,
        #[cfg(feature = "experimental-native3d-mip-cpu")]
        native3d_filtered: None,
        #[cfg(feature = "experimental-native3d-mip-cpu")]
        native3d_filtered_admission: None,
        #[cfg(any(feature = "gpu", feature = "experimental-native3d-mip-cpu"))]
        native3d_texture_bindings: None,
        #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
        native3d_texture_work: 0,
        particles: None,
        #[cfg(feature = "gpu")]
        boundary: None,
        liquid: None,
        geometry_digest: None,
        raster: None,
        effect_palettes: Vec::new(),
    }
}

fn validate_strict_placement(affine: Affine, cell: [u16; 2], key: &str) -> Result<(), RenderError> {
    let coefficients = [affine.a, affine.b, affine.c, affine.d, affine.x, affine.y];
    let aligned = cell
        .into_iter()
        .zip([affine.x, affine.y])
        .all(|(pitch, shift)| pitch != 0 && shift % f64::from(pitch) == 0.0);
    if !aligned
        || coefficients
            .into_iter()
            .any(|value| !value.is_finite() || value.fract() != 0.0 || value.abs() > 1_048_576.0)
    {
        return Err(RenderError::Validation(format!(
            "pixel canvas resolved placement at {key} exceeds the exact bounded integer lattice"
        )));
    }
    Ok(())
}

fn indexed_binding(
    renderer: &mut Renderer,
    content: &Content,
) -> Result<Option<Arc<rve_graphics::IndexedRasterImage>>, RenderError> {
    let Content::IndexedImage { asset, palette, .. } = content else {
        return Ok(None);
    };
    renderer.admit_png_preparation(content)?;
    let image = renderer.asset_cache.get_indexed(asset, &renderer.inputs)?;
    match palette {
        rve_scene::IndexedPalette::Embedded { cycle } => {
            if let Some(cycle) = cycle {
                let errors =
                    cycle.validation_errors(image.palette.len(), "indexed_image.palette.cycle");
                if !errors.is_empty() {
                    return Err(RenderError::Validation(format!("{errors:?}")));
                }
            }
        }
        rve_scene::IndexedPalette::Override { palette } => {
            if usize::from(image.max_index) >= palette.colors.len() {
                return Err(RenderError::Validation(
                    "indexed image exceeds override palette length".into(),
                ));
            }
        }
    }
    Ok(Some(image))
}

fn admit_indexed_bindings(renderer: &mut Renderer, scene: &Scene) -> Result<(), RenderError> {
    for layer in scene.layers.iter().chain(
        scene
            .compositions
            .iter()
            .flat_map(|owner| owner.layers.iter()),
    ) {
        indexed_binding(renderer, &layer.content)?;
        if let Some(mask) = &layer.mask {
            indexed_binding(renderer, &mask.content)?;
        }
    }
    Ok(())
}

fn charge_raster(
    prepared: &mut PreparedFrame<'_>,
    raster: Option<&crate::pixel::PreparedRaster>,
) -> Result<(), RenderError> {
    let Some(raster) = raster else {
        return Ok(());
    };
    if let Some(palette) = &raster.palette {
        prepared.charge(
            palette.entries.capacity() * std::mem::size_of::<crate::pixel::PaletteEntry>(),
        )?;
    }
    if let Some(image) = &raster.indexed
        && prepared
            .indexed_retained
            .insert(Arc::as_ptr(image) as usize)
    {
        // Count active immutable storage within this exposure as well as the shared pinned pool ceiling.
        prepared.charge(
            image.indices.capacity()
                + image.palette.capacity() * 4
                + std::mem::size_of::<rve_graphics::IndexedRasterImage>(),
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn prepare_raster(
    renderer: &mut Renderer,
    scene: &Scene,
    content: &Content,
    affine: Affine,
    owner: rve_scene::VisualView<'_>,
    explicit_filter: Option<rve_scene::RasterFilter>,
    owner_sample: FrameSample,
    local_sample: FrameSample,
    runtime_svg_max: &mut usize,
    host_raster_missing: &mut bool,
) -> Result<Option<crate::pixel::PreparedRaster>, RenderError> {
    // The integer pixel-canvas map has no source-window semantics; never approximate it silently.
    if matches!(content, Content::ImageRegion { .. }) && owner.pixel_canvas.is_some() {
        return Err(RenderError::Validation(
            "source-region images are not supported by strict pixel canvas".into(),
        ));
    }
    let indexed = indexed_binding(renderer, content)?;
    let (native, extent, source_cell) = match content {
        Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => (
            [scene.width, scene.height],
            [f64::from(scene.width), f64::from(scene.height)],
            [1, 1],
        ),
        Content::Scene3dAsset(model) => (
            [model.width, model.height],
            [f64::from(model.width), f64::from(model.height)],
            [1, 1],
        ),
        Content::Composition { composition } => {
            let child = scene
                .composition(composition)
                .ok_or_else(|| RenderError::Validation("missing child composition".into()))?;
            (
                [child.width, child.height],
                [f64::from(child.width), f64::from(child.height)],
                child.pixel_canvas.map_or([1, 1], |canvas| canvas.cell_px),
            )
        }
        Content::IndexedImage { width, height, .. } => {
            let image = indexed.as_ref().expect("indexed binding decoded");
            ([image.width, image.height], [*width, *height], [1, 1])
        }
        Content::Image { width, height, .. }
        | Content::ImageRegion { width, height, .. }
        | Content::Svg { width, height, .. } => {
            #[cfg(feature = "gpu")]
            let resident = match renderer.gpu.as_mut() {
                Some(gpu) => gpu.reuse_evicted_raster(&renderer.asset_cache, content)?,
                None => None,
            };
            #[cfg(not(feature = "gpu"))]
            let resident: Option<([u32; 2], usize)> = None;
            if let Some((native, svg_surface_bytes)) = resident {
                // Even a single input can lose its GPU slot between prepare and draw.
                // Keep the full runtime decoder allowance for that fallback.
                *host_raster_missing = true;
                *runtime_svg_max = (*runtime_svg_max).max(svg_surface_bytes);
                (native, [*width, *height], [1, 1])
            } else {
                renderer.admit_png_preparation(content)?;
                let prepared_svg = renderer.asset_cache.prepare_svg_for_admission(
                    scene,
                    content,
                    &renderer.inputs,
                )?;
                if let Some(svg) = &prepared_svg {
                    // Parsing has completed; reserve the validated output/intermediate surface model before rasterization.
                    renderer.admit_raster_preparation_bytes(
                        svg.modeled_surface_bytes(),
                        1024 * 1024 * 1024,
                    )?;
                }
                let image = renderer.asset_cache.get_with_prepared_svg(
                    scene,
                    content,
                    &renderer.inputs,
                    prepared_svg,
                )?;
                *runtime_svg_max = (*runtime_svg_max).max(image.svg_surface_bytes);
                ([image.width, image.height], [*width, *height], [1, 1])
            }
        }
        _ => return Ok(None),
    };
    let filter = explicit_filter.unwrap_or(if indexed.is_some() || owner.pixel_canvas.is_some() {
        rve_scene::RasterFilter::Nearest
    } else {
        rve_scene::RasterFilter::Bilinear
    });
    let strict = owner
        .pixel_canvas
        .map(|canvas| {
            crate::pixel::StrictRasterMap::new(
                affine,
                native,
                extent,
                source_cell,
                canvas.cell_px,
                [owner.width, owner.height],
            )
        })
        .transpose()?;
    let palette =
        if let (Content::IndexedImage { palette, .. }, Some(image)) = (content, indexed.as_ref()) {
            let (colors, cycle) = match palette {
                rve_scene::IndexedPalette::Embedded { cycle } => (&image.palette, cycle.as_ref()),
                rve_scene::IndexedPalette::Override { palette } => {
                    (&palette.colors, palette.cycle.as_ref())
                }
            };
            Some(crate::pixel::PreparedPalette::new(
                colors,
                cycle,
                scene.fps,
                owner_sample,
                local_sample,
            )?)
        } else {
            None
        };
    // Decode first: the actual PNG dimensions determine which source pixels exist.
    let region = if let Content::ImageRegion { source_rect, .. } = content {
        Some(crate::pixel::PreparedImageRegion::new(
            *source_rect,
            extent,
            native,
        )?)
    } else {
        None
    };
    Ok(Some(crate::pixel::PreparedRaster {
        filter,
        strict,
        native,
        indexed,
        palette,
        region,
    }))
}

#[allow(clippy::too_many_arguments)]
fn prepare_content(
    renderer: &mut Renderer,
    prepared: &mut PreparedFrame<'_>,
    plan: &mut LayerPlan,
    _index: usize,
    tree: &EvaluatedVisual<'_, FrameSample>,
    key: &str,
    content: &Content,
    affine: Affine,
    clock: (FrameSample, u64),
    liquid: Option<&rve_scene::EvaluatedLiquidField>,
    glyph_field: Option<&rve_scene::EvaluatedGlyphField>,
    paint: Option<&rve_scene::Gradient>,
    boil: Option<crate::vector_boil::BoilContext<'_>>,
    vectors: &mut HashSet<usize>,
    boil_plans: &mut HashSet<usize>,
) -> Result<(), RenderError> {
    // Both authored and asset-backed sources enter the same evaluator and native raster path.
    let (sample, source_duration) = clock;
    // Reject before consulting cached pixels. A raster fallback would change the selected look.
    if renderer.backend == Backend::Cinema
        && matches!(
            content,
            Content::Scene3dAsset(_) | Content::Scene3dTextured { .. }
        )
    {
        return Err(RenderError::Validation(
            "cinema needs embedded scene3d geometry".into(),
        ));
    }
    // Linked assets carry their prepared animation in the established project clock.
    let native_duration = if matches!(content, Content::Scene3dAsset(_)) {
        tree.visual.duration_frames
    } else {
        source_duration
    };
    let resolved;
    let mut model_scope = None;
    let content = if let Content::Scene3dAsset(model) = content {
        let provider = renderer
            .inputs
            .model_providers
            .get(&model.asset)
            .ok_or_else(|| {
                RenderError::InputSnapshot(format!("missing model provider for {}", model.asset))
            })?;
        let result = provider.resolve_native(model, prepared.scene.fps)?;
        let native = result.scene;
        if native.width != model.width
            || native.height != model.height
            || native.clear_rgba != model.clear_rgba
        {
            return Err(RenderError::InputSnapshot(format!(
                "model provider {} returned a different viewport",
                model.asset
            )));
        }
        resolved = if let Some(scope) = result.textures {
            let limits = rve_scene::ResourceLimits::default();
            if scope.declarations.len() > 128 || scope.declarations.len() != scope.bytes.len() {
                return Err(RenderError::InputSnapshot(
                    "model texture declarations do not match captured inputs".into(),
                ));
            }
            let mut count = 0u64;
            let mut ids = std::collections::BTreeSet::new();
            for asset in &scope.declarations {
                if !ids.insert(&asset.id) {
                    return Err(RenderError::InputSnapshot(
                        "duplicate model texture ID".into(),
                    ));
                }
                let bytes = scope
                    .bytes
                    .get(&asset.id)
                    .ok_or_else(|| RenderError::InputSnapshot("missing model texture".into()))?;
                if asset.kind != rve_scene::AssetKind::Png
                    || bytes.len() as u64 > limits.max_asset_bytes
                {
                    return Err(RenderError::InputSnapshot(
                        "invalid model texture declaration".into(),
                    ));
                }
                count = count
                    .checked_add(bytes.len() as u64)
                    .filter(|count| *count <= limits.max_total_asset_bytes)
                    .ok_or(RenderError::ResourceLimit("model texture bytes"))?;
            }
            // Scope metadata and UV storage are outside the authored scene; charge their capacities too.
            let bindings_bytes = scope
                .bindings
                .validate(&native, &scope.declarations, u64::MAX)
                .map_err(|error| RenderError::Validation(error.to_string()))?;
            let declaration_bytes = scope
                .declarations
                .capacity()
                .checked_mul(std::mem::size_of::<rve_scene::Asset>())
                .and_then(|base| {
                    scope.declarations.iter().try_fold(base, |sum, asset| {
                        sum.checked_add(asset.id.capacity())?
                            .checked_add(asset.path.capacity())
                    })
                })
                .ok_or(RenderError::ResourceLimit("model texture metadata"))?;
            let map_bytes = scope
                .bytes
                .len()
                .checked_mul(
                    16 * (std::mem::size_of::<(String, Arc<[u8]>)>()
                        + std::mem::size_of::<usize>()),
                )
                .and_then(|base| {
                    scope
                        .bytes
                        .keys()
                        .try_fold(base, |sum, id| sum.checked_add(id.capacity()))
                })
                .ok_or(RenderError::ResourceLimit("model texture metadata"))?;
            let owned = count
                .checked_add(bindings_bytes)
                .and_then(|sum| sum.checked_add(declaration_bytes as u64))
                .and_then(|sum| sum.checked_add(map_bytes as u64))
                .and_then(|sum| {
                    sum.checked_add(std::mem::size_of::<crate::NativeModelTextures>() as u64)
                })
                .ok_or(RenderError::ResourceLimit("model texture bytes"))?;
            prepared.charge(
                usize::try_from(owned)
                    .map_err(|_| RenderError::ResourceLimit("model texture bytes"))?,
            )?;
            let namespace = provider.identity();
            let bindings = Arc::clone(&scope.bindings);
            model_scope = Some((scope, namespace));
            Content::Scene3dTextured {
                scene: native,
                textures: bindings,
            }
        } else {
            Content::Scene3d { scene: native }
        };
        &resolved
    } else {
        content
    };
    match content {
        Content::Scene3dTextured { scene, textures } => {
            plan.native3d_scope = model_scope.as_ref().map(|(scope, _)| Arc::clone(scope));
            // Account for evaluated source vectors and Arc control before preparing geometry.
            let arc_allowance = 2 * std::mem::size_of::<usize>()
                + std::mem::align_of::<crate::scene3d::prepared_texture::PreparedTextureOwner3d>();
            let state_allowance = scene
                .objects
                .len()
                .checked_mul(std::mem::size_of::<
                    rve_scene::scene3d_eval::EvaluatedObjectState3d,
                >())
                .and_then(|n| {
                    scene
                        .lights
                        .len()
                        .checked_mul(std::mem::size_of::<
                            rve_scene::scene3d_eval::EvaluatedDirectionalLightState3d,
                        >())
                        .and_then(|lights| n.checked_add(lights))
                })
                .and_then(|n| {
                    n.checked_add(std::mem::size_of::<
                        rve_scene::scene3d_eval::EvaluatedSceneState3d<'_>,
                    >())
                })
                .and_then(|n| n.checked_add(arc_allowance))
                .and_then(|n| n.checked_add(prepared.bytes))
                .filter(|n| *n <= MAX_PREPARED_BYTES)
                .ok_or(RenderError::ResourceLimit(
                    "native textured 3D evaluated state and metadata",
                ))?;
            let _ = state_allowance;
            let state = rve_scene::scene3d_eval::sample_scene3d(
                scene,
                sample,
                native_duration,
                &rve_scene::scene3d::SourceLimits3d::default(),
                key,
            )
            .map_err(|cause| RenderError::Validation(cause.to_string()))?;
            let remaining = MAX_PREPARED_BYTES
                .checked_sub(prepared.bytes)
                .and_then(|n| n.checked_sub(state.owned_bytes()))
                .and_then(|n| n.checked_sub(arc_allowance))
                .ok_or(RenderError::ResourceLimit(
                    "native textured 3D evaluated state and metadata",
                ))?;
            let spent = renderer
                .frame_work
                .visual_filter_work
                .checked_add(renderer.frame_work.brush_work)
                .and_then(|n| n.checked_add(renderer.frame_work.glyph_field_work))
                .and_then(|n| n.checked_add(renderer.frame_work.native3d_work))
                .ok_or(RenderError::ResourceLimit(
                    "native textured 3D exposure work arithmetic",
                ))?;
            #[cfg(feature = "experimental-native3d-mip-cpu")]
            {
                #[cfg(all(
                    feature = "experimental-native3d-mip-gpu",
                    not(feature = "gpu-canonical-raster")
                ))]
                if renderer.backend == Backend::Gpu {
                    let budget = crate::scene3d::prepare::PreparationBudget3d {
                        remaining_bytes: remaining as u64,
                        remaining_model_work: 1_000_000_000_u64.saturating_sub(spent),
                    };
                    let native =
                        crate::scene3d::prepared_texture::PreparedTextureOwner3d::prepare_filtered_maybe_scoped(
                            renderer,
                            prepared.scene,
                            &state,
                            textures,
                            budget,
                            model_scope.as_ref().map(|(scope, namespace)| (scope.as_ref(), *namespace)),
                        )?;
                    renderer.frame_work.native3d_work = renderer
                        .frame_work
                        .native3d_work
                        .checked_add(native.model_work())
                        .ok_or(RenderError::ResourceLimit("filtered GPU preparation work"))?;
                    combined_brush_filter_work(renderer)?;
                    let retained = usize::try_from(native.retained_bytes()).map_err(|_| {
                        RenderError::ResourceLimit("filtered GPU prepared metadata")
                    })?;
                    prepared.charge(
                        retained
                            .checked_add(arc_allowance)
                            .ok_or(RenderError::ResourceLimit("filtered GPU prepared metadata"))?,
                    )?;
                    plan.native3d_texture_bindings = Some(Arc::clone(textures));
                    plan.native3d_filtered = Some(Arc::new(native));
                    return Ok(());
                }
                if renderer.backend != Backend::Cpu {
                    return Err(RenderError::Gpu(
                        "experimental native mip mode currently requires CPU".into(),
                    ));
                }
                let budget = crate::scene3d::prepare::PreparationBudget3d {
                    remaining_bytes: remaining as u64,
                    remaining_model_work: 1_000_000_000_u64.saturating_sub(spent),
                };
                let native =
                    crate::scene3d::prepared_texture::PreparedTextureOwner3d::prepare_filtered_maybe_scoped(
                        renderer,
                        prepared.scene,
                        &state,
                        textures,
                        budget,
                        model_scope.as_ref().map(|(scope, namespace)| (scope.as_ref(), *namespace)),
                    )?;
                // Reserve all three input checks plus the eventual draw before cache lookup.
                let admission = native.preflight_cpu_filtered(
                    textures,
                    model_scope.as_ref().map_or(
                        &renderer.inputs as &dyn crate::inputs::NativeTextureInputs,
                        |(scope, _)| scope.as_ref(),
                    ),
                    budget,
                    u64::MAX,
                    budget.remaining_model_work,
                )?;
                renderer.frame_work.native3d_work = renderer
                    .frame_work
                    .native3d_work
                    .checked_add(admission.total_work)
                    .ok_or(RenderError::ResourceLimit(
                        "filtered native 3D exposure work arithmetic",
                    ))?;
                combined_brush_filter_work(renderer)?;
                let retained = usize::try_from(native.retained_bytes()).map_err(|_| {
                    RenderError::ResourceLimit("filtered native 3D prepared metadata")
                })?;
                prepared.charge(retained.checked_add(arc_allowance).ok_or(
                    RenderError::ResourceLimit("filtered native 3D metadata arithmetic"),
                )?)?;
                plan.native3d_texture_bindings = Some(Arc::clone(textures));
                plan.native3d_filtered_admission = Some(admission);
                plan.native3d_filtered = Some(Arc::new(native));
                return Ok(());
            }
            #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
            let native =
                crate::scene3d::prepared_texture::PreparedTextureOwner3d::prepare_maybe_scoped(
                    renderer,
                    prepared.scene,
                    &state,
                    textures,
                    crate::scene3d::prepare::PreparationBudget3d {
                        remaining_bytes: remaining as u64,
                        remaining_model_work: 1_000_000_000_u64.saturating_sub(spent),
                    },
                    model_scope
                        .as_ref()
                        .map(|(scope, namespace)| (scope.as_ref(), *namespace)),
                )?;
            // CPU sampling and snapshot verification are charged for every actual exposure visit.
            #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
            let texture_work = if renderer.backend == Backend::Cpu {
                crate::scene3d::cpu::CpuViewport3d::textured_work(
                    native.geometry(),
                    textures,
                    native.textures(),
                    model_scope.as_ref().map_or(
                        &renderer.inputs as &dyn crate::inputs::NativeTextureInputs,
                        |(scope, _)| scope.as_ref(),
                    ),
                )
                .map_err(|cause| RenderError::Validation(cause.to_string()))?
            } else {
                0
            };
            #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
            {
                renderer.frame_work.native3d_work = renderer
                    .frame_work
                    .native3d_work
                    .checked_add(native.model_work())
                    .and_then(|n| n.checked_add(texture_work))
                    .ok_or(RenderError::ResourceLimit(
                        "native textured 3D exposure work arithmetic",
                    ))?;
                combined_brush_filter_work(renderer)?;
                let retained = usize::try_from(native.retained_bytes()).map_err(|_| {
                    RenderError::ResourceLimit("native textured 3D prepared metadata")
                })?;
                prepared.charge(retained.checked_add(arc_allowance).ok_or(
                    RenderError::ResourceLimit("native textured 3D metadata arithmetic"),
                )?)?;
                plan.native3d_texture_work = texture_work;
                #[cfg(feature = "gpu")]
                {
                    plan.native3d_texture_bindings = Some(Arc::clone(textures));
                }
                plan.native3d_texture = Some(Arc::new(native));
            }
        }
        Content::Scene3d { scene } => {
            let arc_allowance = 2 * std::mem::size_of::<usize>()
                + std::mem::align_of::<crate::scene3d::prepare::PreparedScene3d>();
            // Reject insufficient exposure headroom before allocating evaluated object/light vectors.
            scene
                .objects
                .len()
                .checked_mul(std::mem::size_of::<
                    rve_scene::scene3d_eval::EvaluatedObjectState3d,
                >())
                .and_then(|n| {
                    scene
                        .lights
                        .len()
                        .checked_mul(std::mem::size_of::<
                            rve_scene::scene3d_eval::EvaluatedDirectionalLightState3d,
                        >())
                        .and_then(|lights| n.checked_add(lights))
                })
                .and_then(|n| {
                    n.checked_add(std::mem::size_of::<
                        rve_scene::scene3d_eval::EvaluatedSceneState3d<'_>,
                    >())
                })
                .and_then(|n| n.checked_add(arc_allowance))
                .and_then(|n| n.checked_add(prepared.bytes))
                .filter(|n| *n <= MAX_PREPARED_BYTES)
                .ok_or(RenderError::ResourceLimit(
                    "native 3D evaluated state and metadata",
                ))?;
            // Evaluate the already-mapped source clock before cache lookup and before large mesh allocation.
            let state = rve_scene::scene3d_eval::sample_scene3d(
                scene,
                sample,
                native_duration,
                &rve_scene::scene3d::SourceLimits3d::default(),
                key,
            )
            .map_err(|cause| RenderError::Validation(cause.to_string()))?;
            let source_state_bytes = state.owned_bytes();
            let remaining = MAX_PREPARED_BYTES
                .checked_sub(prepared.bytes)
                .and_then(|n| n.checked_sub(source_state_bytes))
                .and_then(|n| n.checked_sub(arc_allowance))
                .ok_or(RenderError::ResourceLimit(
                    "native 3D evaluated state and metadata",
                ))?;
            let spent = renderer
                .frame_work
                .visual_filter_work
                .checked_add(renderer.frame_work.brush_work)
                .and_then(|n| n.checked_add(renderer.frame_work.glyph_field_work))
                .and_then(|n| n.checked_add(renderer.frame_work.native3d_work))
                .ok_or(RenderError::ResourceLimit(
                    "native 3D exposure work arithmetic",
                ))?;
            let (native, work) = renderer.prepare_solid_native3d(
                &state,
                crate::scene3d::prepare::PreparationBudget3d {
                    remaining_bytes: remaining as u64,
                    remaining_model_work: 1_000_000_000_u64.checked_sub(spent).ok_or(
                        RenderError::ResourceLimit("native 3D exposure work arithmetic"),
                    )?,
                },
            )?;
            renderer.frame_work.native3d_work =
                renderer.frame_work.native3d_work.checked_add(work).ok_or(
                    RenderError::ResourceLimit("native 3D exposure work arithmetic"),
                )?;
            combined_brush_filter_work(renderer)?;
            let retained = usize::try_from(native.retained_bytes())
                .map_err(|_| RenderError::ResourceLimit("native 3D prepared metadata"))?;
            prepared.charge(
                retained
                    .checked_add(arc_allowance)
                    .ok_or(RenderError::ResourceLimit("native 3D metadata arithmetic"))?,
            )?;
            plan.native_clock = Some((sample, native_duration));
            plan.native3d = Some(Arc::new(native));
        }
        Content::GlyphField { field } => {
            let evaluated = glyph_field
                .ok_or_else(|| RenderError::Graph("missing evaluated glyph field".into()))?;
            let key_native = crate::text_plan::glyph_text_key(
                &field.glyph,
                &renderer.fonts,
                renderer.active_font_scope_digest,
            )?;
            let layout = renderer
                .text_layouts
                .get(&mut renderer.font_system, key, &key_native)?;
            let spent = renderer
                .frame_work
                .visual_filter_work
                .checked_add(renderer.frame_work.brush_work)
                .and_then(|value| value.checked_add(renderer.frame_work.glyph_field_work))
                .and_then(|value| value.checked_add(renderer.frame_work.native3d_work))
                .ok_or(RenderError::ResourceLimit("glyph exposure work arithmetic"))?;
            // The count/model allowance is passed before native mask or distance-grid allocation.
            let glyph = renderer.glyph_fields.get(
                field,
                evaluated,
                &layout,
                affine,
                [tree.visual.width, tree.visual.height],
                crate::glyph_field::GlyphFieldBudget {
                    remaining: MAX_PREPARED_BYTES.saturating_sub(prepared.bytes),
                    retained_fields: &prepared.glyph_retained,
                    retained_grids: &prepared.glyph_grids_retained,
                    remaining_native_samples: 4_194_304_u64
                        .saturating_sub(renderer.frame_work.glyph_native_samples),
                    remaining_glyph_visits: 16_777_216_u64
                        .saturating_sub(renderer.frame_work.glyph_pixel_visits),
                    remaining_model_work: 1_000_000_000_u64.saturating_sub(spent),
                },
            )?;
            charge_glyph_field(renderer, &glyph)?;
            if prepared.glyph_retained.insert(Arc::as_ptr(&glyph) as usize) {
                prepared.charge(glyph.capacity_bytes())?;
            }
            if prepared
                .glyph_grids_retained
                .insert(Arc::as_ptr(&glyph.grid) as usize)
            {
                prepared.charge(glyph.grid.capacity_bytes())?;
            }
            plan.glyph_field = Some(glyph);
        }
        Content::BrushStroke { stroke } => {
            let brush = renderer.brushes.get(
                &renderer.inputs,
                key,
                stroke,
                affine,
                sample,
                boil,
                crate::brush::BrushContext {
                    scene_seed: prepared.scene.seed,
                    visual_seed: tree.visual.seed,
                },
                [tree.visual.width, tree.visual.height],
                crate::brush::BrushBudget {
                    remaining: MAX_PREPARED_BYTES.saturating_sub(prepared.bytes),
                    retained_brushes: &prepared.brush_retained,
                    retained_boil_plans: boil_plans,
                },
            )?;
            charge_brush(renderer, &brush)?;
            if prepared.brush_retained.insert(Arc::as_ptr(&brush) as usize) {
                prepared.charge(brush.capacity_bytes())?;
            }
            if let Some(plan) = &brush.boil_plan
                && boil_plans.insert(Arc::as_ptr(plan) as usize)
            {
                prepared.charge(plan.capacity_bytes())?;
            }
            plan.brush = Some(brush);
        }
        Content::Vector { shape } => {
            let vector = renderer.vectors.get_sample_boil(
                &renderer.inputs,
                key,
                shape,
                affine,
                sample,
                boil,
                crate::vector::VectorBudget {
                    normalize_for_gpu: renderer.backend == Backend::Gpu,
                    remaining: MAX_PREPARED_BYTES.saturating_sub(prepared.bytes),
                    retained_vectors: vectors,
                    retained_boil_plans: boil_plans,
                },
            )?;
            if vectors.insert(Arc::as_ptr(&vector) as usize) {
                // Retained plans survive cache eviction; charge actual Vec capacities, not logical counts.
                prepared.charge(vector.capacity_bytes())?;
            }
            if let Some(plan) = &vector.boil_plan
                && boil_plans.insert(Arc::as_ptr(plan) as usize)
            {
                prepared.charge(plan.capacity_bytes())?;
            }
            let mut hash = blake3::Hasher::new();
            for fill in &vector.fills {
                hash.update(&[match fill.rule {
                    rve_scene::vector::FillRule::NonZero => 0,
                    rve_scene::vector::FillRule::EvenOdd => 1,
                }]);
                hash_contours(&mut hash, &fill.contours);
            }
            plan.geometry_digest = Some(hash.finalize().to_hex().to_string());
            plan.vector = Some(vector);
        }
        Content::Particles { emitter, radius } => {
            let contours = renderer.particle_contours_view_sample(
                tree.visual,
                key,
                emitter,
                *radius,
                affine,
                sample,
            )?;
            prepared.charge(
                std::mem::size_of::<Contours>()
                    + contours.capacity() * std::mem::size_of::<Vec<(f64, f64)>>()
                    + contours
                        .iter()
                        .map(|c| c.capacity() * std::mem::size_of::<(f64, f64)>())
                        .sum::<usize>(),
            )?;
            let mut hash = blake3::Hasher::new();
            hash_contours(&mut hash, &contours);
            plan.geometry_digest = Some(hash.finalize().to_hex().to_string());
            #[cfg(feature = "gpu")]
            if renderer.backend == Backend::Gpu {
                let boundary = crate::particle_union::boundary_budgeted(
                    &contours,
                    &mut renderer.frame_work.particle_boolean,
                )?;
                prepared.charge(
                    boundary.capacity() * std::mem::size_of::<((f64, f64), (f64, f64))>(),
                )?;
                plan.boundary = Some(Arc::new(boundary));
            }
            plan.particles = Some(Arc::new(contours));
        }
        Content::LiquidField { .. } => {
            let field =
                liquid.ok_or_else(|| RenderError::Graph("missing evaluated liquid".into()))?;
            let normalized = crate::fx::prepare_liquid(
                field,
                crate::paint::inverse(affine)?,
                tree.visual.width,
                tree.visual.height,
                paint,
            )?;
            prepared.charge(
                std::mem::size_of::<crate::fx::PreparedLiquid>()
                    + normalized.field.blobs.capacity()
                        * std::mem::size_of::<rve_scene::EvaluatedLiquidBlob>(),
            )?;
            plan.liquid = Some(Arc::new(normalized));
        }
        Content::Text { .. } => {
            // Legacy text has static glyph geometry; prepare it before cache access too.
            let Content::Text {
                text,
                font,
                size,
                max_width,
            } = content
            else {
                unreachable!()
            };
            let family = renderer
                .fonts
                .get(font)
                .ok_or_else(|| RenderError::MissingFont(font.clone()))?
                .clone();
            let glyphs = renderer.text_bitmaps(
                key,
                crate::TextKey {
                    scope: renderer.active_font_scope_digest,
                    text: text.clone(),
                    family,
                    size: size.to_bits(),
                    max_width: max_width.to_bits(),
                    single_line: false,
                    direction: None,
                    canvas_baseline_metrics: false,
                },
            )?;
            if prepared
                .legacy_retained
                .insert(Arc::as_ptr(&glyphs) as usize)
            {
                // Include possible retained RGBA8 host image data in addition to linear glyph pixels.
                prepared.charge(
                    std::mem::size_of::<Vec<crate::GlyphBitmap>>()
                        + glyphs.capacity() * std::mem::size_of::<crate::GlyphBitmap>()
                        + glyphs
                            .iter()
                            .map(|glyph| glyph.pixels.capacity() * 20)
                            .sum::<usize>(),
                )?;
            }
            plan.legacy_text = Some(glyphs);
        }
        _ => {}
    }
    Ok(())
}

fn charge_canvas_text(
    renderer: &mut Renderer,
    text: &crate::text_plan::CanvasTextPlan,
    matrix: crate::Affine,
    width: u32,
    height: u32,
) -> Result<(), RenderError> {
    // One neutral coverage buffer is painted once; glyph work is its clipped sampling area.
    let glyph_work = text
        .layout
        .glyphs
        .iter()
        .filter_map(|glyph| glyph.bitmap.as_ref())
        .filter(|glyph| glyph.width != 0 && glyph.height != 0)
        .try_fold(0_u64, |sum, glyph| {
            let (left, top, right, bottom) =
                crate::glyph_coverage_bounds(glyph, matrix, width, height);
            sum.checked_add(
                u64::from(right.saturating_sub(left)) * u64::from(bottom.saturating_sub(top)),
            )
        })
        .ok_or(RenderError::ResourceLimit("Canvas glyph work"))?;
    let work = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(2))
        .and_then(|pixels| pixels.checked_add(glyph_work))
        .and_then(|value| value.checked_add(renderer.frame_work.text_paint))
        .filter(|value| *value <= crate::text_plan::MAX_TEXT_PAINT_WORK)
        .ok_or(RenderError::ResourceLimit("Canvas text paint work"))?;
    renderer.frame_work.text_paint = work;
    Ok(())
}

/// Work one dynamic text layer adds to the exposure allowance, or `None` on overflow.
///
/// With `clipped` (the CPU backend, given the layer matrix) this is what the CPU assembly loop
/// visits: each cluster's clipped union is cleared and painted once and each glyph mask is sampled
/// over its own clipped bounds. Without it (Metal) every cluster costs one full-viewport coverage
/// render and one full-viewport paint dispatch, plus one viewport unit per glyph mask.
pub(super) fn text_paint_work(
    text: &crate::text_plan::PreparedText,
    clipped: Option<Affine>,
    width: u32,
    height: u32,
) -> Option<u64> {
    if let Some(matrix) = clipped {
        return text.draws.iter().try_fold(0_u64, |sum, draw| {
            let (bounds, glyphs) = crate::cluster_coverage_bounds(
                &text.layout,
                draw.cluster,
                crate::text_plan::compose_affines(matrix, draw.affine),
                width,
                height,
            );
            let union = u64::from(bounds[1].saturating_sub(bounds[0]))
                * u64::from(bounds[3].saturating_sub(bounds[2]));
            sum.checked_add(union.checked_mul(2)?.checked_add(glyphs)?)
        });
    }
    let glyphs = text.draws.iter().try_fold(0_u64, |count, draw| {
        count.checked_add(
            text.layout.clusters[draw.cluster]
                .glyph_indices
                .iter()
                .filter(|&&i| text.layout.glyphs[i].bitmap.is_some())
                .count() as u64,
        )
    })?;
    (text.draws.len() as u64)
        .checked_mul(2)?
        .checked_add(glyphs)?
        .checked_mul(u64::from(width))?
        .checked_mul(u64::from(height))
}

fn charge_text(
    renderer: &mut Renderer,
    text: &crate::text_plan::PreparedText,
    matrix: Affine,
    width: u32,
    height: u32,
) -> Result<(), RenderError> {
    // Both CPU and GPU backends crop each cluster's rasterization and paint dispatch to its clipped bounds.
    let work = text_paint_work(text, Some(matrix), width, height)
        .and_then(|n| n.checked_add(renderer.frame_work.text_paint))
        .filter(|n| *n <= crate::text_plan::MAX_TEXT_PAINT_WORK)
        .ok_or(RenderError::ResourceLimit(TEXT_PAINT_LIMIT))?;
    renderer.frame_work.text_paint = work;
    Ok(())
}

const TEXT_PAINT_LIMIT: &str = "exposure text cluster paint work";

/// The dynamic text layer at which a frame exhausts the exposure text paint allowance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPaintOverrun {
    pub layer_id: String,
    pub frame: u64,
    pub requested: u64,
    pub allowed: u64,
}

impl std::fmt::Display for TextPaintOverrun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "layer {:?}: {}: frame {} requests {} units, allowed {}. CPU and GPU charge clipped cluster and glyph areas; audio-driven layers charge unclipped viewports",
            self.layer_id,
            RenderError::ResourceLimit(TEXT_PAINT_LIMIT),
            self.frame,
            self.requested,
            self.allowed
        )
    }
}

impl std::error::Error for TextPaintOverrun {}

/// Failure while validating dynamic text paint work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextPaintPreflightError {
    /// The estimated exposure cost exceeds the backend's budget.
    Overrun(TextPaintOverrun),
    /// A renderer or evaluation error prevented a reliable budget estimate.
    Failed(String),
}

impl std::fmt::Display for TextPaintPreflightError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Overrun(overrun) => write!(f, "{overrun}"),
            Self::Failed(message) => write!(f, "text paint preflight failed: {message}"),
        }
    }
}

impl std::error::Error for TextPaintPreflightError {}

/// Replay the CPU text paint admission of every frame without preparing rasters or targets.
///
/// Validation calls this so a scene cannot validate and then fail in `prepare_frame` with the
/// same limit. Evaluation errors are returned because they prevent a reliable estimate.
pub fn preflight_text_paint(
    scene: &Scene,
    inputs: &crate::RendererInputs,
) -> Result<(), TextPaintPreflightError> {
    preflight_text_paint_for_backend(scene, inputs, Backend::Cpu)
}

/// Validate the text paint budget for a requested renderer backend.
pub fn preflight_text_paint_for_backend(
    scene: &Scene,
    inputs: &crate::RendererInputs,
    backend: Backend,
) -> Result<(), TextPaintPreflightError> {
    preflight_text_paint_range(scene, inputs, backend, 0..scene.duration_frames)
}

/// Validate dynamic text paint work over a half-open range of source frames.
pub fn preflight_text_paint_range(
    scene: &Scene,
    inputs: &crate::RendererInputs,
    backend: Backend,
    frames: std::ops::Range<u64>,
) -> Result<(), TextPaintPreflightError> {
    if frames.start > frames.end || frames.end > scene.duration_frames {
        return Err(TextPaintPreflightError::Failed(
            "frame range is outside the scene".into(),
        ));
    }
    // Static scenes need no per-frame replay after the interval bounds are checked.
    if !has_dynamic_text(scene) {
        return Ok(());
    }
    preflight_text_paint_frames(scene, inputs, backend, frames)
}

/// Validate only the requested source frames using one captured font context.
pub fn preflight_text_paint_frames(
    scene: &Scene,
    inputs: &crate::RendererInputs,
    backend: Backend,
    frames: impl IntoIterator<Item = u64>,
) -> Result<(), TextPaintPreflightError> {
    let frames = frames.into_iter();
    if !has_dynamic_text(scene) {
        for frame in frames {
            if frame >= scene.duration_frames {
                return Err(TextPaintPreflightError::Failed(format!(
                    "frame {frame} is outside the scene"
                )));
            }
        }
        return Ok(());
    }
    let mut renderer = Renderer::new_with_inputs_for_text_preflight(scene, inputs.clone())
        .map_err(|error| TextPaintPreflightError::Failed(error.to_string()))?;
    for frame in frames {
        if frame >= scene.duration_frames {
            return Err(TextPaintPreflightError::Failed(format!(
                "frame {frame} is outside the scene"
            )));
        }
        let (plan, trees) = scene
            .evaluate_exposure_prevalidated(frame)
            .map_err(|errors| {
                TextPaintPreflightError::Failed(
                    errors
                        .into_iter()
                        .map(|error| format!("{}: {}", error.path, error.message))
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            })?;
        let mut spent = 0_u64;
        for (tree, &sample) in trees.iter().zip(&plan.samples) {
            preflight_text_visual(
                &mut renderer,
                scene,
                tree,
                "root",
                sample,
                frame,
                &mut spent,
                backend,
            )?;
        }
    }
    Ok(())
}

// Text plans are only needed for dynamic text layers in the root or a composition.
fn has_dynamic_text(scene: &Scene) -> bool {
    let dynamic = |layers: &[rve_scene::Layer]| {
        layers
            .iter()
            .any(|layer| layer.text_motion.is_some() || layer.karaoke.is_some())
    };
    dynamic(&scene.layers) || scene.compositions.iter().any(|c| dynamic(&c.layers))
}

#[allow(clippy::too_many_arguments)]
fn preflight_text_visual(
    renderer: &mut Renderer,
    scene: &Scene,
    tree: &EvaluatedVisual<'_, FrameSample>,
    path: &str,
    root_sample: FrameSample,
    frame: u64,
    spent: &mut u64,
    backend: Backend,
) -> Result<(), TextPaintPreflightError> {
    for item in &tree.layers {
        let layer = item.layer;
        if matches!(layer.content, Content::Composition { .. }) && item.child.is_none() {
            continue;
        }
        let key = scoped_layer_key(path, &layer.id);
        // Keep the failing layer and frame visible when preflight cannot estimate its work.
        let contextual = |error: RenderError| {
            TextPaintPreflightError::Failed(format!("layer {key:?}, frame {frame}: {error}"))
        };
        // An invisible parent does not render its child composition.
        if item.child.is_some() && layer.audio_driver.is_none() {
            let placement = if tree.visual.pixel_canvas.is_some() {
                renderer.strict_layer_placement_sample(item, tree.frame, &key)
            } else {
                renderer.layer_placement_sample(item, tree.frame, &key)
            }
            .map_err(&contextual)?;
            if placement.is_empty() {
                continue;
            }
        }
        if (layer.text_motion.is_some() || layer.karaoke.is_some())
            && let Some(local) = layer.local_sample(tree.frame)
        {
            // An audio-driven matrix uses a conservative viewport charge without resolving audio.
            let driven = layer.audio_driver.is_some();
            let clipped = if driven {
                None
            } else {
                let placement = if tree.visual.pixel_canvas.is_some() {
                    renderer.strict_layer_placement_sample(item, tree.frame, &key)
                } else {
                    renderer.layer_placement_sample(item, tree.frame, &key)
                }
                .map_err(&contextual)?;
                if placement.is_empty() {
                    continue;
                }
                let _ = backend;
                Some(placement.affine)
            };
            renderer
                .select_font_scope(scene, tree.scope)
                .map_err(&contextual)?;
            let text = crate::text_plan::prepared_for_renderer_sample(
                renderer,
                scene,
                layer,
                &key,
                local,
                root_sample,
            )
            .map_err(&contextual)?;
            *spent = text_paint_work(&text, clipped, tree.visual.width, tree.visual.height)
                .and_then(|work| work.checked_add(*spent))
                .unwrap_or(u64::MAX);
            if *spent > crate::text_plan::MAX_TEXT_PAINT_WORK {
                return Err(TextPaintPreflightError::Overrun(TextPaintOverrun {
                    layer_id: layer.id.clone(),
                    frame,
                    requested: *spent,
                    allowed: crate::text_plan::MAX_TEXT_PAINT_WORK,
                }));
            }
        }
        if let Some(child) = &item.child {
            preflight_text_visual(
                renderer,
                scene,
                child,
                &key,
                root_sample,
                frame,
                spent,
                backend,
            )?;
        }
    }
    Ok(())
}

fn combined_brush_filter_work(renderer: &Renderer) -> Result<(), RenderError> {
    if renderer.frame_work.native3d_work != 0 {
        let total = renderer
            .frame_work
            .visual_filter_work
            .checked_add(renderer.frame_work.brush_work)
            .and_then(|n| n.checked_add(renderer.frame_work.glyph_field_work))
            .and_then(|n| n.checked_add(renderer.frame_work.native3d_work));
        if total.is_none_or(|work| work > 1_000_000_000) {
            return Err(RenderError::ResourceLimit(
                "combined native 3D/glyph/brush/filter exposure work (1000000000)",
            ));
        }
        return Ok(());
    }
    if renderer.frame_work.glyph_field_work != 0 {
        let total = renderer
            .frame_work
            .visual_filter_work
            .checked_add(renderer.frame_work.brush_work)
            .and_then(|value| value.checked_add(renderer.frame_work.glyph_field_work));
        if total.is_none_or(|work| work > 1_000_000_000) {
            return Err(RenderError::ResourceLimit(
                "combined exposure glyph/brush/filter work (1000000000)",
            ));
        }
        return Ok(());
    }
    // Brushless documents retain their existing scene-only filter admission boundary.
    if renderer.frame_work.brush_work != 0
        && renderer
            .frame_work
            .visual_filter_work
            .checked_add(renderer.frame_work.brush_work)
            .is_none_or(|work| work > 1_000_000_000)
    {
        return Err(RenderError::ResourceLimit(
            "combined exposure brush/filter work (1000000000)",
        ));
    }
    Ok(())
}

fn charge_glyph_field(
    renderer: &mut Renderer,
    glyph: &crate::glyph_field::PreparedGlyphField,
) -> Result<(), RenderError> {
    let work = &mut renderer.frame_work;
    work.glyph_native_samples = work
        .glyph_native_samples
        .checked_add(glyph.grid.native_samples as u64)
        .filter(|count| *count <= 4_194_304)
        .ok_or(RenderError::ResourceLimit(
            "exposure glyph native samples (4194304)",
        ))?;
    work.glyph_pixel_visits = work
        .glyph_pixel_visits
        .checked_add(glyph.grid.glyph_visits as u64)
        .filter(|count| *count <= 16_777_216)
        .ok_or(RenderError::ResourceLimit(
            "exposure native glyph visits (16777216)",
        ))?;
    work.glyph_field_work = work
        .glyph_field_work
        .checked_add(glyph.prepare_work)
        .and_then(|value| value.checked_add(glyph.raster_work))
        .ok_or(RenderError::ResourceLimit("exposure glyph work arithmetic"))?;
    combined_brush_filter_work(renderer)
}

fn charge_brush(
    renderer: &mut Renderer,
    brush: &crate::brush::PreparedBrush,
) -> Result<(), RenderError> {
    let work = &mut renderer.frame_work;
    work.brush_dabs = work
        .brush_dabs
        .checked_add(brush.potential_dabs)
        .filter(|count| *count <= 65_536)
        .ok_or(RenderError::ResourceLimit(
            "exposure potential brush dabs (65536)",
        ))?;
    work.brush_references = work
        .brush_references
        .checked_add(brush.tile_indices.len())
        .filter(|count| *count <= 1_048_576)
        .ok_or(RenderError::ResourceLimit(
            "exposure brush tile references (1048576)",
        ))?;
    work.brush_controls = work
        .brush_controls
        .checked_add(brush.control_visits)
        .filter(|count| *count <= 1_048_576)
        .ok_or(RenderError::ResourceLimit(
            "exposure brush controls (1048576)",
        ))?;
    work.brush_work = work
        .brush_work
        .checked_add(brush.prepare_work)
        .and_then(|value| value.checked_add(brush.raster_work))
        .ok_or(RenderError::ResourceLimit("exposure brush work arithmetic"))?;
    combined_brush_filter_work(renderer)
}

fn charge_visual_filters(
    renderer: &mut Renderer,
    tree: &EvaluatedVisual<'_, FrameSample>,
) -> Result<(), RenderError> {
    let width = tree.visual.width;
    let height = tree.visual.height;
    let pixels = u64::from(width) * u64::from(height);
    let mut work = 0u64;
    let mut add = |amount: u64| -> Result<(), RenderError> {
        work = work
            .checked_add(amount)
            .ok_or(RenderError::ResourceLimit("active filter work arithmetic"))?;
        Ok(())
    };
    if let Some(canvas) = tree.visual.pixel_canvas {
        add(pixels
            .checked_mul(canvas.palette.colors.len() as u64 + 34)
            .ok_or(RenderError::ResourceLimit("owner palette work arithmetic"))?)?;
    }
    for item in &tree.layers {
        let layer = item.layer;
        for effect in &layer.effects {
            add(effect
                .work(width, height)
                .map_err(|error| RenderError::Validation(error.message))?)?;
        }
        if let Some(backdrop) = &layer.backdrop {
            add(backdrop
                .work(width, height)
                .map_err(|error| RenderError::Validation(error.message))?)?;
        }
        for (content, filter) in std::iter::once((
            &layer.content,
            layer.sampling.as_ref().and_then(|sampling| sampling.source),
        ))
        .chain(layer.mask.iter().map(|mask| {
            (
                &mask.content,
                layer.sampling.as_ref().and_then(|sampling| sampling.mask),
            )
        })) {
            if let Content::LiquidField { field } = content {
                add(field
                    .work(width, height)
                    .map_err(|error| RenderError::Validation(error.message))?)?;
            }
            if matches!(content, Content::IndexedImage { .. }) {
                add(pixels
                    .checked_mul(if filter == Some(rve_scene::RasterFilter::Nearest) {
                        1
                    } else {
                        4
                    })
                    .ok_or(RenderError::ResourceLimit("indexed paint work arithmetic"))?)?;
            }
        }
    }
    renderer.frame_work.visual_filter_work = renderer
        .frame_work
        .visual_filter_work
        .checked_add(work)
        .ok_or(RenderError::ResourceLimit(
            "exposure filter work arithmetic",
        ))?;
    combined_brush_filter_work(renderer)
}
fn hash_scalar(hash: &mut blake3::Hasher, value: f64) {
    hash.update(
        &(if value == 0.0 { 0.0 } else { value })
            .to_bits()
            .to_le_bytes(),
    );
}
fn hash_affine(hash: &mut blake3::Hasher, affine: Affine) {
    for v in [affine.a, affine.b, affine.c, affine.d, affine.x, affine.y] {
        hash_scalar(hash, v);
    }
}
fn placement_hash(place: &crate::camera::LayerPlacement) -> String {
    let mut hash = blake3::Hasher::new();
    if place.is_empty() {
        // Intentional zero-area coverage cannot read translation, opacity or descendants.
        hash.update(b"empty-source");
        return hash.finalize().to_hex().to_string();
    }
    hash_affine(&mut hash, place.affine);
    hash_scalar(&mut hash, place.transform.opacity);
    if let Some((transform, affine)) = place.mask {
        if affine.determinant().abs() < f64::MIN_POSITIVE {
            // Inversion remains a separate effective mask dependency; empty placement values do not.
            hash.update(&[2]);
        } else {
            hash.update(&[1]);
            hash_affine(&mut hash, affine);
            hash_scalar(&mut hash, transform.opacity);
        }
    } else {
        hash.update(&[0]);
    }
    hash.finalize().to_hex().to_string()
}
fn hash_contours(hash: &mut blake3::Hasher, contours: &[Vec<(f64, f64)>]) {
    hash.update(&(contours.len() as u64).to_le_bytes());
    for contour in contours {
        hash.update(&(contour.len() as u64).to_le_bytes());
        for &(x, y) in contour {
            hash_scalar(hash, x);
            hash_scalar(hash, y);
        }
    }
}

fn collect_clip_frames(
    scene: &Scene,
    inputs: &crate::RendererInputs,
    tree: &EvaluatedVisual<'_, FrameSample>,
    path: &str,
    sample_index: usize,
    frames: &mut [HashMap<String, crate::ClipFrameSnapshot>],
) -> Result<(), RenderError> {
    for evaluated in &tree.layers {
        let layer = evaluated.layer;
        if let Content::VideoClip {
            asset, source_fps, ..
        } = &layer.content
        {
            // Scene25 clip time is independent of the owner's transform timeline.
            // Legacy scenes retain their existing owner-local mapping.
            let local_sample = if let Some(rate) = layer.clip_clock {
                let elapsed =
                    tree.frame
                        .checked_sub_integer(layer.start_frame)
                        .map_err(|error| {
                            RenderError::Clip(format!("clip clock before start: {error}"))
                        })?;
                elapsed
                    .checked_scale_ratio(rate.numerator, rate.denominator)
                    .map_err(|error| {
                        RenderError::Clip(format!("clip clock rate mapping failed: {error}"))
                    })?
            } else {
                let Some(sample) = layer.local_sample(tree.frame) else {
                    continue;
                };
                sample
            };
            let Some(source_frame) = layer
                .content
                .video_clip_source_sample(scene.fps, local_sample)
            else {
                // The declared source range is exhausted; this layer is transparent.
                continue;
            };
            let pts = u128::from(source_frame)
                .checked_mul(u128::from(source_fps.denominator))
                .and_then(|value| i64::try_from(value).ok())
                .ok_or_else(|| RenderError::Clip("source timestamp overflow".into()))?;
            let timescale = NonZeroU32::new(source_fps.numerator)
                .ok_or_else(|| RenderError::Clip("source frame rate is zero".into()))?;
            let provider = inputs.clip_provider(asset).ok_or(
                RenderError::UnsupportedContent(
                    "video clip decoding is not enabled for this project (build with the clip-decode feature)",
                ),
            )?;
            let snapshot = provider
                .frame_at(pts, timescale)
                .map_err(RenderError::Clip)?;
            if let Some(snapshot) = snapshot {
                match (
                    provider.frame_memory_budget(),
                    snapshot.frame_memory_budget(),
                ) {
                    (Some(expected), Some(actual)) if expected.same_pool(&actual) => {}
                    (None, None) => {}
                    _ => {
                        return Err(RenderError::Clip(
                            "clip snapshot memory pool differs from its provider".into(),
                        ));
                    }
                }
                let key = crate::scoped_layer_key(path, &layer.id);
                frames[sample_index].insert(key, snapshot);
            }
        }
        if let Some(child) = &evaluated.child {
            let child_path = crate::scoped_layer_key(path, &layer.id);
            collect_clip_frames(scene, inputs, child, &child_path, sample_index, frames)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph_inputs() -> crate::RendererInputs {
        let mut inputs = crate::RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        inputs
    }

    #[test]
    fn glyph_field_stats_charge_both_roles_but_retain_one_native_grid() {
        let content = serde_json::json!({"type":"glyph_field","field":{
            "glyph":{"text":"O","font":"body","size":16,"max_width":40,
                "alpha_threshold":128,"texel_size":1,"distance_range":8},
            "blobs":[],"operation":"union","smoothness":1,"soft_edge":1}});
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":14,"name":"glyph admission roles","width":64,"height":48,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,
            "background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],
            "layers":[{"id":"word","color":[1,1,1,1],"content":content,
                "mask":{"content":content,"transform":{"x":1}}}]}))
        .unwrap();
        let mut renderer = Renderer::new_with_inputs(&scene, glyph_inputs(), Backend::Cpu).unwrap();
        let first = renderer.prepare_frame(&scene, 0).unwrap();
        let source_key = scoped_layer_key("root", "word");
        let source = first.glyph_field(0, &source_key).unwrap();
        let mask = first
            .glyph_field(0, &crate::scoped_mask_key(&source_key))
            .unwrap();
        assert!(Arc::ptr_eq(&source.grid, &mask.grid));
        assert!(!Arc::ptr_eq(source, mask));
        let stats = first.glyph_field_stats().unwrap();
        // Work counts visits while payload ownership deduplicates the actual shared native Arc.
        assert_eq!(
            stats.native_sample_visits,
            2 * source.grid.native_samples as u64
        );
        assert_eq!(
            stats.glyph_pixel_visits,
            2 * source.grid.glyph_visits as u64
        );
        assert_eq!(stats.unique_native_fields, 1);
        assert_eq!(stats.unique_prepared_plans, 2);
        assert_eq!(stats.filter_model_work, 0);
        let held = renderer.prepare_frame(&scene, 1).unwrap();
        assert_eq!(held.glyph_field_stats(), Some(stats));
        assert_eq!(
            first.glyph_field_digest(0, &source_key),
            held.glyph_field_digest(0, &source_key)
        );
    }

    #[test]
    fn cached_glyph_instances_still_spend_the_aggregate_native_sample_budget() {
        let mut wire = serde_json::json!({
            "schema_version":14,"name":"glyph instance accounting","width":48,"height":48,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,
            "background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],
            "layers":[{"id":"one","content":{"type":"composition","composition":"child"},"color":[1,1,1,1]}],
            "compositions":[{"id":"child","width":16,"height":16,"duration_frames":2,"background":[0,0,0,0],
                "layers":[{"id":"word","color":[1,1,1,1],"content":{"type":"glyph_field","field":{
                    "glyph":{"text":"O","font":"body","size":12,"max_width":40,
                        "alpha_threshold":128,"texel_size":1,"distance_range":128},
                    "blobs":[],"operation":"union","smoothness":0,"soft_edge":1}}}]}]});
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        let mut renderer = Renderer::new_with_inputs(&scene, glyph_inputs(), Backend::Cpu).unwrap();
        let one = renderer.prepare_frame(&scene, 0).unwrap();
        let per_instance = one.glyph_field_stats().unwrap().native_sample_visits;
        assert!(per_instance > 0 && per_instance <= 1_048_576);
        let count = 4_194_304 / per_instance + 1;
        assert!(count < 128);
        // One declared source stays admitted, while repeated cached instances exceed exposure work.
        wire["layers"] = serde_json::Value::Array(
            (0..count)
                .map(|index| {
                    serde_json::json!({
            "id":format!("instance-{index}"),"content":{"type":"composition","composition":"child"},
            "color":[1,1,1,1]})
                })
                .collect(),
        );
        let repeated: Scene = serde_json::from_value(wire).unwrap();
        repeated.validate().unwrap();
        let error = match renderer.prepare_frame(&repeated, 0) {
            Ok(_) => panic!("cached instances bypassed the aggregate native sample bound"),
            Err(error) => error,
        };
        assert!(matches!(error, RenderError::ResourceLimit(_)));
        assert!(error.to_string().contains("native"));
    }
    #[test]
    fn brush_stats_count_source_and_mask_visits_even_when_effective_plans_are_held() {
        let content = serde_json::json!({"type":"brush_stroke","stroke":{
            "source":{"type":"inline","path":{"commands":[
                {"type":"move","to":[2,8]},{"type":"line","to":[14,8]}]}},
            "width":4,"spacing":4,"tip":{"aspect":1,"angle_deg":0,"hardness":1},
            "opacity":0.5,"pigment_variation":0,"jitter":0,"grain":{"amount":0,"cell_size":1},"seed":0}});
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":13,"name":"brush work","width":32,"height":24,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,"seed":0,
            "background":[0,0,0,0],"fonts":[],
            "layers":[{"id":"mark","color":[1,1,1,1],"content":content,
                "mask":{"content":content,"invert":false}}]}))
        .unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, crate::RendererInputs::default(), Backend::Cpu)
                .unwrap();
        let first = renderer.prepare_frame(&scene, 0).unwrap();
        let stats = first.brush_stats().unwrap();
        // A twelve-unit line with spacing four has four open-lattice dabs in each role.
        assert_eq!(stats.potential_dab_visits, 8);
        assert_eq!(stats.tile_reference_visits, 8);
        assert_eq!(stats.control_visits, 0);
        assert_eq!(stats.unique_prepared_plans, 2);
        assert_eq!(stats.filter_model_work, 0);
        assert!(stats.brush_model_work >= 2 * (768 * 32 + 768 * 4 * 256));
        let held = renderer.prepare_frame(&scene, 1).unwrap();
        assert_eq!(held.brush_stats(), Some(stats));
        let key = scoped_layer_key("root", "mark");
        assert_eq!(first.brush_digest(0, &key), held.brush_digest(0, &key));
    }
    use serde_json::json;

    fn simple() -> Scene {
        serde_json::from_value(json!({"schema_version":10,"name":"prepared owner oracle","width":24,"height":16,
            "fps":{"numerator":60,"denominator":1},"duration_frames":3,"background":[0,0,0,0],"fonts":[],
            "layers":[{"id":"moving","content":{"type":"rect","width":4,"height":4},"color":[1,0,0,1],
                "transform":{"x":4,"y":4},"animations":[{"property":"x","keyframes":[{"frame":0,"value":4},{"frame":2,"value":12}]}]}]})).unwrap()
    }

    #[test]
    fn preparation_owner_and_retained_states_are_independent_of_later_preparation() {
        let scene = simple();
        let mut owner = Renderer::new_with_inputs(
            &scene,
            crate::RendererInputs::default(),
            crate::Backend::Cpu,
        )
        .unwrap();
        let mut foreign = Renderer::new_with_inputs(
            &scene,
            crate::RendererInputs::default(),
            crate::Backend::Cpu,
        )
        .unwrap();
        let first = owner.prepare_frame(&scene, 0).unwrap();
        let last = owner.prepare_frame(&scene, 2).unwrap();
        assert!(matches!(
            foreign.render_prepared(&scene, &first),
            Err(RenderError::PreparedFrameMismatch)
        ));
        assert!(foreign.cpu.is_none());
        let a = owner.render_prepared(&scene, &first).unwrap();
        let b = owner.render_prepared(&scene, &last).unwrap();
        let pixel = |frame: &crate::Frame, x: usize| {
            frame.rgba[(5 * 24 + x) * 4..(5 * 24 + x + 1) * 4].to_vec()
        };
        // Independent integer positions: the same prepared object keeps its admitted4px rectangle.
        assert_eq!(pixel(&a, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(&a, 13), [0, 0, 0, 0]);
        assert_eq!(pixel(&b, 13), [255, 0, 0, 255]);
        assert_eq!(a, owner.render_prepared(&scene, &first).unwrap());
        let stats = owner.last_render_diagnostics().unwrap();
        assert_eq!(
            (
                stats.exposure_samples,
                stats.completed_root_draws,
                stats.gpu_readbacks,
                stats.temporal_buffer_bytes
            ),
            (1, 1, 0, 0)
        );
    }

    #[test]
    fn post_cluster_composition_cannot_hide_quantized_rank_loss_before_cache() {
        let scene:Scene=serde_json::from_value(json!({"schema_version":10,"name":"composed cluster rank","width":96,"height":64,
            "fps":{"numerator":60,"denominator":1},"duration_frames":3,"background":[0,0,0,0],
            "fonts":[{"id":"sans","family":"Noto Sans","path":"unused.ttf"}],
            "output":{"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1}}},
            "layers":[{"id":"text","content":{"type":"text","text":"H","font":"sans","size":24,"max_width":80},"color":[1,0,0,1],
                "transform":{"x":32,"y":16,"rotation_degrees":45,"scale_x":1e8,"scale_y":1},
                "text_motion":{"unit":"shaped_cluster","anchor":"ink_center","tracks":[{"property":"rotation_degrees","keyframes":[{"frame":0,"value":45}]}]}}]})).unwrap();
        let mut inputs = crate::RendererInputs::default();
        inputs.font_bytes.insert(
            "sans".into(),
            Arc::from(include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").as_slice()),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        assert!(matches!(
            renderer.prepare_frame(&scene, 1),
            Err(RenderError::TextGeometry { .. })
        ));
        assert!(renderer.cpu.is_none());
    }
}
