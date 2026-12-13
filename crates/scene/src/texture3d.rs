//! Source bindings for Scene23 native opaque-texture content.
// Rendering requires a backend that explicitly supports the textured variant.

use crate::{
    Asset, AssetKind,
    scene3d::{AlphaMode3d, MeshSource3d, Scene3d},
};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use std::{fmt, mem::size_of};

pub const MAX_TEXTURE_BINDINGS_3D: usize = 128;
pub const MAX_TEXTURE_UVS_3D: usize = 131_072;
pub const MAX_TEXTURE_UV_COMPONENT_3D: f32 = 1_048_576.0;
pub const MAX_TEXTURE_BINDING_BYTES_3D: u64 = 16 * 1_048_576;

fn uv_schema(_: &mut SchemaGenerator) -> Schema {
    // Clamp is applied by the sampler after interpolation, not to authored vertices.
    schemars::json_schema!({
        "type":"array", "minItems":1, "maxItems":131072,
        "items": {"type":"array", "minItems":2, "maxItems":2,
            "items":{"type":"number", "minimum":-1048576, "maximum":1048576}}
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeshUvBinding3d {
    #[schemars(length(min = 1, max = 128))]
    /// ID of the mesh receiving UV coordinates.
    pub mesh: String,
    #[schemars(schema_with = "uv_schema")]
    /// UV coordinates indexed by mesh vertex.
    pub uv: Vec<[f32; 2]>,
    // glTF tangent handedness is carried in the fourth component.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 131072))]
    /// Per-vertex tangent vectors with handedness in the fourth component.
    pub tangents: Vec<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialTextureBinding3d {
    #[schemars(length(min = 1, max = 128))]
    /// ID of the material receiving the texture.
    pub material: String,
    #[schemars(length(min = 1, max = 128))]
    /// ID of the declared PNG texture asset.
    pub asset: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextureBindings3d {
    #[schemars(length(max = 128))]
    /// UV and optional tangent data for meshes.
    pub mesh_uvs: Vec<MeshUvBinding3d>,
    #[schemars(length(max = 128))]
    /// Base-colour texture bindings by material.
    pub materials: Vec<MaterialTextureBinding3d>,
    /// Linear packed data, using green for roughness and blue for metallic.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 128))]
    pub metallic_roughness: Vec<MaterialTextureBinding3d>,
    /// sRGB emissive color multiplied by the material's linear emission factor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 128))]
    pub emissive: Vec<MaterialTextureBinding3d>,
    // Normal RGB is linear data and does not use PNG alpha.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 128))]
    /// Linear normal map bindings by material.
    pub normal_maps: Vec<MaterialTextureBinding3d>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureBindingError3d {
    pub field: &'static str,
    pub message: &'static str,
}

impl fmt::Display for TextureBindingError3d {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "native texture {}: {}", self.field, self.message)
    }
}
impl std::error::Error for TextureBindingError3d {}

fn error(field: &'static str, message: &'static str) -> TextureBindingError3d {
    TextureBindingError3d { field, message }
}

fn checked_add(total: &mut u64, bytes: usize) -> Result<(), TextureBindingError3d> {
    *total = total
        .checked_add(u64::try_from(bytes).map_err(|_| error("budget", "size overflow"))?)
        .ok_or_else(|| error("budget", "size overflow"))?;
    Ok(())
}

fn checked_capacity<T>(capacity: usize) -> Result<usize, TextureBindingError3d> {
    capacity
        .checked_mul(size_of::<T>())
        .ok_or_else(|| error("budget", "capacity overflow"))
}

fn check_id(id: &str, field: &'static str) -> Result<(), TextureBindingError3d> {
    if id.is_empty() || id.len() > 128 {
        return Err(error(field, "ID length must be 1..=128 bytes"));
    }
    Ok(())
}

impl TextureBindings3d {
    // Resource slots share this ordering in preparation, CPU and GPU paths.
    pub fn material_binding_count(&self) -> usize {
        self.materials.len()
            + self.metallic_roughness.len()
            + self.emissive.len()
            + self.normal_maps.len()
    }

    pub fn is_linear_data_slot(&self, index: usize) -> bool {
        let data_start = self.materials.len();
        let emissive_start = data_start + self.metallic_roughness.len();
        let normal_start = emissive_start + self.emissive.len();
        (data_start..emissive_start).contains(&index)
            || (normal_start..self.material_binding_count()).contains(&index)
    }

    pub fn is_emissive_slot(&self, index: usize) -> bool {
        let start = self.materials.len() + self.metallic_roughness.len();
        (start..start + self.emissive.len()).contains(&index)
    }

    /// Traverse base color, packed data, emissive, then normal bindings.
    pub fn all_material_bindings(&self) -> impl Iterator<Item = &MaterialTextureBinding3d> {
        self.materials
            .iter()
            .chain(self.metallic_roughness.iter())
            .chain(self.emissive.iter())
            .chain(self.normal_maps.iter())
    }

    /// Validate bindings against already validated scene declarations.
    ///
    /// This checks declaration relationships, not PNG bytes or texture opacity.
    /// The byte budget covers this owner, string capacities and vector capacities;
    /// it excludes allocator overhead and other scene, captured-input and GPU storage.
    /// It is not a pre-deserialization or transient-allocation limit.
    /// The returned capacity-based receipt must be charged to the shared scene budget.
    pub fn validate(
        &self,
        scene: &Scene3d,
        assets: &[Asset],
        max_owned_bytes: u64,
    ) -> Result<u64, TextureBindingError3d> {
        // Bound every collection visited before resolving IDs with allocation-free scans.
        if self.mesh_uvs.len() > MAX_TEXTURE_BINDINGS_3D
            || self.materials.len() > MAX_TEXTURE_BINDINGS_3D
            || self.metallic_roughness.len() > MAX_TEXTURE_BINDINGS_3D
            || self.emissive.len() > MAX_TEXTURE_BINDINGS_3D
            || self.normal_maps.len() > MAX_TEXTURE_BINDINGS_3D
            || scene.meshes.len() > MAX_TEXTURE_BINDINGS_3D
            || scene.materials.len() > MAX_TEXTURE_BINDINGS_3D
            || scene.objects.len() > MAX_TEXTURE_BINDINGS_3D
            || assets.len() > 256
        {
            return Err(error("bindings", "collection count limit exceeded"));
        }
        let mut owned_bytes = size_of::<Self>() as u64;
        checked_add(
            &mut owned_bytes,
            checked_capacity::<MeshUvBinding3d>(self.mesh_uvs.capacity())?,
        )?;
        checked_add(
            &mut owned_bytes,
            checked_capacity::<MaterialTextureBinding3d>(self.materials.capacity())?,
        )?;
        checked_add(
            &mut owned_bytes,
            checked_capacity::<MaterialTextureBinding3d>(self.metallic_roughness.capacity())?,
        )?;
        checked_add(
            &mut owned_bytes,
            checked_capacity::<MaterialTextureBinding3d>(self.emissive.capacity())?,
        )?;
        checked_add(
            &mut owned_bytes,
            checked_capacity::<MaterialTextureBinding3d>(self.normal_maps.capacity())?,
        )?;
        let mut uv_count = 0usize;
        for binding in &self.mesh_uvs {
            checked_add(&mut owned_bytes, binding.mesh.capacity())?;
            checked_add(
                &mut owned_bytes,
                checked_capacity::<[f32; 2]>(binding.uv.capacity())?,
            )?;
            checked_add(
                &mut owned_bytes,
                checked_capacity::<[f32; 4]>(binding.tangents.capacity())?,
            )?;
            uv_count = uv_count
                .checked_add(binding.uv.len())
                .ok_or_else(|| error("uv", "count overflow"))?;
            if uv_count > MAX_TEXTURE_UVS_3D {
                return Err(error("uv", "aggregate coordinate count limit exceeded"));
            }
        }
        for binding in self.all_material_bindings() {
            checked_add(&mut owned_bytes, binding.material.capacity())?;
            checked_add(&mut owned_bytes, binding.asset.capacity())?;
        }
        if owned_bytes > max_owned_bytes.min(MAX_TEXTURE_BINDING_BYTES_3D) {
            return Err(error("budget", "owned-byte limit exceeded"));
        }

        for (index, binding) in self.mesh_uvs.iter().enumerate() {
            check_id(&binding.mesh, "mesh")?;
            if self.mesh_uvs[..index]
                .iter()
                .any(|other| other.mesh == binding.mesh)
            {
                return Err(error("mesh", "duplicate mesh UV binding"));
            }
            let mut matches = scene.meshes.iter().filter(|mesh| mesh.id == binding.mesh);
            let mesh = matches
                .next()
                .ok_or_else(|| error("mesh", "unknown mesh ID"))?;
            if matches.next().is_some() {
                return Err(error("mesh", "ambiguous mesh ID"));
            }
            let (vertices, triangles) = match &mesh.source {
                MeshSource3d::Indexed {
                    vertices,
                    triangles,
                }
                | MeshSource3d::SkinnedIndexed {
                    vertices,
                    triangles,
                    ..
                } => (vertices, triangles),
                _ => {
                    return Err(error(
                        "mesh",
                        "UVs require indexed or skinned indexed geometry",
                    ));
                }
            };
            if vertices.is_empty() || binding.uv.len() != vertices.len() {
                return Err(error(
                    "uv",
                    "coordinate count must equal nonempty mesh vertex count",
                ));
            }
            if binding.uv.iter().flatten().any(|component| {
                !component.is_finite() || component.abs() > MAX_TEXTURE_UV_COMPONENT_3D
            }) {
                return Err(error("uv", "coordinates must be finite and within bounds"));
            }
            if !binding.tangents.is_empty() {
                if binding.tangents.len() != vertices.len() {
                    return Err(error(
                        "tangents",
                        "tangent count must equal mesh vertex count",
                    ));
                }
                for (tangent, vertex) in binding.tangents.iter().zip(vertices) {
                    if tangent[..3].iter().any(|component| {
                        !component.is_finite() || component.abs() > MAX_TEXTURE_UV_COMPONENT_3D
                    }) || !matches!(tangent[3], -1.0 | 1.0)
                    {
                        return Err(error(
                            "tangents",
                            "tangents must be finite with handedness -1 or 1",
                        ));
                    }
                    let normal_scale = vertex
                        .normal
                        .iter()
                        .map(|value| value.abs())
                        .fold(0.0, f64::max);
                    if vertex.normal.iter().any(|value| !value.is_finite())
                        || !normal_scale.is_finite()
                        || normal_scale == 0.0
                    {
                        return Err(error("tangents", "normal must be finite and nonzero"));
                    }
                    let [x, y, z] = vertex.normal.map(|value| value / normal_scale);
                    let [tx, ty, tz, _] = tangent.map(f64::from);
                    // A parallel normal and tangent cannot define a tangent frame.
                    if [y * tz - z * ty, z * tx - x * tz, x * ty - y * tx]
                        .iter()
                        .all(|component| *component == 0.0)
                    {
                        return Err(error(
                            "tangents",
                            "tangent must be nonzero and nonparallel to normal",
                        ));
                    }
                }
                // Opposite UV orientations meet at a split vertex, never inside one triangle.
                for triangle in triangles {
                    let signs =
                        triangle.map(|index| binding.tangents.get(index as usize).map(|t| t[3]));
                    if signs[0].is_none() || signs[0] != signs[1] || signs[0] != signs[2] {
                        return Err(error("tangents", "triangle requires one shared handedness"));
                    }
                }
            }
        }
        // Roles can share a material and PNG, while each role admits only one binding.
        for (bindings, requires_pbr) in [
            (&self.materials, false),
            (&self.metallic_roughness, true),
            (&self.emissive, true),
            (&self.normal_maps, true),
        ] {
            for (index, binding) in bindings.iter().enumerate() {
                check_id(&binding.material, "material")?;
                check_id(&binding.asset, "asset")?;
                if bindings[..index]
                    .iter()
                    .any(|other| other.material == binding.material)
                {
                    return Err(error("material", "duplicate material texture binding"));
                }
                let mut materials = scene
                    .materials
                    .iter()
                    .filter(|material| material.id == binding.material);
                let material = materials
                    .next()
                    .ok_or_else(|| error("material", "unknown material ID"))?;
                if materials.next().is_some() {
                    return Err(error("material", "ambiguous material ID"));
                }
                if !matches!(material.alpha, AlphaMode3d::Opaque {}) {
                    return Err(error("material", "textured material must be opaque"));
                }
                if requires_pbr && material.pbr.is_none() {
                    return Err(error("material", "material texture role requires PBR"));
                }
                let mut matched_assets = assets.iter().filter(|asset| asset.id == binding.asset);
                let asset = matched_assets
                    .next()
                    .ok_or_else(|| error("asset", "unknown asset ID"))?;
                if matched_assets.next().is_some() {
                    return Err(error("asset", "ambiguous asset ID"));
                }
                if asset.kind != AssetKind::Png {
                    return Err(error("asset", "texture asset must be PNG"));
                }
            }
        }
        for object in &scene.objects {
            if self
                .all_material_bindings()
                .any(|binding| binding.material == object.material)
                && !self
                    .mesh_uvs
                    .iter()
                    .any(|binding| binding.mesh == object.mesh)
            {
                return Err(error(
                    "object",
                    "textured object requires a UV binding for its mesh",
                ));
            }
            if self
                .normal_maps
                .iter()
                .any(|binding| binding.material == object.material)
                && !self
                    .mesh_uvs
                    .iter()
                    .any(|binding| binding.mesh == object.mesh && !binding.tangents.is_empty())
            {
                return Err(error(
                    "object",
                    "normal-mapped object requires mesh tangents",
                ));
            }
        }
        Ok(owned_bytes)
    }
}
