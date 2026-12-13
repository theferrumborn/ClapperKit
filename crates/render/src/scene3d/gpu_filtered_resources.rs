//! Combined snapshot-checked mip and footprint resources for native GPU scenes.
// The caller separately charges prepared geometry, captured inputs, CPU mip chains,
// host footprint packing and the eventual viewport, bindings and status readback.
use super::{
    gpu_footprint_pack::GpuFootprintPack3d,
    gpu_footprint_upload::{FootprintHeadroom3d, GpuFootprintUpload3d},
    gpu_mip_upload::{GpuMipHeadroom3d, GpuMipUpload3d},
    gpu_texture_resources::GpuTextureSources3d,
    mipmap::MipChain3d,
    prepare::FootprintPreparedScene3d,
};
use std::mem::size_of;

const MAX_BINDINGS: usize = 4 * rve_scene::texture3d::MAX_TEXTURE_BINDINGS_3D;
const MAX_RESOURCE: u64 = 1024 * 1024 * 1024;
const MAX_METADATA: u64 = 128 * 1024 * 1024;
const MAX_WORK: u64 = 1_000_000_000;

#[derive(Clone, Copy)]
pub(super) struct FilteredSources3d<'a> {
    pub textures: GpuTextureSources3d<'a>,
    pub footprint: &'a FootprintPreparedScene3d,
    pub packed: &'a GpuFootprintPack3d,
    pub chains: &'a [&'a MipChain3d<'a>],
}

#[cfg(test)]
#[path = "gpu_filtered_resources_tests.rs"]
mod tests;
#[derive(Clone, Copy, Debug)]
pub(super) struct FilteredHeadroom3d {
    pub resource_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FilteredReceipt3d {
    pub resource_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
    // Added to work when this external preflight is repeated by encode.
    pub preflight_work: u64,
}
#[derive(Debug)]
pub(super) struct FilteredResourceError3d(&'static str);
type Result3d<T> = Result<T, FilteredResourceError3d>;
fn add(a: u64, b: u64) -> Result3d<u64> {
    a.checked_add(b).ok_or(FilteredResourceError3d("overflow"))
}
fn mul(a: u64, b: u64) -> Result3d<u64> {
    a.checked_mul(b).ok_or(FilteredResourceError3d("overflow"))
}

// Every resource must remain live until its command submission completes.
#[must_use = "retain filtered resources through GPU completion"]
pub(super) struct GpuFilteredResources3d {
    mips: Vec<GpuMipUpload3d>,
    binding_map: Vec<usize>,
    footprint: GpuFootprintUpload3d,
    receipt: FilteredReceipt3d,
    source: blake3::Hash,
}

struct FilteredPlan3d {
    receipt: FilteredReceipt3d,
    mip: [Option<super::gpu_mip_upload::GpuMipReceipt3d>; MAX_BINDINGS],
    footprint: super::gpu_footprint_upload::FootprintReceipt3d,
    unique_first: [usize; MAX_BINDINGS],
    binding_map: [usize; MAX_BINDINGS],
    unique_count: usize,
}
impl GpuFilteredResources3d {
    // Allocation-free admission, including the two identity/plan passes performed by encode.
    fn plan(
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        src: FilteredSources3d<'_>,
        room: FilteredHeadroom3d,
    ) -> Result3d<FilteredPlan3d> {
        let n = src.chains.len();
        let input = src.textures;
        if n > MAX_BINDINGS
            || n != input.textures.len()
            || n != input.bindings.all_material_bindings().count()
            || n != input.prepared.texture_binding_count()
            || !std::ptr::eq(src.footprint.uv(), input.prepared)
            || src.packed.source() != src.footprint.digest()
        {
            return Err(FilteredResourceError3d("source or binding count"));
        }
        let limits = device.limits();
        let sampled_textures = if !input.bindings.normal_maps.is_empty() {
            5
        } else if !input.bindings.emissive.is_empty() {
            4
        } else if !input.bindings.metallic_roughness.is_empty() {
            3
        } else {
            2
        };
        if limits.max_bind_groups < 4
            || limits.max_inter_stage_shader_variables
                < if input.bindings.normal_maps.is_empty() {
                    6
                } else {
                    7
                }
            || limits.max_storage_buffers_per_shader_stage < 3
            || limits.max_sampled_textures_per_shader_stage < sampled_textures
            || !adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
        {
            return Err(FilteredResourceError3d(
                "filtered GPU capability unavailable",
            ));
        }
        // Reserve snapshot hashing and comparison before reading identity bytes.
        // Charge the complete bounded quadratic identity scan before comparing IDs.
        let mut identity = add(
            add(512, mul(n as u64, 512)?)?,
            mul(mul(n as u64, n as u64)?, 256)?,
        )?;
        for (binding, texture) in input.bindings.all_material_bindings().zip(input.textures) {
            if binding.material.is_empty()
                || binding.material.len() > 128
                || binding.asset.is_empty()
                || binding.asset.len() > 128
                || texture.asset_id().is_empty()
                || texture.asset_id().len() > 128
            {
                return Err(FilteredResourceError3d("identity length"));
            }
            let bytes = input
                .inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or(FilteredResourceError3d("snapshot missing"))?;
            identity = add(identity, bytes.len() as u64)?;
        }
        if identity > room.work.min(MAX_WORK) {
            return Err(FilteredResourceError3d("identity work"));
        }
        if !input.prepared.matches_material_bindings(input.bindings) {
            return Err(FilteredResourceError3d("binding identity"));
        }
        let mut unique_first = [0usize; MAX_BINDINGS];
        let mut binding_map = [0usize; MAX_BINDINGS];
        let mut unique_count = 0usize;
        for (index, ((binding, texture), chain)) in input
            .bindings
            .all_material_bindings()
            .zip(input.textures)
            .zip(src.chains)
            .enumerate()
        {
            let bytes = input
                .inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or(FilteredResourceError3d("snapshot missing"))?;
            let (size, base) = chain.level(0).ok_or(FilteredResourceError3d("mip base"))?;
            if binding.asset != texture.asset_id()
                || blake3::hash(bytes) != texture.source_hash()
                || size != texture.texture().size()
                || !std::ptr::eq(base, texture.texture().linear_rgba())
                || texture.is_data_texture() != input.bindings.is_linear_data_slot(index)
                || texture.is_emissive_texture() != input.bindings.is_emissive_slot(index)
            {
                return Err(FilteredResourceError3d("snapshot or mip identity"));
            }
            // Reuse only the same captured asset and the same immutable decoded owner.
            let duplicate = (0..unique_count).find(|&j| {
                let prior = &input.textures[unique_first[j]];
                prior.asset_id() == texture.asset_id()
                    && prior.source_hash() == texture.source_hash()
                    && prior.is_data_texture() == texture.is_data_texture()
                    && prior.is_emissive_texture() == texture.is_emissive_texture()
                    && prior.texture().size() == texture.texture().size()
                    && std::ptr::eq(
                        prior.texture().linear_rgba(),
                        texture.texture().linear_rgba(),
                    )
            });
            let slot = match duplicate {
                Some(slot) => slot,
                None => {
                    unique_first[unique_count] = index;
                    unique_count += 1;
                    unique_count - 1
                }
            };
            binding_map[index] = slot;
        }
        // Account for retained owner/vector headers and bounded plan/stack workspaces.
        let meta = add(
            add(
                size_of::<Self>() as u64,
                add(
                    mul(unique_count as u64, size_of::<GpuMipUpload3d>() as u64)?,
                    mul(n as u64, size_of::<usize>() as u64)?,
                )?,
            )?,
            add(mul(size_of::<FilteredPlan3d>() as u64, 2)?, 4096)?,
        )?;
        let mut resource = meta;
        let mut metadata = meta;
        let mut first = identity;
        let mut encoding = mul(n as u64, 16)?;
        let fp = GpuFootprintUpload3d::preflight(
            device,
            src.packed,
            FootprintHeadroom3d {
                resource_bytes: MAX_RESOURCE,
                metadata_bytes: MAX_METADATA,
                work: MAX_WORK,
            },
        )
        .map_err(|_| FilteredResourceError3d("footprint admission"))?;
        resource = add(resource, fp.resource_bytes)?;
        metadata = add(metadata, fp.metadata_bytes)?;
        first = add(first, fp.preflight_work)?;
        encoding = add(encoding, fp.work)?;
        let mut mip = [None; MAX_BINDINGS];
        for (slot, &first_index) in mip.iter_mut().zip(&unique_first[..unique_count]) {
            let chain = &src.chains[first_index];
            let plan = GpuMipUpload3d::preflight(
                device,
                adapter,
                chain,
                GpuMipHeadroom3d {
                    resource_bytes: MAX_RESOURCE,
                    host_metadata_bytes: MAX_METADATA,
                    work: MAX_WORK,
                },
            )
            .map_err(|_| FilteredResourceError3d("mip admission"))?;
            let r = plan.receipt;
            resource = add(resource, r.tracked_total_bytes)?;
            metadata = add(metadata, r.host_metadata_bytes)?;
            first = add(first, r.preflight_work)?;
            encoding = add(encoding, r.work)?;
            *slot = Some(r);
        }
        let work = add(first, encoding)?;
        if resource > room.resource_bytes.min(MAX_RESOURCE)
            || metadata > room.metadata_bytes.min(MAX_METADATA)
            || work > room.work.min(MAX_WORK)
        {
            return Err(FilteredResourceError3d("combined resource budget"));
        }
        Ok(FilteredPlan3d {
            receipt: FilteredReceipt3d {
                resource_bytes: resource,
                metadata_bytes: metadata,
                work,
                preflight_work: first,
            },
            mip,
            footprint: fp,
            unique_first,
            binding_map,
            unique_count,
        })
    }
    pub(super) fn preflight(
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        src: FilteredSources3d<'_>,
        room: FilteredHeadroom3d,
    ) -> Result3d<FilteredReceipt3d> {
        Ok(Self::plan(device, adapter, src, room)?.receipt)
    }

    // On error the caller must discard the encoder: it may contain partial copies.
    pub(super) fn encode(
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        encoder: &mut wgpu::CommandEncoder,
        src: FilteredSources3d<'_>,
        room: FilteredHeadroom3d,
    ) -> Result3d<Self> {
        let plan = Self::plan(device, adapter, src, room)?;
        let mut mips = Vec::new();
        mips.try_reserve_exact(plan.unique_count)
            .map_err(|_| FilteredResourceError3d("allocation"))?;
        // Any allocator over-reservation is charged before requesting the next vector.
        let extra_mips = mul(
            (mips.capacity() - plan.unique_count) as u64,
            size_of::<GpuMipUpload3d>() as u64,
        )?;
        if add(plan.receipt.resource_bytes, extra_mips)? > room.resource_bytes.min(MAX_RESOURCE)
            || add(plan.receipt.metadata_bytes, extra_mips)? > room.metadata_bytes.min(MAX_METADATA)
        {
            return Err(FilteredResourceError3d("actual mip vector budget"));
        }
        let mut binding_map = Vec::new();
        binding_map
            .try_reserve_exact(src.chains.len())
            .map_err(|_| FilteredResourceError3d("binding map allocation"))?;
        let extra = add(
            extra_mips,
            mul(
                (binding_map.capacity() - src.chains.len()) as u64,
                size_of::<usize>() as u64,
            )?,
        )?;
        let mut receipt = plan.receipt;
        receipt.resource_bytes = add(receipt.resource_bytes, extra)?;
        receipt.metadata_bytes = add(receipt.metadata_bytes, extra)?;
        if receipt.resource_bytes > room.resource_bytes.min(MAX_RESOURCE)
            || receipt.metadata_bytes > room.metadata_bytes.min(MAX_METADATA)
        {
            return Err(FilteredResourceError3d("actual metadata budget"));
        }
        let f = plan.footprint;
        let footprint = GpuFootprintUpload3d::create(
            device,
            src.packed,
            FootprintHeadroom3d {
                resource_bytes: f.resource_bytes,
                metadata_bytes: f.metadata_bytes,
                work: f.work,
            },
        )
        .map_err(|_| FilteredResourceError3d("footprint upload"))?;
        binding_map.extend_from_slice(&plan.binding_map[..src.chains.len()]);
        for i in 0..plan.unique_count {
            let chain = &src.chains[plan.unique_first[i]];
            let r = plan.mip[i].ok_or(FilteredResourceError3d("missing mip plan"))?;
            // A smaller allowance fails before any commands are submitted.
            let upload = GpuMipUpload3d::encode(
                device,
                adapter,
                encoder,
                chain,
                GpuMipHeadroom3d {
                    resource_bytes: r.tracked_total_bytes,
                    host_metadata_bytes: r.host_metadata_bytes,
                    work: r.work,
                },
            )
            .map_err(|_| FilteredResourceError3d("mip upload"))?;
            let actual = upload.receipt();
            if actual.tracked_total_bytes > r.tracked_total_bytes
                || actual.host_metadata_bytes > r.host_metadata_bytes
                || actual.work > r.work
            {
                return Err(FilteredResourceError3d("actual mip exceeded admission"));
            }
            mips.push(upload);
        }
        Ok(Self {
            mips,
            binding_map,
            footprint,
            receipt,
            source: src.footprint.digest(),
        })
    }
    pub(super) fn view(&self, binding: usize) -> Option<&wgpu::TextureView> {
        self.mips
            .get(*self.binding_map.get(binding)?)
            .map(GpuMipUpload3d::view)
    }
    pub(super) fn footprint(&self) -> &GpuFootprintUpload3d {
        &self.footprint
    }
    pub(super) fn receipt(&self) -> FilteredReceipt3d {
        self.receipt
    }
    pub(super) fn source(&self) -> blake3::Hash {
        self.source
    }
    // The frame gate takes the status owner while the viewport retains mip uploads.
    pub(super) fn into_parts(
        self,
    ) -> (Vec<GpuMipUpload3d>, GpuFootprintUpload3d, FilteredReceipt3d) {
        (self.mips, self.footprint, self.receipt)
    }
}
