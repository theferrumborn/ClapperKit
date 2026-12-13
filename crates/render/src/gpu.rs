//! Real Metal coverage, inverse-sampled linear assets and ordered GPU effects.
mod backdrop;
mod coverage_batch;
mod damage;
mod held_exposure;
#[cfg(target_os = "macos")]
pub(crate) mod nv12;
mod planar;
mod readback;
use crate::prepared::DeliveryMode;
mod text_rows;
mod transition;
mod visibility;

use crate::graph::RenderGraph;
#[cfg(test)]
use crate::paint::AssetKey;
use crate::paint::{AssetUploadKey, LinearImage, gaussian_kernel, inverse};
use crate::pixel::{PreparedImageRegion, PreparedPalette, PreparedRaster};
use crate::{
    Affine, Content, Frame, RenderError, Renderer, Scene, frame_pixel_count, premultiply_srgb,
};
use rve_scene::{
    Effect, EvaluatedVisual, FrameSample, Gradient, Layer, OutlinePlacement, PaletteAlpha,
    RasterFilter, SampleEdge, Transform, VisualView,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::num::{NonZeroU64, NonZeroUsize};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use vello::kurbo::{Affine as VectorAffine, BezPath};
use vello::peniko::{Blob, Fill, ImageAlphaType, ImageData, ImageFormat};

const MAX_OWNED_GPU_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ASSET_GPU_BYTES: u64 = 256 * 1024 * 1024;
// Multi-slot LRU cache for immutable static SVG/PNG layers avoids per-frame GPU stalls & re-uploads.
const MAX_STATIC_ASSET_CACHE_SLOTS: usize = 12;
const MAX_STATIC_ASSET_CACHE_BYTES: u64 = 384 * 1024 * 1024;
const FX_BASE: usize = 128 + 16 * 32 + 193 * 16;
// New fields are appended so every legacy uniform byte retains its original meaning.
const PIXEL_BASE: usize = FX_BASE + 64 + 32 * 16;
// Keep legacy offsets stable; image-region sampling appends aligned vectors.
const IMAGE_REGION_BASE: usize = PIXEL_BASE + 80;
const ASSET_WINDOW_BASE: usize = IMAGE_REGION_BASE + 48;
const PARAMETER_BYTES: usize = ASSET_WINDOW_BASE + 16;
const UNIFORM_RING_STRIDE: u64 = (PARAMETER_BYTES as u64).div_ceil(256) * 256;
const UNIFORM_RING_SLOTS: u32 = 32;
const UNIFORM_RING_BYTES: u64 = UNIFORM_RING_STRIDE * UNIFORM_RING_SLOTS as u64;
const PALETTE_BUFFER_BYTES: u64 = 256 * 32;
const MAX_PENDING_SMALL_UPLOAD_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BRUSH_CACHE_SLOTS: usize = 12;
const MAX_BRUSH_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TRACKED_GLYPH_IMAGES: usize = 16_384;
// Reserve a conservative half MiB for bounded hash buckets/control bytes beside renderer caches.
const MAX_GLYPH_RESIDENCY_BYTES: u64 =
    MAX_TRACKED_GLYPH_IMAGES as u64 * 32 + std::mem::size_of::<HashSet<u64>>() as u64;

mod parameters;
use parameters::Parameters;

fn charge_native3d_gpu_work(
    total: &mut u64,
    prepared: u64,
    gpu: u64,
    limit: u64,
) -> Result<(), RenderError> {
    // Preparation already charged its own model; GPU's larger raster estimate
    // contributes only the excess and shares the same frame-wide budget.
    *total = total
        .checked_add(gpu.saturating_sub(prepared))
        .filter(|total| *total <= limit)
        .ok_or(RenderError::ResourceLimit(
            "combined native 3D GPU exposure work (1000000000)",
        ))?;
    Ok(())
}

#[cfg(test)]
mod canonical_tests;

pub(super) struct GpuRenderer {
    pub adapter_info: String,
    // Keep the originating adapter for truthful format checks on multi-adapter systems.
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    vector: vello::Renderer,
    vector_scene: vello::Scene,
    coverage_uses_images: bool,
    resident_glyph_images: HashSet<u64>,
    layout: wgpu::BindGroupLayout,
    encode_layout: wgpu::BindGroupLayout,
    strict_layout: wgpu::BindGroupLayout,
    encode_pipeline: wgpu::ComputePipeline,
    strict_pipeline: wgpu::ComputePipeline,
    transition_pipeline: Option<wgpu::ComputePipeline>,
    brush_layout: wgpu::BindGroupLayout,
    brush_pipeline: wgpu::ComputePipeline,
    glyph_field_layout: wgpu::BindGroupLayout,
    glyph_field_pipeline: wgpu::ComputePipeline,
    native3d: Option<crate::scene3d::gpu::GpuNative3d>,
    strict_output_supported: bool,
    pipelines: HashMap<&'static str, wgpu::ComputePipeline>,
    kernels: HashMap<blake3::Hash, crate::kernels_gpu::GpuKernel>,
    resources: Option<Resources>,
    temporal: Option<TemporalResources>,
    asset: Option<wgpu::Buffer>,
    asset_capacity: u64,
    clip_blocks: Vec<blake3::Hash>,
    asset_key: Option<AssetUploadKey>,
    static_assets: Vec<CachedStaticAsset>,
    static_asset_bytes: u64,
    static_asset_clock: u64,
    active_static_asset: Option<usize>,
    indices: Option<wgpu::Buffer>,
    index_capacity: u64,
    index_key: Option<String>,
    brush_cache: Vec<CachedBrushBuffer>,
    brush_cache_bytes: u64,
    brush_cache_clock: u64,
    active_brush: Option<usize>,
    brush_host: Vec<u8>,
    glyph_field: Option<wgpu::Buffer>,
    glyph_field_capacity: u64,
    glyph_field_host: Vec<u8>,
    glyph_field_key: Option<blake3::Hash>,
    palette: wgpu::Buffer,
    pending_encoder: RefCell<Option<wgpu::CommandEncoder>>,
    uniform_slot: Cell<u32>,
    in_flight_3d: RefCell<Vec<InFlightViewport3d>>,
    pending_small_upload_bytes: Cell<u64>,
    resource_generation: u64,
    live_target_bytes: u64,
    held_children: Vec<held_exposure::Snapshot>,
    pool_flat_children: bool,
    #[cfg(test)]
    disable_visibility_pairs: bool,
    #[cfg(test)]
    separate_mask_effects: bool,
    spare_child: Option<Resources>,
    backend_reserved_bytes: u64,
    maps: [Option<readback::Pending>; 2],
    extra_staging: Option<wgpu::Buffer>,
    planar: Option<planar::Converter>,
    #[cfg(target_os = "macos")]
    video: Option<nv12::Converter>,
    readback_count: u64,
    profile: GpuProfile,
    temporal_sample_count: u64,
    peak_owned_bytes: u64,
    sample_index: usize,
    #[cfg(test)]
    child_target_allocations: u64,
}

struct CachedStaticAsset {
    key: AssetUploadKey,
    dimensions: (u32, u32),
    window: [u32; 4],
    svg_surface_bytes: usize,
    buffer: wgpu::Buffer,
    bytes: u64,
    last_used: u64,
}

impl CachedStaticAsset {
    fn full_bytes(&self) -> u64 {
        u64::from(self.dimensions.0) * u64::from(self.dimensions.1) * 16
    }
}

// Keep all nonzero premultiplied channels, including a single antialiasing texel.
// Sampling remains in full image coordinates. Only the final storage address changes.
fn static_window(image: &LinearImage) -> [u32; 4] {
    let width = image.width as usize;
    let mut left = width;
    let mut right = 0;
    let mut top = image.height as usize;
    let mut bottom = 0;
    for (y, row) in image.pixels.chunks_exact(width).enumerate() {
        let Some(first) = row.iter().position(|pixel| *pixel != [0.0; 4]) else {
            continue;
        };
        top = top.min(y);
        bottom = y + 1;
        left = left.min(first);
        if right < width {
            let last = row
                .iter()
                .rposition(|pixel| *pixel != [0.0; 4])
                .unwrap_or(first);
            right = right.max(last + 1);
        }
    }
    if bottom == 0 {
        // WebGPU requires a nonempty storage binding even for a completely clear layer.
        return [0, 0, 1, 1];
    }
    [
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom - top) as u32,
    ]
}

#[derive(Default)]
struct GpuProfile {
    static_asset_hits: u64,
    static_asset_misses: u64,
    static_asset_evictions: u64,
    host_raster_reuses: u64,
    coverage_passes_saved: u64,
    coverage_color_passes_saved: u64,
    backdrop_hits: u64,
    retained_pixels: u64,
    reused_output_pixels: u64,
    unchanged_frames: u64,
    skipped_layers: u64,
    culled_layers: u64,
    text_row_hits: u64,
    direct_text_pixels: u64,
    held_sample_reuses: u64,
    held_child_reuses: u64,
    child_pool_hits: u64,
    text_pixels_skipped: u64,
    fused_child_pixels: u64,
    clipped_child_pixels: u64,
    visibility_pairs: u64,
    fused_mask_passes: u64,
    direct_blur_passes: u64,
    gaussian_pixels_skipped: u64,
    direct_glow_passes: u64,
    text_row_stores: u64,
    backdrop_stores: u64,
    backdrop_layers_reused: u64,
    coverage_fused_pixels: u64,
    coverage_staged_pixels: u64,
    coverage_skipped_pixels: u64,
    linear_upload_bytes: u64,
    transparent_bytes_saved: u64,
    native_nv12_frames: u64,
    deferred_nv12_frames: u64,
    direct_nv12_frames: u64,
    planar_frames: u64,
    reused_planar_pixels: u64,
    planar_readback_bytes: u64,
    async_maps: u64,
    pipelined_submissions: u64,
    readback_wait_ns: Arc<std::sync::atomic::AtomicU64>,
    readback_copy_ns: Arc<std::sync::atomic::AtomicU64>,
    submission_wait_ns: Cell<u64>,
    submission_waits: Cell<u64>,
    gpu_frame_host_ns: Cell<u64>,
}

fn record_elapsed(counter: &Cell<u64>, start: Instant) {
    let elapsed = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
    counter.set(counter.get().saturating_add(elapsed));
}

struct CachedBrushBuffer {
    key: blake3::Hash,
    buffer: wgpu::Buffer,
    bytes: u64,
    last_used: u64,
}

#[allow(dead_code)]
enum InFlightViewport3d {
    Plain(crate::scene3d::gpu::GpuViewport3d),
    #[cfg(not(all(
        feature = "experimental-native3d-mip-gpu",
        not(feature = "gpu-canonical-raster")
    )))]
    Textured(Box<crate::scene3d::gpu::GpuTexturedViewport3d>),
}

// One exposure plane survives the root samples; nested owners never allocate one.
struct TemporalResources {
    width: u32,
    height: u32,
    buffer: wgpu::Buffer,
    bytes: u64,
}

// Each route assigns three distinct storage buffers to the paint bindings.
enum PaintRoute {
    Layer,
    Direct,
    SavedText,
}

struct Resources {
    width: u32,
    height: u32,
    padded_row: u32,
    owned_bytes: u64,
    strict_output: bool,
    // Compact pools bind distinct one-pixel scratch buffers which must never be indexed by a pass.
    compact: bool,
    coverage: wgpu::TextureView,
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    accumulator: wgpu::Buffer,
    backdrop_key: Option<blake3::Hash>,
    history: Option<damage::History>,
    // The encoded root texture survives alongside its linear accumulator.
    resolve_region: Option<damage::Regions>,
    #[cfg(target_os = "macos")]
    last_native: bool,
    resolved_dither: bool,
    text_rows: Option<Vec<text_rows::Strip>>,
    layer: wgpu::Buffer,
    scratch_a: wgpu::Buffer,
    scratch_b: wgpu::Buffer,
    // Retain the full admission bound, allocate only the requested host payload.
    readback_capacity: u64,
    staging: Option<wgpu::Buffer>,
    uniform: wgpu::Buffer,
    uniform_ring: wgpu::Buffer,
}

struct ResourceLayout {
    padded_row: u32,
    readback: u64,
    storage: u64,
    scratch: u64,
    owned: u64,
}

struct AssetFootprint {
    linear: u64,
    static_cache: u64,
    indexed: u64,
    brush: u64,
    brush_host: u64,
    glyph_field: u64,
    glyph_field_host: u64,
}

impl AssetFootprint {
    fn slots_and_staging(&self) -> u64 {
        // Large uploads drain prior submissions; only one native staging copy survives.
        // Static cache buffers upload via mapped_at_creation with zero extra staging copy.
        self.linear
            .saturating_add(self.static_cache)
            .saturating_add(self.indexed)
            .saturating_add(self.brush)
            .saturating_add(self.brush_host)
            .saturating_add(self.glyph_field)
            .saturating_add(self.glyph_field_host)
            .saturating_add(
                self.linear
                    .max(self.indexed)
                    .max(self.brush)
                    .max(self.glyph_field),
            )
            .saturating_add(PALETTE_BUFFER_BYTES)
            .saturating_add(MAX_PENDING_SMALL_UPLOAD_BYTES)
    }
}

// Dedicated brush and glyph pipelines materialize coverage in scratch A.
#[derive(Clone, Copy, PartialEq)]
enum LeafPass {
    Source,
    Mask,
    MaskOver,
    MaskLayer,
}

struct Evaluated<'a> {
    layer: &'a Layer,
    transform: Transform,
    affine: Affine,
    mask: Option<(Transform, Affine)>,
    liquid: Option<&'a crate::fx::PreparedLiquid>,
    mask_liquid: Option<&'a crate::fx::PreparedLiquid>,
}

impl Evaluated<'_> {
    fn source(&self, mask: bool) -> Result<(&Content, Transform, Affine), RenderError> {
        if mask {
            let source = self
                .layer
                .mask
                .as_ref()
                .ok_or_else(|| RenderError::Graph("missing inline mask".to_owned()))?;
            let (transform, affine) = self
                .mask
                .ok_or_else(|| RenderError::Graph("missing evaluated mask".to_owned()))?;
            Ok((&source.content, transform, affine))
        } else {
            Ok((&self.layer.content, self.transform, self.affine))
        }
    }
}

// Both renderers must fingerprint the adapter that actually opened the device.
pub(crate) fn adapter_identity(info: &wgpu::AdapterInfo) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        // Metal driver fields can be empty. Include the OS build in persistent keys.
        let version = objc2_foundation::NSProcessInfo::processInfo()
            .operatingSystemVersionString()
            .to_string();
        if version.trim().is_empty() {
            return Err("macOS version/build identity unavailable".to_owned());
        }
        Ok(format!("{info:?}; macOS={version}"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(format!("{info:?}; os={}", std::env::consts::OS))
    }
}

impl GpuRenderer {
    #[cfg(test)]
    pub(super) fn resource_generation(&self) -> u64 {
        self.resource_generation
    }

    pub(super) fn readback_count(&self) -> u64 {
        self.readback_count
    }

    pub(super) fn profile_counters(&self) -> std::collections::BTreeMap<&'static str, u64> {
        let p = &self.profile;
        let (hits, uploads) = self
            .native3d
            .as_ref()
            .map(|gpu| gpu.environment_counters())
            .unwrap_or_default();
        [
            ("static_asset_hits", p.static_asset_hits),
            ("static_asset_misses", p.static_asset_misses),
            ("static_asset_evictions", p.static_asset_evictions),
            ("host_raster_reuses", p.host_raster_reuses),
            ("coverage_passes_saved", p.coverage_passes_saved),
            ("coverage_color_passes_saved", p.coverage_color_passes_saved),
            ("backdrop_hits", p.backdrop_hits),
            ("retained_pixels", p.retained_pixels),
            ("reused_output_pixels", p.reused_output_pixels),
            ("unchanged_frames", p.unchanged_frames),
            ("skipped_layers", p.skipped_layers),
            ("culled_layers", p.culled_layers),
            ("text_row_hits", p.text_row_hits),
            ("direct_text_pixels", p.direct_text_pixels),
            ("held_sample_reuses", p.held_sample_reuses),
            ("held_child_reuses", p.held_child_reuses),
            ("child_pool_hits", p.child_pool_hits),
            ("text_pixels_skipped", p.text_pixels_skipped),
            ("fused_child_pixels", p.fused_child_pixels),
            ("clipped_child_pixels", p.clipped_child_pixels),
            ("visibility_pairs", p.visibility_pairs),
            ("fused_mask_passes", p.fused_mask_passes),
            ("direct_blur_passes", p.direct_blur_passes),
            ("gaussian_pixels_skipped", p.gaussian_pixels_skipped),
            ("direct_glow_passes", p.direct_glow_passes),
            ("text_row_stores", p.text_row_stores),
            ("backdrop_stores", p.backdrop_stores),
            ("backdrop_layers_reused", p.backdrop_layers_reused),
            ("coverage_fused_pixels", p.coverage_fused_pixels),
            ("coverage_staged_pixels", p.coverage_staged_pixels),
            ("coverage_skipped_pixels", p.coverage_skipped_pixels),
            ("linear_upload_bytes", p.linear_upload_bytes),
            ("transparent_bytes_saved", p.transparent_bytes_saved),
            ("static_resident_bytes", self.static_asset_bytes),
            ("async_maps", p.async_maps),
            ("native_nv12_frames", p.native_nv12_frames),
            ("deferred_nv12_frames", p.deferred_nv12_frames),
            ("direct_nv12_frames", p.direct_nv12_frames),
            ("planar_frames", p.planar_frames),
            ("reused_planar_pixels", p.reused_planar_pixels),
            ("planar_readback_bytes", p.planar_readback_bytes),
            (
                "readback_pool_bytes",
                self.resources
                    .as_ref()
                    .and_then(|r| r.staging.as_ref())
                    .map_or(0, wgpu::Buffer::size)
                    + self.extra_staging.as_ref().map_or(0, wgpu::Buffer::size),
            ),
            ("pipelined_submissions", p.pipelined_submissions),
            (
                "readback_wait_ns",
                p.readback_wait_ns
                    .load(std::sync::atomic::Ordering::Relaxed),
            ),
            (
                "readback_copy_ns",
                p.readback_copy_ns
                    .load(std::sync::atomic::Ordering::Relaxed),
            ),
            ("submission_wait_ns", p.submission_wait_ns.get()),
            ("submission_waits", p.submission_waits.get()),
            ("gpu_frame_host_ns", p.gpu_frame_host_ns.get()),
            ("environment_buffer_hits", hits),
            ("environment_buffer_uploads", uploads),
        ]
        .into_iter()
        .collect()
    }

    #[cfg(test)]
    pub(super) fn temporal_sample_count(&self) -> u64 {
        self.last_sample_count()
    }

    pub(super) fn last_sample_count(&self) -> u64 {
        self.temporal_sample_count
    }

    #[cfg(test)]
    pub(super) fn temporal_buffer_bytes(&self) -> u64 {
        self.temporal_bytes()
    }

    pub(super) fn temporal_bytes(&self) -> u64 {
        self.temporal.as_ref().map_or(0, |plane| plane.bytes)
    }

    pub(super) fn peak_owned_bytes(&self) -> u64 {
        // Conservative admitted owned pools/cache allowance; opaque driver memory is not observed.
        self.peak_owned_bytes
    }

    pub(super) fn preflight_native3d(
        &mut self,
        prepared: &crate::PreparedFrame<'_>,
        inputs: &crate::RendererInputs,
    ) -> Result<(u64, bool, bool), RenderError> {
        self.preflight_native3d_limit_with_inputs(prepared, Some(inputs), 1_000_000_000)
    }

    #[cfg(test)]
    fn preflight_native3d_limit(
        &mut self,
        prepared: &crate::PreparedFrame<'_>,
        work_limit: u64,
    ) -> Result<(u64, bool, bool), RenderError> {
        self.preflight_native3d_limit_with_inputs(prepared, None, work_limit)
    }

    fn preflight_native3d_limit_with_inputs(
        &mut self,
        prepared: &crate::PreparedFrame<'_>,
        inputs: Option<&crate::RendererInputs>,
        work_limit: u64,
    ) -> Result<(u64, bool, bool), RenderError> {
        #[cfg(all(
            feature = "experimental-native3d-mip-gpu",
            not(feature = "gpu-canonical-raster")
        ))]
        let has_filtered = prepared.native3d_filtered_gpu_plans().next().is_some();
        #[cfg(not(all(
            feature = "experimental-native3d-mip-gpu",
            not(feature = "gpu-canonical-raster")
        )))]
        let has_filtered = false;
        if prepared.native3d_plans().next().is_none()
            && prepared.native3d_texture_plans().next().is_none()
            && !has_filtered
        {
            return Ok((0, false, false));
        }
        if self.native3d.is_none() {
            self.native3d = Some(
                crate::scene3d::gpu::GpuNative3d::new(&self.device, &self.adapter)
                    .map_err(|cause| RenderError::Gpu(cause.to_string()))?,
            );
        }
        let native = self
            .native3d
            .as_ref()
            .ok_or_else(|| RenderError::Gpu("missing native 3D pipelines".into()))?;
        let metadata_bytes =
            (128 * 1024 * 1024_u64).saturating_sub(prepared.metadata_bytes() as u64);
        let mut peak = 0;
        let mut work = prepared.native3d_shared_work()?;
        #[cfg(feature = "gpu-canonical-bands")]
        let mut band_work = Some(0u64);
        #[cfg(feature = "gpu-canonical-bands")]
        let mut cull_work = Some(0u64);
        for plan in prepared.native3d_plans() {
            let (receipt, gpu_work) = native
                .preflight_prepared_with_work(
                    plan,
                    crate::scene3d::gpu::GpuHeadroom3d {
                        owned_bytes: MAX_OWNED_GPU_BYTES,
                        metadata_bytes,
                    },
                )
                .map_err(|cause| RenderError::Gpu(cause.to_string()))?;
            // Each prepared layer/mask and exposure sample has its own plan entry.
            charge_native3d_gpu_work(&mut work, plan.stats().model_work, gpu_work, work_limit)?;
            #[cfg(feature = "gpu-canonical-bands")]
            {
                // All plans use one order-independent decision. Any arithmetic
                // failure or local limit falls back to the original carriers.
                let extra = native.band_extra_for_prepared(plan).filter(|extra| {
                    gpu_work
                        .checked_add(*extra)
                        .is_some_and(|v| v <= 1_000_000_000)
                });
                band_work = band_work.and_then(|sum| sum.checked_add(extra?));
                let cull = native
                    .empty_carrier_extra_for_prepared(plan)
                    .filter(|extra| {
                        gpu_work
                            .checked_add(*extra)
                            .is_some_and(|v| v <= 1_000_000_000)
                    });
                cull_work = cull_work.and_then(|sum| sum.checked_add(cull?));
            }
            peak = peak.max(receipt.peak_bound_bytes);
        }
        for (owner, bindings, scope) in prepared.native3d_texture_plans() {
            let inputs = inputs
                .ok_or_else(|| RenderError::Graph("missing texture input snapshot".into()))?;
            let receipt = native
                .preflight_textured(
                    &self.device,
                    &self.adapter,
                    crate::scene3d::gpu_texture_resources::GpuTextureSources3d {
                        prepared: owner.geometry(),
                        bindings,
                        textures: owner.textures(),
                        inputs: scope
                            .map_or(inputs as &dyn crate::inputs::NativeTextureInputs, |scope| {
                                scope
                            }),
                    },
                    crate::scene3d::gpu::GpuHeadroom3d {
                        owned_bytes: MAX_OWNED_GPU_BYTES,
                        metadata_bytes,
                    },
                    work_limit,
                )
                .map_err(|cause| RenderError::Gpu(cause.to_string()))?;
            // Preparation already charged geometry and texture loading; add the
            // GPU work above the geometry part only, once per visit.
            charge_native3d_gpu_work(
                &mut work,
                owner.geometry().scene().stats().model_work,
                receipt.model_work,
                work_limit,
            )?;
            if receipt.metadata_bytes > metadata_bytes {
                return Err(RenderError::ResourceLimit("native textured GPU metadata"));
            }
            peak = peak.max(receipt.peak_bound_bytes);
        }
        #[cfg(all(
            feature = "experimental-native3d-mip-gpu",
            not(feature = "gpu-canonical-raster")
        ))]
        for (owner, bindings, scope) in prepared.native3d_filtered_gpu_plans() {
            let inputs = inputs
                .ok_or_else(|| RenderError::Graph("missing filtered texture input".into()))?;
            // Owner storage is already in prepared metadata; add it back exactly once.
            let room = metadata_bytes.checked_add(owner.retained_bytes()).ok_or(
                RenderError::ResourceLimit("filtered GPU metadata arithmetic"),
            )?;
            let admission = owner.preflight_gpu_filtered(
                crate::scene3d::prepared_texture::GpuOwnerRequest3d {
                    device: &self.device,
                    adapter: &self.adapter,
                    native,
                    bindings,
                    inputs: scope
                        .map_or(inputs as &dyn crate::inputs::NativeTextureInputs, |scope| {
                            scope
                        }),
                    gpu_bytes: MAX_OWNED_GPU_BYTES,
                    metadata_bytes: room,
                    work: work_limit,
                },
            )?;
            // The owner is checked here and once more in the admit-and-encode call.
            let gpu_work = admission.work_with_extra_checks(1, work_limit)?;
            charge_native3d_gpu_work(&mut work, owner.model_work(), gpu_work, work_limit)?;
            peak = peak.max(admission.gpu_bytes);
        }
        #[cfg(feature = "gpu-canonical-bands")]
        let bands = band_work
            .and_then(|extra| work.checked_add(extra))
            .is_some_and(|v| v <= work_limit);
        #[cfg(not(feature = "gpu-canonical-bands"))]
        let bands = false;
        #[cfg(feature = "gpu-canonical-bands")]
        let empty_cull = !bands
            && cull_work
                .and_then(|extra| work.checked_add(extra))
                .is_some_and(|v| v <= work_limit);
        #[cfg(not(feature = "gpu-canonical-bands"))]
        let empty_cull = false;
        Ok((peak, bands, empty_cull))
    }

    #[cfg(test)]
    pub(super) fn child_target_allocations(&self) -> u64 {
        self.child_target_allocations
    }

    pub fn new() -> Result<Self, RenderError> {
        // Preserve software fallback when the caller explicitly requests raster GPU.
        Self::open_raster(true)
    }

    pub(super) fn open_raster(allow_software: bool) -> Result<Self, RenderError> {
        crate::native_gpu::open(allow_software, |adapter| {
            Self::from_adapter(adapter).map_err(|e| e.to_string())
        })
        .map_err(RenderError::Gpu)
    }

    fn from_adapter(adapter: wgpu::Adapter) -> Result<Self, RenderError> {
        let adapter_info = adapter_identity(&adapter.get_info()).map_err(RenderError::Gpu)?;
        let strict_output_supported = adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba8Uint)
            .allowed_usages
            .contains(
                wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            );
        if adapter.limits().max_storage_buffers_per_shader_stage < 7 {
            return Err(RenderError::Gpu(
                "pixel passes require seven storage-buffer bindings".into(),
            ));
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("rve-headless-gpu"),
            // R8 and RG8 writable encoder planes require adapter-specific storage support.
            #[cfg(target_os = "macos")]
            required_features: nv12::plane_features(&adapter),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(gpu_error)?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vector = vello::Renderer::new(
            &device,
            vello::RendererOptions {
                use_cpu: false,
                antialiasing_support: vello::AaSupport::area_only(),
                num_init_threads: NonZeroUsize::new(1),
                ..Default::default()
            },
        )
        .map_err(gpu_error)?;
        let buffer = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rve-linear-effects-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                buffer(1, false),
                buffer(2, false),
                buffer(3, false),
                buffer(4, false),
                buffer(5, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(PARAMETER_BYTES as u64),
                    },
                    count: None,
                },
                buffer(8, true),
                buffer(9, true),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rve-effects-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rve-trusted-linear-effects"),
            source: wgpu::ShaderSource::Wgsl(include_str!("composite.wgsl").into()),
        });
        let mut pipelines = HashMap::new();
        for entry in [
            "clear",
            "clear_layer",
            "paint",
            "paint_text_cluster",
            "paint_coverage_region",
            "paint_mask",
            "paint_mask_over",
            "paint_mask_layer",
            "stored_mask_over",
            "blur_to_layer",
            "glow_to_layer",
            "blur_horizontal",
            "horizontal_region",
            "vertical_region",
            "composite_region",
            "blur_vertical",
            "blur_commit",
            "glow",
            "copy_layer_a",
            "copy_layer_b",
            "snapshot_backdrop",
            "scratch_blur_horizontal",
            "scratch_blur_vertical",
            "drop_shadow",
            "bloom_extract",
            "bloom_composite",
            "grain",
            "displacement",
            "backdrop_composite",
            "apply_mask",
            "composite",
            "blend_save_text",
            "blend_saved_text",
            "paint_over",
            "paint_over_region",
            "visible_pages",
            "restore_region",
            "temporal_add",
            "pixel_grid",
            "palette_quantize",
            "alpha_outline",
            "owner_pixel_canvas",
        ] {
            pipelines.insert(
                entry,
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                }),
            );
        }
        let resolve_layout = |format| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rve-root-resolve-layout"),
                entries: &[
                    buffer(1, false),
                    wgpu::BindGroupLayoutEntry {
                        binding: 6,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 7,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    buffer(8, true),
                ],
            })
        };
        let encode_layout = resolve_layout(wgpu::TextureFormat::Rgba8Unorm);
        let strict_layout = resolve_layout(wgpu::TextureFormat::Rgba8Uint);
        let resolve_pipeline =
            |label, layout: &wgpu::BindGroupLayout, module: &wgpu::ShaderModule, entry| {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(layout)],
                    immediate_size: 0,
                });
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            };
        let encode_pipeline =
            resolve_pipeline("rve-color-encode", &encode_layout, &shader, "encode");
        // Brush metadata has its own small binding set; the general paint layout is already full.
        let brush_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rve-procedural-brush-layout"),
            entries: &[
                buffer(0, true),
                buffer(1, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let brush_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rve-trusted-procedural-brush"),
            source: wgpu::ShaderSource::Wgsl(include_str!("brush.wgsl").into()),
        });
        let brush_pipeline = resolve_pipeline(
            "rve-procedural-brush-paint",
            &brush_layout,
            &brush_shader,
            "brush_paint",
        );
        // Glyph fields upload immutable numeric samples, then shade animated coverage on the GPU.
        let glyph_field_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rve-glyph-field-layout"),
                entries: &[
                    buffer(0, true),
                    buffer(1, false),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let glyph_field_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rve-trusted-glyph-field"),
            source: wgpu::ShaderSource::Wgsl(include_str!("glyph_field.wgsl").into()),
        });
        let glyph_field_pipeline = resolve_pipeline(
            "rve-glyph-field-paint",
            &glyph_field_layout,
            &glyph_field_shader,
            "glyph_field_paint",
        );
        // Only trusted source substitutions change the typed transport. No scene supplies WGSL.
        let strict_source = include_str!("composite.wgsl")
            .replace(
                "texture_storage_2d<rgba8unorm,write>",
                "texture_storage_2d<rgba8uint,write>",
            )
            .replace(
                "textureStore(output,point,encoded);",
                "textureStore(output,point,vec4<u32>(round(encoded*255.0)));",
            )
            .replace(
                "textureStore(output,point,vec4<f32>(code)/255.0);",
                "textureStore(output,point,code);",
            );
        let strict_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rve-trusted-integer-resolve"),
            source: wgpu::ShaderSource::Wgsl(strict_source.into()),
        });
        let strict_pipeline = resolve_pipeline(
            "rve-pixel-canvas-resolve",
            &strict_layout,
            &strict_shader,
            "pixel_canvas_resolve",
        );
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(gpu_error(error));
        }
        let asset = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-empty-asset-slot"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-empty-index-slot"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let palette = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-reused-palette-table"),
            size: PALETTE_BUFFER_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            adapter_info,
            adapter,
            device,
            queue,
            vector,
            vector_scene: vello::Scene::new(),
            coverage_uses_images: false,
            resident_glyph_images: HashSet::new(),
            layout,
            encode_layout,
            strict_layout,
            encode_pipeline,
            strict_pipeline,
            transition_pipeline: None,
            brush_layout,
            brush_pipeline,
            glyph_field_layout,
            glyph_field_pipeline,
            native3d: None,
            strict_output_supported,
            pipelines,
            kernels: HashMap::new(),
            resources: None,
            temporal: None,
            asset: Some(asset),
            asset_capacity: 16,
            clip_blocks: Vec::new(),
            asset_key: None,
            static_assets: Vec::new(),
            static_asset_bytes: 0,
            static_asset_clock: 0,
            active_static_asset: None,
            indices: Some(indices),
            index_capacity: 4,
            index_key: None,
            brush_cache: Vec::new(),
            brush_cache_bytes: 0,
            brush_cache_clock: 0,
            active_brush: None,
            brush_host: Vec::new(),
            glyph_field: None,
            glyph_field_capacity: 0,
            glyph_field_host: Vec::new(),
            glyph_field_key: None,
            palette,
            pending_encoder: RefCell::new(None),
            uniform_slot: Cell::new(0),
            in_flight_3d: RefCell::new(Vec::new()),
            pending_small_upload_bytes: Cell::new(0),
            resource_generation: 0,
            live_target_bytes: 0,
            held_children: Vec::new(),
            pool_flat_children: false,
            #[cfg(test)]
            disable_visibility_pairs: false,
            #[cfg(test)]
            separate_mask_effects: false,
            spare_child: None,
            backend_reserved_bytes: 0,
            maps: [None, None],
            extra_staging: None,
            planar: None,
            #[cfg(target_os = "macos")]
            video: None,
            readback_count: 0,
            profile: GpuProfile::default(),
            temporal_sample_count: 0,
            peak_owned_bytes: 0,
            sample_index: 0,
            #[cfg(test)]
            child_target_allocations: 0,
        })
    }

    #[cfg(test)]
    fn ensure_resources(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        self.ensure_resources_mode(width, height, false)
    }

    #[cfg(test)]
    fn ensure_resources_mode(
        &mut self,
        width: u32,
        height: u32,
        strict_output: bool,
    ) -> Result<(), RenderError> {
        self.ensure_resources_compact(width, height, strict_output, false)
    }

    fn ensure_resources_compact(
        &mut self,
        width: u32,
        height: u32,
        strict_output: bool,
        compact: bool,
    ) -> Result<(), RenderError> {
        if self.resources.as_ref().is_some_and(|resources| {
            resources.width == width
                && resources.height == height
                && resources.strict_output == strict_output
                && resources.compact == compact
        }) {
            return Ok(());
        }
        self.release_frame_slots();
        // A failed prior frame may have submitted work without reaching its final readback.
        // Finish it before releasing a pool whose in-flight bindings still retain GPU storage.
        self.finish_submissions()?;
        // Resolution replacement releases the cached root before admitting another allocation.
        self.resources = None;
        self.live_target_bytes = 0;
        let resources = self.create_resources_mode(width, height, strict_output, compact)?;
        self.live_target_bytes = resources.owned_bytes;
        self.resources = Some(resources);
        self.resource_generation =
            self.resource_generation
                .checked_add(1)
                .ok_or(RenderError::ResourceLimit(
                    "GPU resource generation overflow",
                ))?;
        Ok(())
    }

    fn resource_layout(&self, width: u32, height: u32) -> Result<ResourceLayout, RenderError> {
        self.resource_layout_mode(width, height, false)
    }

    fn resource_layout_mode(
        &self,
        width: u32,
        height: u32,
        compact: bool,
    ) -> Result<ResourceLayout, RenderError> {
        let count = frame_pixel_count(width, height)? as u64;
        let row = width
            .checked_mul(4)
            .ok_or(RenderError::ResourceLimit("GPU row bytes"))?;
        let padded_row = row
            .checked_add(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT - 1)
            .map(|row| {
                row / wgpu::COPY_BYTES_PER_ROW_ALIGNMENT * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
            })
            .ok_or(RenderError::ResourceLimit("GPU padded row bytes"))?;
        let readback = u64::from(padded_row)
            .checked_mul(u64::from(height))
            .ok_or(RenderError::ResourceLimit("GPU readback bytes"))?;
        let storage = count
            .checked_mul(16)
            .ok_or(RenderError::ResourceLimit("GPU storage bytes"))?;
        let scratch = if compact { 16 } else { storage };
        let owned = count
            .checked_mul(40)
            .and_then(|bytes| bytes.checked_add(scratch.checked_mul(2)?))
            .and_then(|bytes| bytes.checked_add(readback))
            .and_then(|bytes| bytes.checked_add(PARAMETER_BYTES as u64))
            .and_then(|bytes| bytes.checked_add(UNIFORM_RING_BYTES))
            .ok_or(RenderError::ResourceLimit("GPU frame bytes"))?;
        let limits = self.device.limits();
        if width > limits.max_texture_dimension_2d
            || height > limits.max_texture_dimension_2d
            || storage > limits.max_storage_buffer_binding_size
            || storage > limits.max_buffer_size
            || readback > limits.max_buffer_size
        {
            return Err(RenderError::ResourceLimit(
                "GPU effects frame budget (1 GiB) or device limits",
            ));
        }
        Ok(ResourceLayout {
            padded_row,
            readback,
            storage,
            scratch,
            owned,
        })
    }

    fn create_resources(&mut self, width: u32, height: u32) -> Result<Resources, RenderError> {
        self.create_resources_mode(width, height, false, false)
    }

    fn create_resources_mode(
        &mut self,
        width: u32,
        height: u32,
        strict_output: bool,
        compact: bool,
    ) -> Result<Resources, RenderError> {
        if strict_output && !self.strict_output_supported {
            return Err(RenderError::Gpu(
                "adapter does not support rgba8uint storage/copy output".into(),
            ));
        }
        let ResourceLayout {
            padded_row,
            readback,
            storage,
            scratch,
            owned,
        } = self.resource_layout_mode(width, height, compact)?;
        if owned
            .saturating_add(self.live_target_bytes)
            .saturating_add(self.asset_footprint().slots_and_staging())
            .saturating_add(self.backend_reserved_bytes)
            > MAX_OWNED_GPU_BYTES
        {
            if self.static_asset_bytes > 0 {
                self.clear_static_assets()?;
            }
            if owned
                .saturating_add(self.live_target_bytes)
                .saturating_add(self.asset_footprint().slots_and_staging())
                .saturating_add(self.backend_reserved_bytes)
                > MAX_OWNED_GPU_BYTES
            {
                return Err(RenderError::ResourceLimit(
                    "GPU effects frame budget (1 GiB) or device limits",
                ));
            }
        }
        let texture = |label, usage, format| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let coverage = texture(
            "rve-coverage",
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .create_view(&Default::default());
        let output = texture(
            "rve-srgb-output",
            wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            if strict_output {
                wgpu::TextureFormat::Rgba8Uint
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
        );
        let output_view = output.create_view(&Default::default());
        let buffer = |label, size, usage| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Ok(Resources {
            width,
            height,
            padded_row,
            owned_bytes: owned,
            strict_output,
            compact,
            coverage,
            output,
            output_view,
            backdrop_key: None,
            history: None,
            resolve_region: None,
            #[cfg(target_os = "macos")]
            last_native: false,
            resolved_dither: false,
            text_rows: None,
            accumulator: buffer(
                "rve-accumulator",
                storage,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            layer: buffer(
                "rve-layer",
                storage,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            scratch_a: buffer(
                "rve-scratch-a",
                scratch,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            scratch_b: buffer(
                "rve-scratch-b",
                scratch,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            readback_capacity: readback,
            staging: None,
            uniform: buffer(
                "rve-paint-filter-uniform",
                PARAMETER_BYTES as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            uniform_ring: buffer(
                "rve-paint-filter-uniform-ring",
                UNIFORM_RING_BYTES,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
        })
    }

    fn bindings(&self, resources: &Resources, asset: &wgpu::Buffer) -> wgpu::BindGroup {
        self.bindings_with_scratch_b(resources, asset, &resources.scratch_b)
    }

    fn bindings_with_scratch_b(
        &self,
        resources: &Resources,
        asset: &wgpu::Buffer,
        scratch_b: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        self.paint_bindings(resources, asset, scratch_b, PaintRoute::Layer)
    }

    // Bind a saved row as the source layer to avoid a restore copy.
    fn paint_bindings(
        &self,
        resources: &Resources,
        asset: &wgpu::Buffer,
        scratch_b: &wgpu::Buffer,
        route: PaintRoute,
    ) -> wgpu::BindGroup {
        let (acc, layer, scratch) = (
            &resources.accumulator,
            &resources.layer,
            &resources.scratch_a,
        );
        let (pixels, layer, scratch) = match route {
            PaintRoute::Layer => (acc, layer, scratch),
            PaintRoute::Direct => (layer, acc, scratch),
            PaintRoute::SavedText => (acc, scratch, layer),
        };
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-frame-asset-bindings"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&resources.coverage),
                },
                buffer_binding(1, pixels),
                buffer_binding(2, layer),
                // A cached child may occupy either root scratch slot. Paint
                // never accesses scratch, but bindings still must not alias.
                buffer_binding(3, self.paint_scratch(scratch, asset)),
                buffer_binding(4, self.paint_scratch(scratch_b, asset)),
                buffer_binding(5, asset),
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &resources.uniform_ring,
                        offset: 0,
                        size: NonZeroU64::new(PARAMETER_BYTES as u64),
                    }),
                },
                buffer_binding(8, &self.palette),
                buffer_binding(9, self.indices.as_ref().expect("index slot exists")),
            ],
        })
    }

    fn flush_pending_encoder(&self) {
        if let Some(encoder) = self.pending_encoder.borrow_mut().take() {
            self.queue.submit([encoder.finish()]);
        }
        self.uniform_slot.set(0);
    }

    fn finish_submissions(&self) -> Result<(), RenderError> {
        // Flush any batched compute passes before draining the queue.
        self.flush_pending_encoder();
        // write_buffer transfers begin on submit; an empty submission also flushes
        // a pending upload when an earlier path failed before its paint dispatch.
        self.queue.submit([]);
        let start = Instant::now();
        self.profile
            .submission_waits
            .set(self.profile.submission_waits.get().saturating_add(1));
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(30)),
            })
            .map_err(gpu_error)?;
        record_elapsed(&self.profile.submission_wait_ns, start);
        self.in_flight_3d.borrow_mut().clear();
        self.pending_small_upload_bytes.set(0);
        Ok(())
    }

    fn asset_footprint(&self) -> AssetFootprint {
        AssetFootprint {
            linear: self.asset_capacity,
            static_cache: self.static_asset_bytes,
            indexed: self.index_capacity,
            brush: self.brush_cache_bytes,
            brush_host: self.brush_host.capacity() as u64,
            glyph_field: self.glyph_field_capacity,
            glyph_field_host: self.glyph_field_host.capacity() as u64,
        }
    }

    fn clear_static_assets(&mut self) -> Result<(), RenderError> {
        if self.static_assets.is_empty() {
            return Ok(());
        }
        self.finish_submissions()?;
        self.profile.static_asset_evictions += self.static_assets.len() as u64;
        self.static_assets.clear();
        self.static_asset_bytes = 0;
        if self.active_static_asset.take().is_some() {
            self.asset_key = None;
        }
        Ok(())
    }

    fn current_asset_buffer(&self) -> &wgpu::Buffer {
        if let Some(idx) = self.active_static_asset
            && let Some(entry) = self.static_assets.get(idx)
        {
            return &entry.buffer;
        }
        self.asset.as_ref().unwrap()
    }

    fn admit_small_upload(&self, bytes: u64) -> Result<(), RenderError> {
        if bytes > MAX_PENDING_SMALL_UPLOAD_BYTES {
            return Err(RenderError::ResourceLimit(
                "GPU small upload staging budget",
            ));
        }
        let pending = self.pending_small_upload_bytes.get();
        if pending.saturating_add(bytes) > MAX_PENDING_SMALL_UPLOAD_BYTES {
            self.finish_submissions()?;
        }
        self.pending_small_upload_bytes
            .set(self.pending_small_upload_bytes.get() + bytes);
        Ok(())
    }

    fn release_child_slot(&mut self) {
        if let Some(child) = self.spare_child.take() {
            self.live_target_bytes -= child.owned_bytes;
        }
    }

    fn release_frame_slots(&mut self) {
        self.drain_slots();
        self.planar = None;
        self.release_child_slot();
        #[cfg(target_os = "macos")]
        {
            self.video = None;
        }
    }

    pub(crate) fn release_obsolete_preparation_targets(
        &mut self,
        width: u32,
        height: u32,
        enabled: bool,
    ) -> Result<(), RenderError> {
        let root_changes = self
            .resources
            .as_ref()
            .is_some_and(|pool| pool.width != width || pool.height != height);
        let temporal_changes = self
            .temporal
            .as_ref()
            .is_some_and(|plane| !enabled || plane.width != width || plane.height != height);
        if root_changes || temporal_changes {
            self.release_frame_slots();
            // Failed prior frames can retain submitted bindings; drain before dropping their pools.
            self.finish_submissions()?;
            if root_changes {
                self.resources = None;
                self.live_target_bytes = 0;
            }
            self.temporal = None;
        }
        Ok(())
    }

    pub(crate) fn auxiliary_bytes(&self) -> u64 {
        let bytes = self.extra_staging.as_ref().map_or(0, wgpu::Buffer::size)
            + u64::from(self.planar.is_some()) * planar::TABLE_BYTES;
        #[cfg(target_os = "macos")]
        let bytes = bytes + u64::from(self.video.is_some()) * 262144;
        bytes
    }

    pub(crate) fn preparation_live_bytes(&self) -> Result<usize, RenderError> {
        // Keep upload slots and staging alongside targets; dropping only the root cannot hide them.
        let bytes = self
            .live_target_bytes
            .saturating_add(self.auxiliary_bytes())
            .saturating_add(self.temporal.as_ref().map_or(0, |plane| plane.bytes))
            .saturating_add(self.asset_footprint().slots_and_staging())
            .saturating_add(MAX_GLYPH_RESIDENCY_BYTES);
        usize::try_from(bytes)
            .map_err(|_| RenderError::ResourceLimit("GPU raster preparation live bytes"))
    }

    pub(crate) fn release_preparation_targets(&mut self) -> Result<(), RenderError> {
        self.release_frame_slots();
        // A failed prior submission may still hold buffers; complete it before releasing their owners.
        self.finish_submissions()?;
        self.resources = None;
        self.temporal = None;
        self.live_target_bytes = 0;
        Ok(())
    }

    pub(crate) fn release_preparation_uploads(&mut self) -> Result<(), RenderError> {
        // Persistent upload slots can be rebuilt from captured inputs after preparation.
        self.finish_submissions()?;
        self.asset = None;
        self.clip_blocks.clear();
        self.asset_capacity = 0;
        self.asset_key = None;
        self.profile.static_asset_evictions += self.static_assets.len() as u64;
        self.static_assets.clear();
        self.static_asset_bytes = 0;
        self.active_static_asset = None;
        self.indices = None;
        self.index_capacity = 0;
        self.index_key = None;
        self.brush_cache.clear();
        self.brush_cache_bytes = 0;
        self.active_brush = None;
        self.brush_host = Vec::new();
        self.glyph_field = None;
        self.glyph_field_capacity = 0;
        self.glyph_field_host = Vec::new();
        self.glyph_field_key = None;
        // Generic clear/shape dispatches require valid dummy bindings before any image upload.
        self.asset = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-preparation-dummy-asset"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        self.asset_capacity = 16;
        self.indices = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-preparation-dummy-indices"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        self.index_capacity = 4;
        Ok(())
    }

    fn admit_runtime_raster_preflight(
        &mut self,
        renderer: &Renderer,
        reserve: usize,
        limit: u64,
    ) -> Result<(), RenderError> {
        if reserve == 0 {
            return Ok(());
        }
        // Preflight itself may re-decode evicted images before it checks a visual's target peak.
        let fixed = (renderer.retained_memory_allowance() as u64)
            .saturating_add(crate::prepared::MAX_PREPARED_BYTES as u64)
            .saturating_add(reserve as u64);
        if fixed.saturating_add(self.preparation_live_bytes()? as u64) <= limit {
            return Ok(());
        }
        self.release_preparation_targets()?;
        if fixed.saturating_add(self.preparation_live_bytes()? as u64) > limit {
            self.release_preparation_uploads()?;
        }
        if fixed.saturating_add(self.preparation_live_bytes()? as u64) > limit {
            return Err(RenderError::ResourceLimit(
                "GPU runtime raster preflight bytes",
            ));
        }
        Ok(())
    }

    fn prepare_allocation_mode(
        &mut self,
        width: u32,
        height: u32,
        enabled: bool,
        strict_output: bool,
        compact: bool,
    ) -> Result<(), RenderError> {
        let root_changes = self.resources.as_ref().is_some_and(|pool| {
            pool.width != width
                || pool.height != height
                || pool.strict_output != strict_output
                || pool.compact != compact
        });
        let temporal_changes = self
            .temporal
            .as_ref()
            .is_some_and(|plane| !enabled || plane.width != width || plane.height != height);
        if root_changes || temporal_changes {
            self.release_frame_slots();
            self.finish_submissions()?;
            if root_changes {
                self.resources = None;
                self.live_target_bytes = 0;
            }
            if root_changes || temporal_changes {
                self.temporal = None;
            }
        }
        Ok(())
    }

    fn ensure_temporal(
        &mut self,
        width: u32,
        height: u32,
        enabled: bool,
    ) -> Result<(), RenderError> {
        if !enabled || self.temporal.is_some() {
            return Ok(());
        }
        let bytes = self.resource_layout(width, height)?.storage;
        // The preflight reserve already includes this exact plane once for the entire exposure.
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-root-temporal-accumulator"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        self.temporal = Some(TemporalResources {
            width,
            height,
            buffer,
            bytes,
        });
        Ok(())
    }

    // Preparation already validated these immutable project assets. A resident GPU image
    // can outlive its decoded host pixels, especially for a stack of full-frame SVGs.
    fn resident_static_index(&self, content: &Content) -> Result<Option<usize>, RenderError> {
        let (id, width, height) = match content {
            Content::Svg {
                asset,
                width,
                height,
            } => (
                asset,
                crate::paint::dimension(*width)?,
                crate::paint::dimension(*height)?,
            ),
            Content::Image { asset, .. } | Content::ImageRegion { asset, .. } => (asset, 0, 0),
            _ => return Ok(None),
        };
        Ok(self.static_assets.iter().position(|entry| {
            matches!(&entry.key, AssetUploadKey::Static(key)
                if key.namespace.is_none() && !key.data && !key.emissive
                && key.id == *id && key.width == width && key.height == height)
        }))
    }

    pub(super) fn reuse_evicted_raster(
        &mut self,
        cache: &crate::paint::AssetCache,
        content: &Content,
    ) -> Result<Option<([u32; 2], usize)>, RenderError> {
        let Some(idx) = self.resident_static_index(content)? else {
            return Ok(None);
        };
        let entry = &self.static_assets[idx];
        let AssetUploadKey::Static(key) = &entry.key else {
            return Ok(None);
        };
        if !cache.check_gpu_reuse(key, entry.full_bytes() as usize)? {
            return Ok(None);
        }
        self.profile.host_raster_reuses += 1;
        Ok(Some((entry.dimensions.into(), entry.svg_surface_bytes)))
    }

    fn bind_static(&mut self, idx: usize) -> (u32, u32) {
        self.profile.static_asset_hits += 1;
        self.static_asset_clock = self.static_asset_clock.saturating_add(1);
        let entry = &mut self.static_assets[idx];
        entry.last_used = self.static_asset_clock;
        self.active_static_asset = Some(idx);
        self.asset_key = Some(entry.key.clone());
        entry.dimensions
    }

    fn upload_asset(&mut self, image: &LinearImage) -> Result<(), RenderError> {
        if self.asset_key.as_ref() == Some(&image.key) {
            if matches!(image.key, AssetUploadKey::Static(_)) {
                self.profile.static_asset_hits += 1;
            }
            if let Some(idx) = self.active_static_asset
                && let Some(entry) = self.static_assets.get_mut(idx)
            {
                self.static_asset_clock = self.static_asset_clock.saturating_add(1);
                entry.last_used = self.static_asset_clock;
            }
            return Ok(());
        }
        // Fast path for static SVG/PNG assets: keep up to 12 buffers resident in GPU memory so
        // multi-SVG 2D & 2D+3D frames avoid per-layer device.poll(Wait) stalls and re-uploads.
        if matches!(image.key, AssetUploadKey::Static(_)) {
            if let Some(idx) = self
                .static_assets
                .iter()
                .position(|entry| entry.key == image.key)
            {
                self.bind_static(idx);
                return Ok(());
            }
            self.profile.static_asset_misses += 1;
            let bytes = bytemuck::cast_slice::<[f32; 4], u8>(&image.pixels);
            let size = bytes.len() as u64;
            let limits = self.device.limits();
            if size > 0
                && size <= MAX_ASSET_GPU_BYTES
                && size <= MAX_STATIC_ASSET_CACHE_BYTES
                && size <= limits.max_storage_buffer_binding_size
                && size <= limits.max_buffer_size
            {
                let window = static_window(image);
                let [x, y, width, height] = window;
                let size = u64::from(width) * u64::from(height) * 16;
                let base_footprint = AssetFootprint {
                    linear: self.asset_capacity,
                    static_cache: 0,
                    indexed: self.index_capacity,
                    brush: self.brush_cache_bytes,
                    brush_host: self.brush_host.capacity() as u64,
                    glyph_field: self.glyph_field_capacity,
                    glyph_field_host: self.glyph_field_host.capacity() as u64,
                }
                .slots_and_staging();
                let available_cache = MAX_OWNED_GPU_BYTES
                    .saturating_sub(self.live_target_bytes)
                    .saturating_sub(self.backend_reserved_bytes)
                    .saturating_sub(base_footprint)
                    .min(MAX_STATIC_ASSET_CACHE_BYTES);
                if size <= available_cache {
                    let mut drained = false;
                    while !self.static_assets.is_empty()
                        && (self.static_assets.len() >= MAX_STATIC_ASSET_CACHE_SLOTS
                            || self.static_asset_bytes.saturating_add(size) > available_cache)
                    {
                        if !drained {
                            // Drain in-flight commands before dropping evicted GPU buffers.
                            self.finish_submissions()?;
                            drained = true;
                        }
                        if let Some((victim_idx, _)) = self
                            .static_assets
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, entry)| entry.last_used)
                        {
                            let removed = self.static_assets.swap_remove(victim_idx);
                            self.profile.static_asset_evictions += 1;
                            self.static_asset_bytes =
                                self.static_asset_bytes.saturating_sub(removed.bytes);
                            self.active_static_asset = None;
                        } else {
                            break;
                        }
                    }
                    if self.static_assets.len() < MAX_STATIC_ASSET_CACHE_SLOTS
                        && self.static_asset_bytes.saturating_add(size) <= available_cache
                    {
                        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("rve-cached-static-linear-asset"),
                            size,
                            usage: wgpu::BufferUsages::STORAGE,
                            mapped_at_creation: true,
                        });
                        let mut mapped = buffer
                            .slice(..)
                            .get_mapped_range_mut()
                            .map_err(|cause| RenderError::Gpu(cause.to_string()))?;
                        let stride = image.width as usize * 16;
                        let row_bytes = width as usize * 16;
                        let offset = y as usize * stride + x as usize * 16;
                        if stride == row_bytes {
                            mapped.copy_from_slice(&bytes[offset..offset + size as usize]);
                        } else {
                            // Write rows straight to mapped GPU memory without a staging raster.
                            for row in 0..height as usize {
                                let source = offset + row * stride;
                                let dest = row * row_bytes;
                                mapped
                                    .slice(dest..dest + row_bytes)
                                    .copy_from_slice(&bytes[source..source + row_bytes]);
                            }
                        }
                        drop(mapped);
                        buffer.unmap();
                        self.static_asset_clock = self.static_asset_clock.saturating_add(1);
                        let idx = self.static_assets.len();
                        self.static_assets.push(CachedStaticAsset {
                            key: image.key.clone(),
                            dimensions: (image.width, image.height),
                            window,
                            svg_surface_bytes: image.svg_surface_bytes,
                            buffer,
                            bytes: size,
                            last_used: self.static_asset_clock,
                        });
                        self.static_asset_bytes = self.static_asset_bytes.saturating_add(size);
                        self.profile.linear_upload_bytes += size;
                        self.profile.transparent_bytes_saved += bytes.len() as u64 - size;
                        self.active_static_asset = Some(idx);
                        self.asset_key = Some(image.key.clone());
                        let owned = self
                            .live_target_bytes
                            .saturating_add(self.asset_footprint().slots_and_staging())
                            .saturating_add(self.backend_reserved_bytes);
                        self.peak_owned_bytes = self.peak_owned_bytes.max(owned);
                        return Ok(());
                    }
                }
            }
        }
        self.active_static_asset = None;
        let bytes = bytemuck::cast_slice::<[f32; 4], u8>(&image.pixels);
        let size = bytes.len() as u64;
        let limits = self.device.limits();
        let fits = |this: &Self| {
            size <= MAX_ASSET_GPU_BYTES
                && size <= limits.max_storage_buffer_binding_size
                && size <= limits.max_buffer_size
                && this
                    .live_target_bytes
                    .saturating_add(
                        AssetFootprint {
                            linear: size.max(this.asset_capacity),
                            static_cache: this.static_asset_bytes,
                            indexed: this.index_capacity,
                            brush: this.brush_cache_bytes,
                            brush_host: this.brush_host.capacity() as u64,
                            glyph_field: this.glyph_field_capacity,
                            glyph_field_host: this.glyph_field_host.capacity() as u64,
                        }
                        .slots_and_staging(),
                    )
                    .saturating_add(this.backend_reserved_bytes)
                    <= MAX_OWNED_GPU_BYTES
        };
        if !fits(self) && self.static_asset_bytes > 0 {
            self.clear_static_assets()?;
        }
        if !fits(self) {
            return Err(RenderError::ResourceLimit("GPU linear asset slot budget"));
        }
        // A same-capacity replacement also needs backpressure on wgpu's native staging copies.
        self.finish_submissions()?;
        if size > self.asset_capacity {
            self.clip_blocks.clear();
            self.asset = None;
            self.asset = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rve-reused-linear-asset-slot"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.asset_capacity = size;
        }
        let buffer = self.asset.as_ref().unwrap();
        if matches!(image.key, AssetUploadKey::Clip { .. }) && size >= 65536 {
            // Only compare against the current linear slot, including after backward seeks.
            for range in changed_blocks(&mut self.clip_blocks, bytes) {
                self.profile.linear_upload_bytes += range.len() as u64;
                self.queue
                    .write_buffer(buffer, range.start as u64, &bytes[range]);
            }
        } else {
            self.clip_blocks.clear();
            self.queue.write_buffer(buffer, 0, bytes);
            self.profile.linear_upload_bytes += size;
        }
        self.asset_key = Some(image.key.clone());
        Ok(())
    }

    fn upload_palette(&self, palette: &PreparedPalette) -> Result<(), RenderError> {
        if palette.entries.is_empty() || palette.entries.len() > 256 {
            return Err(RenderError::Graph(
                "invalid prepared palette cardinality".into(),
            ));
        }
        self.finish_submissions()?;
        self.admit_small_upload(palette.entries.len() as u64 * 32)?;
        self.queue
            .write_buffer(&self.palette, 0, &palette.gpu_bytes());
        Ok(())
    }

    fn upload_indices(
        &mut self,
        id: &str,
        image: &rve_graphics::IndexedRasterImage,
    ) -> Result<(), RenderError> {
        if self.index_key.as_deref() == Some(id) {
            return Ok(());
        }
        let size = (image.indices.len() as u64).div_ceil(4) * 4;
        let limits = self.device.limits();
        if size == 0
            || size > MAX_ASSET_GPU_BYTES
            || size > limits.max_storage_buffer_binding_size
            || size > limits.max_buffer_size
            || self
                .live_target_bytes
                .saturating_add(
                    AssetFootprint {
                        linear: self.asset_capacity,
                        static_cache: self.static_asset_bytes,
                        indexed: self.index_capacity.max(size),
                        brush: self.brush_cache_bytes,
                        brush_host: self.brush_host.capacity() as u64,
                        glyph_field: self.glyph_field_capacity,
                        glyph_field_host: self.glyph_field_host.capacity() as u64,
                    }
                    .slots_and_staging(),
                )
                .saturating_add(self.backend_reserved_bytes)
                > MAX_OWNED_GPU_BYTES
        {
            return Err(RenderError::ResourceLimit("GPU native index slot budget"));
        }
        self.finish_submissions()?;
        if size > self.index_capacity {
            self.indices = None;
            self.indices = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rve-reused-native-index-slot"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.index_capacity = size;
        }
        let buffer = self.indices.as_ref().expect("index slot exists");
        let full = image.indices.len() / 4 * 4;
        if full != 0 {
            self.queue.write_buffer(buffer, 0, &image.indices[..full]);
        }
        if full != image.indices.len() {
            // Only the final storage word needs padding; no full native-image copy is allocated.
            let mut tail = [0u8; 4];
            tail[..image.indices.len() - full].copy_from_slice(&image.indices[full..]);
            self.queue.write_buffer(buffer, full as u64, &tail);
        }
        self.index_key = Some(id.to_owned());
        Ok(())
    }

    fn brush_upload_bytes(brush: &crate::brush::PreparedBrush) -> Result<u64, RenderError> {
        // A fixed word header and tightly packed numeric arrays avoid WGSL struct padding.
        brush
            .dabs
            .len()
            .checked_mul(40)
            .and_then(|bytes| {
                brush
                    .tile_offsets
                    .len()
                    .checked_mul(4)
                    .and_then(|more| bytes.checked_add(more))
            })
            .and_then(|bytes| {
                brush
                    .tile_indices
                    .len()
                    .checked_mul(4)
                    .and_then(|more| bytes.checked_add(more))
            })
            .and_then(|bytes| bytes.checked_add(80))
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or(RenderError::ResourceLimit("GPU brush metadata bytes"))
    }

    fn upload_brush(&mut self, brush: &crate::brush::PreparedBrush) -> Result<(), RenderError> {
        let key = brush.digest();
        if let Some(idx) = self.brush_cache.iter().position(|entry| entry.key == key) {
            self.brush_cache_clock = self.brush_cache_clock.wrapping_add(1);
            self.brush_cache[idx].last_used = self.brush_cache_clock;
            self.active_brush = Some(idx);
            return Ok(());
        }
        let size = Self::brush_upload_bytes(brush)?;
        let limits = self.device.limits();
        if size > MAX_ASSET_GPU_BYTES
            || size > limits.max_storage_buffer_binding_size
            || size > limits.max_buffer_size
        {
            return Err(RenderError::ResourceLimit("GPU brush metadata slot budget"));
        }
        let fits_owned = |cache_bytes: u64, host_cap: u64| -> bool {
            let footprint = AssetFootprint {
                linear: self.asset_capacity,
                static_cache: self.static_asset_bytes,
                indexed: self.index_capacity,
                brush: cache_bytes.saturating_add(size),
                brush_host: host_cap.max(size),
                glyph_field: self.glyph_field_capacity,
                glyph_field_host: self.glyph_field_host.capacity() as u64,
            };
            self.live_target_bytes
                .saturating_add(footprint.slots_and_staging())
                .saturating_add(self.backend_reserved_bytes)
                <= MAX_OWNED_GPU_BYTES
        };
        let host_cap = self.brush_host.capacity() as u64;
        let needs_eviction = self.brush_cache.len() >= MAX_BRUSH_CACHE_SLOTS
            || (!self.brush_cache.is_empty()
                && (self.brush_cache_bytes.saturating_add(size) > MAX_BRUSH_CACHE_BYTES
                    || !fits_owned(self.brush_cache_bytes, host_cap)));
        if needs_eviction && !self.brush_cache.is_empty() {
            // Drain in-flight paint passes only when evicting resident brush buffers.
            self.finish_submissions()?;
            self.active_brush = None;
            while !self.brush_cache.is_empty()
                && (self.brush_cache.len() >= MAX_BRUSH_CACHE_SLOTS
                    || self.brush_cache_bytes.saturating_add(size) > MAX_BRUSH_CACHE_BYTES
                    || !fits_owned(self.brush_cache_bytes, host_cap))
            {
                let victim = self
                    .brush_cache
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                let removed = self.brush_cache.swap_remove(victim);
                self.brush_cache_bytes = self.brush_cache_bytes.saturating_sub(removed.bytes);
            }
        }
        if !fits_owned(self.brush_cache_bytes, host_cap) {
            return Err(RenderError::ResourceLimit("GPU brush metadata slot budget"));
        }
        if size > self.brush_host.capacity() as u64 {
            // Release before growth so the old and new host arrays never overlap.
            self.brush_host = Vec::new();
            self.brush_host
                .try_reserve_exact(size as usize)
                .map_err(|_| RenderError::ResourceLimit("GPU brush host metadata allocation"))?;
        }
        self.brush_host.clear();
        let offsets = 20u32;
        let indices = offsets + brush.tile_offsets.len() as u32;
        let dabs = indices + brush.tile_indices.len() as u32;
        let words = &mut self.brush_host;
        for word in [
            brush.target_size[0],
            brush.target_size[1],
            brush.tiles[0],
            brush.tiles[1],
            brush.dabs.len() as u32,
            offsets,
            indices,
            dabs,
        ] {
            words.extend_from_slice(&word.to_le_bytes());
        }
        for value in brush.grain.device_to_local {
            words.extend_from_slice(&value.to_le_bytes());
        }
        words.extend_from_slice(&brush.grain.amount.to_le_bytes());
        words.extend_from_slice(&brush.grain.cell_size.to_le_bytes());
        words.extend_from_slice(&brush.grain.seed.to_le_bytes());
        words.extend_from_slice(&brush.hardness.to_le_bytes());
        words.extend_from_slice(&[0; 8]);
        for &word in brush.tile_offsets.iter().chain(&brush.tile_indices) {
            words.extend_from_slice(&word.to_le_bytes());
        }
        for dab in &brush.dabs {
            for value in dab.device_to_nib.into_iter().chain(dab.pigment) {
                words.extend_from_slice(&value.to_le_bytes());
            }
        }
        debug_assert_eq!(words.len() as u64, size);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-cached-procedural-brush"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buffer, 0, words);
        self.brush_cache_clock = self.brush_cache_clock.wrapping_add(1);
        self.brush_cache.push(CachedBrushBuffer {
            key,
            buffer,
            bytes: size,
            last_used: self.brush_cache_clock,
        });
        self.brush_cache_bytes = self.brush_cache_bytes.saturating_add(size);
        self.active_brush = Some(self.brush_cache.len() - 1);
        Ok(())
    }

    fn paint_brush(&self, params: &Parameters, mask: bool) -> Result<(), RenderError> {
        let resources = self.resources.as_ref().expect("brush targets exist");
        let metadata = self
            .active_brush
            .and_then(|idx| self.brush_cache.get(idx))
            .map(|entry| &entry.buffer)
            .ok_or_else(|| RenderError::Graph("missing uploaded brush metadata".into()))?;
        let bindings = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-procedural-brush-bindings"),
            layout: &self.brush_layout,
            entries: &[
                buffer_binding(0, metadata),
                buffer_binding(
                    1,
                    if mask {
                        &resources.scratch_a
                    } else {
                        &resources.layer
                    },
                ),
                buffer_binding(2, &resources.uniform),
            ],
        });
        self.flush_pending_encoder();
        self.admit_small_upload(PARAMETER_BYTES as u64)?;
        self.queue
            .write_buffer(&resources.uniform, 0, &params.bytes);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rve-procedural-brush-paint"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("rve-procedural-brush-paint"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.brush_pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            // One invocation owns one completed pixel and walks its ordered 32px tile list.
            pass.dispatch_workgroups(resources.width.div_ceil(8), resources.height.div_ceil(8), 1);
        }
        self.queue.submit([encoder.finish()]);
        Ok(())
    }

    fn glyph_field_upload_bytes(
        field: &crate::glyph_field::PreparedGlyphField,
    ) -> Result<u64, RenderError> {
        // The private prepared ABI is packed in words, with no host/WGSL struct-padding dependency.
        if field.blobs.len() > 32
            || field.operation > 1
            || field.grid.size.contains(&0)
            || u64::from(field.grid.size[0]) * u64::from(field.grid.size[1])
                != field.grid.values.len() as u64
        {
            return Err(RenderError::Graph(
                "invalid prepared glyph field metadata".into(),
            ));
        }
        field
            .grid
            .values
            .len()
            .checked_mul(4)
            .and_then(|bytes| bytes.checked_add(field.blobs.len().checked_mul(16)?))
            .and_then(|bytes| bytes.checked_add(128))
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or(RenderError::ResourceLimit("GPU glyph field metadata bytes"))
    }

    fn upload_glyph_field(
        &mut self,
        field: &crate::glyph_field::PreparedGlyphField,
    ) -> Result<(), RenderError> {
        let key = blake3::hash(field.digest().as_bytes());
        if self.glyph_field_key == Some(key) {
            return Ok(());
        }
        let size = Self::glyph_field_upload_bytes(field)?;
        let limits = self.device.limits();
        let footprint = AssetFootprint {
            linear: self.asset_capacity,
            static_cache: self.static_asset_bytes,
            indexed: self.index_capacity,
            brush: self.brush_cache_bytes,
            brush_host: self.brush_host.capacity() as u64,
            glyph_field: self.glyph_field_capacity.max(size),
            glyph_field_host: (self.glyph_field_host.capacity() as u64).max(size),
        };
        if size > MAX_ASSET_GPU_BYTES
            || size > limits.max_storage_buffer_binding_size
            || size > limits.max_buffer_size
            || self
                .live_target_bytes
                .saturating_add(footprint.slots_and_staging())
                .saturating_add(self.backend_reserved_bytes)
                > MAX_OWNED_GPU_BYTES
        {
            return Err(RenderError::ResourceLimit(
                "GPU glyph field metadata slot budget",
            ));
        }
        // Changed metadata must drain even a previous upload whose draw never dispatched.
        self.finish_submissions()?;
        self.glyph_field_key = None;
        if size > self.glyph_field_capacity {
            self.glyph_field = None;
            self.glyph_field = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rve-reused-glyph-field-slot"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.glyph_field_capacity = size;
        }
        if size > self.glyph_field_host.capacity() as u64 {
            // Release before growth; field source and destination slots never coexist in two capacities.
            self.glyph_field_host = Vec::new();
            self.glyph_field_host
                .try_reserve_exact(size as usize)
                .map_err(|_| {
                    RenderError::ResourceLimit("GPU glyph field host metadata allocation")
                })?;
        }
        let owned = self
            .live_target_bytes
            .saturating_add(self.asset_footprint().slots_and_staging())
            .saturating_add(self.backend_reserved_bytes);
        if owned > MAX_OWNED_GPU_BYTES {
            // An allocator's actual capacity is authoritative, even after exact-reserve preflight.
            self.glyph_field = None;
            self.glyph_field_capacity = 0;
            self.glyph_field_host = Vec::new();
            return Err(RenderError::ResourceLimit(
                "GPU glyph field actual metadata capacity",
            ));
        }
        self.peak_owned_bytes = self.peak_owned_bytes.max(owned);
        let blob_offset = 32u32;
        let scalar_offset = blob_offset + field.blobs.len() as u32 * 4;
        let words = &mut self.glyph_field_host;
        words.clear();
        for word in [
            field.target_size[0],
            field.target_size[1],
            field.grid.size[0],
            field.grid.size[1],
            field.blobs.len() as u32,
            blob_offset,
            scalar_offset,
            field.operation,
        ] {
            words.extend_from_slice(&word.to_le_bytes());
        }
        for value in [field.grid.range, field.smoothness, field.soft_edge] {
            words.extend_from_slice(&value.to_le_bytes());
        }
        words.extend_from_slice(&u32::from(field.grid.empty).to_le_bytes());
        for value in field
            .device_to_grid
            .into_iter()
            .chain(field.device_to_local)
        {
            words.extend_from_slice(&value.to_le_bytes());
        }
        words.extend_from_slice(&(field.grid.values.len() as u32).to_le_bytes());
        words.extend_from_slice(&[0; 28]);
        for blob in &field.blobs {
            for value in blob.center.into_iter().chain([blob.radius, 0.0]) {
                words.extend_from_slice(&value.to_le_bytes());
            }
        }
        for value in &field.grid.values {
            words.extend_from_slice(&value.to_le_bytes());
        }
        debug_assert_eq!(words.len() as u64, size);
        self.queue.write_buffer(
            self.glyph_field.as_ref().expect("glyph field slot exists"),
            0,
            words,
        );
        self.glyph_field_key = Some(key);
        Ok(())
    }

    fn paint_glyph_field(&self, params: &Parameters, mask: bool) -> Result<(), RenderError> {
        let resources = self.resources.as_ref().expect("glyph field targets exist");
        let metadata = self
            .glyph_field
            .as_ref()
            .ok_or_else(|| RenderError::Graph("missing uploaded glyph field metadata".into()))?;
        let bindings = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-glyph-field-bindings"),
            layout: &self.glyph_field_layout,
            entries: &[
                buffer_binding(0, metadata),
                buffer_binding(
                    1,
                    if mask {
                        &resources.scratch_a
                    } else {
                        &resources.layer
                    },
                ),
                buffer_binding(2, &resources.uniform),
            ],
        });
        self.flush_pending_encoder();
        self.admit_small_upload(PARAMETER_BYTES as u64)?;
        self.queue
            .write_buffer(&resources.uniform, 0, &params.bytes);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rve-glyph-field-paint"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("rve-glyph-field-paint"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.glyph_field_pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            // One invocation owns its pixel and evaluates the complete field at four sample points.
            pass.dispatch_workgroups(resources.width.div_ceil(8), resources.height.div_ceil(8), 1);
        }
        self.queue.submit([encoder.finish()]);
        Ok(())
    }

    pub fn render_prepared(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        graph: &RenderGraph,
        mode: DeliveryMode,
    ) -> Result<Option<crate::VideoOutput>, RenderError> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let start = Instant::now();
        let result = self.render_inner(renderer, scene, prepared, graph, mode);
        self.held_children.clear();
        self.pool_flat_children = false;
        let validation = pollster::block_on(scope.pop());
        if result.is_err() || validation.is_some() {
            let _ = self.finish_submissions();
            self.release_child_slot();
        } else if let Some(child) = self.spare_child.as_mut() {
            // Glyph IDs include frame-local Arc addresses. Recycle storage only.
            child.text_rows = None;
        }
        record_elapsed(&self.profile.gpu_frame_host_ns, start);
        // Never reuse an unsubmitted or rejected copy.
        if (result.is_err() || validation.is_some())
            && let Some(target) = &mut self.resources
        {
            target.backdrop_key = None;
            target.history = None;
            target.text_rows = None;
        }
        if let Some(error) = validation {
            return Err(gpu_error(error));
        }
        result
    }

    // Only leaf image/3D paint and final composition can run with tiny scratch bindings.
    // Examine every evaluated layer, even invisible ones, to keep this admission conservative.
    fn compact_native_root(scene: &Scene, prepared: &crate::PreparedFrame<'_>) -> bool {
        if prepared.is_temporal()
            || prepared.native3d_source_allowance() == 0
            || scene
                .output
                .as_ref()
                .is_some_and(|output| output.pixel_canvas.is_some())
            || prepared.trees().len() != 1
        {
            return false;
        }
        let tree = &prepared.trees()[0];
        tree.visual.pixel_canvas.is_none()
            && tree.layers.iter().all(|entry| {
                let layer = entry.layer;
                entry.child.is_none()
                    && matches!(
                        layer.content,
                        Content::Scene3d { .. }
                            | Content::Scene3dTextured { .. }
                            | Content::Scene3dAsset(_)
                            | Content::Image { .. }
                            | Content::ImageRegion { .. }
                    )
                    && layer.mask.is_none()
                    && layer.effects.is_empty()
                    && layer.backdrop.is_none()
                    && layer.text_motion.is_none()
                    && layer.karaoke.is_none()
            })
    }

    pub(crate) fn preflight_prepared(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
    ) -> Result<(), RenderError> {
        let trees = prepared.trees();
        let temporal = prepared.is_temporal();
        let pixel_canvas = scene
            .output
            .as_ref()
            .and_then(|output| output.pixel_canvas.as_ref());
        let strict_output = pixel_canvas.is_some();
        if trees.is_empty() || trees.len() > 16 || (!temporal && trees.len() != 1) {
            return Err(RenderError::Graph(
                "invalid prepared exposure sample count".into(),
            ));
        }
        // Retain only the one child already covered by the next frame's preflight.
        if let Some(slot) = &self.spare_child {
            let extent = trees
                .iter()
                .flat_map(|tree| &tree.layers)
                .find_map(|l| l.child.as_ref())
                .map(|child| (child.visual.width, child.visual.height));
            if strict_output
                || extent != Some((slot.width, slot.height))
                || !text_rows::flat_children(prepared)
            {
                self.release_child_slot();
            }
        }
        self.temporal_sample_count = 0;
        self.peak_owned_bytes = 0;
        let compact = Self::compact_native_root(scene, prepared);
        self.prepare_allocation_mode(scene.width, scene.height, temporal, strict_output, compact)?;
        let runtime_raster = prepared.runtime_raster_reserve(&renderer.asset_cache);
        self.admit_runtime_raster_preflight(renderer, runtime_raster, MAX_OWNED_GPU_BYTES)?;
        let temporal_bytes = if temporal {
            match &self.temporal {
                Some(plane) => plane.bytes,
                None => self.resource_layout(scene.width, scene.height)?.storage,
            }
        } else {
            0
        };
        self.backend_reserved_bytes = (renderer.retained_memory_allowance() as u64)
            // Keep a decoder reserve beside all render targets if preparation evicted an asset.
            .saturating_add(runtime_raster as u64)
            .saturating_add(MAX_GLYPH_RESIDENCY_BYTES)
            .saturating_add(crate::kernels::KERNEL_UNIFORM_BYTES as u64)
            // Bounded host-side map bookkeeping; driver shader allocations remain opaque.
            .saturating_add(32 * (65_536 + 8_192))
            .saturating_add(prepared.metadata_bytes() as u64)
            .saturating_add(prepared.native3d_source_allowance() as u64)
            .saturating_add(temporal_bytes)
            .saturating_add(prepared.native3d_gpu_peak());
        // Validate every sampled owner before allocating or submitting any exposure work.
        for (sample_index, tree) in trees.iter().enumerate() {
            self.sample_index = sample_index;
            if tree.visual.width != scene.width || tree.visual.height != scene.height {
                return Err(RenderError::Graph(
                    "sample root dimensions differ from scene".into(),
                ));
            }
            self.preflight(renderer, scene, prepared, tree, compact)?;
        }
        Ok(())
    }

    fn render_inner(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        _graph: &RenderGraph,
        mode: DeliveryMode,
    ) -> Result<Option<crate::VideoOutput>, RenderError> {
        // Drain transient children and 3D uploads before their budget is released.
        let deferred = mode != DeliveryMode::Sync
            && prepared.native3d_source_allowance() == 0
            && prepared
                .trees()
                .iter()
                .all(|t| t.layers.iter().all(|l| l.child.is_none()));
        #[cfg(target_os = "macos")]
        self.retire_video(usize::from(
            deferred && matches!(mode, DeliveryMode::Native | DeliveryMode::Continuation),
        ))?;
        #[cfg(target_os = "macos")]
        if !matches!(mode, DeliveryMode::Native | DeliveryMode::Continuation) {
            self.video = None;
        } else {
            self.drain_slots();
        }
        if !deferred {
            self.drain_slots();
        }
        if mode != DeliveryMode::Planar {
            self.planar = None;
        }
        self.preflight_prepared(renderer, scene, prepared)?;
        if self
            .extra_staging
            .as_ref()
            .is_some_and(|b| self.peak_owned_bytes.saturating_add(b.size()) > MAX_OWNED_GPU_BYTES)
        {
            self.drain_slots();
        }
        let trees = prepared.trees();
        let temporal = prepared.is_temporal();
        let pixel_canvas = scene
            .output
            .as_ref()
            .and_then(|output| output.pixel_canvas.as_ref());
        let strict_output = pixel_canvas.is_some();
        let compact = Self::compact_native_root(scene, prepared);
        self.ensure_resources_compact(scene.width, scene.height, strict_output, compact)?;
        self.ensure_temporal(scene.width, scene.height, temporal)?;
        if !strict_output && !compact {
            if temporal {
                self.plan_held_children(prepared);
            }
            self.pool_flat_children = text_rows::flat_children(prepared);
        }
        // Accumulate runs of identical shutter samples in one dispatch. The
        // shader still adds each sample in order, including the first zero.
        let mut first = 0;
        while first < trees.len() {
            self.sample_index = first;
            self.render_visual(renderer, scene, prepared, &trees[first], "root")?;
            let mut end = first + 1;
            if temporal && !strict_output {
                while end < trees.len()
                    && held_exposure::same_draw(prepared, end, &trees[end - 1], &trees[end], "root")
                {
                    end += 1;
                }
            }
            let count = end - first;
            self.profile.held_sample_reuses += (count - 1) as u64;
            self.temporal_sample_count += count as u64;
            if temporal {
                let mut params = Parameters::new(scene.width, scene.height);
                // The first run initializes the plane. The last resolves directly to pixels.
                params.color(
                    0,
                    [
                        1.0 / trees.len() as f32,
                        count as f32,
                        u32::from(first == 0) as f32,
                        u32::from(end == trees.len()) as f32,
                    ],
                );
                self.dispatch_temporal("temporal_add", &params)?;
            }
            first = end;
        }
        if temporal {
            // The last temporal dispatch replaces the live sample with the exposure average.
            self.resources.as_mut().unwrap().history = None;
        }
        // Only the root crosses the linear-premultiplied to encoded-byte boundary.
        let mut params = Parameters::new(scene.width, scene.height);
        params.u32(
            FX_BASE + 44,
            u32::from(
                scene
                    .output
                    .as_ref()
                    .is_some_and(|output| output.dither.is_some()),
            ),
        );
        if let Some(canvas) = pixel_canvas {
            let palette = prepared
                .owner_palette(0, "root")
                .ok_or_else(|| RenderError::Graph("missing root pixel palette".into()))?;
            self.upload_palette(palette)?;
            params.grid(canvas.cell_px, [0, 0], SampleEdge::Clamp);
            params.palette(palette, Some(canvas.alpha_threshold));
            self.dispatch_resolve_and_readback(&params, true, mode, deferred)
        } else {
            self.dispatch_resolve_and_readback(&params, false, mode, deferred)
        }
    }

    fn preflight(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        evaluated: &EvaluatedVisual<'_, FrameSample>,
        compact: bool,
    ) -> Result<(), RenderError> {
        let mut assets = self.asset_footprint();
        let peak = self.preflight_visual(
            renderer,
            scene,
            prepared,
            evaluated,
            &mut assets,
            "root",
            compact,
        )?;
        self.peak_owned_bytes = self.peak_owned_bytes.max(
            peak.saturating_add(assets.slots_and_staging())
                .saturating_add(self.backend_reserved_bytes),
        );
        // Captured inputs and bounded backend caches are reserved once for the entire evaluated tree.
        if peak
            .saturating_add(assets.slots_and_staging())
            .saturating_add(self.backend_reserved_bytes)
            > MAX_OWNED_GPU_BYTES
        {
            if self.static_asset_bytes > 0 {
                self.clear_static_assets()?;
                assets.static_cache = 0;
            }
            if peak
                .saturating_add(assets.slots_and_staging())
                .saturating_add(self.backend_reserved_bytes)
                > MAX_OWNED_GPU_BYTES
            {
                return Err(RenderError::ResourceLimit(
                    "GPU nested targets and retained caches (1 GiB)",
                ));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn preflight_visual(
        &self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        evaluated: &EvaluatedVisual<'_, FrameSample>,
        assets: &mut AssetFootprint,
        path: &str,
        compact: bool,
    ) -> Result<u64, RenderError> {
        let own = self
            .resource_layout_mode(evaluated.visual.width, evaluated.visual.height, compact)?
            .owned;
        let mut child_peak = 0;
        for item in &evaluated.layers {
            // Expired instances have no source, so their effects and masks require no resources.
            if matches!(item.layer.content, Content::Composition { .. }) && item.child.is_none() {
                continue;
            }
            let key = crate::scoped_layer_key(path, &item.layer.id);
            // Match CPU geometry errors before immutable asset decoding or child target allocation.
            let placement = prepared.placement(self.sample_index, &key)?;
            if placement.is_empty() {
                continue;
            }
            for (is_mask, content) in std::iter::once((false, &item.layer.content))
                .chain(item.layer.mask.iter().map(|mask| (true, &mask.content)))
            {
                // A collapsed mask is transparent even when its captured image bytes are malformed.
                if is_mask
                    && placement
                        .mask
                        .is_some_and(|(_, affine)| affine.determinant().abs() < f64::MIN_POSITIVE)
                {
                    continue;
                }
                if matches!(
                    content,
                    Content::Svg { .. }
                        | Content::Image { .. }
                        | Content::ImageRegion { .. }
                        | Content::VideoClip { .. }
                ) {
                    let bytes = if matches!(content, Content::VideoClip { .. }) {
                        let snapshot =
                            prepared
                                .clip_frame(self.sample_index, &key)
                                .ok_or_else(|| {
                                    RenderError::Clip(
                                        "missing snapshot for visible clip layer".into(),
                                    )
                                })?;
                        // RGBA8 length already counts four bytes per pixel; f32 RGBA is 4x that.
                        (snapshot.rgba().len() as u64)
                            .checked_mul(4)
                            .ok_or(RenderError::ResourceLimit("GPU clip linear asset bytes"))?
                    } else if let Some(idx) = self.resident_static_index(content)? {
                        // Retain the original admission bound in case this slot is evicted.
                        self.static_assets[idx].full_bytes()
                    } else {
                        let image = renderer.asset_cache.get(scene, content, &renderer.inputs)?;
                        image.pixels.len() as u64 * 16
                    };
                    let limits = self.device.limits();
                    if bytes > MAX_ASSET_GPU_BYTES
                        || bytes > limits.max_storage_buffer_binding_size
                        || bytes > limits.max_buffer_size
                    {
                        return Err(RenderError::ResourceLimit("GPU linear asset slot budget"));
                    }
                    assets.linear = assets.linear.max(bytes);
                } else if matches!(content, Content::IndexedImage { .. }) {
                    let raster_key = if is_mask {
                        crate::scoped_mask_key(&key)
                    } else {
                        key.clone()
                    };
                    let raster =
                        prepared
                            .raster(self.sample_index, &raster_key)
                            .ok_or_else(|| {
                                RenderError::Graph("missing prepared indexed raster".into())
                            })?;
                    let image = raster.indexed.as_ref().ok_or_else(|| {
                        RenderError::Graph("missing prepared native indices".into())
                    })?;
                    let bytes = (image.indices.len() as u64).div_ceil(4) * 4;
                    let limits = self.device.limits();
                    if bytes > MAX_ASSET_GPU_BYTES
                        || bytes > limits.max_storage_buffer_binding_size
                        || bytes > limits.max_buffer_size
                    {
                        return Err(RenderError::ResourceLimit("GPU native index slot budget"));
                    }
                    assets.indexed = assets.indexed.max(bytes);
                } else if matches!(content, Content::BrushStroke { .. }) {
                    let brush_key = if is_mask {
                        crate::scoped_mask_key(&key)
                    } else {
                        key.clone()
                    };
                    let brush = prepared.brush(self.sample_index, &brush_key)?;
                    let bytes = Self::brush_upload_bytes(brush)?;
                    let limits = self.device.limits();
                    if bytes > MAX_ASSET_GPU_BYTES
                        || bytes > limits.max_storage_buffer_binding_size
                        || bytes > limits.max_buffer_size
                    {
                        return Err(RenderError::ResourceLimit("GPU brush metadata slot budget"));
                    }
                    assets.brush = assets.brush.max(bytes);
                    assets.brush_host = assets.brush_host.max(bytes);
                } else if matches!(content, Content::GlyphField { .. }) {
                    let field_key = if is_mask {
                        crate::scoped_mask_key(&key)
                    } else {
                        key.clone()
                    };
                    let field = prepared.glyph_field(self.sample_index, &field_key)?;
                    let bytes = Self::glyph_field_upload_bytes(field)?;
                    let limits = self.device.limits();
                    if bytes > MAX_ASSET_GPU_BYTES
                        || bytes > limits.max_storage_buffer_binding_size
                        || bytes > limits.max_buffer_size
                    {
                        return Err(RenderError::ResourceLimit(
                            "GPU glyph field metadata slot budget",
                        ));
                    }
                    assets.glyph_field = assets.glyph_field.max(bytes);
                    assets.glyph_field_host = assets.glyph_field_host.max(bytes);
                }
            }
            if let Some(child) = &item.child {
                child_peak = child_peak.max(
                    self.preflight_visual(renderer, scene, prepared, child, assets, &key, false)?,
                );
            }
        }
        own.checked_add(child_peak)
            .ok_or(RenderError::ResourceLimit("GPU nested target bytes"))
    }

    fn render_visual(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        evaluated: &EvaluatedVisual<'_, FrameSample>,
        path: &str,
    ) -> Result<(), RenderError> {
        let visual = evaluated.visual;
        let frame = evaluated.frame;
        self.prepare_text_rows(evaluated, path);
        let previous = self.resources.as_mut().unwrap().backdrop_key.take();
        let mut snapshot = self.backdrop_candidate(prepared, evaluated, path)?;
        let allow_filters = self.fuse_effects();
        let target = self.resources.as_mut().unwrap();
        let old = target.history.take();
        if path == "root" && !target.compact && !target.strict_output {
            target.history = damage::History::capture(
                prepared,
                evaluated,
                snapshot,
                self.sample_index,
                allow_filters,
            );
        }
        let damage = target
            .history
            .as_ref()
            .filter(|_| snapshot.is_none_or(|(_, key)| previous == Some(key)))
            .zip(old.as_ref())
            .and_then(|(now, before)| now.changed(before));
        // Only a single-sample root can inherit the prior encoded pixels. A
        // dither change alters even unchanged ink and requires full resolve.
        let dither = scene
            .output
            .as_ref()
            .is_some_and(|out| out.dither.is_some());
        target.resolve_region =
            damage.filter(|_| !prepared.is_temporal() && target.resolved_dither == dither);
        target.resolved_dither = dither;
        let mut remaining = evaluated.layers.as_slice();
        if let Some((count, key)) = snapshot
            && previous == Some(key)
        {
            if let Some(rect) = damage {
                self.restore_region(visual, rect, true)?;
                self.resources.as_mut().unwrap().backdrop_key = Some(key);
            } else {
                self.copy_backdrop(key, true);
            }
            self.profile.backdrop_hits += 1;
            self.profile.backdrop_layers_reused += count as u64;
            remaining = &remaining[count..];
            snapshot = None;
        } else if let Some(rect) = damage {
            self.restore_region(visual, rect, false)?;
        } else {
            let mut clear = Parameters::new(visual.width, visual.height);
            clear.color(0, premultiply_srgb(visual.background));
            self.dispatch("clear", &clear)?;
        }
        if damage.is_some_and(|r| r.empty()) {
            self.profile.skipped_layers += remaining.len() as u64;
            return Ok(());
        }
        loop {
            // Preserve the normal batching order, including all-static frames.
            if let Some((count, key)) = snapshot
                && evaluated.layers.len() - remaining.len() == count
            {
                self.copy_backdrop(key, false);
                self.profile.backdrop_stores += 1;
                snapshot = None;
            }
            let Some((item, rest)) = remaining.split_first() else {
                break;
            };
            // Pair only adjacent independent child surfaces. The shader samples
            // the front first but retains the original source-over order.
            if self.pool_flat_children
                && path == "root"
                && !rest.is_empty()
                && self.try_visible_pages(renderer, scene, prepared, visual, [item, &rest[0]])?
            {
                remaining = &rest[1..];
                continue;
            }
            // Batch only after native sampling, projection and placement admission.
            // A shared raster pass must not bake a moving actor into the backdrop.
            let candidates = if let Some((count, _)) = snapshot {
                &remaining[..count - (evaluated.layers.len() - remaining.len())]
            } else {
                remaining
            };
            // Batches share one clip. Stop at the first item in the other
            // window, keeping the original painter order across windows.
            let damage = damage.map(|regions| {
                let index = evaluated.layers.len() - remaining.len();
                self.resources
                    .as_ref()
                    .unwrap()
                    .history
                    .as_ref()
                    .unwrap()
                    .window(index, regions)
            });
            // Stop a batch before a hidden primitive, including equal-color runs.
            let candidates = if let Some(history) = &self.resources.as_ref().unwrap().history {
                let start = evaluated.layers.len() - remaining.len();
                let limit = candidates.len().min(129);
                let run = history.hidden[start..start + limit]
                    .iter()
                    .enumerate()
                    .position(|(i, skip)| *skip || history.outside(start + i, damage))
                    .unwrap_or(limit);
                if run == 0 {
                    if history.hidden[start] {
                        self.profile.culled_layers += 1;
                    } else {
                        self.profile.skipped_layers += 1;
                    }
                    remaining = rest;
                    continue;
                }
                &candidates[..run]
            } else {
                candidates
            };
            let consumed = self.try_coverage_run(prepared, visual, candidates, path, damage)?;
            if consumed != 0 {
                self.profile.coverage_passes_saved = self
                    .profile
                    .coverage_passes_saved
                    .saturating_add((consumed - 1) as u64);
                remaining = &remaining[consumed..];
                continue;
            }
            let bounded_text = damage.is_some()
                && matches!(item.layer.content, Content::Text { .. })
                && text_rows::scratch_free(item.layer);
            if damage.is_some() && !bounded_text && !coverage_batch::incremental_filter(item.layer)
            {
                return Err(RenderError::Graph(
                    "incremental paint lost bounded coverage".into(),
                ));
            }
            remaining = rest;
            let layer = item.layer;
            // Match the graph's inactive-child rule before evaluating transforms, effects or masks.
            if matches!(layer.content, Content::Composition { .. }) && item.child.is_none() {
                continue;
            }
            let key = crate::scoped_layer_key(path, &layer.id);
            let placement = prepared.placement(self.sample_index, &key)?;
            // Match CPU transparency before image decode, child surfaces, filters and masks.
            if placement.is_empty() {
                continue;
            }
            let source_liquid = if matches!(layer.content, Content::LiquidField { .. }) {
                Some(prepared.liquid(self.sample_index, &key)?)
            } else {
                None
            };
            let mask_key = crate::scoped_mask_key(&key);
            let mask_liquid = if layer
                .mask
                .as_ref()
                .is_some_and(|mask| matches!(mask.content, Content::LiquidField { .. }))
                && placement
                    .mask
                    .is_some_and(|(_, affine)| affine.determinant().abs() >= f64::MIN_POSITIVE)
            {
                Some(prepared.liquid(self.sample_index, &mask_key)?)
            } else {
                None
            };
            let value = Evaluated {
                layer,
                transform: placement.transform,
                affine: placement.affine,
                mask: placement.mask,
                liquid: source_liquid.as_deref(),
                mask_liquid: mask_liquid.as_deref(),
            };
            if path == "root"
                && (layer.text_motion.is_some() || layer.karaoke.is_some())
                && let Some(id) = self.text_row_key(prepared, &value, &key)
                && self.blend_text_row(id, visual, &value, damage)?
            {
                continue;
            }
            if let Some(child) = &item.child {
                self.paint_composition(renderer, scene, prepared, visual, &value, child, &key)?;
                if self.pool_flat_children {
                    continue;
                }
            } else if path != "root" && self.blend_flat_text(prepared, visual, &value, &key)? {
                continue;
            } else {
                self.paint_leaf(
                    renderer,
                    scene,
                    prepared,
                    visual,
                    &value,
                    LeafPass::Source,
                    &key,
                )?;
            }
            // Glyph raster and row caches retain the full source. Only blend
            // inside the restored area to avoid double painting translucent ink.
            if let Some(rect) = damage.filter(|_| bounded_text) {
                let (w, h) = (rect.width() as u32, rect.height() as u32);
                let mut params = Parameters::content(visual, &value, false, (1, 1))?;
                params.coverage_region(rect.x0 as u32, rect.y0 as u32, w, h, [0, 0]);
                self.dispatch_region("composite_region", &params, w, h)?;
                continue;
            }
            let local_frame = layer
                .local_sample(frame)
                .ok_or_else(|| RenderError::Validation("inactive effect clock".into()))?;
            // A terminal Gaussian has finite support. Keep the full source for
            // horizontal taps, then limit the vertical and composition passes.
            if self.try_local_gaussian(prepared, visual, &value, &key, damage)? {
                continue;
            }
            if damage.is_some() {
                return Err(RenderError::Graph(
                    "incremental filter lost bounded coverage".into(),
                ));
            }
            for (effect_index, effect) in layer.effects.iter().enumerate() {
                let mut params = Parameters::content(visual, &value, false, (1, 1))?;
                self.apply_effect(
                    renderer,
                    effect,
                    crate::layer_effect_has_downstream_agx(layer, effect_index),
                    visual,
                    frame.floor(),
                    local_frame.floor(),
                    &mut params,
                    prepared.effect_palette(self.sample_index, &key, effect_index),
                )?;
            }
            if let Some(mask) = &layer.mask {
                let mask_key = crate::scoped_mask_key(&key);
                let stored = matches!(
                    mask.content,
                    Content::BrushStroke { .. } | Content::GlyphField { .. }
                );
                // Keep the masked value in storage before multiplying a second
                // fractional opacity. Metal can reassociate the two products.
                let finish_here = layer.backdrop.is_none() && value.transform.opacity == 1.0;
                let pass = if stored || !self.fuse_effects() {
                    LeafPass::Mask
                } else if !finish_here {
                    LeafPass::MaskLayer
                } else {
                    LeafPass::MaskOver
                };
                self.paint_leaf(renderer, scene, prepared, visual, &value, pass, &mask_key)?;
                if pass == LeafPass::Mask {
                    let params = Parameters::content(visual, &value, true, (1, 1))?;
                    if self.fuse_effects() && finish_here {
                        self.dispatch("stored_mask_over", &params)?;
                        self.profile.fused_mask_passes += 1;
                        continue;
                    }
                    self.dispatch("apply_mask", &params)?;
                } else {
                    self.profile.fused_mask_passes += 1;
                    if pass == LeafPass::MaskOver {
                        continue;
                    }
                }
            }
            let mut params = Parameters::content(visual, &value, false, (1, 1))?;
            if let Some(glass) = &layer.backdrop {
                // Snapshot after mask paint: both operations reuse scratch_a, in a deliberate order.
                self.dispatch("snapshot_backdrop", &params)?;
                if glass.sigma > 0.0 {
                    params.gaussian(glass.sigma)?;
                    self.dispatch("scratch_blur_horizontal", &params)?;
                    self.dispatch("scratch_blur_vertical", &params)?;
                }
                params.color(112, premultiply_srgb(glass.tint));
                if let Some(refraction) = &glass.refraction {
                    params.displacement(
                        refraction.amplitude_px,
                        refraction.cell_size_px,
                        refraction.edge,
                    );
                    params.field(
                        visual.seed ^ refraction.seed,
                        refraction.clock.tick(
                            frame.floor(),
                            local_frame.floor(),
                            refraction.hold_frames,
                        ),
                    );
                }
                self.dispatch("backdrop_composite", &params)?;
            } else {
                self.dispatch("composite", &params)?;
            }
        }
        if path != "root"
            && let Some(canvas) = visual.pixel_canvas
        {
            let palette = prepared
                .owner_palette(self.sample_index, path)
                .ok_or_else(|| RenderError::Graph("missing nested pixel palette".into()))?;
            self.upload_palette(palette)?;
            let mut params = Parameters::new(visual.width, visual.height);
            params.grid(canvas.cell_px, [0, 0], SampleEdge::Clamp);
            params.palette(palette, Some(canvas.alpha_threshold));
            // Neighbor grid reads observe an immutable completed owner, never concurrent writes.
            self.dispatch("snapshot_backdrop", &params)?;
            self.dispatch("owner_pixel_canvas", &params)?;
        }
        Ok(())
    }

    fn fuse_effects(&self) -> bool {
        #[cfg(test)]
        if self.separate_mask_effects {
            return false;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_effect(
        &mut self,
        renderer: &Renderer,
        effect: &Effect,
        hdr_downstream: bool,
        visual: VisualView<'_>,
        owner: u64,
        local: u64,
        params: &mut Parameters,
        palette: Option<&PreparedPalette>,
    ) -> Result<(), RenderError> {
        match effect {
            Effect::Blur { sigma } | Effect::Glow { sigma, .. } => {
                if *sigma == 0.0 {
                    return Ok(());
                }
                params.gaussian(*sigma)?;
                if let Effect::Glow {
                    color, intensity, ..
                } = effect
                {
                    params.color(112, premultiply_srgb(*color));
                    params.f32(108, *intensity as f32);
                }
                self.dispatch("blur_horizontal", params)?;
                if self.fuse_effects() {
                    // Glow still needs the original centre pixel until the vertical pass.
                    if matches!(effect, Effect::Glow { .. }) {
                        self.dispatch("glow_to_layer", params)?;
                        self.profile.direct_glow_passes += 1;
                    } else {
                        self.dispatch("blur_to_layer", params)?;
                        self.profile.direct_blur_passes += 1;
                    }
                    return Ok(());
                }
                self.dispatch("blur_vertical", params)?;
                self.dispatch(
                    if matches!(effect, Effect::Blur { .. }) {
                        "blur_commit"
                    } else {
                        "glow"
                    },
                    params,
                )?;
            }
            Effect::DropShadow {
                offset,
                sigma,
                color,
            } => {
                if color[3] == 0.0 {
                    return Ok(());
                }
                params.color(112, premultiply_srgb(*color));
                params.color(FX_BASE + 16, [offset[0] as f32, offset[1] as f32, 0.0, 0.0]);
                if *sigma > 0.0 {
                    params.gaussian(*sigma)?;
                    self.dispatch("blur_horizontal", params)?;
                    self.dispatch("blur_vertical", params)?;
                } else {
                    // Offset samples must read a stable snapshot even when no blur is requested.
                    self.dispatch("copy_layer_b", params)?;
                }
                self.dispatch("drop_shadow", params)?;
            }
            Effect::Bloom {
                threshold,
                knee,
                sigma,
                intensity,
            } => {
                if *intensity == 0.0 {
                    return Ok(());
                }
                params.color(
                    FX_BASE + 16,
                    [
                        crate::fx::bloom_scalar(*threshold),
                        crate::fx::bloom_scalar(*knee),
                        *intensity as f32,
                        if hdr_downstream { 1.0 } else { 0.0 },
                    ],
                );
                self.dispatch("bloom_extract", params)?;
                if *sigma > 0.0 {
                    params.gaussian(*sigma)?;
                    self.dispatch("scratch_blur_horizontal", params)?;
                    self.dispatch("scratch_blur_vertical", params)?;
                }
                self.dispatch("bloom_composite", params)?;
            }
            Effect::Grain {
                amount,
                seed,
                chromatic,
                ..
            } => {
                if *amount == 0.0 {
                    return Ok(());
                }
                params.field(visual.seed ^ seed, effect.tick(owner, local).unwrap());
                params.f32(FX_BASE + 16, *amount as f32);
                params.u32(FX_BASE + 32, u32::from(*chromatic));
                self.dispatch("grain", params)?;
            }
            Effect::Displacement {
                amplitude_px,
                cell_size_px,
                seed,
                edge,
                ..
            } => {
                if *amplitude_px == [0.0, 0.0] {
                    return Ok(());
                }
                params.field(visual.seed ^ seed, effect.tick(owner, local).unwrap());
                params.displacement(*amplitude_px, *cell_size_px, *edge);
                self.dispatch("copy_layer_a", params)?;
                self.dispatch("displacement", params)?;
            }
            Effect::Kernel {
                kernel,
                parameters,
                seed,
                ..
            } => {
                self.apply_kernel(
                    renderer,
                    kernel,
                    parameters,
                    visual,
                    visual.seed ^ seed,
                    effect.tick(owner, local).unwrap(),
                )?;
            }
            Effect::PixelGrid {
                cell_px,
                origin_px,
                edge,
            } => {
                if *cell_px != [1, 1] {
                    params.grid(*cell_px, *origin_px, *edge);
                    self.dispatch("copy_layer_a", params)?;
                    self.dispatch("pixel_grid", params)?;
                }
            }
            Effect::PaletteQuantize { alpha, .. } => {
                let palette =
                    palette.ok_or_else(|| RenderError::Graph("missing effect palette".into()))?;
                self.upload_palette(palette)?;
                params.palette(
                    palette,
                    match alpha {
                        PaletteAlpha::Preserve => None,
                        PaletteAlpha::Binary { threshold } => Some(*threshold),
                    },
                );
                self.dispatch("palette_quantize", params)?;
            }
            Effect::AlphaOutline {
                radius_px,
                threshold,
                color,
                placement,
            } => {
                if *radius_px != 0 && color[3] != 0.0 {
                    params.color(112, premultiply_srgb(*color));
                    params.f32(PIXEL_BASE + 32, *threshold);
                    params.f32(PIXEL_BASE + 36, f32::from(*radius_px));
                    params.f32(
                        PIXEL_BASE + 40,
                        match placement {
                            OutlinePlacement::Outside => 0.0,
                            OutlinePlacement::Inside => 1.0,
                            OutlinePlacement::Both => 2.0,
                        },
                    );
                    self.dispatch("copy_layer_a", params)?;
                    self.dispatch("alpha_outline", params)?;
                }
            }
        }
        Ok(())
    }

    fn apply_kernel(
        &mut self,
        renderer: &Renderer,
        id: &str,
        parameters: &[f32],
        visual: VisualView<'_>,
        seed: u64,
        tick: u64,
    ) -> Result<(), RenderError> {
        let registered = renderer
            .inputs
            .kernels
            .get(id)
            .ok_or_else(|| RenderError::Kernel(format!("unknown trusted kernel ID {id}")))?;
        registered.validate_parameters(parameters)?;
        let fingerprint = registered.fingerprint();
        if !self.kernels.contains_key(&fingerprint) {
            if self.kernels.len() >= 32 {
                return Err(RenderError::ResourceLimit(
                    "trusted GPU kernel pipeline count",
                ));
            }
            let kernel = crate::kernels_gpu::GpuKernel::new(&self.device, registered)?;
            let retained = self
                .kernels
                .values()
                .fold(kernel.retained_bytes(), |total, entry| {
                    total.saturating_add(entry.retained_bytes())
                });
            if retained > 32 * (65_536 + 8_192) {
                return Err(RenderError::ResourceLimit(
                    "trusted GPU kernel metadata bytes",
                ));
            }
            self.kernels.insert(fingerprint, kernel);
        }
        let context = crate::kernels::KernelContext {
            width: visual.width,
            height: visual.height,
            seed,
            tick: if registered.spec().time_dependent {
                tick
            } else {
                0
            },
        };
        // A read-only snapshot prevents custom neighboring reads from racing the output writes.
        self.dispatch(
            "copy_layer_a",
            &Parameters::new(visual.width, visual.height),
        )?;
        self.admit_small_upload(96)?;
        let resources = self.resources.as_ref().unwrap();
        let mut pending = self.pending_encoder.borrow_mut();
        let encoder = pending.get_or_insert_with(|| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("rve-batched-frame"),
                })
        });
        self.kernels[&fingerprint].encode(
            &self.device,
            encoder,
            &resources.scratch_a,
            &resources.layer,
            &context,
            parameters,
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_composition(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        value: &Evaluated<'_>,
        child: &EvaluatedVisual<'_, FrameSample>,
        key: &str,
    ) -> Result<(), RenderError> {
        let raster = prepared.raster(self.sample_index, key);
        let mut region = [0, 0, visual.width, visual.height];
        let a = value.affine;
        // For unit translations, use the same rounded offset as the GPU and
        // keep a guard texel for fractional coverage. Strict maps own raster_x.
        if self.pool_flat_children
            && raster.is_none_or(|r| r.strict.is_none())
            && a.a == 1.
            && a.b == 0.
            && a.c == 0.
            && a.d == 1.
            && a.x.abs() < 65536.
            && a.y.abs() < 65536.
        {
            let axis = |offset: f64, size: u32, limit: u32| {
                let start = offset as f32;
                let lo = ((start.floor() - 1.) as u32).min(limit);
                let hi = ((start.ceil() + size as f32 + 1.) as u32).min(limit);
                (lo, hi.saturating_sub(lo))
            };
            let (x, w) = axis(a.x, child.visual.width, visual.width);
            let (y, h) = axis(a.y, child.visual.height, visual.height);
            region = [x, y, w, h];
        }
        let [x, y, w, h] = region;
        let clipped = w != visual.width || h != visual.height;
        if self.pool_flat_children {
            let area = u64::from(w) * u64::from(h);
            self.profile.fused_child_pixels += area;
            self.profile.clipped_child_pixels +=
                u64::from(visual.width) * u64::from(visual.height) - area;
            if area == 0 {
                return Ok(());
            }
        }
        let blend = |gpu: &Self, params: &mut Parameters, asset: &wgpu::Buffer| {
            if clipped {
                params.coverage_region(x, y, w, h, [0, 0]);
                let bindings = gpu.bindings(gpu.resources.as_ref().unwrap(), asset);
                gpu.dispatch_bindings_size("paint_over_region", params, &bindings, w, h)
            } else {
                gpu.dispatch_with_asset(
                    if gpu.pool_flat_children {
                        "paint_over"
                    } else {
                        "paint"
                    },
                    params,
                    asset,
                )
            }
        };
        if let Some(snapshot) = self.held_children.iter().find(|s| s.ready && s.key == key) {
            // Source pixels are invariant. Recompute the parent's transform,
            // filtering and compositing for each individual shutter sample.
            let mut params = Parameters::content(
                visual,
                value,
                false,
                (child.visual.width, child.visual.height),
            )?;
            params.raster(prepared.raster(self.sample_index, key));
            // Keep the native extent and inverse for filtering. Only storage
            // addresses are rebased to the packed exposure window.
            if let Some(window) = snapshot.window {
                for (i, value) in window.into_iter().enumerate() {
                    params.u32(ASSET_WINDOW_BASE + i * 4, value);
                }
            }
            blend(self, &mut params, &snapshot.buffer)?;
            self.profile.held_child_reuses += 1;
            return Ok(());
        }
        let (target, rendered) = self.draw_child_target(renderer, scene, prepared, child, key)?;
        let painted = rendered.and_then(|()| {
            self.save_held_child(key, &target);
            let mut params =
                Parameters::content(visual, value, false, (target.width, target.height))?;
            params.raster(prepared.raster(self.sample_index, key));
            // The sampled source is the child's float accumulator itself: no encode, map or upload.
            blend(self, &mut params, &target.accumulator)?;
            self.flush_pending_encoder();
            Ok(())
        });
        if self.pool_flat_children {
            // Ordered queue submissions protect the previous parent read. Keep
            // this allocation charged to the live budget through the next admission.
            self.spare_child = Some(target);
            return painted;
        }
        // Finish uses before releasing this temporary pool and returning its bytes to the shared budget.
        let completed = self
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(30)),
            })
            .map_err(gpu_error);
        self.live_target_bytes -= target.owned_bytes;
        drop(target);
        painted.and(completed.map(|_| ()))
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_leaf(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        value: &Evaluated<'_>,
        pass: LeafPass,
        key: &str,
    ) -> Result<(), RenderError> {
        let mask = pass != LeafPass::Source;
        let entry = match pass {
            LeafPass::Source => "paint",
            LeafPass::Mask => "paint_mask",
            LeafPass::MaskLayer => "paint_mask_layer",
            LeafPass::MaskOver => "paint_mask_over",
        };
        let (content, _, affine) = value.source(mask)?;
        if affine.determinant().abs() < f64::MIN_POSITIVE {
            // The trusted paint kernel writes zero for the singular flag, without sampling stale coverage.
            let params = Parameters::content(visual, value, mask, (1, 1))?;
            self.dispatch(entry, &params)?;
            return Ok(());
        }
        if !mask && (value.layer.text_motion.is_some() || value.layer.karaoke.is_some()) {
            return self.paint_shaped_text(prepared, visual, value, key);
        }
        let size = match content {
            Content::Scene3dTextured { .. } | Content::Scene3dAsset(_)
                if matches!(content, Content::Scene3dTextured { .. })
                    || prepared.native3d_scope(self.sample_index, key)?.is_some() =>
            {
                let scope = prepared.native3d_scope(self.sample_index, key)?;
                let (width, height, textures) = match content {
                    Content::Scene3dTextured { scene, textures } => {
                        (scene.width, scene.height, textures.as_ref())
                    }
                    Content::Scene3dAsset(model) => (
                        model.width,
                        model.height,
                        scope
                            .ok_or_else(|| {
                                RenderError::Graph("missing model texture scope".into())
                            })?
                            .bindings
                            .as_ref(),
                    ),
                    _ => return Err(RenderError::Graph("invalid native texture content".into())),
                };
                let texture_inputs: &dyn crate::inputs::NativeTextureInputs = scope.map_or(
                    &renderer.inputs as &dyn crate::inputs::NativeTextureInputs,
                    |scope| scope,
                );
                let native = self
                    .native3d
                    .as_ref()
                    .ok_or_else(|| RenderError::Graph("missing native 3D GPU pipelines".into()))?;
                #[cfg(all(
                    feature = "experimental-native3d-mip-gpu",
                    not(feature = "gpu-canonical-raster")
                ))]
                {
                    // Drain prior work and retain the upload lease through this submission.
                    self.finish_submissions()?;
                    let owner = prepared.native3d_filtered_gpu(self.sample_index, key)?;
                    let metadata_bytes = (128 * 1024 * 1024_u64)
                        .saturating_sub(prepared.metadata_bytes() as u64)
                        .checked_add(owner.retained_bytes())
                        .ok_or(RenderError::ResourceLimit("filtered GPU draw metadata"))?;
                    let (pending, _) = owner.encode_gpu_filtered(
                        crate::scene3d::prepared_texture::GpuOwnerRequest3d {
                            device: &self.device,
                            adapter: &self.adapter,
                            native,
                            bindings: textures,
                            inputs: texture_inputs,
                            gpu_bytes: prepared.native3d_gpu_peak(),
                            metadata_bytes,
                            work: 1_000_000_000,
                        },
                    )?;
                    // A timeout keeps the same submission alive; never expose unverified pixels.
                    let mut submitted = pending.submit(&self.device, &self.queue);
                    loop {
                        match submitted.poll(&self.device, Duration::from_secs(30)) {
                            Ok(true) => break,
                            Ok(false) => continue,
                            Err(e) => {
                                return Err(RenderError::Gpu(format!(
                                    "filtered GPU status: {e:?}"
                                )));
                            }
                        }
                    }
                    let verified = submitted.into_verified().map_err(|_| {
                        RenderError::Gpu("filtered GPU status was not verified".into())
                    })?;
                    let mut params = Parameters::content(visual, value, mask, (width, height))?;
                    params.raster(prepared.raster(self.sample_index, key));
                    self.dispatch_with_asset(entry, &params, verified.frame().output())?;
                    self.finish_submissions()?;
                    drop(verified);
                    return Ok(());
                }
                #[cfg(not(all(
                    feature = "experimental-native3d-mip-gpu",
                    not(feature = "gpu-canonical-raster")
                )))]
                let owner = prepared.native3d_texture(self.sample_index, key)?;
                let hdr_3d = crate::layer_wants_hdr_3d(value.layer, mask);
                #[cfg(not(all(
                    feature = "experimental-native3d-mip-gpu",
                    not(feature = "gpu-canonical-raster")
                )))]
                {
                    if !self.in_flight_3d.borrow().is_empty() {
                        self.finish_submissions()?;
                    } else {
                        self.flush_pending_encoder();
                    }
                    let encoded = native
                        .encode_textured_hdr(
                            &self.device,
                            Some(&self.queue),
                            &self.adapter,
                            crate::scene3d::gpu_texture_resources::GpuTextureSources3d {
                                prepared: owner.geometry(),
                                bindings: textures,
                                textures: owner.textures(),
                                inputs: texture_inputs,
                            },
                            crate::scene3d::gpu::GpuHeadroom3d {
                                owned_bytes: prepared.native3d_gpu_peak(),
                                metadata_bytes: (128 * 1024 * 1024_u64)
                                    .saturating_sub(prepared.metadata_bytes() as u64),
                            },
                            // Aggregate preflight has already charged every exposure visit.
                            1_000_000_000,
                            hdr_3d,
                        )
                        .map_err(|cause| RenderError::Gpu(cause.to_string()))?;
                    self.queue.submit([encoded.commands]);
                    let mut params = Parameters::content(visual, value, mask, (width, height))?;
                    params.raster(prepared.raster(self.sample_index, key));
                    self.dispatch_with_asset(entry, &params, encoded.viewport.output())?;
                    // Keep the viewport alive until end-of-frame readback finishes without mid-frame stall.
                    self.in_flight_3d
                        .borrow_mut()
                        .push(InFlightViewport3d::Textured(Box::new(encoded.viewport)));
                    return Ok(());
                }
            }
            Content::Scene3d { .. } | Content::Scene3dAsset(_) => {
                let (native_width, native_height) = match content {
                    Content::Scene3d { scene } => (scene.width, scene.height),
                    Content::Scene3dAsset(model) => (model.width, model.height),
                    _ => return Err(RenderError::Graph("invalid native 3D content".into())),
                };
                // Only drain if another 3D viewport is already in flight in the same frame.
                if !self.in_flight_3d.borrow().is_empty() {
                    self.finish_submissions()?;
                } else {
                    self.flush_pending_encoder();
                }
                let native = self
                    .native3d
                    .as_ref()
                    .ok_or_else(|| RenderError::Graph("missing native 3D GPU pipelines".into()))?;
                let native_plan = prepared.native3d(self.sample_index, key)?;
                let hdr_3d = crate::layer_wants_hdr_3d(value.layer, mask);
                let encoded = native
                    .encode_prepared_with_bands_hdr(
                        &self.device,
                        Some(&self.queue),
                        native_plan,
                        crate::scene3d::gpu::GpuHeadroom3d {
                            owned_bytes: prepared.native3d_gpu_peak(),
                            metadata_bytes: (128 * 1024 * 1024_u64)
                                .saturating_sub(prepared.metadata_bytes() as u64),
                        },
                        prepared.native3d_gpu_bands(),
                        prepared.native3d_gpu_empty_cull(),
                        hdr_3d,
                    )
                    .map_err(|cause| RenderError::Gpu(cause.to_string()))?;
                self.queue.submit([encoded.commands]);
                let mut params =
                    Parameters::content(visual, value, mask, (native_width, native_height))?;
                params.raster(prepared.raster(self.sample_index, key));
                self.dispatch_with_asset(entry, &params, encoded.viewport.output())?;
                // Keep the viewport alive until end-of-frame readback completes; avoids mid-frame GPU stall.
                self.in_flight_3d
                    .borrow_mut()
                    .push(InFlightViewport3d::Plain(encoded.viewport));
                return Ok(());
            }
            Content::GlyphField { .. } => {
                let field = prepared.glyph_field(self.sample_index, key)?;
                self.upload_glyph_field(field)?;
                let params = Parameters::content(visual, value, mask, (1, 1))?;
                return self.paint_glyph_field(&params, mask);
            }
            Content::BrushStroke { .. } => {
                let brush = prepared.brush(self.sample_index, key)?;
                self.upload_brush(brush)?;
                let params = Parameters::content(visual, value, mask, (1, 1))?;
                return self.paint_brush(&params, mask);
            }
            Content::Svg { .. } | Content::Image { .. } | Content::ImageRegion { .. } => {
                // Recheck after preflight: earlier layers may have reclaimed this slot.
                if let Some(idx) = self.resident_static_index(content)? {
                    self.bind_static(idx)
                } else {
                    let decoded = renderer.asset_cache.get(scene, content, &renderer.inputs)?;
                    self.upload_asset(&decoded)?;
                    (decoded.width, decoded.height)
                }
            }
            Content::VideoClip { asset, .. } => {
                let snapshot = prepared.clip_frame(self.sample_index, key).ok_or_else(|| {
                    RenderError::Clip("missing snapshot for visible clip layer".into())
                })?;
                let linear = crate::paint::linear_image_from_clip_snapshot(
                    asset,
                    snapshot,
                    MAX_ASSET_GPU_BYTES as usize,
                )?;
                self.upload_asset(&linear)?;
                (linear.width, linear.height)
            }
            Content::IndexedImage { asset, .. } => {
                let raster = prepared
                    .raster(self.sample_index, key)
                    .ok_or_else(|| RenderError::Graph("missing indexed paint plan".into()))?;
                let image = raster
                    .indexed
                    .as_ref()
                    .ok_or_else(|| RenderError::Graph("missing native indexed image".into()))?;
                let palette = raster
                    .palette
                    .as_ref()
                    .ok_or_else(|| RenderError::Graph("missing indexed palette".into()))?;
                self.upload_indices(asset, image)?;
                self.upload_palette(palette)?;
                (image.width, image.height)
            }
            Content::Composition { .. } => {
                return Err(RenderError::Graph(
                    "composition is not an inline mask source".into(),
                ));
            }
            Content::LiquidField { .. } => (1, 1),
            _ => {
                self.raster_coverage(prepared, visual, content, affine, key)?;
                (1, 1)
            }
        };
        let mut params = Parameters::content(visual, value, mask, size)?;
        params.raster(prepared.raster(self.sample_index, key));
        if matches!(content, Content::ImageRegion { .. }) {
            let raster = prepared
                .raster(self.sample_index, key)
                .ok_or_else(|| RenderError::Graph("missing image region raster plan".into()))?;
            params.image_region(
                raster,
                affine,
                if mask {
                    None
                } else {
                    value.layer.gradient.as_ref()
                },
            )?;
        }
        self.dispatch(entry, &params)?;
        Ok(())
    }

    fn paint_shaped_text(
        &mut self,
        prepared_frame: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        value: &Evaluated<'_>,
        key: &str,
    ) -> Result<(), RenderError> {
        let prepared = prepared_frame.prepared_text(self.sample_index, key)?;
        // One reusable float layer accumulates ordered cluster paints; no per-word target survives.
        self.dispatch("clear_layer", &Parameters::new(visual.width, visual.height))?;
        let row_key = self.text_row_key(prepared_frame, value, key);
        let (mut top, mut bottom) = (visual.height, 0);
        for draw in &prepared.draws {
            let affine = crate::text_plan::compose_affines(value.affine, draw.affine);
            if affine.determinant().abs() < f64::MIN_POSITIVE || draw.color[3] <= 0.0 {
                continue;
            }
            affine.raster_transform()?;
            inverse(affine)?;
            let (bounds, _) = crate::cluster_coverage_bounds(
                &prepared.layout,
                draw.cluster,
                affine,
                visual.width,
                visual.height,
            );
            if bounds[1] <= bounds[0] || bounds[3] <= bounds[2] {
                continue;
            }
            let bx = bounds[0];
            let by = bounds[2];
            let bw = bounds[1] - bx;
            let bh = bounds[3] - by;
            top = top.min(by);
            bottom = bottom.max(bounds[3]);
            self.raster_text_cluster_cropped(
                &prepared.layout,
                draw.cluster,
                affine,
                bx,
                by,
                bw,
                bh,
            )?;
            // The inverse stays owner-local so moved glyphs pass through the stationary layer gradient.
            let mut params = Parameters::content(visual, value, false, (1, 1))?;
            params.color(0, draw.color);
            params.coverage_region(bx, by, bw, bh, [0, 0]);
            self.dispatch_region("paint_text_cluster", &params, bw, bh)?;
        }
        if let Some(id) = row_key
            && top < bottom
        {
            self.store_text_row(id, top, bottom);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn raster_text_cluster_cropped(
        &mut self,
        layout: &crate::text_layout::TextLayoutSnapshot,
        cluster: usize,
        affine: Affine,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<(), RenderError> {
        self.reset_vector_scene();
        let matrix = VectorAffine::new([
            affine.a,
            affine.b,
            affine.c,
            affine.d,
            affine.x - f64::from(x),
            affine.y - f64::from(y),
        ]);
        for index in &layout.clusters[cluster].glyph_indices {
            let Some(glyph) = layout.glyphs[*index].bitmap.as_ref() else {
                continue;
            };
            if glyph.width > 0 && glyph.height > 0 {
                // Only neutral admitted font masks are uploaded; Vello transforms and combines them on GPU.
                self.append_glyph(glyph, matrix);
            }
        }
        // Transparent base overwrites the cropped coverage region, including vacated glyph pixels.
        self.render_vector_coverage_size(width, height)
    }

    #[allow(clippy::too_many_arguments)]
    fn raster_coverage(
        &mut self,
        prepared_frame: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        content: &Content,
        affine: Affine,
        key: &str,
    ) -> Result<(), RenderError> {
        self.reset_vector_scene();
        if affine.determinant().abs() >= f64::MIN_POSITIVE {
            let matrix =
                VectorAffine::new([affine.a, affine.b, affine.c, affine.d, affine.x, affine.y]);
            let white = vello::peniko::Color::from_rgb8(255, 255, 255);
            match content {
                Content::Vector { .. } => {
                    let prepared = prepared_frame.vector(self.sample_index, key)?;
                    let fills = prepared.gpu_fills.as_ref().ok_or_else(|| {
                        RenderError::Graph("missing admitted normalized vector coverage".into())
                    })?;
                    for fill in fills {
                        let path = coverage_batch::fill_path(fill);
                        // Disjoint geometry applies the original winding rule before pixel integration.
                        // Vello still rasterizes the normalized paths; no CPU coverage image is uploaded.
                        self.vector_scene.fill(
                            Fill::NonZero,
                            VectorAffine::IDENTITY,
                            white,
                            None,
                            &path,
                        );
                    }
                }
                Content::Rect { .. } | Content::Circle { .. } => {
                    let path = coverage_batch::primitive(content, affine)?;
                    self.vector_scene.fill(
                        Fill::NonZero,
                        VectorAffine::IDENTITY,
                        white,
                        None,
                        &path,
                    );
                }
                Content::Particles { .. } => {
                    let mut path = BezPath::new();
                    for &(a, b) in prepared_frame
                        .particle_boundary(self.sample_index, key)?
                        .iter()
                    {
                        // Signed fans from the true union boundary cancel internal edges, including holes.
                        path.move_to((0.0, 0.0));
                        path.line_to(a);
                        path.line_to(b);
                        path.close_path();
                    }
                    // Vello rasterizes vector geometry; no CPU coverage image is uploaded.
                    self.vector_scene.fill(
                        Fill::NonZero,
                        VectorAffine::IDENTITY,
                        white,
                        None,
                        &path,
                    );
                }
                Content::Text { .. } => {
                    if let Some(canvas) = prepared_frame.canvas_text(self.sample_index, key) {
                        let local = crate::text_plan::compose_affines(affine, canvas.affine);
                        let local_matrix = VectorAffine::new([
                            local.a, local.b, local.c, local.d, local.x, local.y,
                        ]);
                        // All glyphs share one neutral coverage pass; color is applied once later.
                        for glyph in &canvas.layout.glyphs {
                            if let Some(bitmap) = &glyph.bitmap
                                && bitmap.width > 0
                                && bitmap.height > 0
                            {
                                self.append_glyph(bitmap, local_matrix);
                            }
                        }
                    } else {
                        let glyphs = prepared_frame.legacy_text(self.sample_index, key)?;
                        for glyph in glyphs
                            .iter()
                            .filter(|glyph| glyph.width > 0 && glyph.height > 0)
                        {
                            // Stable image IDs share COSMIC masks; coverage stays on the GPU.
                            self.append_glyph(glyph, matrix);
                        }
                    }
                }
                _ => {
                    return Err(RenderError::Graph(
                        "asset passed to vector coverage".to_owned(),
                    ));
                }
            }
        }
        self.render_vector_coverage(visual)
    }

    fn render_vector_coverage(&mut self, visual: VisualView<'_>) -> Result<(), RenderError> {
        self.render_vector_coverage_size(visual.width, visual.height)
    }

    fn render_vector_coverage_size(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        // Flush any queued compute passes that read the prior coverage texture before Vello overwrites it.
        self.flush_pending_encoder();
        let result = self
            .vector
            .render_to_texture(
                &self.device,
                &self.queue,
                &self.vector_scene,
                &self.resources.as_ref().unwrap().coverage,
                &vello::RenderParams {
                    base_color: vello::peniko::Color::from_rgba8(0, 0, 0, 0),
                    width,
                    height,
                    antialiasing_method: vello::AaConfig::Area,
                },
            )
            .map_err(gpu_error);
        if !self.coverage_uses_images || result.is_err() {
            // Vello 0.11 solid-only resolves shrink its GPU atlas without dirtying cached images.
            // Forget residency so the next image use reuploads its admitted neutral font pixels.
            self.resident_glyph_images.clear();
        }
        result
    }

    fn reset_vector_scene(&mut self) {
        self.vector_scene.reset();
        self.coverage_uses_images = false;
    }

    fn append_glyph(&mut self, glyph: &crate::GlyphBitmap, matrix: VectorAffine) {
        let image = glyph_image(glyph);
        let id = image.data.id();
        if !self.resident_glyph_images.contains(&id) {
            // The public dirty hook updates Vello's normal image cache too, as pinned source proves.
            self.vector.mark_override_image_dirty(image);
            if self.resident_glyph_images.len() < MAX_TRACKED_GLYPH_IMAGES {
                self.resident_glyph_images.insert(id);
            }
            // A full bounded set only causes additional uploads; it never suppresses a necessary one.
        }
        self.vector_scene.draw_image(
            image,
            matrix * VectorAffine::translate((glyph.x - 1.0, glyph.y - 1.0)),
        );
        self.coverage_uses_images = true;
    }

    fn dispatch(&self, entry: &str, params: &Parameters) -> Result<(), RenderError> {
        if entry == "encode" {
            // Existing internal numeric tests use the ordinary encode entry directly.
            return self.dispatch_resolve(params, false);
        }
        // Bind the window alongside the actual buffer, including low-level paint callers.
        // Explicit viewport/composition bindings bypass this cached-image path.
        if matches!(
            entry,
            "paint" | "paint_mask" | "paint_mask_over" | "paint_mask_layer"
        ) && let Some(asset) = self
            .active_static_asset
            .and_then(|idx| self.static_assets.get(idx))
            && asset.bytes < asset.full_bytes()
        {
            let mut cropped = Parameters {
                bytes: params.bytes,
            };
            for (i, value) in asset.window.iter().enumerate() {
                cropped.u32(ASSET_WINDOW_BASE + i * 4, *value);
            }
            return self.dispatch_with_asset(entry, &cropped, &asset.buffer);
        }
        self.dispatch_with_asset(entry, params, self.current_asset_buffer())
    }

    fn encode_resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        params: &Parameters,
        strict: bool,
        region: Option<damage::Regions>,
    ) -> Result<(), RenderError> {
        let resources = self.resources.as_ref().expect("root resources exist");
        if resources.strict_output != strict {
            return Err(RenderError::Graph(
                "root output format does not match resolve pipeline".into(),
            ));
        }
        let mut window;
        let (params, [width, height]) = if let Some(regions) = region {
            window = Parameters {
                bytes: params.bytes,
            };
            let dims = regions.pack(&mut window);
            (&window, dims)
        } else {
            (params, [resources.width, resources.height])
        };
        if width == 0 || height == 0 {
            return Ok(());
        }
        let layout = if strict {
            &self.strict_layout
        } else {
            &self.encode_layout
        };
        let pipeline = if strict {
            &self.strict_pipeline
        } else {
            &self.encode_pipeline
        };
        let bindings = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-final-root-resolve-bindings"),
            layout,
            entries: &[
                buffer_binding(1, &resources.accumulator),
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&resources.output_view),
                },
                buffer_binding(7, &resources.uniform),
                buffer_binding(8, &self.palette),
            ],
        });
        self.admit_small_upload(PARAMETER_BYTES as u64)?;
        self.queue
            .write_buffer(&resources.uniform, 0, &params.bytes);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("rve-final-root-resolve"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        Ok(())
    }

    fn dispatch_resolve(&self, params: &Parameters, strict: bool) -> Result<(), RenderError> {
        self.flush_pending_encoder();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rve-final-root-resolve"),
            });
        self.encode_resolve(&mut encoder, params, strict, None)?;
        self.queue.submit([encoder.finish()]);
        Ok(())
    }

    /// Coalesce batched compute passes, final root resolve, and texture-to-staging copy into a
    /// single queue submission, avoiding cross-submission synchronization bubbles on every frame.
    fn dispatch_resolve_and_readback(
        &mut self,
        params: &Parameters,
        strict: bool,
        mode: DeliveryMode,
        deferred: bool,
    ) -> Result<Option<crate::VideoOutput>, RenderError> {
        let target = self.resources.as_ref().unwrap();
        let region = target.resolve_region;
        if let Some(regions) = region {
            self.profile.reused_output_pixels +=
                u64::from(target.width) * u64::from(target.height) - regions.pixels();
        }
        #[cfg(target_os = "macos")]
        let repeat = mode == DeliveryMode::Continuation
            && target.last_native
            && deferred
            && !strict
            && target.history.is_some()
            && region.is_some_and(|r| r.empty());
        #[cfg(target_os = "macos")]
        {
            // Only the immediately preceding native delivery can be repeated.
            // A fallback, target replacement or rejected draw breaks the chain.
            self.resources.as_mut().unwrap().last_native = repeat;
            if repeat {
                // Preserve ordering of any queued work without allocating a new surface.
                self.flush_pending_encoder();
                return Ok(None);
            }
        }
        let mut encoder = self.pending_encoder.borrow_mut().take().unwrap_or_else(|| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("rve-resolve-and-readback"),
                })
        });
        self.uniform_slot.set(0);
        self.encode_resolve(&mut encoder, params, strict, region)?;
        #[cfg(target_os = "macos")]
        if matches!(mode, DeliveryMode::Native | DeliveryMode::Continuation)
            && !strict
            && let Some(output) = self.encode_nv12(&mut encoder)?
        {
            // The native writer waits for this specific flat frame before append.
            let output = self.submit_video_surface(output, encoder, deferred)?;
            // Native delivery has already drained outstanding host tickets.
            self.resources.as_mut().unwrap().staging = None;
            self.in_flight_3d.borrow_mut().clear();
            self.profile.native_nv12_frames += 1;
            self.resources.as_mut().unwrap().last_native = true;
            return Ok(Some(crate::VideoOutput::Native(output)));
        }
        self.readback_count += 1;
        let planar = mode == DeliveryMode::Planar && !strict && self.reserve_planar();
        self.select_slot(deferred, planar);
        let update = if planar {
            Some(self.encode_planar(&mut encoder)?)
        } else {
            self.planar = None;
            self.encode_staging_copy(&mut encoder);
            None
        };
        let submission = self.queue.submit([encoder.finish()]);
        let frame = self.map_output(submission, deferred, update)?;
        self.in_flight_3d.borrow_mut().clear();
        Ok(Some(frame))
    }

    fn dispatch_region(
        &self,
        entry: &str,
        params: &Parameters,
        width: u32,
        height: u32,
    ) -> Result<(), RenderError> {
        let resources = self.resources.as_ref().unwrap();
        let bindings = self.bindings(resources, self.current_asset_buffer());
        self.dispatch_bindings_size(entry, params, &bindings, width, height)
    }

    fn dispatch_with_asset(
        &self,
        entry: &str,
        params: &Parameters,
        asset: &wgpu::Buffer,
    ) -> Result<(), RenderError> {
        let resources = self.resources.as_ref().unwrap();
        let bindings = self.bindings(resources, asset);
        self.dispatch_bindings(entry, params, &bindings)
    }

    fn dispatch_temporal(&self, entry: &str, params: &Parameters) -> Result<(), RenderError> {
        let resources = self
            .resources
            .as_ref()
            .ok_or_else(|| RenderError::Graph("missing temporal root target".into()))?;
        let plane = self
            .temporal
            .as_ref()
            .ok_or_else(|| RenderError::Graph("missing root exposure plane".into()))?;
        if plane.width != resources.width || plane.height != resources.height {
            return Err(RenderError::Graph(
                "temporal plane dimensions differ from root".into(),
            ));
        }
        let bindings =
            self.bindings_with_scratch_b(resources, self.current_asset_buffer(), &plane.buffer);
        self.dispatch_bindings(entry, params, &bindings)
    }

    fn dispatch_bindings(
        &self,
        entry: &str,
        params: &Parameters,
        bindings: &wgpu::BindGroup,
    ) -> Result<(), RenderError> {
        let resources = self.resources.as_ref().unwrap();
        self.dispatch_bindings_size(entry, params, bindings, resources.width, resources.height)
    }

    fn dispatch_bindings_size(
        &self,
        entry: &str,
        params: &Parameters,
        bindings: &wgpu::BindGroup,
        width: u32,
        height: u32,
    ) -> Result<(), RenderError> {
        let resources = self.resources.as_ref().unwrap();
        // Never submit a shader which may index a one-pixel compact scratch binding.
        if resources.compact && !matches!(entry, "clear" | "paint" | "composite") {
            return Err(RenderError::Graph(format!(
                "GPU compact target cannot dispatch {entry}"
            )));
        }
        self.admit_small_upload(PARAMETER_BYTES as u64)?;
        if self.uniform_slot.get() >= UNIFORM_RING_SLOTS {
            self.flush_pending_encoder();
        }
        let slot = self.uniform_slot.get();
        let dynamic_offset = u64::from(slot) * UNIFORM_RING_STRIDE;
        self.uniform_slot.set(slot + 1);
        self.queue
            .write_buffer(&resources.uniform_ring, dynamic_offset, &params.bytes);
        let mut pending = self.pending_encoder.borrow_mut();
        let encoder = pending.get_or_insert_with(|| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("rve-batched-frame"),
                })
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(entry),
                timestamp_writes: None,
            });
            pass.set_pipeline(self.pipelines.get(entry).unwrap());
            pass.set_bind_group(0, bindings, &[dynamic_offset as u32]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        Ok(())
    }

    fn encode_staging_copy(&self, encoder: &mut wgpu::CommandEncoder) {
        let resources = self.resources.as_ref().unwrap();
        encoder.copy_texture_to_buffer(
            resources.output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: resources.staging.as_ref().unwrap(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(resources.padded_row),
                    rows_per_image: Some(resources.height),
                },
            },
            wgpu::Extent3d {
                width: resources.width,
                height: resources.height,
                depth_or_array_layers: 1,
            },
        );
    }

    #[cfg(test)]
    fn readback(&mut self) -> Result<Frame, RenderError> {
        self.select_slot(false, false);
        self.flush_pending_encoder();
        self.readback_count += 1;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rve-padded-readback"),
            });
        self.encode_staging_copy(&mut encoder);
        let submission = self.queue.submit([encoder.finish()]);
        let crate::VideoOutput::Rgba(ticket) = self.map_output(submission, false, None)? else {
            return Err(gpu_error("expected RGBA readback"));
        };
        ticket.wait()
    }
}

/// Single-copy readback helper: performs one contiguous memcpy when `padded_row == width * 4`
/// (every width divisible by 64 pixels, including 1280, 1920, 2560, and 3840), and pre-allocated
/// non-growing row slice copies otherwise.
fn copy_staging_to_rgba(mapped: &[u8], width: u32, height: u32, padded_row: u32) -> Vec<u8> {
    let unpadded_row = width as usize * 4;
    let total_bytes = unpadded_row * height as usize;
    if padded_row as usize == unpadded_row {
        mapped[..total_bytes].to_vec()
    } else {
        let mut rgba = vec![0_u8; total_bytes];
        for (dst, src) in rgba
            .chunks_exact_mut(unpadded_row)
            .zip(mapped.chunks_exact(padded_row as usize))
        {
            dst.copy_from_slice(&src[..unpadded_row]);
        }
        rgba
    }
}

fn gpu_error(error: impl std::fmt::Display) -> RenderError {
    RenderError::Gpu(error.to_string())
}

fn glyph_image(glyph: &crate::GlyphBitmap) -> &ImageData {
    glyph.gpu_image.get_or_init(|| {
        let width = glyph.width + 2;
        let height = glyph.height + 2;
        let mut bytes = vec![0_u8; width as usize * height as usize * 4];
        for y in 0..glyph.height {
            for x in 0..glyph.width {
                let target = ((y + 1) * width + x + 1) as usize * 4;
                bytes[target..target + 4].copy_from_slice(&[
                    255,
                    255,
                    255,
                    crate::quantize(glyph.pixels[(y * glyph.width + x) as usize][3]),
                ]);
            }
        }
        ImageData {
            data: Blob::new(Arc::new(bytes)),
            format: ImageFormat::Rgba8,
            alpha_type: ImageAlphaType::Alpha,
            width,
            height,
        }
    })
}

fn buffer_binding(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn vector_path(source: &tiny_skia::Path, affine: Affine) -> Result<BezPath, RenderError> {
    let mut path = BezPath::new();
    for segment in crate::geometry::flatten(source, affine)? {
        match segment {
            crate::geometry::Segment::Move(point) => path.move_to(point),
            crate::geometry::Segment::Line(point) => path.line_to(point),
            crate::geometry::Segment::Close => path.close_path(),
        }
    }
    Ok(path)
}

#[cfg(test)]
#[path = "text_gpu_tests.rs"]
mod text_gpu_tests;

#[cfg(test)]
#[path = "gpu_compact_tests.rs"]
mod gpu_compact_tests;

#[cfg(test)]
mod pixel_gpu_tests;

#[cfg(test)]
mod nested_tests;

#[cfg(test)]
#[path = "effects_gpu_tests.rs"]
mod effects_gpu_tests;

#[cfg(test)]
#[path = "temporal_gpu_tests.rs"]
mod temporal_gpu_tests;

#[cfg(test)]
#[path = "native3d_gpu_bridge_tests.rs"]
mod native3d_gpu_bridge_tests;

#[cfg(test)]
mod brush_glyph_gpu_tests;
#[cfg(test)]
use brush_glyph_gpu_tests::brush_gpu_tests;

// Keep sparse clip updates bounded even on alternating changed and static stripes.
fn changed_blocks(previous: &mut Vec<blake3::Hash>, bytes: &[u8]) -> Vec<std::ops::Range<usize>> {
    const BLOCK: usize = 65536;
    let mut ranges: Vec<std::ops::Range<usize>> = vec![];
    let mut dirty = 0;
    for (i, block) in bytes.chunks(BLOCK).enumerate() {
        let hash = blake3::hash(block);
        if previous.get(i) == Some(&hash) {
            continue;
        }
        if i < previous.len() {
            previous[i] = hash
        } else {
            previous.push(hash)
        }
        dirty += block.len();
        let start = i * BLOCK;
        if let Some(last) = ranges.last_mut().filter(|r| r.end == start) {
            last.end += block.len()
        } else {
            ranges.push(start..start + block.len())
        }
    }
    previous.truncate(bytes.len().div_ceil(BLOCK));
    if ranges.len() > 64 || dirty > bytes.len() / 2 {
        ranges.clear();
        ranges.push(0..bytes.len())
    }
    ranges
}

#[test]
fn clip_blocks_reconstruct_reordered_and_resized_frames() {
    let mut hashes = vec![];
    let mut slot = vec![0; 4 * 65536];
    for (i, len) in [slot.len(), slot.len(), slot.len(), 65552, slot.len()]
        .into_iter()
        .enumerate()
    {
        let mut data = vec![1u8; len];
        if i == 1 {
            data[65538] = 3;
        }
        let ranges = changed_blocks(&mut hashes, &data);
        if i == 1 || i == 2 {
            // Only the second 64 KiB block changed.
            assert_eq!(ranges.len(), 1);
            assert_eq!(ranges[0], 65536..131072);
        }
        for r in ranges {
            slot[r.clone()].copy_from_slice(&data[r]);
        }
        assert_eq!(&slot[..len], &data);
        assert!(changed_blocks(&mut hashes, &data).is_empty());
    }
}
