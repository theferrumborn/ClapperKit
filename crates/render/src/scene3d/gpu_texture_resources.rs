//! Bounded GPU uploads for private native opaque texture preparation.
// The caller must subtract these receipts from the same shared exposure allowance
// used by the rest of the GPU viewport; no scene-format integration is implied.

use super::{prepare::UvPreparedScene3d, texture::BoundOpaqueTexture3d};
use rve_scene::texture3d::TextureBindings3d;
use std::{fmt, mem::size_of};

const MAX_BINDINGS: usize = 4 * rve_scene::texture3d::MAX_TEXTURE_BINDINGS_3D;
const MAX_WORK: u64 = 1_000_000_000;
const MAX_OWNED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 128 * 1024 * 1024;
// Explicit model for opaque driver view/binding bookkeeping, not a measurement.
const OBJECT_METADATA_ALLOWANCE: u64 = 4096;

#[derive(Debug, Clone, Copy)]
pub(super) struct GpuTextureHeadroom3d {
    // Remaining shared allowance after all other live viewport/cache resources.
    pub resource_bytes: u64,
    pub host_metadata_bytes: u64,
    pub work: u64,
}

// Bind all immutable inputs to one explicit snapshot for resource admission.
#[derive(Clone, Copy)]
pub(crate) struct GpuTextureSources3d<'a> {
    pub prepared: &'a UvPreparedScene3d,
    pub bindings: &'a TextureBindings3d,
    pub textures: &'a [BoundOpaqueTexture3d],
    pub inputs: &'a dyn crate::inputs::NativeTextureInputs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GpuTextureReceipt3d {
    pub texture_bytes: u64,
    pub staging_bytes: u64,
    pub upload_allowance_bytes: u64,
    pub host_packing_bytes: u64,
    pub host_metadata_bytes: u64,
    pub tracked_total_bytes: u64,
    pub work: u64,
    // Portion repeated by every read-only preflight invocation.
    pub preflight_work: u64,
}

#[derive(Debug)]
pub(super) struct GpuTextureError3d(&'static str);
impl fmt::Display for GpuTextureError3d {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "native GPU texture: {}", self.0)
    }
}
impl std::error::Error for GpuTextureError3d {}
type Result3d<T> = Result<T, GpuTextureError3d>;

fn add(a: u64, b: u64) -> Result3d<u64> {
    a.checked_add(b)
        .ok_or(GpuTextureError3d("byte/work overflow"))
}
fn mul(a: u64, b: u64) -> Result3d<u64> {
    a.checked_mul(b)
        .ok_or(GpuTextureError3d("byte/work overflow"))
}
fn as_u64(value: usize) -> Result3d<u64> {
    u64::try_from(value).map_err(|_| GpuTextureError3d("length overflow"))
}

// A fixed-size admission plan keeps preflight heap-free and reusable by callers.
pub(super) struct GpuTexturePreflight3d {
    unique_first: [usize; MAX_BINDINGS],
    binding_map: [usize; MAX_BINDINGS],
    unique_count: usize,
    max_staging_bytes: u64,
    object_metadata: u64,
    pub receipt: GpuTextureReceipt3d,
}

struct TextureUpload3d {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    staging: wgpu::Buffer,
    size: [u32; 2],
    row_bytes: u32,
}

// Retain staging and texture resources until the encoded submission has finished.
pub(super) struct GpuTextureResources3d {
    uploads: Vec<TextureUpload3d>,
    binding_indices: Vec<usize>,
    receipt: GpuTextureReceipt3d,
    digest: blake3::Hash,
}

impl GpuTextureResources3d {
    pub(super) fn view_for_binding(&self, index: usize) -> Option<&wgpu::TextureView> {
        self.uploads
            .get(*self.binding_indices.get(index)?)
            .map(|upload| &upload.view)
    }

    pub(super) fn receipt(&self) -> GpuTextureReceipt3d {
        self.receipt
    }
    pub(super) fn digest(&self) -> blake3::Hash {
        self.digest
    }

    /// Verify immutable source identity and nominal budgets without allocation or encoding.
    /// The receipt is a lower bound for host Vec capacity; encode checks actual capacity.
    pub(super) fn preflight(
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        sources: GpuTextureSources3d<'_>,
        headroom: GpuTextureHeadroom3d,
    ) -> Result3d<GpuTexturePreflight3d> {
        let GpuTextureSources3d {
            prepared,
            bindings,
            textures,
            inputs,
        } = sources;
        if bindings.all_material_bindings().count() > MAX_BINDINGS
            || textures.len() != bindings.all_material_bindings().count()
            || textures.len() != prepared.texture_binding_count()
        {
            return Err(GpuTextureError3d("binding count"));
        }
        let usages = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        if !adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
            .allowed_usages
            .contains(usages)
        {
            return Err(GpuTextureError3d(
                "RGBA32Float upload or sampling unavailable",
            ));
        }
        let limits = device.limits();
        let sampled_textures = if !bindings.normal_maps.is_empty() {
            5
        } else if !bindings.emissive.is_empty() {
            4
        } else if !bindings.metallic_roughness.is_empty() {
            3
        } else {
            2
        };
        if limits.max_sampled_textures_per_shader_stage < sampled_textures
            || limits.max_bind_groups < 3
        {
            return Err(GpuTextureError3d("texture pipeline device limits"));
        }

        // All discovery and arithmetic use fixed stack arrays; no GPU/heap allocations yet.
        let mut unique_first = [0usize; MAX_BINDINGS];
        let mut binding_map = [0usize; MAX_BINDINGS];
        let mut unique_count = 0usize;
        let mut texture_bytes = 0u64;
        let mut staging_bytes = 0u64;
        let mut max_staging_bytes = 0u64;
        // Charge worst-case repeated ID/hash comparisons before entering the quadratic scan.
        let count = as_u64(textures.len())?;
        let mut preflight_work = add(128, mul(mul(mul(count, count)?, 2)?, 160)?)?;
        let mut upload_work = 0u64;
        if preflight_work > headroom.work.min(MAX_WORK) {
            return Err(GpuTextureError3d("resource or work budget"));
        }
        for (i, (binding, texture)) in bindings.all_material_bindings().zip(textures).enumerate() {
            if binding.material.is_empty()
                || binding.material.len() > 128
                || binding.asset.is_empty()
                || binding.asset.len() > 128
                || binding.asset != texture.asset_id()
                || texture.is_data_texture() != bindings.is_linear_data_slot(i)
                || texture.is_emissive_texture() != bindings.is_emissive_slot(i)
            {
                return Err(GpuTextureError3d("binding identity"));
            }
            let source = inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or(GpuTextureError3d("missing input snapshot"))?;
            // Hash binding identity and later digest the asset ID a second time.
            preflight_work = add(
                preflight_work,
                as_u64(binding.material.len() + 2 * binding.asset.len() + 96)?,
            )?;
            let duplicate = (0..unique_count).find(|&j| {
                let first = &textures[unique_first[j]];
                first.asset_id() == texture.asset_id()
                    && first.source_hash() == texture.source_hash()
                    && first.is_data_texture() == texture.is_data_texture()
                    && first.is_emissive_texture() == texture.is_emissive_texture()
            });
            if let Some(j) = duplicate {
                binding_map[i] = j;
                continue;
            }
            // Same declared asset ID with different captured hashes is always invalid.
            if (0..unique_count).any(|j| {
                let first = &textures[unique_first[j]];
                first.asset_id() == texture.asset_id()
                    && first.source_hash() != texture.source_hash()
            }) {
                return Err(GpuTextureError3d("conflicting texture snapshots"));
            }
            let [width, height] = texture.texture().size();
            let pixels = mul(u64::from(width), u64::from(height))?;
            if width == 0
                || height == 0
                || width > limits.max_texture_dimension_2d
                || height > limits.max_texture_dimension_2d
                || as_u64(texture.texture().linear_rgba().len())? != pixels
            {
                return Err(GpuTextureError3d("texture dimensions"));
            }
            let packed_row = mul(u64::from(width), 16)?;
            let padded_row = add(packed_row, 255)? & !255;
            let staging = mul(padded_row, u64::from(height))?;
            if staging > limits.max_buffer_size || padded_row > u64::from(u32::MAX) {
                return Err(GpuTextureError3d("staging buffer limit"));
            }
            // Model texture row and height padding rather than just logical texel bytes.
            // The device's opaque tiled allocation can still differ from this allowance.
            let texture_height = add(u64::from(height), 63)? & !63;
            texture_bytes = add(texture_bytes, mul(padded_row, texture_height)?)?;
            staging_bytes = add(staging_bytes, staging)?;
            max_staging_bytes = max_staging_bytes.max(staging);
            // Snapshot hashing repeats at preflight; packing and row initialization do not.
            preflight_work = add(preflight_work, as_u64(source.len())?)?;
            upload_work = add(upload_work, add(staging, mul(pixels, 16)?)?)?;
            unique_first[unique_count] = i;
            binding_map[i] = unique_count;
            unique_count += 1;
        }
        // Also charge host initialization, mapped-buffer copy and GPU upload, not just packing.
        upload_work = add(upload_work, add(max_staging_bytes, mul(staging_bytes, 2)?)?)?;
        let work = add(preflight_work, upload_work)?;
        let nominal_metadata = add(
            (size_of::<Self>() + size_of::<Vec<u8>>()) as u64,
            add(
                mul(as_u64(unique_count)?, size_of::<TextureUpload3d>() as u64)?,
                mul(as_u64(textures.len())?, size_of::<usize>() as u64)?,
            )?,
        )?;
        let object_metadata = mul(as_u64(unique_count)?, OBJECT_METADATA_ALLOWANCE)?;
        let model_metadata = add(nominal_metadata, object_metadata)?;
        // Mapped staging can retain an additional opaque backend copy while the GPU uses it.
        let tracked = add(
            add(texture_bytes, staging_bytes)?,
            add(add(staging_bytes, model_metadata)?, max_staging_bytes)?,
        )?;
        if work > headroom.work.min(MAX_WORK)
            || add(model_metadata, max_staging_bytes)?
                > headroom.host_metadata_bytes.min(MAX_METADATA_BYTES)
            || tracked > headroom.resource_bytes.min(MAX_OWNED_BYTES)
        {
            return Err(GpuTextureError3d("resource or work budget"));
        }
        if !prepared.matches_material_bindings(bindings) {
            return Err(GpuTextureError3d("prepared binding identity"));
        }
        for &first in &unique_first[..unique_count] {
            let texture = &textures[first];
            let source = inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or(GpuTextureError3d("missing input snapshot"))?;
            if blake3::hash(source) != texture.source_hash() {
                return Err(GpuTextureError3d("source snapshot identity"));
            }
        }

        Ok(GpuTexturePreflight3d {
            unique_first,
            binding_map,
            unique_count,
            max_staging_bytes,
            object_metadata,
            receipt: GpuTextureReceipt3d {
                texture_bytes,
                staging_bytes,
                upload_allowance_bytes: staging_bytes,
                host_packing_bytes: max_staging_bytes,
                host_metadata_bytes: add(model_metadata, max_staging_bytes)?,
                tracked_total_bytes: tracked,
                work,
                preflight_work,
            },
        })
    }

    /// Preflight, verify and encode uploads without submitting them.
    /// The adapter must be the one that created the device. The caller charges
    /// borrowed inputs and other viewport resources against the same budget.
    pub(super) fn encode(
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        encoder: &mut wgpu::CommandEncoder,
        sources: GpuTextureSources3d<'_>,
        headroom: GpuTextureHeadroom3d,
    ) -> Result3d<Self> {
        // Recheck the immutable snapshot and nominal limits at the point of use.
        let plan = Self::preflight(device, adapter, sources, headroom)?;
        let GpuTextureSources3d {
            prepared, textures, ..
        } = sources;
        let GpuTexturePreflight3d {
            unique_first,
            binding_map,
            unique_count,
            max_staging_bytes,
            object_metadata,
            receipt: nominal,
        } = plan;
        let texture_bytes = nominal.texture_bytes;
        let staging_bytes = nominal.staging_bytes;
        let work = nominal.work;
        let preflight_work = nominal.preflight_work;
        let usages = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        // Charge actual Vec capacities before any GPU allocation or encoder mutation.
        let mut host_pixels = Vec::<u8>::new();
        host_pixels
            .try_reserve_exact(
                usize::try_from(max_staging_bytes)
                    .map_err(|_| GpuTextureError3d("host staging length"))?,
            )
            .map_err(|_| GpuTextureError3d("host staging allocation"))?;
        let host_packing_bytes = as_u64(host_pixels.capacity())?;
        let mut uploads = Vec::new();
        uploads
            .try_reserve_exact(unique_count)
            .map_err(|_| GpuTextureError3d("upload metadata allocation"))?;
        let mut binding_indices = Vec::new();
        binding_indices
            .try_reserve_exact(textures.len())
            .map_err(|_| GpuTextureError3d("binding metadata allocation"))?;
        let host_metadata = add(
            (size_of::<Self>() + size_of::<Vec<u8>>()) as u64,
            add(
                mul(
                    as_u64(uploads.capacity())?,
                    size_of::<TextureUpload3d>() as u64,
                )?,
                mul(
                    as_u64(binding_indices.capacity())?,
                    size_of::<usize>() as u64,
                )?,
            )?,
        )?;
        let metadata = add(host_metadata, object_metadata)?;
        let tracked = add(
            add(texture_bytes, staging_bytes)?,
            add(add(staging_bytes, metadata)?, host_packing_bytes)?,
        )?;
        let host_total = add(metadata, host_packing_bytes)?;
        if host_total > headroom.host_metadata_bytes.min(MAX_METADATA_BYTES)
            || tracked > headroom.resource_bytes.min(MAX_OWNED_BYTES)
        {
            return Err(GpuTextureError3d("actual metadata capacity exceeds budget"));
        }
        host_pixels.resize(
            usize::try_from(max_staging_bytes)
                .map_err(|_| GpuTextureError3d("host staging length"))?,
            0,
        );
        binding_indices.extend_from_slice(&binding_map[..textures.len()]);

        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let allocated = (|| -> Result3d<()> {
            for &first in &unique_first[..unique_count] {
                let image = textures[first].texture();
                let [width, height] = image.size();
                let row = (u64::from(width) * 16 + 255) & !255;
                let size = row * u64::from(height);
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("rve-native3d-opaque-texture"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba32Float,
                    usage: usages,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let staging = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("rve-native3d-texture-upload"),
                    size,
                    usage: wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                });
                let size_usize =
                    usize::try_from(size).map_err(|_| GpuTextureError3d("host staging length"))?;
                let packed = &mut host_pixels[..size_usize];
                packed.fill(0);
                // Pack actual linear source texels, never pre-rendered CPU output pixels.
                for y in 0..height as usize {
                    let row_start = y * row as usize;
                    for x in 0..width as usize {
                        let pixel = image.linear_rgba()[y * width as usize + x];
                        for (channel, value) in pixel.into_iter().enumerate() {
                            let offset = row_start + x * 16 + channel * 4;
                            packed[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                        }
                    }
                }
                staging
                    .slice(..)
                    .get_mapped_range_mut()
                    .map_err(|_| GpuTextureError3d("mapping staging buffer"))?
                    .copy_from_slice(packed);
                staging.unmap();
                uploads.push(TextureUpload3d {
                    texture,
                    view,
                    staging,
                    size: [width, height],
                    row_bytes: row as u32,
                });
            }
            Ok(())
        })();
        // Always close both scopes, including allocation/map errors.
        let validation_error = pollster::block_on(validation.pop());
        let oom_error = pollster::block_on(oom.pop());
        allocated?;
        if validation_error.is_some() || oom_error.is_some() {
            return Err(GpuTextureError3d("GPU texture allocation failed"));
        }

        // Encoder mutation happens only after every resource and identity is admitted.
        for upload in &uploads {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &upload.staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(upload.row_bytes),
                        rows_per_image: Some(upload.size[1]),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &upload.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: upload.size[0],
                    height: upload.size[1],
                    depth_or_array_layers: 1,
                },
            );
        }
        let mut digest = blake3::Hasher::new();
        digest.update(b"rve-native3d-gpu-opaque-textures-v1");
        digest.update(prepared.digest().as_bytes());
        for texture in textures {
            digest.update(&(texture.asset_id().len() as u64).to_le_bytes());
            digest.update(texture.asset_id().as_bytes());
            digest.update(texture.source_hash().as_bytes());
        }
        Ok(Self {
            uploads,
            binding_indices,
            receipt: GpuTextureReceipt3d {
                texture_bytes,
                staging_bytes,
                upload_allowance_bytes: staging_bytes,
                host_packing_bytes,
                host_metadata_bytes: host_total,
                tracked_total_bytes: tracked,
                work,
                preflight_work,
            },
            digest: digest.finalize(),
        })
    }
}
