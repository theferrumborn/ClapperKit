//! Bounded CPU execution of canonical native geometry, actual depth and actual shadow maps.
// Source/prepared ownership, other renderer targets and allocator metadata belong to the caller.
use crate::scene3d::{
    mipmap::MipChain3d,
    prepare::{FootprintPreparedScene3d, PreparedPass3d, PreparedScene3d, UvPreparedScene3d},
    raster::{RasterError3d, RasterTriangle3d, RasterVertex3d},
    shading::{
        MAX_SURFACE_LIGHTS_3D, ShadingError3d, SurfaceAlpha3d, SurfaceLight3d, SurfaceSample3d,
        shade_surface_environment, shade_surface_linear, tangent_space_normal,
    },
    shadow::{ShadowDepthView3d, ShadowError3d},
    texture::BoundOpaqueTexture3d,
};
use rve_scene::texture3d::TextureBindings3d;

// Keep depth output opt-in; existing beauty renders do not allocate its planes.
#[path = "cpu_depth.rs"]
mod cpu_depth;
pub use cpu_depth::{CpuDepth3d, DepthOutputs3d};

const MAX_OWNED_BYTES: u64 = 1024 * 1024 * 1024;
const STACK_ALLOWANCE: u64 = 4096;
// Four texel loads and bilinear RGB arithmetic plus two extra interpolated channels.
// This is a conservative logical work charge, not a measured instruction count.
const TEXTURE_WORK_PER_CANDIDATE: u64 = 64;
const MAX_NATIVE_WORK: u64 = 1_000_000_000;

// Real PNG-to-pixel tests exercise the still-private textured CPU path.
#[cfg(test)]
#[path = "cpu_texture_tests.rs"]
mod texture_tests;

#[derive(Debug)]
pub enum CpuExecutionError3d {
    Input(&'static str),
    Budget,
    Arithmetic,
    Allocation(String),
    Raster(RasterError3d),
    Shading(ShadingError3d),
    Shadow(ShadowError3d),
}
impl std::fmt::Display for CpuExecutionError3d {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "native 3D CPU execution: {self:?}")
    }
}
impl std::error::Error for CpuExecutionError3d {}
impl From<RasterError3d> for CpuExecutionError3d {
    fn from(value: RasterError3d) -> Self {
        Self::Raster(value)
    }
}
impl From<ShadingError3d> for CpuExecutionError3d {
    fn from(value: ShadingError3d) -> Self {
        Self::Shading(value)
    }
}
impl From<ShadowError3d> for CpuExecutionError3d {
    fn from(value: ShadowError3d) -> Self {
        Self::Shadow(value)
    }
}
type Result3d<T> = Result<T, CpuExecutionError3d>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuExecutionStats3d {
    pub camera_candidate_samples: u64,
    pub camera_covered_samples: u64,
    pub camera_depth_rejected: u64,
    pub camera_mask_discarded: u64,
    pub camera_written_samples: u64,
    pub shadow_candidate_samples: u64,
    pub shadow_covered_samples: u64,
    pub shadow_mask_discarded: u64,
    pub shadow_written_samples: u64,
}

#[derive(Debug)]
pub struct CpuViewport3d {
    size: [u32; 2],
    linear_premultiplied: Vec<[f32; 4]>,
    stats: CpuExecutionStats3d,
    retained_bytes: u64,
    peak_owned_bytes: u64,
}

struct CpuLayout3d {
    size: [u32; 2],
    pixels: usize,
    pass_count: usize,
    shadow: Option<crate::scene3d::prepare::PreparedShadow3d>,
    shadow_pixels: usize,
    base: u64,
    nominal: u64,
}

struct TexturedInputs3d<'a> {
    prepared: &'a UvPreparedScene3d,
    textures: &'a [BoundOpaqueTexture3d],
    filtered: Option<FilteredInputs3d<'a>>,
}
struct FilteredInputs3d<'a> {
    prepared: &'a FootprintPreparedScene3d,
    chains: &'a [&'a MipChain3d<'a>],
}
impl<'a> TexturedInputs3d<'a> {
    // The mappings and footprints are validated before viewport allocation.
    fn pass(&self, index: usize) -> Result3d<TexturePass3d<'a>> {
        let mapping = self
            .prepared
            .draw_bindings(index)
            .ok_or(CpuExecutionError3d::Input("texture draw mapping missing"))?;
        let filtered = self
            .filtered
            .as_ref()
            .map(|input| {
                Ok::<_, CpuExecutionError3d>((
                    input
                        .prepared
                        .mapping(index)
                        .ok_or(CpuExecutionError3d::Input("footprint mapping missing"))?,
                    input
                        .prepared
                        .planes(index)
                        .ok_or(CpuExecutionError3d::Input("footprint planes missing"))?,
                    input.chains,
                ))
            })
            .transpose()?;
        Ok(TexturePass3d {
            prepared: self.prepared,
            mapping,
            textures: self.textures,
            tangents: self.prepared.tangents(index),
            filtered,
        })
    }
}
// Per-pass triangle mapping, source planes and caller-owned mip chains.
type FilteredPass3d<'a> = (
    &'a [Option<u32>],
    &'a [crate::scene3d::texture_footprint::TextureFootprint3d],
    &'a [&'a MipChain3d<'a>],
);

// Count only the texture roles that the actual draw can sample. The same
// raster bounds are used below for CPU coverage, including clipped triangles.
fn textured_candidates(prepared: &UvPreparedScene3d) -> Result3d<(u64, u64)> {
    let scene = prepared.scene();
    let mut weighted_samples = 0;
    let mut scan_work = 0;
    for (pass_index, pass) in scene.camera_passes().iter().enumerate() {
        scan_work = add(
            scan_work,
            add(
                // Keep the established scan reservation for ordinary draws.
                mul(pass.vertices().len() as u64, 16)?,
                mul(pass.draws().len() as u64, 4)?,
            )?,
        )?;
        if add(scene.stats().model_work, scan_work)? > MAX_NATIVE_WORK {
            return Err(CpuExecutionError3d::Budget);
        }
        let mapping = prepared
            .draw_bindings(pass_index)
            .ok_or(CpuExecutionError3d::Input("texture draw mapping missing"))?;
        if mapping.len() != pass.draws().len() {
            return Err(CpuExecutionError3d::Input("texture draw mapping length"));
        }
        for (draw, binding) in pass.draws().iter().zip(mapping) {
            let Some(binding) = binding else {
                continue;
            };
            let (base, data, emissive, normal) = prepared.texture_roles(*binding);
            let role_count = u64::from(base.is_some())
                + u64::from(data.is_some())
                + u64::from(emissive.is_some())
                // Normal draws pay for the sample, TBN and four extra channels.
                + 4 * u64::from(normal.is_some());
            if role_count == 0 {
                return Err(CpuExecutionError3d::Input("invalid textured draw"));
            }
            if normal.is_some() {
                scan_work = add(scan_work, mul(draw.vertex_count as u64, 4)?)?;
            }
            let start = draw.first_vertex as usize;
            let end = start
                .checked_add(draw.vertex_count as usize)
                .ok_or(CpuExecutionError3d::Arithmetic)?;
            let vertices = pass
                .vertices()
                .get(start..end)
                .ok_or(CpuExecutionError3d::Input("triangle draw range"))?;
            if vertices.len() % 3 != 0 {
                return Err(CpuExecutionError3d::Input("triangle draw range"));
            }
            for triangle in vertices.chunks_exact(3) {
                let vertices = std::array::from_fn(|index| triangle[index].raster_vertex());
                if let Some(raster) = RasterTriangle3d::new(
                    vertices,
                    scene.size(),
                    draw.winding_reversed,
                    draw.cull_back,
                )? {
                    weighted_samples = add(
                        weighted_samples,
                        mul(raster.covered_samples_upper_bound(), role_count)?,
                    )?;
                }
            }
        }
    }
    Ok((weighted_samples, scan_work))
}
struct TexturePass3d<'a> {
    mapping: &'a [Option<usize>],
    prepared: &'a UvPreparedScene3d,
    textures: &'a [BoundOpaqueTexture3d],
    tangents: Option<&'a [[f32; 4]]>,
    filtered: Option<FilteredPass3d<'a>>,
}

impl CpuViewport3d {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn linear_premultiplied(&self) -> &[[f32; 4]] {
        &self.linear_premultiplied
    }
    pub fn stats(&self) -> CpuExecutionStats3d {
        self.stats
    }
    pub fn retained_bytes(&self) -> u64 {
        self.retained_bytes
    }
    pub fn peak_owned_bytes(&self) -> u64 {
        self.peak_owned_bytes
    }

    /// Adopt linear output after validating its shape, finite channels and host budget.
    pub(crate) fn from_scene_linear_pixels(
        size: [u32; 2],
        pixels: Vec<[f32; 4]>,
        headroom_bytes: u64,
    ) -> Result3d<Self> {
        if pixels.len() != pixel_count(size)? || !super::radiance::valid(&pixels, false) {
            return Err(CpuExecutionError3d::Input("invalid scene-linear readback"));
        }
        let retained_bytes = add(
            size_of::<Self>() as u64,
            mul(pixels.capacity() as u64, size_of::<[f32; 4]>() as u64)?,
        )?;
        check_budget(retained_bytes, headroom_bytes.min(MAX_OWNED_BYTES))?;
        Ok(Self {
            size,
            linear_premultiplied: pixels,
            stats: CpuExecutionStats3d::default(),
            retained_bytes,
            peak_owned_bytes: retained_bytes,
        })
    }

    /// Validate nominal target bytes without allocating; actual capacities are checked during render.
    pub fn preflight(prepared: &PreparedScene3d, headroom_bytes: u64) -> Result3d<u64> {
        Ok(Self::layout(prepared, headroom_bytes)?.nominal)
    }

    fn layout(prepared: &PreparedScene3d, headroom_bytes: u64) -> Result3d<CpuLayout3d> {
        let limit = headroom_bytes.min(MAX_OWNED_BYTES);
        let size = prepared.size();
        let pixels = pixel_count(size)?;
        let pass_count = prepared.camera_passes().len();
        let expected_passes = if prepared.has_depth_of_field() {
            4
        } else {
            prepared.samples().count()
        };
        if !matches!(pass_count, 1 | 4) || pass_count as u64 != expected_passes {
            return Err(CpuExecutionError3d::Input("spatial pass count"));
        }
        if prepared.lights().len() > MAX_SURFACE_LIGHTS_3D {
            return Err(CpuExecutionError3d::Input("light count"));
        }
        let shadow = prepared.shadow();
        if shadow.is_some() != prepared.shadow_pass().is_some() {
            return Err(CpuExecutionError3d::Input("shadow pass/config mismatch"));
        }
        let shadow_pixels = if let Some(config) = shadow {
            if config.resolution == 0
                || config.resolution > 2048
                || config.light_index >= prepared.lights().len()
            {
                return Err(CpuExecutionError3d::Input("shadow configuration"));
            }
            usize::try_from(u64::from(config.resolution) * u64::from(config.resolution))
                .map_err(|_| CpuExecutionError3d::Arithmetic)?
        } else {
            0
        };
        for pass in prepared
            .camera_passes()
            .iter()
            .chain(prepared.shadow_pass())
        {
            validate_ranges(pass)?;
        }
        // Three native planes (color, depth, sum) and one shadow plane are simultaneously live.
        let base = add(
            size_of::<Self>() as u64,
            add(3 * size_of::<Vec<u8>>() as u64, STACK_ALLOWANCE)?,
        )?;
        let nominal = add(
            base,
            add(mul(pixels as u64, 36)?, mul(shadow_pixels as u64, 4)?)?,
        )?;
        check_budget(nominal, limit)?;
        Ok(CpuLayout3d {
            size,
            pixels,
            pass_count,
            shadow,
            shadow_pixels,
            base,
            nominal,
        })
    }

    pub fn render(prepared: &PreparedScene3d, headroom_bytes: u64) -> Result3d<Self> {
        // The existing 14-channel raster arithmetic remains the default path.
        Self::render_impl::<14>(prepared, None, headroom_bytes, false, false)
    }

    /// Render unbounded scene-linear premultiplied RGBA without half-float attachment rounding.
    pub fn render_scene_linear(prepared: &PreparedScene3d, headroom_bytes: u64) -> Result3d<Self> {
        Self::render_impl::<14>(prepared, None, headroom_bytes, true, false)
    }

    /// Studio HDR path (feeding `agx-tonemap-v1`): unclamped linear HDR, multi-scattering IBL,
    /// 16-tap Vogel-disk soft shadows, and symmetric screen-space depth contact AO.
    pub fn render_scene_hdr_studio(
        prepared: &PreparedScene3d,
        headroom_bytes: u64,
    ) -> Result3d<Self> {
        Self::render_impl::<14>(prepared, None, headroom_bytes, true, true)
    }

    /// Estimate the additional sampling and snapshot work before a frame is admitted.
    /// The caller must charge this amount for every executed layer, mask and sample.
    fn textured_validation_work(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
    ) -> Result3d<u64> {
        if bindings.materials.len() > 128
            || bindings.metallic_roughness.len() > 128
            || bindings.emissive.len() > 128
            || bindings.normal_maps.len() > 128
            || textures.len() != prepared.texture_binding_count()
            || textures.len()
                != bindings.materials.len()
                    + bindings.metallic_roughness.len()
                    + bindings.emissive.len()
                    + bindings.normal_maps.len()
        {
            return Err(CpuExecutionError3d::Input("texture binding set"));
        }
        // Precharge bounded identity hashing and comparisons before inspecting texture contents.
        // Include domain tags and length-prefix hashing even when there are no draws.
        let mut binding_work = 64_u64;
        for (binding, texture) in bindings.all_material_bindings().zip(textures) {
            if binding.material.len() > 128
                || binding.asset.len() > 128
                || texture.asset_id().len() > 128
            {
                return Err(CpuExecutionError3d::Input("texture identity length"));
            }
            let bytes = inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or(CpuExecutionError3d::Input("missing texture snapshot"))?;
            // Hashing occurs below only after its entire byte cost has been admitted.
            binding_work = add(
                binding_work,
                u64::try_from(bytes.len()).map_err(|_| CpuExecutionError3d::Arithmetic)?,
            )?;
            binding_work = add(
                binding_work,
                (binding.material.len() + binding.asset.len() + texture.asset_id().len() + 64)
                    as u64,
            )?;
        }
        Ok(binding_work)
    }

    pub(crate) fn textured_work(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
    ) -> Result3d<u64> {
        let binding_work = Self::textured_validation_work(prepared, bindings, textures, inputs)?;
        let scene = prepared.scene();
        // Depth-rejected samples remain charged, while untextured draws skip this work.
        let (samples, scan_work) = textured_candidates(prepared)?;
        let texture_work = add(
            add(mul(samples, TEXTURE_WORK_PER_CANDIDATE)?, scan_work)?,
            binding_work,
        )?;
        if add(scene.stats().model_work, texture_work)? > MAX_NATIVE_WORK {
            return Err(CpuExecutionError3d::Budget);
        }
        Ok(texture_work)
    }

    // This estimate excludes the caller-owned geometry, mip chains and viewport memory.
    // Frame admission must charge it once per actual sample, layer and mask visit.
    #[allow(dead_code)]
    pub(crate) fn filtered_work(
        prepared: &FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
    ) -> Result3d<u64> {
        let uv = prepared.uv();
        let scene = uv.scene();
        // Bound validation scans even when all triangles cover zero samples.
        let mapping_work = scene
            .camera_passes()
            .iter()
            .try_fold(0_u64, |total, pass| {
                add(total, pass.vertices().len() as u64 / 3)
            })?;
        // Count the candidate geometry once for both base and filtered sampling.
        let binding_work = Self::textured_validation_work(uv, bindings, textures, inputs)?;
        let (samples, scan_work) = textured_candidates(uv)?;
        let work = add(
            add(
                add(mul(samples, TEXTURE_WORK_PER_CANDIDATE + 256)?, scan_work)?,
                binding_work,
            )?,
            add(mapping_work, textures.len() as u64)?,
        )?;
        if add(scene.stats().model_work, work)? > MAX_NATIVE_WORK {
            return Err(CpuExecutionError3d::Budget);
        }
        Ok(work)
    }

    // Validation scans metadata and captured bytes but does not sample pixels.
    #[allow(dead_code)]
    pub(crate) fn filtered_validation_work(
        prepared: &FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
    ) -> Result3d<u64> {
        let scene = prepared.uv().scene();
        let mut work = Self::textured_validation_work(prepared.uv(), bindings, textures, inputs)?;
        for pass in scene.camera_passes() {
            // Include both draw binding and per-triangle footprint scans.
            work = add(work, pass.draws().len() as u64)?;
            work = add(work, pass.vertices().len() as u64 / 3)?;
            work = add(work, 1)?;
        }
        add(work, textures.len() as u64)
    }

    #[allow(dead_code)]
    pub(crate) fn filtered_draw_work(
        prepared: &FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
    ) -> Result3d<u64> {
        let work = add(
            Self::filtered_work(prepared, bindings, textures, inputs)?,
            Self::filtered_validation_work(prepared, bindings, textures, inputs)?,
        )?;
        if add(prepared.uv().scene().stats().model_work, work)? > MAX_NATIVE_WORK {
            return Err(CpuExecutionError3d::Budget);
        }
        Ok(work)
    }

    // Input admission does not cover viewport allocations or prove frame-cache identity.
    // Repeating this validation before and during drawing repeats work and must be charged.
    #[allow(dead_code)]
    pub(crate) fn validate_filtered_inputs(
        prepared: &FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        chains: &[&MipChain3d<'_>],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        remaining_texture_work: u64,
    ) -> Result3d<u64> {
        let uv = prepared.uv();
        let scene = uv.scene();
        let work = Self::filtered_validation_work(prepared, bindings, textures, inputs)?;
        if work > remaining_texture_work {
            return Err(CpuExecutionError3d::Budget);
        }
        Self::validate_textures(uv, bindings, textures, inputs)?;
        if chains.len() != textures.len() {
            return Err(CpuExecutionError3d::Input("mip chain count"));
        }
        for (chain, texture) in chains.iter().zip(textures) {
            let (size, base) = chain
                .level(0)
                .ok_or(CpuExecutionError3d::Input("mip base"))?;
            if size != texture.texture().size()
                || !std::ptr::eq(base, texture.texture().linear_rgba())
            {
                return Err(CpuExecutionError3d::Input("mip base identity"));
            }
        }
        for (index, pass) in scene.camera_passes().iter().enumerate() {
            let mapping = prepared
                .mapping(index)
                .ok_or(CpuExecutionError3d::Input("footprint mapping"))?;
            let planes = prepared
                .planes(index)
                .ok_or(CpuExecutionError3d::Input("footprint planes"))?;
            if mapping.len() != pass.vertices().len() / 3
                || mapping
                    .iter()
                    .flatten()
                    .any(|&p| p as usize >= planes.len())
            {
                return Err(CpuExecutionError3d::Input("footprint mapping range"));
            }
        }
        Ok(work)
    }

    // Experimental callers retain and charge chains and prepared geometry themselves.
    #[allow(dead_code)]
    pub(crate) fn render_filtered<'a>(
        prepared: &'a FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &'a [BoundOpaqueTexture3d],
        chains: &'a [&'a MipChain3d<'a>],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
    ) -> Result3d<Self> {
        Self::render_filtered_mode(
            prepared,
            bindings,
            textures,
            chains,
            inputs,
            (headroom_bytes, remaining_texture_work),
            false,
        )
    }

    fn render_filtered_mode<'a>(
        prepared: &'a FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &'a [BoundOpaqueTexture3d],
        chains: &'a [&'a MipChain3d<'a>],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        (headroom_bytes, remaining_texture_work): (u64, u64),
        scene_linear: bool,
    ) -> Result3d<Self> {
        // Reserve the actual draw and its independent input validation before either runs.
        let work = Self::filtered_draw_work(prepared, bindings, textures, inputs)?;
        if work > remaining_texture_work {
            return Err(CpuExecutionError3d::Budget);
        }
        Self::validate_filtered_inputs(
            prepared,
            bindings,
            textures,
            chains,
            inputs,
            remaining_texture_work,
        )?;
        let uv = prepared.uv();
        let scene = uv.scene();
        let input = Some(TexturedInputs3d {
            prepared: uv,
            textures,
            filtered: Some(FilteredInputs3d { prepared, chains }),
        });
        if bindings.normal_maps.is_empty() {
            Self::render_impl::<16>(scene, input, headroom_bytes, scene_linear, false)
        } else {
            Self::render_impl::<20>(scene, input, headroom_bytes, scene_linear, false)
        }
    }

    #[cfg(feature = "experimental-native3d-mip-cpu")]
    pub(crate) fn render_filtered_scene_linear<'a>(
        prepared: &'a FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &'a [BoundOpaqueTexture3d],
        chains: &'a [&'a MipChain3d<'a>],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
    ) -> Result3d<Self> {
        Self::render_filtered_mode(
            prepared,
            bindings,
            textures,
            chains,
            inputs,
            (headroom_bytes, remaining_texture_work),
            true,
        )
    }

    /// Execute gated opaque texture draws on the CPU reference path.
    ///
    /// The caller charges prepared geometry, binding metadata, captured inputs and
    /// pinned texture pixels separately. `remaining_texture_work` is the work
    /// allowance left after the prepared scene and other exposure work are charged.
    #[allow(dead_code)]
    pub(crate) fn render_textured(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
    ) -> Result3d<Self> {
        Self::render_textured_mode(
            prepared,
            bindings,
            textures,
            inputs,
            headroom_bytes,
            remaining_texture_work,
            false,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_textured_mode(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
        scene_linear: bool,
        studio_hdr: bool,
    ) -> Result3d<Self> {
        let texture_work = Self::textured_work(prepared, bindings, textures, inputs)?;
        if texture_work > remaining_texture_work {
            return Err(CpuExecutionError3d::Budget);
        }
        Self::validate_textures(prepared, bindings, textures, inputs)?;
        let input = Some(TexturedInputs3d {
            prepared,
            textures,
            filtered: None,
        });
        if bindings.normal_maps.is_empty() {
            Self::render_impl::<16>(
                prepared.scene(),
                input,
                headroom_bytes,
                scene_linear,
                studio_hdr,
            )
        } else {
            Self::render_impl::<20>(
                prepared.scene(),
                input,
                headroom_bytes,
                scene_linear,
                studio_hdr,
            )
        }
    }

    #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
    pub(crate) fn render_textured_scene_linear(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
    ) -> Result3d<Self> {
        Self::render_textured_mode(
            prepared,
            bindings,
            textures,
            inputs,
            headroom_bytes,
            remaining_texture_work,
            true,
            false,
        )
    }

    #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
    pub(crate) fn render_textured_scene_hdr_studio(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
    ) -> Result3d<Self> {
        Self::render_textured_mode(
            prepared,
            bindings,
            textures,
            inputs,
            headroom_bytes,
            remaining_texture_work,
            true,
            true,
        )
    }

    fn validate_textures(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
    ) -> Result3d<()> {
        let scene = prepared.scene();
        if !prepared.matches_material_bindings(bindings) {
            return Err(CpuExecutionError3d::Input("texture binding set"));
        }
        // Texture handles are created from the captured asset snapshot by the renderer.
        for (index, (binding, texture)) in
            bindings.all_material_bindings().zip(textures).enumerate()
        {
            // Data and emissive maps each have their own decode and alpha rules.
            if texture.is_data_texture() != bindings.is_linear_data_slot(index)
                || texture.is_emissive_texture() != bindings.is_emissive_slot(index)
            {
                return Err(CpuExecutionError3d::Input("texture decode role"));
            }
            let bytes = inputs
                .texture_bytes()
                .get(texture.asset_id())
                .ok_or(CpuExecutionError3d::Input("missing texture snapshot"))?;
            if binding.asset != texture.asset_id() || blake3::hash(bytes) != texture.source_hash() {
                return Err(CpuExecutionError3d::Input("texture asset identity"));
            }
        }
        for (index, pass) in scene.camera_passes().iter().enumerate() {
            if !bindings.normal_maps.is_empty()
                && prepared.tangents(index).map(|values| values.len())
                    != Some(pass.vertices().len())
            {
                return Err(CpuExecutionError3d::Input("normal tangent mapping length"));
            }
            let mapping = prepared
                .draw_bindings(index)
                .ok_or(CpuExecutionError3d::Input("missing texture draw mapping"))?;
            if mapping.len() != pass.draws().len() {
                return Err(CpuExecutionError3d::Input("texture draw mapping length"));
            }
            for (draw, binding) in pass.draws().iter().zip(mapping) {
                if let Some(binding) = binding {
                    let (base, data, emissive, normal) = prepared.texture_roles(*binding);
                    if (base.is_none() && data.is_none() && emissive.is_none() && normal.is_none())
                        || base
                            .into_iter()
                            .chain(data)
                            .chain(emissive)
                            .chain(normal)
                            .any(|index| index >= textures.len())
                        || ((data.is_some() || emissive.is_some() || normal.is_some())
                            && draw.material.pbr.is_none())
                        || draw.material.alpha != SurfaceAlpha3d::Opaque
                    {
                        return Err(CpuExecutionError3d::Input("invalid textured draw"));
                    }
                }
            }
        }
        Ok(())
    }

    fn render_impl<const N: usize>(
        prepared: &PreparedScene3d,
        textured: Option<TexturedInputs3d<'_>>,
        headroom_bytes: u64,
        scene_linear: bool,
        studio_hdr: bool,
    ) -> Result3d<Self> {
        let CpuLayout3d {
            size,
            pixels,
            pass_count,
            shadow,
            shadow_pixels,
            base,
            ..
        } = Self::layout(prepared, headroom_bytes)?;
        let limit = headroom_bytes.min(MAX_OWNED_BYTES);
        let mut owned = base;
        let mut peak = base;
        let mut sum = allocate(pixels, [0.0; 4], &mut owned, &mut peak, limit)?;
        let mut color = allocate(pixels, [0.0; 4], &mut owned, &mut peak, limit)?;
        let mut depth = allocate(pixels, 1.0_f32, &mut owned, &mut peak, limit)?;
        let mut shadow_depth = allocate(shadow_pixels, 1.0_f32, &mut owned, &mut peak, limit)?;
        let mut stats = CpuExecutionStats3d::default();
        if let (Some(config), Some(pass)) = (shadow, prepared.shadow_pass()) {
            render_shadow(pass, config.resolution, &mut shadow_depth, &mut stats)?;
        }
        let shadow_view = shadow
            .map(|config| {
                ShadowDepthView3d::new(
                    &shadow_depth,
                    config.resolution,
                    config.bias_ndc,
                    config.filter,
                )
            })
            .transpose()?;
        let clear = prepared.clear_linear_premultiplied();
        // HDR export retains f32 precision for clear, fragments and blending.
        let clear = if scene_linear {
            clear
        } else {
            half_round(clear)
        };
        let weight = 1.0 / pass_count as f32;
        for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
            color.fill(clear);
            depth.fill(1.0);
            let texture_pass = textured
                .as_ref()
                .map(|input| input.pass(pass_index))
                .transpose()?;
            render_camera::<N>(
                prepared,
                pass,
                RasterTargets {
                    color: &mut color,
                    depth: &mut depth,
                    coverage: None,
                    object_ids: None,
                    view_normals: None,
                    motion: None,
                    capture_emission: false,
                    shadow_catcher: None,
                    scene_linear,
                    soft_shadows: studio_hdr,
                },
                shadow_view.as_ref(),
                &mut stats,
                texture_pass,
            )?;
            // Match ordered float32 resolve of each already-rounded RGBA16Float attachment.
            let post_dof = prepared.post_process_dof();
            let outline_strength = prepared.outline_strength();
            let atmosphere = prepared.atmosphere();
            if studio_hdr || post_dof.is_some() || outline_strength > 0.0 || atmosphere.is_some() {
                let width_u = size[0] as usize;
                let width = size[0] as i32;
                let height = size[1] as i32;
                let resolve_row = |y: i32, sum_row: &mut [[f32; 4]]| {
                    let row_base = (y as usize) * width_u;
                    for (x_u, dst) in sum_row.iter_mut().enumerate() {
                        let x = x_u as i32;
                        let idx = row_base + x_u;
                        let mut px = if let Some(dof) = post_dof {
                            gather_dof_cpu(x, y, width, height, &color, &depth, dof)
                        } else {
                            color[idx]
                        };
                        if let Some(atmo) = atmosphere
                            && atmo.ground_reflection > 0.0
                        {
                            px = wet_ground_reflection_cpu(
                                x,
                                y,
                                width,
                                height,
                                &color,
                                &depth,
                                px,
                                atmo.ground_reflection,
                                atmo.ground_horizon,
                            );
                        }
                        let ao_strength = match atmosphere {
                            Some(atmo) if atmo.ssao_strength > 0.0 => atmo.ssao_strength,
                            _ if studio_hdr => 0.30,
                            _ => 0.0,
                        };
                        if ao_strength > 0.0 {
                            let ao_radius_scale = atmosphere
                                .map(|atmo| (atmo.ssao_radius / 7.0).clamp(0.14, 3.5))
                                .unwrap_or(1.0);
                            let ao = contact_ao_cpu(
                                x,
                                y,
                                width,
                                height,
                                &depth,
                                ao_strength,
                                ao_radius_scale,
                            );
                            px[0] *= ao;
                            px[1] *= ao;
                            px[2] *= ao;
                        }
                        if let Some(atmo) = atmosphere
                            && atmo.fog_density > 0.0
                        {
                            px = apply_depth_fog_cpu(x, y, width, height, &depth, px, atmo);
                        }
                        if outline_strength > 0.0 {
                            let ink =
                                depth_outline_cpu(x, y, width, height, &depth, outline_strength);
                            px[0] *= ink;
                            px[1] *= ink;
                            px[2] *= ink;
                        }
                        dst[0] += px[0] * weight;
                        dst[1] += px[1] * weight;
                        dst[2] += px[2] * weight;
                        dst[3] += px[3] * weight;
                    }
                };
                let workers = if pixels >= 65_536 && height >= 8 {
                    std::thread::available_parallelism()
                        .map(|n| n.get().min(8))
                        .unwrap_or(1)
                } else {
                    1
                };
                if workers > 1 {
                    let rows_per_band = (height as usize).div_ceil(workers);
                    let band_elems = rows_per_band * width_u;
                    std::thread::scope(|scope| {
                        for (band_idx, band_sum) in sum.chunks_mut(band_elems).enumerate() {
                            let y_start = (band_idx * rows_per_band) as i32;
                            scope.spawn(move || {
                                for (dy, sum_row) in band_sum.chunks_mut(width_u).enumerate() {
                                    resolve_row(y_start + dy as i32, sum_row);
                                }
                            });
                        }
                    });
                } else {
                    for (y_u, sum_row) in sum.chunks_mut(width_u).enumerate() {
                        resolve_row(y_u as i32, sum_row);
                    }
                }
            } else {
                for (sum, color) in sum.iter_mut().zip(&color) {
                    for channel in 0..4 {
                        sum[channel] += color[channel] * weight;
                    }
                }
            }
        }
        // Only the float viewport survives return; scratch planes are released with this stack frame.
        let retained_bytes = add(
            size_of::<Self>() as u64,
            mul(sum.capacity() as u64, size_of::<[f32; 4]>() as u64)?,
        )?;
        Ok(Self {
            size,
            linear_premultiplied: sum,
            stats,
            retained_bytes,
            peak_owned_bytes: peak,
        })
    }
}

fn add(a: u64, b: u64) -> Result3d<u64> {
    a.checked_add(b).ok_or(CpuExecutionError3d::Arithmetic)
}
fn mul(a: u64, b: u64) -> Result3d<u64> {
    a.checked_mul(b).ok_or(CpuExecutionError3d::Arithmetic)
}
fn bump(counter: &mut u64, count: u64) -> Result3d<()> {
    *counter = add(*counter, count)?;
    Ok(())
}
fn check_budget(bytes: u64, limit: u64) -> Result3d<()> {
    if bytes > limit {
        Err(CpuExecutionError3d::Budget)
    } else {
        Ok(())
    }
}
fn pixel_count([width, height]: [u32; 2]) -> Result3d<usize> {
    let count = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || count > rve_scene::scene3d::MAX_NATIVE_PIXELS_3D
    {
        return Err(CpuExecutionError3d::Input("viewport size"));
    }
    usize::try_from(count).map_err(|_| CpuExecutionError3d::Arithmetic)
}
fn allocate<T: Clone>(
    len: usize,
    value: T,
    owned: &mut u64,
    peak: &mut u64,
    limit: u64,
) -> Result3d<Vec<T>> {
    let nominal = mul(len as u64, size_of::<T>() as u64)?;
    check_budget(add(*owned, nominal)?, limit)?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(len)
        .map_err(|cause| CpuExecutionError3d::Allocation(cause.to_string()))?;
    let actual = mul(values.capacity() as u64, size_of::<T>() as u64)?;
    *owned = add(*owned, actual)?;
    *peak = (*peak).max(*owned);
    check_budget(*owned, limit)?;
    values.resize(len, value);
    Ok(values)
}
fn half_round(color: [f32; 4]) -> [f32; 4] {
    color.map(|value| half::f16::from_f32(value).to_f32())
}

/// Single-pass depth-buffer bokeh gather, matching `gather_dof` in `gpu_resolve_hdr_ao.wgsl`.
fn gather_dof_cpu(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    color: &[[f32; 4]],
    depth: &[f32],
    dof: [f32; 4],
) -> [f32; 4] {
    const VOGEL: [[f32; 2]; 12] = [
        [0.2041, 0.0000],
        [-0.2608, 0.2386],
        [0.0396, -0.4547],
        [0.3297, 0.4224],
        [-0.6048, -0.1062],
        [0.5891, -0.3673],
        [-0.2330, 0.7109],
        [-0.3330, -0.7318],
        [0.8014, 0.3444],
        [-0.8784, 0.2888],
        [0.5059, -0.8172],
        [0.2007, 0.9853],
    ];
    let linear_z = |d: f32| -> f32 {
        if d >= 0.99999 {
            dof[3]
        } else {
            (dof[2] * dof[3]) / (dof[3] - d * (dof[3] - dof[2])).max(1e-5)
        }
    };
    let coc_px = |d: f32| -> f32 {
        let z = linear_z(d);
        ((z - dof[1]).abs() / z.max(1e-4) * dof[0]).clamp(0.0, 10.0)
    };
    let idx = (y as usize) * (width as usize) + (x as usize);
    let d0 = depth[idx];
    let c0 = coc_px(d0);
    if c0 <= 0.35 {
        return color[idx];
    }
    let mut acc = color[idx];
    let mut wsum = 1.0_f32;
    for [vx, vy] in VOGEL {
        let sx = ((x as f32) + vx * c0).round() as i32;
        let sy = ((y as f32) + vy * c0).round() as i32;
        let cx = sx.clamp(0, width - 1) as usize;
        let cy = sy.clamp(0, height - 1) as usize;
        let sidx = cy * (width as usize) + cx;
        let ds = depth[sidx];
        let cs = coc_px(ds);
        let w = if ds < d0 - 0.001 {
            let t = ((cs - 0.25) / (1.5 - 0.25)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            1.0
        };
        let sc = color[sidx];
        for c in 0..4 {
            acc[c] += sc[c] * w;
        }
        wsum += w;
    }
    [acc[0] / wsum, acc[1] / wsum, acc[2] / wsum, acc[3] / wsum]
}

/// Screen-space wet ground/puddle reflection, matching `wet_ground_reflection` in `gpu_resolve_hdr_ao.wgsl`.
#[allow(clippy::too_many_arguments)]
fn wet_ground_reflection_cpu(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    color: &[[f32; 4]],
    depth: &[f32],
    base_col: [f32; 4],
    strength: f32,
    horizon: f32,
) -> [f32; 4] {
    let idx = (y as usize) * (width as usize) + (x as usize);
    if depth[idx] >= 0.9995 {
        return base_col;
    }
    let u = (x as f32 + 0.5) / width as f32;
    let v = (y as f32 + 0.5) / height as f32;
    if v <= horizon {
        return base_col;
    }
    let ft = ((v - horizon) / (1.0 - horizon).max(1e-4)).clamp(0.0, 1.0);
    let fresnel = ft * ft * (3.0 - 2.0 * ft);
    let w1 = (u * 13.7 + v * 7.3).sin() * (u * 6.1 - v * 17.9).cos();
    let w2 = (u * 29.3 - v * 19.1 + 1.4).sin() * 0.5;
    let puddle = (0.55 + 0.45 * (w1 + w2 * 0.5)).clamp(0.18, 1.0);
    let wet = strength.clamp(0.0, 1.0) * fresnel * puddle;
    let ripple_x = (v * 140.0 + u * 24.0).sin() * 1.8 * fresnel;
    let mirror_v = (horizon - (v - horizon) * 1.12).clamp(0.0, (horizon - 0.002).max(0.0));
    let sx = ((x as f32) + ripple_x)
        .round()
        .clamp(0.0, (width - 1) as f32) as usize;
    let sy = (mirror_v * height as f32 - 0.5)
        .round()
        .clamp(0.0, (height - 1) as f32) as usize;
    let refl = color[sy * (width as usize) + sx];
    let wet_factor = 1.0 - 0.35 * wet;
    let blend = wet * 0.68;
    [
        base_col[0] * wet_factor * (1.0 - blend) + refl[0] * blend,
        base_col[1] * wet_factor * (1.0 - blend) + refl[1] * blend,
        base_col[2] * wet_factor * (1.0 - blend) + refl[2] * blend,
        base_col[3],
    ]
}

/// Exponential linear-depth atmospheric fog, matching `apply_depth_fog` in `gpu_resolve_hdr_ao.wgsl`.
fn apply_depth_fog_cpu(
    x: i32,
    y: i32,
    width: i32,
    _height: i32,
    depth: &[f32],
    base_col: [f32; 4],
    atmo: super::prepare::PreparedAtmosphere3d,
) -> [f32; 4] {
    let idx = (y as usize) * (width as usize) + (x as usize);
    let d0 = depth[idx];
    let z = if d0 >= 0.99999 {
        atmo.far
    } else {
        (atmo.near * atmo.far) / (atmo.far - d0 * (atmo.far - atmo.near)).max(1e-5)
    };
    let dist = (z - atmo.fog_start).max(0.0);
    let fog_t = (1.0 - (-dist * atmo.fog_density).exp()).clamp(0.0, 0.95);
    [
        base_col[0] * (1.0 - fog_t) + atmo.fog_color_rgb[0] * base_col[3] * fog_t,
        base_col[1] * (1.0 - fog_t) + atmo.fog_color_rgb[1] * base_col[3] * fog_t,
        base_col[2] * (1.0 - fog_t) + atmo.fog_color_rgb[2] * base_col[3] * fog_t,
        base_col[3],
    ]
}

/// Depth-edge silhouette ink outline, matching `depth_outline` in `gpu_resolve_hdr_ao.wgsl`.
fn depth_outline_cpu(x: i32, y: i32, width: i32, height: i32, depth: &[f32], strength: f32) -> f32 {
    let sample = |px: i32, py: i32| -> f32 {
        let cx = px.clamp(0, width - 1) as usize;
        let cy = py.clamp(0, height - 1) as usize;
        depth[cy * width as usize + cx]
    };
    let d0 = sample(x, y);
    if d0 >= 0.9995 {
        return 1.0;
    }
    let dl = sample(x - 1, y);
    let dr = sample(x + 1, y);
    let du = sample(x, y - 1);
    let dd = sample(x, y + 1);
    let edge = (dl - d0).max(dr - d0).max((du - d0).max(dd - d0));
    let t = ((edge - 0.008) / (0.032 - 0.008)).clamp(0.0, 1.0);
    let ink = t * t * (3.0 - 2.0 * t);
    1.0 - ink * strength.clamp(0.0, 1.0) * 0.88
}

/// Symmetric opposite-pair screen-space depth contact AO, matching `gpu_resolve_hdr_ao.wgsl`.
fn contact_ao_cpu(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    depth: &[f32],
    strength: f32,
    radius_scale: f32,
) -> f32 {
    const DIRS: [[i32; 2]; 8] = [
        [3, 0],
        [0, 3],
        [2, 2],
        [2, -2],
        [7, 0],
        [0, 7],
        [5, 5],
        [5, -5],
    ];
    let sample = |px: i32, py: i32| -> f32 {
        let cx = px.clamp(0, width - 1) as usize;
        let cy = py.clamp(0, height - 1) as usize;
        depth[cy * width as usize + cx]
    };
    let d0 = sample(x, y);
    if !(0.0001..0.9995).contains(&d0) {
        return 1.0;
    }
    let rscale = radius_scale.clamp(0.14, 3.5);
    let mut occ_sum = 0.0_f32;
    let mut pair_count = 0.0_f32;
    let max_range = 0.025_f32;
    for [bx, by] in DIRS {
        let mut ox = (bx as f32 * rscale).round() as i32;
        let mut oy = (by as f32 * rscale).round() as i32;
        if bx != 0 && ox == 0 {
            ox = bx.signum();
        }
        if by != 0 && oy == 0 {
            oy = by.signum();
        }
        let dp = sample(x + ox, y + oy);
        let dn = sample(x - ox, y - oy);
        if dp < 0.9995 && dn < 0.9995 && (dp - d0).abs() < max_range && (dn - d0).abs() < max_range
        {
            let concavity = d0 - 0.5 * (dp + dn);
            let occ = ((concavity - 0.00018) / 0.0035).clamp(0.0, 1.0);
            occ_sum += occ;
            pair_count += 1.0;
        }
    }
    if pair_count <= 0.0 {
        1.0
    } else {
        1.0 - strength.clamp(0.0, 1.0) * (occ_sum / pair_count)
    }
}
fn validate_ranges(pass: &PreparedPass3d) -> Result3d<()> {
    for draw in pass.draws() {
        let first =
            usize::try_from(draw.first_vertex).map_err(|_| CpuExecutionError3d::Arithmetic)?;
        let count =
            usize::try_from(draw.vertex_count).map_err(|_| CpuExecutionError3d::Arithmetic)?;
        let end = first
            .checked_add(count)
            .ok_or(CpuExecutionError3d::Arithmetic)?;
        if count % 3 != 0 || end > pass.vertices().len() {
            return Err(CpuExecutionError3d::Input("triangle draw range"));
        }
    }
    Ok(())
}

fn render_shadow(
    pass: &PreparedPass3d,
    resolution: u32,
    depth: &mut [f32],
    stats: &mut CpuExecutionStats3d,
) -> Result3d<()> {
    for draw in pass.draws() {
        let start = draw.first_vertex as usize;
        let end = start + draw.vertex_count as usize;
        for vertices in pass.vertices()[start..end].chunks_exact(3) {
            let vertices = std::array::from_fn(|i| vertices[i].raster_vertex());
            let Some(raster) = RasterTriangle3d::new(
                vertices,
                [resolution; 2],
                draw.winding_reversed,
                draw.cull_back,
            )?
            else {
                continue;
            };
            bump(
                &mut stats.shadow_candidate_samples,
                raster.candidate_samples(),
            )?;
            let [x0, y0, x1, y1] = raster.pixel_bounds();
            for y in y0..y1 {
                for x in x0..x1 {
                    let Some(fragment) = raster.sample(x, y) else {
                        continue;
                    };
                    bump(&mut stats.shadow_covered_samples, 1)?;
                    let alpha = draw.material.linear_base_rgba[3] * fragment.attributes[9];
                    if let SurfaceAlpha3d::Mask { cutoff } = draw.material.alpha
                        && alpha < cutoff
                    {
                        bump(&mut stats.shadow_mask_discarded, 1)?;
                        continue;
                    }
                    let index = y as usize * resolution as usize + x as usize;
                    if fragment.depth <= depth[index] {
                        depth[index] = fragment.depth;
                        bump(&mut stats.shadow_written_samples, 1)?;
                    }
                }
            }
        }
    }
    Ok(())
}

// Motion uses the same winning fragment, while each sidecar vertex carries its next clip coordinate.
struct MotionPass3d<'a> {
    sidecar: &'a crate::scene3d::prepare::PreparedMotion3d,
    pass_index: usize,
    next_clip: &'a [[f32; 4]],
    values: &'a mut [[f32; 2]],
    sample_offset: [f32; 2],
}

// Beauty and AOV consumers write into the same visibility decision for each covered sample.
struct RasterTargets<'a> {
    color: &'a mut [[f32; 4]],
    depth: &'a mut [f32],
    coverage: Option<&'a mut [u8]>,
    object_ids: Option<&'a mut [u32]>,
    view_normals: Option<&'a mut [[f32; 3]]>,
    motion: Option<MotionPass3d<'a>>,
    capture_emission: bool,
    shadow_catcher: Option<std::num::NonZeroU32>,
    scene_linear: bool,
    soft_shadows: bool,
}

fn render_camera<const N: usize>(
    prepared: &PreparedScene3d,
    pass: &PreparedPass3d,
    mut targets: RasterTargets<'_>,
    shadow_view: Option<&ShadowDepthView3d<'_>>,
    stats: &mut CpuExecutionStats3d,
    texture_pass: Option<TexturePass3d<'_>>,
) -> Result3d<()> {
    // A bounded stack copy gives each receiver its own visibility without modifying shared lights.
    let empty = SurfaceLight3d {
        emitter: None,
        view_direction: [0.0, 0.0, 1.0],
        linear_rgb: [0.0; 3],
        intensity: 0.0,
        visibility: 1.0,
    };
    let mut lights = [empty; MAX_SURFACE_LIGHTS_3D];
    let light_count = prepared.lights().len();
    lights[..light_count].copy_from_slice(prepared.lights());
    // Aperture samples move the camera, so positional emitters share that offset.
    let lens_offset = pass.lens_offset();
    if lens_offset != [0.0; 2] {
        for light in &mut lights[..light_count] {
            if let Some(emitter) = &mut light.emitter {
                emitter.view_position[0] -= lens_offset[0];
                emitter.view_position[1] -= lens_offset[1];
            }
        }
    }
    // Opaque and masked surfaces establish final depth before ordered blend draws.
    for blending in [false, true] {
        for (draw_index, draw) in pass.draws().iter().enumerate() {
            if (draw.material.alpha == SurfaceAlpha3d::Blend) != blending {
                continue;
            }
            let texture_roles = texture_pass.as_ref().and_then(|texture_pass| {
                texture_pass.mapping[draw_index]
                    .map(|binding| texture_pass.prepared.texture_roles(binding))
            });
            let lanes = match texture_roles {
                None => 14,
                Some((_, _, _, Some(_))) => 20,
                Some(_) => 16,
            } + 4 * usize::from(targets.motion.is_some());
            if lanes > N {
                return Err(CpuExecutionError3d::Input("texture interpolant count"));
            }
            let context = CameraDraw3d {
                prepared,
                pass,
                draw,
                texture_pass: texture_pass.as_ref(),
                texture_roles,
                shadow_view,
                blending,
            };
            match lanes {
                14 => render_draw::<14>(&context, &mut targets, &mut lights, light_count, stats)?,
                16 => render_draw::<16>(&context, &mut targets, &mut lights, light_count, stats)?,
                18 => render_draw::<18>(&context, &mut targets, &mut lights, light_count, stats)?,
                20 => render_draw::<20>(&context, &mut targets, &mut lights, light_count, stats)?,
                24 => render_draw::<24>(&context, &mut targets, &mut lights, light_count, stats)?,
                _ => return Err(CpuExecutionError3d::Input("texture interpolant count")),
            }
        }
    }
    Ok(())
}

// Project the corresponding next-frame surface point into the same layer-local pixel space.
fn motion_displacement(
    next: &[f32],
    size: [u32; 2],
    pixel: [u32; 2],
    offset: [f32; 2],
) -> [f32; 2] {
    let w = f64::from(next[3]);
    if w <= 0.0 {
        // A point behind the next camera has no finite projected displacement.
        return [0.0; 2];
    }
    let next_x = f64::from(size[0]) * (1.0 + f64::from(next[0]) / w) * 0.5;
    let next_y = f64::from(size[1]) * (1.0 - f64::from(next[1]) / w) * 0.5;
    let delta = [
        next_x - (f64::from(pixel[0]) + f64::from(offset[0])),
        next_y - (f64::from(pixel[1]) + f64::from(offset[1])),
    ];
    if delta
        .iter()
        .all(|v| v.is_finite() && v.abs() <= f64::from(f32::MAX))
    {
        delta.map(|v| v as f32)
    } else {
        [0.0; 2]
    }
}

// Rasterize only the attributes used by this draw. Plain geometry must not
// inherit a normal-mapped neighbour's per-fragment tangent interpolation.
struct CameraDraw3d<'a, 'textures, 'shadow> {
    prepared: &'a PreparedScene3d,
    pass: &'a PreparedPass3d,
    draw: &'a super::prepare::PreparedDraw3d,
    texture_pass: Option<&'a TexturePass3d<'textures>>,
    texture_roles: Option<super::prepare::TextureRoles3d>,
    shadow_view: Option<&'a ShadowDepthView3d<'shadow>>,
    blending: bool,
}

fn render_draw<const N: usize>(
    context: &CameraDraw3d<'_, '_, '_>,
    targets: &mut RasterTargets<'_>,
    lights: &mut [SurfaceLight3d; MAX_SURFACE_LIGHTS_3D],
    light_count: usize,
    stats: &mut CpuExecutionStats3d,
) -> Result3d<()> {
    let CameraDraw3d {
        prepared,
        pass,
        draw,
        texture_pass,
        texture_roles,
        shadow_view,
        blending,
    } = context;
    let RasterTargets {
        color,
        depth,
        coverage,
        object_ids,
        view_normals,
        motion,
        capture_emission,
        shadow_catcher,
        scene_linear,
        soft_shadows,
    } = targets;
    // Only this receiver can contribute a matte. All other opaque winners erase it.
    let catcher_light = shadow_catcher
        .filter(|receiver| receiver.get() == draw.object_id && draw.receives_shadow)
        .and_then(|_| prepared.shadow().map(|shadow| shadow.light_index));
    let size = prepared.size();
    let texture_roles = *texture_roles;
    let blending = *blending;
    let shadow_view = *shadow_view;
    let start = draw.first_vertex as usize;
    let end = start + draw.vertex_count as usize;
    for (triangle_index, vertices) in pass.vertices()[start..end].chunks_exact(3).enumerate() {
        let stationary = motion
            .as_ref()
            .map(|sidecar| {
                sidecar
                    .sidecar
                    .triangle_stationary(sidecar.pass_index, start + triangle_index * 3)
                    .ok_or(CpuExecutionError3d::Input("missing motion triangle"))
            })
            .transpose()?
            .unwrap_or(false);
        let vertices = std::array::from_fn(|i| {
            let vertex = vertices[i];
            let ordinary = vertex.raster_vertex();
            let mut attributes = [0.0; N];
            attributes[..14].copy_from_slice(&ordinary.attributes);
            if texture_roles.is_some() {
                // Clip preparation stored UV in the previously unused fourth lanes.
                attributes[14] = vertex.view_position[3];
                attributes[15] = vertex.view_normal[3];
            }
            if texture_roles.is_some_and(|(_, _, _, normal)| normal.is_some()) {
                // Tangents align with emitted vertices, including clipped triangles.
                let index = start + triangle_index * 3 + i;
                attributes[16..20].copy_from_slice(
                    &texture_pass
                        .as_ref()
                        .expect("validated tangent pass")
                        .tangents
                        .expect("validated tangents")[index],
                );
            }
            if let Some(motion) = motion.as_ref() {
                let index = start + triangle_index * 3 + i;
                attributes[N - 4..].copy_from_slice(&motion.next_clip[index]);
            }
            RasterVertex3d {
                clip: ordinary.clip,
                attributes,
            }
        });
        let Some(raster) =
            RasterTriangle3d::new(vertices, size, draw.winding_reversed, draw.cull_back)?
        else {
            continue;
        };
        bump(
            &mut stats.camera_candidate_samples,
            raster.candidate_samples(),
        )?;
        let [x0, y0, x1, y1] = raster.pixel_bounds();
        for y in y0..y1 {
            for x in x0..x1 {
                let Some(fragment) = raster.sample(x, y) else {
                    continue;
                };
                bump(&mut stats.camera_covered_samples, 1)?;
                let index = y as usize * size[0] as usize + x as usize;
                if fragment.depth > depth[index] {
                    bump(&mut stats.camera_depth_rejected, 1)?;
                    continue;
                }
                if let Some(config) = prepared.shadow() {
                    lights[config.light_index].visibility = if draw.receives_shadow {
                        let view =
                            shadow_view.ok_or(CpuExecutionError3d::Input("missing shadow view"))?;
                        let clip = std::array::from_fn(|i| fragment.attributes[10 + i]);
                        if *soft_shadows {
                            view.visibility_soft(clip)?
                        } else {
                            view.visibility(clip)?
                        }
                    } else {
                        1.0
                    };
                }
                let geometric_normal = std::array::from_fn(|i| fragment.attributes[3 + i]);
                let mut normal = geometric_normal;
                if !fragment.front_facing {
                    normal = normal.map(|value| -value);
                }
                let mut sample = SurfaceSample3d {
                    view_position: std::array::from_fn(|i| fragment.attributes[i]),
                    view_normal: normal,
                    linear_vertex_rgba: std::array::from_fn(|i| fragment.attributes[6 + i]),
                };
                let mut material = draw.material;
                if let Some(texture_pass) = texture_pass.as_ref()
                    && let Some((base_binding, data_binding, emissive_binding, normal_binding)) =
                        texture_roles
                {
                    // One perspective-correct footprint serves all texture roles.
                    let footprint = if let Some((mapping, planes, _)) = texture_pass.filtered {
                        let plane_index = mapping[start / 3 + triangle_index]
                            .ok_or(CpuExecutionError3d::Input("missing texture footprint"))?;
                        Some(
                            planes[plane_index as usize]
                                .sample([f64::from(x) + 0.5, f64::from(y) + 0.5])
                                .map_err(|_| {
                                    CpuExecutionError3d::Input("invalid texture footprint")
                                })?,
                        )
                    } else {
                        None
                    };
                    let sample_texture = |binding: usize| -> Result3d<[f32; 4]> {
                        let texture = texture_pass.textures[binding].texture();
                        if let (Some(footprint), Some((_, _, chains))) =
                            (footprint, texture_pass.filtered)
                        {
                            // Each texture selects LOD using its own dimensions.
                            let chain = &chains[binding];
                            let lod = footprint
                                .lod(texture.size(), chain.level_count())
                                .map_err(|_| CpuExecutionError3d::Input("invalid texture lod"))?;
                            chain
                                .sample(footprint.uv.map(|v| v.clamp(0.0, 1.0) as f32), lod as f32)
                                .map_err(|_| CpuExecutionError3d::Input("invalid mip sample"))
                        } else {
                            texture
                                .sample_clamped([fragment.attributes[14], fragment.attributes[15]])
                                .map_err(|_| CpuExecutionError3d::Input("invalid texture UV"))
                        }
                    };
                    if let Some(binding) = base_binding {
                        let texel = sample_texture(binding)?;
                        for (base, color) in material.linear_base_rgba[..3].iter_mut().zip(texel) {
                            *base *= color;
                        }
                    }
                    if let Some(binding) = data_binding {
                        let texel = sample_texture(binding)?;
                        let pbr = material.pbr.as_mut().ok_or(CpuExecutionError3d::Input(
                            "data texture without PBR material",
                        ))?;
                        // glTF packs perceptual roughness in G and metallic in B.
                        pbr[0] *= texel[2];
                        pbr[1] *= texel[1];
                    }
                    if let Some(binding) = emissive_binding {
                        let texel = sample_texture(binding)?;
                        // Emitted radiance is independent of base color and illumination.
                        for (factor, color) in material.emissive_rgb.iter_mut().zip(texel) {
                            *factor *= color;
                        }
                    }
                    if let Some(binding) = normal_binding {
                        let texel = sample_texture(binding)?;
                        normal = tangent_space_normal(
                            geometric_normal,
                            std::array::from_fn(|i| fragment.attributes[16 + i]),
                            texel,
                            material.normal_scale,
                            fragment.front_facing,
                        );
                        sample.view_normal = normal;
                    }
                }
                let shade = if *scene_linear {
                    shade_surface_linear
                } else {
                    shade_surface_environment
                };
                let Some(shaded) = shade(
                    &sample,
                    &material,
                    prepared.ambient_rgb(),
                    &lights[..light_count],
                    prepared.environment(),
                )?
                else {
                    bump(&mut stats.camera_mask_discarded, 1)?;
                    continue;
                };
                if blending {
                    // Source-over uses premultiplied linear colors; depth remains read-only.
                    let inverse = 1.0 - shaded[3];
                    let destination = color[index];
                    let blended = std::array::from_fn(|i| shaded[i] + destination[i] * inverse);
                    color[index] = if *scene_linear {
                        blended
                    } else {
                        half_round(blended)
                    };
                } else {
                    // Alpha discard precedes both writes; represented-depth ties are declaration ordered.
                    depth[index] = fragment.depth;
                    // Reuse the scratch colour target for the AOV's linear unlit emission.
                    color[index] = if *capture_emission {
                        let [r, g, b] = material.emissive_rgb;
                        [r, g, b, 1.0]
                    } else if *scene_linear {
                        shaded
                    } else {
                        half_round(shaded)
                    };
                    if shadow_catcher.is_some() {
                        // AOVs reuse scratch alpha after the same depth and mask decisions as beauty.
                        color[index][3] =
                            catcher_light.map_or(1.0, |light| lights[light].visibility);
                    }
                    // Mark only accepted opaque or masked fragments, including depth 1.
                    if let Some(coverage) = coverage.as_deref_mut() {
                        coverage[index] = 1;
                    }
                    if let Some(ids) = object_ids.as_deref_mut() {
                        ids[index] = draw.object_id;
                    }
                    if let Some(motion) = motion.as_mut() {
                        // Next clip is interpolated using the current surface's perspective weights.
                        motion.values[index] = if stationary {
                            // Identical unjittered triangles have exactly zero motion, even after packing.
                            [0.0; 2]
                        } else {
                            motion_displacement(
                                &fragment.attributes[N - 4..],
                                size,
                                [x, y],
                                motion.sample_offset,
                            )
                        };
                    }
                    // Share interpolated view normals and backface handling with beauty shading.
                    if let Some(normals) = view_normals.as_deref_mut() {
                        normals[index] = super::shading::normalized(normal).unwrap_or([0.0; 3]);
                    }
                }
                bump(&mut stats.camera_written_samples, 1)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::prepare::PreparationBudget3d;
    use rve_animation::{Easing, Keyframe};
    use rve_core::FrameSample;
    use rve_scene::{scene3d::*, scene3d_eval::sample_scene3d};

    #[test]
    fn motion_projects_next_clip_from_the_selected_fixed_four_sample() {
        // The sample sits at (2.25, 1.75), then moves to (5.0, -2.0).
        let motion = motion_displacement(&[1.5, 2.0, 0.5, 1.0], [4, 4], [2, 1], [0.25, 0.75]);
        assert_eq!(motion, [2.75, -3.75]);
        // A point behind the camera has no usable perspective projection.
        assert_eq!(
            motion_displacement(&[1.0, 2.0, 0.5, 0.0], [4, 4], [2, 1], [0.25, 0.75]),
            [0.0; 2]
        );
    }

    fn fixture() -> Scene3d {
        // A front-facing XY square exactly spans the orthographic color viewport.
        let vertices = [
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [-1.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ]
        .map(|position| Vertex3d {
            position,
            normal: [0.0, 0.0, 1.0],
            color: [1.0; 4],
        });
        Scene3d {
            environment_asset: None,
            width: 4,
            height: 4,
            clear_rgba: [0.0; 4],
            samples: SpatialSamples3d::Center,
            meshes: vec![Mesh3d {
                id: "square".into(),
                source: MeshSource3d::Indexed {
                    vertices: vertices.to_vec(),
                    triangles: vec![[0, 1, 2], [1, 3, 2]],
                },
            }],
            materials: vec![
                Material3d {
                    pbr: None,
                    id: "red".into(),
                    base_rgba: [1.0, 0.0, 0.0, 1.0],
                    alpha: AlphaMode3d::Opaque {},
                    diffuse: 1.0,
                    specular_rgb: [0.0; 3],
                    shininess: 1.0,
                    cull: CullMode3d::Back,
                },
                Material3d {
                    pbr: None,
                    id: "blue".into(),
                    base_rgba: [0.0, 0.0, 1.0, 1.0],
                    alpha: AlphaMode3d::Opaque {},
                    diffuse: 1.0,
                    specular_rgb: [0.0; 3],
                    shininess: 1.0,
                    cull: CullMode3d::Back,
                },
            ],
            objects: vec![object("red", "red", -3.0)],
            camera: Camera3d {
                focus_object: None,
                depth_of_field: None,
                atmosphere: None,
                pose: Pose3d {
                    translation: [0.0; 3],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                animations: PoseAnimation3d {
                    translation: vec![],
                    rotation: vec![],
                },
                projection: Projection3d::Orthographic { vertical_span: 2.0 },
                near: 1.0,
                far: 9.0,
            },
            ambient_rgb: [1.0; 3],
            lights: vec![],
        }
    }
    fn object(id: &str, material: &str, z: f64) -> Object3d {
        Object3d {
            id: id.into(),
            mesh: "square".into(),
            material: material.into(),
            transform: Transform3d {
                translation: [0.0, 0.0, z],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            },
            animations: TransformAnimation3d {
                translation: vec![],
                scale: vec![],
                rotation: vec![],
            },
            casts_shadow: false,
            receives_shadow: false,
        }
    }
    fn prepare(scene: &Scene3d, frame: u64) -> PreparedScene3d {
        let state = sample_scene3d(
            scene,
            FrameSample::integer(frame),
            20,
            &SourceLimits3d::default(),
            "test",
        )
        .unwrap();
        PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap()
    }
    fn render(scene: &Scene3d, frame: u64) -> CpuViewport3d {
        CpuViewport3d::render(&prepare(scene, frame), MAX_OWNED_BYTES).unwrap()
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn scene_linear_gpu_readback_validates_shape_channels_and_actual_budget() {
        let pixels = vec![[2.25, 0.5, 0.0, 0.5]];
        let pointer = pixels.as_ptr();
        let viewport = CpuViewport3d::from_scene_linear_pixels([1, 1], pixels, 1024).unwrap();
        // The caller's allocation becomes the viewport without copying HDR samples.
        assert_eq!(viewport.linear_premultiplied().as_ptr(), pointer);
        assert_eq!(viewport.linear_premultiplied()[0], [2.25, 0.5, 0.0, 0.5]);
        assert!(CpuViewport3d::from_scene_linear_pixels([2, 1], vec![[0.0; 4]], 1024).is_err());
        assert!(
            CpuViewport3d::from_scene_linear_pixels([1, 1], vec![[f32::NAN; 4]], 1024).is_err()
        );
        assert!(
            CpuViewport3d::from_scene_linear_pixels([1, 1], vec![[0.0, 0.0, 0.0, 1.1]], 1024)
                .is_err()
        );
        assert!(matches!(
            CpuViewport3d::from_scene_linear_pixels([1, 1], vec![[0.0; 4]], 1),
            Err(CpuExecutionError3d::Budget)
        ));
    }

    #[test]
    fn scene_linear_preserves_hdr_and_f32_precision_across_blending_and_samples() {
        let mut scene = fixture();
        scene.ambient_rgb = [0.25; 3];
        scene.lights.push(DirectionalLight3d {
            position_tracks: vec![],
            emitter: None,
            id: "key".into(),
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: vec![],
            linear_rgb: [1.0; 3],
            intensity: 2.0,
            intensity_keys: vec![],
            shadow: Shadow3d::None {},
        });
        for samples in [SpatialSamples3d::Center, SpatialSamples3d::Fixed4] {
            scene.samples = samples;
            let prepared = prepare(&scene, 0);
            let normal = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
            let linear = CpuViewport3d::render_scene_linear(&prepared, MAX_OWNED_BYTES).unwrap();
            assert_eq!(normal.linear_premultiplied()[5], [1.0, 0.0, 0.0, 1.0]);
            assert_eq!(linear.linear_premultiplied()[5], [2.25, 0.0, 0.0, 1.0]);

            scene.materials[0].alpha = AlphaMode3d::Blend {};
            scene.materials[0].base_rgba[3] = 0.5;
            scene.objects.push(object("background", "blue", -4.0));
            let blended =
                CpuViewport3d::render_scene_linear(&prepare(&scene, 0), MAX_OWNED_BYTES).unwrap();
            assert_eq!(blended.linear_premultiplied()[5], [1.125, 0.0, 1.125, 1.0]);
            scene.objects.pop();
            scene.materials[0].alpha = AlphaMode3d::Opaque {};
            scene.materials[0].base_rgba[3] = 1.0;
        }

        // The ordinary viewport deliberately rounds to RGBA16Float; linear retains f32.
        scene.samples = SpatialSamples3d::Center;
        scene.lights.clear();
        scene.ambient_rgb = [0.3; 3];
        let prepared = prepare(&scene, 0);
        let normal = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
        let linear = CpuViewport3d::render_scene_linear(&prepared, MAX_OWNED_BYTES).unwrap();
        assert_eq!(linear.linear_premultiplied()[5][0], 0.3_f32);
        assert_ne!(normal.linear_premultiplied()[5][0], 0.3_f32);
    }

    #[test]
    fn motion_aov_tracks_the_visible_sample_and_preserves_its_identity() {
        for samples in [SpatialSamples3d::Center, SpatialSamples3d::Fixed4] {
            let mut scene = fixture();
            scene.samples = samples;
            scene.objects[0].animations.translation.push(AxisTrack3d {
                axis: Axis3d::X,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        value: 0.0,
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: 1,
                        value: 0.5,
                        easing: Easing::Linear,
                    },
                ],
            });
            let limits = SourceLimits3d::default();
            let current =
                sample_scene3d(&scene, FrameSample::integer(0), 20, &limits, "test").unwrap();
            let next =
                sample_scene3d(&scene, FrameSample::integer(1), 20, &limits, "test").unwrap();
            let prepared =
                PreparedScene3d::prepare(&current, PreparationBudget3d::default()).unwrap();
            let sidecar = crate::scene3d::prepare::PreparedMotion3d::prepare(
                &current,
                &next,
                &prepared,
                None,
                PreparationBudget3d::default(),
            )
            .unwrap();
            let outputs = DepthOutputs3d {
                object_ids: true,
                ..Default::default()
            };
            let result =
                CpuViewport3d::render_depth_motion(&prepared, MAX_OWNED_BYTES, outputs, &sidecar)
                    .unwrap();
            for index in [5, 6, 9, 10] {
                assert_eq!(result.object_ids().unwrap()[index], 1);
                let [x, y] = result.motion().unwrap()[index];
                assert!(
                    (x - 1.0).abs() < 1.0e-5 && y.abs() < 1.0e-5,
                    "{samples:?} {index}: {x}, {y}"
                );
            }
            let mut other = scene.clone();
            other.clear_rgba = [1.0, 0.0, 0.0, 1.0];
            let mismatched = prepare(&other, 0);
            assert!(
                CpuViewport3d::render_depth_motion(&mismatched, MAX_OWNED_BYTES, outputs, &sidecar)
                    .is_err()
            );
        }
    }

    #[test]
    fn motion_aov_static_geometry_is_exactly_zero_across_distinct_times() {
        let mut scene = fixture();
        scene.width = 29;
        scene.height = 23;
        scene.samples = SpatialSamples3d::Fixed4;
        scene.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: 57.0,
        };
        scene.objects[0].transform.translation = [0.17, -0.13, -3.0];
        let limits = SourceLimits3d::default();
        let current = sample_scene3d(&scene, FrameSample::integer(0), 20, &limits, "test").unwrap();
        let next = sample_scene3d(&scene, FrameSample::integer(1), 20, &limits, "test").unwrap();
        let prepared = PreparedScene3d::prepare(&current, PreparationBudget3d::default()).unwrap();
        let sidecar = crate::scene3d::prepare::PreparedMotion3d::prepare(
            &current,
            &next,
            &prepared,
            None,
            PreparationBudget3d::default(),
        )
        .unwrap();
        let result = CpuViewport3d::render_depth_motion(
            &prepared,
            MAX_OWNED_BYTES,
            DepthOutputs3d::default(),
            &sidecar,
        )
        .unwrap();
        assert!(result.coverage().iter().any(|&coverage| coverage > 0));
        assert!(
            result
                .motion()
                .unwrap()
                .iter()
                .all(|&value| value == [0.0, 0.0])
        );
    }

    #[test]
    fn specular_environment_work_is_charged_per_pbr_draw_and_spatial_pass() {
        let mut scene = fixture();
        scene.environment_asset = Some("environment".into());
        scene.samples = SpatialSamples3d::Fixed4;
        scene.objects.push(object("blue", "blue", -3.5));
        scene.materials[0].pbr = Some(PbrMaterial3d {
            metallic: 0.6,
            roughness: 0.4,
            emissive_rgb: [0.0; 3],
            normal_scale: 1.0,
            ..Default::default()
        });
        let plan = prepare(&scene, 0);
        let stats = plan.stats();
        assert!(stats.specular_environment_candidate_samples > 0);
        assert_eq!(plan.camera_passes().len(), 4);
        let mut per_pass_candidates = Vec::new();
        for pass in plan.camera_passes() {
            let mut candidates = 0;
            for draw in pass
                .draws()
                .iter()
                .filter(|draw| draw.material.pbr.is_some())
            {
                let start = draw.first_vertex as usize;
                let end = start + draw.vertex_count as usize;
                for triangle in pass.vertices()[start..end].chunks_exact(3) {
                    if let Some(raster) = RasterTriangle3d::new(
                        std::array::from_fn(|index| triangle[index].raster_vertex()),
                        plan.size(),
                        draw.winding_reversed,
                        draw.cull_back,
                    )
                    .unwrap()
                    {
                        candidates += raster.covered_samples_upper_bound();
                    }
                }
            }
            assert!(candidates > 0);
            per_pass_candidates.push(candidates);
        }
        assert_eq!(
            stats.specular_environment_candidate_samples,
            per_pass_candidates.iter().sum::<u64>()
        );

        // The overlapping legacy draw must remain charged for diffuse work only.
        let mut legacy = scene.clone();
        legacy.materials[0].pbr = None;
        let legacy_stats = prepare(&legacy, 0).stats();
        assert_eq!(legacy_stats.specular_environment_candidate_samples, 0);
        assert_eq!(
            stats.color_candidate_samples,
            legacy_stats.color_candidate_samples
        );
        assert_eq!(
            stats.model_work - legacy_stats.model_work,
            stats.specular_environment_candidate_samples * 160
        );

        let mut without_legacy = scene.clone();
        without_legacy.objects.pop();
        let single = prepare(&without_legacy, 0).stats();
        assert_eq!(
            stats.specular_environment_candidate_samples,
            single.specular_environment_candidate_samples
        );
        let mut no_environment = scene.clone();
        no_environment.environment_asset = None;
        assert_eq!(
            prepare(&no_environment, 0)
                .stats()
                .specular_environment_candidate_samples,
            0
        );

        // Geometry preparation supplies the shared allowance for beauty and AOV entry points.
        let state = sample_scene3d(
            &scene,
            FrameSample::integer(0),
            20,
            &SourceLimits3d::default(),
            "test",
        )
        .unwrap();
        let exact = PreparationBudget3d {
            remaining_model_work: stats.model_work,
            ..PreparationBudget3d::default()
        };
        assert!(PreparedScene3d::prepare(&state, exact).is_ok());
        assert!(
            PreparedScene3d::prepare(
                &state,
                PreparationBudget3d {
                    remaining_model_work: stats.model_work - 1,
                    ..exact
                },
            )
            .is_err()
        );
        assert!(CpuViewport3d::render(&plan, MAX_OWNED_BYTES).is_ok());
        assert!(CpuViewport3d::render_depth_with_normals(&plan, MAX_OWNED_BYTES, true).is_ok());
    }

    // On this 4×4 orthographic viewport the rectangle covers x=[0.5,3.5], y=[1,3].
    // Both middle rows contain two quarter-offset samples at each side and all four inside.
    const PARTIAL_SCALE: [f64; 3] = [0.75, 0.5, 1.0];
    const PARTIAL_COVERAGE: [u8; 16] = [0, 0, 0, 0, 2, 4, 4, 2, 2, 4, 4, 2, 0, 0, 0, 0];

    #[test]
    fn depth_aov_rejects_thin_lens_instead_of_mislabeling_coverage() {
        let mut scene = fixture();
        scene.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: 60.0,
        };
        scene.camera.depth_of_field = Some(rve_scene::scene3d::DepthOfField3d {
            aperture_radius: 0.1,
            focus_distance: 3.0,
            post_process: false,
        });
        let prepared = prepare(&scene, 0);
        assert!(prepared.has_depth_of_field());
        // Depth coverage is defined for a pinhole rather than multiple lens origins.
        assert!(CpuViewport3d::render_depth(&prepared, MAX_OWNED_BYTES).is_err());
    }

    #[test]
    fn object_id_aov_uses_actual_draw_provenance_and_depth_mask_rules() {
        let mut scene = fixture();
        // Two objects deliberately share both geometry and material.
        scene.objects.push(object("near", "red", -2.0));
        let prepared = prepare(&scene, 0);
        let plain = CpuViewport3d::render_depth(&prepared, MAX_OWNED_BYTES).unwrap();
        assert!(plain.object_ids().is_none());
        let tagged =
            CpuViewport3d::render_depth_with_object_ids(&prepared, MAX_OWNED_BYTES).unwrap();
        assert!(tagged.object_ids().unwrap().iter().all(|&id| id == 2));
        assert_eq!(plain.depth_ndc(), tagged.depth_ndc());
        assert_eq!(plain.coverage(), tagged.coverage());
        // Masked rejection keeps the farther object's provenance.
        scene.materials.push(scene.materials[0].clone());
        scene.materials[2].id = "masked".into();
        scene.materials[2].alpha = AlphaMode3d::Mask { cutoff: 0.5 };
        scene.materials[2].base_rgba[3] = 0.0;
        scene.objects[1].material = "masked".into();
        let masked =
            CpuViewport3d::render_depth_with_object_ids(&prepare(&scene, 0), MAX_OWNED_BYTES)
                .unwrap();
        assert!(masked.object_ids().unwrap().iter().all(|&id| id == 1));
        // Same-depth declarations retain the beauty rasterizer's later-draw rule.
        scene.objects[1].material = "red".into();
        scene.objects[1].transform.translation[2] = -3.0;
        let tied =
            CpuViewport3d::render_depth_with_object_ids(&prepare(&scene, 0), MAX_OWNED_BYTES)
                .unwrap();
        assert!(tied.object_ids().unwrap().iter().all(|&id| id == 2));
        scene.samples = SpatialSamples3d::Fixed4;
        scene.objects[1].transform.scale = PARTIAL_SCALE;
        scene.objects[0].transform.scale = PARTIAL_SCALE;
        let partial =
            CpuViewport3d::render_depth_with_object_ids(&prepare(&scene, 0), MAX_OWNED_BYTES)
                .unwrap();
        assert_eq!(partial.coverage(), PARTIAL_COVERAGE);
        for (&id, &covered) in partial.object_ids().unwrap().iter().zip(&PARTIAL_COVERAGE) {
            assert_eq!(id, if covered == 0 { 0 } else { 2 });
        }
        assert!(CpuViewport3d::render_depth_with_object_ids(&prepare(&scene, 0), 1).is_err());
        // Occlusion changes over time while IDs remain anchored to source order.
        scene.samples = SpatialSamples3d::Center;
        scene.objects[0].transform.scale = [1.0; 3];
        scene.objects[1].transform.scale = [1.0; 3];
        scene.objects[1].animations.translation = vec![AxisTrack3d {
            axis: Axis3d::Z,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: -2.0,
                    easing: Easing::Linear,
                },
                Keyframe {
                    frame: 1,
                    value: -4.0,
                    easing: Easing::Linear,
                },
            ],
        }];
        let first =
            CpuViewport3d::render_depth_with_object_ids(&prepare(&scene, 0), MAX_OWNED_BYTES)
                .unwrap();
        let second =
            CpuViewport3d::render_depth_with_object_ids(&prepare(&scene, 1), MAX_OWNED_BYTES)
                .unwrap();
        assert!(first.object_ids().unwrap().iter().all(|&id| id == 2));
        assert!(second.object_ids().unwrap().iter().all(|&id| id == 1));
    }

    #[test]
    fn depth_aov_tracks_nearest_mask_and_png_without_changing_beauty() {
        let mut scene = fixture();
        scene.objects.push(object("near", "blue", -2.0));
        let prepared = prepare(&scene, 0);
        let before = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
        let aov = CpuViewport3d::render_depth(&prepared, MAX_OWNED_BYTES).unwrap();
        assert_eq!(aov.size(), [4, 4]);
        assert_eq!(aov.sample_count(), 1);
        assert!(aov.coverage().iter().all(|&c| c == 1));
        // Orthographic near=1, far=9, nearest surface is 2 units away.
        assert!(aov.depth_ndc().iter().all(|&d| (d - 0.125).abs() < 0.0001));
        let after = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
        assert_eq!(before.linear_premultiplied(), after.linear_premultiplied());
        let mut encoded = Vec::new();
        aov.write_png(&mut encoded).unwrap();
        let mut decoder = png::Decoder::new(std::io::Cursor::new(encoded))
            .read_info()
            .unwrap();
        let mut decoded = vec![0; decoder.output_buffer_size().unwrap()];
        let info = decoder.next_frame(&mut decoded).unwrap();
        assert_eq!(info.color_type, png::ColorType::GrayscaleAlpha);
        assert_eq!(info.bit_depth, png::BitDepth::Sixteen);
        assert_eq!(&decoded[..4], &[0x20, 0x00, 0xff, 0xff]);

        // A discarded near fragment must not replace the far surface's depth.
        scene.materials[1].alpha = AlphaMode3d::Mask { cutoff: 0.5 };
        scene.materials[1].base_rgba[3] = 0.0;
        let masked = CpuViewport3d::render_depth(&prepare(&scene, 0), MAX_OWNED_BYTES).unwrap();
        assert!(
            masked
                .depth_ndc()
                .iter()
                .all(|&d| (d - 0.25).abs() < 0.0001)
        );
    }

    #[test]
    fn depth_aov_resolves_spatial_coverage_and_rejects_blend() {
        let mut scene = fixture();
        scene.samples = SpatialSamples3d::Fixed4;
        scene.objects[0].transform.scale = PARTIAL_SCALE;
        let prepared = prepare(&scene, 0);
        let aov = CpuViewport3d::render_depth(&prepared, MAX_OWNED_BYTES).unwrap();
        assert_eq!(aov.sample_count(), 4);
        assert_eq!(aov.coverage(), PARTIAL_COVERAGE);
        assert!(CpuViewport3d::render_depth(&prepared, 1).is_err());
        scene.materials[0].alpha = AlphaMode3d::Blend {};
        assert!(CpuViewport3d::render_depth(&prepare(&scene, 0), MAX_OWNED_BYTES).is_err());
    }

    #[test]
    fn uhd_pixel_count_has_a_shared_checked_ceiling() {
        assert_eq!(pixel_count([3840, 2160]).unwrap(), 8_294_400);
        assert_eq!(pixel_count([4096, 2048]).unwrap(), 8_388_608);
        assert!(pixel_count([4096, 2049]).is_err());
        assert!(pixel_count([u32::MAX, u32::MAX]).is_err());
    }

    // This opt-in test allocates a real UHD target and requires an available Metal device.
    #[cfg(all(feature = "gpu", target_os = "macos"))]
    #[test]
    #[ignore = "allocates UHD CPU and Metal render targets"]
    fn native_uhd_real_cpu_and_metal_respect_budgets() {
        use crate::scene3d::gpu::{GpuHeadroom3d, GpuNative3d};
        use std::{sync::mpsc, time::Duration};

        let mut scene = fixture();
        scene.width = 3840;
        scene.height = 2160;
        scene.samples = SpatialSamples3d::Fixed4;
        let prepared = prepare(&scene, 0);
        let nominal = CpuViewport3d::preflight(&prepared, MAX_OWNED_BYTES).unwrap();
        assert!(matches!(
            CpuViewport3d::preflight(&prepared, nominal - 1),
            Err(CpuExecutionError3d::Budget)
        ));
        let cpu = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
        assert!(cpu.peak_owned_bytes() >= nominal);
        let points = [[0_u32, 0_u32], [1920, 1080], [3839, 2159]];
        let expected: Vec<_> = points
            .iter()
            .map(|[x, y]| cpu.linear_premultiplied()[(y * scene.width + x) as usize])
            .collect();
        assert_eq!(expected, vec![[0.0; 4], [1.0, 0.0, 0.0, 1.0], [0.0; 4]]);

        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("native-uhd-parity-test"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .unwrap();
        let gpu = GpuNative3d::new(&device, &adapter).unwrap();
        let headroom = GpuHeadroom3d {
            owned_bytes: MAX_OWNED_BYTES - cpu.retained_bytes(),
            metadata_bytes: 128 * 1024 * 1024 - prepared.retained_bytes(),
        };
        let receipt = gpu.preflight_prepared(&prepared, headroom).unwrap();
        let readback_bytes = u64::from(scene.width) * u64::from(scene.height) * 16;
        assert!(
            receipt
                .peak_bound_bytes
                .checked_add(readback_bytes)
                .unwrap()
                <= headroom.owned_bytes
        );
        assert!(
            gpu.preflight_prepared(
                &prepared,
                GpuHeadroom3d {
                    owned_bytes: receipt.peak_bound_bytes - 1,
                    ..headroom
                }
            )
            .is_err()
        );
        let encoded = gpu.encode_prepared(&device, &prepared, headroom).unwrap();
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native-uhd-full-frame-readback"),
            size: readback_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        // Diagnostic readback is test-only and charged separately from the production receipt.
        copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &staging, 0, readback_bytes);
        let submission = queue.submit([encoded.commands, copy.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(60)),
            })
            .unwrap();
        receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap();
        let data = staging.slice(..).get_mapped_range().unwrap();
        for (index, pixel) in data.chunks_exact(16).enumerate() {
            let actual: [f32; 4] = std::array::from_fn(|i| {
                f32::from_le_bytes(pixel[i * 4..i * 4 + 4].try_into().unwrap())
            });
            assert_eq!(actual, cpu.linear_premultiplied()[index], "pixel {index}");
        }
        eprintln!(
            "UHD native CPU nominal={} peak_owned={} retained={} GPU tracked={} peak_bound={} test_readback={} adapter={:?}",
            nominal,
            cpu.peak_owned_bytes(),
            cpu.retained_bytes(),
            receipt.tracked_resource_bytes,
            receipt.peak_bound_bytes,
            readback_bytes,
            adapter.get_info()
        );
    }

    #[test]
    fn real_triangles_cover_square_and_depth_selects_nearer_surface_in_both_orders() {
        let mut scene = fixture();
        scene.objects.push(object("blue", "blue", -4.0));
        let first = render(&scene, 0);
        assert!(
            first
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [1.0, 0.0, 0.0, 1.0])
        );
        assert!(first.stats().camera_depth_rejected > 0);
        scene.objects.reverse();
        let reverse = render(&scene, 0);
        assert_eq!(first.linear_premultiplied(), reverse.linear_premultiplied());
        assert_eq!(first.stats().camera_written_samples, 16);
    }

    #[test]
    fn blend_draws_follow_opaque_depth_and_declared_source_over_order() {
        let mut scene = fixture();
        scene.materials[0].alpha = AlphaMode3d::Blend {};
        scene.materials[0].base_rgba[3] = 0.5;
        // An opaque far surface is drawn after the blend in source order but must establish depth first.
        scene.objects.push(object("blue", "blue", -4.0));
        let mixed = render(&scene, 0);
        assert!(
            mixed
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [0.5, 0.0, 0.5, 1.0])
        );
        // Fractional ties survive LessEqual; alpha zero and one have exact endpoints.
        scene.objects[1].transform.translation[2] = -3.0;
        assert_eq!(
            render(&scene, 0).linear_premultiplied(),
            mixed.linear_premultiplied()
        );
        scene.materials[0].base_rgba[3] = 0.0;
        assert!(
            render(&scene, 0)
                .linear_premultiplied()
                .iter()
                .all(|p| *p == [0.0, 0.0, 1.0, 1.0])
        );
        scene.materials[0].base_rgba[3] = 1.0;
        assert!(
            render(&scene, 0)
                .linear_premultiplied()
                .iter()
                .all(|p| *p == [1.0, 0.0, 0.0, 1.0])
        );
        scene.materials[0].base_rgba[3] = 0.5;
        // An opaque surface in front rejects the blend regardless of declaration order.
        scene.objects[1].transform.translation[2] = -2.0;
        assert!(
            render(&scene, 0)
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [0.0, 0.0, 1.0, 1.0])
        );
        // Two fractional surfaces use declaration order and do not write depth.
        scene.materials[1].alpha = AlphaMode3d::Blend {};
        scene.materials[1].base_rgba[3] = 0.5;
        let red_then_blue = render(&scene, 0);
        assert!(
            red_then_blue
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [0.25, 0.0, 0.5, 0.75])
        );
        scene.objects.reverse();
        assert!(
            render(&scene, 0)
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [0.5, 0.0, 0.25, 0.75])
        );
        // Fractional shadow casters are rejected before preparation.
        scene.objects[0].casts_shadow = true;
        assert!(
            sample_scene3d(
                &scene,
                FrameSample::integer(0),
                20,
                &SourceLimits3d::default(),
                "test"
            )
            .is_err()
        );
    }

    #[test]
    fn exact_depth_tie_uses_later_draw_and_far_plane_survives_clear_depth() {
        let mut scene = fixture();
        scene.objects[0].transform.translation[2] = -9.0;
        scene.objects.push(object("blue", "blue", -9.0));
        assert!(
            render(&scene, 0)
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [0.0, 0.0, 1.0, 1.0])
        );
    }

    #[test]
    fn masked_near_surface_cannot_hide_opaque_far_surface() {
        let mut scene = fixture();
        scene.materials[0].alpha = AlphaMode3d::Mask { cutoff: 0.5 };
        scene.materials[0].base_rgba[3] = 0.25;
        scene.objects.push(object("blue", "blue", -4.0));
        let output = render(&scene, 0);
        assert!(
            output
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [0.0, 0.0, 1.0, 1.0])
        );
        assert_eq!(output.stats().camera_mask_discarded, 16);
        // Equality is retained, including the near depth write.
        scene.materials[0].base_rgba[3] = 0.5;
        assert!(
            render(&scene, 0)
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [1.0, 0.0, 0.0, 1.0])
        );
    }

    #[test]
    fn fixed_four_pass_clear_rounds_to_binary16_before_float_resolve() {
        let mut scene = fixture();
        scene.objects.clear();
        scene.samples = SpatialSamples3d::Fixed4;
        scene.clear_rgba = [0.0, 0.0, 0.0, 0.2];
        let output = render(&scene, 0);
        // IEEE binary16 nearest-even encoding of 0.2 is exactly 0x3266.
        assert!(
            output
                .linear_premultiplied()
                .iter()
                .all(|pixel| *pixel == [0.0, 0.0, 0.0, 0.199_951_17])
        );
        assert_eq!(output.stats(), CpuExecutionStats3d::default());
    }

    #[test]
    fn actual_capacity_peak_is_an_exact_headroom_boundary_and_output_owns_only_one_plane() {
        let prepared = prepare(&fixture(), 0);
        let nominal = CpuViewport3d::preflight(&prepared, MAX_OWNED_BYTES).unwrap();
        assert!(matches!(
            CpuViewport3d::preflight(&prepared, nominal - 1),
            Err(CpuExecutionError3d::Budget)
        ));
        let first = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
        assert!(first.peak_owned_bytes() >= nominal);
        assert_eq!(
            first.retained_bytes(),
            (size_of::<CpuViewport3d>() + 16 * size_of::<[f32; 4]>()) as u64
        );
        assert!(matches!(
            CpuViewport3d::render(&prepared, first.peak_owned_bytes() - 1),
            Err(CpuExecutionError3d::Budget)
        ));
        let exact = CpuViewport3d::render(&prepared, first.peak_owned_bytes()).unwrap();
        assert_eq!(first.linear_premultiplied(), exact.linear_premultiplied());
        assert!(matches!(
            CpuViewport3d::render(&prepared, 0),
            Err(CpuExecutionError3d::Budget)
        ));
    }

    #[test]
    fn real_shadow_map_darkens_analytic_receiver_region_and_moves_with_caster() {
        let mut scene = fixture();
        scene.width = 16;
        scene.height = 16;
        scene.materials[0].base_rgba = [1.0; 4];
        scene.ambient_rgb = [0.1; 3];
        scene.objects[0].receives_shadow = true;
        let mut caster = object("caster", "red", -2.5);
        caster.transform.scale = [0.25; 3];
        caster.casts_shadow = true;
        caster.animations.translation.push(AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 0.0,
                    easing: Easing::Linear,
                },
                Keyframe {
                    frame: 10,
                    value: 0.5,
                    easing: Easing::Linear,
                },
            ],
        });
        scene.objects.push(caster);
        let angle = std::f64::consts::FRAC_PI_8;
        scene.lights.push(DirectionalLight3d {
            position_tracks: vec![],
            emitter: None,
            id: "light".into(),
            rotation_xyzw: [0.0, angle.sin(), 0.0, angle.cos()],
            rotation_keys: vec![],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            intensity_keys: vec![],
            shadow: Shadow3d::Orthographic {
                origin: [2.0, 0.0, 2.0],
                origin_translation_tracks: vec![],
                vertical_span: 4.0,
                near: 0.1,
                far: 10.0,
                resolution: 64,
                bias_ndc: 0.001,
                filter: ShadowFilter3d::One,
            },
        });
        let initial = render(&scene, 0);
        let moved = render(&scene, 10);
        // Light is (+X,+Z): the z=-2.5 caster projects 0.5 units left onto z=-3.
        // Pixel (3,8) is x=-0.5625, outside the visible caster but inside that initial shadow.
        let receiver = 8 * 16 + 3;
        assert_eq!(
            initial.linear_premultiplied()[receiver],
            [0.099_975_586, 0.099_975_586, 0.099_975_586, 1.0]
        );
        assert!(moved.linear_premultiplied()[receiver][0] > 0.8);
        assert!(initial.linear_premultiplied()[8 * 16 + 12][0] > 0.8);
        assert!(initial.stats().shadow_written_samples > 0);
        // The selected floor's matte follows the moving caster and stays clear on other objects.
        let matte = |frame| {
            CpuViewport3d::render_depth_outputs(
                &prepare(&scene, frame),
                u64::MAX,
                DepthOutputs3d {
                    shadow_catcher: std::num::NonZeroU32::new(1),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let start = matte(0);
        let pixels = start.shadow_catcher().unwrap();
        assert_eq!(pixels[receiver], 1.0);
        assert_eq!(pixels[8 * 16 + 8], 0.0);
        assert_eq!(matte(10).shadow_catcher().unwrap()[receiver], 0.0);
    }

    #[test]
    fn nonmonotonic_repeated_execution_is_byte_stable_without_frame_history() {
        let scene = fixture();
        let a = render(&scene, 0);
        let _b = render(&scene, 19);
        let repeat = render(&scene, 0);
        assert_eq!(a.linear_premultiplied(), repeat.linear_premultiplied());
        assert_eq!(a.stats(), repeat.stats());
        assert_eq!(a.peak_owned_bytes(), repeat.peak_owned_bytes());
    }

    #[test]
    fn native_cpu_viewport_uses_existing_float_raster_and_gradient_sampling() {
        let scene = fixture();
        let viewport = render(&scene, 0);
        let raster = crate::pixel::PreparedRaster {
            filter: rve_scene::RasterFilter::Bilinear,
            strict: None,
            native: [4, 4],
            indexed: None,
            palette: None,
            region: None,
        };
        let gradient = rve_scene::Gradient::Linear {
            start: [0.0, 0.0],
            end: [4.0, 0.0],
            stops: vec![
                rve_scene::GradientStop {
                    offset: 0.0,
                    color: [0.0, 0.0, 0.0, 1.0],
                },
                rve_scene::GradientStop {
                    offset: 1.0,
                    color: [1.0; 4],
                },
            ],
        };
        for y in 0..8 {
            for x in 0..8 {
                // A horizontal 2x scale and downward 2px translation map target centers to local space.
                let local = [(f64::from(x) + 0.5) / 2.0, f64::from(y) + 0.5 - 2.0];
                let source = crate::paint::sample_raster(
                    &raster,
                    viewport.linear_premultiplied(),
                    [x, y],
                    local,
                    [4.0; 2],
                    [0.25, 0.5],
                );
                let modulation = crate::paint::gradient(Some(&gradient), local[0], local[1]);
                let painted = std::array::from_fn::<_, 4, _>(|i| source[i] * modulation[i]);
                let expected = if (2..6).contains(&y) {
                    [(x as f32 + 0.5) / 8.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0; 4]
                };
                assert_eq!(painted, expected, "{x},{y}");
            }
        }
    }

    #[cfg(all(feature = "gpu", target_os = "macos"))]
    #[test]
    fn actual_metal_and_cpu_use_the_same_prepared_scene_geometry() {
        use crate::scene3d::gpu::{GpuHeadroom3d, GpuNative3d};
        use std::{sync::mpsc, time::Duration};

        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("native-3d-cpu-metal-test"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .unwrap();
        eprintln!("native 3D CPU/Metal adapter: {:?}", adapter.get_info());
        let gpu = GpuNative3d::new(&device, &adapter).unwrap();
        let compare = |scene: &Scene3d, frame| {
            let prepared = prepare(scene, frame);
            let cpu = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
            let headroom = GpuHeadroom3d {
                owned_bytes: MAX_OWNED_BYTES - cpu.retained_bytes(),
                metadata_bytes: 128 * 1024 * 1024 - prepared.retained_bytes(),
            };
            let admission = gpu.preflight_prepared(&prepared, headroom).unwrap();
            assert!(
                gpu.preflight_prepared(
                    &prepared,
                    GpuHeadroom3d {
                        owned_bytes: admission.peak_bound_bytes - 1,
                        ..headroom
                    }
                )
                .is_err()
            );
            let encoded = gpu.encode_prepared(&device, &prepared, headroom).unwrap();
            assert!(encoded.viewport.receipt().peak_bound_bytes >= admission.peak_bound_bytes);
            let bytes = u64::from(scene.width) * u64::from(scene.height) * 16;
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("test-only native 3D parity readback"),
                size: bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("test-only native 3D parity copy"),
            });
            copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &staging, 0, bytes);
            // This test-only diagnostic readback is outside normal GPU composition.
            let submission = queue.submit([encoded.commands, copy.finish()]);
            let (sender, receiver) = mpsc::sync_channel(1);
            staging
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = sender.send(result);
                });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })
                .unwrap();
            receiver
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
                .unwrap();
            let data = staging.slice(..).get_mapped_range().unwrap();
            let pixels: Vec<[f32; 4]> = data
                .chunks_exact(16)
                .map(|pixel| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(pixel[i * 4..i * 4 + 4].try_into().unwrap())
                    })
                })
                .collect();
            drop(data);
            staging.unmap();
            (cpu.linear_premultiplied().to_vec(), pixels)
        };

        let mut scene = fixture();
        scene.objects.push(object("blue", "blue", -4.0));
        let (cpu, metal) = compare(&scene, 0);
        assert_eq!(cpu, metal, "opaque overlapping squares");
        scene.materials[0].alpha = AlphaMode3d::Mask { cutoff: 0.5 };
        scene.materials[0].base_rgba[3] = 0.25;
        let (cpu, metal) = compare(&scene, 0);
        assert_eq!(cpu, metal, "discarded near square exposes farther square");
        scene.objects.clear();
        scene.samples = SpatialSamples3d::Fixed4;
        scene.clear_rgba = [0.0, 0.0, 0.0, 0.2];
        let (cpu, metal) = compare(&scene, 0);
        assert_eq!(cpu, metal, "four ordered binary16 clear/resolve passes");

        // Independently selected receiver pixels check a real moving caster and shadow map on Metal.
        scene = fixture();
        scene.width = 16;
        scene.height = 16;
        scene.materials[0].base_rgba = [1.0; 4];
        scene.ambient_rgb = [0.1; 3];
        scene.objects[0].receives_shadow = true;
        let mut caster = object("caster", "red", -2.5);
        caster.transform.scale = [0.25; 3];
        caster.casts_shadow = true;
        caster.animations.translation.push(AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 0.0,
                    easing: Easing::Linear,
                },
                Keyframe {
                    frame: 10,
                    value: 0.5,
                    easing: Easing::Linear,
                },
            ],
        });
        scene.objects.push(caster);
        let angle = std::f64::consts::FRAC_PI_8;
        scene.lights.push(DirectionalLight3d {
            position_tracks: vec![],
            emitter: None,
            id: "light".into(),
            rotation_xyzw: [0.0, angle.sin(), 0.0, angle.cos()],
            rotation_keys: vec![],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            intensity_keys: vec![],
            shadow: Shadow3d::Orthographic {
                origin: [2.0, 0.0, 2.0],
                origin_translation_tracks: vec![],
                vertical_span: 4.0,
                near: 0.1,
                far: 10.0,
                resolution: 64,
                bias_ndc: 0.001,
                filter: ShadowFilter3d::One,
            },
        });
        let (cpu_initial, metal_initial) = compare(&scene, 0);
        let (cpu_moved, metal_moved) = compare(&scene, 10);
        let receiver = 8 * 16 + 3;
        for channel in 0..4 {
            assert!(
                (cpu_initial[receiver][channel] - metal_initial[receiver][channel]).abs() <= 0.001
            );
            assert!((cpu_moved[receiver][channel] - metal_moved[receiver][channel]).abs() <= 0.001);
        }
        assert!(metal_initial[receiver][0] < 0.11 && metal_moved[receiver][0] > 0.8);

        // A translucent receiver may receive an opaque caster's real shadow.
        let mut caster_material = scene.materials[0].clone();
        caster_material.id = "opaque-caster".into();
        scene.materials.push(caster_material);
        scene.objects[1].material = "opaque-caster".into();
        scene.materials[0].alpha = AlphaMode3d::Blend {};
        scene.materials[0].base_rgba[3] = 0.5;
        let (cpu_shadow, gpu_shadow) = compare(&scene, 0);
        for channel in 0..4 {
            assert!((cpu_shadow[receiver][channel] - gpu_shadow[receiver][channel]).abs() <= 0.001);
        }
        assert_eq!(gpu_shadow[receiver][3], 0.5);
        scene.objects[0].receives_shadow = false;
        let (cpu_lit, gpu_lit) = compare(&scene, 0);
        for channel in 0..4 {
            assert!((cpu_lit[receiver][channel] - gpu_lit[receiver][channel]).abs() <= 0.001);
        }
        assert!(gpu_lit[receiver][0] > gpu_shadow[receiver][0] + 0.3);

        // Fractional draws test the same real GPU path and its opaque depth attachment.
        scene = fixture();
        scene.materials[0].alpha = AlphaMode3d::Blend {};
        scene.materials[0].base_rgba[3] = 0.5;
        scene.objects.push(object("blue", "blue", -4.0));
        let (cpu, metal) = compare(&scene, 0);
        assert_eq!(cpu, metal, "fractional red over opaque blue");
        assert!(metal.iter().all(|p| *p == [0.5, 0.0, 0.5, 1.0]));
        // Exact ties and alpha endpoints cannot write unexpected depth or color.
        scene.objects[1].transform.translation[2] = -3.0;
        for (alpha, expected) in [(0.0, [0.0, 0.0, 1.0, 1.0]), (1.0, [1.0, 0.0, 0.0, 1.0])] {
            scene.materials[0].base_rgba[3] = alpha;
            let (cpu, gpu) = compare(&scene, 0);
            assert_eq!(cpu, gpu, "blend endpoint {alpha}");
            assert!(gpu.iter().all(|p| *p == expected));
        }
        scene.materials[0].base_rgba[3] = 0.5;
        scene.materials[1].alpha = AlphaMode3d::Blend {};
        scene.materials[1].base_rgba[3] = 0.5;
        let (cpu, first) = compare(&scene, 0);
        assert_eq!(cpu, first, "two fractional draws");
        assert!(first.iter().all(|p| *p == [0.25, 0.0, 0.5, 0.75]));
        scene.objects.reverse();
        let (cpu, second) = compare(&scene, 0);
        assert_eq!(cpu, second, "reversed fractional draw order");
        assert!(second.iter().all(|p| *p == [0.5, 0.0, 0.25, 0.75]));
        assert_ne!(first, second);
        // A nearer masked surface must establish depth before either fractional draw.
        let mut green = scene.materials[0].clone();
        green.id = "mask-green".into();
        green.base_rgba = [0.0, 1.0, 0.0, 0.5];
        green.alpha = AlphaMode3d::Mask { cutoff: 0.5 };
        scene.materials.push(green);
        scene
            .objects
            .insert(1, object("mask-green", "mask-green", -2.0));
        let (cpu, masked) = compare(&scene, 0);
        assert_eq!(cpu, masked, "mask equality occludes fractional layers");
        assert!(masked.iter().all(|p| *p == [0.0, 1.0, 0.0, 1.0]));
        // Dropping below cutoff must reveal the ordered blend stack behind it.
        scene.materials[2].base_rgba[3] = 0.25;
        let (cpu, discarded) = compare(&scene, 0);
        assert_eq!(cpu, discarded, "discarded mask reveals fractional layers");
        assert_eq!(discarded, second);
    }

    #[test]
    fn post_process_dof_runs_single_pass_and_blurs_out_of_focus_depth() {
        let mut scene = fixture();
        scene.width = 32;
        scene.height = 32;
        scene.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: 60.0,
        };
        scene.ambient_rgb = [1.0; 3];
        scene.objects.clear();
        // Background strip at z = -8.0 (far behind focus = 2.5) with sharp vertical edge.
        let mut bg = object("bg", "blue", -8.0);
        bg.transform.scale = [4.0, 8.0, 1.0];
        bg.transform.translation[0] = -4.0;
        scene.objects.push(bg);
        // Foreground strip at z = -2.5 (exact focal plane) with sharp vertical edge.
        let mut fg = object("fg", "red", -2.5);
        fg.transform.scale = [0.8, 0.8, 1.0];
        fg.transform.translation[0] = 0.8;
        scene.objects.push(fg);

        let sharp_plan = prepare(&scene, 0);
        assert_eq!(sharp_plan.camera_passes().len(), 1);
        assert!(sharp_plan.post_process_dof().is_none());
        let sharp_cpu = CpuViewport3d::render(&sharp_plan, MAX_OWNED_BYTES).unwrap();

        scene.camera.depth_of_field = Some(rve_scene::scene3d::DepthOfField3d {
            aperture_radius: 0.35,
            focus_distance: 2.5,
            post_process: true,
        });
        let dof_plan = prepare(&scene, 0);
        // Single geometry pass (4x cheaper than thin-lens) with post-process DOF active.
        assert_eq!(dof_plan.camera_passes().len(), 1);
        assert!(!dof_plan.has_depth_of_field());
        assert!(dof_plan.post_process_dof().is_some());
        let dof_cpu = CpuViewport3d::render(&dof_plan, MAX_OWNED_BYTES).unwrap();

        // Out-of-focus background edge should be softened (fractional blue pixels appear).
        let sharp_partial_blue = sharp_cpu
            .linear_premultiplied()
            .iter()
            .filter(|p| p[2] > 0.05 && p[2] < 0.95)
            .count();
        let dof_partial_blue = dof_cpu
            .linear_premultiplied()
            .iter()
            .filter(|p| p[2] > 0.05 && p[2] < 0.95)
            .count();
        assert!(
            dof_partial_blue > sharp_partial_blue,
            "expected post-process DOF to soften far background edge: sharp={sharp_partial_blue} dof={dof_partial_blue}"
        );

        #[cfg(feature = "gpu")]
        {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::METAL;
            let instance = wgpu::Instance::new(desc);
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    ..Default::default()
                }))
                .unwrap();
            let (device, queue) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("post-dof-test"),
                    required_limits: adapter.limits(),
                    ..Default::default()
                }))
                .unwrap();
            let gpu = crate::scene3d::gpu::GpuNative3d::new(&device, &adapter).unwrap();
            let encoded = gpu
                .encode_prepared(
                    &device,
                    &dof_plan,
                    crate::scene3d::gpu::GpuHeadroom3d {
                        owned_bytes: 256 * 1024 * 1024,
                        metadata_bytes: 64 * 1024 * 1024,
                    },
                )
                .unwrap();
            let byte_len = 32 * 32 * 16;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("post-dof-readback"),
                size: byte_len,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy = device.create_command_encoder(&Default::default());
            copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &readback, 0, byte_len);
            let sub = queue.submit([encoded.commands, copy.finish()]);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(sub),
                    timeout: Some(std::time::Duration::from_secs(10)),
                })
                .unwrap();
            rx.recv().unwrap().unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            let gpu_pixels: Vec<[f32; 4]> = data
                .chunks_exact(16)
                .map(|px| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(px[i * 4..i * 4 + 4].try_into().unwrap())
                    })
                })
                .collect();
            drop(data);
            readback.unmap();
            let max_diff = dof_cpu
                .linear_premultiplied()
                .iter()
                .zip(&gpu_pixels)
                .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                .fold(0.0_f32, f32::max);
            assert!(
                max_diff < 0.05,
                "post-process DOF CPU/Metal parity max_diff={max_diff}"
            );
        }
    }

    #[test]
    fn depth_outline_darkens_foreground_silhouette_cpu_and_metal() {
        let mut scene = fixture();
        scene.width = 32;
        scene.height = 32;
        scene.ambient_rgb = [1.0; 3];
        scene.objects.clear();
        scene.materials[0].base_rgba = [1.0, 0.8, 0.6, 1.0];
        scene.materials[0].pbr = Some(PbrMaterial3d {
            metallic: 0.0,
            roughness: 0.7,
            toon_bands: 3,
            outline: 0.9,
            ..Default::default()
        });
        let mut fg = object("fg", "red", -2.5);
        fg.transform.scale = [0.5, 0.5, 1.0];
        scene.objects.push(fg);

        let plan = prepare(&scene, 0);
        assert!((plan.outline_strength() - 0.9).abs() < 1e-6);
        let cpu = CpuViewport3d::render(&plan, MAX_OWNED_BYTES).unwrap();
        // Interior center pixel stays bright while at least one covered silhouette pixel is inked darker.
        let center_px = cpu.linear_premultiplied()[16 * 32 + 16];
        let min_covered_r = cpu
            .linear_premultiplied()
            .iter()
            .filter(|p| p[3] > 0.5)
            .map(|p| p[0])
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_covered_r < center_px[0] * 0.45,
            "expected inked silhouette darker than interior: center={center_px:?} min_r={min_covered_r}"
        );

        #[cfg(feature = "gpu")]
        {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::METAL;
            let instance = wgpu::Instance::new(desc);
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    ..Default::default()
                }))
                .unwrap();
            let (device, queue) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("outline-test"),
                    required_limits: adapter.limits(),
                    ..Default::default()
                }))
                .unwrap();
            let gpu = crate::scene3d::gpu::GpuNative3d::new(&device, &adapter).unwrap();
            let encoded = gpu
                .encode_prepared(
                    &device,
                    &plan,
                    crate::scene3d::gpu::GpuHeadroom3d {
                        owned_bytes: 256 * 1024 * 1024,
                        metadata_bytes: 64 * 1024 * 1024,
                    },
                )
                .unwrap();
            let byte_len = 32 * 32 * 16;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("outline-readback"),
                size: byte_len,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy = device.create_command_encoder(&Default::default());
            copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &readback, 0, byte_len);
            let sub = queue.submit([encoded.commands, copy.finish()]);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(sub),
                    timeout: Some(std::time::Duration::from_secs(10)),
                })
                .unwrap();
            rx.recv().unwrap().unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            let gpu_pixels: Vec<[f32; 4]> = data
                .chunks_exact(16)
                .map(|px| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(px[i * 4..i * 4 + 4].try_into().unwrap())
                    })
                })
                .collect();
            drop(data);
            readback.unmap();
            let max_diff = cpu
                .linear_premultiplied()
                .iter()
                .zip(&gpu_pixels)
                .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                .fold(0.0_f32, f32::max);
            assert!(
                max_diff < 0.02,
                "depth outline CPU/Metal parity max_diff={max_diff}"
            );
        }
    }

    #[test]
    fn atmosphere_fog_and_wet_ground_reflection_cpu_and_metal() {
        let mut scene = fixture();
        scene.width = 32;
        scene.height = 32;
        scene.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: 60.0,
        };
        scene.ambient_rgb = [1.0; 3];
        scene.objects.clear();
        // Upper bright red wall at z = -4.0 and lower dark ground at z = -3.0 covering the full viewport.
        let mut upper = object("upper", "red", -4.0);
        upper.transform.scale = [6.0, 3.0, 1.0];
        upper.transform.translation[1] = 1.5;
        scene.objects.push(upper);

        let mut ground_mat = scene.materials[1].clone();
        ground_mat.id = "asphalt".into();
        ground_mat.base_rgba = [0.05, 0.05, 0.08, 1.0];
        scene.materials.push(ground_mat);
        let mut lower = object("lower", "asphalt", -3.0);
        lower.transform.scale = [6.0, 3.0, 1.0];
        lower.transform.translation[1] = -1.5;
        scene.objects.push(lower);

        let plain_plan = prepare(&scene, 0);
        let plain_cpu = CpuViewport3d::render(&plain_plan, MAX_OWNED_BYTES).unwrap();

        scene.camera.atmosphere = Some(rve_scene::scene3d::Atmosphere3d {
            fog_density: 0.25,
            fog_start: 1.0,
            fog_color_rgb: [0.2, 0.35, 0.5],
            ground_reflection: 0.85,
            ground_horizon: 0.5,
            ..Default::default()
        });
        let atmo_plan = prepare(&scene, 0);
        assert!(atmo_plan.atmosphere().is_some());
        let atmo_cpu = CpuViewport3d::render(&atmo_plan, MAX_OWNED_BYTES).unwrap();

        // Lower ground pixels should pick up reflected red from the upper wall + fog blue tint.
        let lower_idx = 24 * 32 + 16;
        let plain_px = plain_cpu.linear_premultiplied()[lower_idx];
        let atmo_px = atmo_cpu.linear_premultiplied()[lower_idx];
        assert!(
            atmo_px[0] > plain_px[0] + 0.05,
            "expected wet ground reflection of red wall: plain={plain_px:?} atmo={atmo_px:?}"
        );
        assert!(
            atmo_px[2] > plain_px[2] + 0.05,
            "expected blue depth fog tint: plain={plain_px:?} atmo={atmo_px:?}"
        );

        #[cfg(feature = "gpu")]
        {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::METAL;
            let instance = wgpu::Instance::new(desc);
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    ..Default::default()
                }))
                .unwrap();
            let (device, queue) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("atmosphere-test"),
                    required_limits: adapter.limits(),
                    ..Default::default()
                }))
                .unwrap();
            let gpu = crate::scene3d::gpu::GpuNative3d::new(&device, &adapter).unwrap();
            let encoded = gpu
                .encode_prepared(
                    &device,
                    &atmo_plan,
                    crate::scene3d::gpu::GpuHeadroom3d {
                        owned_bytes: 256 * 1024 * 1024,
                        metadata_bytes: 64 * 1024 * 1024,
                    },
                )
                .unwrap();
            let byte_len = 32 * 32 * 16;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("atmosphere-readback"),
                size: byte_len,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy = device.create_command_encoder(&Default::default());
            copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &readback, 0, byte_len);
            let sub = queue.submit([encoded.commands, copy.finish()]);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(sub),
                    timeout: Some(std::time::Duration::from_secs(10)),
                })
                .unwrap();
            rx.recv().unwrap().unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            let gpu_pixels: Vec<[f32; 4]> = data
                .chunks_exact(16)
                .map(|px| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(px[i * 4..i * 4 + 4].try_into().unwrap())
                    })
                })
                .collect();
            drop(data);
            readback.unmap();
            let max_diff = atmo_cpu
                .linear_premultiplied()
                .iter()
                .zip(&gpu_pixels)
                .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                .fold(0.0_f32, f32::max);
            assert!(
                max_diff < 0.02,
                "atmosphere fog + wet reflection CPU/Metal parity max_diff={max_diff}"
            );
        }
    }

    #[test]
    fn ssao_and_fresnel_glass_cpu_and_metal_parity() {
        let mut scene = fixture();
        scene.width = 32;
        scene.height = 32;
        scene.samples = SpatialSamples3d::Center;
        scene.materials[0].alpha = AlphaMode3d::Blend {};
        scene.materials[0].base_rgba = [0.82, 0.93, 0.99, 1.0];
        scene.materials[0].pbr = Some(PbrMaterial3d {
            metallic: 0.0,
            roughness: 0.08,
            transmission: 0.88,
            ior: 1.52,
            ..Default::default()
        });
        scene.camera.atmosphere = Some(rve_scene::scene3d::Atmosphere3d {
            ssao_strength: 0.55,
            ssao_radius: 10.0,
            ..Default::default()
        });
        let prepared = prepare(&scene, 0);
        let cpu_out = CpuViewport3d::render(&prepared, MAX_OWNED_BYTES).unwrap();
        let max_alpha = cpu_out
            .linear_premultiplied()
            .iter()
            .map(|px| px[3])
            .fold(0.0_f32, f32::max);
        assert!(
            max_alpha > 0.10 && max_alpha < 0.95,
            "Fresnel glass should produce translucent alpha, got max_alpha={max_alpha}"
        );

        #[cfg(feature = "gpu")]
        {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::METAL;
            let instance = wgpu::Instance::new(desc);
            let Ok(adapter) =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    ..Default::default()
                }))
            else {
                return;
            };
            let Ok((device, queue)) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("ssao-glass-test"),
                    required_limits: adapter.limits(),
                    ..Default::default()
                }))
            else {
                return;
            };
            let gpu = crate::scene3d::gpu::GpuNative3d::new(&device, &adapter).unwrap();
            let encoded = gpu
                .encode_prepared(
                    &device,
                    &prepared,
                    crate::scene3d::gpu::GpuHeadroom3d {
                        owned_bytes: 256 * 1024 * 1024,
                        metadata_bytes: 64 * 1024 * 1024,
                    },
                )
                .unwrap();
            let byte_len = 32 * 32 * 16;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ssao-glass-readback"),
                size: byte_len,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy = device.create_command_encoder(&Default::default());
            copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &readback, 0, byte_len);
            let sub = queue.submit([encoded.commands, copy.finish()]);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(sub),
                    timeout: Some(std::time::Duration::from_secs(10)),
                })
                .unwrap();
            rx.recv().unwrap().unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap();
            let gpu_pixels: Vec<[f32; 4]> = data
                .chunks_exact(16)
                .map(|px| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(px[i * 4..i * 4 + 4].try_into().unwrap())
                    })
                })
                .collect();
            drop(data);
            readback.unmap();
            let max_diff = cpu_out
                .linear_premultiplied()
                .iter()
                .zip(&gpu_pixels)
                .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                .fold(0.0_f32, f32::max);
            assert!(
                max_diff < 0.02,
                "SSAO + Fresnel glass CPU/Metal parity max_diff={max_diff}"
            );
        }
    }
}
