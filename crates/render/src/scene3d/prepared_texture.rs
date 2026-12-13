//! Internal owner for textured native geometry and its captured PNG identities.
// This does not publish a scene-format feature or replace the ordinary draw path.

use super::{
    mip_set::MipChainSet3d,
    mipmap::MipChain3d,
    prepare::{FootprintPreparedScene3d, PreparationBudget3d, PreparedScene3d, UvPreparedScene3d},
    texture::BoundOpaqueTexture3d,
};
use crate::inputs::NativeTextureInputs;
use crate::{RenderError, Renderer};
use rve_scene::{Scene, scene3d_eval::EvaluatedSceneState3d, texture3d::TextureBindings3d};
use std::mem::size_of;

const MAX_WORK: u64 = 1_000_000_000;

// Test-only counter measures completed mip-set constructions on this thread.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
std::thread_local! {
    static TEST_MIP_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
pub(super) fn test_filtered_mip_build_count() -> u64 {
    TEST_MIP_BUILDS.with(std::cell::Cell::get)
}

fn add(a: u64, b: u64) -> Result<u64, RenderError> {
    a.checked_add(b).ok_or(RenderError::ResourceLimit(
        "native texture owner accounting",
    ))
}

fn mul(a: u64, b: u64) -> Result<u64, RenderError> {
    a.checked_mul(b).ok_or(RenderError::ResourceLimit(
        "native texture owner accounting",
    ))
}

// Geometry-specific preparation shares the owner logic without enlarging legacy owners.
pub(crate) trait TextureGeometry3d: Sized {
    fn prepare(
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
    ) -> Result<Self, RenderError>;
    fn uv(&self) -> &UvPreparedScene3d;
    fn set_environment(
        &mut self,
        probe: super::environment::EnvironmentProbe3d,
        source: blake3::Hash,
    );
    fn digest(&self) -> blake3::Hash;
    fn retained_bytes(&self) -> u64;
    fn peak_preparation_bytes(&self) -> u64;
}
impl TextureGeometry3d for UvPreparedScene3d {
    fn prepare(
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
    ) -> Result<Self, RenderError> {
        PreparedScene3d::prepare_with_texture_uvs(state, bindings, budget)
            .map_err(|e| RenderError::Validation(e.to_string()))
    }
    fn uv(&self) -> &UvPreparedScene3d {
        self
    }
    fn set_environment(
        &mut self,
        probe: super::environment::EnvironmentProbe3d,
        source: blake3::Hash,
    ) {
        UvPreparedScene3d::set_environment(self, probe, source);
    }
    fn digest(&self) -> blake3::Hash {
        UvPreparedScene3d::digest(self)
    }
    fn retained_bytes(&self) -> u64 {
        UvPreparedScene3d::retained_bytes(self)
    }
    fn peak_preparation_bytes(&self) -> u64 {
        UvPreparedScene3d::peak_preparation_bytes(self)
    }
}
impl TextureGeometry3d for FootprintPreparedScene3d {
    fn prepare(
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
    ) -> Result<Self, RenderError> {
        PreparedScene3d::prepare_with_texture_footprints(state, bindings, budget)
            .map_err(|e| RenderError::Validation(e.to_string()))
    }
    fn uv(&self) -> &UvPreparedScene3d {
        FootprintPreparedScene3d::uv(self)
    }
    fn set_environment(
        &mut self,
        probe: super::environment::EnvironmentProbe3d,
        source: blake3::Hash,
    ) {
        FootprintPreparedScene3d::set_environment(self, probe, source);
    }
    fn digest(&self) -> blake3::Hash {
        FootprintPreparedScene3d::digest(self)
    }
    fn retained_bytes(&self) -> u64 {
        FootprintPreparedScene3d::retained_bytes(self)
    }
    fn peak_preparation_bytes(&self) -> u64 {
        FootprintPreparedScene3d::peak_preparation_bytes(self)
    }
}

// The caller separately charges binding/source storage, captured inputs and cache pixels.
// Peak/retained receipts include the owner and actual handle/vector capacities; allocator
// metadata, transient allocator over-reservation and opaque cache/driver allocations are excluded.
#[allow(dead_code)]
pub(crate) struct PreparedTextureOwner3d<G = UvPreparedScene3d> {
    geometry: G,
    textures: Vec<BoundOpaqueTexture3d>,
    digest: blake3::Hash,
    retained_bytes: u64,
    peak_bytes: u64,
    model_work: u64,
}

#[allow(dead_code)]
impl PreparedTextureOwner3d<UvPreparedScene3d> {
    pub(crate) fn prepare(
        renderer: &mut Renderer,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
    ) -> Result<Self, RenderError> {
        Self::prepare_mode(renderer, root, state, bindings, budget, None)
    }

    // This private path has distinct geometry identity and is not a Scene23 option yet.
    pub(crate) fn prepare_filtered(
        renderer: &mut Renderer,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
    ) -> Result<PreparedTextureOwner3d<FootprintPreparedScene3d>, RenderError> {
        PreparedTextureOwner3d::<FootprintPreparedScene3d>::prepare_mode(
            renderer, root, state, bindings, budget, None,
        )
    }

    pub(crate) fn prepare_maybe_scoped(
        renderer: &mut Renderer,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
        scope: Option<(&crate::NativeModelTextures, blake3::Hash)>,
    ) -> Result<Self, RenderError> {
        Self::prepare_mode(renderer, root, state, bindings, budget, scope)
    }

    pub(crate) fn prepare_filtered_maybe_scoped(
        renderer: &mut Renderer,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
        scope: Option<(&crate::NativeModelTextures, blake3::Hash)>,
    ) -> Result<PreparedTextureOwner3d<FootprintPreparedScene3d>, RenderError> {
        PreparedTextureOwner3d::<FootprintPreparedScene3d>::prepare_mode(
            renderer, root, state, bindings, budget, scope,
        )
    }
}

#[allow(dead_code)]
impl<G: TextureGeometry3d> PreparedTextureOwner3d<G> {
    fn prepare_mode(
        renderer: &mut Renderer,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        bindings: &TextureBindings3d,
        budget: PreparationBudget3d,
        scope: Option<(&crate::NativeModelTextures, blake3::Hash)>,
    ) -> Result<Self, RenderError> {
        let source = state.source();
        let declarations = scope.map_or(root.assets.as_slice(), |(scope, _)| {
            scope.declarations.as_slice()
        });
        // Bound collection traversal before validating IDs or scanning UV coordinates.
        if bindings.materials.len() > 128
            || bindings.metallic_roughness.len() > 128
            || bindings.emissive.len() > 128
            || bindings.normal_maps.len() > 128
            || bindings.mesh_uvs.len() > 128
            || source.meshes.len() > 128
            || source.materials.len() > 128
            || source.objects.len() > 128
            || declarations.len() > 256
        {
            return Err(RenderError::ResourceLimit("native texture binding count"));
        }
        let mut uv_count = 0u64;
        let mut tangent_count = 0u64;
        for mesh in &bindings.mesh_uvs {
            uv_count = add(uv_count, mesh.uv.len() as u64)?;
            tangent_count = add(tangent_count, mesh.tangents.len() as u64)?;
        }
        if uv_count > 131_072 || tangent_count > 131_072 {
            return Err(RenderError::ResourceLimit("native texture UV count"));
        }
        // Logical work reserves collection/ID comparisons and each UV component scan.
        let count = (bindings.material_binding_count()
            + bindings.mesh_uvs.len()
            + source.meshes.len()
            + source.materials.len()
            + source.objects.len()
            + declarations.len()) as u64;
        let coordinate_work = add(mul(uv_count, 2)?, mul(tangent_count, 16)?)?;
        let validation_work = add(add(256, mul(mul(count, count)?, 256)?)?, coordinate_work)?;
        let limit_work = budget.remaining_model_work.min(MAX_WORK);
        // The complete owner shares the geometry preparation's hard byte ceiling.
        let limit_bytes = budget
            .remaining_bytes
            .min(PreparationBudget3d::default().remaining_bytes);
        let env_id = state.source().environment_asset.as_deref();
        let new_cache_reserve = renderer.environment_cache_growth(env_id) as u64;
        let shared = env_id.map_or(0, |_| {
            super::environment::EnvironmentProbe3d::SHARED_BYTES as u64
        });
        let total_limit_bytes = limit_bytes;
        let environment = renderer.prepare_environment_probe(
            state,
            usize::try_from(limit_bytes)
                .map_err(|_| RenderError::ResourceLimit("HDR environment budget"))?,
            limit_work,
        )?;
        let limit_bytes = limit_bytes
            .checked_sub(new_cache_reserve)
            .ok_or(RenderError::ResourceLimit("HDR cache reserve"))?;
        let environment_work = environment.as_ref().map_or(0, |(_, _, work, _)| *work);
        let environment_peak = environment
            .as_ref()
            .map_or(0, |(_, _, _, peak)| *peak as u64);
        if validation_work > limit_work {
            return Err(RenderError::ResourceLimit("native texture owner work"));
        }
        bindings
            .validate(source, declarations, u64::MAX)
            .map_err(|e| RenderError::Validation(e.to_string()))?;

        let mut texture_work = 0u64;
        let mut nominal_ids = 0u64;
        for binding in bindings.all_material_bindings() {
            let bytes = scope.map_or(renderer.inputs.texture_bytes(), |(scope, _)| &scope.bytes);
            let source = bytes.get(&binding.asset).ok_or_else(|| {
                RenderError::InputSnapshot(format!("missing asset {}", binding.asset))
            })?;
            // One extra source scan verifies each produced handle against the current snapshot.
            texture_work = add(
                texture_work,
                super::texture::texture_preparation_work(source)?,
            )?;
            texture_work = add(texture_work, source.len() as u64)?;
            texture_work = add(texture_work, (binding.asset.len() + 64) as u64)?;
            nominal_ids = add(nominal_ids, binding.asset.len() as u64)?;
        }
        let extra_work = add(add(validation_work, texture_work)?, environment_work)?;
        if extra_work > limit_work {
            return Err(RenderError::ResourceLimit("native texture owner work"));
        }
        // The embedded geometry is already included in its own receipt.
        let extra_base =
            size_of::<Self>()
                .checked_sub(size_of::<G>())
                .ok_or(RenderError::ResourceLimit(
                    "native texture owner accounting",
                ))? as u64;
        let nominal = add(
            add(
                extra_base,
                mul(
                    (bindings.material_binding_count()) as u64,
                    size_of::<BoundOpaqueTexture3d>() as u64,
                )?,
            )?,
            nominal_ids,
        )?;
        if nominal > limit_bytes {
            return Err(RenderError::ResourceLimit("native texture owner bytes"));
        }
        let mut textures = Vec::new();
        textures
            .try_reserve_exact(bindings.material_binding_count())
            .map_err(|_| RenderError::ResourceLimit("native texture owner allocation"))?;
        let vector_bytes = mul(
            textures.capacity() as u64,
            size_of::<BoundOpaqueTexture3d>() as u64,
        )?;
        let reserved_extra = add(add(extra_base, vector_bytes)?, nominal_ids)?;
        if reserved_extra > limit_bytes {
            return Err(RenderError::ResourceLimit("native texture owner bytes"));
        }
        let geometry_budget = PreparationBudget3d {
            remaining_bytes: (limit_bytes - reserved_extra)
                .checked_sub(shared)
                .ok_or(RenderError::ResourceLimit("HDR prepared owner"))?,
            remaining_model_work: limit_work - extra_work,
        };
        let mut geometry = G::prepare(state, bindings, geometry_budget)?;
        if let Some((probe, source, _, _)) = environment {
            geometry.set_environment(probe, source);
        }
        let mut id_bytes = 0u64;
        for (index, binding) in bindings.all_material_bindings().enumerate() {
            // No texture decoding starts unless the remaining nominal handle metadata fits.
            let remaining = limit_bytes
                .checked_sub(add(
                    add(extra_base, vector_bytes)?,
                    add(geometry.peak_preparation_bytes(), id_bytes)?,
                )?)
                .ok_or(RenderError::ResourceLimit("native texture owner bytes"))?;
            let handle_limit = add(remaining, size_of::<BoundOpaqueTexture3d>() as u64)?;
            let bytes = scope.map_or(renderer.inputs.texture_bytes(), |(scope, _)| &scope.bytes);
            let source = bytes.get(&binding.asset).ok_or_else(|| {
                RenderError::InputSnapshot(format!("missing asset {}", binding.asset))
            })?;
            let handle_work = super::texture::texture_preparation_work(source)?;
            // Both packed metallic-roughness and tangent normals use linear RGB, ignoring PNG alpha.
            let data_texture = bindings.is_linear_data_slot(index);
            let emissive_texture = bindings.is_emissive_slot(index);
            let handle = if let Some((scope, namespace)) = scope {
                if emissive_texture {
                    renderer.prepare_bound_native_emissive_texture_scoped(
                        &scope.declarations,
                        &scope.bytes,
                        namespace,
                        &binding.asset,
                        handle_limit,
                        handle_work,
                    )?
                } else if data_texture {
                    renderer.prepare_bound_native_data_texture_scoped(
                        &scope.declarations,
                        &scope.bytes,
                        namespace,
                        &binding.asset,
                        handle_limit,
                        handle_work,
                    )?
                } else {
                    renderer.prepare_bound_native_texture_scoped(
                        &scope.declarations,
                        &scope.bytes,
                        namespace,
                        &binding.asset,
                        handle_limit,
                        handle_work,
                    )?
                }
            } else if emissive_texture {
                renderer.prepare_bound_native_emissive_texture(
                    root,
                    &binding.asset,
                    handle_limit,
                    handle_work,
                )?
            } else if data_texture {
                renderer.prepare_bound_native_data_texture(
                    root,
                    &binding.asset,
                    handle_limit,
                    handle_work,
                )?
            } else {
                renderer.prepare_bound_native_texture(
                    root,
                    &binding.asset,
                    handle_limit,
                    handle_work,
                )?
            };
            id_bytes = add(
                id_bytes,
                (handle.owned_metadata_bytes() - size_of::<BoundOpaqueTexture3d>()) as u64,
            )?;
            let bytes = scope.map_or(renderer.inputs.texture_bytes(), |(scope, _)| &scope.bytes);
            let snapshot = bytes
                .get(handle.asset_id())
                .ok_or_else(|| RenderError::InputSnapshot("missing texture snapshot".into()))?;
            if binding.asset != handle.asset_id()
                || blake3::hash(snapshot) != handle.source_hash()
                || handle.is_data_texture() != data_texture
                || handle.is_emissive_texture() != emissive_texture
            {
                return Err(RenderError::InputSnapshot(
                    "native texture snapshot changed".into(),
                ));
            }
            textures.push(handle);
        }
        let extra_bytes = add(add(extra_base, vector_bytes)?, id_bytes)?;
        let peak_bytes = add(
            add(geometry.peak_preparation_bytes(), extra_bytes)?,
            new_cache_reserve,
        )?
        .max(environment_peak);
        let retained_bytes = add(geometry.retained_bytes(), extra_bytes)?;
        let model_work = add(geometry.uv().scene().stats().model_work, extra_work)?;
        if peak_bytes > total_limit_bytes || model_work > limit_work {
            return Err(RenderError::ResourceLimit("native texture owner budget"));
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-native3d-texture-owner-v1\0");
        hash.update(geometry.digest().as_bytes());
        hash.update(&(textures.len() as u64).to_le_bytes());
        for texture in &textures {
            hash.update(&(texture.asset_id().len() as u64).to_le_bytes());
            hash.update(texture.asset_id().as_bytes());
            hash.update(texture.source_hash().as_bytes());
        }
        Ok(Self {
            geometry,
            textures,
            digest: hash.finalize(),
            retained_bytes,
            peak_bytes,
            model_work,
        })
    }

    pub(crate) fn geometry(&self) -> &UvPreparedScene3d {
        self.geometry.uv()
    }
    pub(crate) fn textures(&self) -> &[BoundOpaqueTexture3d] {
        &self.textures
    }
    pub(crate) fn digest(&self) -> blake3::Hash {
        self.digest
    }
    pub(crate) fn retained_bytes(&self) -> u64 {
        self.retained_bytes
    }
    pub(crate) fn peak_bytes(&self) -> u64 {
        self.peak_bytes
    }
    pub(crate) fn model_work(&self) -> u64 {
        self.model_work
    }

    // This checks material bindings and PNG snapshots only; geometry and UV changes
    // require a new owner. Callers charge the returned hashing work separately.
    pub(crate) fn validate_snapshot(
        &self,
        bindings: &TextureBindings3d,
        inputs: &dyn crate::inputs::NativeTextureInputs,
        work_limit: u64,
    ) -> Result<u64, RenderError> {
        if bindings.material_binding_count() != self.textures.len()
            || bindings.materials.len() > 128
            || bindings.metallic_roughness.len() > 128
            || bindings.emissive.len() > 128
            || bindings.normal_maps.len() > 128
        {
            return Err(RenderError::InputSnapshot(
                "native texture binding count".into(),
            ));
        }
        let mut work = 64u64;
        for (binding, texture) in bindings.all_material_bindings().zip(&self.textures) {
            if binding.material.len() > 128 || binding.asset.len() > 128 {
                return Err(RenderError::InputSnapshot(
                    "native texture binding ID".into(),
                ));
            }
            let source = inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or_else(|| RenderError::InputSnapshot("missing texture snapshot".into()))?;
            work = add(
                work,
                add(
                    source.len() as u64,
                    (binding.material.len() + binding.asset.len() + texture.asset_id().len() + 64)
                        as u64,
                )?,
            )?;
        }
        if work > work_limit.min(MAX_WORK) {
            return Err(RenderError::ResourceLimit("native texture snapshot work"));
        }
        if !self.geometry.uv().matches_material_bindings(bindings) {
            return Err(RenderError::InputSnapshot(
                "native texture binding changed".into(),
            ));
        }
        for (index, (binding, texture)) in bindings
            .all_material_bindings()
            .zip(&self.textures)
            .enumerate()
        {
            let source = inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or_else(|| RenderError::InputSnapshot("missing texture snapshot".into()))?;
            if binding.asset != texture.asset_id()
                || blake3::hash(source) != texture.source_hash()
                || texture.is_data_texture() != bindings.is_linear_data_slot(index)
                || texture.is_emissive_texture() != bindings.is_emissive_slot(index)
            {
                return Err(RenderError::InputSnapshot(
                    "native texture snapshot changed".into(),
                ));
            }
        }
        Ok(work)
    }
}

// This receipt excludes decoded base pixels, renderer input storage and draw work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FilteredTextureReceipt3d {
    pub peak_bytes: u64,
    pub model_work: u64,
}

// Viewport bytes are a nominal preflight bound; actual allocator capacity is checked at draw time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CpuFilteredAdmission3d {
    pub nominal_peak_bytes: u64,
    pub preparation_work: u64,
    pub rebuild_work: u64,
    pub estimation_work: u64,
    pub validation_work: u64,
    pub draw_work: u64,
    pub total_work: u64,
}

// The caller separately budgets decoded pixels, input snapshots and surrounding frame pools.
#[cfg(all(feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(crate) struct GpuOwnerRequest3d<'a> {
    pub device: &'a wgpu::Device,
    pub adapter: &'a wgpu::Adapter,
    pub native: &'a super::gpu::GpuNative3d,
    pub bindings: &'a TextureBindings3d,
    pub inputs: &'a dyn crate::inputs::NativeTextureInputs,
    pub gpu_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
}

#[cfg(all(feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct GpuOwnerAdmission3d {
    pub gpu_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
    // Cost of one more owner-level preflight before this admitted operation.
    pub repeat_work: u64,
}

#[cfg(all(feature = "gpu", not(feature = "gpu-canonical-raster")))]
impl GpuOwnerAdmission3d {
    // Frame admission and execution can each revisit an exposure owner.
    pub(crate) fn work_with_extra_checks(
        &self,
        checks: u64,
        limit: u64,
    ) -> Result<u64, RenderError> {
        let total = add(self.work, mul(self.repeat_work, checks)?)?;
        if total > limit.min(MAX_WORK) {
            return Err(RenderError::ResourceLimit(
                "filtered GPU repeated owner checks",
            ));
        }
        Ok(total)
    }
}

impl PreparedTextureOwner3d<FootprintPreparedScene3d> {
    // Build one temporary chain/pack set per call. The closure must complete
    // while these snapshots remain borrowed; no host allocations survive it.
    #[cfg(all(feature = "gpu", not(feature = "gpu-canonical-raster")))]
    fn with_gpu_filtered_admission<R>(
        &self,
        request: GpuOwnerRequest3d<'_>,
        admitted: impl FnOnce(
            super::gpu_filtered_resources::FilteredSources3d<'_>,
            GpuOwnerAdmission3d,
            super::gpu::GpuHeadroom3d,
            u64,
        ) -> Result<R, RenderError>,
    ) -> Result<R, RenderError> {
        use super::{
            gpu::GpuHeadroom3d, gpu_filtered_resources::FilteredSources3d,
            gpu_footprint_pack::GpuFootprintPack3d, gpu_texture_resources::GpuTextureSources3d,
        };
        let work_limit = request.work.min(MAX_WORK);
        let budget = PreparationBudget3d {
            remaining_bytes: request.metadata_bytes,
            remaining_model_work: work_limit,
        };
        let (result, _) = self.with_mip_chains(budget, |geometry, textures, chains, receipt| {
            let pack_room = request
                .metadata_bytes
                .checked_sub(receipt.peak_bytes)
                .ok_or(RenderError::ResourceLimit("filtered GPU owner metadata"))?;
            let pack_work_room = work_limit
                .checked_sub(receipt.model_work)
                .ok_or(RenderError::ResourceLimit("filtered GPU owner work"))?;
            let packed = GpuFootprintPack3d::build(
                geometry,
                request.device.limits().max_storage_buffer_binding_size,
                pack_room,
                pack_work_room,
            )
            .map_err(|e| RenderError::Validation(format!("filtered GPU pack: {e:?}")))?;
            let host = add(receipt.peak_bytes, packed.bytes())?;
            let gpu_metadata = request
                .metadata_bytes
                .checked_sub(host)
                .ok_or(RenderError::ResourceLimit("filtered GPU combined metadata"))?;
            let chain_rebuild = receipt
                .model_work
                .checked_sub(self.model_work)
                .ok_or(RenderError::ResourceLimit("filtered GPU chain rebuild"))?;
            // Preflight and encode share these exact chains and pack. Charge the
            // owner and this one build; a frame's separate earlier check is
            // still accounted by repeat_work.
            let host_work = add(receipt.model_work, packed.work())?;
            let gpu_work = work_limit
                .checked_sub(host_work)
                .ok_or(RenderError::ResourceLimit("filtered GPU host work"))?;
            let sources = FilteredSources3d {
                textures: GpuTextureSources3d {
                    prepared: geometry.uv(),
                    bindings: request.bindings,
                    textures,
                    inputs: request.inputs,
                },
                footprint: geometry,
                packed: &packed,
                chains,
            };
            let gpu = request
                .native
                .preflight_filtered(
                    request.device,
                    request.adapter,
                    sources,
                    GpuHeadroom3d {
                        owned_bytes: request.gpu_bytes,
                        metadata_bytes: gpu_metadata,
                    },
                    gpu_work,
                )
                .map_err(|e| RenderError::Gpu(e.to_string()))?;
            // Encode independently rechecks device, adapter, bindings and input
            // identities, and retains the GPU status gate as before.
            let gpu_total = gpu
                .work_with_extra_preflights(1, gpu_work)
                .map_err(|e| RenderError::Gpu(e.to_string()))?;
            let repeat_work = add(add(chain_rebuild, packed.work())?, gpu.preflight_work)?;
            let admission = GpuOwnerAdmission3d {
                gpu_bytes: gpu.peak_bound_bytes,
                metadata_bytes: add(host, gpu.metadata_bytes)?,
                work: add(host_work, gpu_total)?,
                repeat_work,
            };
            admitted(
                sources,
                admission,
                GpuHeadroom3d {
                    owned_bytes: gpu.peak_bound_bytes,
                    metadata_bytes: gpu.metadata_bytes,
                },
                gpu_total,
            )
        })?;
        result
    }

    // Reserve a future draw. A separate frame-wide admission is still charged
    // explicitly via work_with_extra_checks; no limit is relaxed.
    #[cfg(all(feature = "gpu", not(feature = "gpu-canonical-raster")))]
    #[allow(dead_code)]
    pub(crate) fn preflight_gpu_filtered(
        &self,
        request: GpuOwnerRequest3d<'_>,
    ) -> Result<GpuOwnerAdmission3d, RenderError> {
        self.with_gpu_filtered_admission(request, |_, admission, _, _| Ok(admission))
    }

    // Admit and encode before dropping the same temporary chains and pack.
    // The returned submission stays gated until the GPU error status is checked.
    #[cfg(all(feature = "gpu", not(feature = "gpu-canonical-raster")))]
    #[allow(dead_code)]
    pub(crate) fn encode_gpu_filtered(
        &self,
        request: GpuOwnerRequest3d<'_>,
    ) -> Result<
        (
            super::gpu_footprint_gate::PendingFootprintFrame3d<super::gpu::GpuFilteredViewport3d>,
            GpuOwnerAdmission3d,
        ),
        RenderError,
    > {
        self.with_gpu_filtered_admission(request, |sources, admission, headroom, work| {
            let pending = request
                .native
                .encode_filtered(request.device, request.adapter, sources, headroom, work)
                .map_err(|e| RenderError::Gpu(e.to_string()))?;
            Ok((pending, admission))
        })
    }

    // The experimental frame path calls this once while admitting work, then
    // preflights at the end of preparation and again before drawing. Drawing
    // rebuilds and validates once more. Cache hits retain conservative charges.
    #[allow(dead_code)]
    pub(crate) fn preflight_cpu_filtered(
        &self,
        bindings: &TextureBindings3d,
        inputs: &dyn crate::inputs::NativeTextureInputs,
        preparation: PreparationBudget3d,
        total_bytes: u64,
        total_work: u64,
    ) -> Result<CpuFilteredAdmission3d, RenderError> {
        let total_work = total_work.min(MAX_WORK);
        let preparation = PreparationBudget3d {
            remaining_bytes: preparation.remaining_bytes.min(total_bytes),
            remaining_model_work: preparation.remaining_model_work.min(total_work),
        };
        let (result, _) =
            self.with_mip_chains(preparation, |geometry, textures, chains, receipt| {
                let scan_work = super::cpu::CpuViewport3d::filtered_validation_work(
                    geometry, bindings, textures, inputs,
                )
                .map_err(|cause| RenderError::Validation(cause.to_string()))?;
                let work = super::cpu::CpuViewport3d::filtered_draw_work(
                    geometry, bindings, textures, inputs,
                )
                .map_err(|cause| RenderError::Validation(cause.to_string()))?;
                let chain_work = receipt
                    .model_work
                    .checked_sub(self.model_work)
                    .ok_or(RenderError::ResourceLimit("filtered CPU rebuild work"))?;
                // Three preflights plus one draw use four chain builds in total;
                // the first build is already included in the preparation receipt.
                let rebuild_work = mul(chain_work, 3)?;
                let estimation_work = mul(scan_work, 3)?;
                let validation_work = mul(scan_work, 3)?;
                let required_work = add(
                    add(receipt.model_work, rebuild_work)?,
                    add(add(estimation_work, validation_work)?, work)?,
                )?;
                if required_work > total_work {
                    return Err(RenderError::ResourceLimit("filtered CPU combined work"));
                }
                super::cpu::CpuViewport3d::validate_filtered_inputs(
                    geometry, bindings, textures, chains, inputs, scan_work,
                )
                .map_err(|cause| RenderError::Validation(cause.to_string()))?;
                // Conservatively retain the preparation peak while admitting the viewport.
                let viewport_room = total_bytes
                    .checked_sub(receipt.peak_bytes)
                    .ok_or(RenderError::ResourceLimit("filtered CPU combined bytes"))?;
                let viewport =
                    super::cpu::CpuViewport3d::preflight(geometry.uv().scene(), viewport_room)
                        .map_err(|cause| RenderError::Validation(cause.to_string()))?;
                Ok(CpuFilteredAdmission3d {
                    nominal_peak_bytes: add(receipt.peak_bytes, viewport)?,
                    preparation_work: receipt.model_work,
                    rebuild_work,
                    estimation_work,
                    validation_work,
                    draw_work: work,
                    total_work: required_work,
                })
            })?;
        result
    }

    // Chains borrow this owner only for the callback, avoiding self-referential storage.
    // The supplied budget includes owner preparation, mip preflight, build and one view;
    // rendering, decoded source pixels, cache metadata and allocator metadata are separate.
    pub(crate) fn with_mip_chains<R>(
        &self,
        budget: PreparationBudget3d,
        draw: impl FnOnce(
            &FootprintPreparedScene3d,
            &[BoundOpaqueTexture3d],
            &[&MipChain3d<'_>],
            FilteredTextureReceipt3d,
        ) -> R,
    ) -> Result<(R, FilteredTextureReceipt3d), RenderError> {
        let bytes = budget
            .remaining_bytes
            .min(PreparationBudget3d::default().remaining_bytes);
        let work = budget.remaining_model_work.min(MAX_WORK);
        if self.peak_bytes > bytes {
            return Err(RenderError::ResourceLimit("filtered texture owner bytes"));
        }
        let chain_bytes = bytes
            .checked_sub(self.retained_bytes)
            .ok_or(RenderError::ResourceLimit("filtered texture owner bytes"))?;
        let remaining_work = work
            .checked_sub(self.model_work)
            .ok_or(RenderError::ResourceLimit("filtered texture owner work"))?;
        let plan = MipChainSet3d::preflight(&self.textures, chain_bytes, remaining_work)
            .map_err(|_| RenderError::ResourceLimit("filtered texture mip preflight"))?;
        let build_work = remaining_work
            .checked_sub(plan.preflight_work)
            .ok_or(RenderError::ResourceLimit("filtered texture mip work"))?;
        let chains = MipChainSet3d::build(&self.textures, chain_bytes, build_work)
            .map_err(|_| RenderError::ResourceLimit("filtered texture mip build"))?;
        #[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
        TEST_MIP_BUILDS.with(|count| count.set(count.get().saturating_add(1)));
        let peak_bytes = self
            .peak_bytes
            .max(add(self.retained_bytes, chains.peak_bytes())?);
        let model_work = add(
            self.model_work,
            add(
                plan.preflight_work,
                add(chains.build_work(), chains.view_work())?,
            )?,
        )?;
        if peak_bytes > bytes || model_work > work {
            return Err(RenderError::ResourceLimit(
                "filtered texture combined budget",
            ));
        }
        // The caller can subtract this receipt before scheduling any draw work.
        let receipt = FilteredTextureReceipt3d {
            peak_bytes,
            model_work,
        };
        let output = chains
            .with_chains(chains.view_work(), |views| {
                draw(&self.geometry, &self.textures, views, receipt)
            })
            .map_err(|_| RenderError::ResourceLimit("filtered texture mip view"))?;
        Ok((output, receipt))
    }

    pub(crate) fn footprint_geometry(&self) -> &FootprintPreparedScene3d {
        &self.geometry
    }
}

#[cfg(test)]
#[path = "prepared_texture_tests.rs"]
pub(super) mod tests;
