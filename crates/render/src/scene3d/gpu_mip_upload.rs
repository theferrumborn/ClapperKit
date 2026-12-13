//! Experimental bounded upload of one validated opaque linear mip chain.
// The caller separately charges and retains the borrowed base and CPU mip chain.
// This module does not connect mip filtering to any published scene version.

use super::mipmap::MipChain3d;
use std::{fmt, mem::size_of};

const MAX_LEVELS: usize = 13; // A 4096-pixel axis has 13 floor-halved levels.
const MAX_RESOURCE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_HOST_BYTES: u64 = 128 * 1024 * 1024;
const MAX_WORK: u64 = 1_000_000_000;
// This models driver texture/view/buffer metadata; physical allocations are opaque.
const OBJECT_ALLOWANCE: u64 = 8192;

#[derive(Debug, Clone, Copy)]
pub(super) struct GpuMipHeadroom3d {
    pub resource_bytes: u64,
    pub host_metadata_bytes: u64,
    pub work: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GpuMipReceipt3d {
    pub texture_bytes: u64,
    pub staging_bytes: u64,
    pub upload_allowance_bytes: u64,
    pub host_packing_bytes: u64,
    pub host_metadata_bytes: u64,
    pub tracked_total_bytes: u64,
    pub work: u64,
    // A caller that separately preflights then encodes must charge this twice.
    pub preflight_work: u64,
}

#[derive(Debug)]
pub(super) struct GpuMipError3d(&'static str);
impl fmt::Display for GpuMipError3d {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "native GPU mip upload: {}", self.0)
    }
}
impl std::error::Error for GpuMipError3d {}
type Result3d<T> = Result<T, GpuMipError3d>;

fn add(a: u64, b: u64) -> Result3d<u64> {
    a.checked_add(b)
        .ok_or(GpuMipError3d("size or work overflow"))
}
fn mul(a: u64, b: u64) -> Result3d<u64> {
    a.checked_mul(b)
        .ok_or(GpuMipError3d("size or work overflow"))
}

#[derive(Clone, Copy, Default)]
struct LevelPlan3d {
    size: [u32; 2],
    offset: u64,
    row_bytes: u32,
}

// Fixed-size plans avoid an uncharged host allocation during preflight.
pub(super) struct GpuMipPreflight3d {
    levels: [LevelPlan3d; MAX_LEVELS],
    level_count: usize,
    pub receipt: GpuMipReceipt3d,
}

// Keep all copy sources, texture and view live until GPU execution finishes.
#[must_use = "retain the upload through GPU submission completion"]
pub(super) struct GpuMipUpload3d {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    _staging: wgpu::Buffer,
    receipt: GpuMipReceipt3d,
}

fn modeled_metadata() -> Result3d<u64> {
    // Reserve fixed host bookkeeping and a conservative bounded stack allowance;
    // allocator/driver overhead remains opaque, not a physical-memory guarantee.
    add(
        add(size_of::<GpuMipUpload3d>() as u64, OBJECT_ALLOWANCE)?,
        add(
            mul(size_of::<GpuMipPreflight3d>() as u64, 2)?,
            (size_of::<Vec<u8>>() + 4096) as u64,
        )?,
    )
}

impl GpuMipUpload3d {
    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
    pub(super) fn receipt(&self) -> GpuMipReceipt3d {
        self.receipt
    }

    /// Check level geometry, device limits and nominal work/storage without allocation.
    /// Device and adapter must refer to the same actual GPU. The texture-memory
    /// allowance is a conservative model, not a physical-allocation measurement.
    pub(super) fn preflight(
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        chain: &MipChain3d<'_>,
        headroom: GpuMipHeadroom3d,
    ) -> Result3d<GpuMipPreflight3d> {
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        if !adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba32Float)
            .allowed_usages
            .contains(usage)
        {
            return Err(GpuMipError3d("RGBA32Float upload or sampling unavailable"));
        }
        let count = chain.level_count();
        if count == 0 || count > MAX_LEVELS {
            return Err(GpuMipError3d("level count"));
        }
        let limits = device.limits();
        let mut levels = [LevelPlan3d::default(); MAX_LEVELS];
        let mut expected = chain.level(0).ok_or(GpuMipError3d("missing base"))?.0;
        let mut texture_bytes = 0u64;
        let mut staging_bytes = 0u64;
        let mut pixel_bytes = 0u64;
        for (index, plan) in levels.iter_mut().enumerate().take(count) {
            let (size, pixels) = chain
                .level(index)
                .ok_or(GpuMipError3d("missing mip level"))?;
            if size != expected
                || size[0] == 0
                || size[1] == 0
                || size[0].max(size[1]) > limits.max_texture_dimension_2d
            {
                return Err(GpuMipError3d("mip dimensions"));
            }
            let n = mul(u64::from(size[0]), u64::from(size[1]))?;
            if u64::try_from(pixels.len()).ok() != Some(n) {
                return Err(GpuMipError3d("mip texel count"));
            }
            let row = add(mul(u64::from(size[0]), 16)?, 255)? & !255;
            let level_bytes = mul(row, u64::from(size[1]))?;
            let padded_height = add(u64::from(size[1]), 63)? & !63;
            texture_bytes = add(texture_bytes, mul(row, padded_height)?)?;
            pixel_bytes = add(pixel_bytes, mul(n, 16)?)?;
            *plan = LevelPlan3d {
                size,
                offset: staging_bytes,
                row_bytes: u32::try_from(row).map_err(|_| GpuMipError3d("row limit"))?,
            };
            staging_bytes = add(staging_bytes, level_bytes)?;
            expected = [(size[0] / 2).max(1), (size[1] / 2).max(1)];
        }
        if levels[count - 1].size != [1, 1] || staging_bytes > limits.max_buffer_size {
            return Err(GpuMipError3d("incomplete chain or staging limit"));
        }
        // Account for host initialization/packing, mapped copy and GPU upload.
        let preflight_work = add(128, mul(count as u64, 256)?)?;
        let work = add(preflight_work, add(pixel_bytes, mul(staging_bytes, 4)?)?)?;
        let metadata = modeled_metadata()?;
        let host = add(metadata, staging_bytes)?;
        // Charge GPU texture + staging + backend upload allowance + host packing.
        let tracked = add(add(texture_bytes, mul(staging_bytes, 2)?)?, host)?;
        if work > headroom.work.min(MAX_WORK)
            || host > headroom.host_metadata_bytes.min(MAX_HOST_BYTES)
            || tracked > headroom.resource_bytes.min(MAX_RESOURCE_BYTES)
        {
            return Err(GpuMipError3d("resource or work budget"));
        }
        Ok(GpuMipPreflight3d {
            levels,
            level_count: count,
            receipt: GpuMipReceipt3d {
                texture_bytes,
                staging_bytes,
                upload_allowance_bytes: staging_bytes,
                host_packing_bytes: staging_bytes,
                host_metadata_bytes: host,
                tracked_total_bytes: tracked,
                work,
                preflight_work,
            },
        })
    }

    /// Encode uploads without submitting; no GPU command is recorded on admission failure.
    pub(super) fn encode(
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        encoder: &mut wgpu::CommandEncoder,
        chain: &MipChain3d<'_>,
        headroom: GpuMipHeadroom3d,
    ) -> Result3d<Self> {
        let plan = Self::preflight(device, adapter, chain, headroom)?;
        let nominal = plan.receipt;
        let size =
            usize::try_from(nominal.staging_bytes).map_err(|_| GpuMipError3d("host size"))?;
        let mut packed = Vec::<u8>::new();
        packed
            .try_reserve_exact(size)
            .map_err(|_| GpuMipError3d("host allocation"))?;
        let capacity = u64::try_from(packed.capacity()).map_err(|_| GpuMipError3d("host size"))?;
        let metadata = modeled_metadata()?;
        let host = add(metadata, capacity)?;
        let tracked = add(
            add(nominal.texture_bytes, mul(nominal.staging_bytes, 2)?)?,
            host,
        )?;
        if host > headroom.host_metadata_bytes.min(MAX_HOST_BYTES)
            || tracked > headroom.resource_bytes.min(MAX_RESOURCE_BYTES)
        {
            return Err(GpuMipError3d("actual host capacity exceeds budget"));
        }
        packed.resize(size, 0);
        for (index, level) in plan.levels[..plan.level_count].iter().enumerate() {
            let (_, pixels) = chain
                .level(index)
                .ok_or(GpuMipError3d("missing mip level"))?;
            let width = level.size[0] as usize;
            let row = level.row_bytes as usize;
            let offset = usize::try_from(level.offset).map_err(|_| GpuMipError3d("host offset"))?;
            for y in 0..level.size[1] as usize {
                for x in 0..width {
                    let pixel = pixels[y * width + x];
                    let start = offset + y * row + x * 16;
                    for (channel, value) in pixel.into_iter().enumerate() {
                        packed[start + channel * 4..start + channel * 4 + 4]
                            .copy_from_slice(&value.to_le_bytes());
                    }
                }
            }
        }
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let allocated = (|| -> Result3d<_> {
            let base = plan.levels[0].size;
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("rve-native3d-experimental-mips"),
                size: wgpu::Extent3d {
                    width: base[0],
                    height: base[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: plan.level_count as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rve-native3d-experimental-mip-staging"),
                size: nominal.staging_bytes,
                usage: wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            });
            staging
                .slice(..)
                .get_mapped_range_mut()
                .map_err(|_| GpuMipError3d("mapping staging buffer"))?
                .copy_from_slice(&packed);
            staging.unmap();
            Ok((texture, view, staging))
        })();
        // Balance scopes even when mapping fails, before mutating the command encoder.
        let validation_error = pollster::block_on(validation.pop());
        let oom_error = pollster::block_on(oom.pop());
        let (texture, view, staging) = allocated?;
        if validation_error.is_some() || oom_error.is_some() {
            return Err(GpuMipError3d("GPU allocation failed"));
        }
        for (index, level) in plan.levels[..plan.level_count].iter().enumerate() {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: level.offset,
                        bytes_per_row: Some(level.row_bytes),
                        rows_per_image: Some(level.size[1]),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: index as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: level.size[0],
                    height: level.size[1],
                    depth_or_array_layers: 1,
                },
            );
        }
        Ok(Self {
            _texture: texture,
            view,
            _staging: staging,
            receipt: GpuMipReceipt3d {
                host_packing_bytes: capacity,
                host_metadata_bytes: host,
                tracked_total_bytes: tracked,
                ..nominal
            },
        })
    }
}

#[cfg(test)]
#[path = "gpu_mip_upload_tests.rs"]
mod tests;
