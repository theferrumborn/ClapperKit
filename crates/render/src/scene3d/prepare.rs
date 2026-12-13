//! Bounded canonical geometry shared by native CPU and real GPU raster passes.
// Preparation clips geometry; it never prepares coverage, shaded pixels or depth images.
use crate::scene3d::{
    clip::{ClipVertex, ClippedPolygon, clip_triangle},
    mesh::{
        deform_skinned_tangents_with_peak, generate_animated_skinned_mesh_with_peak, generate_mesh,
    },
    raster::{RasterTriangle3d, RasterVertex3d},
    shading::{
        DEFAULT_OPTICS_3D, DEFAULT_STYLE_3D, SurfaceAlpha3d, SurfaceEmitter3d, SurfaceLight3d,
        SurfaceMaterial3d,
    },
    transform::{ObjectTransform3d, TransformedVertex3d},
};
use rve_core::math3d::Vec3;
use rve_scene::{
    scene3d::{
        AlphaMode3d, CullMode3d, MeshSource3d, ShadowFilter3d, SourceLimits3d, SpatialSamples3d,
    },
    scene3d_eval::EvaluatedSceneState3d,
};

const HARD_BYTES: u64 = 128 * 1024 * 1024;
const HARD_WORK: u64 = 1_000_000_000;
const ATTRIBUTE_COUNT: usize = 14;
const TEXTURED_ATTRIBUTE_COUNT: usize = 16;
const TANGENT_ATTRIBUTE_COUNT: usize = 20;
const MAX_COMPONENT: f32 = 4_294_967_296.0;
const MIN_CLIP_W: f32 = 1.0 / 4_294_967_296.0;
#[path = "prepare_motion.rs"]
mod motion;
pub use motion::PreparedMotion3d;
// A fixed metadata reservation covers simultaneously live clip polygons/vertices and traversal controls.
// This is a conservative managed-memory model, not a measurement of the compiler's machine stack.
const SCRATCH_BYTES: u64 = (4 * size_of::<ClippedPolygon<ATTRIBUTE_COUNT>>()
    + 12 * size_of::<ClipVertex<ATTRIBUTE_COUNT>>()
    + 12 * size_of::<PreparedVertex3d>()
    + 6 * size_of::<TransformedVertex3d>()
    + size_of::<ObjectTransform3d>()
    + 4096) as u64;
// Textured clipping carries two extra smooth components; the legacy allowance is unchanged.
const TEXTURED_SCRATCH_BYTES: u64 = (4 * size_of::<ClippedPolygon<TEXTURED_ATTRIBUTE_COUNT>>()
    + 12 * size_of::<ClipVertex<TEXTURED_ATTRIBUTE_COUNT>>()
    + 12 * size_of::<PreparedVertex3d>()
    + 6 * size_of::<TransformedVertex3d>()
    + size_of::<ObjectTransform3d>()
    + 4096) as u64;
// Normal-mapped geometry transports four additional clipped tangent components.
const TANGENT_SCRATCH_BYTES: u64 = (4 * size_of::<ClippedPolygon<TANGENT_ATTRIBUTE_COUNT>>()
    + 12 * size_of::<ClipVertex<TANGENT_ATTRIBUTE_COUNT>>()
    + 12 * size_of::<PreparedVertex3d>()
    + 6 * size_of::<TransformedVertex3d>()
    + size_of::<ObjectTransform3d>()
    + 4096) as u64;

#[derive(Debug, Clone, Copy)]
pub struct PreparationBudget3d {
    pub remaining_bytes: u64,
    pub remaining_model_work: u64,
}

// Keep UV carrier tests separate from the legacy preparation fixture suite.
#[cfg(test)]
#[path = "prepare_texture_tests.rs"]
mod texture_tests;
// Skin deformation must preserve the original vertex-to-UV association.
#[cfg(test)]
#[path = "prepare_texture_skin_tests.rs"]
mod texture_skin_tests;
// Source-plane provenance must survive real clipping and multiple camera passes.
#[cfg(test)]
#[path = "prepare_footprint_tests.rs"]
pub(super) mod footprint_tests;
impl Default for PreparationBudget3d {
    fn default() -> Self {
        Self {
            remaining_bytes: HARD_BYTES,
            remaining_model_work: HARD_WORK,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparationError3d {
    pub object_index: Option<usize>,
    pub stage: &'static str,
    pub message: String,
}
impl std::fmt::Display for PreparationError3d {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "native 3D {:?} {}: {}",
            self.object_index, self.stage, self.message
        )
    }
}
impl std::error::Error for PreparationError3d {}
fn error(stage: &'static str, message: impl Into<String>) -> PreparationError3d {
    PreparationError3d {
        object_index: None,
        stage,
        message: message.into(),
    }
}
fn add(a: u64, b: u64) -> Result<u64, PreparationError3d> {
    a.checked_add(b)
        .ok_or_else(|| error("budget", "byte/work sum overflow"))
}
fn mul(a: u64, b: u64) -> Result<u64, PreparationError3d> {
    a.checked_mul(b)
        .ok_or_else(|| error("budget", "byte/work product overflow"))
}
fn bounded_f32(value: f64, bound: f32, stage: &'static str) -> Result<f32, PreparationError3d> {
    let value = value as f32;
    if !value.is_finite() || value.abs() > bound {
        return Err(error(stage, "coefficient outside shared CPU/GPU range"));
    }
    Ok(if value == 0.0 { 0.0 } else { value })
}

fn canonical(value: f32) -> f32 {
    if value == 0.0 { 0.0 } else { value }
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct PreparedVertex3d {
    pub clip: [f32; 4],
    pub view_position: [f32; 4],
    pub view_normal: [f32; 4],
    pub linear_vertex_rgba: [f32; 4],
    pub shadow_clip: [f32; 4],
}
impl PreparedVertex3d {
    pub fn raster_vertex(&self) -> RasterVertex3d<ATTRIBUTE_COUNT> {
        let mut attributes = [0.0; ATTRIBUTE_COUNT];
        attributes[0..3].copy_from_slice(&self.view_position[..3]);
        attributes[3..6].copy_from_slice(&self.view_normal[..3]);
        attributes[6..10].copy_from_slice(&self.linear_vertex_rgba);
        attributes[10..14].copy_from_slice(&self.shadow_clip);
        RasterVertex3d {
            clip: self.clip,
            attributes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedDraw3d {
    // One-based source object index; zero is reserved for uncovered pixels.
    pub object_id: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub material: SurfaceMaterial3d,
    pub receives_shadow: bool,
    pub winding_reversed: bool,
    pub cull_back: bool,
}

#[derive(Debug)]
pub struct PreparedPass3d {
    vertices: Vec<PreparedVertex3d>,
    draws: Vec<PreparedDraw3d>,
    lens_offset: [f32; 2],
}
impl PreparedPass3d {
    // Local camera offset is shared by geometry and punctual light positions.
    pub fn lens_offset(&self) -> [f32; 2] {
        self.lens_offset
    }
    pub fn vertices(&self) -> &[PreparedVertex3d] {
        &self.vertices
    }
    pub fn draws(&self) -> &[PreparedDraw3d] {
        &self.draws
    }
    fn heap_bytes(&self) -> Result<u64, PreparationError3d> {
        add(
            mul(
                self.vertices.capacity() as u64,
                size_of::<PreparedVertex3d>() as u64,
            )?,
            mul(
                self.draws.capacity() as u64,
                size_of::<PreparedDraw3d>() as u64,
            )?,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedShadow3d {
    pub resolution: u32,
    pub bias_ndc: f32,
    pub filter: ShadowFilter3d,
    pub light_index: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PreparationStats3d {
    // Geometry counters include both count and emission traversal, even for culled instances.
    pub generated_vertex_visits: u64,
    pub generated_triangle_visits: u64,
    // Skinning work is charged per object for both count and emission traversals.
    pub skin_joint_visits: u64,
    pub skin_key_visits: u64,
    pub skin_influence_visits: u64,
    pub transformed_vertex_visits: u64,
    pub clipping_triangle_visits: u64,
    pub clipped_fan_visits: u64,
    // Raster candidates are charged once for execution, with every spatial pass and shadow caster.
    pub color_candidate_samples: u64,
    // Upper bound on covered PBR samples that evaluate the environment probe.
    pub specular_environment_candidate_samples: u64,
    // Extra ordered compositing is charged separately from ordinary shading.
    pub blend_candidate_samples: u64,
    pub shadow_candidate_samples: u64,
    pub native_sample_pixels: u64,
    pub shadow_texels: u64,
    pub model_work: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedAtmosphere3d {
    pub fog_density: f32,
    pub fog_start: f32,
    pub near: f32,
    pub far: f32,
    pub fog_color_rgb: [f32; 3],
    pub ground_reflection: f32,
    pub ground_horizon: f32,
    pub ssao_strength: f32,
    pub ssao_radius: f32,
}

#[derive(Debug)]
pub struct PreparedScene3d {
    size: [u32; 2],
    samples: SpatialSamples3d,
    has_depth_of_field: bool,
    post_process_dof: Option<[f32; 4]>,
    outline_strength: f32,
    atmosphere: Option<PreparedAtmosphere3d>,
    clear_linear_premultiplied: [f32; 4],
    ambient_rgb: [f32; 3],
    environment: Option<super::environment::EnvironmentProbe3d>,
    lights: Vec<SurfaceLight3d>,
    shadow: Option<PreparedShadow3d>,
    passes: Vec<PreparedPass3d>,
    shadow_pass: Option<PreparedPass3d>,
    stats: PreparationStats3d,
    retained_bytes: u64,
    peak_preparation_bytes: u64,
    digest: blake3::Hash,
}

// Indices into the captured base-color, metallic-roughness, emissive and normal textures.
pub(super) type TextureRoles3d = (Option<usize>, Option<usize>, Option<usize>, Option<usize>);

// Keep incomplete textured geometry out of existing CPU/GPU draw entry points.
#[allow(dead_code)]
pub(crate) struct UvPreparedScene3d {
    scene: PreparedScene3d,
    // Only normal-mapped scenes allocate a stream, aligned to camera pass vertices.
    tangents: Option<TangentSidecar3d>,
    // Each entry maps one actual emitted camera draw to a material-binding index.
    draw_bindings: [Vec<Option<usize>>; 4],
    binding_identity: blake3::Hash,
    binding_count: usize,
    // Empty for legacy scenes. Otherwise indexed by the flattened texture binding.
    texture_roles: Vec<TextureRoles3d>,
    sidecar_bytes: u64,
    digest: blake3::Hash,
}

#[derive(Default)]
struct TangentSidecar3d {
    passes: [Vec<[f32; 4]>; 4],
}

impl TangentSidecar3d {
    fn heap_bytes(&self) -> Result<u64, PreparationError3d> {
        self.passes.iter().try_fold(0, |total, pass| {
            add(
                total,
                mul(pass.capacity() as u64, size_of::<[f32; 4]>() as u64)?,
            )
        })
    }

    fn reserve(
        &mut self,
        count: &Traversal,
        passes: usize,
        limit: u64,
        other: u64,
    ) -> Result<(), PreparationError3d> {
        let mut used = other;
        for (index, pass) in self.passes.iter_mut().enumerate().take(passes) {
            let bytes = mul(count.passes[index].vertices, size_of::<[f32; 4]>() as u64)?;
            if add(used, bytes)? > limit {
                return Err(error("budget", "tangent stream exceeds allowance"));
            }
            pass.try_reserve_exact(to_usize(count.passes[index].vertices)?)
                .map_err(|e| error("allocation", e.to_string()))?;
            used = add(
                used,
                mul(pass.capacity() as u64, size_of::<[f32; 4]>() as u64)?,
            )?;
            if used > limit {
                return Err(error("budget", "tangent stream capacity exceeds allowance"));
            }
        }
        Ok(())
    }
}

// These pass-relative arrays retain one pre-clip plane per admitted textured source.
#[derive(Default)]
struct FootprintSidecar3d {
    planes: [Vec<crate::scene3d::texture_footprint::TextureFootprint3d>; 4],
    mapping: [Vec<Option<u32>>; 4],
}

#[allow(dead_code)]
pub(crate) struct FootprintPreparedScene3d {
    uv: UvPreparedScene3d,
    footprint: FootprintSidecar3d,
    digest: blake3::Hash,
}

#[allow(dead_code)]
impl FootprintPreparedScene3d {
    pub(super) fn uv(&self) -> &UvPreparedScene3d {
        &self.uv
    }
    pub(super) fn set_environment(
        &mut self,
        probe: super::environment::EnvironmentProbe3d,
        source: blake3::Hash,
    ) {
        self.uv.set_environment(probe, source);
        let mut h = blake3::Hasher::new();
        h.update(b"footprint-environment-v1");
        h.update(self.digest.as_bytes());
        h.update(self.uv.digest.as_bytes());
        self.digest = h.finalize();
    }

    pub(super) fn planes(
        &self,
        pass: usize,
    ) -> Option<&[crate::scene3d::texture_footprint::TextureFootprint3d]> {
        if pass >= self.uv.scene.camera_passes().len() {
            return None;
        }
        Some(&self.footprint.planes[pass])
    }
    pub(super) fn mapping(&self, pass: usize) -> Option<&[Option<u32>]> {
        if pass >= self.uv.scene.camera_passes().len() {
            return None;
        }
        Some(&self.footprint.mapping[pass])
    }
    pub(super) fn digest(&self) -> blake3::Hash {
        self.digest
    }
    pub(super) fn retained_bytes(&self) -> u64 {
        self.uv.retained_bytes()
    }
    pub(super) fn peak_preparation_bytes(&self) -> u64 {
        self.uv.peak_preparation_bytes()
    }
}

impl FootprintSidecar3d {
    fn heap_bytes(&self) -> Result<u64, PreparationError3d> {
        let mut bytes = 0;
        for i in 0..4 {
            bytes = add(
                bytes,
                mul(
                    self.planes[i].capacity() as u64,
                    size_of::<crate::scene3d::texture_footprint::TextureFootprint3d>() as u64,
                )?,
            )?;
            bytes = add(
                bytes,
                mul(
                    self.mapping[i].capacity() as u64,
                    size_of::<Option<u32>>() as u64,
                )?,
            )?;
        }
        Ok(bytes)
    }

    fn reserve(
        &mut self,
        count: &Traversal,
        passes: usize,
        limit: u64,
        other_live: u64,
    ) -> Result<(), PreparationError3d> {
        for i in 0..passes {
            let planes = count.passes[i].footprint_planes;
            let vertices = count.passes[i].vertices;
            if !vertices.is_multiple_of(3) || planes > u64::from(u32::MAX) {
                return Err(error("footprint", "plane or triangle count out of range"));
            }
            let triangles = vertices / 3;
            let plane_bytes = mul(
                planes,
                size_of::<crate::scene3d::texture_footprint::TextureFootprint3d>() as u64,
            )?;
            let map_bytes = mul(triangles, size_of::<Option<u32>>() as u64)?;
            // Check each nominal allocation before requesting it, then check actual capacities.
            if add(add(other_live, self.heap_bytes()?)?, plane_bytes)? > limit {
                return Err(error(
                    "budget",
                    "footprint plane allocation exceeds allowance",
                ));
            }
            self.planes[i]
                .try_reserve_exact(to_usize(planes)?)
                .map_err(|e| error("allocation", e.to_string()))?;
            if add(add(other_live, self.heap_bytes()?)?, map_bytes)? > limit {
                return Err(error(
                    "budget",
                    "footprint map allocation exceeds allowance",
                ));
            }
            self.mapping[i]
                .try_reserve_exact(to_usize(triangles)?)
                .map_err(|e| error("allocation", e.to_string()))?;
            if add(other_live, self.heap_bytes()?)? > limit {
                return Err(error("budget", "footprint capacity exceeds allowance"));
            }
        }
        Ok(())
    }

    fn validate(
        &self,
        scene: &PreparedScene3d,
        count: &Traversal,
    ) -> Result<(), PreparationError3d> {
        for (i, pass) in scene.camera_passes().iter().enumerate() {
            if self.planes[i].len() as u64 != count.passes[i].footprint_planes
                || self.mapping[i].len().checked_mul(3) != Some(pass.vertices().len())
                || self.mapping[i]
                    .iter()
                    .flatten()
                    .any(|index| *index as usize >= self.planes[i].len())
            {
                return Err(error(
                    "emission",
                    "footprint plane or triangle mapping mismatch",
                ));
            }
        }
        Ok(())
    }

    fn digest(&self, uv: blake3::Hash) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        // This version fixes source-plane solving, f64 bits and pass-relative mapping.
        hash.update(b"rve-native3d-isotropic-source-plane-f64-v1");
        hash.update(uv.as_bytes());
        for i in 0..4 {
            hash.update(&(self.planes[i].len() as u64).to_le_bytes());
            for plane in &self.planes[i] {
                for value in plane.coefficients().iter().flatten() {
                    hash.update(&value.to_bits().to_le_bytes());
                }
            }
            hash.update(&(self.mapping[i].len() as u64).to_le_bytes());
            for index in &self.mapping[i] {
                hash.update(&index.map_or(u64::MAX, u64::from).to_le_bytes());
            }
        }
        hash.finalize()
    }
}

#[allow(dead_code)]
impl UvPreparedScene3d {
    // Tangents are indexed by emitted camera vertex, including vertices created by clipping.
    pub(super) fn tangents(&self, pass_index: usize) -> Option<&[[f32; 4]]> {
        if pass_index >= self.scene.camera_passes().len() {
            return None;
        }
        self.tangents
            .as_ref()?
            .passes
            .get(pass_index)
            .map(Vec::as_slice)
    }
    // This geometry is only for the future UV-aware CPU/GPU consumers.
    pub(crate) fn scene(&self) -> &PreparedScene3d {
        &self.scene
    }
    pub(super) fn set_environment(
        &mut self,
        probe: super::environment::EnvironmentProbe3d,
        source: blake3::Hash,
    ) {
        self.scene.set_environment(probe, source);
        let mut h = blake3::Hasher::new();
        h.update(b"uv-environment-v1");
        h.update(self.digest.as_bytes());
        h.update(self.scene.digest.as_bytes());
        self.digest = h.finalize();
    }

    pub(super) fn draw_bindings(&self, pass_index: usize) -> Option<&[Option<usize>]> {
        if pass_index >= self.scene.camera_passes().len() {
            return None;
        }
        self.draw_bindings.get(pass_index).map(Vec::as_slice)
    }

    pub(super) fn texture_roles(&self, binding: usize) -> TextureRoles3d {
        if binding >= self.binding_count {
            return (None, None, None, None);
        }
        if self.texture_roles.is_empty() {
            return (Some(binding), None, None, None);
        }
        self.texture_roles
            .get(binding)
            .copied()
            .unwrap_or((None, None, None, None))
    }

    // Verify once before interpreting indices against a caller-supplied binding set.
    pub(super) fn matches_material_bindings(
        &self,
        bindings: &rve_scene::texture3d::TextureBindings3d,
    ) -> bool {
        bindings.material_binding_count() == self.binding_count
            && bindings
                .all_material_bindings()
                .all(|binding| binding.material.len() <= 128 && binding.asset.len() <= 128)
            && self.binding_identity == material_binding_identity(bindings)
    }

    pub(super) fn texture_binding_count(&self) -> usize {
        self.binding_count
    }

    pub(super) fn retained_bytes(&self) -> u64 {
        self.scene.retained_bytes() + self.sidecar_bytes
    }

    pub(super) fn peak_preparation_bytes(&self) -> u64 {
        self.scene.peak_preparation_bytes() + self.sidecar_bytes
    }

    // Captured PNG byte identities must be incorporated by the eventual frame cache.
    pub(super) fn digest(&self) -> blake3::Hash {
        self.digest
    }
}

#[cfg(test)]
impl UvPreparedScene3d {
    pub(crate) fn test_scene(&self) -> &PreparedScene3d {
        &self.scene
    }
}

impl PreparedScene3d {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn samples(&self) -> SpatialSamples3d {
        self.samples
    }
    pub fn has_depth_of_field(&self) -> bool {
        self.has_depth_of_field
    }
    pub fn post_process_dof(&self) -> Option<[f32; 4]> {
        self.post_process_dof
    }
    pub fn outline_strength(&self) -> f32 {
        self.outline_strength
    }
    pub fn atmosphere(&self) -> Option<PreparedAtmosphere3d> {
        self.atmosphere
    }
    pub fn clear_linear_premultiplied(&self) -> [f32; 4] {
        self.clear_linear_premultiplied
    }
    pub fn environment(&self) -> Option<&super::environment::EnvironmentProbe3d> {
        self.environment.as_ref()
    }

    // Include the effective probe in native pixel identity; the source bytes are captured separately.
    pub(crate) fn set_environment(
        &mut self,
        probe: super::environment::EnvironmentProbe3d,
        source_digest: blake3::Hash,
    ) {
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-environment-probe-v2-ggx");
        hash.update(self.digest.as_bytes());
        hash.update(source_digest.as_bytes());
        hash.update(&[u8::from(probe.orthographic)]);
        for value in probe
            .diffuse
            .mean
            .into_iter()
            .chain(probe.diffuse.moment.into_iter().flatten())
            .chain(probe.view_to_world.into_iter().flatten())
        {
            hash.update(&value.to_bits().to_le_bytes());
        }
        // A prepared layer may outlive the renderer cache entry holding the same allocation.
        let shared = super::environment::EnvironmentProbe3d::SHARED_BYTES as u64;
        self.retained_bytes += shared;
        self.peak_preparation_bytes += shared;
        self.digest = hash.finalize();
        self.environment = Some(probe);
    }

    pub fn ambient_rgb(&self) -> [f32; 3] {
        self.ambient_rgb
    }
    pub fn lights(&self) -> &[SurfaceLight3d] {
        &self.lights
    }
    pub fn shadow(&self) -> Option<PreparedShadow3d> {
        self.shadow
    }
    pub fn camera_passes(&self) -> &[PreparedPass3d] {
        &self.passes
    }
    pub fn shadow_pass(&self) -> Option<&PreparedPass3d> {
        self.shadow_pass.as_ref()
    }
    pub fn stats(&self) -> PreparationStats3d {
        self.stats
    }
    pub fn retained_bytes(&self) -> u64 {
        self.retained_bytes
    }
    pub fn peak_preparation_bytes(&self) -> u64 {
        self.peak_preparation_bytes
    }
    pub fn digest(&self) -> blake3::Hash {
        self.digest
    }

    fn pass_mut(&mut self, index: usize) -> Result<&mut PreparedPass3d, PreparationError3d> {
        if index < self.passes.len() {
            Ok(&mut self.passes[index])
        } else {
            self.shadow_pass
                .as_mut()
                .ok_or_else(|| error("pass", "missing shadow pass"))
        }
    }
    fn owned_bytes(&self) -> Result<u64, PreparationError3d> {
        let mut bytes = add(
            size_of::<Self>() as u64,
            mul(
                self.passes.capacity() as u64,
                size_of::<PreparedPass3d>() as u64,
            )?,
        )?;
        bytes = add(
            bytes,
            mul(
                self.lights.capacity() as u64,
                size_of::<SurfaceLight3d>() as u64,
            )?,
        )?;
        for pass in &self.passes {
            bytes = add(bytes, pass.heap_bytes()?)?;
        }
        if let Some(pass) = &self.shadow_pass {
            bytes = add(bytes, pass.heap_bytes()?)?;
        }
        Ok(bytes)
    }

    pub fn prepare(
        state: &EvaluatedSceneState3d<'_>,
        budget: PreparationBudget3d,
    ) -> Result<Self, PreparationError3d> {
        Self::prepare_impl::<ATTRIBUTE_COUNT>(state, None, budget, 0, None, None, None)
    }

    /// Prepare UV carriers for a previously validated opaque texture binding set.
    ///
    /// This internal path is consumed by private CPU and noncanonical GPU texture draws.
    /// Input binding bytes and captured texture assets remain the caller's charge.
    #[allow(dead_code)]
    pub(crate) fn prepare_with_texture_uvs(
        state: &EvaluatedSceneState3d<'_>,
        bindings: &rve_scene::texture3d::TextureBindings3d,
        budget: PreparationBudget3d,
    ) -> Result<UvPreparedScene3d, PreparationError3d> {
        Ok(Self::prepare_uv_internal(state, bindings, budget, false)?.0)
    }

    fn prepare_uv_internal(
        state: &EvaluatedSceneState3d<'_>,
        bindings: &rve_scene::texture3d::TextureBindings3d,
        budget: PreparationBudget3d,
        enable_footprints: bool,
    ) -> Result<(UvPreparedScene3d, Option<FootprintSidecar3d>), PreparationError3d> {
        let mut binding_work = uv_carrier_work(state, bindings)?;
        if !bindings.normal_maps.is_empty() {
            // Charge extra tangent transforms, four clip channels and stream hashing in both traversals.
            let passes = add(
                state.camera_pass_count(),
                u64::from(state.lights().iter().any(|light| light.shadow.is_some())),
            )?;
            let visits = mul(state.admission().object_triangle_instances, passes)?;
            binding_work = add(binding_work, mul(visits, 4096)?)?;
            binding_work = add(
                binding_work,
                mul(state.admission().object_vertex_instances, 512)?,
            )?;
            // A second bounded palette sample is required for each skinned object.
            for object in state.objects() {
                if let Some(mesh) = state.source().meshes.get(object.mesh_index)
                    && let MeshSource3d::SkinnedIndexed { skin, .. } = &mesh.source
                {
                    let mut keys = 0;
                    for joint in &skin.joints {
                        keys = add(keys, joint.animations.rotation.len() as u64)?;
                        for track in joint
                            .animations
                            .translation
                            .iter()
                            .chain(&joint.animations.scale)
                        {
                            keys = add(keys, track.keyframes.len() as u64)?;
                        }
                    }
                    binding_work = add(
                        binding_work,
                        mul(add(skin.joints.len() as u64, keys)?, 512)?,
                    )?;
                }
            }
        }
        if bindings.material_binding_count() != bindings.materials.len() {
            // Every flattened role can scan all material tables while building the map.
            let count = bindings.material_binding_count() as u64;
            binding_work = add(binding_work, mul(mul(count, count)?, 256)?)?;
        }
        if enable_footprints {
            // Charge a conservative solve, mapping and digest bound before either traversal.
            let fan = crate::scene3d::clip::MAX_CLIPPED_VERTICES as u64 - 2;
            let per_triangle = add(1024, mul(fan, 64)?)?;
            binding_work = add(
                binding_work,
                mul(
                    mul(
                        state.admission().object_triangle_instances,
                        state.camera_pass_count(),
                    )?,
                    per_triangle,
                )?,
            )?;
            // Material lookup happens for every object in both traversals, even without triangles.
            binding_work = add(
                binding_work,
                mul(
                    mul(
                        state.objects().len() as u64,
                        bindings.material_binding_count() as u64,
                    )?,
                    2,
                )?,
            )?;
        }
        if binding_work > budget.remaining_model_work.min(HARD_WORK) {
            return Err(error(
                "work",
                "native texture UV work exceeds exposure allowance",
            ));
        }
        validate_uv_carriers(state, bindings)?;
        let pass_count = usize::try_from(state.camera_pass_count())
            .map_err(|_| error("UV bindings", "pass count exceeds address space"))?;
        if !matches!(pass_count, 1 | 4) {
            return Err(error("UV bindings", "unsupported camera pass count"));
        }
        let wrapper_base = size_of::<UvPreparedScene3d>()
            .checked_sub(size_of::<PreparedScene3d>())
            .ok_or_else(|| error("budget", "UV wrapper size underflow"))?
            as u64;
        let footprint_base = if enable_footprints {
            size_of::<FootprintPreparedScene3d>()
                .checked_sub(size_of::<UvPreparedScene3d>())
                .ok_or_else(|| error("budget", "footprint wrapper size underflow"))?
                as u64
        } else {
            0
        };
        let texture_count = bindings.material_binding_count();
        let role_bytes = if texture_count == bindings.materials.len() {
            0
        } else {
            mul(texture_count as u64, size_of::<TextureRoles3d>() as u64)?
        };
        let nominal = add(
            role_bytes,
            add(
                add(wrapper_base, footprint_base)?,
                mul(
                    mul(pass_count as u64, state.objects().len() as u64)?,
                    size_of::<Option<usize>>() as u64,
                )?,
            )?,
        )?;
        let limit = budget.remaining_bytes.min(HARD_BYTES);
        if nominal > limit {
            return Err(error("budget", "UV draw bindings exceed byte allowance"));
        }
        let mut draw_bindings: [Vec<Option<usize>>; 4] = std::array::from_fn(|_| Vec::new());
        let mut texture_roles = Vec::new();
        if bindings.material_binding_count() != bindings.materials.len() {
            texture_roles
                .try_reserve_exact(texture_count)
                .map_err(|e| error("allocation", e.to_string()))?;
            for (index, binding) in bindings.all_material_bindings().enumerate() {
                let base = bindings
                    .materials
                    .iter()
                    .position(|item| item.material == binding.material);
                let data = bindings
                    .metallic_roughness
                    .iter()
                    .position(|item| item.material == binding.material)
                    .map(|position| bindings.materials.len() + position);
                let emissive = bindings
                    .emissive
                    .iter()
                    .position(|item| item.material == binding.material)
                    .map(|position| {
                        bindings.materials.len() + bindings.metallic_roughness.len() + position
                    });
                let normal = bindings
                    .normal_maps
                    .iter()
                    .position(|item| item.material == binding.material)
                    .map(|position| texture_count - bindings.normal_maps.len() + position);
                debug_assert!([base, data, emissive, normal].contains(&Some(index)));
                texture_roles.push((base, data, emissive, normal));
            }
        }
        let mut sidecar_bytes = add(
            add(wrapper_base, footprint_base)?,
            mul(
                texture_roles.capacity() as u64,
                size_of::<TextureRoles3d>() as u64,
            )?,
        )?;
        for slots in draw_bindings.iter_mut().take(pass_count) {
            // Reserve a bounded upper limit once; no allocation occurs during draw emission.
            slots
                .try_reserve_exact(state.objects().len())
                .map_err(|e| error("allocation", e.to_string()))?;
            sidecar_bytes = add(
                sidecar_bytes,
                mul(slots.capacity() as u64, size_of::<Option<usize>>() as u64)?,
            )?;
            if sidecar_bytes > limit {
                return Err(error(
                    "budget",
                    "UV draw binding capacity exceeds allowance",
                ));
            }
        }
        let inner_budget = PreparationBudget3d {
            remaining_bytes: limit - sidecar_bytes,
            remaining_model_work: budget.remaining_model_work,
        };
        let mut footprint = enable_footprints.then(FootprintSidecar3d::default);
        let mut tangents = (!bindings.normal_maps.is_empty()).then(TangentSidecar3d::default);
        let scene = if tangents.is_some() {
            Self::prepare_impl::<TANGENT_ATTRIBUTE_COUNT>(
                state,
                Some(bindings),
                inner_budget,
                binding_work,
                Some(&mut draw_bindings),
                footprint.as_mut(),
                tangents.as_mut(),
            )?
        } else {
            Self::prepare_impl::<TEXTURED_ATTRIBUTE_COUNT>(
                state,
                Some(bindings),
                inner_budget,
                binding_work,
                Some(&mut draw_bindings),
                footprint.as_mut(),
                None,
            )?
        };
        for (pass, slots) in scene.camera_passes().iter().zip(&draw_bindings) {
            if pass.draws().len() != slots.len() {
                return Err(error("emission", "UV draw binding count mismatch"));
            }
        }
        if let Some(sidecar) = &footprint {
            // Every emitted draw must agree with each mapped triangle's textured status.
            for (index, pass) in scene.camera_passes().iter().enumerate() {
                for (draw, binding) in pass.draws().iter().zip(&draw_bindings[index]) {
                    if draw.first_vertex % 3 != 0 || draw.vertex_count % 3 != 0 {
                        return Err(error("emission", "footprint draw is not triangle aligned"));
                    }
                    let start = (draw.first_vertex / 3) as usize;
                    let end = start
                        .checked_add((draw.vertex_count / 3) as usize)
                        .ok_or_else(|| error("emission", "footprint draw range overflow"))?;
                    let mapped = sidecar.mapping[index]
                        .get(start..end)
                        .ok_or_else(|| error("emission", "footprint draw range out of bounds"))?;
                    if mapped
                        .iter()
                        .any(|plane| plane.is_some() != binding.is_some())
                    {
                        return Err(error(
                            "emission",
                            "footprint and texture draw bindings diverged",
                        ));
                    }
                }
            }
        }
        let binding_identity = material_binding_identity(bindings);
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-native3d-uv-draws-top-left-clamp-bilinear-v1");
        hash.update(scene.digest().as_bytes());
        hash.update(binding_identity.as_bytes());
        for slots in draw_bindings.iter().take(pass_count) {
            hash.update(&(slots.len() as u64).to_le_bytes());
            for slot in slots {
                hash.update(&slot.map_or(u64::MAX, |value| value as u64).to_le_bytes());
            }
        }
        if let Some(sidecar) = &tangents {
            // Tangent data and normal strength are part of the rendered pixel identity.
            hash.update(b"rve-tangent-stream-v1");
            for (index, pass) in scene.camera_passes().iter().enumerate() {
                for tangent in &sidecar.passes[index] {
                    for value in tangent {
                        hash.update(&canonical(*value).to_bits().to_le_bytes());
                    }
                }
                for draw in pass.draws() {
                    hash.update(
                        &canonical(draw.material.normal_scale)
                            .to_bits()
                            .to_le_bytes(),
                    );
                }
            }
        }
        // The wrapper and actual footprint capacities remain charged with the UV scene.
        if let Some(sidecar) = &footprint {
            sidecar_bytes = add(sidecar_bytes, sidecar.heap_bytes()?)?;
        }
        if let Some(sidecar) = &tangents {
            sidecar_bytes = add(sidecar_bytes, sidecar.heap_bytes()?)?;
        }
        Ok((
            UvPreparedScene3d {
                scene,
                tangents,
                draw_bindings,
                binding_identity,
                binding_count: texture_count,
                texture_roles,
                sidecar_bytes,
                digest: hash.finalize(),
            },
            footprint,
        ))
    }

    // Footprint preparation is explicitly opt-in and cannot enter legacy rendering paths.
    #[allow(dead_code)]
    pub(crate) fn prepare_with_texture_footprints(
        state: &EvaluatedSceneState3d<'_>,
        bindings: &rve_scene::texture3d::TextureBindings3d,
        budget: PreparationBudget3d,
    ) -> Result<FootprintPreparedScene3d, PreparationError3d> {
        let (uv, footprint) = Self::prepare_uv_internal(state, bindings, budget, true)?;
        let footprint = footprint.ok_or_else(|| error("footprint", "missing sidecar"))?;
        let digest = footprint.digest(uv.digest());
        Ok(FootprintPreparedScene3d {
            uv,
            footprint,
            digest,
        })
    }

    fn prepare_impl<const N: usize>(
        state: &EvaluatedSceneState3d<'_>,
        bindings: Option<&rve_scene::texture3d::TextureBindings3d>,
        budget: PreparationBudget3d,
        binding_work: u64,
        draw_bindings: Option<&mut [Vec<Option<usize>>; 4]>,
        mut footprint: Option<&mut FootprintSidecar3d>,
        mut tangents: Option<&mut TangentSidecar3d>,
    ) -> Result<Self, PreparationError3d> {
        // Preserve the exact legacy scratch charge; textured preparation charges its larger clip data.
        let scratch = if N == ATTRIBUTE_COUNT {
            SCRATCH_BYTES
        } else if N == TANGENT_ATTRIBUTE_COUNT {
            TANGENT_SCRATCH_BYTES
        } else {
            TEXTURED_SCRATCH_BYTES
        };
        let mut budget = PreparationBudget3d {
            remaining_bytes: budget.remaining_bytes.min(HARD_BYTES),
            remaining_model_work: budget
                .remaining_model_work
                .min(HARD_WORK)
                .checked_sub(binding_work)
                .ok_or_else(|| {
                    error("work", "native texture UV work exceeds exposure allowance")
                })?,
        };
        let base = size_of::<Self>() as u64;
        check_bytes(add(base, scratch)?, budget)?;
        let evaluated_shadow = state
            .lights()
            .iter()
            .enumerate()
            .find_map(|(index, light)| light.shadow.map(|shadow| (index, shadow)));
        let shadow = evaluated_shadow
            .map(|(light_index, shadow)| {
                Ok::<_, PreparationError3d>(PreparedShadow3d {
                    resolution: shadow.resolution,
                    bias_ndc: bounded_f32(shadow.bias_ndc, 1.0, "shadow bias")?,
                    filter: shadow.filter,
                    light_index,
                })
            })
            .transpose()?;
        let count = traverse::<N>(
            state,
            bindings,
            budget,
            add(base, scratch)?,
            None,
            None,
            footprint.is_some(),
            None,
            None,
        )?;
        if let Some(sidecar) = footprint.as_deref_mut() {
            // Sidecars coexist with retained geometry, clip scratch and the largest temporary mesh.
            sidecar.reserve(
                &count,
                state.camera_pass_count() as usize,
                budget.remaining_bytes,
                add(add(base, scratch)?, count.largest_mesh_bytes)?,
            )?;
            budget.remaining_bytes = budget
                .remaining_bytes
                .checked_sub(sidecar.heap_bytes()?)
                .ok_or_else(|| error("budget", "footprint capacity exceeds allowance"))?;
        }
        if let Some(sidecar) = tangents.as_deref_mut() {
            sidecar.reserve(
                &count,
                state.camera_pass_count() as usize,
                budget.remaining_bytes,
                add(add(base, scratch)?, count.largest_mesh_bytes)?,
            )?;
            budget.remaining_bytes = budget
                .remaining_bytes
                .checked_sub(sidecar.heap_bytes()?)
                .ok_or_else(|| error("budget", "tangent capacity exceeds allowance"))?;
        }
        let post_process_dof = match state.effective_lens() {
            Some(lens) if lens.post_process => {
                let rve_scene::scene3d::Projection3d::Perspective {
                    vertical_fov_degrees,
                } = state.camera().projection
                else {
                    return Err(error(
                        "lens",
                        "depth of field requires perspective projection",
                    ));
                };
                let aperture_px_scale = (lens.aperture_radius * f64::from(state.size()[1])
                    / (2.0 * (vertical_fov_degrees.to_radians() * 0.5).tan()))
                    as f32;
                Some([
                    canonical(aperture_px_scale),
                    bounded_f32(lens.focus_distance, f32::MAX, "lens focus distance")?,
                    bounded_f32(state.camera().near, f32::MAX, "camera near")?,
                    bounded_f32(state.camera().far, f32::MAX, "camera far")?,
                ])
            }
            _ => None,
        };
        let outline_strength = state
            .source()
            .materials
            .iter()
            .filter_map(|m| m.pbr.map(|p| p.outline))
            .fold(0.0_f32, f32::max);
        let atmosphere = match state.source().camera.atmosphere {
            Some(atmo)
                if atmo.fog_density > 0.0
                    || atmo.ground_reflection > 0.0
                    || atmo.ssao_strength > 0.0 =>
            {
                Some(PreparedAtmosphere3d {
                    fog_density: canonical(atmo.fog_density),
                    fog_start: canonical(atmo.fog_start),
                    near: bounded_f32(state.camera().near, f32::MAX, "camera near")?,
                    far: bounded_f32(state.camera().far, f32::MAX, "camera far")?,
                    fog_color_rgb: atmo.fog_color_rgb.map(canonical),
                    ground_reflection: canonical(atmo.ground_reflection),
                    ground_horizon: canonical(atmo.ground_horizon),
                    ssao_strength: canonical(atmo.ssao_strength),
                    ssao_radius: canonical(atmo.ssao_radius),
                })
            }
            _ => None,
        };
        let mut result = Self {
            size: state.size(),
            samples: state.samples(),
            has_depth_of_field: state
                .source()
                .camera
                .depth_of_field
                .is_some_and(|l| !l.post_process),
            post_process_dof,
            outline_strength: canonical(outline_strength),
            atmosphere,
            clear_linear_premultiplied: crate::premultiply_srgb(state.clear_rgba()).map(canonical),
            ambient_rgb: state.ambient_rgb().map(canonical),
            environment: None,
            lights: Vec::new(),
            shadow,
            passes: Vec::new(),
            shadow_pass: None,
            stats: count.stats,
            retained_bytes: 0,
            peak_preparation_bytes: 0,
            digest: blake3::hash(b"uninitialized-native-3d"),
        };
        let pass_count = state.camera_pass_count() as usize;
        let requested = add(
            add(
                base,
                mul(pass_count as u64, size_of::<PreparedPass3d>() as u64)?,
            )?,
            mul(
                state.lights().len() as u64,
                size_of::<SurfaceLight3d>() as u64,
            )?,
        )?;
        check_bytes(
            add(add(requested, scratch)?, count.largest_mesh_bytes)?,
            budget,
        )?;
        result
            .passes
            .try_reserve_exact(pass_count)
            .map_err(|e| error("allocation", e.to_string()))?;
        check_bytes(
            add(
                add(result.owned_bytes()?, scratch)?,
                count.largest_mesh_bytes,
            )?,
            budget,
        )?;
        result
            .lights
            .try_reserve_exact(state.lights().len())
            .map_err(|e| error("allocation", e.to_string()))?;
        check_bytes(
            add(
                add(result.owned_bytes()?, scratch)?,
                count.largest_mesh_bytes,
            )?,
            budget,
        )?;
        let inverse_camera = state
            .camera()
            .pose
            .rotation
            .inverse()
            .map_err(|e| error("light transform", e.to_string()))?;
        for light in state.lights() {
            let direction = Vec3::new(light.direction)
                .and_then(|v| inverse_camera.rotate(v))
                .and_then(Vec3::normalized)
                .map_err(|e| error("light transform", e.to_string()))?
                .to_array();
            let mut view_direction = [0.0; 3];
            for (out, value) in view_direction.iter_mut().zip(direction) {
                *out = bounded_f32(value, 1.0, "light direction")?;
            }
            let emitter = if let Some(emitter) = &light.emitter {
                use rve_scene::scene3d::PunctualEmitter3d;
                let (position, range, cone_cosines) = match *emitter {
                    PunctualEmitter3d::Point { position, range } => (position, range, None),
                    PunctualEmitter3d::Spot {
                        position,
                        range,
                        inner_cone_radians,
                        outer_cone_radians,
                    } => (
                        position,
                        range,
                        Some([
                            inner_cone_radians.cos() as f32,
                            outer_cone_radians.cos() as f32,
                        ]),
                    ),
                };
                let relative =
                    std::array::from_fn(|i| position[i] - state.camera().pose.translation[i]);
                let view = Vec3::new(relative)
                    .and_then(|point| inverse_camera.rotate(point))
                    .map_err(|e| error("light position", e.to_string()))?
                    .to_array();
                let mut view_position = [0.0; 3];
                for (out, value) in view_position.iter_mut().zip(view) {
                    *out = bounded_f32(value, f32::MAX, "light position")?;
                }
                let range = range
                    .map(|value| bounded_f32(value, f32::MAX, "light range"))
                    .transpose()?;
                Some(SurfaceEmitter3d {
                    view_position,
                    range,
                    cone_cosines,
                })
            } else {
                None
            };
            result.lights.push(SurfaceLight3d {
                emitter,
                view_direction,
                linear_rgb: light.linear_rgb.map(canonical),
                intensity: bounded_f32(light.intensity, 64.0, "light intensity")?,
                visibility: 1.0,
            });
        }
        for index in 0..pass_count + usize::from(shadow.is_some()) {
            let tally = count.passes[index];
            let requested = add(
                mul(tally.vertices, size_of::<PreparedVertex3d>() as u64)?,
                mul(tally.draws, size_of::<PreparedDraw3d>() as u64)?,
            )?;
            check_bytes(
                add(
                    add(add(result.owned_bytes()?, requested)?, scratch)?,
                    count.largest_mesh_bytes,
                )?,
                budget,
            )?;
            let mut pass = PreparedPass3d {
                vertices: Vec::new(),
                draws: Vec::new(),
                lens_offset: if index < pass_count {
                    if let Some(lens) = state.effective_lens().filter(|l| !l.post_process) {
                        let d = lens.aperture_radius * std::f64::consts::FRAC_1_SQRT_2;
                        let [x, y] = [[d, 0.0], [0.0, d], [-d, 0.0], [0.0, -d]][index];
                        [
                            bounded_f32(x, f32::MAX, "lens offset")?,
                            bounded_f32(y, f32::MAX, "lens offset")?,
                        ]
                    } else {
                        [0.0; 2]
                    }
                } else {
                    [0.0; 2]
                },
            };
            pass.vertices
                .try_reserve_exact(to_usize(tally.vertices)?)
                .map_err(|e| error("allocation", e.to_string()))?;
            // Account for the allocator's actual vertex capacity before reserving the draw vector.
            let draw_nominal = mul(tally.draws, size_of::<PreparedDraw3d>() as u64)?;
            check_bytes(
                add(
                    add(
                        add(
                            add(result.owned_bytes()?, pass.heap_bytes()?)?,
                            draw_nominal,
                        )?,
                        scratch,
                    )?,
                    count.largest_mesh_bytes,
                )?,
                budget,
            )?;
            pass.draws
                .try_reserve_exact(to_usize(tally.draws)?)
                .map_err(|e| error("allocation", e.to_string()))?;
            if index < pass_count {
                result.passes.push(pass);
            } else {
                result.shadow_pass = Some(pass);
            }
            // Vec may reserve more than requested. Verify its actual capacity before continuing.
            check_bytes(
                add(
                    add(result.owned_bytes()?, scratch)?,
                    count.largest_mesh_bytes,
                )?,
                budget,
            )?;
        }
        let retained = result.owned_bytes()?;
        let peak = add(add(retained, scratch)?, count.largest_mesh_bytes)?;
        check_bytes(peak, budget)?;
        let emitted = traverse::<N>(
            state,
            bindings,
            budget,
            add(retained, scratch)?,
            Some(&mut result),
            draw_bindings,
            footprint.is_some(),
            footprint.as_deref_mut(),
            tangents.as_deref_mut(),
        )?;
        if count.passes != emitted.passes
            || count.stats != emitted.stats
            || count.largest_mesh_bytes != emitted.largest_mesh_bytes
        {
            return Err(error(
                "emission",
                "immutable count and emission traversal diverged",
            ));
        }
        if let Some(sidecar) = footprint.as_deref() {
            sidecar.validate(&result, &count)?;
        }
        if let Some(sidecar) = tangents.as_deref() {
            for (index, pass) in result.camera_passes().iter().enumerate() {
                if sidecar.passes[index].len() != pass.vertices().len() {
                    return Err(error("emission", "tangent vertex count mismatch"));
                }
            }
        }
        result.retained_bytes = retained;
        result.peak_preparation_bytes = peak;
        result.stats.model_work = add(result.stats.model_work, binding_work)?;
        result.digest = effective_digest(&result);
        Ok(result)
    }
}

fn check_bytes(bytes: u64, budget: PreparationBudget3d) -> Result<(), PreparationError3d> {
    if bytes > budget.remaining_bytes {
        Err(error(
            "budget",
            "prepared bytes exceed remaining exposure allowance",
        ))
    } else {
        Ok(())
    }
}
fn to_usize(value: u64) -> Result<usize, PreparationError3d> {
    usize::try_from(value).map_err(|_| error("allocation", "count exceeds address space"))
}

// Length-prefix both ID roles and preserve binding order so draw indices cannot be reinterpreted.
fn material_binding_identity(bindings: &rve_scene::texture3d::TextureBindings3d) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-native3d-material-texture-bindings-v1");
    hash.update(&(bindings.materials.len() as u64).to_le_bytes());
    for binding in &bindings.materials {
        for value in [&binding.material, &binding.asset] {
            hash.update(&(value.len() as u64).to_le_bytes());
            hash.update(value.as_bytes());
        }
    }
    // Append optional roles in source order so earlier material identities stay stable.
    for (name, table) in [
        (&b"metallic-roughness"[..], &bindings.metallic_roughness),
        (&b"emissive"[..], &bindings.emissive),
        (&b"normal"[..], &bindings.normal_maps),
    ] {
        if table.is_empty() {
            continue;
        }
        hash.update(name);
        hash.update(&(table.len() as u64).to_le_bytes());
        for binding in table {
            for value in [&binding.material, &binding.asset] {
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(value.as_bytes());
            }
        }
    }
    hash.finalize()
}

fn uv_carrier_work(
    state: &EvaluatedSceneState3d<'_>,
    bindings: &rve_scene::texture3d::TextureBindings3d,
) -> Result<u64, PreparationError3d> {
    use rve_scene::texture3d::{MAX_TEXTURE_BINDINGS_3D, MAX_TEXTURE_UVS_3D};
    if bindings.mesh_uvs.len() > MAX_TEXTURE_BINDINGS_3D
        || bindings.materials.len() > MAX_TEXTURE_BINDINGS_3D
        || bindings.metallic_roughness.len() > MAX_TEXTURE_BINDINGS_3D
        || bindings.emissive.len() > MAX_TEXTURE_BINDINGS_3D
        || bindings.normal_maps.len() > MAX_TEXTURE_BINDINGS_3D
    {
        return Err(error("UV bindings", "binding count exceeds limit"));
    }
    // Charge bounded validation scans and the additional per-triangle UV fetch in both traversals.
    let mut coordinates = 0_u64;
    for binding in &bindings.mesh_uvs {
        coordinates = add(coordinates, binding.uv.len() as u64)?;
    }
    if coordinates > MAX_TEXTURE_UVS_3D as u64 {
        return Err(error("UV bindings", "coordinate count exceeds limit"));
    }
    let meshes = bindings.mesh_uvs.len() as u64;
    let materials = bindings.material_binding_count() as u64;
    let objects = state.objects().len() as u64;
    let declaration_scans = add(mul(meshes, 256)?, mul(materials, 512)?)?;
    // Validation scans once per object; binding lookup and digest visit every camera pass.
    let camera_passes = state.camera_pass_count();
    let material_scans = mul(materials, add(1, camera_passes)?)?;
    let object_scans = mul(
        objects,
        add(add(mul(meshes, 3)?, material_scans)?, camera_passes)?,
    )?;
    let triangle_fetches = mul(state.admission().object_triangle_instances, 6)?;
    // Charge both added UV channels for every plane and maximum fan, in both traversals.
    // Counting every object as a potential shadow caster is conservative and allocation-free.
    let shadow_pass = u64::from(state.lights().iter().any(|light| light.shadow.is_some()));
    let passes = add(camera_passes, shadow_pass)?;
    let clip_vertices = crate::scene3d::clip::MAX_CLIPPED_VERTICES as u64;
    let channel_visits = mul(2, add(mul(6, clip_vertices)?, mul(3, clip_vertices - 2)?)?)?;
    let uv_clipping_work = mul(
        mul(mul(state.admission().object_triangle_instances, passes)?, 2)?,
        channel_visits,
    )?;
    add(
        add(mul(coordinates, 2)?, declaration_scans)?,
        add(add(object_scans, triangle_fetches)?, uv_clipping_work)?,
    )
}

// Asset ownership and PNG kind must already have passed scene-level binding validation.
fn validate_uv_carriers(
    state: &EvaluatedSceneState3d<'_>,
    bindings: &rve_scene::texture3d::TextureBindings3d,
) -> Result<(), PreparationError3d> {
    use rve_scene::texture3d::MAX_TEXTURE_UV_COMPONENT_3D;
    let source = state.source();
    for (index, binding) in bindings.mesh_uvs.iter().enumerate() {
        if binding.mesh.is_empty()
            || binding.mesh.len() > 128
            || bindings.mesh_uvs[..index]
                .iter()
                .any(|prior| prior.mesh == binding.mesh)
        {
            return Err(error("UV bindings", "invalid or duplicate mesh ID"));
        }
        let mut matches = source.meshes.iter().filter(|mesh| mesh.id == binding.mesh);
        let mesh = matches
            .next()
            .ok_or_else(|| error("UV bindings", "unknown mesh ID"))?;
        if matches.next().is_some() {
            return Err(error("UV bindings", "ambiguous mesh ID"));
        }
        let vertices = match &mesh.source {
            MeshSource3d::Indexed { vertices, .. }
            | MeshSource3d::SkinnedIndexed { vertices, .. } => vertices,
            _ => return Err(error("UV bindings", "mesh must be indexed")),
        };
        if vertices.is_empty()
            || vertices.len() != binding.uv.len()
            || binding
                .uv
                .iter()
                .flatten()
                .any(|value| !value.is_finite() || value.abs() > MAX_TEXTURE_UV_COMPONENT_3D)
        {
            return Err(error("UV bindings", "invalid UV count or coordinate"));
        }
    }
    for role in [
        &bindings.materials,
        &bindings.metallic_roughness,
        &bindings.emissive,
        &bindings.normal_maps,
    ] {
        for (index, binding) in role.iter().enumerate() {
            if binding.material.is_empty()
                || binding.material.len() > 128
                || binding.asset.is_empty()
                || binding.asset.len() > 128
                || role[..index]
                    .iter()
                    .any(|prior| prior.material == binding.material)
            {
                return Err(error(
                    "UV bindings",
                    "invalid or duplicate material binding",
                ));
            }
            let mut matches = source
                .materials
                .iter()
                .filter(|material| material.id == binding.material);
            let material = matches
                .next()
                .ok_or_else(|| error("UV bindings", "unknown material"))?;
            if matches.next().is_some() || !matches!(material.alpha, AlphaMode3d::Opaque {}) {
                return Err(error(
                    "UV bindings",
                    "material must be unambiguous and opaque",
                ));
            }
        }
    }
    for object in state.objects() {
        let material = source
            .materials
            .get(object.material_index)
            .ok_or_else(|| error("UV bindings", "missing object material"))?;
        let mesh = source
            .meshes
            .get(object.mesh_index)
            .ok_or_else(|| error("UV bindings", "missing object mesh"))?;
        if bindings
            .all_material_bindings()
            .any(|binding| binding.material == material.id)
            && !bindings
                .mesh_uvs
                .iter()
                .any(|binding| binding.mesh == mesh.id)
        {
            return Err(error("UV bindings", "textured object lacks mesh UVs"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PassCount {
    vertices: u64,
    draws: u64,
    footprint_planes: u64,
}
struct Traversal {
    passes: [PassCount; 5],
    stats: PreparationStats3d,
    largest_mesh_bytes: u64,
}

// Eight environment taps, four BRDF LUT taps, filtering, Fresnel and reflection arithmetic.
const SPECULAR_ENVIRONMENT_WORK_PER_CANDIDATE: u64 = 160;

fn recompute_work(
    stats: &mut PreparationStats3d,
    light_count: usize,
    shadow: Option<PreparedShadow3d>,
    budget: PreparationBudget3d,
    environment: bool,
) -> Result<(), PreparationError3d> {
    let geometry = [
        stats.generated_vertex_visits,
        stats.generated_triangle_visits,
        stats.transformed_vertex_visits,
        stats.clipping_triangle_visits,
        stats.clipped_fan_visits,
        stats.skin_joint_visits,
        stats.skin_key_visits,
        stats.skin_influence_visits,
    ]
    .into_iter()
    .try_fold(0, add)?;
    let taps = shadow.map_or(0, |s| match s.filter {
        ShadowFilter3d::One => 1,
        ShadowFilter3d::Pcf3x3 => 9,
    });
    let shade_units = add(
        add(add(1, light_count as u64)?, taps)?,
        if environment { 32 } else { 0 },
    )?;
    stats.model_work = add(
        add(
            add(
                add(geometry, mul(stats.color_candidate_samples, shade_units)?)?,
                stats.blend_candidate_samples,
            )?,
            stats.shadow_candidate_samples,
        )?,
        add(
            add(mul(stats.native_sample_pixels, 2)?, stats.shadow_texels)?,
            mul(
                stats.specular_environment_candidate_samples,
                SPECULAR_ENVIRONMENT_WORK_PER_CANDIDATE,
            )?,
        )?,
    )?;
    if stats.model_work > budget.remaining_model_work {
        return Err(error(
            "work",
            "native geometry/shading work exceeds remaining exposure allowance",
        ));
    }
    Ok(())
}

fn clip_input<const N: usize>(
    vertex: TransformedVertex3d,
    clip: [f64; 4],
    uv: [f32; 2],
    tangent: [f64; 4],
) -> ClipVertex<N> {
    let mut attributes = [0.0; N];
    attributes[0..3].copy_from_slice(&vertex.view_position);
    attributes[3..6].copy_from_slice(&vertex.view_normal);
    let color = [
        crate::srgb_to_linear(vertex.color[0]),
        crate::srgb_to_linear(vertex.color[1]),
        crate::srgb_to_linear(vertex.color[2]),
        vertex.color[3],
    ]
    .map(canonical);
    for (out, value) in attributes[6..10].iter_mut().zip(color) {
        *out = f64::from(value);
    }
    attributes[10..14].copy_from_slice(&vertex.shadow_clip.unwrap_or([0.0, 0.0, 0.0, 1.0]));
    // Carry authored UVs through homogeneous clipping without clamping them at vertices.
    if let Some(slot) = attributes.get_mut(14) {
        *slot = f64::from(uv[0]);
    }
    if let Some(slot) = attributes.get_mut(15) {
        *slot = f64::from(uv[1]);
    }
    if N == TANGENT_ATTRIBUTE_COUNT {
        attributes[16..20].copy_from_slice(&tangent);
    }
    ClipVertex { clip, attributes }
}

fn pack_triangle<const N: usize>(
    vertices: [ClipVertex<N>; 3],
    size: [u32; 2],
) -> Result<[PreparedVertex3d; 3], PreparationError3d> {
    let maximum = vertices
        .iter()
        .flat_map(|v| v.clip)
        .fold(0.0_f64, |max, value| max.max(value.abs()));
    if maximum == 0.0 {
        return Err(error("packing", "unprojectable homogeneous cone apex"));
    }
    let mut output = [PreparedVertex3d {
        clip: [0.0; 4],
        view_position: [0.0; 4],
        view_normal: [0.0; 4],
        linear_vertex_rgba: [0.0; 4],
        shadow_clip: [0.0; 4],
    }; 3];
    for (out, vertex) in output.iter_mut().zip(vertices) {
        let original = vertex
            .checked_ndc()
            .map_err(|e| error("packing", e.to_string()))?;
        // One common positive scale per triangle preserves depth and perspective interpolation.
        for (component, value) in out.clip.iter_mut().zip(vertex.clip) {
            *component = bounded_f32(value / maximum, 1.0, "clip coefficient")?;
        }
        if !(MIN_CLIP_W..=MAX_COMPONENT).contains(&out.clip[3]) {
            return Err(error("packing", "clip W outside shared [2^-32,2^32] range"));
        }
        let packed_ndc =
            [out.clip[0], out.clip[1], out.clip[2]].map(|v| f64::from(v) / f64::from(out.clip[3]));
        if (packed_ndc[0] - original[0]).abs() * f64::from(size[0]) * 0.5 > 1.0 / 1024.0
            || (packed_ndc[1] - original[1]).abs() * f64::from(size[1]) * 0.5 > 1.0 / 1024.0
            || (packed_ndc[2] - original[2]).abs() > 1.0e-6
        {
            return Err(error(
                "packing",
                "float projection exceeds pixel/depth error allowance",
            ));
        }
        for i in 0..3 {
            out.view_position[i] =
                bounded_f32(vertex.attributes[i], MAX_COMPONENT, "view position")?;
            out.view_normal[i] = bounded_f32(vertex.attributes[3 + i], 1.0, "view normal")?;
        }
        // These padding carriers are unused by existing shaders; textured draws remain gated.
        if N >= TEXTURED_ATTRIBUTE_COUNT {
            let bound = rve_scene::texture3d::MAX_TEXTURE_UV_COMPONENT_3D;
            out.view_position[3] = bounded_f32(vertex.attributes[14], bound, "texture U")?;
            out.view_normal[3] = bounded_f32(vertex.attributes[15], bound, "texture V")?;
        }
        for i in 0..4 {
            out.linear_vertex_rgba[i] = bounded_f32(vertex.attributes[6 + i], 1.0, "vertex color")?;
            if out.linear_vertex_rgba[i] < 0.0 {
                return Err(error("vertex color", "negative interpolated coefficient"));
            }
            out.shadow_clip[i] = bounded_f32(
                vertex.attributes[10 + i],
                MAX_COMPONENT,
                "receiver shadow clip",
            )?;
        }
        if vertex.attributes[3..6].iter().any(|v| *v != 0.0)
            && out.view_normal[..3].iter().all(|v| *v == 0.0)
        {
            return Err(error(
                "view normal",
                "float conversion erased a nonzero direction",
            ));
        }
    }
    Ok(output)
}

// The same traversal handles counting and emission with optional texture sidecars.
#[derive(Default)]
struct PassRunStats {
    vertices: u64,
    footprint_planes: u64,
    clipping_triangle_visits: u64,
    clipped_fan_visits: u64,
    shadow_candidate_samples: u64,
    color_candidate_samples: u64,
    specular_environment_candidate_samples: u64,
    blend_candidate_samples: u64,
}

#[allow(clippy::too_many_arguments)]
fn run_object_pass<const N: usize>(
    pass_index: usize,
    samples: usize,
    state_size: [u32; 2],
    shadow_resolution: u32,
    has_dof: bool,
    has_environment: bool,
    lens_projection: Option<(rve_scene::scene3d::DepthOfField3d, f64, f64)>,
    triangles: &[[u32; 3]],
    transformed_vertices: &[TransformedVertex3d],
    mesh_uvs: Option<&[[f32; 2]]>,
    transformed_tangents: Option<&[[f64; 4]]>,
    winding_reversed: bool,
    cull_back: bool,
    prepared_material: SurfaceMaterial3d,
    textured: bool,
    footprints_enabled: bool,
    mut pass_out: Option<&mut PreparedPass3d>,
    mut fp_planes: Option<&mut Vec<crate::scene3d::texture_footprint::TextureFootprint3d>>,
    mut fp_mapping: Option<&mut Vec<Option<u32>>>,
    mut tangent_out: Option<&mut Vec<[f32; 4]>>,
) -> Result<PassRunStats, PreparationError3d> {
    let is_shadow = pass_index == samples;
    let size = if is_shadow {
        [shadow_resolution; 2]
    } else {
        state_size
    };
    let jitter = if samples == 4 && !is_shadow && !has_dof {
        [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]][pass_index]
    } else {
        [0.5, 0.5]
    };
    let jitter_x = 2.0 * (0.5 - jitter[0]) / f64::from(size[0]);
    let jitter_y = 2.0 * (0.5 - jitter[1]) / f64::from(size[1]);
    let lens_xy = if !is_shadow && let Some((lens, xscale, yscale)) = lens_projection {
        let d = lens.aperture_radius * std::f64::consts::FRAC_1_SQRT_2;
        let [lx, ly] = [[d, 0.0], [0.0, d], [-d, 0.0], [0.0, -d]][pass_index];
        Some((lens.focus_distance, xscale, yscale, lx, ly))
    } else {
        None
    };
    let mut local = PassRunStats::default();
    for tri in triangles {
        let [i0, i1, i2] = *tri;
        let idxs = [i0 as usize, i1 as usize, i2 as usize];
        let triangle_uv = if let Some(uvs) = mesh_uvs {
            [uvs[idxs[0]], uvs[idxs[1]], uvs[idxs[2]]]
        } else {
            [[0.0_f32; 2]; 3]
        };
        let triangle_tangent = if let Some(tangents) = transformed_tangents {
            [tangents[idxs[0]], tangents[idxs[1]], tangents[idxs[2]]]
        } else {
            [[1.0_f64, 0.0, 0.0, 1.0]; 3]
        };
        let triangle = std::array::from_fn(|k| {
            let mut vertex = transformed_vertices[idxs[k]];
            let mut clip = if is_shadow {
                vertex.shadow_clip.unwrap_or([0.0, 0.0, 0.0, 1.0])
            } else {
                vertex.clip
            };
            if let Some((focus_distance, xscale, yscale, lx, ly)) = lens_xy {
                clip[0] += xscale * lx * (clip[3] / focus_distance - 1.0);
                clip[1] += yscale * ly * (clip[3] / focus_distance - 1.0);
                vertex.view_position[0] -= lx;
                vertex.view_position[1] -= ly;
            }
            clip[0] += jitter_x * clip[3];
            clip[1] -= jitter_y * clip[3];
            clip_input::<N>(vertex, clip, triangle_uv[k], triangle_tangent[k])
        });
        local.clipping_triangle_visits = add(local.clipping_triangle_visits, 2)?;
        let polygon = clip_triangle(triangle).map_err(|e| error("clipping", e.to_string()))?;
        local.clipped_fan_visits = add(
            local.clipped_fan_visits,
            mul(polygon.triangle_count() as u64, 2)?,
        )?;
        let mut source_counted = false;
        let mut plane_index = None;
        for clipped in polygon.triangles() {
            let packed = pack_triangle(clipped, size)?;
            let Some(raster) = RasterTriangle3d::new(
                packed.map(|v| v.raster_vertex()),
                size,
                winding_reversed,
                cull_back,
            )
            .map_err(|e| error("raster admission", e.to_string()))?
            else {
                continue;
            };
            if is_shadow {
                local.shadow_candidate_samples =
                    add(local.shadow_candidate_samples, raster.candidate_samples())?;
            } else {
                local.color_candidate_samples =
                    add(local.color_candidate_samples, raster.candidate_samples())?;
                if has_environment && prepared_material.pbr.is_some() {
                    local.specular_environment_candidate_samples = add(
                        local.specular_environment_candidate_samples,
                        raster.covered_samples_upper_bound(),
                    )?;
                }
                if prepared_material.alpha == SurfaceAlpha3d::Blend {
                    local.blend_candidate_samples =
                        add(local.blend_candidate_samples, raster.candidate_samples())?;
                }
            }
            if footprints_enabled && !is_shadow {
                if textured && !source_counted {
                    local.footprint_planes = add(local.footprint_planes, 1)?;
                    source_counted = true;
                    if let Some(arena) = fp_planes.as_deref_mut() {
                        let plane = crate::scene3d::texture_footprint::TextureFootprint3d::new(
                            triangle.map(|v| v.clip),
                            triangle_uv.map(|uv| uv.map(f64::from)),
                            size,
                        )
                        .map_err(|e| {
                            error("texture footprint", format!("visible source plane: {e:?}"))
                        })?;
                        if arena.len() == arena.capacity() {
                            return Err(error(
                                "emission",
                                "footprint plane count exceeded reservation",
                            ));
                        }
                        let index = u32::try_from(arena.len())
                            .map_err(|_| error("footprint", "plane index exceeds u32"))?;
                        arena.push(plane);
                        plane_index = Some(index);
                    }
                }
                if let Some(map) = fp_mapping.as_deref_mut() {
                    if map.len() == map.capacity() {
                        return Err(error(
                            "emission",
                            "footprint map count exceeded reservation",
                        ));
                    }
                    map.push(plane_index);
                }
            }
            local.vertices = add(local.vertices, 3)?;
            if let Some(pass) = pass_out.as_deref_mut() {
                if !is_shadow && let Some(target) = tangent_out.as_deref_mut() {
                    if target
                        .len()
                        .checked_add(3)
                        .is_none_or(|n| n > target.capacity())
                    {
                        return Err(error(
                            "emission",
                            "tangent count exceeded exact reservation",
                        ));
                    }
                    for vertex in &clipped {
                        let mut tangent = [0.0; 4];
                        for (out, value) in tangent.iter_mut().zip(&vertex.attributes[16..20]) {
                            *out = bounded_f32(*value, 1.0, "view tangent")?;
                        }
                        target.push(tangent);
                    }
                }
                if pass
                    .vertices
                    .len()
                    .checked_add(3)
                    .is_none_or(|n| n > pass.vertices.capacity())
                {
                    return Err(error("emission", "vertex count exceeded exact reservation"));
                }
                pass.vertices.extend_from_slice(&packed);
            }
        }
    }
    Ok(local)
}

#[allow(clippy::too_many_arguments)]
fn traverse<const N: usize>(
    state: &EvaluatedSceneState3d<'_>,
    bindings: Option<&rve_scene::texture3d::TextureBindings3d>,
    budget: PreparationBudget3d,
    live_bytes: u64,
    mut output: Option<&mut PreparedScene3d>,
    mut draw_bindings: Option<&mut [Vec<Option<usize>>; 4]>,
    footprints_enabled: bool,
    mut footprints: Option<&mut FootprintSidecar3d>,
    mut tangents: Option<&mut TangentSidecar3d>,
) -> Result<Traversal, PreparationError3d> {
    let samples = state.camera_pass_count() as usize;
    // Resolve lens parameters once for both the counting and emission traversals.
    let lens_projection = match state.effective_lens().filter(|l| !l.post_process) {
        Some(lens) => {
            let rve_scene::scene3d::Projection3d::Perspective {
                vertical_fov_degrees,
            } = state.camera().projection
            else {
                return Err(error(
                    "lens",
                    "depth of field requires perspective projection",
                ));
            };
            if samples != 4 || state.size().contains(&0) {
                return Err(error("lens", "invalid lens camera pass configuration"));
            }
            let yscale = 1.0 / (vertical_fov_degrees.to_radians() * 0.5).tan();
            let xscale = yscale * f64::from(state.size()[1]) / f64::from(state.size()[0]);
            Some((lens, xscale, yscale))
        }
        None => None,
    };
    let shadow_state = state
        .lights()
        .iter()
        .enumerate()
        .find_map(|(i, light)| light.shadow.map(|s| (i, s)));
    let shadow = shadow_state.map(|(light_index, s)| PreparedShadow3d {
        light_index,
        resolution: s.resolution,
        bias_ndc: s.bias_ndc as f32,
        filter: s.filter,
    });
    let mut result = Traversal {
        passes: [PassCount::default(); 5],
        stats: PreparationStats3d {
            native_sample_pixels: mul(
                u64::from(state.size()[0]) * u64::from(state.size()[1]),
                samples as u64,
            )?,
            shadow_texels: state.admission().shadow_texels,
            ..PreparationStats3d::default()
        },
        largest_mesh_bytes: 0,
    };
    recompute_work(
        &mut result.stats,
        state.lights().len(),
        shadow,
        budget,
        state.source().environment_asset.is_some(),
    )?;
    // Whole-instance source counts provide a lower-bound work rejection before any mesh expands.
    // Clipped fans and raster bounds are unknown here and are charged by the exact traversal below.
    let admission = state.admission();
    let mut lower_bound = PreparationStats3d {
        generated_vertex_visits: mul(admission.object_vertex_instances, 2)?,
        generated_triangle_visits: mul(admission.object_triangle_instances, 2)?,
        transformed_vertex_visits: add(
            mul(admission.object_vertex_instances, 2)?,
            mul(admission.object_triangle_instances, 6)?,
        )?,
        clipping_triangle_visits: mul(
            add(
                mul(admission.object_triangle_instances, samples as u64)?,
                if shadow.is_some() {
                    admission.potential_caster_triangle_instances
                } else {
                    0
                },
            )?,
            2,
        )?,
        native_sample_pixels: result.stats.native_sample_pixels,
        shadow_texels: result.stats.shadow_texels,
        ..PreparationStats3d::default()
    };
    recompute_work(
        &mut lower_bound,
        state.lights().len(),
        shadow,
        budget,
        state.source().environment_asset.is_some(),
    )?;
    for (object_index, object) in state.objects().iter().copied().enumerate() {
        let visit = (|| {
            let source = state.source();
            let mesh_source = source
                .meshes
                .get(object.mesh_index)
                .ok_or_else(|| error("mesh", "missing admitted mesh index"))?;
            let material = source
                .materials
                .get(object.material_index)
                .ok_or_else(|| error("material", "missing admitted material index"))?;
            // UVs follow original indexed vertex order, including after skin deformation.
            let mesh_uvs = bindings.and_then(|bindings| {
                bindings
                    .mesh_uvs
                    .iter()
                    .find(|binding| binding.mesh == mesh_source.id)
            });
            let normal_mapped = N == TANGENT_ATTRIBUTE_COUNT
                && bindings.is_some_and(|bindings| {
                    bindings
                        .normal_maps
                        .iter()
                        .any(|binding| binding.material == material.id)
                });
            if normal_mapped {
                let uv =
                    mesh_uvs.ok_or_else(|| error("tangent", "normal-mapped mesh lacks UVs"))?;
                if uv.tangents.len() != uv.uv.len() {
                    return Err(error("tangent", "normal-mapped mesh lacks vertex tangents"));
                }
            }
            let available = budget
                .remaining_bytes
                .checked_sub(live_bytes)
                .ok_or_else(|| error("budget", "no temporary mesh allowance"))?;
            let (mesh, mesh_peak) = match &mesh_source.source {
                MeshSource3d::SkinnedIndexed { skin, .. } => {
                    // Precharge both traversals before skin validation, sampling, or deformation.
                    let mut keys = 0_u64;
                    for joint in &skin.joints {
                        keys = add(keys, joint.animations.rotation.len() as u64)?;
                        for track in joint
                            .animations
                            .translation
                            .iter()
                            .chain(&joint.animations.scale)
                        {
                            keys = add(keys, track.keyframes.len() as u64)?;
                        }
                    }
                    result.stats.skin_joint_visits = add(
                        result.stats.skin_joint_visits,
                        mul(skin.joints.len() as u64, 2)?,
                    )?;
                    result.stats.skin_key_visits =
                        add(result.stats.skin_key_visits, mul(keys, 2)?)?;
                    result.stats.skin_influence_visits = add(
                        result.stats.skin_influence_visits,
                        mul(skin.influences.len() as u64, 2)?,
                    )?;
                    recompute_work(
                        &mut result.stats,
                        state.lights().len(),
                        shadow,
                        budget,
                        state.source().environment_asset.is_some(),
                    )?;
                    generate_animated_skinned_mesh_with_peak(
                        &mesh_source.source,
                        skin,
                        state.sample(),
                        state.duration(),
                        &SourceLimits3d::default(),
                        available,
                        "native.mesh",
                    )
                    .map_err(|e| error("mesh", e.to_string()))?
                }
                _ => {
                    let mesh = generate_mesh(
                        &mesh_source.source,
                        &SourceLimits3d::default(),
                        available,
                        "native.mesh",
                    )
                    .map_err(|e| error("mesh", e.to_string()))?;
                    let peak = mesh.actual_owned_bytes();
                    (mesh, peak)
                }
            };
            result.largest_mesh_bytes = result.largest_mesh_bytes.max(mesh_peak);
            let skinned_tangents = if normal_mapped {
                if let MeshSource3d::SkinnedIndexed { skin, .. } = &mesh_source.source {
                    let tangent_budget = available
                        .checked_sub(mesh.actual_owned_bytes())
                        .ok_or_else(|| error("budget", "no skinned tangent allowance"))?;
                    let (values, peak) = deform_skinned_tangents_with_peak(
                        skin,
                        &mesh_uvs
                            .ok_or_else(|| error("tangent", "missing UV binding"))?
                            .tangents,
                        state.sample(),
                        state.duration(),
                        tangent_budget,
                    )
                    .map_err(|e| error("tangent", e.to_string()))?;
                    result.largest_mesh_bytes = result
                        .largest_mesh_bytes
                        .max(add(mesh.actual_owned_bytes(), peak)?);
                    Some(values)
                } else {
                    None
                }
            } else {
                None
            };
            let transform = ObjectTransform3d::new(
                state.camera(),
                object,
                shadow_state.map(|(_, s)| s),
                state.size(),
            )
            .map_err(|e| error("transform", e.to_string()))?;
            let prepared_material = SurfaceMaterial3d {
                normal_scale: material.pbr.map_or(1.0, |p| canonical(p.normal_scale)),
                pbr: material
                    .pbr
                    .map(|p| [canonical(p.metallic), canonical(p.roughness)]),
                emissive_rgb: material
                    .pbr
                    .map_or([0.0; 3], |p| p.emissive_rgb.map(canonical)),
                style: material.pbr.map_or(DEFAULT_STYLE_3D, |p| {
                    [
                        canonical(p.sheen),
                        canonical(p.bump_strength),
                        canonical(p.bump_scale),
                        canonical(p.toon_bands as f32),
                    ]
                }),
                optics: material.pbr.map_or(DEFAULT_OPTICS_3D, |p| {
                    [canonical(p.transmission), canonical(p.ior)]
                }),
                linear_base_rgba: [
                    crate::srgb_to_linear(material.base_rgba[0]),
                    crate::srgb_to_linear(material.base_rgba[1]),
                    crate::srgb_to_linear(material.base_rgba[2]),
                    material.base_rgba[3],
                ]
                .map(canonical),
                alpha: match material.alpha {
                    AlphaMode3d::Opaque {} => SurfaceAlpha3d::Opaque,
                    AlphaMode3d::Mask { cutoff } => SurfaceAlpha3d::Mask {
                        cutoff: cutoff as f32,
                    },
                    AlphaMode3d::Blend {} => SurfaceAlpha3d::Blend,
                },
                diffuse: canonical(material.diffuse as f32),
                specular_rgb: material.specular_rgb.map(canonical),
                shininess: material.shininess as f32,
            };
            let cull_back = material.cull == CullMode3d::Back;
            let textured = footprints_enabled
                && bindings.is_some_and(|bindings| {
                    bindings
                        .all_material_bindings()
                        .any(|binding| binding.material == material.id)
                });
            let starts = result.passes.map(|p| p.vertices);
            result.stats.generated_vertex_visits = add(
                result.stats.generated_vertex_visits,
                mul(mesh.counts().0, 2)?,
            )?;
            result.stats.generated_triangle_visits = add(
                result.stats.generated_triangle_visits,
                mul(mesh.counts().1, 2)?,
            )?;
            // Check every declared generated vertex, including vertices unused by any triangle.
            let total_passes = samples + usize::from(shadow.is_some() && object.casts_shadow);
            let cache_vertex_bytes = (mesh.vertices().len() as u64)
                .saturating_mul(size_of::<TransformedVertex3d>() as u64);
            let cache_tangent_bytes = if normal_mapped {
                (mesh.vertices().len() as u64).saturating_mul(size_of::<[f64; 4]>() as u64)
            } else {
                0
            };
            let cache_total_bytes = cache_vertex_bytes.saturating_add(cache_tangent_bytes);
            let use_cached_fast_path = mesh.triangles().len() >= 64
                && cache_total_bytes <= available.saturating_sub(mesh_peak);

            if use_cached_fast_path {
                let mut transformed_vertices = Vec::with_capacity(mesh.vertices().len());
                for vertex in mesh.vertices() {
                    transformed_vertices.push(
                        transform
                            .transform_vertex(*vertex)
                            .map_err(|e| error("transform", e.to_string()))?,
                    );
                    result.stats.transformed_vertex_visits =
                        add(result.stats.transformed_vertex_visits, 2)?;
                }
                let transformed_tangents = if normal_mapped {
                    let uv_binding =
                        mesh_uvs.ok_or_else(|| error("tangent", "normal-mapped mesh lacks UVs"))?;
                    let mut tangents_vec = Vec::with_capacity(mesh.vertices().len());
                    for index in 0..mesh.vertices().len() {
                        let source = if let Some(skinned) = &skinned_tangents {
                            *skinned
                                .get(index)
                                .ok_or_else(|| error("tangent", "skinned tangent index missing"))?
                        } else {
                            uv_binding
                                .tangents
                                .get(index)
                                .ok_or_else(|| error("tangent", "triangle tangent index missing"))?
                                .map(f64::from)
                        };
                        tangents_vec.push(
                            transform
                                .transform_tangent(source)
                                .map_err(|e| error("tangent", e.to_string()))?,
                        );
                    }
                    Some(tangents_vec)
                } else {
                    None
                };
                // Validate all triangle indices, UV bounds, and tangent handedness up front.
                let vlen = transformed_vertices.len();
                let uv_slice = mesh_uvs.map(|b| b.uv.as_slice());
                for tri in mesh.triangles() {
                    for &idx in tri {
                        let i = idx as usize;
                        if i >= vlen {
                            return Err(error("mesh", "admitted triangle index missing"));
                        }
                        if let Some(uvs) = uv_slice
                            && i >= uvs.len()
                        {
                            return Err(error("UV bindings", "triangle UV index missing"));
                        }
                    }
                    if let Some(tans) = &transformed_tangents {
                        let h0 = tans[tri[0] as usize][3];
                        if h0 != tans[tri[1] as usize][3] || h0 != tans[tri[2] as usize][3] {
                            return Err(error(
                                "tangent",
                                "triangle has inconsistent deformed handedness",
                            ));
                        }
                    }
                }
                result.stats.transformed_vertex_visits = add(
                    result.stats.transformed_vertex_visits,
                    mul(mesh.triangles().len() as u64, 6)?,
                )?;
                let shadow_resolution = shadow_state.map(|(_, s)| s.resolution).unwrap_or(1);
                let state_size = state.size();
                let has_dof = state
                    .source()
                    .camera
                    .depth_of_field
                    .is_some_and(|l| !l.post_process);
                let has_env = state.source().environment_asset.is_some();
                let winding_reversed = transform.winding_reversed();
                let triangles = mesh.triangles();
                let tangents_ref = transformed_tangents.as_deref();

                let mut pass_outs: Vec<Option<&mut PreparedPass3d>> =
                    Vec::with_capacity(total_passes);
                if let Some(out) = output.as_deref_mut() {
                    for pass in out.passes.iter_mut().take(samples) {
                        pass_outs.push(Some(pass));
                    }
                    if total_passes > samples {
                        pass_outs.push(out.shadow_pass.as_mut());
                    }
                } else {
                    pass_outs.resize_with(total_passes, || None);
                }

                let mut fp_planes_outs: Vec<
                    Option<&mut Vec<crate::scene3d::texture_footprint::TextureFootprint3d>>,
                > = Vec::with_capacity(total_passes);
                let mut fp_map_outs: Vec<Option<&mut Vec<Option<u32>>>> =
                    Vec::with_capacity(total_passes);
                if let Some(sidecar) = footprints.as_deref_mut() {
                    for plane in sidecar.planes.iter_mut().take(samples) {
                        fp_planes_outs.push(Some(plane));
                    }
                    for map in sidecar.mapping.iter_mut().take(samples) {
                        fp_map_outs.push(Some(map));
                    }
                    if total_passes > samples {
                        fp_planes_outs.push(None);
                        fp_map_outs.push(None);
                    }
                } else {
                    fp_planes_outs.resize_with(total_passes, || None);
                    fp_map_outs.resize_with(total_passes, || None);
                }

                let mut tan_outs: Vec<Option<&mut Vec<[f32; 4]>>> =
                    Vec::with_capacity(total_passes);
                if let Some(sidecar) = tangents.as_deref_mut() {
                    for tp in sidecar.passes.iter_mut().take(samples) {
                        tan_outs.push(Some(tp));
                    }
                    if total_passes > samples {
                        tan_outs.push(None);
                    }
                } else {
                    tan_outs.resize_with(total_passes, || None);
                }

                let pass_results: Vec<Result<PassRunStats, PreparationError3d>> =
                    if total_passes > 1 && triangles.len() >= 128 {
                        std::thread::scope(|scope| {
                            let mut handles = Vec::with_capacity(total_passes);
                            for (pass_index, ((p_out, fp_p), (fp_m, t_out))) in pass_outs
                                .into_iter()
                                .zip(fp_planes_outs)
                                .zip(fp_map_outs.into_iter().zip(tan_outs))
                                .enumerate()
                            {
                                let tv = &transformed_vertices;
                                handles.push(scope.spawn(move || {
                                    run_object_pass::<N>(
                                        pass_index,
                                        samples,
                                        state_size,
                                        shadow_resolution,
                                        has_dof,
                                        has_env,
                                        lens_projection,
                                        triangles,
                                        tv,
                                        uv_slice,
                                        tangents_ref,
                                        winding_reversed,
                                        cull_back,
                                        prepared_material,
                                        textured,
                                        footprints_enabled,
                                        p_out,
                                        fp_p,
                                        fp_m,
                                        t_out,
                                    )
                                }));
                            }
                            handles
                                .into_iter()
                                .map(|h| {
                                    h.join().unwrap_or_else(|_| {
                                        Err(error("parallel", "pass worker panicked"))
                                    })
                                })
                                .collect()
                        })
                    } else {
                        pass_outs
                            .into_iter()
                            .zip(fp_planes_outs)
                            .zip(fp_map_outs.into_iter().zip(tan_outs))
                            .enumerate()
                            .map(|(pass_index, ((p_out, fp_p), (fp_m, t_out)))| {
                                run_object_pass::<N>(
                                    pass_index,
                                    samples,
                                    state_size,
                                    shadow_resolution,
                                    has_dof,
                                    has_env,
                                    lens_projection,
                                    triangles,
                                    &transformed_vertices,
                                    uv_slice,
                                    tangents_ref,
                                    winding_reversed,
                                    cull_back,
                                    prepared_material,
                                    textured,
                                    footprints_enabled,
                                    p_out,
                                    fp_p,
                                    fp_m,
                                    t_out,
                                )
                            })
                            .collect()
                    };

                for (pass_index, pass_res) in pass_results.into_iter().enumerate() {
                    let local = pass_res?;
                    result.passes[pass_index].vertices =
                        add(result.passes[pass_index].vertices, local.vertices)?;
                    result.passes[pass_index].footprint_planes = add(
                        result.passes[pass_index].footprint_planes,
                        local.footprint_planes,
                    )?;
                    result.stats.clipping_triangle_visits = add(
                        result.stats.clipping_triangle_visits,
                        local.clipping_triangle_visits,
                    )?;
                    result.stats.clipped_fan_visits =
                        add(result.stats.clipped_fan_visits, local.clipped_fan_visits)?;
                    result.stats.shadow_candidate_samples = add(
                        result.stats.shadow_candidate_samples,
                        local.shadow_candidate_samples,
                    )?;
                    result.stats.color_candidate_samples = add(
                        result.stats.color_candidate_samples,
                        local.color_candidate_samples,
                    )?;
                    result.stats.specular_environment_candidate_samples = add(
                        result.stats.specular_environment_candidate_samples,
                        local.specular_environment_candidate_samples,
                    )?;
                    result.stats.blend_candidate_samples = add(
                        result.stats.blend_candidate_samples,
                        local.blend_candidate_samples,
                    )?;
                }
                recompute_work(
                    &mut result.stats,
                    state.lights().len(),
                    shadow,
                    budget,
                    state.source().environment_asset.is_some(),
                )?;
            } else {
                for vertex in mesh.vertices() {
                    transform
                        .transform_vertex(*vertex)
                        .map_err(|e| error("transform", e.to_string()))?;
                    result.stats.transformed_vertex_visits =
                        add(result.stats.transformed_vertex_visits, 2)?;
                }
                for triangle in mesh.triangles() {
                    let mut transformed = [None; 3];
                    let mut triangle_uv = [[0.0_f32; 2]; 3];
                    let mut triangle_tangent = [[1.0_f64, 0.0, 0.0, 1.0]; 3];
                    if let Some(binding) = mesh_uvs {
                        for (uv, index) in triangle_uv.iter_mut().zip(triangle) {
                            *uv = *binding
                                .uv
                                .get(*index as usize)
                                .ok_or_else(|| error("UV bindings", "triangle UV index missing"))?;
                        }
                        if normal_mapped {
                            for (tangent, index) in triangle_tangent.iter_mut().zip(triangle) {
                                let source = if let Some(skinned) = &skinned_tangents {
                                    *skinned.get(*index as usize).ok_or_else(|| {
                                        error("tangent", "skinned tangent index missing")
                                    })?
                                } else {
                                    binding
                                        .tangents
                                        .get(*index as usize)
                                        .ok_or_else(|| {
                                            error("tangent", "triangle tangent index missing")
                                        })?
                                        .map(f64::from)
                                };
                                *tangent = transform
                                    .transform_tangent(source)
                                    .map_err(|e| error("tangent", e.to_string()))?;
                            }
                            // A folded skin must not interpolate opposite tangent-frame orientations.
                            if triangle_tangent[0][3] != triangle_tangent[1][3]
                                || triangle_tangent[0][3] != triangle_tangent[2][3]
                            {
                                return Err(error(
                                    "tangent",
                                    "triangle has inconsistent deformed handedness",
                                ));
                            }
                        }
                    }
                    for (out, index) in transformed.iter_mut().zip(triangle) {
                        let vertex = mesh
                            .vertices()
                            .get(*index as usize)
                            .ok_or_else(|| error("mesh", "admitted triangle index missing"))?;
                        *out = Some(
                            transform
                                .transform_vertex(*vertex)
                                .map_err(|e| error("transform", e.to_string()))?,
                        );
                    }
                    result.stats.transformed_vertex_visits =
                        add(result.stats.transformed_vertex_visits, 6)?;
                    let transformed = transformed
                        .map(|v| v.ok_or_else(|| error("transform", "missing triangle vertex")));
                    let [a, b, c] = transformed;
                    let transformed = [a?, b?, c?];
                    for pass_index in 0..total_passes {
                        let is_shadow = pass_index == samples;
                        let size = if is_shadow {
                            [shadow_state.map(|(_, s)| s.resolution).unwrap_or(1); 2]
                        } else {
                            state.size()
                        };
                        let jitter = if samples == 4
                            && !is_shadow
                            && !state
                                .source()
                                .camera
                                .depth_of_field
                                .is_some_and(|l| !l.post_process)
                        {
                            [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]][pass_index]
                        } else {
                            [0.5, 0.5]
                        };
                        let triangle = std::array::from_fn(|index| {
                            let mut vertex = transformed[index];
                            let mut clip = if is_shadow {
                                vertex.shadow_clip.unwrap_or([0.0, 0.0, 0.0, 1.0])
                            } else {
                                vertex.clip
                            };
                            if !is_shadow && let Some((lens, xscale, yscale)) = lens_projection {
                                // Off-axis perspective keeps the focus plane fixed, without toe-in.
                                let d = lens.aperture_radius * std::f64::consts::FRAC_1_SQRT_2;
                                let [lx, ly] =
                                    [[d, 0.0], [0.0, d], [-d, 0.0], [0.0, -d]][pass_index];
                                clip[0] += xscale * lx * (clip[3] / lens.focus_distance - 1.0);
                                clip[1] += yscale * ly * (clip[3] / lens.focus_distance - 1.0);
                                vertex.view_position[0] -= lx;
                                vertex.view_position[1] -= ly;
                            }
                            clip[0] += 2.0 * (0.5 - jitter[0]) / f64::from(size[0]) * clip[3];
                            clip[1] -= 2.0 * (0.5 - jitter[1]) / f64::from(size[1]) * clip[3];
                            clip_input::<N>(
                                vertex,
                                clip,
                                triangle_uv[index],
                                triangle_tangent[index],
                            )
                        });
                        result.stats.clipping_triangle_visits =
                            add(result.stats.clipping_triangle_visits, 2)?;
                        let polygon = clip_triangle(triangle)
                            .map_err(|e| error("clipping", e.to_string()))?;
                        result.stats.clipped_fan_visits = add(
                            result.stats.clipped_fan_visits,
                            mul(polygon.triangle_count() as u64, 2)?,
                        )?;
                        // A source plane is solved only if a camera fan actually survives admission.
                        let mut source_counted = false;
                        let mut plane_index = None;
                        for clipped in polygon.triangles() {
                            let packed = pack_triangle(clipped, size)?;
                            let Some(raster) = RasterTriangle3d::new(
                                packed.map(|v| v.raster_vertex()),
                                size,
                                transform.winding_reversed(),
                                cull_back,
                            )
                            .map_err(|e| error("raster admission", e.to_string()))?
                            else {
                                continue;
                            };
                            if is_shadow {
                                result.stats.shadow_candidate_samples = add(
                                    result.stats.shadow_candidate_samples,
                                    raster.candidate_samples(),
                                )?;
                            } else {
                                result.stats.color_candidate_samples = add(
                                    result.stats.color_candidate_samples,
                                    raster.candidate_samples(),
                                )?;
                                if state.source().environment_asset.is_some()
                                    && prepared_material.pbr.is_some()
                                {
                                    result.stats.specular_environment_candidate_samples = add(
                                        result.stats.specular_environment_candidate_samples,
                                        raster.covered_samples_upper_bound(),
                                    )?;
                                }
                                if prepared_material.alpha == SurfaceAlpha3d::Blend {
                                    result.stats.blend_candidate_samples = add(
                                        result.stats.blend_candidate_samples,
                                        raster.candidate_samples(),
                                    )?;
                                }
                            }
                            if footprints_enabled && !is_shadow {
                                if textured && !source_counted {
                                    result.passes[pass_index].footprint_planes =
                                        add(result.passes[pass_index].footprint_planes, 1)?;
                                    source_counted = true;
                                    if let Some(sidecar) = footprints.as_deref_mut() {
                                        let plane =
                                            crate::scene3d::texture_footprint::TextureFootprint3d::new(
                                                triangle.map(|v| v.clip),
                                                triangle_uv.map(|uv| uv.map(f64::from)),
                                                size,
                                            )
                                            .map_err(|e| {
                                                error(
                                                    "texture footprint",
                                                    format!("visible source plane: {e:?}"),
                                                )
                                            })?;
                                        let arena = &mut sidecar.planes[pass_index];
                                        if arena.len() == arena.capacity() {
                                            return Err(error(
                                                "emission",
                                                "footprint plane count exceeded reservation",
                                            ));
                                        }
                                        let index = u32::try_from(arena.len()).map_err(|_| {
                                            error("footprint", "plane index exceeds u32")
                                        })?;
                                        arena.push(plane);
                                        plane_index = Some(index);
                                    }
                                }
                                if let Some(sidecar) = footprints.as_deref_mut() {
                                    let map = &mut sidecar.mapping[pass_index];
                                    if map.len() == map.capacity() {
                                        return Err(error(
                                            "emission",
                                            "footprint map count exceeded reservation",
                                        ));
                                    }
                                    map.push(plane_index);
                                }
                            }
                            result.passes[pass_index].vertices =
                                add(result.passes[pass_index].vertices, 3)?;
                            if let Some(out) = output.as_deref_mut() {
                                if !is_shadow && let Some(sidecar) = tangents.as_deref_mut() {
                                    let target = &mut sidecar.passes[pass_index];
                                    if target
                                        .len()
                                        .checked_add(3)
                                        .is_none_or(|n| n > target.capacity())
                                    {
                                        return Err(error(
                                            "emission",
                                            "tangent count exceeded exact reservation",
                                        ));
                                    }
                                    for vertex in &clipped {
                                        let mut tangent = [0.0; 4];
                                        for (out, value) in
                                            tangent.iter_mut().zip(&vertex.attributes[16..20])
                                        {
                                            *out = bounded_f32(*value, 1.0, "view tangent")?;
                                        }
                                        target.push(tangent);
                                    }
                                }
                                let pass = out.pass_mut(pass_index)?;
                                if pass
                                    .vertices
                                    .len()
                                    .checked_add(3)
                                    .is_none_or(|n| n > pass.vertices.capacity())
                                {
                                    return Err(error(
                                        "emission",
                                        "vertex count exceeded exact reservation",
                                    ));
                                }
                                pass.vertices.extend_from_slice(&packed);
                            }
                        }
                        recompute_work(
                            &mut result.stats,
                            state.lights().len(),
                            shadow,
                            budget,
                            state.source().environment_asset.is_some(),
                        )?;
                    }
                }
            }
            for (index, start) in starts
                .into_iter()
                .enumerate()
                .take(samples + usize::from(shadow.is_some()))
            {
                let count = result.passes[index].vertices - start;
                if count == 0 {
                    continue;
                }
                result.passes[index].draws = add(result.passes[index].draws, 1)?;
                if let Some(out) = output.as_deref_mut() {
                    let pass = out.pass_mut(index)?;
                    if pass.draws.len() == pass.draws.capacity() {
                        return Err(error("emission", "draw count exceeded exact reservation"));
                    }
                    pass.draws.push(PreparedDraw3d {
                        object_id: u32::try_from(object.source_index)
                            .ok()
                            .and_then(|index| index.checked_add(1))
                            .ok_or_else(|| error("draw", "source object id exceeds u32"))?,
                        first_vertex: u32::try_from(start)
                            .map_err(|_| error("draw", "vertex offset exceeds u32"))?,
                        vertex_count: u32::try_from(count)
                            .map_err(|_| error("draw", "vertex count exceeds u32"))?,
                        material: prepared_material,
                        receives_shadow: object.receives_shadow,
                        winding_reversed: transform.winding_reversed(),
                        cull_back,
                    });
                    if index < samples
                        && let Some(slots) = draw_bindings.as_deref_mut()
                    {
                        let texture = bindings
                            .ok_or_else(|| error("emission", "missing UV binding source"))?
                            .all_material_bindings()
                            .position(|binding| binding.material == material.id);
                        let pass_slots = slots
                            .get_mut(index)
                            .ok_or_else(|| error("emission", "UV pass index out of range"))?;
                        if pass_slots.len() == pass_slots.capacity() {
                            return Err(error("emission", "UV draw count exceeded reservation"));
                        }
                        // Append only when a camera draw actually survives clipping and culling.
                        pass_slots.push(texture);
                    }
                }
            }
            recompute_work(
                &mut result.stats,
                state.lights().len(),
                shadow,
                budget,
                state.source().environment_asset.is_some(),
            )
        })();
        visit.map_err(|mut e| {
            e.object_index = Some(object_index);
            e
        })?;
    }
    Ok(result)
}

fn effective_digest(scene: &PreparedScene3d) -> blake3::Hash {
    fn floats(h: &mut blake3::Hasher, values: &[f32]) {
        for value in values {
            h.update(&canonical(*value).to_bits().to_le_bytes());
        }
    }
    fn integer(h: &mut blake3::Hasher, value: u64) {
        h.update(&value.to_le_bytes());
    }
    let mut h = blake3::Hasher::new();
    h.update(b"rve-native3d-canonical-geometry-with-object-id-v2");
    for value in scene.size {
        integer(&mut h, u64::from(value));
    }
    integer(&mut h, scene.samples.count());
    if scene.has_depth_of_field {
        // Keep the legacy digest byte-for-byte unchanged when no lens is authored.
        h.update(b"rve-thin-lens-fixed4-v1");
    }
    if let Some(dof) = scene.post_process_dof {
        h.update(b"rve-post-process-dof-v1");
        floats(&mut h, &dof);
    }
    if scene.outline_strength > 0.0 {
        h.update(b"rve-depth-outline-v1");
        floats(&mut h, &[scene.outline_strength]);
    }
    if let Some(atmo) = scene.atmosphere {
        h.update(b"rve-atmosphere-v1");
        floats(
            &mut h,
            &[
                atmo.fog_density,
                atmo.fog_start,
                atmo.near,
                atmo.far,
                atmo.fog_color_rgb[0],
                atmo.fog_color_rgb[1],
                atmo.fog_color_rgb[2],
                atmo.ground_reflection,
                atmo.ground_horizon,
                atmo.ssao_strength,
                atmo.ssao_radius,
            ],
        );
    }
    floats(&mut h, &scene.clear_linear_premultiplied);
    floats(&mut h, &scene.ambient_rgb);
    integer(&mut h, scene.lights.len() as u64);
    for light in &scene.lights {
        floats(&mut h, &light.view_direction);
        floats(&mut h, &light.linear_rgb);
        floats(&mut h, &[light.intensity]);
        if let Some(emitter) = light.emitter {
            // Old directional-only scenes retain their established digest.
            h.update(b"punctual-light-v1");
            floats(&mut h, &emitter.view_position);
            match emitter.range {
                Some(range) => {
                    h.update(b"r");
                    floats(&mut h, &[range]);
                }
                None => {
                    h.update(b"n");
                }
            }
            match emitter.cone_cosines {
                Some(cosines) => {
                    h.update(b"s");
                    floats(&mut h, &cosines);
                }
                None => {
                    h.update(b"p");
                }
            }
        }
    }
    integer(&mut h, u64::from(scene.shadow.is_some()));
    if let Some(shadow) = scene.shadow {
        integer(&mut h, u64::from(shadow.resolution));
        integer(&mut h, shadow.light_index as u64);
        integer(
            &mut h,
            match shadow.filter {
                ShadowFilter3d::One => 1,
                ShadowFilter3d::Pcf3x3 => 9,
            },
        );
        floats(&mut h, &[shadow.bias_ndc]);
    }
    for pass in scene.passes.iter().chain(scene.shadow_pass.iter()) {
        integer(&mut h, pass.vertices.len() as u64);
        integer(&mut h, pass.draws.len() as u64);
        for vertex in &pass.vertices {
            floats(&mut h, &vertex.clip);
            floats(&mut h, &vertex.view_position);
            floats(&mut h, &vertex.view_normal);
            floats(&mut h, &vertex.linear_vertex_rgba);
            floats(&mut h, &vertex.shadow_clip);
        }
        for draw in &pass.draws {
            // Cache identity includes provenance even if two draws look identical.
            integer(&mut h, u64::from(draw.object_id));
            integer(&mut h, u64::from(draw.first_vertex));
            integer(&mut h, u64::from(draw.vertex_count));
            integer(&mut h, u64::from(draw.receives_shadow));
            integer(&mut h, u64::from(draw.winding_reversed));
            integer(&mut h, u64::from(draw.cull_back));
            floats(&mut h, &draw.material.linear_base_rgba);
            floats(&mut h, &draw.material.specular_rgb);
            floats(&mut h, &[draw.material.diffuse, draw.material.shininess]);
            // Legacy material fingerprints remain unchanged when PBR is absent.
            if let Some(pbr) = draw.material.pbr {
                h.update(b"pbr-metallic-roughness-v1");
                floats(&mut h, &pbr);
                // Preserve existing zero-emission fingerprints and distinguish emitting draws.
                if draw.material.emissive_rgb != [0.0; 3] {
                    h.update(b"pbr-emissive-linear-v1");
                    floats(&mut h, &draw.material.emissive_rgb);
                }
                if draw.material.style != DEFAULT_STYLE_3D {
                    h.update(b"pbr-style-channels-v1");
                    floats(&mut h, &draw.material.style);
                }
                if draw.material.optics != DEFAULT_OPTICS_3D {
                    h.update(b"pbr-optics-glass-v1");
                    floats(&mut h, &draw.material.optics);
                }
            }
            match draw.material.alpha {
                SurfaceAlpha3d::Opaque => integer(&mut h, 0),
                SurfaceAlpha3d::Mask { cutoff } => {
                    integer(&mut h, 1);
                    floats(&mut h, &[cutoff]);
                }
                SurfaceAlpha3d::Blend => integer(&mut h, 2),
            }
        }
    }
    h.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_core::FrameSample;
    use rve_scene::{
        scene3d::{
            Axis3d, AxisTrack3d, Camera3d, DirectionalLight3d, Material3d, Mesh3d, MeshSource3d,
            Object3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d, Transform3d,
            TransformAnimation3d, Vertex3d,
        },
        scene3d_eval::sample_scene3d,
    };

    fn fixture() -> Scene3d {
        Scene3d {
            environment_asset: None,
            width: 8,
            height: 8,
            clear_rgba: [0.5, 0.0, 0.0, 0.5],
            samples: SpatialSamples3d::Center,
            meshes: vec![Mesh3d {
                id: "triangle".into(),
                source: MeshSource3d::Indexed {
                    vertices: [
                        ([-0.5, -0.5, -2.0], [1.0, 0.0, 0.0, 0.25]),
                        ([0.5, -0.5, -2.0], [0.0, 1.0, 0.0, 0.5]),
                        ([0.0, 0.5, -2.0], [0.0, 0.0, 1.0, 1.0]),
                    ]
                    .map(|(position, color)| Vertex3d {
                        position,
                        normal: [0.0, 0.0, 1.0],
                        color,
                    })
                    .to_vec(),
                    triangles: vec![[0, 1, 2]],
                },
            }],
            materials: vec![Material3d {
                pbr: None,
                id: "surface".into(),
                base_rgba: [0.5, 0.0, 0.0, 0.5],
                alpha: AlphaMode3d::Mask { cutoff: 0.125 },
                diffuse: 1.0,
                specular_rgb: [0.0; 3],
                shininess: 1.0,
                cull: CullMode3d::None,
            }],
            objects: vec![Object3d {
                id: "object".into(),
                mesh: "triangle".into(),
                material: "surface".into(),
                transform: Transform3d {
                    translation: [0.0; 3],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                },
                animations: TransformAnimation3d {
                    translation: vec![],
                    scale: vec![],
                    rotation: vec![],
                },
                casts_shadow: true,
                receives_shadow: true,
            }],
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
            ambient_rgb: [0.25; 3],
            lights: vec![],
        }
    }
    fn prepared(source: &Scene3d, frame: u64) -> PreparedScene3d {
        let state = sample_scene3d(
            source,
            FrameSample::integer(frame),
            20,
            &SourceLimits3d::default(),
            "native",
        )
        .unwrap();
        PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap()
    }
    #[test]
    fn lens_passes_keep_focus_geometry_fixed_and_move_nearer_geometry() {
        let mut source = fixture();
        source.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: 90.0,
        };
        source.camera.depth_of_field = Some(rve_scene::scene3d::DepthOfField3d {
            aperture_radius: 0.1,
            focus_distance: 2.0,
            post_process: false,
        });
        let focused = prepared(&source, 0);
        assert_eq!(focused.camera_passes().len(), 4);
        let d = (0.1 * std::f64::consts::FRAC_1_SQRT_2) as f32;
        for (pass, offset) in
            focused
                .camera_passes()
                .iter()
                .zip([[d, 0.0], [0.0, d], [-d, 0.0], [0.0, -d]])
        {
            assert_eq!(pass.lens_offset(), offset);
        }
        let first = focused.camera_passes()[0].vertices();
        assert!(!first.is_empty());
        for pass in focused.camera_passes().iter().skip(1) {
            assert_eq!(first.len(), pass.vertices().len());
            for (a, b) in first.iter().zip(pass.vertices()) {
                for (x, y) in a.clip.iter().zip(b.clip) {
                    assert!((*x - y).abs() < 1e-6);
                }
            }
        }
        source
            .camera
            .depth_of_field
            .as_mut()
            .unwrap()
            .focus_distance = 5.0;
        let near = prepared(&source, 0);
        let a = near.camera_passes()[0].vertices()[0].clip[0];
        let b = near.camera_passes()[2].vertices()[0].clip[0];
        assert!(a < b);
        assert_eq!(near.stats().native_sample_pixels, 8 * 8 * 4);
    }

    #[test]
    fn pbr_emissive_changes_prepared_identity_without_changing_zero_default() {
        let mut source = fixture();
        source.materials[0].pbr = Some(rve_scene::scene3d::PbrMaterial3d {
            normal_scale: 1.0,
            metallic: 0.4,
            roughness: 0.6,
            emissive_rgb: [0.0; 3],
            ..Default::default()
        });
        let black = prepared(&source, 0).digest();
        source.materials[0].pbr.as_mut().unwrap().emissive_rgb = [0.0, 0.5, 0.0];
        let emitting = prepared(&source, 0).digest();
        assert_ne!(black, emitting);
        source.materials[0].pbr.as_mut().unwrap().emissive_rgb = [0.0; 3];
        assert_eq!(black, prepared(&source, 0).digest());
    }

    fn add_shadow(source: &mut Scene3d) {
        source.lights.push(DirectionalLight3d {
            position_tracks: vec![],
            emitter: None,
            id: "light".into(),
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: vec![],
            linear_rgb: [1.0, 0.5, 0.25],
            intensity: 2.0,
            intensity_keys: vec![],
            shadow: Shadow3d::Orthographic {
                origin: [0.0; 3],
                origin_translation_tracks: vec![],
                vertical_span: 2.0,
                near: 1.0,
                far: 9.0,
                resolution: 8,
                bias_ndc: 0.0,
                filter: ShadowFilter3d::Pcf3x3,
            },
        });
    }

    #[test]
    fn animated_emitter_uses_fractional_pose_and_changes_prepared_digest() {
        use rve_animation::{Easing, Keyframe};
        use rve_scene::scene3d::PunctualEmitter3d;

        let mut source = fixture();
        source.camera.pose.translation = [0.25, 0.5, 1.0];
        source.lights.push(DirectionalLight3d {
            id: "moving-light".into(),
            emitter: Some(PunctualEmitter3d::Point {
                position: [-1.0, 0.0, 2.0],
                range: None,
            }),
            position_tracks: vec![AxisTrack3d {
                axis: Axis3d::X,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        value: -1.0,
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: 2,
                        value: 1.0,
                        easing: Easing::Linear,
                    },
                ],
            }],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: vec![],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            intensity_keys: vec![],
            shadow: Shadow3d::None {},
        });
        let sample = FrameSample::new(0, 1, 2).unwrap();
        let state =
            sample_scene3d(&source, sample, 20, &SourceLimits3d::default(), "native").unwrap();
        let animated = PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap();
        // The camera offset is applied after evaluating the interpolated world position.
        assert_eq!(
            animated.lights()[0].emitter.unwrap().view_position,
            [-0.75, -0.5, 1.0]
        );

        source.lights[0].position_tracks.clear();
        source.lights[0].emitter = Some(PunctualEmitter3d::Point {
            position: [-0.5, 0.0, 2.0],
            range: None,
        });
        let reference = prepared(&source, 0);
        assert_eq!(animated.digest(), reference.digest());
        source.lights[0].emitter = Some(PunctualEmitter3d::Point {
            position: [0.5, 0.0, 2.0],
            range: None,
        });
        assert_ne!(animated.digest(), prepared(&source, 0).digest());
    }

    #[test]
    fn canonical_vertex_layout_and_known_triangle_keep_independent_depth_and_attributes() {
        assert_eq!(size_of::<PreparedVertex3d>(), 80);
        let plan = prepared(&fixture(), 0);
        let pass = &plan.camera_passes()[0];
        assert_eq!(pass.vertices().len(), 3);
        assert_eq!(pass.draws().len(), 1);
        assert_eq!(
            (pass.draws()[0].first_vertex, pass.draws()[0].vertex_count),
            (0, 3)
        );
        let first = pass.vertices()[0];
        assert_eq!(first.clip, [-0.5, -0.5, 0.125, 1.0]);
        assert_eq!(first.view_position, [-0.5, -0.5, -2.0, 0.0]);
        assert_eq!(first.view_normal, [0.0, 0.0, 1.0, 0.0]);
        let raster = first.raster_vertex();
        assert_eq!(&raster.attributes[..3], &first.view_position[..3]);
        assert_eq!(&raster.attributes[3..6], &first.view_normal[..3]);
        assert_eq!(&raster.attributes[6..10], &first.linear_vertex_rgba);
        assert_eq!(&raster.attributes[10..], &first.shadow_clip);
        assert_eq!(plan.stats().generated_vertex_visits, 6);
        assert_eq!(plan.stats().generated_triangle_visits, 2);
        assert_eq!(plan.stats().transformed_vertex_visits, 12);
        assert_eq!(plan.stats().native_sample_pixels, 64);
    }

    #[test]
    fn fixed_four_has_declared_preclip_quarter_jitter_and_four_execution_charges() {
        let mut source = fixture();
        source.samples = SpatialSamples3d::Fixed4;
        let plan = prepared(&source, 0);
        assert_eq!(plan.camera_passes().len(), 4);
        for (pass, [dx, dy]) in plan.camera_passes().iter().zip([
            [0.0625, -0.0625],
            [-0.0625, -0.0625],
            [0.0625, 0.0625],
            [-0.0625, 0.0625],
        ]) {
            assert_eq!(pass.vertices()[0].clip, [-0.5 + dx, -0.5 + dy, 0.125, 1.0]);
        }
        assert_eq!(plan.stats().native_sample_pixels, 256);
        assert_eq!(plan.stats().clipping_triangle_visits, 8);
    }

    #[test]
    fn source_rgb_is_decoded_once_and_clear_is_premultiplied_without_touching_alpha() {
        let plan = prepared(&fixture(), 0);
        // IEC sRGB 0.5 decodes to approximately 0.21404114, independently tabulated here.
        assert!(
            (plan.camera_passes()[0].draws()[0].material.linear_base_rgba[0] - 0.214_041_14).abs()
                < 1.0e-7
        );
        assert!((plan.clear_linear_premultiplied()[0] - 0.107_020_57).abs() < 1.0e-7);
        assert_eq!(plan.clear_linear_premultiplied()[3], 0.5);
        assert_eq!(
            plan.camera_passes()[0].vertices()[0].linear_vertex_rgba,
            [1.0, 0.0, 0.0, 0.25]
        );
    }

    #[test]
    fn actual_shadow_geometry_uses_shared_pose_and_caster_flag() {
        let mut source = fixture();
        add_shadow(&mut source);
        let plan = prepared(&source, 0);
        let shadow = plan.shadow().unwrap();
        assert_eq!(
            (shadow.resolution, shadow.light_index, shadow.filter),
            (8, 0, ShadowFilter3d::Pcf3x3)
        );
        assert_eq!(plan.lights()[0].view_direction, [0.0, 0.0, 1.0]);
        assert_eq!(plan.lights()[0].intensity, 2.0);
        assert_eq!(plan.shadow_pass().unwrap().vertices().len(), 3);
        assert_eq!(
            plan.shadow_pass().unwrap().vertices()[0].clip,
            plan.camera_passes()[0].vertices()[0].clip
        );
        assert_eq!(plan.stats().shadow_texels, 64);
        assert!(plan.stats().shadow_candidate_samples > 0);
        source.objects[0].casts_shadow = false;
        let no_caster = prepared(&source, 0);
        assert!(no_caster.shadow_pass().unwrap().vertices().is_empty());
        assert_eq!(no_caster.stats().shadow_candidate_samples, 0);
        assert_ne!(plan.digest(), no_caster.digest());
    }

    #[test]
    fn count_then_emission_admits_exact_actual_peak_and_work_but_rejects_minus_one() {
        let source = fixture();
        let state = sample_scene3d(
            &source,
            FrameSample::integer(0),
            20,
            &SourceLimits3d::default(),
            "native",
        )
        .unwrap();
        let plan = PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap();
        assert!(plan.peak_preparation_bytes() > plan.retained_bytes());
        let exact = PreparationBudget3d {
            remaining_bytes: plan.peak_preparation_bytes(),
            remaining_model_work: plan.stats().model_work,
        };
        assert!(PreparedScene3d::prepare(&state, exact).is_ok());
        assert!(
            PreparedScene3d::prepare(
                &state,
                PreparationBudget3d {
                    remaining_bytes: exact.remaining_bytes - 1,
                    ..exact
                }
            )
            .is_err()
        );
        assert!(
            PreparedScene3d::prepare(
                &state,
                PreparationBudget3d {
                    remaining_model_work: exact.remaining_model_work - 1,
                    ..exact
                }
            )
            .is_err()
        );
        assert!(
            PreparedScene3d::prepare(
                &state,
                PreparationBudget3d {
                    remaining_bytes: 0,
                    remaining_model_work: u64::MAX
                }
            )
            .is_err()
        );
    }

    #[test]
    fn held_clock_and_unused_source_declarations_do_not_split_effective_identity() {
        let source = fixture();
        let first = prepared(&source, 0);
        assert_eq!(first.digest(), prepared(&source, 19).digest());
        let mut edited = source;
        edited.objects[0].id = "renamed-diagnostic-id".into();
        edited.meshes.push(Mesh3d {
            id: "unused".into(),
            source: MeshSource3d::Box { size: [100.0; 3] },
        });
        assert_eq!(first.digest(), prepared(&edited, 0).digest());
        edited.materials[0].base_rgba[0] = 0.25;
        assert_ne!(first.digest(), prepared(&edited, 0).digest());
    }

    #[test]
    fn future_keys_and_signed_zero_do_not_split_the_current_effective_plan() {
        let source = fixture();
        let baseline = prepared(&source, 0).digest();
        let mut source = source;
        source.objects[0].animations.translation.push(AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![
                rve_animation::Keyframe {
                    frame: 0,
                    value: -0.0,
                    easing: rve_animation::Easing::Linear,
                },
                rve_animation::Keyframe {
                    frame: 10,
                    value: 2.0,
                    easing: rve_animation::Easing::Linear,
                },
            ],
        });
        source.clear_rgba[1] = -0.0;
        source.ambient_rgb[1] = -0.0;
        let mut baseline_source = fixture();
        baseline_source.ambient_rgb[1] = 0.0;
        assert_eq!(
            prepared(&source, 0).digest(),
            prepared(&baseline_source, 0).digest()
        );
        source.ambient_rgb[1] = 0.25;
        assert_eq!(prepared(&source, 0).digest(), baseline);
        source.objects[0].animations.translation[0].keyframes[1].value = 4.0;
        assert_eq!(prepared(&source, 0).digest(), baseline);
    }

    #[test]
    fn near_crossing_is_clipped_to_real_fans_before_division() {
        let mut source = fixture();
        if let MeshSource3d::Indexed { vertices, .. } = &mut source.meshes[0].source {
            vertices[0].position[2] = -0.5;
        }
        let plan = prepared(&source, 0);
        let pass = &plan.camera_passes()[0];
        assert_eq!(pass.vertices().len(), 6);
        assert_eq!(pass.draws()[0].vertex_count, 6);
        assert!(
            pass.vertices()
                .iter()
                .all(|v| v.clip[2] >= 0.0 && v.clip[2] <= v.clip[3])
        );
        assert!(pass.vertices().iter().any(|v| v.clip[2] == 0.0));
    }

    #[test]
    fn canonical_range_and_projection_error_gate_reject_erased_w_without_repair() {
        let base = ClipVertex {
            clip: [0.0, 0.0, 0.0, 1.0],
            attributes: [0.0; ATTRIBUTE_COUNT],
        };
        let mut triangle = [base; 3];
        triangle[0].clip = [0.0, 0.0, 0.0, 1.0e-20];
        assert!(pack_triangle(triangle, [8, 8]).is_err());
        triangle = [base; 3];
        triangle[0].attributes[0] = f64::from(MAX_COMPONENT) * 2.0;
        assert!(pack_triangle(triangle, [8, 8]).is_err());
        triangle = [base; 3];
        triangle[0].attributes[6] = -0.25;
        assert!(pack_triangle(triangle, [8, 8]).is_err());
    }
}
