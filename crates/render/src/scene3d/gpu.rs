//! Real triangle/depth/shadow passes for already prepared native 3D metadata.
// No queue submission, CPU color/depth upload, gamma conversion or production readback occurs here.
use super::prepare::PreparedScene3d;
use std::{
    fmt,
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Mutex, Weak},
};
#[cfg(feature = "gpu-canonical-bands")]
#[path = "gpu_bands.rs"]
mod gpu_bands;
// Verify hardware-conservative texture work on subpixel and multi-pass triangles.
#[cfg(test)]
#[path = "gpu_texture_budget_tests.rs"]
mod texture_budget_tests;
// CPU and GPU borrow the same canonical arrays without cloning geometry.
pub use super::prepare::{PreparedDraw3d as GpuDraw3d, PreparedVertex3d as GpuVertex3d};
pub use super::shading::{SurfaceAlpha3d as GpuAlpha3d, SurfaceMaterial3d as GpuMaterial3d};

pub(super) const GLOBAL_BYTES: u64 = 672;
const ENVIRONMENT_TEXELS: usize = 64 * 32 * 6;
const ENVIRONMENT_RADIANCE_BYTES: u64 = ENVIRONMENT_TEXELS as u64 * 16;
// The final LUT vec2 occupies half of a vec4 storage-buffer element.
const ENVIRONMENT_LUT_BYTES: u64 = 8_720;
const MATERIAL_BYTES: u64 = 112;
const RESOLVE_PARAMS_BYTES: u64 = 80;
// Large hardware passes stream whole vertices through one bounded scratch block.
fn vertex_scratch(bytes: u64) -> u64 {
    if cfg!(feature = "gpu-canonical-raster") {
        bytes
    } else {
        bytes.min(4096 * VERTEX_BYTES)
    }
}
#[cfg(not(feature = "gpu-canonical-raster"))]
const VERTEX_BYTES: u64 = 80;
// A 312-byte descriptor replaces each three-vertex source triangle in the opt-in path.
// Attributes remain in their original f32 bit representation and are widened on-device.
#[cfg(feature = "gpu-canonical-raster")]
const VERTEX_BYTES: u64 = 104;
#[cfg(feature = "gpu-canonical-raster")]
const TRIANGLE_BYTES: u64 = VERTEX_BYTES * 3;
// Unlit scenes need only four color attributes, not normals, positions or shadow coordinates.
#[cfg(feature = "gpu-canonical-raster")]
const UNLIT_TRIANGLE_BYTES: u64 = 184;

fn vertex_storage_bytes(input: &GpuInput3d<'_>, vertices: u64) -> Result3d<u64> {
    #[cfg(feature = "gpu-canonical-raster")]
    {
        // Round malformed counts upward; pass validation later rejects partial triangles.
        add(
            8,
            mul(vertices.div_ceil(3), canonical_triangle_bytes(input))?,
        )
    }
    #[cfg(not(feature = "gpu-canonical-raster"))]
    {
        let _ = input;
        mul(vertices, VERTEX_BYTES)
    }
}

fn validate_source_vertex_count(vertices: u64) -> Result3d<()> {
    // Keep the established direct-caller source ceiling independent of the
    // compact allocation selected for an unlit scene.
    if mul(vertices, VERTEX_BYTES)? > MAX_METADATA_BYTES {
        return Err(error(
            "native GPU source vertices exceed the metadata ceiling",
        ));
    }
    Ok(())
}

#[cfg(feature = "gpu-canonical-raster")]
fn canonical_triangle_bytes(input: &GpuInput3d<'_>) -> u64 {
    if input.lights.is_empty() && input.shadow.is_none() && input.environment.is_none() {
        UNLIT_TRIANGLE_BYTES
    } else {
        TRIANGLE_BYTES
    }
}
const MAX_METADATA_BYTES: u64 = 128 * 1024 * 1024;
const MAX_OWNED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_MODEL_WORK: u64 = 1_000_000_000;
const COEFFICIENT_BOUND: f32 = 4_294_967_296.0;
// A squared displacement across these bounds remains finite in f32.
const POSITIONAL_LIGHT_BOUND: f32 = 1.0e18;
const MIN_CLIP_W: f32 = 1.0 / COEFFICIENT_BOUND;

#[cfg(feature = "gpu-canonical-bands")]
fn band_extra(input: &GpuInput3d<'_>) -> Option<u64> {
    // Reserve every capped interval query, conservative per-query
    // arithmetic/packing allowance and 18 extra vertices for every triangle.
    let triangles = input
        .shadow
        .iter()
        .map(|s| s.pass)
        .chain(input.camera_passes.iter().copied())
        .try_fold(0u64, |sum, pass| {
            sum.checked_add(u64::try_from(pass.vertices.len() / 3).ok()?)
        })?;
    triangles.checked_mul(4 * u64::from(gpu_bands::QUERIES_PER_BAND) * 256 + 4096 + 18)
}

#[cfg(feature = "gpu-canonical-bands")]
fn empty_carrier_extra(input: &GpuInput3d<'_>) -> Option<u64> {
    // At most one interval query and fixed dispatch/packing work per triangle.
    let triangles = input
        .shadow
        .iter()
        .map(|s| s.pass)
        .chain(input.camera_passes.iter().copied())
        .try_fold(0u64, |sum, pass| {
            sum.checked_add(u64::try_from(pass.vertices.len() / 3).ok()?)
        })?;
    triangles.checked_mul(256 + 128)
}

#[derive(Debug, Clone, Copy)]
pub struct GpuPass3d<'a> {
    pub vertices: &'a [GpuVertex3d],
    pub draws: &'a [GpuDraw3d],
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuLight3d {
    pub view_direction: [f32; 3],
    pub linear_rgb: [f32; 3],
    pub intensity: f32,
    pub emitter: Option<super::shading::SurfaceEmitter3d>,
}
#[derive(Debug, Clone, Copy)]
pub struct GpuShadow3d<'a> {
    pub pass: GpuPass3d<'a>,
    pub resolution: u32,
    pub bias_ndc: f32,
    pub pcf3: bool,
    pub light_index: u32,
}
#[derive(Debug)]
pub struct GpuInput3d<'a> {
    pub size: [u32; 2],
    // Already linear and premultiplied, matching the ordinary 2D boundary.
    pub clear_linear_rgba: [f32; 4],
    pub ambient_rgb: [f32; 3],
    pub environment: Option<super::environment::EnvironmentProbe3d>,
    pub lights: &'a [GpuLight3d],
    pub camera_passes: &'a [GpuPass3d<'a>],
    // Per-pass camera displacement keeps positional lighting aligned with the lens sample.
    pub lens_offsets: [[f32; 2]; 4],
    // Optional single-pass post-process bokeh DOF: [aperture_px_scale, focus_distance, near, far].
    pub post_process_dof: Option<[f32; 4]>,
    // Optional depth-edge silhouette ink outline strength in [0,1].
    pub outline_strength: f32,
    // Optional depth-buffer atmospheric fog & wet-ground screen-space reflection.
    pub atmosphere: Option<super::prepare::PreparedAtmosphere3d>,
    pub shadow: Option<GpuShadow3d<'a>>,
}
#[derive(Debug, Clone, Copy)]
pub struct GpuHeadroom3d {
    // Caller subtracts all live 2D/3D resources, prior results, preparation and retained cache data.
    pub owned_bytes: u64,
    pub metadata_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuReceipt3d {
    pub tracked_resource_bytes: u64,
    pub host_packing_bytes: u64,
    // Mapped-at-creation uploads may use opaque backend staging. Charge a full metadata copy.
    pub upload_allowance_bytes: u64,
    pub owned_bound_bytes: u64,
    pub peak_bound_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuError3d(pub String);
impl fmt::Display for GpuError3d {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}
impl std::error::Error for GpuError3d {}
/// Scene-linear GPU export can reject unsupported attachment or blending capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuHdrError3d {
    UnsupportedFormat,
    UnsupportedBlend,
    Execution(String),
}
impl fmt::Display for GpuHdrError3d {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat => {
                formatter.write_str("native GPU RGBA32Float render attachment is unavailable")
            }
            Self::UnsupportedBlend => {
                formatter.write_str("native GPU RGBA32Float blending is unavailable")
            }
            Self::Execution(message) => formatter.write_str(message),
        }
    }
}
impl std::error::Error for GpuHdrError3d {}
impl From<GpuError3d> for GpuHdrError3d {
    fn from(value: GpuError3d) -> Self {
        Self::Execution(value.0)
    }
}

type Result3d<T> = Result<T, GpuError3d>;
fn error(message: impl Into<String>) -> GpuError3d {
    GpuError3d(message.into())
}
fn add(a: u64, b: u64) -> Result3d<u64> {
    a.checked_add(b)
        .ok_or_else(|| error("native GPU byte/count addition overflow"))
}
fn mul(a: u64, b: u64) -> Result3d<u64> {
    a.checked_mul(b)
        .ok_or_else(|| error("native GPU byte/count multiplication overflow"))
}
fn count(value: usize) -> Result3d<u64> {
    u64::try_from(value).map_err(|_| error("native GPU length exceeds u64"))
}
fn aligned(value: u64, alignment: u64) -> Result3d<u64> {
    if alignment == 0 {
        return Err(error("zero native GPU uniform alignment"));
    }
    mul(add(value, alignment - 1)? / alignment, alignment)
}
fn bounded(values: &[f32], low: f32, high: f32, name: &str) -> Result3d<()> {
    if values
        .iter()
        .all(|value| value.is_finite() && (low..=high).contains(value))
    {
        Ok(())
    } else {
        Err(error(format!("native GPU {name} outside [{low},{high}]")))
    }
}
fn material_valid(material: &GpuMaterial3d) -> Result3d<()> {
    if let Some(pbr) = material.pbr {
        bounded(&pbr, 0.0, 1.0, "material pbr")?;
    }
    bounded(&material.style[0..2], 0.0, 1.0, "material style sheen/bump")?;
    bounded(&[material.style[2]], 0.1, 256.0, "material bump scale")?;
    bounded(&[material.style[3]], 0.0, 16.0, "material toon bands")?;
    bounded(&[material.optics[0]], 0.0, 1.0, "material transmission")?;
    bounded(&[material.optics[1]], 1.0, 2.5, "material ior")?;
    bounded(&material.emissive_rgb, 0.0, 1.0, "material emissive")?;
    bounded(
        &[material.normal_scale],
        -1_048_576.0,
        1_048_576.0,
        "normal scale",
    )?;
    if material.pbr.is_none() && material.emissive_rgb != [0.0; 3] {
        return Err(error("native GPU emissive color requires PBR"));
    }
    bounded(&material.linear_base_rgba, 0.0, 1.0, "material base")?;
    bounded(&material.specular_rgb, 0.0, 1.0, "material specular")?;
    bounded(&[material.diffuse], 0.0, 1.0, "material diffuse")?;
    bounded(&[material.shininess], 1.0, 256.0, "material shininess")?;
    if let GpuAlpha3d::Mask { cutoff } = material.alpha {
        bounded(&[cutoff], 0.0, 1.0, "material cutoff")?;
    }
    Ok(())
}
fn pass_valid(pass: GpuPass3d<'_>) -> Result3d<()> {
    pass_valid_mode(pass, false)
}
fn pass_valid_mode(pass: GpuPass3d<'_>, textured: bool) -> Result3d<()> {
    if pass.draws.len() > 128 || count(pass.vertices.len())? > u64::from(u32::MAX) {
        return Err(error("native GPU draw/vertex count exceeds its limit"));
    }
    let mut next = 0u32;
    for draw in pass.draws {
        if draw.first_vertex != next || draw.vertex_count % 3 != 0 {
            return Err(error(
                "native GPU draw ranges must be ordered contiguous triangle lists",
            ));
        }
        next = next
            .checked_add(draw.vertex_count)
            .ok_or_else(|| error("native GPU draw range overflow"))?;
        material_valid(&draw.material)?;
    }
    if u64::from(next) != count(pass.vertices.len())? {
        return Err(error(
            "native GPU draw ranges must consume every supplied vertex",
        ));
    }
    for vertex in pass.vertices {
        let [x, y, z, w] = vertex.clip;
        bounded(
            &vertex.clip,
            -COEFFICIENT_BOUND,
            COEFFICIENT_BOUND,
            "clip coefficient",
        )?;
        bounded(&[w], MIN_CLIP_W, COEFFICIENT_BOUND, "clip W")?;
        if x < -w || x > w || y < -w || y > w || z < 0.0 || z > w {
            return Err(error("native GPU vertex was not clipped before upload"));
        }
        bounded(
            &vertex.view_position,
            -COEFFICIENT_BOUND,
            COEFFICIENT_BOUND,
            "view position",
        )?;
        if textured {
            // Textured preparation stores UV in otherwise-unused fourth vector lanes.
            bounded(&vertex.view_normal[..3], -1.0, 1.0, "view normal")?;
            let uv_bound = rve_scene::texture3d::MAX_TEXTURE_UV_COMPONENT_3D;
            bounded(
                &[vertex.view_normal[3], vertex.view_position[3]],
                -uv_bound,
                uv_bound,
                "UV",
            )?;
        } else {
            bounded(&vertex.view_normal, -1.0, 1.0, "view normal")?;
        }
        bounded(&vertex.linear_vertex_rgba, 0.0, 1.0, "vertex RGBA")?;
        bounded(
            &vertex.shadow_clip,
            -COEFFICIENT_BOUND,
            COEFFICIENT_BOUND,
            "receiver shadow clip",
        )?;
    }
    Ok(())
}
fn input_valid(input: &GpuInput3d<'_>) -> Result3d<u64> {
    input_valid_mode(input, false)
}
fn input_valid_mode(input: &GpuInput3d<'_>, textured: bool) -> Result3d<u64> {
    let [width, height] = input.size;
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || u64::from(width) * u64::from(height) > rve_scene::scene3d::MAX_NATIVE_PIXELS_3D
    {
        return Err(error(
            "native GPU viewport exceeds source dimensions/pixel limits",
        ));
    }
    if !matches!(input.camera_passes.len(), 1 | 4) || input.lights.len() > 8 {
        return Err(error(
            "native GPU requires one/four camera passes and at most eight lights",
        ));
    }
    // Reject an impossible upload before walking every caller-owned vertex in validation.
    // This is only a coarse early guard; the aligned, caller-specific budget is checked later.
    let supplied_vertices = input
        .shadow
        .iter()
        .map(|shadow| shadow.pass)
        .chain(input.camera_passes.iter().copied())
        .try_fold(0u64, |total, pass| add(total, count(pass.vertices.len())?))?;
    validate_source_vertex_count(supplied_vertices)?;
    if vertex_storage_bytes(input, supplied_vertices)? > MAX_METADATA_BYTES {
        return Err(error(
            "native GPU vertex allocation exceeds the metadata ceiling",
        ));
    }
    bounded(&input.clear_linear_rgba, 0.0, 1.0, "clear RGBA")?;
    if input.clear_linear_rgba[..3]
        .iter()
        .any(|value| *value > input.clear_linear_rgba[3])
    {
        return Err(error("native GPU clear RGBA is not premultiplied"));
    }
    bounded(&input.ambient_rgb, 0.0, 1.0, "ambient RGB")?;
    if let Some(probe) = &input.environment {
        bounded(&probe.diffuse.mean, 0.0, 64.0, "environment mean")?;
        for axis in probe.diffuse.moment {
            bounded(&axis, -128.0, 128.0, "environment moment")?;
        }
        for axis in probe.view_to_world {
            bounded(&axis, -1.0, 1.0, "environment camera rotation")?;
        }
        if probe.specular.texels().len() != ENVIRONMENT_TEXELS {
            return Err(error("native GPU environment radiance dimensions"));
        }
        // SpecularRadiance3d validates its private, immutable texels at construction.
    }
    for light in input.lights {
        bounded(&light.view_direction, -1.0, 1.0, "light direction")?;
        if light.view_direction.iter().all(|value| *value == 0.0) {
            return Err(error("native GPU zero light direction"));
        }
        bounded(&light.linear_rgb, 0.0, 1.0, "light RGB")?;
        bounded(&[light.intensity], 0.0, 64.0, "light intensity")?;
        if let Some(emitter) = light.emitter {
            bounded(
                &emitter.view_position,
                -POSITIONAL_LIGHT_BOUND,
                POSITIONAL_LIGHT_BOUND,
                "light position",
            )?;
            if let Some(range) = emitter.range
                && (!range.is_finite() || range <= 0.0)
            {
                return Err(error("native GPU light range must be finite and positive"));
            }
            if let Some([inner, outer]) = emitter.cone_cosines {
                bounded(&[inner, outer], 0.0, 1.0, "light cone")?;
                if inner <= outer {
                    return Err(error("native GPU spotlight cone is not representable"));
                }
            }
        }
    }
    for offset in input.lens_offsets {
        bounded(
            &offset,
            -POSITIONAL_LIGHT_BOUND,
            POSITIONAL_LIGHT_BOUND,
            "lens offset",
        )?;
    }
    for pass in input.camera_passes {
        if textured {
            pass_valid_mode(*pass, true)?;
        } else {
            pass_valid(*pass)?;
        }
    }
    if let Some(shadow) = input.shadow {
        if shadow.resolution == 0
            || shadow.resolution > 2048
            || shadow.light_index as usize >= input.lights.len()
        {
            return Err(error("native GPU invalid shadow resolution/light index"));
        }
        if input.lights[shadow.light_index as usize].emitter.is_some() {
            return Err(error(
                "native GPU positional lights do not support shadow maps",
            ));
        }
        bounded(&[shadow.bias_ndc], 0.0, 0.05, "shadow bias")?;
        if textured {
            pass_valid_mode(shadow.pass, true)?;
        } else {
            pass_valid(shadow.pass)?;
        }
        // A depth-only map cannot represent fractional shadow transmission.
        if shadow
            .pass
            .draws
            .iter()
            .any(|draw| draw.material.alpha == GpuAlpha3d::Blend)
        {
            return Err(error(
                "native GPU blend surfaces cannot cast depth-only shadows",
            ));
        }
    }
    // Direct callers cannot evade a local conservative work ceiling by bypassing scene preparation.
    model_work(input, MAX_MODEL_WORK)
}

// Bound hardware raster candidates with the same floor/ceil viewport policy everywhere.
fn triangle_candidate_count(triangle: &[GpuVertex3d], size: [u32; 2]) -> Result3d<u64> {
    let screen: [[f64; 2]; 3] = std::array::from_fn(|index| {
        let [x, y, _, w] = triangle[index].clip.map(f64::from);
        [
            f64::from(size[0]) * (1.0 + x / w) * 0.5,
            f64::from(size[1]) * (1.0 - y / w) * 0.5,
        ]
    });
    let mut extent = [0u64; 2];
    for axis in 0..2 {
        let low = screen
            .iter()
            .map(|p| p[axis])
            .fold(f64::INFINITY, f64::min)
            .floor()
            .clamp(0.0, f64::from(size[axis]));
        let high = screen
            .iter()
            .map(|p| p[axis])
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil()
            .clamp(0.0, f64::from(size[axis]));
        extent[axis] = (high - low).max(0.0) as u64;
    }
    mul(extent[0], extent[1])
}

fn triangle_fragment_upper_bound(triangle: &[GpuVertex3d], size: [u32; 2]) -> Result3d<u64> {
    if cfg!(feature = "gpu-canonical-raster") {
        // The optional canonical path shades a rectangular carrier and retains its old bound.
        triangle_candidate_count(triangle, size)
    } else {
        Ok(super::raster::gpu_fragment_upper_bound(
            std::array::from_fn(|index| triangle[index].clip),
            size,
        ))
    }
}

// Host geometry scans repeat at admission; fragment texture sampling runs once.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TextureSamplingWork3d {
    host_scan: u64,
    fragment_sampling: u64,
}
#[allow(dead_code)]
impl TextureSamplingWork3d {
    fn total(self) -> Result3d<u64> {
        add(self.host_scan, self.fragment_sampling)
    }
}

// Canonical textured drawing is gated, but unit tests still exercise the estimator.
#[cfg(any(not(feature = "gpu-canonical-raster"), test))]
fn texture_sampling_work(
    input: &GpuInput3d<'_>,
    limit: u64,
    mut sampling_units: impl FnMut(usize, usize) -> Result3d<u64>,
) -> Result3d<TextureSamplingWork3d> {
    let mut work = TextureSamplingWork3d::default();
    for (pass_index, pass) in input.camera_passes.iter().enumerate() {
        // Charge the additional geometry scan before examining triangles.
        work.host_scan = add(
            work.host_scan,
            add(
                mul(count(pass.vertices.len())?, 16)?,
                mul(count(pass.draws.len())?, 4)?,
            )?,
        )?;
        if work.total()? > limit {
            return Err(error("native GPU texture work exceeds limit"));
        }
        for (draw_index, draw) in pass.draws.iter().enumerate() {
            // Up to four texture reads (including the mip fallback base read) and
            // one further unit for the per-fragment tangent-frame calculation.
            let units = sampling_units(pass_index, draw_index)?;
            if units > 5 {
                return Err(error("native GPU texture sampling work units"));
            }
            // Unbound draws use the ordinary shader, which performs no texture reads.
            if units == 0 {
                continue;
            }
            let begin = draw.first_vertex as usize;
            let end = begin + draw.vertex_count as usize;
            for triangle in pass.vertices[begin..end].chunks_exact(3) {
                work.fragment_sampling = add(
                    work.fragment_sampling,
                    mul(
                        mul(triangle_fragment_upper_bound(triangle, input.size)?, 64)?,
                        units,
                    )?,
                )?;
                if work.total()? > limit {
                    return Err(error("native GPU texture work exceeds limit"));
                }
            }
        }
    }
    Ok(work)
}

// The encoded pass uses the same per-draw mapping to choose its shader and textures.
#[cfg(not(feature = "gpu-canonical-raster"))]
fn prepared_texture_sampling_work(
    input: &GpuInput3d<'_>,
    prepared: &super::prepare::UvPreparedScene3d,
    limit: u64,
    filtered: bool,
) -> Result3d<TextureSamplingWork3d> {
    texture_sampling_work(input, limit, |pass_index, draw_index| {
        let mapping = prepared
            .draw_bindings(pass_index)
            .ok_or_else(|| error("native GPU texture mapping missing"))?;
        let binding = mapping
            .get(draw_index)
            .ok_or_else(|| error("native GPU texture mapping length"))?;
        let Some(binding) = binding else {
            return Ok(0);
        };
        if *binding >= prepared.texture_binding_count() {
            return Err(error("native GPU textured draw binding"));
        }
        let (base, data, emissive, normal) = prepared.texture_roles(*binding);
        let roles = u64::from(base.is_some())
            + u64::from(data.is_some())
            + u64::from(emissive.is_some())
            + u64::from(normal.is_some());
        if roles == 0 {
            return Err(error("native GPU texture roles missing"));
        }
        // The mip shader always computes the base footprint, even for a
        // material whose only texture is packed data or emission.
        // TBN orthogonalization and normalization add bounded work per fragment.
        Ok(roles + u64::from(filtered && base.is_none()) + u64::from(normal.is_some()))
    })
}

fn model_work(input: &GpuInput3d<'_>, limit: u64) -> Result3d<u64> {
    fn charge(total: &mut u64, value: u64, limit: u64) -> Result3d<()> {
        *total = add(*total, value)?;
        if *total > limit {
            return Err(error("native GPU conservative raster work exceeds limit"));
        }
        Ok(())
    }
    fn pass_work(
        pass: GpuPass3d<'_>,
        size: [u32; 2],
        factor: impl Fn(&GpuDraw3d) -> u64,
        environment: bool,
        total: &mut u64,
        limit: u64,
    ) -> Result3d<()> {
        // Canonical raster emits six carrier vertices per source triangle;
        // hardware raster submits the three source vertices directly. Charge
        // the vertex invocations actually submitted for camera and shadow passes.
        let submitted_vertices = mul(
            count(pass.vertices.len())?,
            if cfg!(feature = "gpu-canonical-raster") {
                2
            } else {
                1
            },
        )?;
        charge(total, submitted_vertices, limit)?;
        for draw in pass.draws {
            let begin = draw.first_vertex as usize;
            let end = begin + draw.vertex_count as usize;
            for triangle in pass.vertices[begin..end].chunks_exact(3) {
                charge(
                    total,
                    mul(triangle_candidate_count(triangle, size)?, factor(draw))?,
                    limit,
                )?;
                if environment
                    && draw.material.pbr.is_some()
                    && !cfg!(feature = "gpu-canonical-raster")
                {
                    charge(
                        total,
                        mul(triangle_fragment_upper_bound(triangle, size)?, 160)?,
                        limit,
                    )?;
                }
            }
        }
        Ok(())
    }
    let mut total = 0u64;
    if input.environment.is_some() {
        // Account for the validation and mapped upload of every HDR texel.
        charge(&mut total, ENVIRONMENT_TEXELS as u64 * 8, limit)?;
    }
    let pixels = mul(u64::from(input.size[0]), u64::from(input.size[1]))?;
    for pass in input.camera_passes {
        // Clear and resolve are charged per pass; each candidate charges ordered lights and shadow taps.
        charge(&mut total, mul(pixels, 2)?, limit)?;
        pass_work(
            *pass,
            input.size,
            |draw| {
                1 + u64::from(draw.material.alpha == GpuAlpha3d::Blend)
                    + input.lights.len() as u64
                    + if input.environment.is_some() {
                        if cfg!(feature = "gpu-canonical-raster") {
                            160
                        } else {
                            32
                        }
                    } else {
                        0
                    }
                    + input
                        .shadow
                        .filter(|_| draw.receives_shadow)
                        .map_or(0, |s| if s.pcf3 { 9 } else { 1 })
            },
            input.environment.is_some(),
            &mut total,
            limit,
        )?;
    }
    if let Some(shadow) = input.shadow {
        let size = [shadow.resolution; 2];
        charge(
            &mut total,
            mul(u64::from(size[0]), u64::from(size[1]))?,
            limit,
        )?;
        pass_work(shadow.pass, size, |_| 1, false, &mut total, limit)?;
    }
    Ok(total)
}

#[derive(Clone, Copy, Default)]
struct PassOffsets {
    vertex: u64,
    material: u64,
}
struct Layout3d {
    offsets: [PassOffsets; 5],
    vertex_bytes: u64,
    material_bytes: u64,
    resolve_bytes: u64,
    material_stride: u64,
    resolve_stride: u64,
    shadow_resolution: u32,
    receipt: GpuReceipt3d,
    model_work: u64,
}
fn layout(
    input: &GpuInput3d<'_>,
    limits: &wgpu::Limits,
    headroom: GpuHeadroom3d,
) -> Result3d<Layout3d> {
    layout_mode(input, limits, headroom, false)
}
fn layout_mode(
    input: &GpuInput3d<'_>,
    limits: &wgpu::Limits,
    headroom: GpuHeadroom3d,
    textured: bool,
) -> Result3d<Layout3d> {
    layout_mode_precision(input, limits, headroom, textured, false)
}

// The linear export uses a full-float color attachment with the same depth target.
fn layout_mode_precision(
    input: &GpuInput3d<'_>,
    limits: &wgpu::Limits,
    headroom: GpuHeadroom3d,
    textured: bool,
    scene_linear: bool,
) -> Result3d<Layout3d> {
    let model_work = if textured {
        input_valid_mode(input, true)?
    } else {
        input_valid(input)?
    };
    let [width, height] = input.size;
    let shadow_resolution = input.shadow.map_or(1, |shadow| shadow.resolution);
    if width.max(height).max(shadow_resolution) > limits.max_texture_dimension_2d {
        return Err(error("native GPU texture exceeds requested device limits"));
    }
    let uniform_alignment = u64::from(limits.min_uniform_buffer_offset_alignment).max(16);
    let material_stride = aligned(MATERIAL_BYTES, uniform_alignment)?;
    let resolve_stride = aligned(RESOLVE_PARAMS_BYTES, uniform_alignment)?;
    let mut offsets = [PassOffsets::default(); 5];
    let mut vertex_count = 0;
    let mut draw_count = 0;
    for (index, pass) in input
        .shadow
        .iter()
        .map(|shadow| shadow.pass)
        .chain(input.camera_passes.iter().copied())
        .enumerate()
    {
        offsets[index] = PassOffsets {
            vertex: vertex_count,
            material: draw_count,
        };
        vertex_count = add(vertex_count, count(pass.vertices.len())?)?;
        draw_count = add(draw_count, count(pass.draws.len())?)?;
    }
    let minimum_vertex_bytes = if cfg!(feature = "gpu-canonical-raster") {
        vertex_storage_bytes(input, 3)?
    } else {
        4
    };
    let vertex_bytes = vertex_storage_bytes(input, vertex_count)?.max(minimum_vertex_bytes);
    let material_bytes = mul(draw_count, material_stride)?.max(MATERIAL_BYTES);
    let resolve_bytes = mul(count(input.camera_passes.len())?, resolve_stride)?;
    let output_bytes = mul(mul(u64::from(width), u64::from(height))?, 16)?;
    // One scene-wide buffer holds all filtered levels and the shared split-sum LUT.
    let environment_bytes = if input.environment.is_some() {
        add(ENVIRONMENT_RADIANCE_BYTES, ENVIRONMENT_LUT_BYTES)?
    } else {
        16
    };
    for bytes in [
        vertex_bytes,
        material_bytes,
        resolve_bytes,
        GLOBAL_BYTES,
        output_bytes,
        environment_bytes,
    ] {
        if bytes > limits.max_buffer_size {
            return Err(error(
                "native GPU buffer exceeds requested device max_buffer_size",
            ));
        }
    }
    if (cfg!(feature = "gpu-canonical-raster")
        && vertex_bytes > limits.max_storage_buffer_binding_size)
        || output_bytes > limits.max_storage_buffer_binding_size
        || environment_bytes > limits.max_storage_buffer_binding_size
        || material_bytes > u64::from(u32::MAX)
        || resolve_bytes > u64::from(u32::MAX)
        || GLOBAL_BYTES > limits.max_uniform_buffer_binding_size
    {
        return Err(error(
            "native GPU binding/dynamic offset exceeds requested device limit",
        ));
    }
    let upload = add(
        add(vertex_bytes, material_bytes)?,
        add(GLOBAL_BYTES, resolve_bytes)?,
    )?;
    let packing = upload - vertex_bytes + vertex_scratch(vertex_bytes);
    if packing > MAX_METADATA_BYTES || packing > headroom.metadata_bytes {
        return Err(error(
            "native GPU host packing exceeds remaining prepared metadata budget",
        ));
    }
    let attachments = add(
        mul(
            mul(u64::from(width), u64::from(height))?,
            if scene_linear { 20 } else { 12 },
        )?,
        mul(
            mul(u64::from(shadow_resolution), u64::from(shadow_resolution))?,
            4,
        )?,
    )?;
    let tracked = add(
        add(add(upload, output_bytes)?, attachments)?,
        environment_bytes,
    )?;
    let owned = add(add(tracked, packing)?, size_of::<GpuViewport3d>() as u64)?;
    let peak = add(add(owned, upload)?, environment_bytes)?;
    if peak > MAX_OWNED_BYTES || peak > headroom.owned_bytes {
        return Err(error(
            "native GPU resources and upload/packing copies exceed remaining owned-byte budget",
        ));
    }
    Ok(Layout3d {
        offsets,
        vertex_bytes,
        material_bytes,
        resolve_bytes,
        material_stride,
        resolve_stride,
        shadow_resolution,
        receipt: GpuReceipt3d {
            tracked_resource_bytes: tracked,
            host_packing_bytes: packing,
            upload_allowance_bytes: add(upload, environment_bytes)?,
            owned_bound_bytes: owned,
            peak_bound_bytes: peak,
        },
        model_work,
    })
}

// All host packing is fallible and byte-exact. Actual Vec capacity is checked before GPU creation.
fn bytes(length: u64) -> Result3d<Vec<u8>> {
    let length =
        usize::try_from(length).map_err(|_| error("native GPU packing size exceeds usize"))?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(length)
        .map_err(|cause| error(format!("native GPU packing allocation: {cause}")))?;
    output.resize(length, 0);
    Ok(output)
}
fn f32s(target: &mut [u8], offset: usize, values: &[f32]) {
    for (index, value) in values.iter().enumerate() {
        let start = offset + index * 4;
        target[start..start + 4].copy_from_slice(&value.to_le_bytes());
    }
}
// Lift subnormal alpha without sending large near-overflow varyings through hardware plane setup.
#[cfg(not(feature = "gpu-canonical-raster"))]
const HARDWARE_ALPHA_SCALE_EXPONENT: u32 = 60;

fn u32s(target: &mut [u8], offset: usize, values: &[u32]) {
    for (index, value) in values.iter().enumerate() {
        let start = offset + index * 4;
        target[start..start + 4].copy_from_slice(&value.to_le_bytes());
    }
}

#[cfg(feature = "gpu-canonical-raster")]
fn pack_canonical_triangle(
    target: &mut [u8],
    triangle: &[GpuVertex3d],
    draw: &GpuDraw3d,
    size: [u32; 2],
    bands: bool,
    empty_cull: bool,
    unlit: bool,
) -> Result3d<()> {
    use super::raster::RasterTriangle3d;
    let vertices = std::array::from_fn(|i| triangle[i].raster_vertex());
    let descriptor = RasterTriangle3d::new(vertices, size, draw.winding_reversed, draw.cull_back)
        .map_err(|cause| error(cause.to_string()))?;
    // An inactive descriptor emits a degenerate carrier; source work remains charged.
    u32s(target, 14 * 8, &size);
    let Some(descriptor) = descriptor.map(RasterTriangle3d::into_descriptor) else {
        return Ok(());
    };
    #[cfg(feature = "gpu-canonical-bands")]
    if empty_cull && gpu_bands::definitely_empty(descriptor.screen, descriptor.bounds) {
        // Leave the descriptor inactive; the GPU emits a degenerate carrier.
        return Ok(());
    }
    #[cfg(not(feature = "gpu-canonical-bands"))]
    let _ = empty_cull;
    let mut write = |index: usize, value: f64| {
        target[index * 8..index * 8 + 8].copy_from_slice(&value.to_le_bytes());
    };
    for vertex in 0..3 {
        write(vertex * 2, descriptor.screen[vertex][0]);
        write(vertex * 2 + 1, descriptor.screen[vertex][1]);
        write(6 + vertex, descriptor.depth[vertex]);
        write(9 + vertex, descriptor.reciprocal_w[vertex]);
    }
    write(12, descriptor.area);
    // Every source attribute is already f32; preserve its exact bits including signed zero
    // and subnormals rather than storing its losslessly widened f64 representation.
    for attribute in if unlit { 6..10 } else { 0..14 } {
        for vertex in 0..3 {
            u32s(
                target,
                17 * 8 + ((attribute - if unlit { 6 } else { 0 }) * 3 + vertex) * 4,
                &[descriptor.vertices[vertex].attributes[attribute].to_bits()],
            );
        }
    }
    let mask = descriptor
        .top_left
        .iter()
        .enumerate()
        .fold(0, |mask, (i, value)| mask | (u32::from(*value) << i));
    let flags = 1
        | (u32::from(descriptor.front_facing) << 1)
        | (u32::from(bands && cfg!(feature = "gpu-canonical-bands")) << 2);
    #[cfg(feature = "gpu-canonical-bands")]
    if bands {
        // Coordinate high bits carry four conservative horizontal bounds;
        // the descriptor stride and per-triangle ordering do not change.
        let packed = gpu_bands::plan(
            size,
            descriptor.bounds,
            descriptor.screen,
            gpu_bands::QUERIES_PER_BAND,
        )
        .map(|value| value.0)
        .or_else(|| gpu_bands::full(size, descriptor.bounds))
        .ok_or_else(|| error("invalid canonical band descriptor"))?;
        u32s(target, 14 * 8, &packed);
    } else {
        u32s(target, 15 * 8, &descriptor.bounds);
    }
    #[cfg(not(feature = "gpu-canonical-bands"))]
    {
        let _ = bands;
        u32s(target, 15 * 8, &descriptor.bounds);
    }
    u32s(target, 13 * 8, &[mask, flags]);
    Ok(())
}

const MATERIAL_BINDINGS: usize = 1 + cfg!(feature = "gpu-canonical-raster") as usize;
fn material_layout_entries() -> [wgpu::BindGroupLayoutEntry; MATERIAL_BINDINGS] {
    [
        uniform(0, true, MATERIAL_BYTES, wgpu::ShaderStages::FRAGMENT),
        #[cfg(feature = "gpu-canonical-raster")]
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(8 + UNLIT_TRIANGLE_BYTES),
            },
            count: None,
        },
    ]
}

fn material_binding_entries<'a>(
    materials: &'a wgpu::Buffer,
    _vertices: &'a wgpu::Buffer,
) -> [wgpu::BindGroupEntry<'a>; MATERIAL_BINDINGS] {
    [
        wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: materials,
                offset: 0,
                size: NonZeroU64::new(MATERIAL_BYTES),
            }),
        },
        #[cfg(feature = "gpu-canonical-raster")]
        wgpu::BindGroupEntry {
            binding: 1,
            resource: _vertices.as_entire_binding(),
        },
    ]
}

// Both rasterizers and the textured variants use the same alpha and direct-light math.
pub(super) const SURFACE_COMMON_WGSL: &str = concat!(
    include_str!("gpu_alpha.wgsl"),
    "\n",
    include_str!("gpu_pbr.wgsl"),
    "\n",
    include_str!("gpu_ibl.wgsl"),
    "\n",
    include_str!("gpu_punctual.wgsl")
);

#[cfg(not(feature = "gpu-canonical-raster"))]
fn shading_source() -> std::borrow::Cow<'static, str> {
    format!("{}\n{}", SURFACE_COMMON_WGSL, include_str!("gpu.wgsl")).into()
}

/// Upgrade 3x3 box PCF to a 16-tap golden-angle Vogel-disk PCF on studio HDR -> AgX shaders,
/// matching `shadow::ShadowDepthView3d::visibility_soft` bit-for-bit on CPU and GPU.
fn upgrade_wgsl_soft_shadows(source: &str) -> Result3d<String> {
    let box_pcf = r#"    let base = vec2<i32>(floor(uv * f32(resolution)));
    let radius = select(0, 1, globals.shadow.y != 0.0);
    var lit = 0u;
    var taps = 0u;
    for (var dy = -radius; dy <= radius; dy += 1) {
        for (var dx = -radius; dx <= radius; dx += 1) {
            let pixel = base + vec2<i32>(dx, dy);
            var visible = true;
            if pixel.x >= 0 && pixel.y >= 0 && pixel.x < resolution && pixel.y < resolution {
                visible = ndc.z - globals.shadow.x <= textureLoad(shadow_map, pixel, 0);
            }
            lit += select(0u, 1u, visible);
            taps += 1u;
        }
    }
    return f32(lit) / f32(taps);"#;
    if !source.contains(box_pcf) {
        // Canonical raster mode uses a distinct shadow helper; keep it untouched.
        return Ok(source.to_string());
    }
    let vogel_pcf = r#"    let fpos = uv * f32(resolution);
    if globals.shadow.y == 0.0 {
        let pixel = vec2<i32>(floor(fpos));
        if pixel.x >= 0 && pixel.y >= 0 && pixel.x < resolution && pixel.y < resolution {
            return select(0.0, 1.0, ndc.z - globals.shadow.x <= textureLoad(shadow_map, pixel, 0));
        }
        return 1.0;
    }
    var vogel = array<vec2<f32>, 16>(
        vec2<f32>(0.3977, 0.0000),
        vec2<f32>(-0.5082, 0.4648),
        vec2<f32>(0.0772, -0.8859),
        vec2<f32>(0.6423, 0.8229),
        vec2<f32>(-1.1782, -0.2070),
        vec2<f32>(1.1476, -0.7155),
        vec2<f32>(-0.4539, 1.3849),
        vec2<f32>(-0.6487, -1.4256),
        vec2<f32>(1.5612, 0.6710),
        vec2<f32>(-1.7113, 0.5625),
        vec2<f32>(0.9855, -1.5920),
        vec2<f32>(0.3910, 1.9195),
        vec2<f32>(-1.6939, -1.1981),
        vec2<f32>(2.0942, -0.2238),
        vec2<f32>(-1.4046, 1.6626),
        vec2<f32>(0.0156, -2.2146),
    );
    var lit = 0u;
    for (var i = 0u; i < 16u; i += 1u) {
        let pixel = vec2<i32>(floor(fpos + vogel[i]));
        var visible = true;
        if pixel.x >= 0 && pixel.y >= 0 && pixel.x < resolution && pixel.y < resolution {
            visible = ndc.z - globals.shadow.x <= textureLoad(shadow_map, pixel, 0);
        }
        lit += select(0u, 1u, visible);
    }
    return f32(lit) / 16.0;"#;
    Ok(source.replace(box_pcf, vogel_pcf))
}

#[cfg(feature = "gpu-canonical-raster")]
fn shading_source() -> std::borrow::Cow<'static, str> {
    // Compile the callable arithmetic with the actual production lighting and shadow entry points.
    format!(
        "{}\n{}\n{}",
        SURFACE_COMMON_WGSL,
        include_str!("gpu_binary64.wgsl"),
        include_str!("gpu_canonical.wgsl")
    )
    .into()
}
fn check_packing_progress(
    layout: &Layout3d,
    headroom: GpuHeadroom3d,
    allocated: &[&Vec<u8>],
    remaining: u64,
) -> Result3d<()> {
    let actual = allocated
        .iter()
        .try_fold(remaining, |sum, value| add(sum, count(value.capacity())?))?;
    let extra = actual
        .checked_sub(layout.receipt.host_packing_bytes)
        .ok_or_else(|| error("native GPU packing capacity below requested lengths"))?;
    let peak = add(layout.receipt.peak_bound_bytes, extra)?;
    if actual > MAX_METADATA_BYTES
        || actual > headroom.metadata_bytes
        || peak > MAX_OWNED_BYTES
        || peak > headroom.owned_bytes
    {
        return Err(error(
            "native GPU actual packing capacity exceeds remaining budget",
        ));
    }
    Ok(())
}
#[cfg(not(feature = "gpu-canonical-raster"))]
fn emit_vertices(input: &GpuInput3d<'_>, scratch: &mut [u8], mut emit: impl FnMut(u64, &[u8])) {
    let mut offset = 0;
    let mut used = 0;
    let scale = f32::from_bits((HARDWARE_ALPHA_SCALE_EXPONENT + 127) << 23);
    for pass in input
        .shadow
        .iter()
        .map(|s| s.pass)
        .chain(input.camera_passes.iter().copied())
    {
        for draw in pass.draws {
            let start = draw.first_vertex as usize;
            for v in &pass.vertices[start..start + draw.vertex_count as usize] {
                if used == scratch.len() {
                    emit(offset, scratch);
                    offset += used as u64;
                    used = 0;
                }
                // Exact power-of-two scaling protects the hardware mask predicate.
                let mut rgba = v.linear_vertex_rgba;
                rgba[3] *= scale;
                for values in [v.clip, v.view_position, v.view_normal, rgba, v.shadow_clip] {
                    f32s(scratch, used, &values);
                    used += 16;
                }
            }
        }
    }
    if used != 0 {
        emit(offset, &scratch[..used]);
    }
}
fn pack(
    input: &GpuInput3d<'_>,
    layout: &mut Layout3d,
    headroom: GpuHeadroom3d,
    bands: bool,
    empty_cull: bool,
) -> Result3d<[Vec<u8>; 4]> {
    let _ = bands;
    let _ = empty_cull;
    let mut vertices = bytes(vertex_scratch(layout.vertex_bytes))?;
    check_packing_progress(
        layout,
        headroom,
        &[&vertices],
        add(
            add(layout.material_bytes, GLOBAL_BYTES)?,
            layout.resolve_bytes,
        )?,
    )?;
    let mut materials = bytes(layout.material_bytes)?;
    check_packing_progress(
        layout,
        headroom,
        &[&vertices, &materials],
        add(GLOBAL_BYTES, layout.resolve_bytes)?,
    )?;
    let mut globals = bytes(GLOBAL_BYTES)?;
    check_packing_progress(
        layout,
        headroom,
        &[&vertices, &materials, &globals],
        layout.resolve_bytes,
    )?;
    let mut resolves = bytes(layout.resolve_bytes)?;
    check_packing_progress(
        layout,
        headroom,
        &[&vertices, &materials, &globals, &resolves],
        0,
    )?;
    #[cfg(feature = "gpu-canonical-raster")]
    // A buffer header selects the scene-wide stride without binding the
    // shadow target as a sampled texture during its own render pass.
    let mut vertex_offset = {
        u32s(
            &mut vertices,
            0,
            &[(canonical_triangle_bytes(input) / 8) as u32, 0],
        );
        8usize
    };
    #[cfg(not(feature = "gpu-canonical-raster"))]
    if vertex_scratch(layout.vertex_bytes) == layout.vertex_bytes {
        emit_vertices(input, &mut vertices, |_, _| {});
    }
    let mut material_index = 0usize;
    #[cfg(feature = "gpu-canonical-raster")]
    let mut first_pass = true;
    for (pass_index, pass) in input
        .shadow
        .iter()
        .map(|shadow| shadow.pass)
        .chain(input.camera_passes.iter().copied())
        .enumerate()
    {
        #[cfg(feature = "gpu-canonical-raster")]
        {
            // Shadow geometry uses its own viewport, just like the CPU reference.
            let is_shadow = input.shadow.is_some() && first_pass;
            // Even an empty shadow pass consumes its place before camera metadata is packed.
            first_pass = false;
            let size = if is_shadow {
                [input.shadow.expect("checked shadow pass").resolution; 2]
            } else {
                input.size
            };
            let stride = canonical_triangle_bytes(input) as usize;
            let unlit = stride == UNLIT_TRIANGLE_BYTES as usize;
            for draw in pass.draws {
                let begin = draw.first_vertex as usize;
                let end = begin + draw.vertex_count as usize;
                for triangle in pass.vertices[begin..end].chunks_exact(3) {
                    pack_canonical_triangle(
                        &mut vertices[vertex_offset..vertex_offset + stride],
                        triangle,
                        draw,
                        size,
                        bands,
                        empty_cull,
                        unlit,
                    )?;
                    vertex_offset += stride;
                }
            }
        }
        for draw in pass.draws {
            let offset = material_index * layout.material_stride as usize;
            let material = draw.material;
            f32s(&mut materials, offset, &material.linear_base_rgba);
            // PBR ignores the legacy specular color, so its lanes carry linear emission.
            let specular_or_emissive = if material.pbr.is_some() {
                material.emissive_rgb
            } else {
                material.specular_rgb
            };
            f32s(
                &mut materials,
                offset + 16,
                &[
                    specular_or_emissive[0],
                    specular_or_emissive[1],
                    specular_or_emissive[2],
                    material.shininess,
                ],
            );
            let (mode, cutoff) = match material.alpha {
                GpuAlpha3d::Opaque => (0.0, 0.0),
                GpuAlpha3d::Mask { cutoff } => (1.0, cutoff),
                GpuAlpha3d::Blend => (2.0, 0.0),
            };
            f32s(
                &mut materials,
                offset + 32,
                &[
                    material.diffuse,
                    cutoff,
                    mode,
                    f32::from(u8::from(draw.receives_shadow)),
                ],
            );
            #[cfg(not(feature = "gpu-canonical-raster"))]
            f32s(
                &mut materials,
                offset + 48,
                &[HARDWARE_ALPHA_SCALE_EXPONENT as f32],
            );
            if let Some([metallic, roughness]) = material.pbr {
                f32s(&mut materials, offset + 52, &[1.0, metallic, roughness]);
            }
            let lens_offset = pass_index
                .checked_sub(usize::from(input.shadow.is_some()))
                .map_or([0.0; 2], |index| input.lens_offsets[index]);
            f32s(&mut materials, offset + 64, &lens_offset);
            f32s(&mut materials, offset + 80, &material.style);
            f32s(
                &mut materials,
                offset + 96,
                &[material.optics[0], material.optics[1], 0.0, 0.0],
            );
            material_index += 1;
        }
    }
    u32s(
        &mut globals,
        0,
        &[
            input.size[0],
            input.size[1],
            input.lights.len() as u32,
            input.shadow.map_or(u32::MAX, |shadow| shadow.light_index),
        ],
    );
    f32s(&mut globals, 16, &input.ambient_rgb);
    if let Some(probe) = &input.environment {
        f32s(
            &mut globals,
            304,
            &[
                probe.diffuse.mean[0],
                probe.diffuse.mean[1],
                probe.diffuse.mean[2],
                1.0,
            ],
        );
        for (i, axis) in probe.diffuse.moment.iter().enumerate() {
            f32s(&mut globals, 320 + i * 16, axis);
        }
        for (i, axis) in probe.view_to_world.iter().enumerate() {
            f32s(&mut globals, 624 + i * 16, axis);
        }
        // Orthographic IBL rays are parallel in view space.
        f32s(
            &mut globals,
            636,
            &[f32::from(u8::from(probe.orthographic))],
        );
    }
    if let Some(shadow) = input.shadow {
        f32s(
            &mut globals,
            32,
            &[
                shadow.bias_ndc,
                f32::from(u8::from(shadow.pcf3)),
                1.0,
                shadow.resolution as f32,
            ],
        );
    }
    for (index, light) in input.lights.iter().enumerate() {
        f32s(
            &mut globals,
            48 + index * 32,
            &[
                light.view_direction[0],
                light.view_direction[1],
                light.view_direction[2],
                light.intensity,
            ],
        );
        f32s(&mut globals, 64 + index * 32, &light.linear_rgb);
        if let Some(emitter) = light.emitter {
            let kind = if emitter.cone_cosines.is_some() {
                2.0
            } else {
                1.0
            };
            f32s(
                &mut globals,
                368 + index * 32,
                &[
                    emitter.view_position[0],
                    emitter.view_position[1],
                    emitter.view_position[2],
                    kind,
                ],
            );
            let [inner, outer] = emitter.cone_cosines.unwrap_or([1.0, 0.0]);
            // Presence is a separate normal float because a device may flush a subnormal range.
            f32s(
                &mut globals,
                384 + index * 32,
                &[
                    emitter.range.unwrap_or(0.0),
                    inner,
                    outer,
                    f32::from(u8::from(emitter.range.is_some())),
                ],
            );
        }
    }
    let dof_params = input.post_process_dof.unwrap_or([0.0; 4]);
    let (ao_strength, ground_refl, ground_hor, fog_vec, fog_col) = match input.atmosphere {
        Some(atmo) => (
            atmo.ssao_strength,
            atmo.ground_reflection,
            atmo.ground_horizon,
            [atmo.fog_density, atmo.fog_start, atmo.near, atmo.far],
            [
                atmo.fog_color_rgb[0],
                atmo.fog_color_rgb[1],
                atmo.fog_color_rgb[2],
                (atmo.ssao_radius / 7.0).clamp(0.14, 3.5),
            ],
        ),
        None => (0.0, 0.0, 0.55, [0.0; 4], [0.0, 0.0, 0.0, 1.0]),
    };
    for index in 0..input.camera_passes.len() {
        let base = index * layout.resolve_stride as usize;
        u32s(
            &mut resolves,
            base,
            &[
                input.size[0],
                input.size[1],
                index as u32,
                input.camera_passes.len() as u32,
            ],
        );
        f32s(&mut resolves, base + 16, &dof_params);
        f32s(
            &mut resolves,
            base + 32,
            &[ao_strength, input.outline_strength, ground_refl, ground_hor],
        );
        f32s(&mut resolves, base + 48, &fog_vec);
        f32s(&mut resolves, base + 64, &fog_col);
    }
    let packed = [vertices, materials, globals, resolves];
    let actual = packed
        .iter()
        .try_fold(0, |sum, vector| add(sum, count(vector.capacity())?))?;
    let extra = actual
        .checked_sub(layout.receipt.host_packing_bytes)
        .ok_or_else(|| error("native GPU packing capacity below length"))?;
    layout.receipt.host_packing_bytes = actual;
    layout.receipt.peak_bound_bytes = add(layout.receipt.peak_bound_bytes, extra)?;
    if actual > MAX_METADATA_BYTES
        || actual > headroom.metadata_bytes
        || layout.receipt.peak_bound_bytes > MAX_OWNED_BYTES
        || layout.receipt.peak_bound_bytes > headroom.owned_bytes
    {
        return Err(error(
            "native GPU actual packing capacity exceeds remaining budget",
        ));
    }
    Ok(packed)
}

#[cfg(not(feature = "gpu-canonical-raster"))]
#[derive(Clone)]
struct CachedTexturedPipelines {
    texture_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    pipelines: [wgpu::RenderPipeline; 4],
}

#[cfg(not(feature = "gpu-canonical-raster"))]
#[derive(Clone)]
struct CachedFilteredPipelines {
    texture_layout: wgpu::BindGroupLayout,
    footprint_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    pipelines: [wgpu::RenderPipeline; 4],
}

#[derive(Clone)]
struct CachedLinearPipelines {
    shader: wgpu::ShaderModule,
    opaque: [wgpu::RenderPipeline; 4],
    blend: Option<[wgpu::RenderPipeline; 4]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorPrecision3d {
    /// Legacy SDR-clamped Rgba16Float (`[0, 1]`).
    SdrClamped,
    /// Unclamped linear HDR in Rgba16Float (`[0, 64]`), feeding filmic kernels like `agx-tonemap-v1`.
    HdrHalf,
    /// Full f32 scene-linear HDR (`Rgba32Float`), used for EXR beauty export.
    SceneLinearF32,
}

#[cfg(not(feature = "gpu-canonical-raster"))]
struct CachedGpuTextures {
    key: blake3::Hash,
    resources: Arc<super::gpu_texture_resources::GpuTextureResources3d>,
    bindings: Vec<wgpu::BindGroup>,
}

struct ViewportTargets3d {
    size: [u32; 2],
    shadow_resolution: u32,
    scene_linear_f32: bool,
    _color: wgpu::Texture,
    color_view: wgpu::TextureView,
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    _shadow: wgpu::Texture,
    shadow_view: wgpu::TextureView,
    output: wgpu::Buffer,
}

struct UploadBuffers3d {
    vertices: wgpu::Buffer,
    vertices_cap: u64,
    materials: wgpu::Buffer,
    materials_cap: u64,
    globals: wgpu::Buffer,
    globals_cap: u64,
    resolves: wgpu::Buffer,
    resolves_cap: u64,
}

type CachedEnvironmentBuffer = Option<(Weak<super::environment::SpecularRadiance3d>, wgpu::Buffer)>;

pub struct GpuNative3d {
    globals_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    resolve_layout: wgpu::BindGroupLayout,
    color_pipelines: [wgpu::RenderPipeline; 4],
    // Compile blend pipelines only for scenes that actually use the new mode.
    blend_pipelines: Mutex<Option<[wgpu::RenderPipeline; 4]>>,
    // Lazily cached immutable pipelines/shaders avoid per-frame WGSL/PSO recompilation.
    #[cfg(not(feature = "gpu-canonical-raster"))]
    textured_shader: Mutex<Option<wgpu::ShaderModule>>,
    #[cfg(not(feature = "gpu-canonical-raster"))]
    textured_pipelines: Mutex<[Option<CachedTexturedPipelines>; 4]>,
    #[cfg(not(feature = "gpu-canonical-raster"))]
    hdr_textured_shader: Mutex<Option<wgpu::ShaderModule>>,
    #[cfg(not(feature = "gpu-canonical-raster"))]
    hdr_textured_pipelines: Mutex<[Option<CachedTexturedPipelines>; 4]>,
    #[cfg(not(feature = "gpu-canonical-raster"))]
    cached_textures: Mutex<Vec<CachedGpuTextures>>,
    #[cfg(not(feature = "gpu-canonical-raster"))]
    filtered_shader: Mutex<Option<(wgpu::ShaderModule, wgpu::BindGroupLayout)>>,
    #[cfg(not(feature = "gpu-canonical-raster"))]
    filtered_pipelines: Mutex<[Option<CachedFilteredPipelines>; 4]>,
    hdr_half_pipelines: Mutex<Option<CachedLinearPipelines>>,
    linear_pipelines: Mutex<Option<CachedLinearPipelines>>,
    // Cache the read-only IBL specular+BRDF storage buffer by shared probe identity.
    cached_environment: Mutex<CachedEnvironmentBuffer>,
    environment_hits: AtomicU64,
    environment_uploads: AtomicU64,
    // Reuse color/depth/shadow attachments and output storage buffer when unshared (strong_count == 1).
    cached_targets: Mutex<Option<Arc<ViewportTargets3d>>>,
    // Reuse per-frame upload buffers (vertices/materials/globals/resolves) via queue.write_buffer.
    cached_uploads: Mutex<Option<Arc<UploadBuffers3d>>>,
    empty_environment: wgpu::Buffer,
    color_pipeline_layout: wgpu::PipelineLayout,
    color_shader: wgpu::ShaderModule,
    shadow_pipelines: [wgpu::RenderPipeline; 4],
    resolve_pipeline: wgpu::ComputePipeline,
    hdr_resolve_layout: wgpu::BindGroupLayout,
    hdr_resolve_pipeline: wgpu::ComputePipeline,
    limits: wgpu::Limits,
}
pub struct GpuViewport3d {
    size: [u32; 2],
    targets: Arc<ViewportTargets3d>,
    receipt: GpuReceipt3d,
    // Keep upload/attachment resources alive with their owner, including commands not yet submitted.
    _uploads: Arc<UploadBuffers3d>,
    _environment: wgpu::Buffer,
    _bindings: [wgpu::BindGroup; 3],
}
impl GpuViewport3d {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn output(&self) -> &wgpu::Buffer {
        &self.targets.output
    }
    pub fn receipt(&self) -> GpuReceipt3d {
        self.receipt
    }
}
#[must_use = "submit commands before consuming the viewport; no implicit queue submit occurs"]
pub struct GpuEncodedViewport3d {
    pub commands: wgpu::CommandBuffer,
    pub viewport: GpuViewport3d,
}

// A separate owner prevents textured resources from escaping the viewport lifetime.
#[allow(dead_code)]
struct GpuTextureLease3d {
    _resources: Arc<super::gpu_texture_resources::GpuTextureResources3d>,
    // A camera-pass-relative tangent stream is retained through submission.
    _tangents: [Option<wgpu::Buffer>; 4],
    _bindings: Vec<wgpu::BindGroup>,
    _pipelines: [wgpu::RenderPipeline; 4],
    _layout: wgpu::BindGroupLayout,
    _pipeline_layout: wgpu::PipelineLayout,
    _shader: wgpu::ShaderModule,
    owned_bytes: u64,
    metadata_bytes: u64,
    model_work: u64,
}

// Private opt-in pipelines bind shared scene globals/materials and pass-specific mip data.
#[allow(dead_code)]
struct GpuFilteredPipeline3d {
    textures: Vec<wgpu::BindGroup>,
    passes: [Option<wgpu::BindGroup>; 4],
    pipelines: [wgpu::RenderPipeline; 4],
    _texture_layout: wgpu::BindGroupLayout,
    _footprint_layout: wgpu::BindGroupLayout,
    _pipeline_layout: wgpu::PipelineLayout,
    _shader: wgpu::ShaderModule,
}

// A nominal GPU reservation is reusable by frame admission before any draw is encoded.
// A separate preflight call repeats validation and must be charged by its caller.
#[cfg(not(feature = "gpu-canonical-raster"))]
#[allow(dead_code)]
pub(super) struct GpuFilteredPreflight3d {
    pub(super) peak_bound_bytes: u64,
    pub(super) metadata_bytes: u64,
    pub(super) model_work: u64,
    // Cost of one additional read-only invocation, not GPU fragment sampling.
    pub(super) preflight_work: u64,
    resource: super::gpu_filtered_resources::FilteredReceipt3d,
    gate: super::gpu_footprint_gate::GateReceipt3d,
    pipeline_bytes: u64,
    native_room: GpuHeadroom3d,
    native_work: u64,
}

#[cfg(not(feature = "gpu-canonical-raster"))]
#[allow(dead_code)]
impl GpuFilteredPreflight3d {
    // Account for extra frame-level checks on top of the preflight already in encode.
    pub(super) fn work_with_extra_preflights(&self, count: u64, limit: u64) -> Result3d<u64> {
        let total = add(self.model_work, mul(self.preflight_work, count)?)?;
        if total > limit.min(MAX_MODEL_WORK) {
            return Err(error("filtered repeated preflight work budget"));
        }
        Ok(total)
    }
}

// A verified gate must retain native attachments, mip uploads and the pipelines together.
#[allow(dead_code)]
pub(crate) struct GpuFilteredViewport3d {
    viewport: GpuTexturedViewport3d,
    _mips: Vec<super::gpu_mip_upload::GpuMipUpload3d>,
    _pipeline: GpuFilteredPipeline3d,
    peak_bound_bytes: u64,
    metadata_bytes: u64,
    model_work: u64,
}
#[allow(dead_code)]
impl GpuFilteredViewport3d {
    pub(crate) fn output(&self) -> &wgpu::Buffer {
        self.viewport.output()
    }
    pub(crate) fn size(&self) -> [u32; 2] {
        self.viewport.size()
    }
    pub(crate) fn peak_bound_bytes(&self) -> u64 {
        self.peak_bound_bytes
    }
    pub(crate) fn metadata_bytes(&self) -> u64 {
        self.metadata_bytes
    }
    pub(crate) fn model_work(&self) -> u64 {
        self.model_work
    }
}
#[allow(dead_code)]
pub(crate) struct GpuTexturedViewport3d {
    viewport: GpuViewport3d,
    _texture_lease: GpuTextureLease3d,
}
#[allow(dead_code)]
impl GpuTexturedViewport3d {
    pub(crate) fn size(&self) -> [u32; 2] {
        self.viewport.size()
    }
    pub(crate) fn output(&self) -> &wgpu::Buffer {
        self.viewport.output()
    }
    // These receipts must be charged alongside every other live exposure resource.
    pub(crate) fn peak_bound_bytes(&self) -> u64 {
        self.viewport.receipt.peak_bound_bytes + self._texture_lease.owned_bytes
    }
    pub(crate) fn metadata_bytes(&self) -> u64 {
        self.viewport.receipt.host_packing_bytes + self._texture_lease.metadata_bytes
    }
    pub(crate) fn model_work(&self) -> u64 {
        self._texture_lease.model_work
    }
}
#[allow(dead_code)]
pub(crate) struct GpuTexturedEncodedViewport3d {
    pub(crate) commands: wgpu::CommandBuffer,
    pub(crate) viewport: GpuTexturedViewport3d,
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
struct TextureEncodeRequest3d<'a> {
    adapter: &'a wgpu::Adapter,
    sources: super::gpu_texture_resources::GpuTextureSources3d<'a>,
    // Caller has already debited UV/texture preparation and other frame-wide work.
    remaining_work: u64,
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
struct TextureAdmission3d {
    sampling_work: TextureSamplingWork3d,
    mapping_work: u64,
    first_preflight_work: u64,
    resource_work: u64,
    resource_owned_bytes: u64,
    resource_metadata_bytes: u64,
}

#[cfg(any(not(feature = "gpu-canonical-raster"), test))]
fn texture_layout_validation_work(input: &GpuInput3d<'_>) -> Result3d<u64> {
    let (vertices, draws) = input
        .shadow
        .iter()
        .map(|shadow| shadow.pass)
        .chain(input.camera_passes.iter().copied())
        .try_fold((0_u64, 0_u64), |(vertices, draws), pass| {
            Ok::<_, GpuError3d>((
                add(vertices, count(pass.vertices.len())?)?,
                add(draws, count(pass.draws.len())?)?,
            ))
        })?;
    let geometry = add(4096, add(mul(vertices, 128)?, mul(draws, 128)?)?)?;
    // Each layout validates all four channels of every captured HDR texel.
    let environment = if input.environment.is_some() {
        ENVIRONMENT_TEXELS as u64 * 8
    } else {
        0
    };
    add(geometry, environment)
}

#[cfg(any(not(feature = "gpu-canonical-raster"), test))]
fn texture_frame_work(
    layout_work: u64,
    validation_work: u64,
    admission: TextureAdmission3d,
) -> Result3d<u64> {
    // Layout validation runs at frame admission and again during encoding.
    // Only encoding draws fragments and uploads the HDR environment.
    let host_work = add(
        mul(validation_work, 2)?,
        add(
            mul(admission.mapping_work, 4)?,
            mul(admission.sampling_work.host_scan, 2)?,
        )?,
    )?;
    add(
        add(
            add(layout_work, host_work)?,
            admission.sampling_work.fragment_sampling,
        )?,
        // resource_work includes one identity preflight and the single upload.
        add(
            mul(admission.first_preflight_work, 2)?,
            admission.resource_work,
        )?,
    )
}

// This receipt is a conservative reservation for a complete textured viewport.
#[allow(dead_code)]
pub(crate) struct GpuTexturedPreflight3d {
    pub(crate) peak_bound_bytes: u64,
    pub(crate) metadata_bytes: u64,
    pub(crate) model_work: u64,
    // Read-only validation and snapshot work, excluding GPU raster and upload.
    pub(crate) preflight_work: u64,
}

// Per-binding driver bookkeeping and pipeline overhead are explicit models, not measured allocations.
#[cfg(not(feature = "gpu-canonical-raster"))]
fn texture_lease_extra(count: usize, capacity: usize) -> Result3d<u64> {
    add(
        65_536,
        add(
            mul(count as u64, 4096)?,
            add(
                mul(capacity as u64, size_of::<wgpu::BindGroup>() as u64)?,
                size_of::<GpuTextureLease3d>() as u64,
            )?,
        )?,
    )
}

// Includes mapped-buffer staging, retained GPU memory and temporary host packing.
#[cfg(not(feature = "gpu-canonical-raster"))]
fn normal_tangent_cost(prepared: &super::prepare::UvPreparedScene3d) -> Result3d<u64> {
    let mut bytes = 0_u64;
    for (index, pass) in prepared.scene().camera_passes().iter().enumerate() {
        if let Some(tangents) = prepared.tangents(index) {
            if tangents.len() != pass.vertices().len() {
                return Err(error("native GPU tangent count"));
            }
            bytes = add(bytes, mul(tangents.len() as u64, 16)?)?;
        }
    }
    mul(bytes, 3)
}

// Modeled pipeline/layout/bind-group overhead; opaque driver allocation is not measured.
#[cfg(not(feature = "gpu-canonical-raster"))]
fn filtered_pipeline_cost(count: usize, capacity: usize, passes: usize) -> Result3d<(u64, u64)> {
    let objects = add(count as u64, passes as u64)?;
    let bytes = add(
        131_072,
        add(
            mul(objects, 4096)?,
            add(
                mul(capacity as u64, size_of::<wgpu::BindGroup>() as u64)?,
                size_of::<GpuFilteredPipeline3d>() as u64,
            )?,
        )?,
    )?;
    Ok((bytes, add(4096, mul(objects, 128)?)?))
}

// Both role slots are present even when one role is inactive for a draw.
#[cfg(not(feature = "gpu-canonical-raster"))]
fn native_texture_slot(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn uniform(
    binding: u32,
    dynamic: bool,
    size: u64,
    stage: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stage,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: NonZeroU64::new(size),
        },
        count: None,
    }
}
fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    index: usize,
    shadow: bool,
    blend: bool,
) -> wgpu::RenderPipeline {
    pipeline_entries(
        device,
        layout,
        shader,
        index,
        shadow,
        blend,
        (
            "vertex_mesh",
            if shadow {
                "fragment_shadow"
            } else {
                "fragment_mesh"
            },
        ),
    )
}

// Entry points differ only for the explicitly gated textured camera pipeline.
fn pipeline_entries(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    index: usize,
    shadow: bool,
    blend: bool,
    entries: (&str, &str),
) -> wgpu::RenderPipeline {
    pipeline_entries_precision(device, layout, shader, index, shadow, blend, entries, false)
}

// The original SDR pipelines continue to target RGBA16Float.
#[allow(clippy::too_many_arguments)]
fn pipeline_entries_precision(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    index: usize,
    shadow: bool,
    blend: bool,
    entries: (&str, &str),
    scene_linear: bool,
) -> wgpu::RenderPipeline {
    #[cfg(not(feature = "gpu-canonical-raster"))]
    let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
    #[cfg(not(feature = "gpu-canonical-raster"))]
    let tangent_attributes = wgpu::vertex_attr_array![5 => Float32x4];
    #[cfg(not(feature = "gpu-canonical-raster"))]
    let vertex_buffers = [
        Some(wgpu::VertexBufferLayout {
            array_stride: VERTEX_BYTES,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        }),
        Some(wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &tangent_attributes,
        }),
    ];
    let color_targets = [Some(wgpu::ColorTargetState {
        format: if scene_linear {
            wgpu::TextureFormat::Rgba32Float
        } else {
            wgpu::TextureFormat::Rgba16Float
        },
        blend: blend.then_some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if shadow {
            "rve-native3d-caster-depth"
        } else {
            "rve-native3d-lit-triangles"
        }),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(entries.0),
            compilation_options: Default::default(),
            #[cfg(feature = "gpu-canonical-raster")]
            buffers: &[],
            #[cfg(not(feature = "gpu-canonical-raster"))]
            buffers: &vertex_buffers[..if entries.0.ends_with("_normal") { 2 } else { 1 }],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: if index >= 2 {
                wgpu::FrontFace::Cw
            } else {
                wgpu::FrontFace::Ccw
            },
            // Canonical descriptors already perform the CPU winding/cull decision.
            cull_mode: if !cfg!(feature = "gpu-canonical-raster") && index % 2 == 1 {
                Some(wgpu::Face::Back)
            } else {
                None
            },
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(!blend),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entries.1),
            compilation_options: Default::default(),
            targets: if shadow { &[] } else { &color_targets },
        }),
        multiview_mask: None,
        cache: None,
    })
}
impl GpuNative3d {
    pub fn new(device: &wgpu::Device, adapter: &wgpu::Adapter) -> Result3d<Self> {
        let required =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        for format in [
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Depth32Float,
        ] {
            if !adapter
                .get_texture_format_features(format)
                .allowed_usages
                .contains(required)
            {
                return Err(error(format!(
                    "native GPU {format:?} lacks required render/texture usages"
                )));
            }
        }
        let limits = device.limits();
        if limits.max_bind_groups < 2
            || limits.max_dynamic_uniform_buffers_per_pipeline_layout < 1
            || limits.max_uniform_buffers_per_shader_stage < 2
            || limits.max_sampled_textures_per_shader_stage < 1
            || limits.max_storage_buffers_per_shader_stage
                < if cfg!(feature = "gpu-canonical-raster") {
                    2
                } else {
                    1
                }
            || limits.max_vertex_buffers < 1
            || limits.max_vertex_attributes < 5
            || limits.max_vertex_buffer_array_stride < VERTEX_BYTES as u32
            || limits.max_inter_stage_shader_variables < 4
            || limits.max_color_attachments < 1
            || limits.max_compute_invocations_per_workgroup < 64
            || limits.max_compute_workgroup_size_x < 8
            || limits.max_compute_workgroup_size_y < 8
            || limits.max_compute_workgroups_per_dimension < 512
        {
            return Err(error(
                "requested device limits cannot execute native triangle/resolve pipelines",
            ));
        }
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rve-native3d-globals"),
            entries: &[
                uniform(0, false, GLOBAL_BYTES, wgpu::ShaderStages::FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(16),
                    },
                    count: None,
                },
            ],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rve-native3d-material"),
            entries: &material_layout_entries(),
        });
        let color_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rve-native3d-color-layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        // The caster shader only reads group 1 material. No map is bound while writing that map.
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rve-native3d-shadow-layout"),
            bind_group_layouts: &[None, Some(&material_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rve-native3d-trusted-shading"),
            source: wgpu::ShaderSource::Wgsl(shading_source()),
        });
        #[cfg(not(feature = "gpu-canonical-raster"))]
        let color_pipelines = std::array::from_fn(|index| {
            pipeline(device, &color_layout, &shader, index, false, false)
        });
        #[cfg(not(feature = "gpu-canonical-raster"))]
        let shadow_pipelines = std::array::from_fn(|index| {
            pipeline(device, &shadow_layout, &shader, index, true, false)
        });
        #[cfg(feature = "gpu-canonical-raster")]
        let (color_pipelines, shadow_pipelines) = {
            // Winding/culling lives in metadata; avoid compiling four identical carrier pipelines.
            let color = pipeline(device, &color_layout, &shader, 0, false, false);
            let shadow = pipeline(device, &shadow_layout, &shader, 0, true, false);
            (
                std::array::from_fn(|_| color.clone()),
                std::array::from_fn(|_| shadow.clone()),
            )
        };
        let resolve_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rve-native3d-resolve-layout"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(16),
                    },
                    count: None,
                },
                uniform(2, true, 16, wgpu::ShaderStages::COMPUTE),
            ],
        });
        let resolve_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("rve-native3d-resolve-pipeline-layout"),
                bind_group_layouts: &[Some(&resolve_layout)],
                immediate_size: 0,
            });
        let resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rve-native3d-trusted-resolve"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu_resolve.wgsl").into()),
        });
        let resolve_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("rve-native3d-resolve"),
            layout: Some(&resolve_pipeline_layout),
            module: &resolve_shader,
            entry_point: Some("resolve_native"),
            compilation_options: Default::default(),
            cache: None,
        });
        let hdr_resolve_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rve-native3d-hdr-ao-resolve"),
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
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(16),
                        },
                        count: None,
                    },
                    uniform(2, true, RESOLVE_PARAMS_BYTES, wgpu::ShaderStages::COMPUTE),
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });
        let hdr_resolve_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("rve-native3d-hdr-ao-resolve-pipeline-layout"),
                bind_group_layouts: &[Some(&hdr_resolve_layout)],
                immediate_size: 0,
            });
        let hdr_resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rve-native3d-hdr-ao-resolve-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu_resolve_hdr_ao.wgsl").into()),
        });
        let hdr_resolve_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("rve-native3d-hdr-ao-resolve-pipeline"),
                layout: Some(&hdr_resolve_pipeline_layout),
                module: &hdr_resolve_shader,
                entry_point: Some("resolve_native_hdr_ao"),
                compilation_options: Default::default(),
                cache: None,
            });
        let empty_environment = environment_buffer(device, None)?;
        let validation_error = pollster::block_on(validation.pop());
        let oom_error = pollster::block_on(oom.pop());
        if let Some(cause) = validation_error.or(oom_error) {
            return Err(error(cause.to_string()));
        }
        Ok(Self {
            globals_layout,
            material_layout,
            resolve_layout,
            color_pipelines,
            blend_pipelines: Mutex::new(None),
            #[cfg(not(feature = "gpu-canonical-raster"))]
            textured_shader: Mutex::new(None),
            #[cfg(not(feature = "gpu-canonical-raster"))]
            textured_pipelines: Mutex::new([None, None, None, None]),
            #[cfg(not(feature = "gpu-canonical-raster"))]
            hdr_textured_shader: Mutex::new(None),
            #[cfg(not(feature = "gpu-canonical-raster"))]
            hdr_textured_pipelines: Mutex::new([None, None, None, None]),
            #[cfg(not(feature = "gpu-canonical-raster"))]
            cached_textures: Mutex::new(Vec::new()),
            #[cfg(not(feature = "gpu-canonical-raster"))]
            filtered_shader: Mutex::new(None),
            #[cfg(not(feature = "gpu-canonical-raster"))]
            filtered_pipelines: Mutex::new([None, None, None, None]),
            hdr_half_pipelines: Mutex::new(None),
            linear_pipelines: Mutex::new(None),
            cached_environment: Mutex::new(None),
            environment_hits: AtomicU64::new(0),
            environment_uploads: AtomicU64::new(0),
            cached_targets: Mutex::new(None),
            cached_uploads: Mutex::new(None),
            empty_environment,
            color_pipeline_layout: color_layout,
            color_shader: shader,
            shadow_pipelines,
            resolve_pipeline,
            hdr_resolve_layout,
            hdr_resolve_pipeline,
            limits,
        })
    }

    fn with_prepared<T>(
        prepared: &PreparedScene3d,
        operation: impl FnOnce(&GpuInput3d<'_>) -> Result3d<T>,
    ) -> Result3d<T> {
        // Only tiny pass/light descriptors live on the stack; the admitted geometry stays borrowed.
        let empty_pass = GpuPass3d {
            vertices: &[],
            draws: &[],
        };
        let mut passes = [empty_pass; 4];
        let mut lens_offsets = [[0.0; 2]; 4];
        if prepared.camera_passes().len() > passes.len() {
            return Err(error("native GPU prepared camera pass count"));
        }
        for ((out, offset), pass) in passes
            .iter_mut()
            .zip(lens_offsets.iter_mut())
            .zip(prepared.camera_passes())
        {
            *out = GpuPass3d {
                vertices: pass.vertices(),
                draws: pass.draws(),
            };
            *offset = pass.lens_offset();
        }
        let mut lights = [GpuLight3d {
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [0.0; 3],
            intensity: 0.0,
            emitter: None,
        }; 8];
        if prepared.lights().len() > lights.len() {
            return Err(error("native GPU prepared light count"));
        }
        for (out, light) in lights.iter_mut().zip(prepared.lights()) {
            *out = GpuLight3d {
                view_direction: light.view_direction,
                linear_rgb: light.linear_rgb,
                intensity: light.intensity,
                emitter: light.emitter,
            };
        }
        let shadow = match (prepared.shadow(), prepared.shadow_pass()) {
            (None, None) => None,
            (Some(config), Some(pass)) => Some(GpuShadow3d {
                pass: GpuPass3d {
                    vertices: pass.vertices(),
                    draws: pass.draws(),
                },
                resolution: config.resolution,
                bias_ndc: config.bias_ndc,
                pcf3: matches!(config.filter, rve_scene::scene3d::ShadowFilter3d::Pcf3x3),
                light_index: u32::try_from(config.light_index)
                    .map_err(|_| error("native GPU shadow light index"))?,
            }),
            _ => return Err(error("native GPU prepared shadow pass mismatch")),
        };
        let input = GpuInput3d {
            environment: prepared.environment().cloned(),
            size: prepared.size(),
            clear_linear_rgba: prepared.clear_linear_premultiplied(),
            ambient_rgb: prepared.ambient_rgb(),
            lights: &lights[..prepared.lights().len()],
            camera_passes: &passes[..prepared.camera_passes().len()],
            lens_offsets,
            post_process_dof: prepared.post_process_dof(),
            outline_strength: prepared.outline_strength(),
            atmosphere: prepared.atmosphere(),
            shadow,
        };
        operation(&input)
    }

    /// Check this viewport before any output or upload allocation. Caller aggregates every exposure visit.
    pub fn preflight_prepared(
        &self,
        prepared: &PreparedScene3d,
        headroom: GpuHeadroom3d,
    ) -> Result3d<GpuReceipt3d> {
        self.preflight_prepared_with_work(prepared, headroom)
            .map(|(receipt, _)| receipt)
    }

    pub(crate) fn preflight_prepared_with_work(
        &self,
        prepared: &PreparedScene3d,
        headroom: GpuHeadroom3d,
    ) -> Result3d<(GpuReceipt3d, u64)> {
        Self::with_prepared(prepared, |input| {
            let layout = layout(input, &self.limits, headroom)?;
            Ok((layout.receipt, layout.model_work))
        })
    }

    /// Reserve a textured viewport before the frame allocates its GPU targets.
    /// The caller must sum `model_work` across every exposure visit and reserve
    /// the maximum peak together with all other live frame resources.
    #[cfg(not(feature = "gpu-canonical-raster"))]
    pub(crate) fn preflight_textured(
        &self,
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        sources: super::gpu_texture_resources::GpuTextureSources3d<'_>,
        headroom: GpuHeadroom3d,
        remaining_work: u64,
    ) -> Result3d<GpuTexturedPreflight3d> {
        Self::with_prepared(sources.prepared.scene(), |input| {
            // UV carriers use the same wider bounds here as at actual encoding.
            let layout = layout_mode(input, &self.limits, headroom, true)?;
            let request = TextureEncodeRequest3d {
                adapter,
                sources,
                remaining_work,
            };
            let admission =
                self.preflight_texture_request(device, input, &layout, headroom, request)?;
            // Reserve extra capacity so actual Vec capacities can be checked against
            // the same peak at encoding; an oversized allocation fails closed.
            let extra = add(
                add(
                    texture_lease_extra(sources.textures.len(), sources.textures.len())?,
                    normal_tangent_cost(sources.prepared)?,
                )?,
                65_536,
            )?;
            let peak_bound_bytes = add(
                add(layout.receipt.peak_bound_bytes, extra)?,
                admission.resource_owned_bytes,
            )?;
            let metadata_bytes = add(
                add(layout.receipt.host_packing_bytes, extra)?,
                admission.resource_metadata_bytes,
            )?;
            if peak_bound_bytes > headroom.owned_bytes.min(MAX_OWNED_BYTES)
                || metadata_bytes > headroom.metadata_bytes.min(MAX_METADATA_BYTES)
            {
                return Err(error("native GPU textured frame reservation"));
            }
            let validation_scan = texture_layout_validation_work(input)?;
            let model_work = texture_frame_work(layout.model_work, validation_scan, admission)?;
            if model_work > remaining_work.min(MAX_MODEL_WORK) {
                return Err(error("native GPU textured frame work"));
            }
            // One bounded allowance covers validation, triangle estimates, mapping,
            // and small fixed descriptor scans; it does not charge pixel shading.
            let preflight_work = add(
                add(validation_scan, admission.mapping_work)?,
                add(
                    admission.sampling_work.host_scan,
                    admission.first_preflight_work,
                )?,
            )?;
            Ok(GpuTexturedPreflight3d {
                peak_bound_bytes,
                metadata_bytes,
                model_work,
                preflight_work,
            })
        })
    }

    #[cfg(feature = "gpu-canonical-raster")]
    pub(crate) fn preflight_textured(
        &self,
        _device: &wgpu::Device,
        _adapter: &wgpu::Adapter,
        _sources: super::gpu_texture_resources::GpuTextureSources3d<'_>,
        _headroom: GpuHeadroom3d,
        _remaining_work: u64,
    ) -> Result3d<GpuTexturedPreflight3d> {
        Err(error(
            "canonical GPU descriptors do not support texture UVs",
        ))
    }

    #[cfg(feature = "gpu-canonical-bands")]
    pub(crate) fn band_extra_for_prepared(&self, prepared: &PreparedScene3d) -> Option<u64> {
        Self::with_prepared(prepared, |input| Ok(band_extra(input)))
            .ok()
            .flatten()
    }

    #[cfg(feature = "gpu-canonical-bands")]
    pub(crate) fn empty_carrier_extra_for_prepared(
        &self,
        prepared: &PreparedScene3d,
    ) -> Option<u64> {
        Self::with_prepared(prepared, |input| Ok(empty_carrier_extra(input)))
            .ok()
            .flatten()
    }

    pub fn encode_prepared(
        &self,
        device: &wgpu::Device,
        prepared: &PreparedScene3d,
        headroom: GpuHeadroom3d,
    ) -> Result3d<GpuEncodedViewport3d> {
        Self::with_prepared(prepared, |input| self.encode(device, input, headroom))
    }

    /// Admit and encode an unclamped native scene with FLOAT32 camera attachment.
    pub fn encode_prepared_scene_linear(
        &self,
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        prepared: &PreparedScene3d,
        headroom: GpuHeadroom3d,
    ) -> Result<GpuEncodedViewport3d, GpuHdrError3d> {
        let required =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let features = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba32Float);
        if !features.allowed_usages.contains(required) {
            return Err(GpuHdrError3d::UnsupportedFormat);
        }
        let has_blend = prepared
            .camera_passes()
            .iter()
            .flat_map(|pass| pass.draws())
            .any(|draw| draw.material.alpha == GpuAlpha3d::Blend);
        if has_blend
            && (!features
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
                || !device
                    .features()
                    .contains(wgpu::Features::FLOAT32_BLENDABLE))
        {
            return Err(GpuHdrError3d::UnsupportedBlend);
        }
        Self::with_prepared(prepared, |input| {
            let (encoded, lease) = self.encode_mode_impl(
                device,
                None,
                input,
                headroom,
                None,
                None,
                None,
                None,
                ColorPrecision3d::SceneLinearF32,
            )?;
            debug_assert!(lease.is_none());
            Ok(encoded)
        })
        .map_err(Into::into)
    }

    /// Conservative draw work and resource receipt, excluding staging and caller data.
    pub fn preflight_prepared_scene_linear(
        &self,
        prepared: &PreparedScene3d,
        headroom: GpuHeadroom3d,
    ) -> Result<(GpuReceipt3d, u64), GpuError3d> {
        Self::with_prepared(prepared, |input| {
            let layout = layout_mode_precision(input, &self.limits, headroom, false, true)?;
            Ok((layout.receipt, layout.model_work))
        })
    }

    #[allow(dead_code)]
    pub(crate) fn encode_prepared_with_bands(
        &self,
        device: &wgpu::Device,
        prepared: &PreparedScene3d,
        headroom: GpuHeadroom3d,
        bands: bool,
        empty_cull: bool,
    ) -> Result3d<GpuEncodedViewport3d> {
        self.encode_prepared_with_bands_hdr(
            device, None, prepared, headroom, bands, empty_cull, false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_prepared_with_bands_hdr(
        &self,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        prepared: &PreparedScene3d,
        headroom: GpuHeadroom3d,
        bands: bool,
        empty_cull: bool,
        hdr_unclamped: bool,
    ) -> Result3d<GpuEncodedViewport3d> {
        Self::with_prepared(prepared, |input| {
            let (encoded, lease) = self.encode_mode_impl(
                device,
                queue,
                input,
                headroom,
                Some((bands, empty_cull)),
                None,
                None,
                None,
                if hdr_unclamped {
                    ColorPrecision3d::HdrHalf
                } else {
                    ColorPrecision3d::SdrClamped
                },
            )?;
            debug_assert!(lease.is_none());
            Ok(encoded)
        })
    }

    pub fn encode(
        &self,
        device: &wgpu::Device,
        input: &GpuInput3d<'_>,
        headroom: GpuHeadroom3d,
    ) -> Result3d<GpuEncodedViewport3d> {
        self.encode_mode(device, input, headroom, None)
    }

    // Nominal combined admission is allocation-free and runs before packing or encoder creation.
    #[cfg(not(feature = "gpu-canonical-raster"))]
    fn preflight_texture_request(
        &self,
        device: &wgpu::Device,
        input: &GpuInput3d<'_>,
        layout: &Layout3d,
        headroom: GpuHeadroom3d,
        request: TextureEncodeRequest3d<'_>,
    ) -> Result3d<TextureAdmission3d> {
        use super::gpu_texture_resources::{GpuTextureHeadroom3d, GpuTextureResources3d};
        let sources = request.sources;
        let prepared = sources.prepared;
        let count = sources.textures.len();
        if count > 512
            || count != prepared.texture_binding_count()
            || count != sources.bindings.all_material_bindings().count()
        {
            return Err(error("native GPU texture binding count"));
        }
        if self.limits.max_inter_stage_shader_variables
            < if sources.bindings.normal_maps.is_empty() {
                5
            } else {
                6
            }
        {
            return Err(error("native GPU texture varying limit"));
        }
        let draw_count = prepared
            .scene()
            .camera_passes()
            .iter()
            .try_fold(0_u64, |sum, pass| add(sum, pass.draws().len() as u64))?;
        // The mapping validation runs here and again at actual allocation.
        let mapping_work = add(
            add(128, mul(draw_count, 4)?)?,
            mul(normal_tangent_cost(prepared)?, 4)?,
        )?;
        if !sources.bindings.normal_maps.is_empty()
            && (self.limits.max_vertex_buffers < 2 || self.limits.max_vertex_attributes < 6)
        {
            return Err(error("native GPU tangent vertex capability"));
        }
        let available = request
            .remaining_work
            .min(MAX_MODEL_WORK)
            .checked_sub(add(layout.model_work, mapping_work)?)
            .ok_or_else(|| error("native GPU texture shared work budget"))?;
        let sampling_work = prepared_texture_sampling_work(input, prepared, available, false)?;
        let available = available
            .checked_sub(sampling_work.total()?)
            .ok_or_else(|| error("native GPU texture shared work budget"))?;
        for (i, pass) in prepared.scene().camera_passes().iter().enumerate() {
            // GPU vertex descriptors may only consume an admitted, pass-relative stream.
            if !sources.bindings.normal_maps.is_empty() {
                let tangents = prepared
                    .tangents(i)
                    .ok_or_else(|| error("missing GPU tangents"))?;
                if tangents.len() != pass.vertices().len()
                    || tangents.iter().flatten().any(|value| !value.is_finite())
                    || (tangents.len() as u64)
                        .checked_mul(16)
                        .is_none_or(|bytes| bytes > self.limits.max_buffer_size)
                {
                    return Err(error("invalid native GPU tangents"));
                }
            }
            let mapping = prepared
                .draw_bindings(i)
                .ok_or_else(|| error("native GPU texture mapping missing"))?;
            if mapping.len() != pass.draws().len() {
                return Err(error("native GPU texture mapping length"));
            }
            for (draw, binding) in pass.draws().iter().zip(mapping) {
                if let Some(index) = binding
                    && (*index >= count || draw.material.alpha != GpuAlpha3d::Opaque)
                {
                    return Err(error("native GPU textured draw binding"));
                }
            }
        }
        let extra = add(
            texture_lease_extra(count, count)?,
            normal_tangent_cost(prepared)?,
        )?;
        let owned = headroom
            .owned_bytes
            .min(MAX_OWNED_BYTES)
            .checked_sub(add(layout.receipt.peak_bound_bytes, extra)?)
            .ok_or_else(|| error("native GPU texture shared owned budget"))?;
        let metadata = headroom
            .metadata_bytes
            .min(MAX_METADATA_BYTES)
            .checked_sub(add(layout.receipt.host_packing_bytes, extra)?)
            .ok_or_else(|| error("native GPU texture shared metadata budget"))?;
        // Reserve two identity preflights but only one staging/upload operation.
        let plan = GpuTextureResources3d::preflight(
            device,
            request.adapter,
            sources,
            GpuTextureHeadroom3d {
                resource_bytes: owned,
                host_metadata_bytes: metadata,
                work: available,
            },
        )
        .map_err(|cause| error(cause.to_string()))?;
        if add(plan.receipt.work, plan.receipt.preflight_work)? > available {
            return Err(error("native GPU texture shared work budget"));
        }
        Ok(TextureAdmission3d {
            sampling_work,
            mapping_work,
            first_preflight_work: plan.receipt.preflight_work,
            resource_work: plan.receipt.work,
            resource_owned_bytes: plan.receipt.tracked_total_bytes,
            resource_metadata_bytes: plan.receipt.host_metadata_bytes,
        })
    }

    #[cfg(feature = "gpu-canonical-raster")]
    fn preflight_texture_request(
        &self,
        _device: &wgpu::Device,
        _input: &GpuInput3d<'_>,
        _layout: &Layout3d,
        _headroom: GpuHeadroom3d,
        _request: TextureEncodeRequest3d<'_>,
    ) -> Result3d<TextureAdmission3d> {
        Err(error(
            "canonical GPU descriptors do not support texture UVs",
        ))
    }

    // The caller retains this lease with the viewport until submission completes.
    #[cfg(not(feature = "gpu-canonical-raster"))]
    #[allow(clippy::too_many_arguments)]
    fn prepare_texture_lease(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        layout: &Layout3d,
        headroom: GpuHeadroom3d,
        request: TextureEncodeRequest3d<'_>,
        admission: TextureAdmission3d,
        hdr_unclamped: bool,
    ) -> Result3d<GpuTextureLease3d> {
        use super::gpu_texture_resources::{GpuTextureHeadroom3d, GpuTextureResources3d};
        let sources = request.sources;
        let prepared = sources.prepared;
        let count = sources.textures.len();
        if count > 512
            || count != prepared.texture_binding_count()
            || count != sources.bindings.all_material_bindings().count()
        {
            return Err(error("native GPU texture binding count"));
        }
        if self.limits.max_inter_stage_shader_variables
            < if sources.bindings.normal_maps.is_empty() {
                5
            } else {
                6
            }
        {
            return Err(error("native GPU texture varying limit"));
        }
        // Check every camera mapping and material mode before allocating GPU objects.
        for (i, pass) in prepared.scene().camera_passes().iter().enumerate() {
            let mapping = prepared
                .draw_bindings(i)
                .ok_or_else(|| error("native GPU texture mapping missing"))?;
            if mapping.len() != pass.draws().len() {
                return Err(error("native GPU texture mapping length"));
            }
            for (draw, binding) in pass.draws().iter().zip(mapping) {
                if let Some(index) = binding
                    && (*index >= count || draw.material.alpha != GpuAlpha3d::Opaque)
                {
                    return Err(error("native GPU textured draw binding"));
                }
            }
        }
        // Reject impossible combined budgets before reserving draw binding metadata.
        let nominal_extra = add(
            texture_lease_extra(count, count)?,
            normal_tangent_cost(prepared)?,
        )?;
        if add(layout.receipt.peak_bound_bytes, nominal_extra)?
            > headroom.owned_bytes.min(MAX_OWNED_BYTES)
            || add(layout.receipt.host_packing_bytes, nominal_extra)?
                > headroom.metadata_bytes.min(MAX_METADATA_BYTES)
        {
            return Err(error("native GPU texture shared nominal budget"));
        }
        let mut bindings = Vec::new();
        bindings
            .try_reserve_exact(count)
            .map_err(|_| error("native GPU texture binding allocation"))?;
        // Fixed allowance models shader, layouts and four pipelines; driver allocations are opaque.
        let extra = add(
            texture_lease_extra(count, bindings.capacity())?,
            normal_tangent_cost(prepared)?,
        )?;
        let owned = headroom
            .owned_bytes
            .min(MAX_OWNED_BYTES)
            .checked_sub(add(layout.receipt.peak_bound_bytes, extra)?)
            .ok_or_else(|| error("native GPU texture shared owned budget"))?;
        let metadata = headroom
            .metadata_bytes
            .min(MAX_METADATA_BYTES)
            .checked_sub(add(layout.receipt.host_packing_bytes, extra)?)
            .ok_or_else(|| error("native GPU texture shared metadata budget"))?;
        // The exact GPU conservative sampling estimate was precharged before packing.
        let sampling = admission.sampling_work.total()?;
        let work = request
            .remaining_work
            .min(MAX_MODEL_WORK)
            .checked_sub(add(
                add(layout.model_work, sampling)?,
                add(admission.mapping_work, admission.first_preflight_work)?,
            )?)
            .ok_or_else(|| error("native GPU texture shared work budget"))?;
        let resource_headroom = GpuTextureHeadroom3d {
            resource_bytes: owned,
            host_metadata_bytes: metadata,
            work,
        };
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let normal = !sources.bindings.normal_maps.is_empty();
        let tangent_result = (|| -> Result3d<[Option<wgpu::Buffer>; 4]> {
            let mut tangent_buffers: [Option<wgpu::Buffer>; 4] = std::array::from_fn(|_| None);
            if normal {
                for (index, pass) in prepared.scene().camera_passes().iter().enumerate() {
                    let tangents = prepared
                        .tangents(index)
                        .ok_or_else(|| error("missing GPU tangents"))?;
                    if tangents.len() != pass.vertices().len() {
                        return Err(error("native GPU tangent count"));
                    }
                    if tangents.is_empty() {
                        continue;
                    }
                    let bytes = tangents
                        .len()
                        .checked_mul(16)
                        .ok_or_else(|| error("GPU tangent overflow"))?;
                    if bytes as u64 > self.limits.max_buffer_size {
                        return Err(error("GPU tangent buffer limit"));
                    }
                    let mut packed = Vec::new();
                    packed
                        .try_reserve_exact(bytes)
                        .map_err(|_| error("GPU tangent allocation"))?;
                    for tangent in tangents {
                        for value in tangent {
                            packed.extend_from_slice(&value.to_le_bytes());
                        }
                    }
                    if packed.capacity() != bytes {
                        return Err(error("GPU tangent allocation exceeded admission"));
                    }
                    tangent_buffers[index] = Some(mapped_buffer_with_capacity(
                        device,
                        &packed,
                        bytes as u64,
                        wgpu::BufferUsages::VERTEX,
                        "native-normal-tangents",
                    )?);
                }
            }
            Ok(tangent_buffers)
        })();
        let tangent_validation = pollster::block_on(validation.pop());
        let tangent_oom = pollster::block_on(oom.pop());
        let tangent_buffers = tangent_result?;
        if let Some(cause) = tangent_validation.or(tangent_oom) {
            return Err(error(cause.to_string()));
        }
        let emissive = !sources.bindings.emissive.is_empty();
        let dual = !sources.bindings.metallic_roughness.is_empty();
        let slot_count = if normal {
            4
        } else if emissive {
            3
        } else if dual {
            2
        } else {
            1
        };
        let cached = self.get_or_create_textured_pipelines(device, slot_count, hdr_unclamped)?;
        // Compute a fast content-addressed key from already-computed texture source hashes and roles.
        let mut tex_key_hasher = blake3::Hasher::new();
        tex_key_hasher.update(&(slot_count as u64).to_le_bytes());
        tex_key_hasher.update(&[u8::from(hdr_unclamped)]);
        tex_key_hasher.update(&(count as u64).to_le_bytes());
        for (i, tex) in sources.textures.iter().enumerate() {
            tex_key_hasher.update(tex.source_hash().as_bytes());
            tex_key_hasher.update(&[
                u8::from(tex.is_data_texture()),
                u8::from(tex.is_emissive_texture()),
            ]);
            let (b, d, e, n) = prepared.texture_roles(i);
            for role in [b, d, e, n] {
                tex_key_hasher.update(&(role.unwrap_or(usize::MAX) as u64).to_le_bytes());
            }
        }
        let tex_key = tex_key_hasher.finalize();

        let cached_tex = {
            let guard = self
                .cached_textures
                .lock()
                .map_err(|_| error("native GPU texture cache lock poisoned"))?;
            guard
                .iter()
                .find(|entry| entry.key == tex_key)
                .map(|entry| (Arc::clone(&entry.resources), entry.bindings.clone()))
        };

        let (resources, bindings) = if let Some((res, bgs)) = cached_tex {
            (res, bgs)
        } else {
            let uploaded = Arc::new(
                GpuTextureResources3d::encode(
                    device,
                    request.adapter,
                    encoder,
                    sources,
                    resource_headroom,
                )
                .map_err(|cause| error(cause.to_string()))?,
            );
            let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            for index in 0..count {
                let (base, data, emission, normal_map) = prepared.texture_roles(index);
                // An absent role reuses the current view; the material flag prevents sampling it.
                let base_view = uploaded
                    .view_for_binding(base.unwrap_or(index))
                    .ok_or_else(|| error("invalid base texture binding"))?;
                let data_view = uploaded
                    .view_for_binding(data.unwrap_or(index))
                    .ok_or_else(|| error("invalid material texture binding"))?;
                let emissive_view = uploaded
                    .view_for_binding(emission.unwrap_or(index))
                    .ok_or_else(|| error("invalid emissive texture binding"))?;
                let normal_view = uploaded
                    .view_for_binding(normal_map.unwrap_or(index))
                    .ok_or_else(|| error("invalid normal texture binding"))?;
                let entries = [
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(base_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(data_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(emissive_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(normal_view),
                    },
                ];
                bindings.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("rve-native3d-opaque-texture-binding"),
                    layout: &cached.texture_layout,
                    entries: &entries[..slot_count],
                }));
            }
            let validation_error = pollster::block_on(validation.pop());
            let oom_error = pollster::block_on(oom.pop());
            if let Some(cause) = validation_error.or(oom_error) {
                return Err(error(cause.to_string()));
            }
            // Keep at most 4 recent textured model sets cached to bound GPU VRAM cleanly.
            let mut guard = self
                .cached_textures
                .lock()
                .map_err(|_| error("native GPU texture cache lock poisoned"))?;
            if guard.len() >= 4 {
                guard.remove(0);
            }
            guard.push(CachedGpuTextures {
                key: tex_key,
                resources: Arc::clone(&uploaded),
                bindings: bindings.clone(),
            });
            (uploaded, bindings)
        };
        let receipt = resources.receipt();
        let owned_bytes = add(extra, receipt.tracked_total_bytes)?;
        let metadata_bytes = add(extra, receipt.host_metadata_bytes)?;
        let model_work = add(
            add(layout.model_work, sampling)?,
            add(
                admission.mapping_work,
                add(admission.first_preflight_work, receipt.work)?,
            )?,
        )?;
        Ok(GpuTextureLease3d {
            _resources: resources,
            _tangents: tangent_buffers,
            _bindings: bindings,
            _pipelines: cached.pipelines,
            _layout: cached.texture_layout,
            _pipeline_layout: cached.pipeline_layout,
            _shader: cached.shader,
            owned_bytes,
            metadata_bytes,
            model_work,
        })
    }

    #[cfg(not(feature = "gpu-canonical-raster"))]
    fn get_or_create_textured_pipelines(
        &self,
        device: &wgpu::Device,
        slot_count: usize,
        hdr_unclamped: bool,
    ) -> Result3d<CachedTexturedPipelines> {
        let idx = slot_count
            .checked_sub(1)
            .filter(|&i| i < 4)
            .ok_or_else(|| error("invalid textured slot count"))?;
        let pipeline_cache = if hdr_unclamped {
            &self.hdr_textured_pipelines
        } else {
            &self.textured_pipelines
        };
        let shader_cache = if hdr_unclamped {
            &self.hdr_textured_shader
        } else {
            &self.textured_shader
        };
        {
            let guard = pipeline_cache
                .lock()
                .map_err(|_| error("native GPU textured pipeline lock poisoned"))?;
            if let Some(cached) = &guard[idx] {
                return Ok(cached.clone());
            }
        }
        let shader = {
            let mut shader_guard = shader_cache
                .lock()
                .map_err(|_| error("native GPU textured shader lock poisoned"))?;
            if let Some(existing) = shader_guard.as_ref() {
                existing.clone()
            } else {
                let mut combined = format!(
                    "{}\n{}\n{}\n{}",
                    SURFACE_COMMON_WGSL,
                    include_str!("gpu.wgsl"),
                    include_str!("gpu_texture.wgsl"),
                    include_str!("gpu_textured.wgsl")
                );
                if hdr_unclamped {
                    let bounded = "clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0))";
                    if combined.matches(bounded).count() != 2 {
                        return Err(error("native GPU textured HDR shader boundary changed"));
                    }
                    combined =
                        combined.replace(bounded, "clamp(rgb, vec3<f32>(0.0), vec3<f32>(64.0))");
                    let single_ibl =
                        "return radiance * (f0 * coefficients.x + vec3<f32>(coefficients.y));";
                    if combined.matches(single_ibl).count() != 1 {
                        return Err(error("native GPU textured HDR IBL boundary changed"));
                    }
                    combined = combined.replace(
                        single_ibl,
                        "let ess = max(coefficients.x + coefficients.y, 1.0e-4); let energy_comp = vec3<f32>(1.0) + f0 * (1.0 / ess - 1.0); return radiance * (f0 * coefficients.x + vec3<f32>(coefficients.y)) * energy_comp;",
                    );
                    combined = upgrade_wgsl_soft_shadows(&combined)?;
                }
                let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let compiled = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(if hdr_unclamped {
                        "rve-native3d-textured-hdr-shading"
                    } else {
                        "rve-native3d-textured-shading"
                    }),
                    source: wgpu::ShaderSource::Wgsl(combined.into()),
                });
                let v = pollster::block_on(validation.pop());
                let o = pollster::block_on(oom.pop());
                if let Some(cause) = v.or(o) {
                    return Err(error(cause.to_string()));
                }
                *shader_guard = Some(compiled.clone());
                compiled
            }
        };
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let slots = [
            native_texture_slot(0),
            native_texture_slot(1),
            native_texture_slot(2),
            native_texture_slot(3),
        ];
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rve-native3d-opaque-texture-layout"),
            entries: &slots[..slot_count],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rve-native3d-textured-pipeline-layout"),
            bind_group_layouts: &[
                Some(&self.globals_layout),
                Some(&self.material_layout),
                Some(&texture_layout),
            ],
            immediate_size: 0,
        });
        let entries = match slot_count {
            4 => ("vertex_textured_normal", "fragment_textured_normal"),
            3 => ("vertex_textured", "fragment_textured_emissive"),
            2 => ("vertex_textured", "fragment_textured"),
            _ => ("vertex_textured", "fragment_textured_single"),
        };
        let pipelines = std::array::from_fn(|index| {
            pipeline_entries(
                device,
                &pipeline_layout,
                &shader,
                index,
                false,
                false,
                entries,
            )
        });
        let v = pollster::block_on(validation.pop());
        let o = pollster::block_on(oom.pop());
        if let Some(cause) = v.or(o) {
            return Err(error(cause.to_string()));
        }
        let created = CachedTexturedPipelines {
            texture_layout,
            pipeline_layout,
            shader,
            pipelines,
        };
        let mut guard = pipeline_cache
            .lock()
            .map_err(|_| error("native GPU textured pipeline lock poisoned"))?;
        guard[idx] = Some(created.clone());
        Ok(created)
    }

    #[cfg(not(feature = "gpu-canonical-raster"))]
    fn get_or_create_filtered_pipelines(
        &self,
        device: &wgpu::Device,
        slot_count: usize,
    ) -> Result3d<CachedFilteredPipelines> {
        let idx = slot_count
            .checked_sub(1)
            .filter(|&i| i < 4)
            .ok_or_else(|| error("invalid filtered slot count"))?;
        {
            let guard = self
                .filtered_pipelines
                .lock()
                .map_err(|_| error("native GPU filtered pipeline lock poisoned"))?;
            if let Some(cached) = &guard[idx] {
                return Ok(cached.clone());
            }
        }
        let (shader, footprint_layout) = {
            let mut shader_guard = self
                .filtered_shader
                .lock()
                .map_err(|_| error("native GPU filtered shader lock poisoned"))?;
            if let Some(existing) = shader_guard.as_ref() {
                existing.clone()
            } else {
                let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let storage = |binding, visibility, read_only| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                };
                let footprint_layout =
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("native-filtered-footprints"),
                        entries: &[
                            storage(0, wgpu::ShaderStages::VERTEX, true),
                            storage(1, wgpu::ShaderStages::FRAGMENT, true),
                            storage(2, wgpu::ShaderStages::FRAGMENT, false),
                        ],
                    });
                let compiled = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("native-filtered-shading"),
                    source: wgpu::ShaderSource::Wgsl(
                        format!(
                            "{}\n{}\n{}\n{}\n{}\n{}\n{}",
                            SURFACE_COMMON_WGSL,
                            include_str!("gpu.wgsl"),
                            include_str!("gpu_texture.wgsl"),
                            include_str!("gpu_textured.wgsl"),
                            include_str!("gpu_texture_mip.wgsl"),
                            include_str!("gpu_texture_footprint.wgsl"),
                            include_str!("gpu_textured_mip.wgsl")
                        )
                        .into(),
                    ),
                });
                let v = pollster::block_on(validation.pop());
                let o = pollster::block_on(oom.pop());
                if let Some(cause) = v.or(o) {
                    return Err(error(cause.to_string()));
                }
                let pair = (compiled, footprint_layout);
                *shader_guard = Some(pair.clone());
                pair
            }
        };
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let slots = [
            native_texture_slot(0),
            native_texture_slot(1),
            native_texture_slot(2),
            native_texture_slot(3),
        ];
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("native-filtered-textures"),
            entries: &slots[..slot_count],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("native-filtered-pipeline-layout"),
            bind_group_layouts: &[
                Some(&self.globals_layout),
                Some(&self.material_layout),
                Some(&texture_layout),
                Some(&footprint_layout),
            ],
            immediate_size: 0,
        });
        let entries = match slot_count {
            4 => ("vertex_textured_mip_normal", "fragment_textured_mip_normal"),
            3 => ("vertex_textured_mip", "fragment_textured_mip_emissive"),
            2 => ("vertex_textured_mip", "fragment_textured_mip"),
            _ => ("vertex_textured_mip", "fragment_textured_mip_single"),
        };
        let pipelines = std::array::from_fn(|i| {
            pipeline_entries(device, &pipeline_layout, &shader, i, false, false, entries)
        });
        let v = pollster::block_on(validation.pop());
        let o = pollster::block_on(oom.pop());
        if let Some(cause) = v.or(o) {
            return Err(error(cause.to_string()));
        }
        let created = CachedFilteredPipelines {
            texture_layout,
            footprint_layout,
            pipeline_layout,
            shader,
            pipelines,
        };
        let mut guard = self
            .filtered_pipelines
            .lock()
            .map_err(|_| error("native GPU filtered pipeline lock poisoned"))?;
        guard[idx] = Some(created.clone());
        Ok(created)
    }

    #[cfg(feature = "gpu-canonical-raster")]
    #[allow(clippy::too_many_arguments)]
    fn prepare_texture_lease(
        &self,
        _device: &wgpu::Device,
        _encoder: &mut wgpu::CommandEncoder,
        _layout: &Layout3d,
        _headroom: GpuHeadroom3d,
        _request: TextureEncodeRequest3d<'_>,
        _admission: TextureAdmission3d,
        _hdr_unclamped: bool,
    ) -> Result3d<GpuTextureLease3d> {
        Err(error(
            "canonical GPU descriptors do not support texture UVs",
        ))
    }

    // Build the opt-in shaded mip pipeline only after combined frame admission.
    #[cfg(not(feature = "gpu-canonical-raster"))]
    fn prepare_filtered_pipeline(
        &self,
        device: &wgpu::Device,
        resources: &super::gpu_filtered_resources::GpuFilteredResources3d,
        sources: super::gpu_filtered_resources::FilteredSources3d<'_>,
        allowed_bytes: u64,
    ) -> Result3d<GpuFilteredPipeline3d> {
        let prepared = sources.textures.prepared;
        let normal = !sources.textures.bindings.normal_maps.is_empty();
        let emissive = !sources.textures.bindings.emissive.is_empty();
        let dual = !sources.textures.bindings.metallic_roughness.is_empty();
        let slot_count = if normal {
            4
        } else if emissive {
            3
        } else if dual {
            2
        } else {
            1
        };
        let count = sources.textures.textures.len();
        let passes = sources.footprint.uv().scene().camera_passes().len();
        if count > 512 || !matches!(passes, 1 | 4) {
            return Err(error("filtered binding count"));
        }
        let mut textures = Vec::new();
        textures
            .try_reserve_exact(count)
            .map_err(|_| error("filtered binding allocation"))?;
        if filtered_pipeline_cost(count, textures.capacity(), passes)?.0 > allowed_bytes {
            return Err(error("filtered binding capacity budget"));
        }
        if (0..count).any(|i| resources.view(i).is_none())
            || (0..passes).any(|i| resources.footprint().pass(i).is_none())
        {
            return Err(error("filtered resource mapping"));
        }
        let cached = self.get_or_create_filtered_pipelines(device, slot_count)?;
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        for i in 0..count {
            let (base, data, emission, normal_map) = prepared.texture_roles(i);
            let base_view = resources
                .view(base.unwrap_or(i))
                .ok_or_else(|| error("invalid filtered base binding"))?;
            let data_view = resources
                .view(data.unwrap_or(i))
                .ok_or_else(|| error("invalid filtered material binding"))?;
            let emissive_view = resources
                .view(emission.unwrap_or(i))
                .ok_or_else(|| error("invalid filtered emissive binding"))?;
            let normal_view = resources
                .view(normal_map.unwrap_or(i))
                .ok_or_else(|| error("invalid filtered normal binding"))?;
            let entries = [
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(base_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(data_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(emissive_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(normal_view),
                },
            ];
            textures.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("native-filtered-texture"),
                layout: &cached.texture_layout,
                entries: &entries[..slot_count],
            }));
        }
        let mut pass_bindings = std::array::from_fn(|_| None);
        for (i, slot) in pass_bindings.iter_mut().enumerate().take(passes) {
            let (mapping, planes) = resources
                .footprint()
                .pass(i)
                .expect("prevalidated filtered pass");
            *slot = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("native-filtered-pass"),
                layout: &cached.footprint_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: mapping.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: planes.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: resources.footprint().error_status().as_entire_binding(),
                    },
                ],
            }));
        }
        let v = pollster::block_on(validation.pop());
        let o = pollster::block_on(oom.pop());
        if let Some(cause) = v.or(o) {
            return Err(error(cause.to_string()));
        }
        Ok(GpuFilteredPipeline3d {
            textures,
            passes: pass_bindings,
            pipelines: cached.pipelines,
            _texture_layout: cached.texture_layout,
            _footprint_layout: cached.footprint_layout,
            _pipeline_layout: cached.pipeline_layout,
            _shader: cached.shader,
        })
    }

    // This nominal preflight creates no GPU resources or command encoder.
    // Repeated external calls need additional work accounting before frame integration.
    #[cfg(not(feature = "gpu-canonical-raster"))]
    #[allow(dead_code)]
    pub(super) fn preflight_filtered(
        &self,
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        sources: super::gpu_filtered_resources::FilteredSources3d<'_>,
        headroom: GpuHeadroom3d,
        remaining_work: u64,
    ) -> Result3d<GpuFilteredPreflight3d> {
        use super::gpu_filtered_resources::{FilteredHeadroom3d, GpuFilteredResources3d};
        use super::gpu_footprint_gate::{GateHeadroom3d, PendingFootprintFrame3d};
        let owned_limit = headroom.owned_bytes.min(MAX_OWNED_BYTES);
        let metadata_limit = headroom.metadata_bytes.min(MAX_METADATA_BYTES);
        let work_limit = remaining_work.min(MAX_MODEL_WORK);
        let resource_room = FilteredHeadroom3d {
            resource_bytes: owned_limit,
            metadata_bytes: metadata_limit,
            work: work_limit,
        };
        let resource = GpuFilteredResources3d::preflight(device, adapter, sources, resource_room)
            .map_err(|e| error(format!("filtered resource admission: {e:?}")))?;
        let passes = sources.footprint.uv().scene().camera_passes().len();
        let count = sources.textures.textures.len();
        let (pipeline_bytes, pipeline_work) = filtered_pipeline_cost(count, count, passes)?;
        let gate_room = GateHeadroom3d {
            resource_bytes: owned_limit,
            metadata_bytes: metadata_limit,
            work: work_limit,
        };
        let gate = PendingFootprintFrame3d::<GpuFilteredViewport3d>::preflight(device, gate_room)
            .map_err(|e| error(format!("filtered status admission: {e:?}")))?;
        // One extra bounded scan and a conservative per-fragment charge cover LOD,
        // two mip levels and worst-case atomic status writes.
        let sampling_estimate = Self::with_prepared(sources.footprint.uv().scene(), |input| {
            prepared_texture_sampling_work(input, sources.footprint.uv(), work_limit, true)
        })?;
        let extra_sampling = add(
            sampling_estimate.host_scan,
            mul(sampling_estimate.fragment_sampling, 8)?,
        )?;
        let extra_owned = add(
            add(resource.resource_bytes, pipeline_bytes)?,
            gate.resource_bytes,
        )?;
        let extra_metadata = add(
            add(resource.metadata_bytes, pipeline_bytes)?,
            gate.metadata_bytes,
        )?;
        let extra_work = add(
            add(add(resource.work, resource.preflight_work)?, pipeline_work)?,
            add(gate.work, extra_sampling)?,
        )?;
        let native_room = GpuHeadroom3d {
            owned_bytes: owned_limit
                .checked_sub(extra_owned)
                .ok_or_else(|| error("filtered owned budget"))?,
            metadata_bytes: metadata_limit
                .checked_sub(extra_metadata)
                .ok_or_else(|| error("filtered metadata budget"))?,
        };
        let native_work = work_limit
            .checked_sub(extra_work)
            .ok_or_else(|| error("filtered work budget"))?;
        let native_plan =
            self.preflight_textured(device, adapter, sources.textures, native_room, native_work)?;
        let peak_bound_bytes = add(native_plan.peak_bound_bytes, extra_owned)?;
        let metadata_bytes = add(native_plan.metadata_bytes, extra_metadata)?;
        let model_work = add(native_plan.model_work, extra_work)?;
        // Repeat only the host scans and identities, not drawing or resource uploads.
        let preflight_work = add(
            add(resource.preflight_work, native_plan.preflight_work)?,
            add(sampling_estimate.host_scan, 1024)?,
        )?;
        Ok(GpuFilteredPreflight3d {
            peak_bound_bytes,
            metadata_bytes,
            model_work,
            preflight_work,
            resource,
            gate,
            pipeline_bytes,
            native_room,
            native_work,
        })
    }

    /// Encode a private filtered native viewport; the returned frame is still unverified.
    /// The caller separately charges the prepared scene, captured assets, CPU mip chains and host pack.
    #[cfg(not(feature = "gpu-canonical-raster"))]
    #[allow(dead_code)]
    pub(super) fn encode_filtered(
        &self,
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        sources: super::gpu_filtered_resources::FilteredSources3d<'_>,
        headroom: GpuHeadroom3d,
        remaining_work: u64,
    ) -> Result3d<super::gpu_footprint_gate::PendingFootprintFrame3d<GpuFilteredViewport3d>> {
        use super::gpu_filtered_resources::{FilteredHeadroom3d, GpuFilteredResources3d};
        use super::gpu_footprint_gate::{GateHeadroom3d, PendingFootprintFrame3d};
        let GpuFilteredPreflight3d {
            peak_bound_bytes,
            metadata_bytes,
            model_work,
            preflight_work: _,
            resource,
            gate,
            pipeline_bytes,
            native_room,
            native_work,
        } = self.preflight_filtered(device, adapter, sources, headroom, remaining_work)?;
        // All combined admissions precede creation of the encoder and GPU resources.
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("native-filtered-viewport"),
        });
        let resource_exact = FilteredHeadroom3d {
            resource_bytes: resource.resource_bytes,
            metadata_bytes: resource.metadata_bytes,
            work: resource.work,
        };
        let resources =
            GpuFilteredResources3d::encode(device, adapter, &mut encoder, sources, resource_exact)
                .map_err(|e| error(format!("filtered resources: {e:?}")))?;
        let pipeline =
            self.prepare_filtered_pipeline(device, &resources, sources, pipeline_bytes)?;
        let request = TextureEncodeRequest3d {
            adapter,
            sources: sources.textures,
            remaining_work: native_work,
        };
        let (encoded, lease) = Self::with_prepared(sources.footprint.uv().scene(), |input| {
            self.encode_mode_impl(
                device,
                None,
                input,
                native_room,
                None,
                Some(request),
                Some(&pipeline),
                Some(encoder),
                ColorPrecision3d::SdrClamped,
            )
        })?;
        let lease = lease.ok_or_else(|| error("missing filtered texture lease"))?;
        let (mips, footprint, _) = resources.into_parts();
        let viewport = GpuFilteredViewport3d {
            viewport: GpuTexturedViewport3d {
                viewport: encoded.viewport,
                _texture_lease: lease,
            },
            _mips: mips,
            _pipeline: pipeline,
            peak_bound_bytes,
            metadata_bytes,
            model_work,
        };
        let gate_exact = GateHeadroom3d {
            resource_bytes: gate.resource_bytes,
            metadata_bytes: gate.metadata_bytes,
            work: gate.work,
        };
        PendingFootprintFrame3d::new(device, footprint, viewport, encoded.commands, gate_exact)
            .map_err(|e| error(format!("filtered status gate: {e:?}")))
    }

    /// Internal textured path. Canonical descriptors do not yet carry UV channels.
    /// `remaining_work` is the frame-wide allowance after UV and bound-texture preparation.
    #[allow(dead_code)]
    pub(crate) fn encode_textured(
        &self,
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        sources: super::gpu_texture_resources::GpuTextureSources3d<'_>,
        headroom: GpuHeadroom3d,
        remaining_work: u64,
    ) -> Result3d<GpuTexturedEncodedViewport3d> {
        self.encode_textured_hdr(
            device,
            None,
            adapter,
            sources,
            headroom,
            remaining_work,
            false,
        )
    }

    #[allow(dead_code, clippy::too_many_arguments)]
    pub(crate) fn encode_textured_hdr(
        &self,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        adapter: &wgpu::Adapter,
        sources: super::gpu_texture_resources::GpuTextureSources3d<'_>,
        headroom: GpuHeadroom3d,
        remaining_work: u64,
        hdr_unclamped: bool,
    ) -> Result3d<GpuTexturedEncodedViewport3d> {
        #[cfg(feature = "gpu-canonical-raster")]
        {
            let _ = (
                device,
                queue,
                adapter,
                sources,
                headroom,
                remaining_work,
                hdr_unclamped,
            );
            Err(error(
                "canonical GPU descriptors do not support texture UVs",
            ))
        }
        #[cfg(not(feature = "gpu-canonical-raster"))]
        {
            let request = TextureEncodeRequest3d {
                adapter,
                sources,
                remaining_work,
            };
            Self::with_prepared(sources.prepared.scene(), |input| {
                let (encoded, lease) = self.encode_mode_impl(
                    device,
                    queue,
                    input,
                    headroom,
                    None,
                    Some(request),
                    None,
                    None,
                    if hdr_unclamped {
                        ColorPrecision3d::HdrHalf
                    } else {
                        ColorPrecision3d::SdrClamped
                    },
                )?;
                let lease = lease.ok_or_else(|| error("missing textured resource lease"))?;
                Ok(GpuTexturedEncodedViewport3d {
                    commands: encoded.commands,
                    viewport: GpuTexturedViewport3d {
                        viewport: encoded.viewport,
                        _texture_lease: lease,
                    },
                })
            })
        }
    }

    fn encode_mode(
        &self,
        device: &wgpu::Device,
        input: &GpuInput3d<'_>,
        headroom: GpuHeadroom3d,
        requested_bands: Option<(bool, bool)>,
    ) -> Result3d<GpuEncodedViewport3d> {
        let (encoded, lease) = self.encode_mode_impl(
            device,
            None,
            input,
            headroom,
            requested_bands,
            None,
            None,
            None,
            ColorPrecision3d::SdrClamped,
        )?;
        debug_assert!(lease.is_none());
        Ok(encoded)
    }

    // Shares legacy and filtered encoding while keeping all resources explicitly borrowed.
    #[allow(clippy::too_many_arguments)]
    fn encode_mode_impl(
        &self,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        input: &GpuInput3d<'_>,
        headroom: GpuHeadroom3d,
        requested_bands: Option<(bool, bool)>,
        textured_request: Option<TextureEncodeRequest3d<'_>>,
        filtered_pipeline: Option<&GpuFilteredPipeline3d>,
        prefix_encoder: Option<wgpu::CommandEncoder>,
        precision: ColorPrecision3d,
    ) -> Result3d<(GpuEncodedViewport3d, Option<GpuTextureLease3d>)> {
        let scene_linear = precision == ColorPrecision3d::SceneLinearF32;
        let hdr_half = precision == ColorPrecision3d::HdrHalf;
        // Admit the larger attachment before packing or creating any GPU resources.
        let mut layout = layout_mode_precision(
            input,
            &self.limits,
            headroom,
            textured_request.is_some(),
            scene_linear,
        )?;
        #[cfg(feature = "gpu-canonical-bands")]
        let eligible = band_extra(input)
            .and_then(|extra| layout.model_work.checked_add(extra))
            .is_some_and(|work| work <= MAX_MODEL_WORK);
        #[cfg(not(feature = "gpu-canonical-bands"))]
        let eligible = false;
        // Direct callers get the same local budget gate. Prepared frame callers
        // supply the frame-wide decision, so no plan can spend shared slack twice.
        if requested_bands.is_some_and(|(bands, _)| bands) && !eligible {
            return Err(error("canonical band decision exceeds local work budget"));
        }
        let bands = requested_bands.map_or(eligible, |(bands, _)| bands) && eligible;
        #[cfg(feature = "gpu-canonical-bands")]
        let cull_eligible = empty_carrier_extra(input)
            .and_then(|extra| layout.model_work.checked_add(extra))
            .is_some_and(|work| work <= MAX_MODEL_WORK);
        #[cfg(not(feature = "gpu-canonical-bands"))]
        let cull_eligible = false;
        if requested_bands.is_some_and(|(_, cull)| cull) && !cull_eligible {
            return Err(error(
                "canonical empty-carrier decision exceeds local work budget",
            ));
        }
        let empty_cull = !bands && cull_eligible && requested_bands.is_none_or(|(_, cull)| cull);
        // Reject combined nominal budgets and bad texture identities before allocating packed geometry.
        let texture_admission = match textured_request {
            Some(request) => {
                Some(self.preflight_texture_request(device, input, &layout, headroom, request)?)
            }
            None => None,
        };
        #[allow(unused_mut)] // Canonical mode rejects textures and leaves the material lanes alone.
        let mut packed = pack(input, &mut layout, headroom, bands, empty_cull)?;
        if precision == ColorPrecision3d::HdrHalf
            && input.atmosphere.is_none_or(|a| a.ssao_strength <= 0.0)
        {
            for index in 0..input.camera_passes.len() {
                let flag_offset = index * layout.resolve_stride as usize + 32;
                f32s(&mut packed[3], flag_offset, &[0.30]);
            }
        }
        #[cfg(not(feature = "gpu-canonical-raster"))]
        if let Some(request) = textured_request {
            // Two spare material lanes carry role presence per camera draw.
            for (pass_index, _) in input.camera_passes.iter().enumerate() {
                let mapping = request
                    .sources
                    .prepared
                    .draw_bindings(pass_index)
                    .ok_or_else(|| error("native GPU texture mapping missing"))?;
                let pass = layout.offsets[usize::from(input.shadow.is_some()) + pass_index];
                for (draw_index, binding) in mapping.iter().enumerate() {
                    if let Some(binding) = binding {
                        let (base, data, emission, normal) =
                            request.sources.prepared.texture_roles(*binding);
                        let offset =
                            (pass.material + draw_index as u64) * layout.material_stride + 72;
                        if normal.is_some() {
                            // PBR shaders reserve the diffuse coefficient for normal strength.
                            let scale = input.camera_passes[pass_index].draws[draw_index]
                                .material
                                .normal_scale;
                            f32s(&mut packed[1], (offset - 40) as usize, &[scale]);
                        }
                        f32s(
                            &mut packed[1],
                            offset as usize,
                            &[
                                f32::from(u8::from(base.is_some())),
                                f32::from(
                                    u8::from(data.is_some())
                                        + 2 * u8::from(emission.is_some())
                                        + 4 * u8::from(normal.is_some()),
                                ),
                            ],
                        );
                    }
                }
            }
        }
        // Only textured uploads need an early encoder; legacy creation remains in its original scope.
        let (early_encoder, texture_lease) = match textured_request {
            Some(request) => {
                let mut encoder = prefix_encoder.unwrap_or_else(|| {
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("rve-native3d-viewport"),
                    })
                });
                let lease = self.prepare_texture_lease(
                    device,
                    &mut encoder,
                    &layout,
                    headroom,
                    request,
                    texture_admission.ok_or_else(|| error("missing texture admission"))?,
                    hdr_half,
                )?;
                (Some(encoder), Some(lease))
            }
            None => {
                if prefix_encoder.is_some() || filtered_pipeline.is_some() {
                    return Err(error("filtered pipeline requires textured request"));
                }
                (None, None)
            }
        };
        let has_blend = input.camera_passes.iter().any(|pass| {
            pass.draws
                .iter()
                .any(|draw| draw.material.alpha == GpuAlpha3d::Blend)
        });
        let blend_pipelines = if has_blend && !scene_linear && !hdr_half {
            let mut cached = self
                .blend_pipelines
                .lock()
                .map_err(|_| error("native GPU blend pipeline lock poisoned"))?;
            if cached.is_none() {
                // Only successful creations are cached, so a transient OOM can be retried.
                let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
                #[cfg(not(feature = "gpu-canonical-raster"))]
                let pipelines = std::array::from_fn(|index| {
                    pipeline(
                        device,
                        &self.color_pipeline_layout,
                        &self.color_shader,
                        index,
                        false,
                        true,
                    )
                });
                #[cfg(feature = "gpu-canonical-raster")]
                let pipelines = {
                    let first = pipeline(
                        device,
                        &self.color_pipeline_layout,
                        &self.color_shader,
                        0,
                        false,
                        true,
                    );
                    std::array::from_fn(|_| first.clone())
                };
                let validation_error = pollster::block_on(validation.pop());
                let oom_error = pollster::block_on(oom.pop());
                let problem = validation_error.or(oom_error);
                if let Some(problem) = problem {
                    return Err(error(problem.to_string()));
                }
                *cached = Some(pipelines);
            }
            // Refcounted pipeline handles remain live while draw submission borrows them.
            cached.clone()
        } else {
            None
        };
        // HDR pipelines are lazily compiled and cached so HDR/scene-linear renders avoid per-frame shader builds.
        let (linear_pipelines, linear_blend_pipelines) = if scene_linear {
            let (opaque, blend) = self.get_or_create_linear_pipelines(device, has_blend, true)?;
            (Some(opaque), blend)
        } else if hdr_half {
            let (opaque, blend) = self.get_or_create_linear_pipelines(device, has_blend, false)?;
            (Some(opaque), blend)
        } else {
            (None, None)
        };
        let uploads = self.get_or_create_upload_buffers(
            device,
            queue,
            &mut packed,
            input,
            layout.vertex_bytes,
        )?;
        let vertices = &uploads.vertices;
        let materials = &uploads.materials;
        let globals = &uploads.globals;
        let resolves = &uploads.resolves;
        let environment = self.cached_environment_buffer(device, input.environment.as_ref())?;
        let targets = self.get_or_create_viewport_targets(
            device,
            input.size,
            layout.shadow_resolution,
            scene_linear,
        )?;
        // Cold allocations above always run under OOM/Validation scopes; steady-state
        // release frames skip synchronous per-frame scope pops during command encoding.
        let encode_scopes = cfg!(debug_assertions).then(|| {
            (
                device.push_error_scope(wgpu::ErrorFilter::OutOfMemory),
                device.push_error_scope(wgpu::ErrorFilter::Validation),
            )
        });
        let color_view = &targets.color_view;
        let depth_view = &targets.depth_view;
        let shadow_view = &targets.shadow_view;
        let output = &targets.output;
        let globals_binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-native3d-global-binding"),
            layout: &self.globals_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: globals,
                        offset: 0,
                        size: NonZeroU64::new(packed[2].len() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: environment.as_entire_binding(),
                },
            ],
        });
        let material_binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-native3d-material-binding"),
            layout: &self.material_layout,
            entries: &material_binding_entries(materials, vertices),
        });
        let use_depth_resolve = precision == ColorPrecision3d::HdrHalf
            || input.post_process_dof.is_some()
            || input.outline_strength > 0.0
            || input.atmosphere.is_some();
        let resolve_binding = if use_depth_resolve {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rve-native3d-hdr-ao-resolve-binding"),
                layout: &self.hdr_resolve_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(color_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: output.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: resolves,
                            offset: 0,
                            size: NonZeroU64::new(RESOLVE_PARAMS_BYTES),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(depth_view),
                    },
                ],
            })
        } else {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rve-native3d-resolve-binding"),
                layout: &self.resolve_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(color_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: output.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: resolves,
                            offset: 0,
                            size: NonZeroU64::new(16),
                        }),
                    },
                ],
            })
        };
        let mut encoder = early_encoder.unwrap_or_else(|| {
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rve-native3d-viewport"),
            })
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rve-native3d-actual-shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(depth_attachment(shadow_view)),
                ..Default::default()
            });
            if let Some(shadow) = input.shadow {
                encode_draws(
                    &mut pass,
                    shadow.pass,
                    layout.offsets[0],
                    layout.material_stride,
                    vertices,
                    &material_binding,
                    DrawStage {
                        pipelines: &self.shadow_pipelines,
                        blending: false,
                        bands,
                    },
                );
            }
            // With no shadow, a one-texel clear map remains a valid sampled binding.
        }
        let camera_start = usize::from(input.shadow.is_some());
        for (index, camera) in input.camera_passes.iter().enumerate() {
            {
                let clear = input.clear_linear_rgba.map(f64::from);
                let attachment = [Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear[0],
                            g: clear[1],
                            b: clear[2],
                            a: clear[3],
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })];
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rve-native3d-actual-camera"),
                    color_attachments: &attachment,
                    depth_stencil_attachment: Some(depth_attachment(depth_view)),
                    ..Default::default()
                });
                pass.set_bind_group(0, &globals_binding, &[]);
                if let (Some(request), Some(lease)) = (textured_request, texture_lease.as_ref()) {
                    encode_textured_draws(
                        &mut pass,
                        *camera,
                        layout.offsets[camera_start + index],
                        layout.material_stride,
                        vertices,
                        &material_binding,
                        TextureDrawStage3d {
                            ordinary: linear_pipelines.as_ref().unwrap_or(&self.color_pipelines),
                            lease,
                            filtered: filtered_pipeline,
                            pass_index: index,
                            bindings: request
                                .sources
                                .prepared
                                .draw_bindings(index)
                                .expect("validated draw bindings"),
                        },
                    );
                } else {
                    encode_draws(
                        &mut pass,
                        *camera,
                        layout.offsets[camera_start + index],
                        layout.material_stride,
                        vertices,
                        &material_binding,
                        DrawStage {
                            pipelines: linear_pipelines.as_ref().unwrap_or(&self.color_pipelines),
                            blending: false,
                            bands,
                        },
                    );
                }
                if let Some(pipelines) =
                    linear_blend_pipelines.as_ref().or(blend_pipelines.as_ref())
                {
                    encode_draws(
                        &mut pass,
                        *camera,
                        layout.offsets[camera_start + index],
                        layout.material_stride,
                        vertices,
                        &material_binding,
                        DrawStage {
                            pipelines,
                            blending: true,
                            bands,
                        },
                    );
                }
            }
            {
                // Immutable, disjoint parameter ranges prevent every pass seeing a final queued write.
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("rve-native3d-half-resolve"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(if use_depth_resolve {
                    &self.hdr_resolve_pipeline
                } else {
                    &self.resolve_pipeline
                });
                pass.set_bind_group(
                    0,
                    &resolve_binding,
                    &[(index as u64 * layout.resolve_stride) as u32],
                );
                pass.dispatch_workgroups(input.size[0].div_ceil(8), input.size[1].div_ceil(8), 1);
            }
        }
        let commands = encoder.finish();
        if let Some((oom, validation)) = encode_scopes {
            let validation_error = pollster::block_on(validation.pop());
            let oom_error = pollster::block_on(oom.pop());
            if let Some(cause) = validation_error.or(oom_error) {
                return Err(error(cause.to_string()));
            }
        }
        Ok((
            GpuEncodedViewport3d {
                commands,
                viewport: GpuViewport3d {
                    size: input.size,
                    targets,
                    receipt: layout.receipt,
                    _uploads: uploads,
                    _environment: environment,
                    _bindings: [globals_binding, material_binding, resolve_binding],
                },
            },
            texture_lease,
        ))
    }

    fn get_or_create_linear_pipelines(
        &self,
        device: &wgpu::Device,
        need_blend: bool,
        scene_linear_f32: bool,
    ) -> Result3d<([wgpu::RenderPipeline; 4], Option<[wgpu::RenderPipeline; 4]>)> {
        let cache = if scene_linear_f32 {
            &self.linear_pipelines
        } else {
            &self.hdr_half_pipelines
        };
        let mut guard = cache
            .lock()
            .map_err(|_| error("native GPU linear pipeline lock poisoned"))?;
        if guard.is_none() {
            let source = shading_source();
            let bounded = "clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0))";
            if source.matches(bounded).count() != 1 {
                return Err(error("native GPU linear shader boundary changed"));
            }
            let single_ibl = "return radiance * (f0 * coefficients.x + vec3<f32>(coefficients.y));";
            if source.matches(single_ibl).count() != 1 {
                return Err(error("native GPU linear IBL boundary changed"));
            }
            let replacement = if scene_linear_f32 {
                "rgb"
            } else {
                "clamp(rgb, vec3<f32>(0.0), vec3<f32>(64.0))"
            };
            let mut upgraded = source
                .replace(bounded, replacement)
                .replace(
                    single_ibl,
                    "let ess = max(coefficients.x + coefficients.y, 1.0e-4); let energy_comp = vec3<f32>(1.0) + f0 * (1.0 / ess - 1.0); return radiance * (f0 * coefficients.x + vec3<f32>(coefficients.y)) * energy_comp;",
                );
            if !scene_linear_f32 {
                upgraded = upgrade_wgsl_soft_shadows(&upgraded)?;
            }
            let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(if scene_linear_f32 {
                    "rve-native3d-scene-linear-shading"
                } else {
                    "rve-native3d-hdr-half-shading"
                }),
                source: wgpu::ShaderSource::Wgsl(upgraded.into()),
            });
            let opaque = std::array::from_fn(|index| {
                pipeline_entries_precision(
                    device,
                    &self.color_pipeline_layout,
                    &shader,
                    index,
                    false,
                    false,
                    ("vertex_mesh", "fragment_mesh"),
                    scene_linear_f32,
                )
            });
            let v = pollster::block_on(validation.pop());
            let o = pollster::block_on(oom.pop());
            if let Some(cause) = v.or(o) {
                return Err(error(cause.to_string()));
            }
            *guard = Some(CachedLinearPipelines {
                shader,
                opaque,
                blend: None,
            });
        }
        let cached = guard.as_mut().expect("linear pipelines initialized");
        if need_blend && cached.blend.is_none() {
            let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let blend = std::array::from_fn(|index| {
                pipeline_entries_precision(
                    device,
                    &self.color_pipeline_layout,
                    &cached.shader,
                    index,
                    false,
                    true,
                    ("vertex_mesh", "fragment_mesh"),
                    scene_linear_f32,
                )
            });
            let v = pollster::block_on(validation.pop());
            let o = pollster::block_on(oom.pop());
            if let Some(cause) = v.or(o) {
                return Err(error(cause.to_string()));
            }
            cached.blend = Some(blend);
        }
        Ok((
            cached.opaque.clone(),
            if need_blend {
                cached.blend.clone()
            } else {
                None
            },
        ))
    }

    pub(crate) fn environment_counters(&self) -> (u64, u64) {
        (
            self.environment_hits.load(Ordering::Relaxed),
            self.environment_uploads.load(Ordering::Relaxed),
        )
    }

    fn cached_environment_buffer(
        &self,
        device: &wgpu::Device,
        probe: Option<&super::environment::EnvironmentProbe3d>,
    ) -> Result3d<wgpu::Buffer> {
        let Some(probe) = probe else {
            return Ok(self.empty_environment.clone());
        };
        let weak = Arc::downgrade(&probe.specular);
        {
            let guard = self
                .cached_environment
                .lock()
                .map_err(|_| error("native GPU environment cache lock poisoned"))?;
            if let Some((cached_weak, buffer)) = guard.as_ref()
                && cached_weak.strong_count() > 0
                && Weak::ptr_eq(cached_weak, &weak)
            {
                self.environment_hits.fetch_add(1, Ordering::Relaxed);
                return Ok(buffer.clone());
            }
        }
        let created = with_gpu_error_scopes(device, || environment_buffer(device, Some(probe)))?;
        self.environment_uploads.fetch_add(1, Ordering::Relaxed);
        let mut guard = self
            .cached_environment
            .lock()
            .map_err(|_| error("native GPU environment cache lock poisoned"))?;
        *guard = Some((weak, created.clone()));
        Ok(created)
    }

    fn get_or_create_viewport_targets(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        shadow_resolution: u32,
        scene_linear_f32: bool,
    ) -> Result3d<Arc<ViewportTargets3d>> {
        {
            let guard = self
                .cached_targets
                .lock()
                .map_err(|_| error("native GPU viewport target cache lock poisoned"))?;
            if let Some(cached) = guard.as_ref()
                && Arc::strong_count(cached) == 1
                && cached.size == size
                && cached.shadow_resolution == shadow_resolution
                && cached.scene_linear_f32 == scene_linear_f32
            {
                return Ok(Arc::clone(cached));
            }
        }
        let created = with_gpu_error_scopes(device, || {
            let color = texture(
                device,
                size,
                if scene_linear_f32 {
                    wgpu::TextureFormat::Rgba32Float
                } else {
                    wgpu::TextureFormat::Rgba16Float
                },
                "rve-native3d-linear-color",
            );
            let depth = texture(
                device,
                size,
                wgpu::TextureFormat::Depth32Float,
                "rve-native3d-camera-depth",
            );
            let shadow = texture(
                device,
                [shadow_resolution; 2],
                wgpu::TextureFormat::Depth32Float,
                "rve-native3d-caster-map",
            );
            let color_view = color.create_view(&Default::default());
            let depth_view = depth.create_view(&Default::default());
            let shadow_view = shadow.create_view(&Default::default());
            let output_bytes = u64::from(size[0]) * u64::from(size[1]) * 16;
            let output = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rve-native3d-linear-viewport"),
                size: output_bytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            Ok(Arc::new(ViewportTargets3d {
                size,
                shadow_resolution,
                scene_linear_f32,
                _color: color,
                color_view,
                _depth: depth,
                depth_view,
                _shadow: shadow,
                shadow_view,
                output,
            }))
        })?;
        let mut guard = self
            .cached_targets
            .lock()
            .map_err(|_| error("native GPU viewport target cache lock poisoned"))?;
        *guard = Some(Arc::clone(&created));
        Ok(created)
    }

    fn get_or_create_upload_buffers(
        &self,
        device: &wgpu::Device,
        queue: Option<&wgpu::Queue>,
        packed: &mut [Vec<u8>; 4],
        input: &GpuInput3d<'_>,
        vertex_bytes: u64,
    ) -> Result3d<Arc<UploadBuffers3d>> {
        let vertex_usage = if cfg!(feature = "gpu-canonical-raster") {
            wgpu::BufferUsages::STORAGE
        } else {
            wgpu::BufferUsages::VERTEX
        };
        let mut req = packed.each_ref().map(|buf| buf.len() as u64);
        let stream = req[0] != vertex_bytes;
        req[0] = vertex_bytes;
        let write_vertices = |scratch: &mut [u8], emit: &mut dyn FnMut(u64, &[u8])| {
            #[cfg(not(feature = "gpu-canonical-raster"))]
            if stream {
                return emit_vertices(input, scratch, emit);
            }
            #[cfg(feature = "gpu-canonical-raster")]
            let _ = (input, stream);
            emit(0, scratch);
        };
        if let Some(queue) = queue
            && req.iter().all(|&len| len.is_multiple_of(4))
        {
            let guard = self
                .cached_uploads
                .lock()
                .map_err(|_| error("native GPU upload buffer cache lock poisoned"))?;
            if let Some(cached) = guard.as_ref()
                && Arc::strong_count(cached) == 1
                && cached.vertices_cap >= req[0]
                && cached.materials_cap >= req[1]
                && cached.globals_cap >= req[2]
                && cached.resolves_cap >= req[3]
            {
                write_vertices(&mut packed[0], &mut |offset, data| {
                    queue.write_buffer(&cached.vertices, offset, data)
                });
                queue.write_buffer(&cached.materials, 0, &packed[1]);
                queue.write_buffer(&cached.globals, 0, &packed[2]);
                queue.write_buffer(&cached.resolves, 0, &packed[3]);
                return Ok(Arc::clone(cached));
            }
        }
        let copy_dst = if queue.is_some() {
            wgpu::BufferUsages::COPY_DST
        } else {
            wgpu::BufferUsages::empty()
        };
        let pad_cap = |len: u64, grow: bool| -> u64 {
            if grow && queue.is_some() {
                let extra = (len / 4).min(262_144);
                len.saturating_add(extra)
                    .next_multiple_of(4)
                    .min(self.limits.max_buffer_size)
                    .max(len)
            } else {
                len
            }
        };
        let v_cap = pad_cap(req[0], true);
        let m_cap = pad_cap(req[1], true);
        let g_cap = req[2];
        let r_cap = req[3];
        let created = with_gpu_error_scopes(device, || {
            let vertices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rve-native3d-vertices"),
                size: v_cap,
                usage: vertex_usage | copy_dst,
                mapped_at_creation: true,
            });
            {
                let mut status = Ok(());
                write_vertices(&mut packed[0], &mut |offset, data| {
                    if status.is_ok() {
                        status = vertices
                            .slice(offset..offset + data.len() as u64)
                            .get_mapped_range_mut()
                            .map(|mut view| view.copy_from_slice(data))
                            .map_err(|e| error(e.to_string()));
                    }
                });
                status?;
            }
            vertices.unmap();
            let materials = mapped_buffer_with_capacity(
                device,
                &packed[1],
                m_cap,
                wgpu::BufferUsages::UNIFORM | copy_dst,
                "rve-native3d-materials",
            )?;
            let globals = mapped_buffer_with_capacity(
                device,
                &packed[2],
                g_cap,
                wgpu::BufferUsages::UNIFORM | copy_dst,
                "rve-native3d-global-state",
            )?;
            let resolves = mapped_buffer_with_capacity(
                device,
                &packed[3],
                r_cap,
                wgpu::BufferUsages::UNIFORM | copy_dst,
                "rve-native3d-spatial-state",
            )?;
            Ok(Arc::new(UploadBuffers3d {
                vertices,
                vertices_cap: v_cap,
                materials,
                materials_cap: m_cap,
                globals,
                globals_cap: g_cap,
                resolves,
                resolves_cap: r_cap,
            }))
        })?;
        if queue.is_some() {
            let mut guard = self
                .cached_uploads
                .lock()
                .map_err(|_| error("native GPU upload buffer cache lock poisoned"))?;
            *guard = Some(Arc::clone(&created));
        }
        Ok(created)
    }
}

fn with_gpu_error_scopes<T>(device: &wgpu::Device, f: impl FnOnce() -> Result3d<T>) -> Result3d<T> {
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = f();
    let validation_error = pollster::block_on(validation.pop());
    let oom_error = pollster::block_on(oom.pop());
    if let Some(cause) = validation_error.or(oom_error) {
        return Err(error(cause.to_string()));
    }
    result
}

fn environment_buffer(
    device: &wgpu::Device,
    probe: Option<&super::environment::EnvironmentProbe3d>,
) -> Result3d<wgpu::Buffer> {
    let size = if probe.is_some() {
        ENVIRONMENT_RADIANCE_BYTES + ENVIRONMENT_LUT_BYTES
    } else {
        16
    };
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rve-native3d-environment-radiance"),
        size,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: true,
    });
    {
        let mut mapped = output
            .slice(..)
            .get_mapped_range_mut()
            .map_err(|cause| error(cause.to_string()))?;
        if let Some(probe) = probe {
            // WebGPU storage scalars are little-endian; mapped views permit writes only.
            #[cfg(target_endian = "little")]
            mapped
                .slice(..ENVIRONMENT_RADIANCE_BYTES as usize)
                .copy_from_slice(bytemuck::cast_slice(probe.specular.texels()));
            #[cfg(target_endian = "big")]
            for (i, texel) in probe.specular.texels().iter().enumerate() {
                let mut bytes = [0; 16];
                for (out, value) in bytes.chunks_exact_mut(4).zip(texel) {
                    out.copy_from_slice(&value.to_le_bytes());
                }
                mapped.slice(i * 16..i * 16 + 16).copy_from_slice(&bytes);
            }
            let lut = super::shading::environment_brdf_lut();
            let offset = ENVIRONMENT_RADIANCE_BYTES as usize;
            mapped
                .slice(offset..offset + lut.len())
                .copy_from_slice(lut);
        } else {
            mapped.copy_from_slice(&[0; 16]);
        }
    }
    output.unmap();
    Ok(output)
}

fn mapped_buffer_with_capacity(
    device: &wgpu::Device,
    data: &[u8],
    capacity: u64,
    usage: wgpu::BufferUsages,
    label: &str,
) -> Result3d<wgpu::Buffer> {
    let size = capacity.max(data.len() as u64);
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: true,
    });
    // The device may reject a mapped range after loss or allocation failure; report it without panic.
    output
        .slice(..data.len() as u64)
        .get_mapped_range_mut()
        .map_err(|cause| error(cause.to_string()))?
        .copy_from_slice(data);
    output.unmap();
    Ok(output)
}
fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}
fn depth_attachment(view: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(1.0),
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    }
}
// Pipeline choice and draw classification are one pass-specific contract.
struct DrawStage<'a> {
    pipelines: &'a [wgpu::RenderPipeline; 4],
    blending: bool,
    bands: bool,
}

#[allow(dead_code)]
struct TextureDrawStage3d<'a> {
    ordinary: &'a [wgpu::RenderPipeline; 4],
    lease: &'a GpuTextureLease3d,
    bindings: &'a [Option<usize>],
    filtered: Option<&'a GpuFilteredPipeline3d>,
    pass_index: usize,
}

fn encode_textured_draws(
    pass: &mut wgpu::RenderPass<'_>,
    input: GpuPass3d<'_>,
    offsets: PassOffsets,
    stride: u64,
    vertices: &wgpu::Buffer,
    materials: &wgpu::BindGroup,
    stage: TextureDrawStage3d<'_>,
) {
    #[cfg(not(feature = "gpu-canonical-raster"))]
    {
        if input.draws.is_empty() {
            return;
        }
        let start = offsets.vertex * VERTEX_BYTES;
        let end = start + input.vertices.len() as u64 * VERTEX_BYTES;
        if start == end {
            return;
        }
        pass.set_vertex_buffer(0, vertices.slice(start..end));
        if let Some(tangents) = &stage.lease._tangents[stage.pass_index] {
            pass.set_vertex_buffer(1, tangents.slice(..));
        }
        for (index, draw) in input.draws.iter().enumerate() {
            if draw.material.alpha == GpuAlpha3d::Blend {
                continue;
            }
            let pipeline = usize::from(draw.winding_reversed) * 2 + usize::from(draw.cull_back);
            if let Some(binding) = stage.bindings[index] {
                if let Some(filtered) = stage.filtered {
                    pass.set_pipeline(&filtered.pipelines[pipeline]);
                    pass.set_bind_group(2, &filtered.textures[binding], &[]);
                    pass.set_bind_group(
                        3,
                        filtered.passes[stage.pass_index]
                            .as_ref()
                            .expect("validated filtered pass"),
                        &[],
                    );
                } else {
                    pass.set_pipeline(&stage.lease._pipelines[pipeline]);
                    pass.set_bind_group(2, &stage.lease._bindings[binding], &[]);
                }
            } else {
                pass.set_pipeline(&stage.ordinary[pipeline]);
            }
            pass.set_bind_group(
                1,
                materials,
                &[((offsets.material + index as u64) * stride) as u32],
            );
            pass.draw(
                draw.first_vertex..draw.first_vertex + draw.vertex_count,
                0..1,
            );
        }
    }
    #[cfg(feature = "gpu-canonical-raster")]
    {
        // Canonical textured preparation is rejected before any encoder work.
        let _ = (pass, input, offsets, stride, vertices, materials, stage);
    }
}
fn encode_draws(
    pass: &mut wgpu::RenderPass<'_>,
    input: GpuPass3d<'_>,
    offsets: PassOffsets,
    stride: u64,
    vertices: &wgpu::Buffer,
    materials: &wgpu::BindGroup,
    stage: DrawStage<'_>,
) {
    let _ = stage.bands;
    if input.draws.is_empty() {
        return;
    }
    // The vertex range belongs to this pass; source-local draw ranges remain stable declaration order.
    let start = offsets.vertex * VERTEX_BYTES;
    let end = start + input.vertices.len() as u64 * VERTEX_BYTES;
    if end == start {
        return;
    }
    #[cfg(not(feature = "gpu-canonical-raster"))]
    pass.set_vertex_buffer(0, vertices.slice(start..end));
    #[cfg(feature = "gpu-canonical-raster")]
    let _ = vertices;
    for (index, draw) in input.draws.iter().enumerate() {
        if (draw.material.alpha == GpuAlpha3d::Blend) != stage.blending {
            continue;
        }
        let pipeline = usize::from(draw.winding_reversed) * 2 + usize::from(draw.cull_back);
        pass.set_pipeline(&stage.pipelines[pipeline]);
        pass.set_bind_group(
            1,
            materials,
            &[((offsets.material + index as u64) * stride) as u32],
        );
        #[cfg(not(feature = "gpu-canonical-raster"))]
        pass.draw(
            draw.first_vertex..draw.first_vertex + draw.vertex_count,
            0..1,
        );
        #[cfg(feature = "gpu-canonical-raster")]
        {
            // Instance order retains the source primitive order, including exact depth ties.
            let first = offsets.vertex as u32 / 3 + draw.first_vertex / 3;
            pass.draw(
                0..if stage.bands { 24 } else { 6 },
                first..first + draw.vertex_count / 3,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn material() -> GpuMaterial3d {
        GpuMaterial3d {
            pbr: None,
            emissive_rgb: [0.0; 3],
            normal_scale: 1.0,
            style: super::super::shading::DEFAULT_STYLE_3D,
            optics: super::super::shading::DEFAULT_OPTICS_3D,
            linear_base_rgba: [1.0; 4],
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 16.0,
            alpha: GpuAlpha3d::Opaque,
        }
    }
    fn vertex() -> GpuVertex3d {
        GpuVertex3d {
            clip: [0.0, 0.0, 0.5, 1.0],
            view_position: [0.0, 0.0, -1.0, 0.0],
            view_normal: [0.0, 0.0, 1.0, 0.0],
            linear_vertex_rgba: [1.0; 4],
            shadow_clip: [0.0, 0.0, 0.5, 1.0],
        }
    }
    fn draw() -> GpuDraw3d {
        GpuDraw3d {
            // This fixture contains one authored object. Zero is reserved for background.
            object_id: 1,
            first_vertex: 0,
            vertex_count: 3,
            material: material(),
            receives_shadow: true,
            winding_reversed: false,
            cull_back: true,
        }
    }
    fn input<'a>(passes: &'a [GpuPass3d<'a>]) -> GpuInput3d<'a> {
        GpuInput3d {
            lens_offsets: [[0.0; 2]; 4],
            post_process_dof: None,
            outline_strength: 0.0,
            atmosphere: None,
            environment: None,
            size: [4, 4],
            clear_linear_rgba: [0.0; 4],
            ambient_rgb: [0.2; 3],
            lights: &[],
            camera_passes: passes,
            shadow: None,
        }
    }
    #[cfg(not(feature = "gpu-canonical-raster"))]
    #[test]
    fn hardware_chunks_preserve_vertices_across_partial_triangles() {
        let mut vertices = vec![vertex(); 4098];
        for (i, v) in vertices.iter_mut().enumerate() {
            v.view_position[0] = i as f32;
        }
        let draws = [GpuDraw3d {
            vertex_count: 4098,
            ..draw()
        }];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let request = input(&passes);
        let bytes = 4098 * VERTEX_BYTES;
        let mut scratch = vec![0; vertex_scratch(bytes) as usize];
        let mut chunks = vec![];
        emit_vertices(&request, &mut scratch, |offset, data| {
            assert_eq!(offset as usize, chunks.len());
            chunks.extend_from_slice(data);
        });
        assert_eq!(chunks.len(), bytes as usize);
        assert_eq!(scratch.len(), 4096 * 80);
        for (i, record) in chunks.chunks_exact(80).enumerate() {
            assert_eq!(&record[16..20], &(i as f32).to_le_bytes());
        }
    }
    fn room() -> GpuHeadroom3d {
        GpuHeadroom3d {
            owned_bytes: MAX_OWNED_BYTES,
            metadata_bytes: MAX_METADATA_BYTES,
        }
    }

    #[test]
    fn positional_emitter_and_lens_offsets_are_packed_per_pass() {
        let vertices = [vertex(); 3];
        let draws = [draw()];
        let pass = GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        };
        let passes = [pass; 4];
        let lights = [GpuLight3d {
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 2.0,
            emitter: Some(super::super::shading::SurfaceEmitter3d {
                view_position: [1.0, 2.0, 3.0],
                range: Some(4.0),
                cone_cosines: Some([0.9, 0.7]),
            }),
        }];
        let mut request = input(&passes);
        request.lights = &lights;
        request.lens_offsets = [[0.25, 0.5], [-0.25, 0.5], [0.25, -0.5], [-0.25, -0.5]];
        let mut plan = layout(&request, &wgpu::Limits::default(), room()).unwrap();
        let packed = pack(&request, &mut plan, room(), false, false).unwrap();
        let read = |bytes: &[u8], offset: usize| {
            f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
        };
        assert_eq!(read(&packed[2], 368), 1.0);
        assert_eq!(read(&packed[2], 380), 2.0);
        assert_eq!(read(&packed[2], 384), 4.0);
        assert_eq!(read(&packed[2], 388), 0.9);
        assert_eq!(read(&packed[2], 392), 0.7);
        assert_eq!(read(&packed[2], 396), 1.0);
        for (index, offset) in request.lens_offsets.iter().enumerate() {
            let base = index * plan.material_stride as usize + 64;
            assert_eq!(
                [read(&packed[1], base), read(&packed[1], base + 4)],
                *offset
            );
        }
    }

    #[test]
    fn subnormal_light_range_preserves_presence_in_gpu_metadata() {
        let vertices = [vertex(); 3];
        let draws = [draw()];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let lights = [GpuLight3d {
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            emitter: Some(super::super::shading::SurfaceEmitter3d {
                view_position: [0.0, 0.0, -1.0],
                range: Some(f32::from_bits(1)),
                cone_cosines: None,
            }),
        }];
        let mut request = input(&passes);
        request.lights = &lights;
        let mut plan = layout(&request, &wgpu::Limits::default(), room()).unwrap();
        let packed = pack(&request, &mut plan, room(), false, false).unwrap();
        assert_eq!(
            u32::from_le_bytes(packed[2][384..388].try_into().unwrap()),
            1
        );
        assert_eq!(
            f32::from_le_bytes(packed[2][396..400].try_into().unwrap()),
            1.0
        );
    }

    #[cfg(all(feature = "gpu-canonical-bands", target_os = "macos"))]
    #[test]
    fn metal_bands_preserve_degenerate_and_blended_triangle_order() {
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
            label: Some("canonical-bands-degenerate-test"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .unwrap();
        let mut a = vertex();
        a.clip = [-1.0, -1.0, 0.5, 1.0];
        let mut b = vertex();
        b.clip = [1.0, -1.0, 0.5, 1.0];
        let mut c = vertex();
        c.clip = [-1.0, 1.0, 0.5, 1.0];
        let vertices = [a, b, c, a, a, a, a, b, c];
        let mut opaque = draw();
        opaque.vertex_count = 6;
        opaque.cull_back = false;
        let mut blend = draw();
        blend.first_vertex = 6;
        blend.cull_back = false;
        blend.material.alpha = GpuAlpha3d::Blend;
        blend.material.linear_base_rgba = [1.0, 0.0, 0.0, 0.5];
        let draws = [opaque, blend];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let mut source = input(&passes);
        source.size = [32, 32];
        let gpu = GpuNative3d::new(&device, &adapter).unwrap();
        let render = |bands| {
            let encoded = gpu
                .encode_mode(&device, &source, room(), Some(bands))
                .unwrap();
            let bytes = u64::from(source.size[0]) * u64::from(source.size[1]) * 16;
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("canonical-bands-test-readback"),
                size: bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut copy =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            copy.copy_buffer_to_buffer(encoded.viewport.output(), 0, &staging, 0, bytes);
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
            let result = staging.slice(..).get_mapped_range().unwrap().to_vec();
            staging.unmap();
            result
        };
        // A disabled descriptor inside a 24-vertex draw must not index past
        // six corners, and later equal-depth blending must preserve its order.
        let full = render((false, false));
        let bands = render((true, false));
        let culled = render((false, true));
        assert!(full.iter().any(|byte| *byte != 0));
        assert_eq!(bands, full);
        assert_eq!(culled, full);
    }

    #[test]
    fn gpu_model_charges_subpixel_strips_outside_cpu_center_bounds() {
        let mut triangle = [vertex(); 3];
        triangle[0].clip = [-0.21777344, 1.0, 0.5, 1.0];
        triangle[1].clip = [-0.21582031, 1.0, 0.5, 1.0];
        triangle[2].clip = [-0.21777344, -1.0, 0.5, 1.0];
        // Repeated thin triangles have no CPU center candidates, but the
        // hardware raster estimate must still charge the surrounding strip.
        let raster = super::super::raster::RasterTriangle3d::new(
            triangle.map(|v| v.raster_vertex()),
            [256, 256],
            false,
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(raster.candidate_samples(), 0);
        let vertices = triangle.repeat(100);
        let mut draw = draw();
        draw.vertex_count = 300;
        draw.cull_back = false;
        let draws = [draw];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let mut input = input(&passes);
        input.size = [256, 256];
        let layout = layout(&input, &wgpu::Limits::default(), room()).unwrap();
        // Every camera triangle reserves its full query cap before either gate can admit bands.
        #[cfg(feature = "gpu-canonical-bands")]
        assert_eq!(band_extra(&input), Some(100 * (4 * 64 * 256 + 4096 + 18)));
        let submitted_vertices = if cfg!(feature = "gpu-canonical-raster") {
            600
        } else {
            300
        };
        assert_eq!(
            layout.model_work,
            2 * 256 * 256 + submitted_vertices + 100 * 256
        );
    }

    #[cfg(feature = "gpu-canonical-raster")]
    #[test]
    fn canonical_triangle_attributes_preserve_all_original_f32_bits() {
        use super::super::raster::RasterTriangle3d;
        let mut vertices = [vertex(); 3];
        vertices[0].clip = [-1.0, -1.0, 0.5, 1.0];
        vertices[1].clip = [1.0, -1.0, 0.5, 1.0];
        vertices[2].clip = [-1.0, 1.0, 0.5, 1.0];
        let values = [
            0u32,
            0x8000_0000,
            1,
            0x8000_0001,
            0x007f_ffff,
            0x0080_0000,
            0x3f00_0000,
        ];
        for (index, vertex) in vertices.iter_mut().enumerate() {
            // Distinct signed zeros, subnormals and normals make slot swaps observable.
            for (slot, component) in vertex.view_position[..3]
                .iter_mut()
                .chain(vertex.view_normal[..3].iter_mut())
                .chain(vertex.linear_vertex_rgba.iter_mut())
                .chain(vertex.shadow_clip.iter_mut())
                .enumerate()
            {
                *component = f32::from_bits(values[(index * 3 + slot) % values.len()]);
            }
        }
        let mut draw = draw();
        draw.cull_back = false;
        let descriptor =
            RasterTriangle3d::new(vertices.map(|v| v.raster_vertex()), [4, 4], false, false)
                .unwrap()
                .unwrap()
                .into_descriptor();
        let mut packed = vec![0u8; TRIANGLE_BYTES as usize];
        pack_canonical_triangle(&mut packed, &vertices, &draw, [4, 4], false, false, false)
            .unwrap();
        assert_eq!(TRIANGLE_BYTES, 312);
        for attribute in 0..14 {
            for vertex in 0..3 {
                let offset = 17 * 8 + (attribute * 3 + vertex) * 4;
                let bits = u32::from_le_bytes(packed[offset..offset + 4].try_into().unwrap());
                assert_eq!(
                    bits,
                    descriptor.vertices[vertex].attributes[attribute].to_bits()
                );
            }
        }
        // The unlit layout retains exactly the original four RGBA attribute
        // lanes, including unusual finite f32 representations and winding.
        let mut compact = vec![0u8; UNLIT_TRIANGLE_BYTES as usize];
        pack_canonical_triangle(&mut compact, &vertices, &draw, [4, 4], false, false, true)
            .unwrap();
        assert_eq!(&compact[..17 * 8], &packed[..17 * 8]);
        assert_eq!(
            &compact[17 * 8..],
            &packed[17 * 8 + 6 * 3 * 4..17 * 8 + 10 * 3 * 4]
        );
    }

    #[cfg(feature = "gpu-canonical-raster")]
    #[test]
    fn canonical_unlit_metadata_uses_compact_stride_but_lighting_uses_full() {
        let vertices = [vertex(); 3];
        let draws = [draw()];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let mut scene = input(&passes);
        let unlit = layout(&scene, &wgpu::Limits::default(), room()).unwrap();
        assert_eq!(unlit.vertex_bytes, 8 + UNLIT_TRIANGLE_BYTES);
        let light = [GpuLight3d {
            emitter: None,
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
        }];
        scene.lights = &light;
        let lit = layout(&scene, &wgpu::Limits::default(), room()).unwrap();
        assert_eq!(lit.vertex_bytes, 8 + TRIANGLE_BYTES);
        // Exact admission is still based on actual allocated bytes, not mode labels.
        let exact = GpuHeadroom3d {
            metadata_bytes: unlit.receipt.host_packing_bytes,
            owned_bytes: MAX_OWNED_BYTES,
        };
        scene.lights = &[];
        assert!(layout(&scene, &wgpu::Limits::default(), exact).is_ok());
        scene.lights = &light;
        assert!(layout(&scene, &wgpu::Limits::default(), exact).is_err());
    }

    #[cfg(feature = "gpu-canonical-raster")]
    #[test]
    fn compact_unlit_keeps_the_prior_direct_source_vertex_ceiling() {
        let exact = MAX_METADATA_BYTES / VERTEX_BYTES;
        // Check the arithmetic boundary itself, including overflow handling.
        assert!(validate_source_vertex_count(exact).is_ok());
        assert!(validate_source_vertex_count(exact + 1).is_err());
        assert!(validate_source_vertex_count(u64::MAX).is_err());

        // Four repeated borrowed slices avoid allocating four copies of the
        // large input while exercising the real public-input validation path.
        let triangles_per_pass = usize::try_from(exact / 12).unwrap();
        let vertices = vec![vertex(); (triangles_per_pass + 1) * 3];
        let mut draw = draw();
        draw.vertex_count = (triangles_per_pass * 3) as u32;
        let draws = [draw];
        let admitted = GpuPass3d {
            vertices: &vertices[..triangles_per_pass * 3],
            draws: &draws,
        };
        let passes = [admitted; 4];
        let scene = input(&passes);
        assert!(input_valid(&scene).is_ok());

        let mut draw = draw;
        draw.vertex_count += 3;
        let draws = [draw];
        let rejected = GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        };
        let passes = [rejected; 4];
        let scene = input(&passes);
        let count = (vertices.len() as u64) * 4;
        // Compact GPU data fits, but the pre-existing source guard still fails.
        assert!(vertex_storage_bytes(&scene, count).unwrap() < MAX_METADATA_BYTES);
        assert!(
            input_valid(&scene)
                .unwrap_err()
                .to_string()
                .contains("source vertices exceed the metadata ceiling")
        );
    }

    #[cfg(feature = "gpu-canonical-raster")]
    #[test]
    fn native3d_empty_shadow_pass_cannot_replace_the_camera_metadata_viewport() {
        let mut vertices = [vertex(); 3];
        vertices[0].clip = [-1.0, -1.0, 0.5, 1.0];
        vertices[1].clip = [1.0, -1.0, 0.5, 1.0];
        vertices[2].clip = [-1.0, 1.0, 0.5, 1.0];
        let draws = [draw()];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let lights = [GpuLight3d {
            emitter: None,
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
        }];
        let mut input = input(&passes);
        input.size = [8, 4];
        input.lights = &lights;
        input.shadow = Some(GpuShadow3d {
            pass: GpuPass3d {
                vertices: &[],
                draws: &[],
            },
            resolution: 4,
            bias_ndc: 0.0,
            pcf3: false,
            light_index: 0,
        });
        let mut plan = layout(&input, &wgpu::Limits::default(), room()).unwrap();
        let packed = pack(&input, &mut plan, room(), false, false).unwrap();
        // The eight-byte stride header precedes the camera descriptor; the
        // empty shadow pass must not substitute its own viewport.
        assert_eq!(
            u32::from_le_bytes(packed[0][120..124].try_into().unwrap()),
            8
        );
        assert_eq!(
            u32::from_le_bytes(packed[0][124..128].try_into().unwrap()),
            4
        );
    }

    #[test]
    fn validation_charges_every_vertex_and_requires_complete_ordered_ranges() {
        let mut vertices = [vertex(); 3];
        let draws = [draw()];
        assert!(
            pass_valid(GpuPass3d {
                vertices: &vertices,
                draws: &draws
            })
            .is_ok()
        );
        vertices[2].view_normal[3] = f32::NAN;
        assert!(
            pass_valid(GpuPass3d {
                vertices: &vertices,
                draws: &draws
            })
            .is_err()
        );
        vertices[2] = vertex();
        assert!(
            pass_valid(GpuPass3d {
                vertices: &vertices,
                draws: &[]
            })
            .is_err()
        );
        let mut bad = draw();
        bad.first_vertex = 1;
        assert!(
            pass_valid(GpuPass3d {
                vertices: &vertices,
                draws: &[bad]
            })
            .is_err()
        );
    }
    #[test]
    fn blend_casters_are_rejected_and_camera_compositing_spends_work_budget() {
        let mut vertices = [vertex(); 3];
        vertices[0].clip = [-1.0, -1.0, 0.5, 1.0];
        vertices[1].clip = [1.0, -1.0, 0.5, 1.0];
        vertices[2].clip = [-1.0, 1.0, 0.5, 1.0];
        let opaque = [draw()];
        let mut transparent = [draw()];
        transparent[0].material.alpha = GpuAlpha3d::Blend;
        let opaque_pass = [GpuPass3d {
            vertices: &vertices,
            draws: &opaque,
        }];
        let blend_pass = [GpuPass3d {
            vertices: &vertices,
            draws: &transparent,
        }];
        let opaque_work = model_work(&input(&opaque_pass), MAX_MODEL_WORK).unwrap();
        let blend_work = model_work(&input(&blend_pass), MAX_MODEL_WORK).unwrap();
        // The 4×4 candidate rectangle incurs one additional compositing unit per pixel.
        assert_eq!(blend_work, opaque_work + 16);
        let lights = [GpuLight3d {
            emitter: None,
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
        }];
        let mut request = input(&opaque_pass);
        request.lights = &lights;
        request.shadow = Some(GpuShadow3d {
            pass: blend_pass[0],
            resolution: 4,
            bias_ndc: 0.0,
            pcf3: false,
            light_index: 0,
        });
        assert!(input_valid(&request).is_err());
    }
    #[test]
    fn canonical_w_range_and_closed_six_planes_are_exact() {
        let mut point = vertex();
        point.clip = [MIN_CLIP_W, -MIN_CLIP_W, MIN_CLIP_W, MIN_CLIP_W];
        assert!(
            pass_valid(GpuPass3d {
                vertices: &[point; 3],
                draws: &[draw()]
            })
            .is_ok()
        );
        point.clip[3] = f32::from_bits(MIN_CLIP_W.to_bits() - 1);
        assert!(
            pass_valid(GpuPass3d {
                vertices: &[point; 3],
                draws: &[draw()]
            })
            .is_err()
        );
        point = vertex();
        point.clip[2] = -f32::MIN_POSITIVE;
        assert!(
            pass_valid(GpuPass3d {
                vertices: &[point; 3],
                draws: &[draw()]
            })
            .is_err()
        );
    }
    #[test]
    fn byte_budget_boundaries_are_checked_before_gpu_creation() {
        let vertices = [vertex(); 3];
        let draws = [draw()];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let input = input(&passes);
        let limits = wgpu::Limits::default();
        let exact = layout(&input, &limits, room()).unwrap();
        assert!(
            layout(
                &input,
                &limits,
                GpuHeadroom3d {
                    owned_bytes: exact.receipt.peak_bound_bytes,
                    metadata_bytes: exact.receipt.host_packing_bytes
                }
            )
            .is_ok()
        );
        assert!(
            layout(
                &input,
                &limits,
                GpuHeadroom3d {
                    owned_bytes: exact.receipt.peak_bound_bytes - 1,
                    ..room()
                }
            )
            .is_err()
        );
        assert!(
            layout(
                &input,
                &limits,
                GpuHeadroom3d {
                    metadata_bytes: exact.receipt.host_packing_bytes - 1,
                    ..room()
                }
            )
            .is_err()
        );
    }
    #[test]
    fn uhd_and_exact_source_ceiling_obey_device_binding_limits() {
        let passes = [GpuPass3d {
            vertices: &[],
            draws: &[],
        }; 4];
        let mut input = input(&passes);
        input.size = [3840, 2160];
        let mut limits = wgpu::Limits::default();
        let bytes = 3840_u64 * 2160 * 16;
        limits.max_storage_buffer_binding_size = bytes;
        assert!(layout(&input, &limits, room()).is_ok());
        limits.max_storage_buffer_binding_size = bytes - 1;
        assert!(layout(&input, &limits, room()).is_err());
        limits.max_storage_buffer_binding_size = 128 * 1024 * 1024;
        limits.max_buffer_size = bytes - 1;
        assert!(layout(&input, &limits, room()).is_err());
        limits.max_buffer_size = 256 * 1024 * 1024;
        input.size = [4096, 2048];
        assert!(layout(&input, &limits, room()).is_ok());
        input.size[1] += 1;
        assert!(layout(&input, &limits, room()).is_err());
        input.size = [3840, 2160];
        limits.max_texture_dimension_2d = 3839;
        assert!(layout(&input, &limits, room()).is_err());
    }
    #[test]
    fn material_and_spatial_uniforms_have_disjoint_aligned_ranges() {
        let vertices = [vertex(); 3];
        let draws = [draw()];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }; 4];
        let input = input(&passes);
        let limits = wgpu::Limits::default();
        let mut plan = layout(&input, &limits, room()).unwrap();
        let packed = pack(&input, &mut plan, room(), false, false).unwrap();
        for index in 0..4 {
            assert_eq!(plan.offsets[index].vertex, index as u64 * 3);
            assert_eq!(plan.offsets[index].material, index as u64);
            let offset = index * plan.resolve_stride as usize;
            assert_eq!(
                &packed[3][offset + 8..offset + 12],
                &(index as u32).to_le_bytes()
            );
            assert_eq!(&packed[3][offset + 12..offset + 16], &4u32.to_le_bytes());
        }
    }
    #[test]
    fn shadow_bytes_are_real_square_depth_storage_and_separate_geometry() {
        let vertices = [vertex(); 3];
        let draws = [draw()];
        let pass = GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        };
        let passes = [pass];
        let lights = [GpuLight3d {
            emitter: None,
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
        }];
        let mut input = input(&passes);
        input.lights = &lights;
        let baseline = layout(&input, &wgpu::Limits::default(), room()).unwrap();
        input.shadow = Some(GpuShadow3d {
            pass,
            resolution: 8,
            bias_ndc: 0.001,
            pcf3: true,
            light_index: 0,
        });
        let shadow = layout(&input, &wgpu::Limits::default(), room()).unwrap();
        assert_eq!(shadow.offsets[1].vertex, 3);
        assert_eq!(
            shadow.receipt.tracked_resource_bytes - baseline.receipt.tracked_resource_bytes,
            3 * VERTEX_BYTES + shadow.material_stride + (64 - 1) * 4
        );
    }
    #[test]
    fn invalid_materials_light_and_clear_are_rejected_even_with_no_draws() {
        let pass = GpuPass3d {
            vertices: &[],
            draws: &[],
        };
        let passes = [pass];
        let mut input = input(&passes);
        input.clear_linear_rgba = [1.0, 0.0, 0.0, 0.0];
        assert!(input_valid(&input).is_err());
        input.clear_linear_rgba = [0.0; 4];
        let lights = [GpuLight3d {
            emitter: None,
            view_direction: [0.0; 3],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
        }];
        input.lights = &lights;
        assert!(input_valid(&input).is_err());
        let mut material = material();
        material.alpha = GpuAlpha3d::Mask { cutoff: f32::NAN };
        assert!(material_valid(&material).is_err());
    }

    #[test]
    fn direct_callers_obey_conservative_work_budget_at_exact_boundary() {
        let mut vertices = [vertex(); 3];
        vertices[0].clip = [-1.0, -1.0, 0.5, 1.0];
        vertices[1].clip = [1.0, -1.0, 0.5, 1.0];
        vertices[2].clip = [-1.0, 1.0, 0.5, 1.0];
        let draws = [draw()];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let mut input = input(&passes);
        input.size = [4, 4];
        // Two 4×4 clear/resolve visits, submitted vertices and a 4×4 fragment box.
        let submitted_vertices = if cfg!(feature = "gpu-canonical-raster") {
            6
        } else {
            3
        };
        let pass_work = 2 * 16 + submitted_vertices + 16;
        assert_eq!(model_work(&input, pass_work).unwrap(), pass_work);
        assert!(model_work(&input, pass_work - 1).is_err());
        let four = [passes[0]; 4];
        input.camera_passes = &four;
        assert_eq!(model_work(&input, 4 * pass_work).unwrap(), 4 * pass_work);
        assert!(model_work(&input, 4 * pass_work - 1).is_err());
        let lights = [GpuLight3d {
            emitter: None,
            view_direction: [0.0, 0.0, 1.0],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
        }];
        input.lights = &lights;
        input.shadow = Some(GpuShadow3d {
            pass: passes[0],
            resolution: 4,
            bias_ndc: 0.0,
            pcf3: false,
            light_index: 0,
        });
        // The shadow pass has its own clear, carrier invocations and raster box.
        let camera_work = 2 * 16 + submitted_vertices + 16 * 3;
        let shadow_work = 16 + submitted_vertices + 16;
        let total = 4 * camera_work + shadow_work;
        assert_eq!(model_work(&input, total).unwrap(), total);
        assert!(model_work(&input, total - 1).is_err());
    }

    #[test]
    fn packing_checks_overallocated_capacity_before_reserving_the_next_vector() {
        let vertices = [vertex(); 3];
        let draws = [draw()];
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draws,
        }];
        let input = input(&passes);
        let layout = layout(&input, &wgpu::Limits::default(), room()).unwrap();
        let larger = Vec::<u8>::with_capacity(layout.vertex_bytes as usize + 1);
        let extra = larger.capacity() as u64 - layout.vertex_bytes;
        let remaining = layout.material_bytes + GLOBAL_BYTES + layout.resolve_bytes;
        let exact = GpuHeadroom3d {
            owned_bytes: layout.receipt.peak_bound_bytes + extra,
            metadata_bytes: layout.receipt.host_packing_bytes + extra,
        };
        assert!(check_packing_progress(&layout, exact, &[&larger], remaining).is_ok());
        assert!(
            check_packing_progress(
                &layout,
                GpuHeadroom3d {
                    metadata_bytes: exact.metadata_bytes - 1,
                    ..exact
                },
                &[&larger],
                remaining
            )
            .is_err()
        );
        assert!(
            check_packing_progress(
                &layout,
                GpuHeadroom3d {
                    owned_bytes: exact.owned_bytes - 1,
                    ..exact
                },
                &[&larger],
                remaining
            )
            .is_err()
        );
    }
}
