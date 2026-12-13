//! Native mesh-scene data and source admission, independent of evaluation and raster preparation.
// No published Content variant uses this vocabulary until the native renderer is integrated.
// All meaningful authored fields are required. Existing scalar Keyframe easing keeps its own default.
use rve_animation::{Easing, Keyframe};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const QUATERNION_UNIT_TOLERANCE: f64 = 1.0e-6;

fn positive_number(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"number","exclusiveMinimum":0.0})
}
fn fov_number(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"number","exclusiveMinimum":0.0,"exclusiveMaximum":180.0})
}
fn rgba_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"array","minItems":4,"maxItems":4,
        "items":{"type":"number","minimum":0.0,"maximum":1.0}})
}
fn rgb_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"array","minItems":3,"maxItems":3,
        "items":{"type":"number","minimum":0.0,"maximum":1.0}})
}
fn positive_pair_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"array","minItems":2,"maxItems":2,
        "items":{"type":"number","exclusiveMinimum":0.0}})
}
fn positive_triple_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"array","minItems":3,"maxItems":3,
        "items":{"type":"number","exclusiveMinimum":0.0}})
}
fn scale_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"array","minItems":3,"maxItems":3,
        "items":{"type":"number","not":{"const":0.0}}})
}
fn rotation_easing_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // Expose the bounded quaternion subset without widening the existing scalar easing grammar.
    schemars::json_schema!({"oneOf":[
        {"type":"object","required":["type"],"properties":{"type":{"const":"linear"}},"additionalProperties":false},
        {"type":"object","required":["type"],"properties":{"type":{"const":"step"}},"additionalProperties":false},
        {"type":"object","required":["type","x1","y1","x2","y2"],
         "properties":{"type":{"const":"cubic_bezier"},
           "x1":{"type":"number","minimum":0.0,"maximum":1.0,"description":"First Bézier control point x coordinate."},
           "y1":{"type":"number","minimum":0.0,"maximum":1.0,"description":"First Bézier control point y coordinate."},
           "x2":{"type":"number","minimum":0.0,"maximum":1.0,"description":"Second Bézier control point x coordinate."},
           "y2":{"type":"number","minimum":0.0,"maximum":1.0,"description":"Second Bézier control point y coordinate."}},"additionalProperties":false}
    ]})
}
fn intensity_keys_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // Reuse the complete existing Keyframe grammar while narrowing only this channel's value domain.
    let keyframe = generator.subschema_for::<Keyframe>();
    schemars::json_schema!({"type":"array","maxItems":4096,
        "items":{"allOf":[keyframe,{"properties":{"value":{"type":"number","minimum":0.0,"maximum":64.0,"description":"Light intensity multiplier at the key frame."}}}]}})
}

/// A captured self-contained model, resolved into native geometry by the project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scene3dAsset {
    #[schemars(length(min = 1, max = 128))]
    /// ID of the declared GLB model asset.
    pub asset: String,
    #[schemars(range(min = 1, max = 4096))]
    /// Viewport width in layer-local pixels.
    pub width: u32,
    #[schemars(range(min = 1, max = 4096))]
    /// Viewport height in layer-local pixels.
    pub height: u32,
    // Encoded-sRGB straight RGBA is the same contract as an embedded viewport.
    #[schemars(schema_with = "rgba_schema")]
    /// Encoded-sRGB straight-alpha viewport clear colour.
    pub clear_rgba: [f32; 4],
    #[serde(default, skip_serializing_if = "is_false")]
    /// Use the model metallic-roughness material path.
    pub pbr: bool,
    // Authored source lights are opt-in so existing model imports retain their lighting.
    #[serde(default, skip_serializing_if = "is_false")]
    /// Enable punctual lights authored in the model.
    pub scene_lights: bool,
    // Animation is opt-in; omitting it retains the original static model contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional animation clip index in the model.
    pub animation: Option<u32>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Scene3dAsset {
    pub fn validate_source(&self, limits: &SourceLimits3d, path: &str) -> Result3d<()> {
        limits.validate(&format!("{path}.$source_limits"))?;
        id3d(&self.asset, &format!("{path}.asset"))?;
        require3d(
            self.width > 0
                && self.height > 0
                && self.width <= limits.max_viewport_axis
                && self.height <= limits.max_viewport_axis
                && u64::from(self.width) * u64::from(self.height) <= limits.max_native_pixels,
            &format!("{path}.size"),
            "native viewport dimensions exceed source limits",
        )?;
        color3d(&self.clear_rgba, &format!("{path}.clear_rgba"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scene3d {
    // Captured HDR environment asset; omission retains the previous lighting model.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_environment_asset"
    )]
    #[schemars(with = "String")]
    /// Optional HDR asset for environment illumination.
    pub environment_asset: Option<String>,
    #[schemars(range(min = 1, max = 4096))]
    /// Viewport width in layer-local pixels.
    pub width: u32,
    #[schemars(range(min = 1, max = 4096))]
    /// Viewport height in layer-local pixels.
    pub height: u32,
    // Authored encoded-sRGB straight RGBA; preparation decodes and premultiplies it once.
    #[schemars(schema_with = "rgba_schema")]
    /// Encoded-sRGB straight-alpha viewport clear colour.
    pub clear_rgba: [f32; 4],
    /// Spatial antialiasing sample pattern.
    pub samples: SpatialSamples3d,
    #[schemars(length(max = 128))]
    /// Named 3D mesh definitions.
    pub meshes: Vec<Mesh3d>,
    #[schemars(length(max = 128))]
    /// Named material definitions.
    pub materials: Vec<Material3d>,
    #[schemars(length(max = 128))]
    /// Objects referencing meshes and materials.
    pub objects: Vec<Object3d>,
    /// Camera used for this viewport.
    pub camera: Camera3d,
    #[schemars(schema_with = "rgb_schema")]
    /// Ambient illumination as linear RGB intensities.
    pub ambient_rgb: [f32; 3],
    #[schemars(length(max = 8))]
    /// Lights illuminating objects.
    pub lights: Vec<DirectionalLight3d>,
}

// Fixed4 means four declared single-sample passes, not implicit hardware MSAA.
fn deserialize_environment_asset<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpatialSamples3d {
    Center,
    Fixed4,
}
impl SpatialSamples3d {
    pub const fn count(self) -> u64 {
        match self {
            Self::Center => 1,
            Self::Fixed4 => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mesh3d {
    #[schemars(length(min = 1, max = 128))]
    /// Mesh identifier referenced by objects.
    pub id: String,
    /// Procedural or indexed mesh geometry.
    pub source: MeshSource3d,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MeshSource3d {
    Box {
        #[schemars(schema_with = "positive_triple_schema")]
        /// Box width, height and depth in mesh-local units.
        size: [f64; 3],
    },
    // The plane lies in local XZ with its authored front normal along +Y.
    Plane {
        #[schemars(schema_with = "positive_pair_schema")]
        /// Plane width and depth in mesh-local units.
        size: [f64; 2],
    },
    UvSphere {
        #[schemars(schema_with = "positive_number")]
        /// Sphere radius in mesh-local units.
        radius: f64,
        #[schemars(range(min = 3, max = 512))]
        /// Number of divisions around the sphere's vertical axis.
        longitudes: u32,
        #[schemars(range(min = 2, max = 256))]
        /// Number of divisions from pole to pole.
        latitudes: u32,
    },
    /// Right circular cylinder, frustum, or cone along local Y.
    Cylinder {
        #[schemars(range(min = 0))]
        /// Top cap radius in mesh-local units (zero produces a cone apex).
        radius_top: f64,
        #[schemars(range(min = 0))]
        /// Bottom cap radius in mesh-local units (zero produces an inverted cone apex).
        radius_bottom: f64,
        #[schemars(schema_with = "positive_number")]
        /// Total height along local Y in mesh-local units.
        height: f64,
        #[schemars(range(min = 3, max = 256))]
        /// Number of radial segments around the vertical axis.
        radial_segments: u32,
    },
    /// Torus lying in the local XZ plane around the local Y axis.
    Torus {
        #[schemars(schema_with = "positive_number")]
        /// Distance from torus center to tube center in mesh-local units.
        major_radius: f64,
        #[schemars(schema_with = "positive_number")]
        /// Tube radius in mesh-local units.
        minor_radius: f64,
        #[schemars(range(min = 3, max = 256))]
        /// Number of segments around the major ring.
        major_segments: u32,
        #[schemars(range(min = 3, max = 128))]
        /// Number of segments around the tube cross-section.
        minor_segments: u32,
    },
    /// Vertical capsule along local Y composed of two hemispheres and a cylinder body.
    Capsule {
        #[schemars(schema_with = "positive_number")]
        /// Hemisphere and body radius in mesh-local units.
        radius: f64,
        #[schemars(range(min = 0))]
        /// Height of the straight cylindrical section between hemispheres in mesh-local units.
        cylinder_height: f64,
        #[schemars(range(min = 3, max = 256))]
        /// Number of radial segments around the vertical axis.
        radial_segments: u32,
        #[schemars(range(min = 2, max = 64))]
        /// Number of latitude rings per hemisphere.
        rings: u32,
    },
    /// Surface of revolution swept around the local Y axis from a 2D `[radius, y]` profile.
    Revolve {
        #[schemars(length(min = 2, max = 128))]
        /// Ordered `[radius, y]` profile points in mesh-local units with non-negative radius.
        profile: Vec<[f64; 2]>,
        #[schemars(range(min = 3, max = 256))]
        /// Number of radial segments around the vertical axis.
        radial_segments: u32,
    },
    /// Box with smoothly rounded/beveled edges and corners along all three axes.
    BevelBox {
        #[schemars(schema_with = "positive_triple_schema")]
        /// Outer width, height and depth in mesh-local units.
        size: [f64; 3],
        #[schemars(schema_with = "positive_number")]
        /// Edge bevel radius in mesh-local units (strictly less than half the shortest axis).
        bevel: f64,
        #[schemars(range(min = 1, max = 8))]
        /// Number of bevel subdivisions per edge corner.
        segments: u32,
    },
    /// Circular tube swept along a 3D polyline path with parallel-transport frames and end caps.
    Sweep {
        #[schemars(length(min = 2, max = 256))]
        /// Ordered 3D control points defining the sweep centerline in mesh-local units.
        path: Vec<[f64; 3]>,
        #[schemars(schema_with = "positive_number")]
        /// Tube cross-section radius in mesh-local units.
        radius: f64,
        #[schemars(range(min = 3, max = 64))]
        /// Number of radial segments around the tube cross-section.
        radial_segments: u32,
    },
    /// Smooth lofted surface connecting two or more closed 3D cross-section vertex rings.
    Loft {
        #[schemars(length(min = 2, max = 64))]
        /// Ordered closed cross-section rings; every ring must share the same point count (3..=128).
        rings: Vec<Vec<[f64; 3]>>,
    },
    /// Deterministic procedural 2D fBm terrain/wave heightfield mesh lying in local XZ.
    Heightfield {
        #[schemars(schema_with = "positive_pair_schema")]
        /// Width and depth in mesh-local units along X and Z.
        size: [f64; 2],
        /// Grid subdivisions `[cols, rows]` in 2..=128 along X and Z.
        subdivisions: [u32; 2],
        #[schemars(range(min = 0))]
        /// Peak vertical displacement amplitude along local Y.
        amplitude: f64,
        #[schemars(schema_with = "positive_number")]
        /// Spatial noise frequency across the heightfield extent.
        frequency: f64,
        /// Deterministic noise seed.
        seed: u64,
    },
    Indexed {
        #[schemars(length(min = 1, max = 131072))]
        /// Mesh vertices in local coordinates.
        vertices: Vec<Vertex3d>,
        #[schemars(length(min = 1, max = 65536))]
        /// Triples of vertex indices forming triangles.
        triangles: Vec<[u32; 3]>,
    },
    // Scene22 adds an indexed mesh whose vertices deform in its own mesh space.
    SkinnedIndexed {
        #[schemars(length(min = 1, max = 131072))]
        /// Mesh vertices in bind coordinates.
        vertices: Vec<Vertex3d>,
        #[schemars(length(min = 1, max = 65536))]
        /// Triples of vertex indices forming triangles.
        triangles: Vec<[u32; 3]>,
        /// Joint hierarchy and per-vertex influences.
        skin: crate::skin3d::SkinBinding3d,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vertex3d {
    /// Vertex position in mesh-local 3D units.
    pub position: [f64; 3],
    // Finite nonzero authored normals are normalized during preparation, including extreme magnitudes.
    /// Vertex normal in mesh-local coordinates.
    pub normal: [f64; 3],
    #[schemars(schema_with = "rgba_schema")]
    /// Straight-alpha encoded-sRGB vertex colour.
    pub color: [f32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Material3d {
    // Omission keeps frozen legacy shading; PBR is an opt-in Scene35 contract.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_pbr"
    )]
    /// Optional metallic-roughness material factors.
    pub pbr: Option<PbrMaterial3d>,
    #[schemars(length(min = 1, max = 128))]
    /// Material identifier referenced by objects.
    pub id: String,
    // Base RGB is encoded-sRGB. Alpha affects the explicit Mask predicate only.
    #[schemars(schema_with = "rgba_schema")]
    /// Straight-alpha encoded-sRGB base colour.
    pub base_rgba: [f32; 4],
    /// Opacity and depth-write mode.
    pub alpha: AlphaMode3d,
    #[schemars(range(min = 0, max = 1))]
    /// Legacy diffuse lighting coefficient.
    pub diffuse: f64,
    // Specular and light RGB are linear artistic SDR coefficients, independent of base RGB.
    #[schemars(schema_with = "rgb_schema")]
    /// Legacy linear RGB specular coefficients.
    pub specular_rgb: [f32; 3],
    #[schemars(range(min = 1, max = 256))]
    /// Legacy specular highlight exponent.
    pub shininess: f64,
    /// Back-face culling mode.
    pub cull: CullMode3d,
}

// Factors follow glTF metallic-roughness and use base_rgba as linear-decoded base color.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PbrMaterial3d {
    #[schemars(range(min = 0, max = 1))]
    /// Metallic material factor from zero to one.
    pub metallic: f32,
    #[schemars(range(min = 0, max = 1))]
    /// Roughness factor from zero to one.
    pub roughness: f32,
    /// Linear emissive RGB factor in [0,1]; omission means black.
    #[serde(default, skip_serializing_if = "emissive_is_black")]
    #[schemars(schema_with = "rgb_schema")]
    pub emissive_rgb: [f32; 3],
    // XY of the sampled tangent-space normal is scaled before normalization.
    #[serde(
        default = "default_normal_scale",
        skip_serializing_if = "normal_scale_is_default"
    )]
    #[schemars(range(min = -1048576, max = 1048576))]
    /// Multiplier for normal-map tangent-space x and y.
    pub normal_scale: f32,
    /// Fresnel velvet/wool sheen and soft wrap-lighting factor in [0,1].
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 1))]
    pub sheen: f32,
    /// Procedural 3D surface normal bump strength in [0,1].
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 1))]
    pub bump_strength: f32,
    /// Spatial frequency of procedural 3D surface bump in [0.1,256].
    #[serde(
        default = "default_bump_scale",
        skip_serializing_if = "bump_scale_is_default"
    )]
    #[schemars(range(min = 0.1, max = 256))]
    pub bump_scale: f32,
    /// Quantized cel-shading bands (0 disables toon ramp; 2..=16 enables).
    #[serde(default, skip_serializing_if = "u32_is_zero")]
    #[schemars(range(min = 0, max = 16))]
    pub toon_bands: u32,
    /// Depth-edge silhouette ink outline strength in [0,1] (0 disables outlines).
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 1))]
    pub outline: f32,
    /// Fresnel glass / transmissive optical factor in [0,1] (0 disables transmission).
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 1))]
    pub transmission: f32,
    /// Cinema clear dielectric top layer coverage from zero to one.
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 1))]
    pub clearcoat: f32,
    /// Cinema RGB Beer absorption coefficients per world unit inside a closed dielectric.
    #[serde(default, skip_serializing_if = "emissive_is_black")]
    pub absorption_rgb: [f32; 3],
    /// Cinema diffuse scattering radii in world units per RGB channel.
    #[serde(default, skip_serializing_if = "emissive_is_black")]
    pub diffusion_rgb: [f32; 3],
    /// Optional closed two-layer participating medium for Cinema rendering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<SkinVolume3d>,
    /// Index of refraction in [1.0,2.5] used by Fresnel glass reflectance (default 1.5).
    #[serde(default = "default_ior", skip_serializing_if = "ior_is_default")]
    #[schemars(range(min = 1.0, max = 2.5))]
    pub ior: f32,
}
impl Default for PbrMaterial3d {
    fn default() -> Self {
        Self {
            metallic: 0.0,
            roughness: 0.5,
            emissive_rgb: [0.0; 3],
            normal_scale: 1.0,
            sheen: 0.0,
            bump_strength: 0.0,
            bump_scale: 8.0,
            toon_bands: 0,
            outline: 0.0,
            transmission: 0.0,
            ior: 1.5,
            clearcoat: 0.,
            absorption_rgb: [0.; 3],
            diffusion_rgb: [0.; 3],
            skin: None,
        }
    }
}
/// Optical properties of an outward-facing closed skin mesh.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkinVolume3d {
    /// Thickness measured inward from the nearest surface in world units.
    pub epidermis_depth: f32,
    /// Outer RGB absorption coefficients per world unit.
    pub epidermis_absorption: [f32; 3],
    /// Outer RGB scattering coefficients per world unit.
    pub epidermis_scattering: [f32; 3],
    /// Inner RGB absorption coefficients per world unit.
    pub dermis_absorption: [f32; 3],
    /// Inner RGB scattering coefficients per world unit.
    pub dermis_scattering: [f32; 3],
    /// Henyey-Greenstein direction bias in [-0.99,0.99].
    pub anisotropy: f32,
}
fn default_ior() -> f32 {
    1.5
}
fn ior_is_default(value: &f32) -> bool {
    *value == 1.5
}
fn default_normal_scale() -> f32 {
    1.0
}
fn normal_scale_is_default(value: &f32) -> bool {
    *value == 1.0
}
fn default_bump_scale() -> f32 {
    8.0
}
fn bump_scale_is_default(value: &f32) -> bool {
    *value == 8.0
}
fn f32_is_zero(value: &f32) -> bool {
    *value == 0.0
}
fn u32_is_zero(value: &u32) -> bool {
    *value == 0
}
fn emissive_is_black(value: &[f32; 3]) -> bool {
    *value == [0.0; 3]
}
fn deserialize_pbr<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<PbrMaterial3d>, D::Error> {
    PbrMaterial3d::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AlphaMode3d {
    // Empty struct variants retain deny_unknown_fields for internally tagged unit-like alternatives.
    Opaque {},
    Mask {
        #[schemars(range(min = 0, max = 1))]
        /// Minimum alpha required for a fragment to pass.
        cutoff: f64,
    },
    /// Premultiplied source-over in declared back-to-front order, without depth writes.
    Blend {},
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CullMode3d {
    Back,
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Object3d {
    #[schemars(length(min = 1, max = 128))]
    /// Object identifier.
    pub id: String,
    #[schemars(length(min = 1, max = 128))]
    /// ID of the object mesh.
    pub mesh: String,
    #[schemars(length(min = 1, max = 128))]
    /// ID of the object material.
    pub material: String,
    /// Object transform in world coordinates.
    pub transform: Transform3d,
    /// Object transform animation tracks.
    pub animations: TransformAnimation3d,
    /// Whether this object contributes to shadow maps.
    pub casts_shadow: bool,
    /// Whether this object is shaded by shadows.
    pub receives_shadow: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Transform3d {
    // Right-handed +Y-up world coordinates, column vectors, and model order T*R*S.
    /// Translation [x, y, z] in parent 3D units.
    pub translation: [f64; 3],
    /// Rotation quaternion [x, y, z, w].
    pub rotation_xyzw: [f64; 4],
    #[schemars(schema_with = "scale_schema")]
    /// Scale [x, y, z] relative to the parent.
    pub scale: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pose3d {
    /// Position [x, y, z] in parent 3D units.
    pub translation: [f64; 3],
    /// Rotation quaternion [x, y, z, w].
    pub rotation_xyzw: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransformAnimation3d {
    #[schemars(length(max = 3))]
    /// Position tracks for individual axes.
    pub translation: Vec<AxisTrack3d>,
    #[schemars(length(max = 3))]
    /// Scale tracks for individual axes.
    pub scale: Vec<AxisTrack3d>,
    #[schemars(length(max = 4096))]
    /// Quaternion rotation keyframes.
    pub rotation: Vec<QuaternionKeyframe3d>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PoseAnimation3d {
    #[schemars(length(max = 3))]
    /// Position tracks for individual axes.
    pub translation: Vec<AxisTrack3d>,
    #[schemars(length(max = 4096))]
    /// Quaternion rotation keyframes.
    pub rotation: Vec<QuaternionKeyframe3d>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Axis3d {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AxisTrack3d {
    /// Axis controlled by the track.
    pub axis: Axis3d,
    // The existing scalar evaluator performs relative integer subtraction and rational sampling.
    #[schemars(length(min = 1, max = 4096))]
    /// Ordered scalar keys sampled on the owner clock.
    pub keyframes: Vec<Keyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuaternionKeyframe3d {
    /// Frame at which this quaternion is reached.
    pub frame: u64,
    /// Quaternion components x, y, z, w.
    pub value_xyzw: [f64; 4],
    // Source admission restricts rotation to Linear, Step, or bounded-Y CubicBezier easing.
    #[schemars(schema_with = "rotation_easing_schema")]
    /// Interpolation from this key to the next.
    pub easing: Easing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Camera3d {
    // Tracking uses the named object's world-space origin at each sampled time.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_focus_object"
    )]
    /// Optional object ID whose world origin controls focus distance.
    pub focus_object: Option<String>,
    // Optional thin lens is enabled only by the schema 35 authoring contract.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_depth_of_field"
    )]
    /// Optional thin-lens depth-of-field settings.
    pub depth_of_field: Option<DepthOfField3d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional depth-buffer atmospheric fog and wet-ground screen-space reflection settings.
    pub atmosphere: Option<Atmosphere3d>,
    // Camera forward is local -Z; scale is intentionally absent from camera poses and tracks.
    /// Camera position and rotation; local forward is negative Z.
    pub pose: Pose3d,
    /// Animated camera position and rotation.
    pub animations: PoseAnimation3d,
    /// Perspective or orthographic camera projection.
    pub projection: Projection3d,
    #[schemars(schema_with = "positive_number")]
    /// Positive near clipping distance in world units.
    pub near: f64,
    #[schemars(schema_with = "positive_number")]
    /// Positive far clipping distance in world units.
    pub far: f64,
}

fn deserialize_focus_object<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

// Explicit null is rejected, so legacy version guards cannot lose field presence.
fn deserialize_depth_of_field<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<DepthOfField3d>, D::Error> {
    DepthOfField3d::deserialize(deserializer).map(Some)
}

// The four deterministic aperture samples are all equally weighted.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DepthOfField3d {
    #[schemars(schema_with = "positive_number")]
    /// Thin-lens aperture radius in world units.
    pub aperture_radius: f64,
    #[schemars(schema_with = "positive_number")]
    /// Distance from the camera to the focus plane.
    pub focus_distance: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    /// Uses single-pass depth-buffer bokeh instead of 4-pass thin-lens rasterization.
    pub post_process: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Atmosphere3d {
    /// Exponential distance fog density in [0, 2] (0 disables fog).
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 2))]
    pub fog_density: f32,
    /// Linear depth where atmospheric fog starts in world units (>= 0).
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0))]
    pub fog_start: f32,
    /// Linear RGB atmospheric fog colour in [0, 1].
    #[serde(default = "default_fog_color_rgb")]
    #[schemars(schema_with = "rgb_schema")]
    pub fog_color_rgb: [f32; 3],
    /// Screen-space wet ground/puddle reflection strength in [0, 1] (0 disables).
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 1))]
    pub ground_reflection: f32,
    /// Normalized screen-Y horizon line in [0.2, 0.95] below which wet reflections apply.
    #[serde(default = "default_ground_horizon")]
    #[schemars(range(min = 0.2, max = 0.95))]
    pub ground_horizon: f32,
    /// Screen-space ambient occlusion (SSAO) darkening strength in [0, 1] (0 uses default studio AO).
    #[serde(default, skip_serializing_if = "f32_is_zero")]
    #[schemars(range(min = 0, max = 1))]
    pub ssao_strength: f32,
    /// Screen-space ambient occlusion sampling radius in pixels in [1, 24] (default 7).
    #[serde(
        default = "default_ssao_radius",
        skip_serializing_if = "ssao_radius_is_default"
    )]
    #[schemars(range(min = 1, max = 24))]
    pub ssao_radius: f32,
}

impl Default for Atmosphere3d {
    fn default() -> Self {
        Self {
            fog_density: 0.0,
            fog_start: 0.0,
            fog_color_rgb: default_fog_color_rgb(),
            ground_reflection: 0.0,
            ground_horizon: default_ground_horizon(),
            ssao_strength: 0.0,
            ssao_radius: default_ssao_radius(),
        }
    }
}

fn default_ssao_radius() -> f32 {
    7.0
}

fn ssao_radius_is_default(value: &f32) -> bool {
    *value == 7.0
}

fn default_fog_color_rgb() -> [f32; 3] {
    [0.18, 0.20, 0.24]
}

fn default_ground_horizon() -> f32 {
    0.55
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Projection3d {
    Perspective {
        #[schemars(schema_with = "fov_number")]
        /// Vertical field of view in degrees.
        vertical_fov_degrees: f64,
    },
    Orthographic {
        #[schemars(schema_with = "positive_number")]
        /// Visible vertical extent in world units.
        vertical_span: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DirectionalLight3d {
    #[schemars(length(min = 1, max = 128))]
    /// Light identifier.
    pub id: String,
    // An omitted emitter retains the historic directional-light behavior.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_emitter"
    )]
    #[schemars(with = "PunctualEmitter3d")]
    /// Optional point or spot source; omission makes the light directional.
    pub emitter: Option<PunctualEmitter3d>,
    // Tracks replace world-space emitter position components at the sampled time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 3))]
    /// World-space axis tracks for the punctual source position.
    pub position_tracks: Vec<AxisTrack3d>,
    // Rotated local +Z points from a shaded surface toward the directional light.
    // Its shadow view inherits this same evaluated orientation and therefore looks along local -Z.
    /// Light orientation quaternion [x, y, z, w].
    pub rotation_xyzw: [f64; 4],
    #[schemars(length(max = 4096))]
    /// Animated light orientation quaternion keys.
    pub rotation_keys: Vec<QuaternionKeyframe3d>,
    #[schemars(schema_with = "rgb_schema")]
    /// Linear RGB light colour.
    pub linear_rgb: [f32; 3],
    #[schemars(range(min = 0, max = 64))]
    /// Light intensity multiplier.
    pub intensity: f64,
    #[schemars(schema_with = "intensity_keys_schema")]
    /// Animated intensity keys.
    pub intensity_keys: Vec<Keyframe>,
    /// Shadow camera and filtering configuration.
    pub shadow: Shadow3d,
}

fn deserialize_emitter<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PunctualEmitter3d>, D::Error> {
    PunctualEmitter3d::deserialize(deserializer).map(Some)
}

/// World-space punctual source. Rotation and animated intensity belong to the light.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PunctualEmitter3d {
    Point {
        /// Source position in world coordinates.
        position: [f64; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        /// Optional finite attenuation range in world units.
        range: Option<f64>,
    },
    Spot {
        /// Source position in world coordinates.
        position: [f64; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        /// Optional finite attenuation range in world units.
        range: Option<f64>,
        /// Inner full-intensity cone angle in radians.
        inner_cone_radians: f64,
        /// Outer falloff cone angle in radians.
        outer_cone_radians: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Shadow3d {
    None {},
    Orthographic {
        // This translates the parallel light frustum; it is not a point-light position or falloff source.
        /// Shadow camera origin in world coordinates.
        origin: [f64; 3],
        #[schemars(length(max = 3))]
        /// World-space axis tracks for the shadow camera origin.
        origin_translation_tracks: Vec<AxisTrack3d>,
        #[schemars(schema_with = "positive_number")]
        /// Height of the orthographic shadow view in world units.
        vertical_span: f64,
        #[schemars(schema_with = "positive_number")]
        /// Positive near clipping distance in world units.
        near: f64,
        #[schemars(schema_with = "positive_number")]
        /// Positive far clipping distance in world units.
        far: f64,
        #[schemars(range(min = 1, max = 2048))]
        /// Square shadow map width and height in pixels.
        resolution: u32,
        #[schemars(range(min = 0, max = 0.05))]
        /// Shadow depth comparison offset in normalized device coordinates.
        bias_ndc: f64,
        /// Shadow map sampling filter.
        filter: ShadowFilter3d,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShadowFilter3d {
    One,
    Pcf3x3,
}

// The 16-byte GPU output for this limit fits a 128 MiB storage-buffer binding.
pub const MAX_NATIVE_PIXELS_3D: u64 = 8_388_608;

// These provisional source caps describe one Scene3d declaration, not active exposure/GPU work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLimits3d {
    pub max_viewport_axis: u32,
    pub max_native_pixels: u64,
    pub max_meshes: usize,
    pub max_materials: usize,
    pub max_objects: usize,
    pub max_lights: usize,
    pub max_declared_vertices: u64,
    pub max_declared_triangles: u64,
    pub max_object_vertex_instances: u64,
    pub max_object_triangle_instances: u64,
    pub max_animation_keys: u64,
    pub max_sphere_longitudes: u32,
    pub max_sphere_latitudes: u32,
    pub max_shadow_axis: u32,
    pub max_shadow_texels: u64,
}
impl Default for SourceLimits3d {
    fn default() -> Self {
        Self {
            max_viewport_axis: 4096,
            max_native_pixels: MAX_NATIVE_PIXELS_3D,
            max_meshes: 128,
            max_materials: 128,
            max_objects: 128,
            max_lights: 8,
            max_declared_vertices: 131_072,
            max_declared_triangles: 65_536,
            max_object_vertex_instances: 1_048_576,
            max_object_triangle_instances: 262_144,
            max_animation_keys: 4096,
            max_sphere_longitudes: 512,
            max_sphere_latitudes: 256,
            max_shadow_axis: 2048,
            max_shadow_texels: 4_194_304,
        }
    }
}

impl SourceLimits3d {
    pub(crate) fn validate(self, path: &str) -> Result3d<()> {
        let hard = Self::default();
        // Callers may tighten admission, but cannot widen the hard source contract advertised by schema.
        let bounded = self.max_viewport_axis <= hard.max_viewport_axis
            && self.max_native_pixels <= hard.max_native_pixels
            && self.max_meshes <= hard.max_meshes
            && self.max_materials <= hard.max_materials
            && self.max_objects <= hard.max_objects
            && self.max_lights <= hard.max_lights
            && self.max_declared_vertices <= hard.max_declared_vertices
            && self.max_declared_triangles <= hard.max_declared_triangles
            && self.max_object_vertex_instances <= hard.max_object_vertex_instances
            && self.max_object_triangle_instances <= hard.max_object_triangle_instances
            && self.max_animation_keys <= hard.max_animation_keys
            && self.max_sphere_longitudes <= hard.max_sphere_longitudes
            && self.max_sphere_latitudes <= hard.max_sphere_latitudes
            && self.max_shadow_axis <= hard.max_shadow_axis
            && self.max_shadow_texels <= hard.max_shadow_texels;
        require3d(
            bounded,
            path,
            "configured limits may tighten but not widen the hard source bounds",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshSourceAdmission3d {
    pub vertices: u64,
    pub triangles: u64,
}

/// Validate one complete mesh source before a geometry generator reserves payload storage.
pub fn admit_mesh_source(
    source: &MeshSource3d,
    limits: &SourceLimits3d,
    path: &str,
) -> Result3d<MeshSourceAdmission3d> {
    limits.validate(&format!("{path}.limits"))?;
    let (vertices, triangles) = mesh_counts3d(source, limits, path)?;
    // These checks also protect direct generator callers outside a whole-scene traversal.
    require3d(
        vertices <= limits.max_declared_vertices,
        path,
        "mesh vertices exceed source limit",
    )?;
    require3d(
        triangles <= limits.max_declared_triangles,
        path,
        "mesh triangles exceed source limit",
    )?;
    Ok(MeshSourceAdmission3d {
        vertices,
        triangles,
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct SourceAdmission3d {
    pub native_pixels: u64,
    pub spatial_samples: u64,
    pub declared_vertices: u64,
    pub declared_triangles: u64,
    pub object_vertex_instances: u64,
    pub object_triangle_instances: u64,
    pub potential_caster_triangle_instances: u64,
    pub animation_keys: u64,
    pub shadow_lights: u64,
    pub shadow_texels: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError3d {
    pub path: String,
    pub message: String,
}
impl std::fmt::Display for SourceError3d {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}
impl std::error::Error for SourceError3d {}
impl From<SourceError3d> for crate::ValidationError {
    fn from(value: SourceError3d) -> Self {
        Self {
            path: value.path,
            message: value.message,
        }
    }
}
type Result3d<T> = Result<T, SourceError3d>;
fn require3d(ok: bool, path: &str, message: &str) -> Result3d<()> {
    if ok {
        Ok(())
    } else {
        Err(SourceError3d {
            path: path.into(),
            message: message.into(),
        })
    }
}
fn finite3d<const N: usize>(values: &[f64; N], path: &str) -> Result3d<()> {
    require3d(
        values.iter().all(|v| v.is_finite()),
        path,
        "coordinates must be finite",
    )
}
fn color3d<const N: usize>(values: &[f32; N], path: &str) -> Result3d<()> {
    require3d(
        values
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
        path,
        "color coefficients must be finite and in [0,1]",
    )
}
fn range3d(value: f64, minimum: f64, maximum: f64, path: &str) -> Result3d<()> {
    require3d(
        value.is_finite() && (minimum..=maximum).contains(&value),
        path,
        "value is outside its finite source range",
    )
}
fn positive3d(value: f64, path: &str) -> Result3d<()> {
    require3d(
        value.is_finite() && value > 0.0,
        path,
        "value must be positive and finite",
    )
}
fn id3d(value: &str, path: &str) -> Result3d<()> {
    // This matches the existing scene identifier policy; integration should reuse crate::valid_id.
    require3d(
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
        path,
        "identifier must contain 1–128 ASCII letters, digits, dot, underscore or hyphen",
    )
}
fn add3d(total: &mut u64, amount: u64, limit: u64, path: &str) -> Result3d<()> {
    let next = total.checked_add(amount).ok_or_else(|| SourceError3d {
        path: path.into(),
        message: "source count overflow".into(),
    })?;
    require3d(
        next <= limit,
        path,
        "aggregate source count exceeds its admission limit",
    )?;
    *total = next;
    Ok(())
}
fn count3d(count: usize, path: &str) -> Result3d<u64> {
    u64::try_from(count).map_err(|_| SourceError3d {
        path: path.into(),
        message: "source array length is not representable".into(),
    })
}
fn table3d(count: usize, maximum: usize, path: &str) -> Result3d<()> {
    require3d(
        count <= maximum,
        path,
        "source table exceeds its admission limit",
    )
}

pub fn normalize_source_direction3d(values: [f64; 3], path: &str) -> Result3d<[f64; 3]> {
    // Source admission and generated geometry share checked core normalization.
    rve_core::math3d::Vec3::new(values)
        .and_then(rve_core::math3d::Vec3::normalized)
        .map(rve_core::math3d::Vec3::to_array)
        .map_err(|error| SourceError3d {
            path: path.into(),
            message: error.to_string(),
        })
}
fn quaternion3d(value: &[f64; 4], path: &str) -> Result3d<()> {
    finite3d(value, path)?;
    // Unit admission precedes normalization: arbitrary scaled quaternions must not be silently accepted.
    require3d(
        value
            .iter()
            .all(|v| v.abs() <= 1.0 + QUATERNION_UNIT_TOLERANCE),
        path,
        "authored quaternion must be unit within tolerance",
    )?;
    let norm = value.iter().map(|v| v * v).sum::<f64>().sqrt();
    require3d(
        (norm - 1.0).abs() <= QUATERNION_UNIT_TOLERANCE,
        path,
        "authored quaternion must be unit within tolerance",
    )
}
fn pose3d(pose: &Pose3d, path: &str) -> Result3d<()> {
    finite3d(&pose.translation, &format!("{path}.translation"))?;
    quaternion3d(&pose.rotation_xyzw, &format!("{path}.rotation_xyzw"))
}
pub(crate) fn transform3d(value: &Transform3d, path: &str) -> Result3d<()> {
    pose3d(
        &Pose3d {
            translation: value.translation,
            rotation_xyzw: value.rotation_xyzw,
        },
        path,
    )?;
    finite3d(&value.scale, &format!("{path}.scale"))?;
    require3d(
        !value.scale.contains(&0.0),
        &format!("{path}.scale"),
        "model scale must be nonsingular; negative reflection scales are allowed",
    )
}
fn projection3d(
    projection: Projection3d,
    near: f64,
    far: f64,
    width: u32,
    height: u32,
    path: &str,
) -> Result3d<()> {
    positive3d(near, &format!("{path}.near"))?;
    require3d(
        far.is_finite() && far > near,
        &format!("{path}.far"),
        "far must be finite and strictly greater than positive near",
    )?;
    let aspect = f64::from(width) / f64::from(height);
    let gap = far - near;
    // Check the scalar projection coefficients without forming far*near or H*aspect products.
    let coefficients = match projection {
        Projection3d::Perspective {
            vertical_fov_degrees,
        } => {
            require3d(
                vertical_fov_degrees.is_finite()
                    && vertical_fov_degrees > 0.0
                    && vertical_fov_degrees < 180.0,
                &format!("{path}.projection.vertical_fov_degrees"),
                "vertical FOV must be finite and strictly between 0 and 180 degrees",
            )?;
            let focal = (vertical_fov_degrees.to_radians() * 0.5).tan().recip();
            let depth = -far / gap;
            [focal / aspect, focal, depth, depth * near]
        }
        Projection3d::Orthographic { vertical_span } => {
            positive3d(vertical_span, &format!("{path}.projection.vertical_span"))?;
            [
                (2.0 / vertical_span.max(aspect)) / vertical_span.min(aspect),
                2.0 / vertical_span,
                -gap.recip(),
                -near / gap,
            ]
        }
    };
    require3d(
        coefficients.iter().all(|v| v.is_finite())
            && coefficients[0] > 0.0
            && coefficients[1] > 0.0
            && coefficients[2] != 0.0,
        path,
        "projection coefficients are not representable in finite f64",
    )
}

#[derive(Clone, Copy)]
enum ScalarDomain3d {
    Finite,
    NonzeroScale,
    Intensity,
}

fn scalar_keys3d(
    keys: &[Keyframe],
    domain: ScalarDomain3d,
    duration: u64,
    limits: &SourceLimits3d,
    admitted: &mut SourceAdmission3d,
    path: &str,
) -> Result3d<()> {
    add3d(
        &mut admitted.animation_keys,
        count3d(keys.len(), path)?,
        limits.max_animation_keys,
        path,
    )?;
    let mut previous = None;
    for (index, key) in keys.iter().enumerate() {
        let p = format!("{path}[{index}]");
        require3d(
            previous.is_none_or(|frame| key.frame > frame) && key.frame <= duration,
            &format!("{p}.frame"),
            "key positions must strictly increase and not exceed owner duration",
        )?;
        previous = Some(key.frame);
        let (valid, message) = match domain {
            ScalarDomain3d::Finite => (key.value.is_finite(), "key value must be finite"),
            ScalarDomain3d::NonzeroScale => (
                key.value.is_finite() && key.value != 0.0,
                "scale key value must be finite and nonzero",
            ),
            ScalarDomain3d::Intensity => (
                key.value.is_finite() && (0.0..=64.0).contains(&key.value),
                "intensity key value must be finite and in [0,64]",
            ),
        };
        require3d(valid, &format!("{p}.value"), message)?;
        key.easing.validate().map_err(|message| SourceError3d {
            path: format!("{p}.easing"),
            message,
        })?;
    }
    Ok(())
}

pub(crate) fn scalar_tracks3d(
    tracks: &[AxisTrack3d],
    scale: bool,
    duration: u64,
    limits: &SourceLimits3d,
    admitted: &mut SourceAdmission3d,
    path: &str,
) -> Result3d<()> {
    table3d(tracks.len(), 3, path)?;
    let mut axes = BTreeSet::new();
    for (index, track) in tracks.iter().enumerate() {
        let path = format!("{path}[{index}]");
        require3d(
            axes.insert(track.axis),
            &format!("{path}.axis"),
            "duplicate axis animation track",
        )?;
        require3d(
            !track.keyframes.is_empty(),
            &format!("{path}.keyframes"),
            "scalar track requires at least one keyframe",
        )?;
        let domain = if scale {
            ScalarDomain3d::NonzeroScale
        } else {
            ScalarDomain3d::Finite
        };
        scalar_keys3d(
            &track.keyframes,
            domain,
            duration,
            limits,
            admitted,
            &format!("{path}.keyframes"),
        )?;
    }
    Ok(())
}
pub(crate) fn rotation_keys3d(
    keys: &[QuaternionKeyframe3d],
    duration: u64,
    limits: &SourceLimits3d,
    admitted: &mut SourceAdmission3d,
    path: &str,
) -> Result3d<()> {
    add3d(
        &mut admitted.animation_keys,
        count3d(keys.len(), path)?,
        limits.max_animation_keys,
        path,
    )?;
    let mut previous = None;
    for (index, key) in keys.iter().enumerate() {
        let path = format!("{path}[{index}]");
        require3d(
            previous.is_none_or(|frame| key.frame > frame) && key.frame <= duration,
            &format!("{path}.frame"),
            "quaternion key positions must strictly increase and not exceed owner duration",
        )?;
        previous = Some(key.frame);
        quaternion3d(&key.value_xyzw, &format!("{path}.value_xyzw"))?;
        key.easing.validate().map_err(|message| SourceError3d {
            path: format!("{path}.easing"),
            message,
        })?;
        let bounded = match key.easing {
            Easing::Linear | Easing::Step => true,
            Easing::CubicBezier { y1, y2, .. } => {
                (0.0..=1.0).contains(&y1) && (0.0..=1.0).contains(&y2)
            }
            _ => false,
        };
        require3d(
            bounded,
            &format!("{path}.easing"),
            "quaternion easing supports Linear, Step or CubicBezier with y controls in [0,1]",
        )?;
    }
    Ok(())
}

fn mesh_counts3d(
    source: &MeshSource3d,
    limits: &SourceLimits3d,
    path: &str,
) -> Result3d<(u64, u64)> {
    match source {
        MeshSource3d::Box { size } => {
            for (i, value) in size.iter().enumerate() {
                positive3d(*value, &format!("{path}.size[{i}]"))?;
            }
            // Each face owns four hard-normal vertices; six faces have twelve triangles.
            Ok((24, 12))
        }
        MeshSource3d::Plane { size } => {
            for (i, value) in size.iter().enumerate() {
                positive3d(*value, &format!("{path}.size[{i}]"))?;
            }
            Ok((4, 2))
        }
        MeshSource3d::UvSphere {
            radius,
            longitudes,
            latitudes,
        } => {
            positive3d(*radius, &format!("{path}.radius"))?;
            require3d(
                (3..=limits.max_sphere_longitudes).contains(longitudes),
                &format!("{path}.longitudes"),
                "sphere longitude segment count is outside its source limit",
            )?;
            require3d(
                (2..=limits.max_sphere_latitudes).contains(latitudes),
                &format!("{path}.latitudes"),
                "sphere latitude segment count is outside its source limit",
            )?;
            // Two unique poles plus seam-duplicated interior rings; cap fans contain no degenerate triangles.
            let rings = u64::from(*latitudes) - 1;
            let vertices = rings
                .checked_mul(u64::from(*longitudes) + 1)
                .and_then(|n| n.checked_add(2));
            let triangles = rings
                .checked_mul(u64::from(*longitudes))
                .and_then(|n| n.checked_mul(2));
            vertices.zip(triangles).ok_or_else(|| SourceError3d {
                path: path.into(),
                message: "sphere expansion count overflow".into(),
            })
        }
        MeshSource3d::Cylinder {
            radius_top,
            radius_bottom,
            height,
            radial_segments,
        } => {
            require3d(
                radius_top.is_finite() && *radius_top >= 0.0,
                &format!("{path}.radius_top"),
                "cylinder top radius must be finite and non-negative",
            )?;
            require3d(
                radius_bottom.is_finite() && *radius_bottom >= 0.0,
                &format!("{path}.radius_bottom"),
                "cylinder bottom radius must be finite and non-negative",
            )?;
            require3d(
                *radius_top + *radius_bottom > 0.0,
                path,
                "cylinder must have at least one positive radius",
            )?;
            positive3d(*height, &format!("{path}.height"))?;
            require3d(
                (3..=256).contains(radial_segments),
                &format!("{path}.radial_segments"),
                "cylinder radial_segments must be in 3..=256",
            )?;
            let n = u64::from(*radial_segments);
            let top_cap_v = if *radius_top > 0.0 { n + 1 } else { 0 };
            let bot_cap_v = if *radius_bottom > 0.0 { n + 1 } else { 0 };
            let top_cap_t = if *radius_top > 0.0 { n } else { 0 };
            let bot_cap_t = if *radius_bottom > 0.0 { n } else { 0 };
            let vertices = 2 * (n + 1) + top_cap_v + bot_cap_v;
            let triangles = 2 * n + top_cap_t + bot_cap_t;
            Ok((vertices, triangles))
        }
        MeshSource3d::Torus {
            major_radius,
            minor_radius,
            major_segments,
            minor_segments,
        } => {
            positive3d(*major_radius, &format!("{path}.major_radius"))?;
            positive3d(*minor_radius, &format!("{path}.minor_radius"))?;
            require3d(
                (3..=256).contains(major_segments),
                &format!("{path}.major_segments"),
                "torus major_segments must be in 3..=256",
            )?;
            require3d(
                (3..=128).contains(minor_segments),
                &format!("{path}.minor_segments"),
                "torus minor_segments must be in 3..=128",
            )?;
            let maj = u64::from(*major_segments);
            let min = u64::from(*minor_segments);
            let vertices = (maj + 1) * (min + 1);
            let triangles = 2 * maj * min;
            Ok((vertices, triangles))
        }
        MeshSource3d::Capsule {
            radius,
            cylinder_height,
            radial_segments,
            rings,
        } => {
            positive3d(*radius, &format!("{path}.radius"))?;
            require3d(
                cylinder_height.is_finite() && *cylinder_height >= 0.0,
                &format!("{path}.cylinder_height"),
                "capsule cylinder_height must be finite and non-negative",
            )?;
            require3d(
                (3..=256).contains(radial_segments),
                &format!("{path}.radial_segments"),
                "capsule radial_segments must be in 3..=256",
            )?;
            require3d(
                (2..=64).contains(rings),
                &format!("{path}.rings"),
                "capsule rings must be in 2..=64",
            )?;
            let n = u64::from(*radial_segments);
            let r = u64::from(*rings);
            let vertices = 2 + 2 * r * (n + 1);
            let triangles = 4 * r * n;
            Ok((vertices, triangles))
        }
        MeshSource3d::Revolve {
            profile,
            radial_segments,
        } => {
            require3d(
                (2..=128).contains(&profile.len()),
                &format!("{path}.profile"),
                "revolve profile must contain between 2 and 128 points",
            )?;
            for (i, pt) in profile.iter().enumerate() {
                finite3d(pt, &format!("{path}.profile[{i}]"))?;
                require3d(
                    pt[0] >= 0.0,
                    &format!("{path}.profile[{i}][0]"),
                    "revolve profile radius must be non-negative",
                )?;
            }
            require3d(
                (3..=256).contains(radial_segments),
                &format!("{path}.radial_segments"),
                "revolve radial_segments must be in 3..=256",
            )?;
            let p = profile.len() as u64;
            let n = u64::from(*radial_segments);
            let vertices = p * (n + 1);
            let triangles = 2 * (p - 1) * n;
            Ok((vertices, triangles))
        }
        MeshSource3d::BevelBox {
            size,
            bevel,
            segments,
        } => {
            for (i, value) in size.iter().enumerate() {
                positive3d(*value, &format!("{path}.size[{i}]"))?;
            }
            let min_axis = size[0].min(size[1]).min(size[2]);
            positive3d(*bevel, &format!("{path}.bevel"))?;
            require3d(
                *bevel < min_axis * 0.5,
                &format!("{path}.bevel"),
                "bevel radius must be strictly less than half the shortest box axis",
            )?;
            require3d(
                (1..=8).contains(segments),
                &format!("{path}.segments"),
                "bevel_box segments must be in 1..=8",
            )?;
            let res = 2 * u64::from(*segments) + 1;
            let vertices = 6 * (res + 1) * (res + 1);
            let triangles = 6 * 2 * res * res;
            Ok((vertices, triangles))
        }
        MeshSource3d::Sweep {
            path: pts,
            radius,
            radial_segments,
        } => {
            require3d(
                (2..=256).contains(&pts.len()),
                &format!("{path}.path"),
                "sweep path must contain between 2 and 256 points",
            )?;
            for (i, pt) in pts.iter().enumerate() {
                finite3d(pt, &format!("{path}.path[{i}]"))?;
            }
            positive3d(*radius, &format!("{path}.radius"))?;
            require3d(
                (3..=64).contains(radial_segments),
                &format!("{path}.radial_segments"),
                "sweep radial_segments must be in 3..=64",
            )?;
            let p = pts.len() as u64;
            let n = u64::from(*radial_segments);
            let vertices = (p + 2) * (n + 1);
            let triangles = 2 * p * n;
            Ok((vertices, triangles))
        }
        MeshSource3d::Loft { rings } => {
            require3d(
                (2..=64).contains(&rings.len()),
                &format!("{path}.rings"),
                "loft must contain between 2 and 64 cross-section rings",
            )?;
            let ring_len = rings[0].len();
            require3d(
                (3..=128).contains(&ring_len),
                &format!("{path}.rings[0]"),
                "loft ring point count must be in 3..=128",
            )?;
            for (ri, ring) in rings.iter().enumerate() {
                require3d(
                    ring.len() == ring_len,
                    &format!("{path}.rings[{ri}]"),
                    "every loft ring must have the same point count",
                )?;
                for (pi, pt) in ring.iter().enumerate() {
                    finite3d(pt, &format!("{path}.rings[{ri}][{pi}]"))?;
                }
            }
            let r = rings.len() as u64;
            let m = ring_len as u64;
            let vertices = r * (m + 1);
            let triangles = 2 * (r - 1) * m;
            Ok((vertices, triangles))
        }
        MeshSource3d::Heightfield {
            size,
            subdivisions,
            amplitude,
            frequency,
            ..
        } => {
            for (i, value) in size.iter().enumerate() {
                positive3d(*value, &format!("{path}.size[{i}]"))?;
            }
            for (i, &sub) in subdivisions.iter().enumerate() {
                require3d(
                    (2..=128).contains(&sub),
                    &format!("{path}.subdivisions[{i}]"),
                    "heightfield subdivisions must be in 2..=128",
                )?;
            }
            require3d(
                amplitude.is_finite() && *amplitude >= 0.0,
                &format!("{path}.amplitude"),
                "heightfield amplitude must be finite and non-negative",
            )?;
            positive3d(*frequency, &format!("{path}.frequency"))?;
            let nx = u64::from(subdivisions[0]);
            let nz = u64::from(subdivisions[1]);
            let vertices = (nx + 1) * (nz + 1);
            let triangles = 2 * nx * nz;
            Ok((vertices, triangles))
        }
        MeshSource3d::Indexed {
            vertices,
            triangles,
        }
        | MeshSource3d::SkinnedIndexed {
            vertices,
            triangles,
            ..
        } => {
            let vertex_count = count3d(vertices.len(), &format!("{path}.vertices"))?;
            let triangle_count = count3d(triangles.len(), &format!("{path}.triangles"))?;
            require3d(
                vertex_count > 0 && vertex_count <= limits.max_declared_vertices,
                &format!("{path}.vertices"),
                "indexed mesh requires bounded nonempty vertices",
            )?;
            require3d(
                triangle_count > 0 && triangle_count <= limits.max_declared_triangles,
                &format!("{path}.triangles"),
                "indexed mesh requires bounded nonempty triangles",
            )?;
            for (i, vertex) in vertices.iter().enumerate() {
                let p = format!("{path}.vertices[{i}]");
                finite3d(&vertex.position, &format!("{p}.position"))?;
                normalize_source_direction3d(vertex.normal, &format!("{p}.normal"))?;
                color3d(&vertex.color, &format!("{p}.color"))?;
            }
            for (i, triangle) in triangles.iter().enumerate() {
                require3d(
                    triangle
                        .iter()
                        .all(|index| u64::from(*index) < vertex_count),
                    &format!("{path}.triangles[{i}]"),
                    "triangle index is outside its mesh vertex table",
                )?;
                // Repeated indices and geometric zero-area triangles remain charged and are skipped at raster preparation.
            }
            Ok((vertex_count, triangle_count))
        }
    }
}

impl Scene3d {
    pub fn validate_source(
        &self,
        duration_frames: u64,
        limits: &SourceLimits3d,
        path: &str,
    ) -> Result3d<SourceAdmission3d> {
        limits.validate(&format!("{path}.$source_limits"))?;
        require3d(duration_frames > 0, path, "owner duration must be positive")?;
        require3d(
            self.width > 0
                && self.height > 0
                && self.width <= limits.max_viewport_axis
                && self.height <= limits.max_viewport_axis,
            &format!("{path}.size"),
            "native viewport dimensions exceed their positive source limit",
        )?;
        let native_pixels = u64::from(self.width)
            .checked_mul(u64::from(self.height))
            .ok_or_else(|| SourceError3d {
                path: format!("{path}.size"),
                message: "native pixel count overflow".into(),
            })?;
        require3d(
            native_pixels <= limits.max_native_pixels,
            &format!("{path}.size"),
            "native pixel count exceeds source limit",
        )?;
        color3d(&self.clear_rgba, &format!("{path}.clear_rgba"))?;
        color3d(&self.ambient_rgb, &format!("{path}.ambient_rgb"))?;
        if let Some(asset) = &self.environment_asset {
            id3d(asset, &format!("{path}.environment_asset"))?;
        }
        table3d(
            self.meshes.len(),
            limits.max_meshes,
            &format!("{path}.meshes"),
        )?;
        table3d(
            self.materials.len(),
            limits.max_materials,
            &format!("{path}.materials"),
        )?;
        table3d(
            self.objects.len(),
            limits.max_objects,
            &format!("{path}.objects"),
        )?;
        table3d(
            self.lights.len(),
            limits.max_lights.min(8),
            &format!("{path}.lights"),
        )?;
        let mut result = SourceAdmission3d {
            native_pixels,
            spatial_samples: if self
                .camera
                .depth_of_field
                .is_some_and(|lens| !lens.post_process)
            {
                4
            } else {
                self.samples.count()
            },
            ..SourceAdmission3d::default()
        };
        let mut meshes = BTreeMap::new();
        for (index, mesh) in self.meshes.iter().enumerate() {
            let p = format!("{path}.meshes[{index}]");
            id3d(&mesh.id, &format!("{p}.id"))?;
            require3d(
                !meshes.contains_key(mesh.id.as_str()),
                &format!("{p}.id"),
                "duplicate mesh identifier",
            )?;
            let admitted = admit_mesh_source(&mesh.source, limits, &format!("{p}.source"))?;
            if let MeshSource3d::SkinnedIndexed { vertices, skin, .. } = &mesh.source {
                // Skin keys share the native scene's existing animation-key allowance.
                crate::skin3d::validate_skin_binding(
                    skin,
                    vertices.len(),
                    duration_frames,
                    limits,
                    &mut result,
                    &format!("{p}.source.skin"),
                )?;
            }
            let counts = (admitted.vertices, admitted.triangles);
            add3d(
                &mut result.declared_vertices,
                counts.0,
                limits.max_declared_vertices,
                &format!("{p}.source"),
            )?;
            add3d(
                &mut result.declared_triangles,
                counts.1,
                limits.max_declared_triangles,
                &format!("{p}.source"),
            )?;
            meshes.insert(mesh.id.as_str(), counts);
        }
        // Remember the shadow policy in the existing identifier map rather than rescanning per object.
        let mut materials = std::collections::BTreeMap::new();
        for (index, material) in self.materials.iter().enumerate() {
            let p = format!("{path}.materials[{index}]");
            id3d(&material.id, &format!("{p}.id"))?;
            require3d(
                materials
                    .insert(
                        material.id.as_str(),
                        matches!(material.alpha, AlphaMode3d::Blend {}),
                    )
                    .is_none(),
                &format!("{p}.id"),
                "duplicate material identifier",
            )?;
            if let Some(pbr) = material.pbr {
                range3d(
                    f64::from(pbr.metallic),
                    0.0,
                    1.0,
                    &format!("{p}.pbr.metallic"),
                )?;
                range3d(
                    f64::from(pbr.roughness),
                    0.0,
                    1.0,
                    &format!("{p}.pbr.roughness"),
                )?;
                // Emission is a linear material factor, not encoded sRGB.
                color3d(&pbr.emissive_rgb, &format!("{p}.pbr.emissive_rgb"))?;
                range3d(
                    f64::from(pbr.normal_scale),
                    -1_048_576.0,
                    1_048_576.0,
                    &format!("{p}.pbr.normal_scale"),
                )?;
                range3d(f64::from(pbr.sheen), 0.0, 1.0, &format!("{p}.pbr.sheen"))?;
                range3d(
                    f64::from(pbr.bump_strength),
                    0.0,
                    1.0,
                    &format!("{p}.pbr.bump_strength"),
                )?;
                range3d(
                    f64::from(pbr.bump_scale),
                    0.1,
                    256.0,
                    &format!("{p}.pbr.bump_scale"),
                )?;
                require3d(
                    pbr.toon_bands == 0 || (2..=16).contains(&pbr.toon_bands),
                    &format!("{p}.pbr.toon_bands"),
                    "toon_bands must be 0 (disabled) or 2..=16",
                )?;
                range3d(
                    f64::from(pbr.outline),
                    0.0,
                    1.0,
                    &format!("{p}.pbr.outline"),
                )?;
                range3d(
                    f64::from(pbr.transmission),
                    0.0,
                    1.0,
                    &format!("{p}.pbr.transmission"),
                )?;
                range3d(f64::from(pbr.ior), 1.0, 2.5, &format!("{p}.pbr.ior"))?;
                range3d(pbr.clearcoat.into(), 0., 1., &format!("{p}.pbr.clearcoat"))?;
                if let Some(s) = pbr.skin {
                    let path = format!("{p}.pbr.skin");
                    require3d(
                        pbr.transmission == 0.
                            && pbr.metallic == 0.
                            && pbr.diffusion_rgb == [0.; 3],
                        &path,
                        "skin replaces diffusion, transmission and metallic shading",
                    )?;
                    range3d(s.epidermis_depth.into(), 0., 10000., &path)?;
                    range3d(
                        s.anisotropy.into(),
                        -f64::from(0.99_f32),
                        f64::from(0.99_f32),
                        &path,
                    )?;
                    for x in [
                        s.epidermis_absorption,
                        s.epidermis_scattering,
                        s.dermis_absorption,
                        s.dermis_scattering,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        range3d(x.into(), 0., 10000., &path)?;
                    }
                }
                for (name, channels) in [
                    ("absorption_rgb", pbr.absorption_rgb),
                    ("diffusion_rgb", pbr.diffusion_rgb),
                ] {
                    for (i, x) in channels.into_iter().enumerate() {
                        range3d(x.into(), 0., 10000., &format!("{p}.pbr.{name}[{i}]"))?;
                    }
                }
            }
            color3d(&material.base_rgba, &format!("{p}.base_rgba"))?;
            color3d(&material.specular_rgb, &format!("{p}.specular_rgb"))?;
            range3d(material.diffuse, 0.0, 1.0, &format!("{p}.diffuse"))?;
            range3d(material.shininess, 1.0, 256.0, &format!("{p}.shininess"))?;
            if let AlphaMode3d::Mask { cutoff } = material.alpha {
                range3d(cutoff, 0.0, 1.0, &format!("{p}.alpha.cutoff"))?;
            }
        }
        let mut objects = BTreeSet::new();
        for (index, object) in self.objects.iter().enumerate() {
            let p = format!("{path}.objects[{index}]");
            id3d(&object.id, &format!("{p}.id"))?;
            require3d(
                objects.insert(object.id.as_str()),
                &format!("{p}.id"),
                "duplicate object identifier",
            )?;
            id3d(&object.mesh, &format!("{p}.mesh"))?;
            id3d(&object.material, &format!("{p}.material"))?;
            let counts = meshes
                .get(object.mesh.as_str())
                .ok_or_else(|| SourceError3d {
                    path: format!("{p}.mesh"),
                    message: "unknown mesh reference".into(),
                })?;
            require3d(
                materials.contains_key(object.material.as_str()),
                &format!("{p}.material"),
                "unknown material reference",
            )?;
            // A depth-only shadow cannot represent partial transmission; reject rather than
            // silently turning a transparent caster into an opaque shadow.
            if object.casts_shadow && materials.get(object.material.as_str()) == Some(&true) {
                return Err(SourceError3d {
                    path: format!("{p}.casts_shadow"),
                    message: "blend materials cannot cast depth-only shadows".into(),
                });
            }
            add3d(
                &mut result.object_vertex_instances,
                counts.0,
                limits.max_object_vertex_instances,
                &p,
            )?;
            add3d(
                &mut result.object_triangle_instances,
                counts.1,
                limits.max_object_triangle_instances,
                &p,
            )?;
            if object.casts_shadow {
                add3d(
                    &mut result.potential_caster_triangle_instances,
                    counts.1,
                    limits.max_object_triangle_instances,
                    &p,
                )?;
            }
            transform3d(&object.transform, &format!("{p}.transform"))?;
            scalar_tracks3d(
                &object.animations.translation,
                false,
                duration_frames,
                limits,
                &mut result,
                &format!("{p}.animations.translation"),
            )?;
            scalar_tracks3d(
                &object.animations.scale,
                true,
                duration_frames,
                limits,
                &mut result,
                &format!("{p}.animations.scale"),
            )?;
            rotation_keys3d(
                &object.animations.rotation,
                duration_frames,
                limits,
                &mut result,
                &format!("{p}.animations.rotation"),
            )?;
        }
        pose3d(&self.camera.pose, &format!("{path}.camera.pose"))?;
        projection3d(
            self.camera.projection,
            self.camera.near,
            self.camera.far,
            self.width,
            self.height,
            &format!("{path}.camera"),
        )?;
        if let Some(id) = self.camera.focus_object.as_deref() {
            id3d(id, &format!("{path}.camera.focus_object"))?;
            require3d(
                self.camera.depth_of_field.is_some(),
                &format!("{path}.camera.focus_object"),
                "focus tracking requires depth of field",
            )?;
            require3d(
                self.objects.iter().any(|object| object.id == id),
                &format!("{path}.camera.focus_object"),
                "focus object does not exist",
            )?;
        }
        if let Some(lens) = self.camera.depth_of_field {
            // This first implementation never silently trades away Fixed4 spatial antialiasing.
            require3d(
                self.samples == SpatialSamples3d::Center,
                &format!("{path}.camera.depth_of_field"),
                "depth of field requires center spatial sampling",
            )?;
            require3d(
                matches!(self.camera.projection, Projection3d::Perspective { .. }),
                &format!("{path}.camera.depth_of_field"),
                "depth of field requires perspective projection",
            )?;
            positive3d(
                lens.aperture_radius,
                &format!("{path}.camera.depth_of_field.aperture_radius"),
            )?;
            positive3d(
                lens.focus_distance,
                &format!("{path}.camera.depth_of_field.focus_distance"),
            )?;
            require3d(
                lens.focus_distance > self.camera.near && lens.focus_distance < self.camera.far,
                &format!("{path}.camera.depth_of_field.focus_distance"),
                "focus must lie within camera clip range",
            )?;
        }
        if let Some(atmo) = self.camera.atmosphere {
            range3d(
                f64::from(atmo.fog_density),
                0.0,
                2.0,
                &format!("{path}.camera.atmosphere.fog_density"),
            )?;
            require3d(
                atmo.fog_start.is_finite() && atmo.fog_start >= 0.0,
                &format!("{path}.camera.atmosphere.fog_start"),
                "fog_start must be finite and non-negative",
            )?;
            color3d(
                &atmo.fog_color_rgb,
                &format!("{path}.camera.atmosphere.fog_color_rgb"),
            )?;
            range3d(
                f64::from(atmo.ground_reflection),
                0.0,
                1.0,
                &format!("{path}.camera.atmosphere.ground_reflection"),
            )?;
            range3d(
                f64::from(atmo.ground_horizon),
                0.2,
                0.95,
                &format!("{path}.camera.atmosphere.ground_horizon"),
            )?;
            range3d(
                f64::from(atmo.ssao_strength),
                0.0,
                1.0,
                &format!("{path}.camera.atmosphere.ssao_strength"),
            )?;
            range3d(
                f64::from(atmo.ssao_radius),
                1.0,
                24.0,
                &format!("{path}.camera.atmosphere.ssao_radius"),
            )?;
        }
        scalar_tracks3d(
            &self.camera.animations.translation,
            false,
            duration_frames,
            limits,
            &mut result,
            &format!("{path}.camera.animations.translation"),
        )?;
        rotation_keys3d(
            &self.camera.animations.rotation,
            duration_frames,
            limits,
            &mut result,
            &format!("{path}.camera.animations.rotation"),
        )?;
        let mut lights = BTreeSet::new();
        for (index, light) in self.lights.iter().enumerate() {
            let p = format!("{path}.lights[{index}]");
            id3d(&light.id, &format!("{p}.id"))?;
            require3d(
                lights.insert(light.id.as_str()),
                &format!("{p}.id"),
                "duplicate light identifier",
            )?;
            quaternion3d(&light.rotation_xyzw, &format!("{p}.rotation_xyzw"))?;
            rotation_keys3d(
                &light.rotation_keys,
                duration_frames,
                limits,
                &mut result,
                &format!("{p}.rotation_keys"),
            )?;
            color3d(&light.linear_rgb, &format!("{p}.linear_rgb"))?;
            range3d(light.intensity, 0.0, 64.0, &format!("{p}.intensity"))?;
            scalar_keys3d(
                &light.intensity_keys,
                ScalarDomain3d::Intensity,
                duration_frames,
                limits,
                &mut result,
                &format!("{p}.intensity_keys"),
            )?;
            require3d(
                light.emitter.is_some() || light.position_tracks.is_empty(),
                &format!("{p}.position_tracks"),
                "position tracks require a point or spot emitter",
            )?;
            scalar_tracks3d(
                &light.position_tracks,
                false,
                duration_frames,
                limits,
                &mut result,
                &format!("{p}.position_tracks"),
            )?;
            for track in &light.position_tracks {
                for key in &track.keyframes {
                    require3d(
                        key.value.abs() <= 1.0e12,
                        &format!("{p}.position_tracks"),
                        "point and spot coordinates must be within +/-1e12",
                    )?;
                }
            }
            if let Some(emitter) = light.emitter {
                let (position, range) = match emitter {
                    PunctualEmitter3d::Point { position, range } => (position, range),
                    PunctualEmitter3d::Spot {
                        position,
                        range,
                        inner_cone_radians,
                        outer_cone_radians,
                    } => {
                        // Narrow cones must remain ordered after conversion to GPU precision.
                        require3d(
                            inner_cone_radians.is_finite()
                                && outer_cone_radians.is_finite()
                                && inner_cone_radians >= 0.0
                                && inner_cone_radians < outer_cone_radians
                                && outer_cone_radians <= std::f64::consts::FRAC_PI_2
                                && (inner_cone_radians.cos() as f32)
                                    > (outer_cone_radians.cos() as f32),
                            &format!("{p}.emitter"),
                            "spot cone angles must be finite, ordered and distinct at f32 precision",
                        )?;
                        (position, range)
                    }
                };
                require3d(
                    position.iter().all(|v| v.is_finite() && v.abs() <= 1.0e12),
                    &format!("{p}.emitter.position"),
                    "point and spot coordinates must be finite and within +/-1e12",
                )?;
                if let Some(range) = range {
                    require3d(
                        range.is_finite()
                            && range > 0.0
                            && range <= 1.0e12
                            && (range as f32).is_finite()
                            && (range as f32) > 0.0,
                        &format!("{p}.emitter.range"),
                        "point and spot range must be positive and representable in f32",
                    )?;
                }
                require3d(
                    matches!(light.shadow, Shadow3d::None {}),
                    &format!("{p}.shadow"),
                    "point and spot shadows are not supported",
                )?;
            }
            if let Shadow3d::Orthographic {
                origin,
                origin_translation_tracks,
                vertical_span,
                near,
                far,
                resolution,
                bias_ndc,
                filter: _,
            } = &light.shadow
            {
                add3d(&mut result.shadow_lights, 1, 1, &format!("{p}.shadow"))?;
                finite3d(origin, &format!("{p}.shadow.origin"))?;
                scalar_tracks3d(
                    origin_translation_tracks,
                    false,
                    duration_frames,
                    limits,
                    &mut result,
                    &format!("{p}.shadow.origin_translation_tracks"),
                )?;
                require3d(
                    *resolution > 0 && *resolution <= limits.max_shadow_axis,
                    &format!("{p}.shadow.resolution"),
                    "shadow map axis exceeds its positive source limit",
                )?;
                let texels = u64::from(*resolution)
                    .checked_mul(u64::from(*resolution))
                    .ok_or_else(|| SourceError3d {
                        path: format!("{p}.shadow.resolution"),
                        message: "shadow texel count overflow".into(),
                    })?;
                add3d(
                    &mut result.shadow_texels,
                    texels,
                    limits.max_shadow_texels,
                    &format!("{p}.shadow.resolution"),
                )?;
                projection3d(
                    Projection3d::Orthographic {
                        vertical_span: *vertical_span,
                    },
                    *near,
                    *far,
                    *resolution,
                    *resolution,
                    &format!("{p}.shadow"),
                )?;
                range3d(*bias_ndc, 0.0, 0.05, &format!("{p}.shadow.bias_ndc"))?;
                // The evaluated view must use the light's same quaternion, so no independent
                // shadow-orientation field or approximate alignment constraint exists.
            }
        }
        // The caller must aggregate these counts across all sources/masks/unused definitions before caching.
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pose() -> Pose3d {
        Pose3d {
            translation: [0.0, 0.0, 5.0],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
        }
    }
    fn material() -> Material3d {
        Material3d {
            pbr: None,
            id: "mat".into(),
            base_rgba: [1.0; 4],
            alpha: AlphaMode3d::Opaque {},
            diffuse: 1.0,
            specular_rgb: [0.1; 3],
            shininess: 32.0,
            cull: CullMode3d::Back,
        }
    }
    fn object(id: &str, mesh: &str) -> Object3d {
        Object3d {
            id: id.into(),
            mesh: mesh.into(),
            material: "mat".into(),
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
        }
    }
    fn scene() -> Scene3d {
        Scene3d {
            environment_asset: None,
            width: 16,
            height: 8,
            clear_rgba: [0.0; 4],
            samples: SpatialSamples3d::Fixed4,
            meshes: vec![],
            materials: vec![],
            objects: vec![],
            camera: Camera3d {
                focus_object: None,
                depth_of_field: None,
                atmosphere: None,
                pose: pose(),
                animations: PoseAnimation3d {
                    translation: vec![],
                    rotation: vec![],
                },
                projection: Projection3d::Perspective {
                    vertical_fov_degrees: 60.0,
                },
                near: 0.1,
                far: 100.0,
            },
            ambient_rgb: [0.1; 3],
            lights: vec![],
        }
    }
    fn validate(scene: &Scene3d) -> Result3d<SourceAdmission3d> {
        scene.validate_source(300, &SourceLimits3d::default(), "scene3d")
    }
    #[test]
    fn pbr_style_channels_default_cleanly_and_validate_bounds() {
        let missing: PbrMaterial3d = serde_json::from_value(serde_json::json!({
            "metallic": 0.2, "roughness": 0.8
        }))
        .unwrap();
        assert_eq!(missing.sheen, 0.0);
        assert_eq!(missing.bump_strength, 0.0);
        assert_eq!(missing.bump_scale, 8.0);
        assert_eq!(missing.toon_bands, 0);
        let serialized = serde_json::to_value(missing).unwrap();
        assert!(serialized.get("sheen").is_none());
        assert!(serialized.get("bump_strength").is_none());
        assert!(serialized.get("bump_scale").is_none());
        assert!(serialized.get("toon_bands").is_none());

        let mut source = scene();
        let mut mat = material();
        mat.pbr = Some(PbrMaterial3d {
            metallic: 0.1,
            roughness: 0.7,
            sheen: 0.75,
            bump_strength: 0.4,
            bump_scale: 16.0,
            toon_bands: 4,
            ..Default::default()
        });
        source.materials.push(mat);
        assert!(validate(&source).is_ok());

        for bad in [
            PbrMaterial3d {
                sheen: 1.1,
                ..Default::default()
            },
            PbrMaterial3d {
                bump_strength: -0.1,
                ..Default::default()
            },
            PbrMaterial3d {
                bump_scale: 0.05,
                ..Default::default()
            },
            PbrMaterial3d {
                toon_bands: 1,
                ..Default::default()
            },
            PbrMaterial3d {
                toon_bands: 17,
                ..Default::default()
            },
        ] {
            source.materials[0].pbr = Some(bad);
            assert!(validate(&source).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn pbr_emissive_is_optional_linear_and_bounded() {
        let missing: PbrMaterial3d = serde_json::from_value(serde_json::json!({
            "metallic": 0.5, "roughness": 0.25
        }))
        .unwrap();
        assert_eq!(missing.emissive_rgb, [0.0; 3]);
        assert!(
            serde_json::to_value(missing)
                .unwrap()
                .get("emissive_rgb")
                .is_none()
        );
        let colored: PbrMaterial3d = serde_json::from_value(serde_json::json!({
            "metallic": 0.5, "roughness": 0.25, "emissive_rgb": [0.1, 0.5, 1.0]
        }))
        .unwrap();
        assert_eq!(colored.emissive_rgb, [0.1, 0.5, 1.0]);
        assert_eq!(
            serde_json::from_value::<PbrMaterial3d>(serde_json::to_value(colored).unwrap())
                .unwrap(),
            colored
        );
        for invalid in [serde_json::Value::Null, serde_json::json!([0.0, 1.0])] {
            assert!(
                serde_json::from_value::<PbrMaterial3d>(serde_json::json!({
                    "metallic": 0.5, "roughness": 0.25, "emissive_rgb": invalid
                }))
                .is_err()
            );
        }
        let mut source = scene();
        let mut mat = material();
        mat.pbr = Some(colored);
        source.materials.push(mat);
        assert!(validate(&source).is_ok());
        for invalid in [-0.1, 1.01, f32::NAN, f32::INFINITY] {
            source.materials[0].pbr.as_mut().unwrap().emissive_rgb[1] = invalid;
            assert!(validate(&source).is_err());
        }
    }
    #[test]
    fn pbr_normal_scale_defaults_to_one_and_accepts_signed_finite_range() {
        let default: PbrMaterial3d = serde_json::from_value(serde_json::json!({
            "metallic": 0.5, "roughness": 0.25
        }))
        .unwrap();
        assert_eq!(default.normal_scale, 1.0);
        assert!(
            serde_json::to_value(default)
                .unwrap()
                .get("normal_scale")
                .is_none()
        );
        assert!(
            serde_json::from_value::<PbrMaterial3d>(serde_json::json!({
                "metallic":0.5,"roughness":0.25,"normal_scale":null
            }))
            .is_err()
        );
        let mut source = scene();
        let mut mat = material();
        mat.pbr = Some(default);
        source.materials.push(mat);
        for value in [-1_048_576.0, -0.5, 0.0, 0.5, 1_048_576.0] {
            source.materials[0].pbr.as_mut().unwrap().normal_scale = value;
            assert!(validate(&source).is_ok(), "{value}");
        }
        for value in [-1_048_577.0, 1_048_577.0, f32::NAN, f32::INFINITY] {
            source.materials[0].pbr.as_mut().unwrap().normal_scale = value;
            assert!(validate(&source).is_err(), "{value}");
        }
    }
    fn shadow() -> Shadow3d {
        Shadow3d::Orthographic {
            origin: pose().translation,
            origin_translation_tracks: vec![],
            vertical_span: 10.0,
            near: 0.1,
            far: 100.0,
            resolution: 16,
            bias_ndc: 0.001,
            filter: ShadowFilter3d::Pcf3x3,
        }
    }
    fn light(id: &str) -> DirectionalLight3d {
        DirectionalLight3d {
            position_tracks: Vec::new(),
            emitter: None,
            id: id.into(),
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: vec![],
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            intensity_keys: vec![],
            shadow: Shadow3d::None {},
        }
    }

    #[test]
    fn punctual_position_tracks_obey_axes_limits_duration_and_shared_key_budget() {
        let mut value = scene();
        let mut source = light("moving");
        source.position_tracks = vec![AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![key(0, 0.0), key(5, 2.0)],
        }];
        value.lights.push(source);
        // A direction has no world-space position to animate.
        assert!(validate(&value).is_err());
        value.lights[0].emitter = Some(PunctualEmitter3d::Point {
            position: [1.0, 2.0, 3.0],
            range: None,
        });
        assert!(validate(&value).is_ok());
        let duplicate = value.lights[0].position_tracks[0].clone();
        value.lights[0].position_tracks.push(duplicate);
        assert!(validate(&value).unwrap_err().message.contains("duplicate"));
        value.lights[0].position_tracks.pop();
        value.lights[0].position_tracks[0].keyframes[1].value = 1.0e13;
        assert!(validate(&value).is_err());
        value.lights[0].position_tracks[0].keyframes[1].value = 2.0;
        value.lights[0].position_tracks[0].keyframes[1].frame = 301;
        assert!(validate(&value).is_err());
        value.lights[0].position_tracks[0].keyframes[1].frame = 5;
        let limits = SourceLimits3d {
            max_animation_keys: 1,
            ..SourceLimits3d::default()
        };
        assert!(value.validate_source(300, &limits, "native").is_err());
    }

    #[test]
    fn punctual_lights_validate_spatial_range_cones_and_shadow_policy() {
        let mut value = scene();
        let mut source = light("point");
        source.emitter = Some(PunctualEmitter3d::Point {
            position: [1.0, -2.0, 3.0],
            range: Some(8.0),
        });
        value.lights.push(source);
        assert!(validate(&value).is_ok());
        for emitter in [
            PunctualEmitter3d::Point {
                position: [f64::NAN, 0.0, 0.0],
                range: None,
            },
            PunctualEmitter3d::Point {
                position: [1.0e13, 0.0, 0.0],
                range: None,
            },
            PunctualEmitter3d::Point {
                position: [0.0; 3],
                range: Some(0.0),
            },
            PunctualEmitter3d::Point {
                position: [0.0; 3],
                range: Some(f64::MIN_POSITIVE),
            },
            PunctualEmitter3d::Spot {
                position: [0.0; 3],
                range: None,
                inner_cone_radians: 0.0,
                outer_cone_radians: 1.0e-12,
            },
            PunctualEmitter3d::Spot {
                position: [0.0; 3],
                range: None,
                inner_cone_radians: 1.0,
                outer_cone_radians: 0.5,
            },
            PunctualEmitter3d::Spot {
                position: [0.0; 3],
                range: None,
                inner_cone_radians: 0.0,
                outer_cone_radians: 1.7,
            },
        ] {
            value.lights[0].emitter = Some(emitter);
            assert!(validate(&value).is_err(), "{emitter:?}");
        }
        value.lights[0].emitter = Some(PunctualEmitter3d::Spot {
            position: [0.0; 3],
            range: None,
            inner_cone_radians: 0.0,
            outer_cone_radians: std::f64::consts::FRAC_PI_2,
        });
        assert!(validate(&value).is_ok());
        value.lights[0].shadow = shadow();
        assert!(validate(&value).unwrap_err().message.contains("shadows"));
    }
    fn key(frame: u64, value: f64) -> Keyframe {
        Keyframe {
            frame,
            value,
            easing: Easing::Linear,
        }
    }
    #[test]
    fn lens_requires_center_perspective_and_charges_four_passes() {
        let mut source = scene();
        source.camera.depth_of_field = Some(DepthOfField3d {
            aperture_radius: 0.1,
            focus_distance: 5.0,
            post_process: false,
        });
        assert!(validate(&source).is_err());
        source.samples = SpatialSamples3d::Center;
        assert_eq!(validate(&source).unwrap().spatial_samples, 4);
        source.camera.depth_of_field.as_mut().unwrap().post_process = true;
        assert_eq!(validate(&source).unwrap().spatial_samples, 1);
        source.camera.depth_of_field.as_mut().unwrap().post_process = false;
        source.camera.projection = Projection3d::Orthographic { vertical_span: 2.0 };
        assert!(validate(&source).is_err());
        source.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: 60.0,
        };
        source
            .camera
            .depth_of_field
            .as_mut()
            .unwrap()
            .focus_distance = 0.1;
        assert!(validate(&source).is_err());
        source
            .camera
            .depth_of_field
            .as_mut()
            .unwrap()
            .focus_distance = 5.0;
        source
            .camera
            .depth_of_field
            .as_mut()
            .unwrap()
            .aperture_radius = f64::NAN;
        assert!(validate(&source).is_err());
    }

    #[test]
    fn clear_only_viewport_is_explicit_and_has_no_geometry_counts() {
        let admitted = validate(&scene()).unwrap();
        assert_eq!(admitted.native_pixels, 128);
        assert_eq!(admitted.spatial_samples, 4);
        assert_eq!(admitted.declared_triangles, 0);
        assert_eq!(admitted.shadow_texels, 0);
    }
    #[test]
    fn native_uhd_is_admitted_but_pixel_and_caller_limits_remain_binding() {
        let mut value = scene();
        value.width = 3840;
        value.height = 2160;
        assert_eq!(validate(&value).unwrap().native_pixels, 8_294_400);
        let limits = SourceLimits3d {
            max_native_pixels: 4_194_304,
            ..SourceLimits3d::default()
        };
        assert!(value.validate_source(300, &limits, "s").is_err());
        value.width = 4096;
        value.height = 2048;
        assert_eq!(
            validate(&value).unwrap().native_pixels,
            MAX_NATIVE_PIXELS_3D
        );
        value.height += 1;
        assert!(validate(&value).is_err());
    }
    #[test]
    fn direct_mesh_admission_enforces_procedural_budget_boundaries() {
        let source = MeshSource3d::Box {
            size: [2.0, 4.0, 6.0],
        };
        let limits = SourceLimits3d::default();
        assert_eq!(
            admit_mesh_source(&source, &limits, "mesh").unwrap(),
            MeshSourceAdmission3d {
                vertices: 24,
                triangles: 12
            }
        );
        // A direct geometry caller must obey the same source caps as the scene traversal.
        assert!(
            admit_mesh_source(
                &source,
                &SourceLimits3d {
                    max_declared_vertices: 23,
                    ..limits
                },
                "mesh"
            )
            .is_err()
        );
        assert!(
            admit_mesh_source(
                &source,
                &SourceLimits3d {
                    max_declared_triangles: 11,
                    ..limits
                },
                "mesh"
            )
            .is_err()
        );
        assert!(
            admit_mesh_source(
                &source,
                &SourceLimits3d {
                    max_declared_vertices: u64::MAX,
                    ..limits
                },
                "mesh"
            )
            .is_err()
        );
    }
    #[test]
    fn direct_mesh_admission_checks_payload_even_without_scene_objects() {
        let mut vertices = vec![Vertex3d {
            position: [0.0; 3],
            normal: [f64::MAX, 0.0, 0.0],
            color: [1.0; 4],
        }];
        let limits = SourceLimits3d::default();
        let source = MeshSource3d::Indexed {
            vertices: vertices.clone(),
            triangles: vec![[0, 0, 0]],
        };
        assert_eq!(
            admit_mesh_source(&source, &limits, "mesh").unwrap(),
            MeshSourceAdmission3d {
                vertices: 1,
                triangles: 1
            }
        );
        vertices[0].normal = [0.0; 3];
        let invalid = MeshSource3d::Indexed {
            vertices,
            triangles: vec![[0, 0, 0]],
        };
        assert!(
            admit_mesh_source(&invalid, &limits, "mesh")
                .unwrap_err()
                .path
                .ends_with(".normal")
        );
        let MeshSource3d::Indexed { vertices, .. } = source else {
            unreachable!()
        };
        let invalid_index = MeshSource3d::Indexed {
            vertices,
            triangles: vec![[0, 0, 1]],
        };
        assert!(admit_mesh_source(&invalid_index, &limits, "mesh").is_err());
    }
    #[test]
    fn counts_include_unused_meshes_and_each_shared_mesh_object() {
        let mut value = scene();
        value.materials.push(material());
        value.meshes = vec![
            Mesh3d {
                id: "box".into(),
                source: MeshSource3d::Box { size: [1.0; 3] },
            },
            Mesh3d {
                id: "plane".into(),
                source: MeshSource3d::Plane { size: [1.0; 2] },
            },
            Mesh3d {
                id: "sphere".into(),
                source: MeshSource3d::UvSphere {
                    radius: 1.0,
                    longitudes: 3,
                    latitudes: 2,
                },
            },
        ];
        value.objects = vec![
            object("a", "box"),
            object("b", "sphere"),
            object("c", "sphere"),
        ];
        let counts = validate(&value).unwrap();
        assert_eq!(counts.declared_vertices, 34);
        assert_eq!(counts.declared_triangles, 20);
        assert_eq!(counts.object_vertex_instances, 36);
        assert_eq!(counts.object_triangle_instances, 24);
        assert_eq!(counts.potential_caster_triangle_instances, 24);
    }
    #[test]
    fn unused_index_and_normal_errors_are_not_hidden_by_empty_objects() {
        let mut value = scene();
        value.meshes.push(Mesh3d {
            id: "unused".into(),
            source: MeshSource3d::Indexed {
                vertices: vec![Vertex3d {
                    position: [0.0; 3],
                    normal: [f64::MAX, f64::MAX, 0.0],
                    color: [1.0; 4],
                }],
                triangles: vec![[0, 0, 0]],
            },
        });
        assert!(validate(&value).is_ok());
        if let MeshSource3d::Indexed { triangles, .. } = &mut value.meshes[0].source {
            triangles[0][2] = 1;
        }
        assert!(validate(&value).unwrap_err().path.ends_with("triangles[0]"));
        if let MeshSource3d::Indexed {
            vertices,
            triangles,
        } = &mut value.meshes[0].source
        {
            triangles[0][2] = 0;
            vertices[0].normal = [0.0; 3];
        }
        assert!(
            validate(&value)
                .unwrap_err()
                .path
                .ends_with("vertices[0].normal")
        );
    }
    #[test]
    fn source_caps_are_checked_before_procedural_generation() {
        let mut value = scene();
        value.meshes.push(Mesh3d {
            id: "sphere".into(),
            source: MeshSource3d::UvSphere {
                radius: 1.0,
                longitudes: 256,
                latitudes: 129,
            },
        });
        let counts = validate(&value).unwrap();
        assert_eq!(counts.declared_triangles, 65_536);
        let limits = SourceLimits3d {
            max_declared_triangles: 65_535,
            ..SourceLimits3d::default()
        };
        assert!(value.validate_source(300, &limits, "scene3d").is_err());
        value.meshes[0].source = MeshSource3d::UvSphere {
            radius: 1.0,
            longitudes: u32::MAX,
            latitudes: 2,
        };
        assert!(validate(&value).unwrap_err().path.ends_with("longitudes"));
    }
    #[test]
    fn shared_source_does_not_evade_instance_triangle_limits() {
        let mut value = scene();
        value.materials.push(material());
        value.meshes.push(Mesh3d {
            id: "box".into(),
            source: MeshSource3d::Box { size: [1.0; 3] },
        });
        value.objects = vec![
            object("a", "box"),
            object("b", "box"),
            object("c", "box"),
            object("d", "box"),
        ];
        let mut limits = SourceLimits3d {
            max_object_triangle_instances: 48,
            ..SourceLimits3d::default()
        };
        assert!(value.validate_source(300, &limits, "scene3d").is_ok());
        limits.max_object_triangle_instances = 47;
        assert!(value.validate_source(300, &limits, "scene3d").is_err());
    }
    #[test]
    fn normalization_handles_extreme_finite_directions_without_squaring_them() {
        let huge = normalize_source_direction3d([f64::MAX, f64::MAX, 0.0], "n").unwrap();
        assert!((huge[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-15);
        assert_eq!(
            normalize_source_direction3d([f64::from_bits(1), 0.0, 0.0], "n").unwrap(),
            [1.0, 0.0, 0.0]
        );
        assert!(normalize_source_direction3d([0.0; 3], "n").is_err());
        assert!(normalize_source_direction3d([f64::NAN, 1.0, 0.0], "n").is_err());
    }
    #[test]
    fn authored_quaternions_are_admitted_before_normalization() {
        let mut value = scene();
        value.camera.pose.rotation_xyzw = [0.0, 0.0, 0.0, -1.0];
        assert!(validate(&value).is_ok());
        value.camera.pose.rotation_xyzw = [0.0, 0.0, 0.0, 2.0];
        assert!(validate(&value).is_err());
        value.camera.pose.rotation_xyzw = [0.0, 0.0, 0.0, 1.0 + QUATERNION_UNIT_TOLERANCE * 0.5];
        assert!(validate(&value).is_ok());
        value.camera.pose.rotation_xyzw[0] = f64::MAX;
        assert!(validate(&value).is_err());
    }
    #[test]
    fn negative_scale_is_legal_but_singular_static_and_key_values_are_not() {
        let mut value = scene();
        value.materials.push(material());
        value.meshes.push(Mesh3d {
            id: "box".into(),
            source: MeshSource3d::Box { size: [1.0; 3] },
        });
        value.objects.push(object("obj", "box"));
        value.objects[0].transform.scale = [-1.0, 1.0, 1.0];
        assert!(validate(&value).is_ok());
        value.objects[0].animations.scale.push(AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![key(0, -1.0), key(300, -2.0)],
        });
        assert!(validate(&value).is_ok());
        value.objects[0].animations.scale[0].keyframes[1].value = 0.0;
        assert!(validate(&value).is_err());
        value.objects[0].animations.scale.clear();
        value.objects[0].transform.scale[1] = -0.0;
        assert!(validate(&value).is_err());
    }
    #[test]
    fn duration_keys_use_exact_u64_positions_and_global_key_budget() {
        let mut value = scene();
        value.camera.animations.translation = vec![AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![key(u64::MAX - 1, 1.0), key(u64::MAX, 2.0)],
        }];
        assert_eq!(
            value
                .validate_source(u64::MAX, &SourceLimits3d::default(), "s")
                .unwrap()
                .animation_keys,
            2
        );
        assert!(
            value
                .validate_source(u64::MAX - 1, &SourceLimits3d::default(), "s")
                .is_err()
        );
        let limits = SourceLimits3d {
            max_animation_keys: 1,
            ..SourceLimits3d::default()
        };
        assert!(value.validate_source(u64::MAX, &limits, "s").is_err());
    }
    #[test]
    fn duplicate_axis_and_overshooting_rotation_easing_reject() {
        let mut value = scene();
        let track = AxisTrack3d {
            axis: Axis3d::X,
            keyframes: vec![key(0, 1.0)],
        };
        value.camera.animations.translation = vec![track.clone(), track];
        assert!(validate(&value).is_err());
        value.camera.animations.translation.clear();
        value.camera.animations.rotation = vec![QuaternionKeyframe3d {
            frame: 0,
            value_xyzw: [0.0, 0.0, 0.0, 1.0],
            easing: Easing::Elastic,
        }];
        assert!(validate(&value).is_err());
        value.camera.animations.rotation[0].easing = Easing::Step;
        assert!(validate(&value).is_ok());
    }
    #[test]
    fn explicit_shadow_frustum_is_bounded_and_shares_the_light_orientation() {
        let mut value = scene();
        let mut source = light("key");
        source.shadow = shadow();
        value.lights.push(source.clone());
        assert_eq!(validate(&value).unwrap().shadow_texels, 256);
        value.lights[0].rotation_xyzw = [
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
        ];
        // Changing the light orientation cannot contradict an independently authored shadow orientation.
        assert!(validate(&value).is_ok());
        let encoded = serde_json::to_value(&value.lights[0]).unwrap();
        assert!(encoded["shadow"].get("camera").is_none());
        assert!(encoded["shadow"].get("rotation_xyzw").is_none());
        value.lights[0] = source.clone();
        source.id = "second".into();
        value.lights.push(source);
        assert!(validate(&value).is_err());
        value.lights.pop();
        if let Shadow3d::Orthographic { bias_ndc, .. } = &mut value.lights[0].shadow {
            *bias_ndc = 0.051;
        }
        assert!(validate(&value).is_err());
    }
    #[test]
    fn dormant_materials_refs_ids_and_tagged_extra_fields_stay_strict() {
        let mut value = scene();
        value.materials.push(material());
        value.materials[0].base_rgba[0] = f32::NAN;
        assert!(validate(&value).is_err());
        value.materials[0] = material();
        value.objects.push(object("obj", "missing"));
        assert!(validate(&value).unwrap_err().path.ends_with(".mesh"));
        assert!(
            serde_json::from_str::<AlphaMode3d>(r#"{"type":"opaque","ignored":true}"#).is_err()
        );
        assert!(serde_json::from_str::<Shadow3d>(r#"{"type":"none","resolution":1}"#).is_err());
        let mut document = serde_json::to_value(scene()).unwrap();
        document["camera"]
            .as_object_mut()
            .unwrap()
            .remove("animations");
        assert!(serde_json::from_value::<Scene3d>(document).is_err());
        let mut duplicate = scene();
        duplicate.materials = vec![material(), material()];
        assert!(
            validate(&duplicate)
                .unwrap_err()
                .message
                .contains("duplicate")
        );
    }
    #[test]
    fn lens_and_native_pixel_boundaries_reject_without_allocating_a_target() {
        let mut value = scene();
        let mut limits = SourceLimits3d {
            max_native_pixels: 128,
            ..SourceLimits3d::default()
        };
        assert!(value.validate_source(300, &limits, "s").is_ok());
        limits.max_native_pixels = 127;
        assert!(value.validate_source(300, &limits, "s").is_err());
        value.camera.far = value.camera.near;
        assert!(validate(&value).is_err());
        value.camera.far = 100.0;
        value.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: 180.0,
        };
        assert!(validate(&value).is_err());
        value.camera.projection = Projection3d::Orthographic {
            vertical_span: f64::from_bits(1),
        };
        assert!(validate(&value).is_err());
    }

    #[test]
    fn source_configuration_cannot_widen_the_schema_contract() {
        let limits = SourceLimits3d {
            max_viewport_axis: 4097,
            ..SourceLimits3d::default()
        };
        assert!(
            scene()
                .validate_source(300, &limits, "s")
                .unwrap_err()
                .path
                .ends_with("$source_limits")
        );
    }

    #[test]
    fn quaternion_keys_accept_antipodal_representations_but_not_duplicate_times() {
        let mut value = scene();
        value.camera.animations.rotation = vec![
            QuaternionKeyframe3d {
                frame: 0,
                value_xyzw: [0.0, 0.0, 0.0, 1.0],
                easing: Easing::Linear,
            },
            QuaternionKeyframe3d {
                frame: 300,
                value_xyzw: [0.0, 0.0, 0.0, -1.0],
                easing: Easing::Linear,
            },
        ];
        assert!(validate(&value).is_ok());
        value.camera.animations.rotation[1].frame = 0;
        assert!(validate(&value).unwrap_err().path.ends_with(".frame"));
        value.camera.animations.rotation[1].frame = 300;
        value.camera.animations.rotation[0].easing = Easing::CubicBezier {
            x1: 0.2,
            y1: -0.5,
            x2: 0.8,
            y2: 1.0,
        };
        assert!(validate(&value).unwrap_err().path.ends_with(".easing"));
    }

    fn moving_light() -> DirectionalLight3d {
        let mut value = light("moving");
        value.intensity = 0.0;
        value.rotation_keys = vec![
            QuaternionKeyframe3d {
                frame: 0,
                value_xyzw: [0.0, 0.0, 0.0, 1.0],
                easing: Easing::Linear,
            },
            QuaternionKeyframe3d {
                frame: 300,
                value_xyzw: [
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                ],
                easing: Easing::Step,
            },
        ];
        value.intensity_keys = vec![key(0, 0.0), key(300, 2.0)];
        value.shadow = shadow();
        if let Shadow3d::Orthographic {
            origin_translation_tracks,
            ..
        } = &mut value.shadow
        {
            origin_translation_tracks.push(AxisTrack3d {
                axis: Axis3d::X,
                keyframes: vec![key(0, 1.0), key(300, 3.0)],
            });
        }
        value
    }

    #[test]
    fn moving_light_and_shadow_origin_charge_all_declared_keys_even_without_objects() {
        let mut value = scene();
        value.lights.push(moving_light());
        let mut limits = SourceLimits3d {
            max_animation_keys: 6,
            ..SourceLimits3d::default()
        };
        let admitted = value.validate_source(300, &limits, "s").unwrap();
        assert_eq!(admitted.animation_keys, 6);
        assert_eq!(admitted.shadow_texels, 256);
        assert_eq!(admitted.potential_caster_triangle_instances, 0);
        limits.max_animation_keys = 5;
        assert!(value.validate_source(300, &limits, "s").is_err());
    }

    #[test]
    fn light_and_frustum_tracks_preserve_high_u64_key_positions() {
        let mut value = scene();
        let mut source = moving_light();
        source.rotation_keys[0].frame = u64::MAX - 1;
        source.rotation_keys[1].frame = u64::MAX;
        source.intensity_keys[0].frame = u64::MAX - 1;
        source.intensity_keys[1].frame = u64::MAX;
        if let Shadow3d::Orthographic {
            origin_translation_tracks,
            ..
        } = &mut source.shadow
        {
            origin_translation_tracks[0].keyframes[0].frame = u64::MAX - 1;
            origin_translation_tracks[0].keyframes[1].frame = u64::MAX;
        }
        value.lights.push(source);
        assert_eq!(
            value
                .validate_source(u64::MAX, &SourceLimits3d::default(), "s")
                .unwrap()
                .animation_keys,
            6
        );
        assert!(
            value
                .validate_source(u64::MAX - 1, &SourceLimits3d::default(), "s")
                .is_err()
        );
        value.lights[0].rotation_keys[1].frame = u64::MAX - 1;
        assert!(
            value
                .validate_source(u64::MAX, &SourceLimits3d::default(), "s")
                .unwrap_err()
                .path
                .ends_with(".frame")
        );
    }

    #[test]
    fn zero_intensity_does_not_hide_invalid_light_quaternions_or_keys() {
        let mut value = scene();
        let mut source = light("off");
        source.intensity = 0.0;
        source.rotation_xyzw = [0.0, 0.0, 0.0, 2.0];
        value.lights.push(source);
        assert!(
            validate(&value)
                .unwrap_err()
                .path
                .ends_with(".rotation_xyzw")
        );
        value.lights[0].rotation_xyzw = [0.0, 0.0, 0.0, 1.0];
        value.lights[0].rotation_keys = vec![QuaternionKeyframe3d {
            frame: 0,
            value_xyzw: [0.0, 0.0, 0.0, 2.0],
            easing: Easing::Linear,
        }];
        assert!(validate(&value).unwrap_err().path.ends_with(".value_xyzw"));
    }

    #[test]
    fn intensity_keys_reuse_scalar_time_and_easing_validation_with_bounded_values() {
        let mut value = scene();
        let mut source = light("key");
        source.intensity_keys = vec![key(0, 64.0)];
        value.lights.push(source);
        assert!(validate(&value).is_ok());
        for invalid in [-1.0, 64.01, f64::NAN, f64::INFINITY] {
            value.lights[0].intensity_keys[0].value = invalid;
            assert!(validate(&value).unwrap_err().path.ends_with(".value"));
        }
        value.lights[0].intensity_keys = vec![key(0, 0.0), key(0, 1.0)];
        assert!(validate(&value).unwrap_err().path.ends_with(".frame"));
        value.lights[0].intensity_keys = vec![Keyframe {
            frame: 0,
            value: 1.0,
            easing: Easing::Spring {
                mass: 0.0,
                stiffness: 1.0,
                damping: 1.0,
                initial_velocity: 0.0,
            },
        }];
        assert!(validate(&value).unwrap_err().path.ends_with(".easing"));
    }

    #[test]
    fn shadow_origin_uses_existing_finite_translation_and_unique_axis_rules() {
        let mut value = scene();
        let mut source = light("key");
        source.shadow = shadow();
        value.lights.push(source);
        if let Shadow3d::Orthographic { origin, .. } = &mut value.lights[0].shadow {
            origin[1] = f64::NAN;
        }
        assert!(validate(&value).unwrap_err().path.ends_with(".origin"));
        if let Shadow3d::Orthographic {
            origin,
            origin_translation_tracks,
            ..
        } = &mut value.lights[0].shadow
        {
            *origin = [0.0; 3];
            let track = AxisTrack3d {
                axis: Axis3d::X,
                keyframes: vec![key(0, 1.0)],
            };
            *origin_translation_tracks = vec![track.clone(), track];
        }
        assert!(validate(&value).unwrap_err().path.ends_with(".axis"));
        if let Shadow3d::Orthographic {
            origin_translation_tracks,
            ..
        } = &mut value.lights[0].shadow
        {
            origin_translation_tracks.pop();
            origin_translation_tracks[0].keyframes[0].value = f64::INFINITY;
        }
        assert!(validate(&value).unwrap_err().path.ends_with(".value"));
    }

    #[test]
    fn new_light_tracks_are_required_and_independent_shadow_pose_forms_reject() {
        let source = moving_light();
        let encoded = serde_json::to_value(&source).unwrap();
        for field in ["rotation_xyzw", "rotation_keys", "intensity_keys"] {
            let mut missing = encoded.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<DirectionalLight3d>(missing).is_err());
        }
        let mut old_direction = encoded.clone();
        old_direction["direction"] = serde_json::json!([0.0, 0.0, 1.0]);
        assert!(serde_json::from_value::<DirectionalLight3d>(old_direction).is_err());
        for field in ["origin", "origin_translation_tracks"] {
            let mut missing = encoded["shadow"].clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Shadow3d>(missing).is_err());
        }
        for field in ["camera", "rotation_xyzw"] {
            let mut independent = encoded["shadow"].clone();
            independent[field] = if field == "camera" {
                serde_json::to_value(pose()).unwrap()
            } else {
                serde_json::json!([0.0, 0.0, 0.0, 1.0])
            };
            assert!(serde_json::from_value::<Shadow3d>(independent).is_err());
        }
    }
}
