//! glTF 2.0 / GLB to native `scene3d` conversion.
//!
//! Pure: the only I/O is the caller-supplied external-buffer reader. The input
//! is treated as hostile; every offset, count and stride is checked before use.
//! See `docs/GLTF_IMPORT_STATUS.md` for what converts, what is dropped and what
//! is rejected.

mod animation;
mod bounds;
mod colors;
mod generated_tangents;
mod lights;
mod skin;
pub mod textures;

use crate::{Bounds3, DEFAULT_MAX_BYTES, ImportError};
use gltf::accessor::{DataType, Dimensions};
use gltf::{Accessor, Semantic};
use rve_scene::scene3d::{
    AlphaMode3d, CullMode3d, Material3d, Mesh3d, MeshSource3d, Object3d, SourceLimits3d,
    Transform3d, TransformAnimation3d, Vertex3d, admit_mesh_source, normalize_source_direction3d,
};
use rve_scene::texture3d::{MAX_TEXTURE_BINDINGS_3D, MAX_TEXTURE_UV_COMPONENT_3D, MeshUvBinding3d};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConvertLimits {
    /// Bytes of the `.gltf` / `.glb` document itself.
    pub max_bytes: u64,
    /// Aggregate bytes of all resolved buffers (GLB BIN, data URIs, external).
    pub max_buffer_bytes: u64,
    pub max_nodes: usize,
    pub max_depth: usize,
    /// Native scene caps; may be tightened but not widened.
    pub source: SourceLimits3d,
}

impl Default for ConvertLimits {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            max_buffer_bytes: DEFAULT_MAX_BYTES,
            max_nodes: 4096,
            max_depth: 64,
            source: SourceLimits3d::default(),
        }
    }
}

/// Native scene parts for one model. The caller supplies camera, lights and
/// viewport when it assembles a `Scene3d`.
#[derive(Debug, Clone)]
pub struct ConvertedModel {
    pub meshes: Vec<Mesh3d>,
    pub materials: Vec<Material3d>,
    /// One object per (node, primitive) with the flattened world transform.
    pub objects: Vec<Object3d>,
    /// `TEXCOORD_0` for meshes that carry it, passed through unflipped.
    pub mesh_uvs: Vec<MeshUvBinding3d>,
    pub world_bounds: Option<Bounds3>,
    /// Everything that was dropped or approximated.
    pub warnings: Vec<String>,
}

/// Choose the source animation, or explicitly retain the bind/rest pose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GltfAnimationSelection {
    Rest,
    First,
    Index(usize),
}

/// Keep sampling bounded and independent of the host clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GltfImportOptions {
    /// Opt into native GGX; false retains the legacy converted appearance.
    pub metallic_roughness_pbr: bool,
    /// Use authored glTF lights instead of the importer's default light preset.
    pub scene_lights: bool,
    pub animation: GltfAnimationSelection,
    pub fps: rve_scene::FrameRate,
    pub max_frames: u64,
}

impl Default for GltfImportOptions {
    fn default() -> Self {
        Self {
            metallic_roughness_pbr: false,
            scene_lights: false,
            animation: GltfAnimationSelection::First,
            fps: rve_scene::FrameRate {
                numerator: 30,
                denominator: 1,
            },
            max_frames: 300,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GltfAnimationInfo {
    pub index: usize,
    pub name: Option<String>,
    pub source_duration_seconds: f64,
    pub output_frames: u64,
    pub fps: rve_scene::FrameRate,
}

/// Captured native assets are handed to the caller for explicit publication.
#[derive(Debug, Clone)]
pub struct GltfConversion {
    pub model: ConvertedModel,
    pub asset_files: Vec<textures::ImportedImage>,
    pub texture_materials: Vec<rve_scene::texture3d::MaterialTextureBinding3d>,
    pub texture_metallic_roughness: Vec<rve_scene::texture3d::MaterialTextureBinding3d>,
    pub texture_emissive: Vec<rve_scene::texture3d::MaterialTextureBinding3d>,
    pub texture_normal_maps: Vec<rve_scene::texture3d::MaterialTextureBinding3d>,
    pub animation: Option<GltfAnimationInfo>,
    /// Present only when the caller requested authored scene lights.
    pub scene_lights: Option<Vec<rve_scene::scene3d::DirectionalLight3d>>,
    pub warnings: Vec<String>,
}

type Res<T> = Result<T, ImportError>;
type Mat4 = [f64; 16]; // column-major

fn bad(message: impl Into<String>) -> ImportError {
    ImportError::Parse(message.into())
}
fn unsup(message: impl Into<String>) -> ImportError {
    ImportError::Unsupported(message.into())
}
fn over(message: impl Into<String>) -> ImportError {
    ImportError::Limit(message.into())
}

fn add(total: &mut u64, amount: u64, max: u64, what: &str) -> Res<()> {
    let next = total
        .checked_add(amount)
        .filter(|next| *next <= max)
        .ok_or_else(|| over(format!("{what} exceed {max}")))?;
    *total = next;
    Ok(())
}

/// Convert a glTF 2.0 JSON or GLB document into native `scene3d` parts.
///
/// `read_external` is called with the raw (not percent-decoded) relative URI of
/// each external buffer; this function never touches the filesystem itself.
pub fn convert_gltf(
    bytes: &[u8],
    limits: &ConvertLimits,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<ConvertedModel, ImportError> {
    Ok(convert_impl(bytes, limits, read_external, None)?.model)
}

/// Convert one explicitly selected clip to a bounded native frame grid.
pub fn convert_gltf_with_options(
    bytes: &[u8],
    limits: &ConvertLimits,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    options: &GltfImportOptions,
) -> Result<GltfConversion, ImportError> {
    convert_impl(bytes, limits, read_external, Some(options))
}

fn convert_impl(
    bytes: &[u8],
    limits: &ConvertLimits,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    options: Option<&GltfImportOptions>,
) -> Result<GltfConversion, ImportError> {
    if bytes.len() as u64 > limits.max_bytes {
        return Err(ImportError::TooLarge {
            max: limits.max_bytes,
        });
    }
    let gltf::Gltf { document, mut blob } = crate::parse(bytes)?;
    let doc = &document;
    let mut out = Out {
        limits,
        buffers: Vec::new(),
        model: ConvertedModel {
            meshes: Vec::new(),
            materials: Vec::new(),
            objects: Vec::new(),
            mesh_uvs: Vec::new(),
            world_bounds: None,
            warnings: Vec::new(),
        },
        blend: Vec::new(),
        default_material: false,
        cache: BTreeMap::new(),
        vertices: 0,
        triangles: 0,
        vertex_instances: 0,
        triangle_instances: 0,
        flat_missing_normals: options.is_some(),
        metallic_roughness_pbr: options.is_some_and(|o| o.metallic_roughness_pbr),
        vertex_remaps: BTreeMap::new(),
    };

    for extension in doc.extensions_used() {
        if ["draco", "meshopt", "basisu"]
            .iter()
            .any(|name| extension.contains(name))
        {
            return Err(unsup(format!("compressed data extension {extension}")));
        }
        let handled_extension = matches!(
            extension,
            "KHR_materials_emissive_strength"
                | "KHR_materials_unlit"
                | "KHR_materials_ior"
                | "KHR_materials_specular"
                | "KHR_texture_transform"
        ) || (extension == "KHR_lights_punctual"
            && options.is_some_and(|o| o.scene_lights));
        if !handled_extension {
            out.warn(format!("extension {extension} is not interpreted"));
        }
    }
    if options.is_none() && doc.animations().len() > 0 {
        return Err(unsup("animations are not imported"));
    }
    if options.is_none() && doc.skins().len() > 0 {
        return Err(unsup("skins are not imported"));
    }
    if doc.cameras().len() > 0 {
        out.warn("cameras are ignored; the scene owns its camera".into());
    }
    if doc.scenes().len() > 1 {
        out.warn("only the default scene is imported".into());
    }
    if doc.nodes().len() > limits.max_nodes {
        return Err(over(format!("nodes exceed {}", limits.max_nodes)));
    }

    let mut buffer_bytes = 0u64;
    for buffer in doc.buffers() {
        let mut data = match buffer.source() {
            gltf::buffer::Source::Bin => blob
                .take()
                .ok_or_else(|| bad("buffer refers to a missing GLB BIN chunk"))?,
            gltf::buffer::Source::Uri(uri) => match uri.strip_prefix("data:") {
                Some(rest) => {
                    let (_, payload) = rest
                        .split_once(";base64,")
                        .ok_or_else(|| unsup("data URI buffers must be base64"))?;
                    base64(payload)?
                }
                None => {
                    // The reader owns path policy too; this only refuses the obvious escapes.
                    if uri.contains(':')
                        || uri.starts_with(['/', '\\'])
                        || uri.split(['/', '\\']).any(|part| part == "..")
                    {
                        return Err(unsup(format!(
                            "buffer URI '{uri}' is not a plain relative path"
                        )));
                    }
                    read_external(uri).map_err(|error| bad(format!("buffer '{uri}': {error}")))?
                }
            },
        };
        if data.len() < buffer.length() {
            return Err(bad(format!(
                "buffer {} is shorter than its byteLength",
                buffer.index()
            )));
        }
        data.truncate(buffer.length());
        add(
            &mut buffer_bytes,
            data.len() as u64,
            limits.max_buffer_bytes,
            "buffer bytes",
        )?;
        out.buffers.push(data);
    }

    let textures = if options.is_some() {
        Some(textures::collect(
            doc,
            &out.buffers,
            limits,
            read_external,
            out.metallic_roughness_pbr,
        )?)
    } else {
        None
    };
    for material in doc.materials() {
        out.material(&material)?;
    }

    let nodes: Vec<gltf::Node<'_>> = doc.nodes().collect();
    let mut roots: Vec<usize> = match doc.default_scene().or_else(|| doc.scenes().next()) {
        Some(scene) => scene.nodes().map(|node| node.index()).collect(),
        None => {
            let mut is_child = vec![false; nodes.len()];
            for node in &nodes {
                for child in node.children() {
                    if let Some(flag) = is_child.get_mut(child.index()) {
                        *flag = true;
                    }
                }
            }
            (0..nodes.len())
                .filter(|index| is_child.get(*index) == Some(&false))
                .collect()
        }
    };
    roots.reverse();
    let identity: Mat4 = to64([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    // Explicit stack: hostile depth cannot overflow the call stack, and one visit per
    // node bounds total work while catching both cycles and shared children.
    let mut stack: Vec<(usize, Mat4, usize)> =
        roots.into_iter().map(|root| (root, identity, 0)).collect();
    let mut visited = vec![false; nodes.len()];
    let mut parents = vec![None; nodes.len()];
    let mut worlds = vec![identity; nodes.len()];
    while let Some((index, parent, depth)) = stack.pop() {
        let node = nodes
            .get(index)
            .ok_or_else(|| bad(format!("node {index} does not exist")))?;
        match visited.get_mut(index) {
            Some(seen) if !*seen => *seen = true,
            _ => {
                return Err(bad(format!(
                    "node {index} is reachable more than once (cycle or shared child)"
                )));
            }
        }
        if depth > limits.max_depth {
            return Err(over(format!("node depth exceeds {}", limits.max_depth)));
        }
        let world = mul(&parent, &to64(node.transform().matrix()));
        if !world.iter().all(|value| value.is_finite()) {
            return Err(bad(format!("node {index} has a non-finite transform")));
        }
        worlds[index] = world;
        if let Some(mesh) = node.mesh() {
            out.instance(index, &mesh, &world, node.weights())?;
        }
        for child in node.children() {
            let slot = parents
                .get_mut(child.index())
                .ok_or_else(|| bad("child node is missing"))?;
            if slot.replace(index).is_some() {
                return Err(bad("node is reachable through more than one parent"));
            }
        }
        let mut children: Vec<usize> = node.children().map(|child| child.index()).collect();
        children.reverse();
        stack.extend(children.into_iter().map(|child| (child, world, depth + 1)));
    }

    if out.model.objects.is_empty() {
        return Err(bad("the scene contains no mesh instances"));
    }
    if out.model.materials.len() > limits.source.max_materials {
        return Err(over(format!(
            "materials exceed {}",
            limits.source.max_materials
        )));
    }
    // Resolve the authored light instances before sampling their selected animation.
    let mut scene_lights = if options.is_some_and(|options| options.scene_lights) {
        Some(lights::convert(
            doc,
            &nodes,
            &worlds,
            &visited,
            &limits.source,
        )?)
    } else {
        None
    };
    let animation = if let Some(options) = options {
        finish_advanced(
            doc,
            &nodes,
            &parents,
            &worlds,
            &mut out,
            options,
            scene_lights.as_mut(),
        )?
    } else {
        None
    };
    if options.is_some() && (animation.is_some() || doc.skins().len() > 0) {
        let frames = animation.as_ref().map_or(1, |clip| clip.output_frames);
        match bounds::sampled_bounds(&mut out.model, frames, &limits.source) {
            Ok(sampled) => {
                out.model.world_bounds = Some(sampled);
                out.warn("world bounds cover sampled integer frames; between-frame extrema are not bounded".into());
            }
            Err(error) if error.starts_with("sampled bounds require ") => {
                out.warn(format!(
                    "world bounds use undeformed rest geometry: {error}"
                ));
            }
            // A failed source/transform evaluation is not evidence of a valid animated scene.
            Err(error) => return Err(unsup(format!("animated bounds evaluation failed: {error}"))),
        }
    }
    let (
        asset_files,
        texture_materials,
        texture_metallic_roughness,
        texture_emissive,
        texture_normal_maps,
    ) = if let Some(textures) = textures {
        for warning in textures.warnings {
            out.warn(warning);
        }
        (
            textures.images,
            textures.materials,
            textures.metallic_roughness,
            textures.emissive,
            textures.normal_maps,
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())
    };
    for object in &out.model.objects {
        if texture_materials
            .iter()
            .chain(texture_metallic_roughness.iter())
            .chain(texture_emissive.iter())
            .chain(texture_normal_maps.iter())
            .any(|binding| binding.material == object.material)
            && !out
                .model
                .mesh_uvs
                .iter()
                .any(|binding| binding.mesh == object.mesh)
        {
            return Err(unsup(format!(
                "textured object {} has no TEXCOORD_0",
                object.id
            )));
        }
    }
    let warnings = out.model.warnings.clone();
    Ok(GltfConversion {
        model: out.model,
        asset_files,
        texture_materials,
        texture_metallic_roughness,
        texture_emissive,
        texture_normal_maps,
        animation,
        scene_lights: scene_lights
            .map(|lights| lights.into_iter().map(|entry| entry.light).collect()),
        warnings,
    })
}

// Evaluate the original node hierarchy on an exact integer frame grid.
fn node_base(node: &gltf::Node<'_>) -> Res<Transform3d> {
    let (translation, rotation, scale) = node.transform().decomposed();
    let norm = rotation
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || (norm - 1.0).abs() > 1e-4 {
        return Err(bad(format!("node {} has non-unit rotation", node.index())));
    }
    let base = Transform3d {
        translation: translation.map(f64::from),
        rotation_xyzw: rotation.map(|value| f64::from(value) / norm),
        scale: scale.map(f64::from),
    };
    if base
        .translation
        .iter()
        .chain(&base.scale)
        .any(|value| !value.is_finite())
        || base.scale.contains(&0.0)
    {
        return Err(bad(format!("node {} has invalid TRS", node.index())));
    }
    Ok(base)
}

fn matrix_of(value: Transform3d) -> Res<Mat4> {
    let [x, y, z, w] = value.rotation_xyzw;
    let [sx, sy, sz] = value.scale;
    let result = [
        (1.0 - 2.0 * (y * y + z * z)) * sx,
        2.0 * (x * y + z * w) * sx,
        2.0 * (x * z - y * w) * sx,
        0.0,
        2.0 * (x * y - z * w) * sy,
        (1.0 - 2.0 * (x * x + z * z)) * sy,
        2.0 * (y * z + x * w) * sy,
        0.0,
        2.0 * (x * z + y * w) * sz,
        2.0 * (y * z - x * w) * sz,
        (1.0 - 2.0 * (x * x + y * y)) * sz,
        0.0,
        value.translation[0],
        value.translation[1],
        value.translation[2],
        1.0,
    ];
    if result.iter().any(|component| !component.is_finite()) || value.scale.contains(&0.0) {
        return Err(bad("sampled animation has non-finite or singular TRS"));
    }
    Ok(result)
}

fn sample_tracks(
    samples: &[Transform3d],
    allowed: [bool; 3],
    step: [bool; 3],
    base: Transform3d,
    total: &mut u64,
    max_keys: u64,
) -> Res<TransformAnimation3d> {
    use rve_scene::scene3d::{Axis3d, AxisTrack3d, QuaternionKeyframe3d};
    use rve_scene::{Easing, Keyframe};
    let mut result = TransformAnimation3d {
        translation: Vec::new(),
        scale: Vec::new(),
        rotation: Vec::new(),
    };

    if allowed[2]
        && (samples.iter().any(|sample| {
            sample
                .scale
                .iter()
                .any(|scale| !scale.is_finite() || *scale == 0.0)
        }) || (!step[2]
            && samples.windows(2).any(|pair| {
                pair[0]
                    .scale
                    .iter()
                    .zip(pair[1].scale)
                    .any(|(a, b)| a.is_sign_negative() != b.is_sign_negative())
            })))
    {
        return Err(unsup(
            "sampled scale is singular or crosses zero between frame keys",
        ));
    }
    for (group, permitted) in [(0, allowed[0]), (2, allowed[2])] {
        if !permitted {
            continue;
        }
        for (axis, kind) in [Axis3d::X, Axis3d::Y, Axis3d::Z].into_iter().enumerate() {
            let value = |sample: &Transform3d| {
                if group == 0 {
                    sample.translation[axis]
                } else {
                    sample.scale[axis]
                }
            };
            let constant = samples
                .iter()
                .skip(1)
                .all(|sample| value(sample) == value(&samples[0]));
            if constant && value(&samples[0]) == value(&base) {
                continue;
            }
            let selected = if constant { &samples[..1] } else { samples };
            add(total, selected.len() as u64, max_keys, "animation keys")?;
            let keyframes: Vec<_> = selected
                .iter()
                .enumerate()
                .map(|(frame, sample)| Keyframe {
                    frame: frame as u64,
                    value: value(sample),
                    easing: if step[group] {
                        Easing::Step
                    } else {
                        Easing::Linear
                    },
                })
                .collect();
            let track = AxisTrack3d {
                axis: kind,
                keyframes,
            };
            if group == 0 {
                result.translation.push(track);
            } else {
                result.scale.push(track);
            }
        }
    }
    let rotation_constant = samples
        .iter()
        .skip(1)
        .all(|sample| sample.rotation_xyzw == samples[0].rotation_xyzw);
    if allowed[1] && (!rotation_constant || samples[0].rotation_xyzw != base.rotation_xyzw) {
        let selected = if rotation_constant {
            &samples[..1]
        } else {
            samples
        };
        add(total, selected.len() as u64, max_keys, "animation keys")?;
        result.rotation = selected
            .iter()
            .enumerate()
            .map(|(frame, sample)| QuaternionKeyframe3d {
                frame: frame as u64,
                value_xyzw: sample.rotation_xyzw,
                easing: if step[1] {
                    Easing::Step
                } else {
                    Easing::Linear
                },
            })
            .collect();
    }
    Ok(result)
}

// The same parent transforms and sampling budget apply to meshes and light instances.
struct WorldAnimation<'a, 'doc> {
    nodes: &'a [gltf::Node<'doc>],
    parents: &'a [Option<usize>],
    animation: &'a animation::NodeAnimation,
    tracks: &'a BTreeMap<usize, TransformAnimation3d>,
    smooth_nodes: std::collections::BTreeSet<usize>,
    fps: rve_scene::FrameRate,
    frames: u64,
    work: u64,
}

impl WorldAnimation<'_, '_> {
    fn sample_node(&mut self, node_index: usize) -> Res<Option<(Vec<Transform3d>, bool)>> {
        enum Local {
            Static(Mat4),
            Animated(usize, Transform3d),
        }

        let mut chain = Vec::new();
        let mut current = Some(node_index);
        let mut changes = false;
        let mut step_only = true;
        while let Some(index) = current {
            let node = self
                .nodes
                .get(index)
                .ok_or_else(|| bad("missing animation hierarchy node"))?;
            // Cache each local rest matrix or TRS once for the entire output frame range.
            chain.push(if let Some(tracks) = self.tracks.get(&index) {
                step_only &= !self.smooth_nodes.contains(&index);
                changes |= !tracks.translation.is_empty()
                    || !tracks.rotation.is_empty()
                    || !tracks.scale.is_empty();
                Local::Animated(index, node_base(node)?)
            } else {
                Local::Static(to64(node.transform().matrix()))
            });
            current = self.parents[index];
        }
        if !changes {
            return Ok(None);
        }
        let evaluations = (chain.len() as u64)
            .checked_mul(self.frames)
            .ok_or_else(|| over("animated hierarchy work overflow"))?;
        add(
            &mut self.work,
            evaluations,
            1_048_576,
            "animated hierarchy transform evaluations",
        )?;

        let mut samples = Vec::<Transform3d>::new();
        samples
            .try_reserve_exact(self.frames as usize)
            .map_err(|_| over("world animation allocation failed"))?;
        for frame in 0..self.frames {
            let mut world = [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ];
            for local in chain.iter().rev() {
                let matrix = match local {
                    Local::Static(matrix) => *matrix,
                    Local::Animated(index, base) => matrix_of(self.animation.sample_frame(
                        *index,
                        frame,
                        self.fps.numerator,
                        self.fps.denominator,
                        *base,
                    )?)?,
                };
                world = mul(&world, &matrix);
            }
            let mut value = decompose(&world).map_err(|error| {
                unsup(format!(
                    "animated node {node_index} world transform {error}"
                ))
            })?;
            // Equivalent quaternion signs must follow a continuous hemisphere between keys.
            if let Some(previous) = samples.last()
                && previous
                    .rotation_xyzw
                    .iter()
                    .zip(value.rotation_xyzw)
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
                    < 0.0
            {
                value.rotation_xyzw = value.rotation_xyzw.map(|v| -v);
            }
            samples.push(value);
        }
        Ok(Some((samples, step_only)))
    }
}

fn finish_advanced(
    doc: &gltf::Document,
    nodes: &[gltf::Node<'_>],
    parents: &[Option<usize>],
    worlds: &[Mat4],
    out: &mut Out<'_>,
    options: &GltfImportOptions,
    scene_lights: Option<&mut Vec<lights::SourceLight>>,
) -> Res<Option<GltfAnimationInfo>> {
    options
        .fps
        .validate()
        .map_err(|error| bad(error.to_string()))?;
    if options.max_frames == 0 || options.max_frames > 4096 {
        return Err(over("animation frame cap must be 1..=4096"));
    }
    let chosen = match options.animation {
        GltfAnimationSelection::Rest => {
            if doc.animations().len() > 0 {
                out.warn("animation clips were not selected; imported rest pose".into());
            }
            None
        }
        GltfAnimationSelection::First if doc.animations().len() == 0 => None,
        GltfAnimationSelection::First => Some(0),
        GltfAnimationSelection::Index(index) => Some(index),
    };
    let animation = chosen
        .map(|index| animation::NodeAnimation::read(doc, &out.buffers, index, out.limits))
        .transpose()?;
    let frames = if let Some(animation) = &animation {
        let exact = animation.duration_seconds() * f64::from(options.fps.numerator)
            / f64::from(options.fps.denominator);
        if !exact.is_finite() || exact < 0.0 || exact.ceil() >= options.max_frames as f64 {
            return Err(over("animation exceeds the requested output frame cap"));
        }
        (exact.ceil() as u64) + 1
    } else {
        1
    };
    let sample_work = (nodes.len() as u64)
        .checked_mul(frames)
        .filter(|n| *n <= 262_144)
        .ok_or_else(|| over("animated hierarchy exceeds 262144 node-frame samples"))?;
    let _ = sample_work;
    let max_keys = out
        .limits
        .source
        .max_animation_keys
        .min(SourceLimits3d::default().max_animation_keys);
    let mut local_key_count = 0_u64;
    let mut key_count = 0_u64;
    let mut animations = BTreeMap::new();
    if let Some(animation) = &animation {
        for index in animation.nodes() {
            let node = nodes
                .get(index)
                .ok_or_else(|| bad("animation node outside document"))?;
            let base = node_base(node)?;
            let mut samples = Vec::new();
            samples
                .try_reserve_exact(frames as usize)
                .map_err(|_| over("animation sample allocation failed"))?;
            for frame in 0..frames {
                samples.push(animation.sample_frame(
                    index,
                    frame,
                    options.fps.numerator,
                    options.fps.denominator,
                    base,
                )?);
            }
            let tracks = sample_tracks(
                &samples,
                animation.channels(index),
                animation.step_channels(index),
                base,
                &mut local_key_count,
                max_keys,
            )?;
            animations.insert(index, tracks);
        }
    }
    // Match generated object IDs back to their source nodes and primitive slots.
    let object_count = out.model.objects.len();
    let mut hierarchy = animation.as_ref().map(|animation| WorldAnimation {
        nodes,
        parents,
        animation,
        tracks: &animations,
        // Source key arrays are inspected once even when many mesh instances share ancestors.
        smooth_nodes: animation
            .nodes()
            .filter(|index| !animation.step_or_constant(*index))
            .collect(),
        fps: options.fps,
        frames,
        work: 0,
    });
    for object_index in 0..object_count {
        let id = &out.model.objects[object_index].id;
        let (node_text, primitive_text) = id
            .strip_prefix("node")
            .and_then(|v| v.split_once("_p"))
            .ok_or_else(|| bad("generated object ID is invalid"))?;
        let node_index: usize = node_text
            .parse()
            .map_err(|_| bad("invalid generated node ID"))?;
        let primitive_index: usize = primitive_text
            .parse()
            .map_err(|_| bad("invalid generated primitive ID"))?;
        let node = nodes
            .get(node_index)
            .ok_or_else(|| bad("object node is missing"))?;
        if let Some(skin) = node.skin() {
            let mesh = node.mesh().ok_or_else(|| bad("skinned node has no mesh"))?;
            let primitive = mesh
                .primitives()
                .nth(primitive_index)
                .ok_or_else(|| bad("skinned primitive is missing"))?;
            let mut binding = skin::capture_skin(
                doc,
                &skin,
                &primitive,
                &out.buffers,
                (node_index, &worlds[node_index]),
                out.limits,
                (&animations, max_keys.saturating_sub(key_count)),
            )?;
            let original = out.model.objects[object_index].mesh.clone();
            if let Some(remap) = out.vertex_remaps.get(&original) {
                let mut influences = Vec::new();
                influences
                    .try_reserve_exact(remap.len())
                    .map_err(|_| over("skin remap allocation failed"))?;
                for index in remap {
                    influences.push(
                        *binding
                            .influences
                            .get(*index as usize)
                            .ok_or_else(|| bad("skin remap index exceeds influences"))?,
                    );
                }
                binding.influences = influences;
            }
            let mesh_pos = out
                .model
                .meshes
                .iter()
                .position(|mesh| mesh.id == original)
                .ok_or_else(|| bad("skinned mesh is missing"))?;
            let MeshSource3d::Indexed {
                vertices,
                triangles,
            } = &out.model.meshes[mesh_pos].source
            else {
                return Err(bad("unexpected skinned source kind"));
            };
            if out.model.meshes.len() >= out.limits.source.max_meshes {
                return Err(over("skinned mesh instances exceed mesh limit"));
            }
            // Skin bindings are instance-specific, including their inverse mesh transform.
            let mesh_id = format!("node{node_index}_skin_p{primitive_index}");
            let skin_keys = binding
                .joints
                .iter()
                .try_fold(0_u64, |total, joint| {
                    joint
                        .animations
                        .translation
                        .iter()
                        .chain(&joint.animations.scale)
                        .try_fold(
                            total.checked_add(joint.animations.rotation.len() as u64)?,
                            |sum, track| sum.checked_add(track.keyframes.len() as u64),
                        )
                })
                .ok_or_else(|| over("skin animation key count overflow"))?;
            add(&mut key_count, skin_keys, max_keys, "skin animation keys")?;
            // The base mesh still exists until all instances are assigned, so budget the copy.
            add(
                &mut out.vertices,
                vertices.len() as u64,
                out.limits.source.max_declared_vertices,
                "vertices",
            )?;
            add(
                &mut out.triangles,
                triangles.len() as u64,
                out.limits.source.max_declared_triangles,
                "triangles",
            )?;
            let skinned = MeshSource3d::SkinnedIndexed {
                vertices: vertices.clone(),
                triangles: triangles.clone(),
                skin: binding,
            };
            admit_mesh_source(&skinned, &out.limits.source, &mesh_id)
                .map_err(|e| bad(e.to_string()))?;
            out.model.meshes.push(Mesh3d {
                id: mesh_id.clone(),
                source: skinned,
            });
            if let Some(binding) = out
                .model
                .mesh_uvs
                .iter()
                .find(|entry| entry.mesh == original)
            {
                if out.model.mesh_uvs.len() >= MAX_TEXTURE_BINDINGS_3D {
                    return Err(over(
                        "skinned mesh UV binding count exceeds the shared limit",
                    ));
                }
                let total = out
                    .model
                    .mesh_uvs
                    .iter()
                    .try_fold(binding.uv.len(), |n, uv| n.checked_add(uv.uv.len()))
                    .ok_or_else(|| over("texture UV count overflow"))?;
                if total > rve_scene::texture3d::MAX_TEXTURE_UVS_3D {
                    return Err(over("skinned mesh UVs exceed the shared limit"));
                }
                let binding = binding.clone();
                out.model.mesh_uvs.push(MeshUvBinding3d {
                    mesh: mesh_id.clone(),
                    uv: binding.uv,
                    tangents: binding.tangents,
                });
            }
            out.model.objects[object_index].mesh = mesh_id;
            continue;
        }
        let Some(hierarchy) = &mut hierarchy else {
            continue;
        };
        let Some((samples, step_only)) = hierarchy.sample_node(node_index)? else {
            continue;
        };
        let tracks = sample_tracks(
            &samples,
            [true; 3],
            [step_only; 3],
            samples[0],
            &mut key_count,
            max_keys,
        )?;
        out.model.objects[object_index].transform = samples[0];
        out.model.objects[object_index].animations = tracks;
    }
    if let (Some(hierarchy), Some(lights)) = (&mut hierarchy, scene_lights) {
        lights::animate(hierarchy, lights, &mut key_count, max_keys)?;
    }
    if animation.is_some() {
        out.warn(
            "animation is sampled on output frames; subframe interpolation is approximate".into(),
        );
    }
    let metadata = match (chosen, animation) {
        (Some(index), Some(animation)) => Some(GltfAnimationInfo {
            index,
            name: doc
                .animations()
                .nth(index)
                .and_then(|clip| clip.name().map(str::to_owned)),
            source_duration_seconds: animation.duration_seconds(),
            output_frames: frames,
            fps: options.fps,
        }),
        _ => None,
    };
    Ok(metadata)
}

struct Prim {
    mesh_id: String,
    material: Option<usize>,
    vertices: u64,
    triangles: u64,
    bounds: Bounds3,
}

struct Out<'a> {
    limits: &'a ConvertLimits,
    buffers: Vec<Vec<u8>>,
    model: ConvertedModel,
    blend: Vec<bool>,
    default_material: bool,
    cache: BTreeMap<(usize, Option<usize>), Vec<Prim>>,
    vertices: u64,
    triangles: u64,
    vertex_instances: u64,
    triangle_instances: u64,
    flat_missing_normals: bool,
    metallic_roughness_pbr: bool,
    vertex_remaps: BTreeMap<String, Vec<u32>>,
}

impl Out<'_> {
    fn warn(&mut self, message: String) {
        if !self.model.warnings.contains(&message) {
            self.model.warnings.push(message);
        }
    }

    fn material(&mut self, material: &gltf::Material<'_>) -> Res<()> {
        let index = self.model.materials.len();
        let pbr = material.pbr_metallic_roughness();
        let base = pbr.base_color_factor().map(unit);
        let metallic = unit(pbr.metallic_factor());
        // Blinn-Phong exponent from GGX alpha = roughness^2: n = 2/alpha^2 - 2.
        let alpha = f64::from(unit(pbr.roughness_factor())).powi(2);
        let shininess = (2.0 / (alpha * alpha).max(1.0e-4) - 2.0).clamp(1.0, 256.0);
        let alpha_mode = match material.alpha_mode() {
            gltf::material::AlphaMode::Opaque => AlphaMode3d::Opaque {},
            gltf::material::AlphaMode::Mask => AlphaMode3d::Mask {
                cutoff: f64::from(unit(material.alpha_cutoff().unwrap_or(0.5))),
            },
            gltf::material::AlphaMode::Blend => AlphaMode3d::Blend {},
        };
        if (!self.flat_missing_normals && pbr.base_color_texture().is_some())
            || (!self.metallic_roughness_pbr && pbr.metallic_roughness_texture().is_some())
            || (!self.metallic_roughness_pbr && material.normal_texture().is_some())
            || material.occlusion_texture().is_some()
            || (!self.metallic_roughness_pbr && material.emissive_texture().is_some())
        {
            self.warn(format!("material {index}: textures are dropped"));
        }
        let raw_emissive = material.emissive_factor();
        let emissive_strength = material.emissive_strength().unwrap_or(1.0);
        if !emissive_strength.is_finite() || emissive_strength < 0.0 {
            return Err(bad(format!(
                "material {index}: invalid KHR_materials_emissive_strength"
            )));
        }
        let normal_scale = material
            .normal_texture()
            .map_or(1.0, |texture| texture.scale());
        if self.metallic_roughness_pbr
            && (!normal_scale.is_finite() || normal_scale.abs() > 1_048_576.0)
        {
            return Err(bad(format!("material {index}: invalid normal map scale")));
        }
        if self.metallic_roughness_pbr
            && !raw_emissive
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
        {
            return Err(bad(format!("material {index}: invalid emissive factor")));
        }
        let mut emissive = raw_emissive.map(|c| c * emissive_strength);
        if self.metallic_roughness_pbr && emissive.iter().any(|&c| c > 1.0) {
            emissive = emissive.map(|c| c.clamp(0.0, 1.0));
            self.warn(format!(
                "material {index}: KHR_materials_emissive_strength scaled emission clamped to [0,1]"
            ));
        }
        if !self.metallic_roughness_pbr && raw_emissive != [0.0; 3] {
            self.warn(format!("material {index}: emissive is dropped"));
        }
        let unlit = material.unlit();
        let ior = material.ior().unwrap_or(1.5).clamp(1.0, 4.0);
        let dielectric_f0 = ((ior - 1.0) / (ior + 1.0)).powi(2);
        let spec_scale = material
            .specular()
            .map_or(1.0, |spec| unit(spec.specular_factor()));
        let spec_tint = material
            .specular()
            .map_or([1.0; 3], |spec| spec.specular_color_factor().map(unit));
        let (final_base_rgba, final_diffuse, final_specular, final_pbr) =
            if unlit && self.metallic_roughness_pbr {
                (
                    [0.0, 0.0, 0.0, base[3]],
                    0.0,
                    [0.0; 3],
                    Some(rve_scene::scene3d::PbrMaterial3d {
                        metallic: 0.0,
                        roughness: 1.0,
                        emissive_rgb: [base[0], base[1], base[2]],
                        normal_scale: 1.0,
                        ..Default::default()
                    }),
                )
            } else {
                (
                    [srgb(base[0]), srgb(base[1]), srgb(base[2]), base[3]],
                    f64::from(1.0 - metallic),
                    [0, 1, 2].map(|c| {
                        let f0 = (dielectric_f0 * spec_scale * spec_tint[c]).clamp(0.0, 1.0);
                        f0 + (base[c] - f0) * metallic
                    }),
                    self.metallic_roughness_pbr
                        .then_some(rve_scene::scene3d::PbrMaterial3d {
                            metallic,
                            roughness: unit(pbr.roughness_factor()),
                            emissive_rgb: emissive,
                            normal_scale,
                            ..Default::default()
                        }),
                )
            };
        self.blend.push(matches!(alpha_mode, AlphaMode3d::Blend {}));
        self.model.materials.push(Material3d {
            pbr: final_pbr,
            id: format!("material{index}"),
            base_rgba: final_base_rgba,
            alpha: alpha_mode,
            diffuse: final_diffuse,
            specular_rgb: final_specular,
            shininess,
            cull: if material.double_sided() {
                CullMode3d::None
            } else {
                CullMode3d::Back
            },
        });
        Ok(())
    }

    fn instance(
        &mut self,
        node: usize,
        mesh: &gltf::Mesh<'_>,
        world: &Mat4,
        weights: Option<&[f32]>,
    ) -> Res<()> {
        // Blender instances may override their shared mesh's default expression.
        let override_weights = weights.filter(|w| Some(*w) != mesh.weights());
        let key = (mesh.index(), override_weights.map(|_| node));
        if !self.cache.contains_key(&key) {
            let mut prims = Vec::new();
            for primitive in mesh.primitives() {
                prims.push(self.primitive(
                    mesh,
                    &primitive,
                    override_weights.map(|w| (node, w)),
                )?);
            }
            self.cache.insert(key, prims);
        }
        let transform = decompose(world)
            .map_err(|error| unsup(format!("node {node} world transform {error}")))?;
        let prims = self.cache.get(&key).map_or(&[][..], Vec::as_slice);
        for (slot, prim) in prims.iter().enumerate() {
            let source = &self.limits.source;
            if self.model.objects.len() >= source.max_objects {
                return Err(over(format!("objects exceed {}", source.max_objects)));
            }
            add(
                &mut self.vertex_instances,
                prim.vertices,
                source.max_object_vertex_instances,
                "object vertex instances",
            )?;
            add(
                &mut self.triangle_instances,
                prim.triangles,
                source.max_object_triangle_instances,
                "object triangle instances",
            )?;
            let (material, blend) = match prim.material {
                Some(index) => (
                    format!("material{index}"),
                    self.blend.get(index).copied().unwrap_or(false),
                ),
                None => {
                    if !self.default_material {
                        self.default_material = true;
                        // Not the glTF default (metallic 1 would shade black without IBL).
                        self.model.materials.push(Material3d {
                            pbr: self.metallic_roughness_pbr.then_some(
                                rve_scene::scene3d::PbrMaterial3d {
                                    metallic: 1.0,
                                    roughness: 1.0,
                                    emissive_rgb: [0.0; 3],
                                    normal_scale: 1.0,
                                    ..Default::default()
                                },
                            ),
                            id: "material_default".into(),
                            base_rgba: [1.0; 4],
                            alpha: AlphaMode3d::Opaque {},
                            diffuse: 1.0,
                            specular_rgb: [0.04; 3],
                            shininess: 32.0,
                            cull: CullMode3d::Back,
                        });
                    }
                    ("material_default".to_string(), false)
                }
            };
            let (min, max) = (prim.bounds.min, prim.bounds.max);
            for corner in 0..8u8 {
                let pick = |axis: usize| {
                    f64::from(if corner >> axis & 1 == 0 {
                        min[axis]
                    } else {
                        max[axis]
                    })
                };
                let (x, y, z) = (pick(0), pick(1), pick(2));
                let point = [0, 1, 2].map(|row| {
                    (world[row] * x + world[4 + row] * y + world[8 + row] * z + world[12 + row])
                        as f32
                });
                if point.iter().any(|value| !value.is_finite()) {
                    return Err(over("transformed model bounds exceed finite f32 range"));
                }
                let point = Bounds3 {
                    min: point,
                    max: point,
                };
                match &mut self.model.world_bounds {
                    Some(bounds) => bounds.union(point),
                    None => self.model.world_bounds = Some(point),
                }
            }
            self.model.objects.push(Object3d {
                id: format!("node{node}_p{slot}"),
                mesh: prim.mesh_id.clone(),
                material,
                transform,
                animations: TransformAnimation3d {
                    translation: Vec::new(),
                    scale: Vec::new(),
                    rotation: Vec::new(),
                },
                // Scene admission rejects blend materials as depth-only shadow casters.
                casts_shadow: !blend,
                receives_shadow: true,
            });
        }
        Ok(())
    }

    fn primitive(
        &mut self,
        mesh_obj: &gltf::Mesh<'_>,
        primitive: &gltf::Primitive<'_>,
        instance: Option<(usize, &[f32])>,
    ) -> Res<Prim> {
        let mesh = mesh_obj.index();
        let slot = primitive.index();
        let mut mesh_id = format!("mesh{mesh}_p{slot}");
        if let Some((node, weights)) = instance {
            if weights.len() != primitive.morph_targets().count() {
                return Err(bad(format!("node {node}: morph weight count mismatch")));
            }
            mesh_id.push_str(&format!("_node{node}"));
        }
        let source = self.limits.source;
        if primitive.mode() != gltf::mesh::Mode::Triangles {
            return Err(unsup(format!(
                "{mesh_id}: primitive mode {:?} (only triangles)",
                primitive.mode()
            )));
        }
        let has_morph_targets = primitive.morph_targets().next().is_some();
        if has_morph_targets && !self.flat_missing_normals {
            return Err(unsup(format!("{mesh_id}: morph targets")));
        }
        if self.model.meshes.len() >= source.max_meshes {
            return Err(over(format!("meshes exceed {}", source.max_meshes)));
        }
        let accessor = primitive
            .get(&Semantic::Positions)
            .ok_or_else(|| unsup(format!("{mesh_id}: primitive without POSITION")))?;
        let max_vertices = source.max_declared_vertices;
        let mut positions = floats::<3>(&self.buffers, &accessor, Dimensions::Vec3, max_vertices)?;
        let count = positions.len();
        let mut morph_normal_deltas: Option<Vec<[f64; 3]>> = None;
        if has_morph_targets {
            let weights = instance
                .map(|(_, w)| w)
                .or_else(|| mesh_obj.weights())
                .unwrap_or(&[]);
            for (target_idx, target) in primitive.morph_targets().enumerate() {
                let weight = weights.get(target_idx).copied().unwrap_or(0.0);
                if !weight.is_finite() {
                    return Err(bad(format!("{mesh_id}: non-finite morph weight")));
                }
                if weight == 0.0 {
                    continue;
                }
                if let Some(pos_delta_acc) = target.positions() {
                    let deltas = floats::<3>(
                        &self.buffers,
                        &pos_delta_acc,
                        Dimensions::Vec3,
                        max_vertices,
                    )?;
                    if deltas.len() != count {
                        return Err(bad(format!(
                            "{mesh_id}: morph target {target_idx} POSITION count mismatch"
                        )));
                    }
                    for (pos, delta) in positions.iter_mut().zip(&deltas) {
                        pos[0] += delta[0] * weight;
                        pos[1] += delta[1] * weight;
                        pos[2] += delta[2] * weight;
                    }
                }
                if let Some(norm_delta_acc) = target.normals() {
                    let deltas = floats::<3>(
                        &self.buffers,
                        &norm_delta_acc,
                        Dimensions::Vec3,
                        max_vertices,
                    )?;
                    if deltas.len() != count {
                        return Err(bad(format!(
                            "{mesh_id}: morph target {target_idx} NORMAL count mismatch"
                        )));
                    }
                    let acc = morph_normal_deltas.get_or_insert_with(|| vec![[0.0; 3]; count]);
                    for (dst, delta) in acc.iter_mut().zip(&deltas) {
                        dst[0] += f64::from(delta[0] * weight);
                        dst[1] += f64::from(delta[1] * weight);
                        dst[2] += f64::from(delta[2] * weight);
                    }
                }
            }
        }

        let max_indices = source.max_declared_triangles.saturating_mul(3);
        let indices: Vec<u32> = match primitive.indices() {
            Some(accessor) => {
                let size = match (accessor.data_type(), accessor.dimensions()) {
                    (DataType::U8, Dimensions::Scalar) => 1,
                    (DataType::U16, Dimensions::Scalar) => 2,
                    (DataType::U32, Dimensions::Scalar) => 4,
                    _ => {
                        return Err(bad(format!(
                            "{mesh_id}: indices must be u8/u16/u32 scalars"
                        )));
                    }
                };
                let raw = Raw::new(&self.buffers, &accessor, size, max_indices)?;
                let mut indices = Vec::with_capacity(raw.count);
                for element in 0..raw.count {
                    let bytes = raw.get(element)?;
                    indices.push(
                        bytes
                            .iter()
                            .rev()
                            .fold(0u32, |value, byte| value << 8 | u32::from(*byte)),
                    );
                }
                indices
            }
            None if count as u64 > max_indices => {
                return Err(over(format!("triangles exceed {}", max_indices / 3)));
            }
            None => (0..count as u32).collect(),
        };
        if indices.is_empty() || !indices.len().is_multiple_of(3) {
            return Err(bad(format!(
                "{mesh_id}: index count {} is not a positive multiple of 3",
                indices.len()
            )));
        }
        let mut triangles: Vec<[u32; 3]> = indices
            .chunks_exact(3)
            .filter_map(|chunk| chunk.try_into().ok())
            .collect();
        let flat = self.flat_missing_normals && primitive.get(&Semantic::Normals).is_none();
        let retained_vertices = if flat { indices.len() } else { count };
        // Deindexing duplicates vertices, so charge the expanded count before allocating.
        add(
            &mut self.vertices,
            retained_vertices as u64,
            max_vertices,
            "vertices",
        )?;
        add(
            &mut self.triangles,
            triangles.len() as u64,
            source.max_declared_triangles,
            "triangles",
        )?;

        let mut normals: Vec<[f64; 3]> = match primitive.get(&Semantic::Normals) {
            Some(accessor) => {
                let mut base_normals: Vec<[f64; 3]> =
                    floats::<3>(&self.buffers, &accessor, Dimensions::Vec3, max_vertices)?
                        .iter()
                        .map(|normal| normal.map(f64::from))
                        .collect();
                if let Some(deltas) = &morph_normal_deltas {
                    for (norm, delta) in base_normals.iter_mut().zip(deltas) {
                        norm[0] += delta[0];
                        norm[1] += delta[1];
                        norm[2] += delta[2];
                    }
                }
                base_normals
            }
            None if flat => {
                self.warn(format!(
                    "{mesh_id}: missing NORMAL; flat face normals computed"
                ));
                let mut expanded_positions = Vec::new();
                let mut expanded_normals = Vec::new();
                expanded_positions
                    .try_reserve_exact(indices.len())
                    .map_err(|_| over("flat vertex allocation failed"))?;
                expanded_normals
                    .try_reserve_exact(indices.len())
                    .map_err(|_| over("flat normal allocation failed"))?;
                for triangle in &triangles {
                    let read = |index: u32| {
                        positions.get(index as usize).copied().ok_or_else(|| {
                            bad(format!("{mesh_id}: triangle index outside POSITION"))
                        })
                    };
                    let (a, b, c) = (read(triangle[0])?, read(triangle[1])?, read(triangle[2])?);
                    let (u, v) = (
                        sub(b.map(f64::from), a.map(f64::from)),
                        sub(c.map(f64::from), a.map(f64::from)),
                    );
                    let mut normal = [
                        u[1] * v[2] - u[2] * v[1],
                        u[2] * v[0] - u[0] * v[2],
                        u[0] * v[1] - u[1] * v[0],
                    ];
                    if normalize_source_direction3d(normal, "").is_err() {
                        normal = [0.0, 1.0, 0.0];
                    }
                    expanded_positions.extend([a, b, c]);
                    expanded_normals.extend([normal; 3]);
                }
                self.vertex_remaps.insert(mesh_id.clone(), indices.clone());
                positions = expanded_positions;
                triangles = (0..indices.len())
                    .step_by(3)
                    .map(|base| [base as u32, (base + 1) as u32, (base + 2) as u32])
                    .collect();
                expanded_normals
            }
            None => {
                self.warn(format!(
                    "{mesh_id}: no NORMAL; smooth normals were computed"
                ));
                let mut sums = vec![[0.0f64; 3]; count];
                let point = |index: u32| positions.get(index as usize).map(|p| p.map(f64::from));
                for triangle in &triangles {
                    let (Some(a), Some(b), Some(c)) =
                        (point(triangle[0]), point(triangle[1]), point(triangle[2]))
                    else {
                        continue; // admit_mesh_source reports the bad index below
                    };
                    let (u, v) = (sub(b, a), sub(c, a));
                    let face = [
                        u[1] * v[2] - u[2] * v[1],
                        u[2] * v[0] - u[0] * v[2],
                        u[0] * v[1] - u[1] * v[0],
                    ];
                    for index in triangle {
                        if let Some(sum) = sums.get_mut(*index as usize) {
                            *sum = [sum[0] + face[0], sum[1] + face[1], sum[2] + face[2]];
                        }
                    }
                }
                sums
            }
        };
        if normals.len() != retained_vertices {
            return Err(bad(format!(
                "{mesh_id}: NORMAL count differs from POSITION"
            )));
        }
        let mut replaced = false;
        for normal in &mut normals {
            if normalize_source_direction3d(*normal, "").is_err() {
                *normal = [0.0, 1.0, 0.0];
                replaced = true;
            }
        }
        if replaced {
            self.warn(format!("{mesh_id}: zero-length normals replaced with +Y"));
        }

        let normal_mapped =
            self.metallic_roughness_pbr && primitive.material().normal_texture().is_some();
        let tangents = if let Some(accessor) = primitive
            .get(&Semantic::Tangents)
            .filter(|_| normal_mapped && !flat)
        {
            let values = floats::<4>(&self.buffers, &accessor, Dimensions::Vec4, max_vertices)?;
            if values.len() != count {
                return Err(bad(format!(
                    "{mesh_id}: TANGENT count differs from POSITION"
                )));
            }
            for (value, normal) in values.iter().zip(&normals) {
                let tangent = [
                    f64::from(value[0]),
                    f64::from(value[1]),
                    f64::from(value[2]),
                ];
                let cross = [
                    normal[1] * tangent[2] - normal[2] * tangent[1],
                    normal[2] * tangent[0] - normal[0] * tangent[2],
                    normal[0] * tangent[1] - normal[1] * tangent[0],
                ];
                if !matches!(value[3], -1.0 | 1.0)
                    || value[..3].iter().all(|component| *component == 0.0)
                    || value[..3]
                        .iter()
                        .any(|component| component.abs() > MAX_TEXTURE_UV_COMPONENT_3D)
                    || normalize_source_direction3d(cross, "").is_err()
                {
                    return Err(bad(format!(
                        "{mesh_id}: TANGENT must be nonzero, nonparallel to NORMAL, and have handedness ±1"
                    )));
                }
            }
            values
        } else {
            Vec::new()
        };
        for (semantic, _) in primitive.attributes() {
            match semantic {
                Semantic::Positions | Semantic::Normals | Semantic::TexCoords(0) => {}
                Semantic::Colors(0) if self.flat_missing_normals => {}
                Semantic::Tangents if normal_mapped => {}
                Semantic::Joints(0) | Semantic::Weights(0) if self.flat_missing_normals => {}
                other => self.warn(format!("attribute {} is dropped", other.to_string())),
            }
        }
        if let Some(accessor) = primitive.get(&Semantic::TexCoords(0)) {
            let mut uv = floats::<2>(&self.buffers, &accessor, Dimensions::Vec2, max_vertices)?;
            if uv.len() != count {
                return Err(bad(format!(
                    "{mesh_id}: TEXCOORD_0 count differs from POSITION"
                )));
            }
            if let Some(xf) = uniform_material_texture_transform(&primitive.material())? {
                let (sin_r, cos_r) = xf.rotation.sin_cos();
                for coord in &mut uv {
                    let su = coord[0] * xf.scale[0];
                    let sv = coord[1] * xf.scale[1];
                    coord[0] = su * cos_r + sv * sin_r + xf.offset[0];
                    coord[1] = -su * sin_r + sv * cos_r + xf.offset[1];
                }
            }
            if let Some(remap) = self.vertex_remaps.get(&mesh_id) {
                let mut expanded = Vec::new();
                expanded
                    .try_reserve_exact(remap.len())
                    .map_err(|_| over("flat UV allocation failed"))?;
                for index in remap {
                    expanded.push(
                        *uv.get(*index as usize)
                            .ok_or_else(|| bad("flat UV index out of range"))?,
                    );
                }
                uv = expanded;
            }
            if uv
                .iter()
                .flatten()
                .any(|value| value.abs() > MAX_TEXTURE_UV_COMPONENT_3D)
            {
                return Err(over(format!(
                    "{mesh_id}: TEXCOORD_0 component out of range"
                )));
            }
            if self.model.mesh_uvs.len() >= MAX_TEXTURE_BINDINGS_3D {
                return Err(over(format!(
                    "UV bindings exceed {MAX_TEXTURE_BINDINGS_3D}"
                )));
            }
            self.model.mesh_uvs.push(MeshUvBinding3d {
                mesh: mesh_id.clone(),
                uv,
                tangents,
            });
        }

        let mut bounds = Bounds3 {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        };
        for position in &positions {
            bounds.union(Bounds3 {
                min: *position,
                max: *position,
            });
        }
        let source_colors = if self.flat_missing_normals {
            primitive
                .get(&Semantic::Colors(0))
                .map(|accessor| {
                    colors::read(
                        &self.buffers,
                        &accessor,
                        count,
                        primitive.material().alpha_mode(),
                        self.limits,
                    )
                })
                .transpose()?
        } else {
            None
        };
        let vertex_color = |index: usize| -> Res<[f32; 4]> {
            let Some(colors) = &source_colors else {
                return Ok([1.0; 4]);
            };
            let source_index = match self.vertex_remaps.get(&mesh_id) {
                Some(remap) => *remap
                    .get(index)
                    .ok_or_else(|| bad("flat color remap is missing"))?
                    as usize,
                None => index,
            };
            colors
                .get(source_index)
                .copied()
                .ok_or_else(|| bad("vertex color index is outside COLOR_0"))
        };
        let mut vertices = positions
            .iter()
            .zip(&normals)
            .enumerate()
            .map(|(index, (position, normal))| {
                Ok(Vertex3d {
                    position: position.map(f64::from),
                    normal: *normal,
                    color: vertex_color(index)?,
                })
            })
            .collect::<Res<Vec<_>>>()?;
        if normal_mapped {
            let other_uvs = self
                .model
                .mesh_uvs
                .iter()
                .filter(|uv| uv.mesh != mesh_id)
                .try_fold(0usize, |total, uv| total.checked_add(uv.uv.len()))
                .ok_or_else(|| over("normal tangent UV count overflow"))?;
            let uv_limit = rve_scene::texture3d::MAX_TEXTURE_UVS_3D
                .checked_sub(other_uvs)
                .ok_or_else(|| over("normal tangent UV limit"))?;
            let available = max_vertices
                .checked_sub(self.vertices)
                .ok_or_else(|| over("normal tangent vertex limit"))?;
            let vertex_limit = usize::try_from(available)
                .unwrap_or(usize::MAX)
                .saturating_add(vertices.len())
                .min(uv_limit);
            let uv = self
                .model
                .mesh_uvs
                .iter_mut()
                .find(|uv| uv.mesh == mesh_id)
                .ok_or_else(|| unsup(format!("{mesh_id}: normal map requires TEXCOORD_0")))?;
            if uv.tangents.is_empty() {
                // Opposite handedness can be split without choosing a smoothing rule.
                let generated =
                    generated_tangents::generate(&vertices, &triangles, &uv.uv, vertex_limit)
                        .map_err(|message| {
                            if message.contains("vertex limit") {
                                over(format!("{mesh_id}: {message}"))
                            } else {
                                unsup(format!("{mesh_id}: {message}"))
                            }
                        })?;
                let extra = generated.sources.len() - vertices.len();
                add(&mut self.vertices, extra as u64, max_vertices, "vertices")?;
                if extra != 0 {
                    let mut expanded_vertices = Vec::new();
                    let mut expanded_uv = Vec::new();
                    let mut original_indices = Vec::new();
                    expanded_vertices
                        .try_reserve_exact(generated.sources.len())
                        .map_err(|_| over("tangent vertex allocation failed"))?;
                    expanded_uv
                        .try_reserve_exact(generated.sources.len())
                        .map_err(|_| over("tangent UV allocation failed"))?;
                    original_indices
                        .try_reserve_exact(generated.sources.len())
                        .map_err(|_| over("tangent remap allocation failed"))?;
                    let old_remap = self.vertex_remaps.get(&mesh_id);
                    for &index in &generated.sources {
                        let index = index as usize;
                        expanded_vertices.push(vertices[index]);
                        expanded_uv.push(uv.uv[index]);
                        original_indices.push(match old_remap {
                            Some(remap) => *remap
                                .get(index)
                                .ok_or_else(|| bad("tangent source remap index"))?,
                            None => index as u32,
                        });
                    }
                    vertices = expanded_vertices;
                    uv.uv = expanded_uv;
                    self.vertex_remaps.insert(mesh_id.clone(), original_indices);
                }
                triangles = generated.triangles;
                uv.tangents = generated.tangents;
            }
            for triangle in &triangles {
                let handedness =
                    triangle.map(|index| uv.tangents.get(index as usize).map(|t| t[3]));
                if handedness[0].is_none()
                    || handedness[0] != handedness[1]
                    || handedness[0] != handedness[2]
                {
                    return Err(bad(format!(
                        "{mesh_id}: triangle has invalid or inconsistent tangent handedness"
                    )));
                }
            }
        }
        let source_mesh = MeshSource3d::Indexed {
            vertices,
            triangles,
        };
        // Reuses the scene crate's own admission: nonempty, finite, indices in range.
        let admitted = admit_mesh_source(&source_mesh, &source, &mesh_id)
            .map_err(|error| bad(error.to_string()))?;
        self.model.meshes.push(Mesh3d {
            id: mesh_id.clone(),
            source: source_mesh,
        });
        Ok(Prim {
            mesh_id,
            material: primitive.material().index(),
            vertices: admitted.vertices,
            triangles: admitted.triangles,
            bounds,
        })
    }
}

/// A validated accessor window: every `get` stays inside the buffer view.
struct Raw<'a> {
    data: &'a [u8],
    stride: usize,
    size: usize,
    count: usize,
}

impl<'a> Raw<'a> {
    fn new(buffers: &'a [Vec<u8>], accessor: &Accessor<'_>, size: usize, max: u64) -> Res<Self> {
        let index = accessor.index();
        if accessor.sparse().is_some() {
            return Err(unsup(format!("accessor {index} is sparse")));
        }
        let count = accessor.count();
        // Checked before anything is allocated for this accessor.
        if count as u64 > max {
            return Err(over(format!(
                "accessor {index} count {count} exceeds {max}"
            )));
        }
        let view = accessor
            .view()
            .ok_or_else(|| unsup(format!("accessor {index} has no bufferView")))?;
        let outside = || bad(format!("accessor {index} reads outside its buffer"));
        let end = view
            .offset()
            .checked_add(view.length())
            .ok_or_else(outside)?;
        let window = buffers
            .get(view.buffer().index())
            .and_then(|buffer| buffer.get(view.offset()..end))
            .ok_or_else(outside)?;
        let stride = view.stride().unwrap_or(size);
        if stride < size {
            return Err(bad(format!(
                "accessor {index} stride is below its element size"
            )));
        }
        let data = window.get(accessor.offset()..).ok_or_else(outside)?;
        let needed = match count.checked_sub(1) {
            None => 0,
            Some(last) => last
                .checked_mul(stride)
                .and_then(|bytes| bytes.checked_add(size))
                .ok_or_else(outside)?,
        };
        if needed > data.len() {
            return Err(outside());
        }
        Ok(Self {
            data,
            stride,
            size,
            count,
        })
    }

    fn get(&self, element: usize) -> Res<&'a [u8]> {
        element
            .checked_mul(self.stride)
            .and_then(|start| self.data.get(start..start.checked_add(self.size)?))
            .ok_or_else(|| bad("accessor element outside its buffer view"))
    }
}

fn floats<const N: usize>(
    buffers: &[Vec<u8>],
    accessor: &Accessor<'_>,
    dimensions: Dimensions,
    max: u64,
) -> Res<Vec<[f32; N]>> {
    let index = accessor.index();
    if accessor.data_type() != DataType::F32 || accessor.dimensions() != dimensions {
        return Err(unsup(format!(
            "accessor {index} must be float {dimensions:?} (quantized attributes are not imported)"
        )));
    }
    let raw = Raw::new(buffers, accessor, 4 * N, max)?;
    let mut out = Vec::with_capacity(raw.count);
    for element in 0..raw.count {
        let mut value = [0.0f32; N];
        for (slot, bytes) in value.iter_mut().zip(raw.get(element)?.chunks_exact(4)) {
            *slot = f32::from_le_bytes(bytes.try_into().map_err(|_| bad("short float"))?);
        }
        if !value.iter().all(|component| component.is_finite()) {
            return Err(bad(format!("accessor {index} contains a non-finite value")));
        }
        out.push(value);
    }
    Ok(out)
}

fn base64(text: &str) -> Res<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return Err(bad("invalid base64 in data URI")),
        };
        acc = acc << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// glTF factors are linear; `Material3d::base_rgba` is encoded sRGB.
fn srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn to64(columns: [[f32; 4]; 4]) -> Mat4 {
    let mut out = [0.0; 16];
    for (slot, value) in out.iter_mut().zip(columns.iter().flatten()) {
        *slot = f64::from(*value);
    }
    out
}

fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            out[4 * column + row] = (0..4).map(|k| a[4 * k + row] * b[4 * column + k]).sum();
        }
    }
    out
}

// ponytail: Object3d only holds T*R*S, so a sheared world matrix (non-uniform parent
// scale above a rotated child) is refused; bake such instances into vertices if real
// assets need it.
fn decompose(m: &Mat4) -> Result<Transform3d, &'static str> {
    if [m[3], m[7], m[11], m[15] - 1.0]
        .iter()
        .any(|value| value.abs() > 1.0e-6)
    {
        return Err("is not affine");
    }
    let mut axes = [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]];
    let mut scale = [0.0; 3];
    for (axis, length) in axes.iter_mut().zip(&mut scale) {
        *length = axis.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !length.is_finite() || *length <= 0.0 {
            return Err("has a zero or non-finite scale");
        }
        *axis = axis.map(|v| v / *length);
    }
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let [x, y, z] = axes;
    if [dot(x, y), dot(x, z), dot(y, z)]
        .iter()
        .any(|value| value.abs() > 1.0e-4)
    {
        return Err("has shear, which a TRS object transform cannot represent");
    }
    let cross = [
        y[1] * z[2] - y[2] * z[1],
        y[2] * z[0] - y[0] * z[2],
        y[0] * z[1] - y[1] * z[0],
    ];
    let mut x = x;
    if dot(x, cross) < 0.0 {
        scale[0] = -scale[0];
        x = x.map(|v| -v);
    }
    // Rotation matrix R[row][col] with columns x, y, z.
    let (m00, m10, m20) = (x[0], x[1], x[2]);
    let (m01, m11, m21) = (y[0], y[1], y[2]);
    let (m02, m12, m22) = (z[0], z[1], z[2]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, s / 4.0]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [s / 4.0, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, s / 4.0, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, s / 4.0, (m10 - m01) / s]
    };
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return Err("has no valid rotation");
    }
    Ok(Transform3d {
        translation: [m[12], m[13], m[14]],
        rotation_xyzw: q.map(|v| v / norm),
        scale,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct UniformTextureTransform {
    pub offset: [f32; 2],
    pub scale: [f32; 2],
    pub rotation: f32,
}

pub(crate) fn uniform_material_texture_transform(
    material: &gltf::Material<'_>,
) -> Res<Option<UniformTextureTransform>> {
    let pbr = material.pbr_metallic_roughness();
    let slots: [Option<gltf::texture::TextureTransform<'_>>; 3] = [
        pbr.base_color_texture()
            .and_then(|info| info.texture_transform()),
        pbr.metallic_roughness_texture()
            .and_then(|info| info.texture_transform()),
        material
            .emissive_texture()
            .and_then(|info| info.texture_transform()),
    ];
    let mut found: Option<UniformTextureTransform> = None;
    for slot in slots.into_iter().flatten() {
        if slot.tex_coord().is_some_and(|set| set != 0) {
            return Err(unsup(
                "KHR_texture_transform with non-zero texCoord is unsupported",
            ));
        }
        let candidate = UniformTextureTransform {
            offset: slot.offset(),
            scale: slot.scale(),
            rotation: slot.rotation(),
        };
        if !candidate.offset.iter().all(|v| v.is_finite())
            || !candidate.scale.iter().all(|v| v.is_finite())
            || !candidate.rotation.is_finite()
        {
            return Err(bad("KHR_texture_transform contains non-finite value"));
        }
        if let Some(prev) = found {
            if prev != candidate {
                return Err(unsup(
                    "KHR_texture_transform differs across texture slots on the same material",
                ));
            }
        } else {
            found = Some(candidate);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn f32s(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn no_external(uri: &str) -> Result<Vec<u8>, String> {
        Err(format!("unexpected external read of {uri}"))
    }

    fn convert_with(doc: &Value, bin: &[u8], limits: &ConvertLimits) -> Res<ConvertedModel> {
        let bytes = serde_json::to_vec(doc).unwrap();
        convert_gltf(&bytes, limits, &mut |uri| {
            if uri == "mesh.bin" {
                Ok(bin.to_vec())
            } else {
                Err("not found".into())
            }
        })
    }

    fn convert(doc: &Value, bin: &[u8]) -> Res<ConvertedModel> {
        convert_with(doc, bin, &ConvertLimits::default())
    }

    /// Triangle in the XY plane, counter-clockwise: 36 bytes of positions, 6 of u16 indices.
    fn triangle_bin() -> Vec<u8> {
        let mut bin = f32s(&[-1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        for index in [0u16, 1, 2] {
            bin.extend(index.to_le_bytes());
        }
        bin
    }

    fn triangle_doc() -> Value {
        json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                 "min": [-1.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ],
            "bufferViews": [
                {"buffer": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6}
            ],
            "buffers": [{"byteLength": 42, "uri": "mesh.bin"}]
        })
    }

    fn with_scene_light(doc: &mut Value, light: Value) {
        doc["extensionsUsed"] = json!(["KHR_lights_punctual"]);
        doc["extensions"] = json!({"KHR_lights_punctual":{"lights":[light]}});
        doc["scenes"][0]["nodes"] = json!([0, 1]);
        // The child light inherits both the translated and rotated parent frame.
        let s = std::f64::consts::FRAC_1_SQRT_2;
        doc["nodes"].as_array_mut().unwrap().extend([
            json!({"translation":[2,1,0],"rotation":[0,s,0,s],"children":[2]}),
            json!({"translation":[0,0,3],"extensions":{"KHR_lights_punctual":{"light":0}}}),
        ]);
    }

    fn convert_with_scene_lights(doc: &Value, bin: &[u8]) -> Res<GltfConversion> {
        let bytes = serde_json::to_vec(doc).unwrap();
        convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |uri| {
                if uri == "mesh.bin" {
                    Ok(bin.to_vec())
                } else {
                    Err("not found".into())
                }
            },
            &GltfImportOptions {
                scene_lights: true,
                animation: GltfAnimationSelection::Rest,
                ..Default::default()
            },
        )
    }

    #[test]
    fn punctual_import_preserves_world_frame_and_default_appearance() {
        use rve_scene::scene3d::PunctualEmitter3d;
        let mut doc = triangle_doc();
        with_scene_light(
            &mut doc,
            json!({
                "type":"spot","color":[0.5,0.25,1.0],"intensity":2.0,"range":8.0,
                "spot":{"innerConeAngle":0.1,"outerConeAngle":0.5}
            }),
        );
        let original = convert(&doc, &triangle_bin()).unwrap();
        assert!(
            original
                .warnings
                .iter()
                .any(|w| w.contains("KHR_lights_punctual"))
        );
        let mut imported = convert_with_scene_lights(&doc, &triangle_bin()).unwrap();
        let lights = imported.scene_lights.as_ref().unwrap();
        assert_eq!(lights.len(), 1);
        assert_eq!(lights[0].linear_rgb, [0.5, 0.25, 1.0]);
        assert_eq!(lights[0].intensity, 2.0);
        let s = std::f64::consts::FRAC_1_SQRT_2;
        assert!(close(&lights[0].rotation_xyzw, &[0.0, s, 0.0, s]));
        let Some(PunctualEmitter3d::Spot {
            position,
            range,
            inner_cone_radians,
            outer_cone_radians,
        }) = &lights[0].emitter
        else {
            panic!("spot light expected")
        };
        assert!(close(position, &[5.0, 1.0, 0.0]));
        assert_eq!(*range, Some(8.0));
        assert!((*inner_cone_radians - 0.1).abs() < 1e-6);
        assert!((*outer_cone_radians - 0.5).abs() < 1e-6);
        let rve_scene::Content::Scene3d { scene } =
            crate::placement::fitted_content(&mut imported, 100, 100, [0.0; 4]).unwrap()
        else {
            panic!("native scene expected")
        };
        assert_eq!(scene.ambient_rgb, [0.0; 3]);
        assert_eq!(scene.lights.len(), 1);
        assert_eq!(scene.lights[0].id, "gltf_light_node_2");
    }

    #[test]
    fn punctual_import_rejects_invalid_lights_and_missing_references() {
        let mut doc = triangle_doc();
        assert!(convert_with_scene_lights(&doc, &triangle_bin()).is_err());
        with_scene_light(&mut doc, json!({"type":"point","intensity":65.0}));
        assert!(convert_with_scene_lights(&doc, &triangle_bin()).is_err());
        doc["extensions"]["KHR_lights_punctual"]["lights"][0]["intensity"] = json!(1.0);
        doc["nodes"][2]["extensions"]["KHR_lights_punctual"]["light"] = json!(99);
        assert!(convert_with_scene_lights(&doc, &triangle_bin()).is_err());
    }

    #[test]
    fn omitted_spot_object_uses_gltf_defaults_but_null_remains_invalid() {
        use rve_scene::scene3d::PunctualEmitter3d;
        let mut doc = triangle_doc();
        with_scene_light(&mut doc, json!({"type":"spot"}));
        let result = convert_with_scene_lights(&doc, &triangle_bin()).unwrap();
        let Some(PunctualEmitter3d::Spot {
            inner_cone_radians,
            outer_cone_radians,
            ..
        }) = result.scene_lights.unwrap()[0].emitter
        else {
            panic!("spot light expected")
        };
        assert_eq!(inner_cone_radians, 0.0);
        assert!((outer_cone_radians - std::f64::consts::FRAC_PI_4).abs() < 1e-6);
        // Applying the optional spot defaults must still validate unrelated references.
        let mut malformed = doc.clone();
        malformed["meshes"][0]["primitives"][0]["indices"] = json!(999);
        assert!(matches!(
            convert_with_scene_lights(&malformed, &triangle_bin()),
            Err(ImportError::Parse(message)) if message.contains("indices")
        ));
        doc["extensions"]["KHR_lights_punctual"]["lights"][0]["spot"] = Value::Null;
        assert!(convert_with_scene_lights(&doc, &triangle_bin()).is_err());
    }

    #[test]
    fn animated_light_ancestor_uses_sampled_world_positions() {
        let mut doc = triangle_doc();
        with_scene_light(&mut doc, json!({"type":"point"}));
        let mut bin = triangle_bin();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let times = bin.len();
        bin.extend(f32s(&[0.0, 1.0]));
        let values = bin.len();
        bin.extend(f32s(&[3.0, 1.0, 0.0, 4.0, 1.0, 0.0]));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":times,"byteLength":8}),
            json!({"buffer":0,"byteOffset":values,"byteLength":24}),
        ]);
        doc["accessors"].as_array_mut().unwrap().extend([
            json!({"bufferView":2,"componentType":5126,"count":2,"type":"SCALAR","min":[0.0],"max":[1.0]}),
            json!({"bufferView":3,"componentType":5126,"count":2,"type":"VEC3"}),
        ]);
        doc["animations"] = json!([{"channels":[{"sampler":0,
            "target":{"node":1,"path":"translation"}}],
            "samplers":[{"input":2,"output":3,"interpolation":"LINEAR"}]}]);
        assert!(convert_with_scene_lights(&doc, &bin).is_ok());
        let bytes = serde_json::to_vec(&doc).unwrap();
        let options = GltfImportOptions {
            scene_lights: true,
            animation: GltfAnimationSelection::Index(0),
            ..Default::default()
        };
        let converted = convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &options,
        )
        .unwrap();
        let light = &converted.scene_lights.unwrap()[0];
        let Some(rve_scene::scene3d::PunctualEmitter3d::Point { position, .. }) = light.emitter
        else {
            panic!("point light expected")
        };
        assert!(close(&position, &[6.0, 1.0, 0.0]));
        assert_eq!(light.position_tracks.len(), 1);
        let track = &light.position_tracks[0];
        assert_eq!(track.axis, rve_scene::scene3d::Axis3d::X);
        assert_eq!(track.keyframes.len(), 31);
        assert!((track.keyframes[15].value - 6.5).abs() < 1e-6);
        assert!((track.keyframes[30].value - 7.0).abs() < 1e-6);
        assert!(light.rotation_keys.is_empty());

        // STEP holds the prior world position across fractional samples.
        doc["animations"][0]["samplers"][0]["interpolation"] = json!("STEP");
        let source = serde_json::to_vec(&doc).unwrap();
        let step = convert_gltf_with_options(
            &source,
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &options,
        )
        .unwrap();
        let point = &step.scene_lights.unwrap()[0];
        let keys = &point.position_tracks[0].keyframes;
        assert!(keys.iter().all(|key| key.easing == rve_scene::Easing::Step));
        let scalar = rve_scene::Track {
            property: rve_scene::Property::X,
            keyframes: keys.clone(),
        };
        assert!(
            (scalar.evaluate_sample(rve_scene::FrameSample::new(29, 1, 2).unwrap()) - 6.0).abs()
                < 1e-6
        );
        assert!((scalar.evaluate(30) - 7.0).abs() < 1e-6);

        // Two lights independently flatten their shared parent into the same scene budget.
        let duplicate = doc["nodes"][2].clone();
        doc["nodes"].as_array_mut().unwrap().push(duplicate);
        doc["nodes"][1]["children"] = json!([2, 3]);
        let duplicated = serde_json::to_vec(&doc).unwrap();
        let mut limits = ConvertLimits::default();
        limits.source.max_animation_keys = 50;
        let error =
            convert_gltf_with_options(&duplicated, &limits, &mut |_| Ok(bin.clone()), &options)
                .unwrap_err();
        assert!(matches!(error, ImportError::Limit(message) if message.contains("animation keys")));
    }

    #[test]
    fn animated_parent_rotation_moves_and_aims_a_spot_light() {
        use rve_scene::scene3d::PunctualEmitter3d;
        let mut doc = triangle_doc();
        with_scene_light(&mut doc, json!({"type":"spot"}));
        doc["nodes"][1]["rotation"] = json!([0.0, 0.0, 0.0, 1.0]);
        let mut bin = triangle_bin();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let times = bin.len();
        bin.extend(f32s(&[0.0, 1.0]));
        let values = bin.len();
        bin.extend(f32s(&[
            0.0, 0.0, 0.0, 1.0, 0.0, 0.70710677, 0.0, 0.70710677,
        ]));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":times,"byteLength":8}),
            json!({"buffer":0,"byteOffset":values,"byteLength":32}),
        ]);
        doc["accessors"].as_array_mut().unwrap().extend([
            json!({"bufferView":2,"componentType":5126,"count":2,"type":"SCALAR","min":[0.0],"max":[1.0]}),
            json!({"bufferView":3,"componentType":5126,"count":2,"type":"VEC4"}),
        ]);
        doc["animations"] = json!([{"channels":[{"sampler":0,
            "target":{"node":1,"path":"rotation"}}],
            "samplers":[{"input":2,"output":3,"interpolation":"LINEAR"}]}]);
        let bytes = serde_json::to_vec(&doc).unwrap();
        let options = GltfImportOptions {
            scene_lights: true,
            animation: GltfAnimationSelection::Index(0),
            ..Default::default()
        };
        let imported = convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &options,
        )
        .unwrap();
        let light = &imported.scene_lights.unwrap()[0];
        let Some(PunctualEmitter3d::Spot { position, .. }) = light.emitter else {
            panic!("spot light expected")
        };
        assert!(close(&position, &[2.0, 1.0, 3.0]));
        assert_eq!(light.rotation_keys.len(), 31);
        assert!(close(
            &light.rotation_keys[15].value_xyzw,
            &[
                0.0,
                (std::f64::consts::PI / 8.0).sin(),
                0.0,
                (std::f64::consts::PI / 8.0).cos()
            ]
        ));
        let mut step_doc = doc.clone();
        step_doc["animations"][0]["samplers"][0]["interpolation"] = json!("STEP");
        let step = convert_gltf_with_options(
            &serde_json::to_vec(&step_doc).unwrap(),
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &options,
        )
        .unwrap();
        let spot = &step.scene_lights.unwrap()[0];
        assert!(
            spot.rotation_keys
                .iter()
                .all(|key| key.easing == rve_scene::Easing::Step)
        );
        assert!(
            spot.position_tracks
                .iter()
                .flat_map(|track| &track.keyframes)
                .all(|key| key.easing == rve_scene::Easing::Step)
        );
        assert_eq!(
            spot.rotation_keys[29].value_xyzw,
            spot.rotation_keys[0].value_xyzw
        );
        assert_ne!(
            spot.rotation_keys[30].value_xyzw,
            spot.rotation_keys[0].value_xyzw
        );

        let x = light
            .position_tracks
            .iter()
            .find(|track| track.axis == rve_scene::scene3d::Axis3d::X)
            .unwrap();
        let z = light
            .position_tracks
            .iter()
            .find(|track| track.axis == rve_scene::scene3d::Axis3d::Z)
            .unwrap();
        let half = 3.0 / 2.0_f64.sqrt();
        assert!((x.keyframes[15].value - (2.0 + half)).abs() < 1e-6);
        assert!((z.keyframes[15].value - half).abs() < 1e-6);
        assert!(light.rotation_keys.windows(2).all(|keys| {
            keys[0]
                .value_xyzw
                .iter()
                .zip(keys[1].value_xyzw)
                .map(|(a, b)| a * b)
                .sum::<f64>()
                >= 0.0
        }));
    }

    fn indexed(model: &ConvertedModel, mesh: usize) -> (&[Vertex3d], &[[u32; 3]]) {
        match &model.meshes[mesh].source {
            MeshSource3d::Indexed {
                vertices,
                triangles,
            } => (vertices, triangles),
            other => panic!("unexpected mesh source {other:?}"),
        }
    }

    fn close(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.0e-6)
    }

    #[test]
    fn triangle_with_external_buffer_and_computed_normals() {
        let model = convert(&triangle_doc(), &triangle_bin()).unwrap();
        let (vertices, triangles) = indexed(&model, 0);
        assert_eq!(triangles, [[0, 1, 2]]);
        assert_eq!(vertices.len(), 3);
        assert_eq!(vertices[2].position, [0.0, 1.0, 0.0]);
        assert!(close(&vertices[0].normal, &[0.0, 0.0, 2.0]));
        assert_eq!(model.objects.len(), 1);
        assert_eq!(model.objects[0].mesh, "mesh0_p0");
        assert_eq!(model.objects[0].material, "material_default");
        assert_eq!(model.objects[0].transform.scale, [1.0; 3]);
        assert_eq!(
            model.objects[0].transform.rotation_xyzw,
            [0.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(model.materials.len(), 1);
        assert!(model.mesh_uvs.is_empty());
        assert_eq!(
            model.world_bounds,
            Some(Bounds3 {
                min: [-1.0, 0.0, 0.0],
                max: [1.0, 1.0, 0.0]
            })
        );
        assert!(model.warnings.iter().any(|w| w.contains("no NORMAL")));
    }

    #[test]
    fn triangle_with_data_uri_and_u8_indices() {
        let mut bin = f32s(&[-1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        bin.extend([2u8, 0, 1]);
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut encoded = String::new();
        for chunk in bin.chunks(3) {
            let n = chunk.iter().fold(0u32, |n, byte| n << 8 | u32::from(*byte))
                << (8 * (3 - chunk.len()));
            for k in 0..=chunk.len() {
                encoded.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
            }
        }
        let mut doc = triangle_doc();
        doc["buffers"][0] = json!({
            "byteLength": 39,
            "uri": format!("data:application/octet-stream;base64,{encoded}")
        });
        doc["bufferViews"][1]["byteLength"] = json!(3);
        doc["accessors"][1]["componentType"] = json!(5121);
        let bytes = serde_json::to_vec(&doc).unwrap();
        let model = convert_gltf(&bytes, &ConvertLimits::default(), &mut no_external).unwrap();
        assert_eq!(indexed(&model, 0).1, [[2, 0, 1]]);
        assert_eq!(base64("AAECAw==").unwrap(), [0, 1, 2, 3]);
        assert!(base64("AA!C").is_err());
    }

    /// Interleaved POSITION/NORMAL/TEXCOORD_0 (stride 32) with u32 indices.
    fn quad() -> (Value, Vec<u8>) {
        let mut bin = Vec::new();
        for (x, y) in [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            bin.extend(f32s(&[x, y, 0.0, 0.0, 0.0, 1.0, x, 1.0 - y]));
        }
        for index in [0u32, 1, 2, 0, 2, 3] {
            bin.extend(index.to_le_bytes());
        }
        let doc = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{
                "attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2},
                "indices": 3, "material": 0
            }]}],
            "materials": [{
                "pbrMetallicRoughness": {
                    "baseColorFactor": [1.0, 0.5, 0.0, 0.25],
                    "metallicFactor": 0.25, "roughnessFactor": 0.5
                },
                "alphaMode": "MASK", "alphaCutoff": 0.3, "doubleSided": true
            }],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
                 "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]},
                {"bufferView": 0, "byteOffset": 12, "componentType": 5126, "count": 4, "type": "VEC3"},
                {"bufferView": 0, "byteOffset": 24, "componentType": 5126, "count": 4, "type": "VEC2"},
                {"bufferView": 1, "componentType": 5125, "count": 6, "type": "SCALAR"}
            ],
            "bufferViews": [
                {"buffer": 0, "byteLength": 128, "byteStride": 32},
                {"buffer": 0, "byteOffset": 128, "byteLength": 24}
            ],
            "buffers": [{"byteLength": 152, "uri": "mesh.bin"}]
        });
        (doc, bin)
    }

    #[test]
    fn metallic_roughness_import_is_explicit_and_preserves_source_factors() {
        let (doc, bin) = quad();
        let legacy = convert(&doc, &bin).unwrap();
        assert!(legacy.materials[0].pbr.is_none());
        let bytes = serde_json::to_vec(&doc).unwrap();
        let options = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..GltfImportOptions::default()
        };
        let native = convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |uri| {
                if uri == "mesh.bin" {
                    Ok(bin.clone())
                } else {
                    Err("not found".into())
                }
            },
            &options,
        )
        .unwrap();
        let pbr = native.model.materials[0].pbr.unwrap();
        assert_eq!(pbr.metallic, 0.25);
        assert_eq!(pbr.roughness, 0.5);
        assert_eq!(pbr.emissive_rgb, [0.0; 3]);
    }

    #[test]
    fn emissive_factor_is_preserved_only_for_opt_in_pbr() {
        let (mut doc, bin) = quad();
        doc["materials"][0]["emissiveFactor"] = json!([0.125, 0.5, 1.0]);
        let legacy = convert(&doc, &bin).unwrap();
        assert!(legacy.materials[0].pbr.is_none());
        assert!(
            legacy
                .warnings
                .iter()
                .any(|warning| warning.contains("emissive is dropped"))
        );
        let options = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..GltfImportOptions::default()
        };
        let load = |uri: &str| {
            if uri == "mesh.bin" {
                Ok(bin.clone())
            } else {
                Err("not found".into())
            }
        };
        let native = convert_gltf_with_options(
            &serde_json::to_vec(&doc).unwrap(),
            &ConvertLimits::default(),
            &mut load.clone(),
            &options,
        )
        .unwrap();
        assert_eq!(
            native.model.materials[0].pbr.unwrap().emissive_rgb,
            [0.125, 0.5, 1.0]
        );
        assert!(
            !native
                .model
                .warnings
                .iter()
                .any(|warning| warning.contains("emissive is dropped"))
        );
        // Emissive RGB remains meaningful even when the PNG alpha is zero.
        doc["images"] = json!([{ "uri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQaHBgAAACRQDRyJzEdAAAAABJRU5ErkJggg==" }]);
        doc["textures"] = json!([{ "source": 0 }]);
        doc["materials"][0]["emissiveTexture"] = json!({ "index": 0 });
        let textured = convert_gltf_with_options(
            &serde_json::to_vec(&doc).unwrap(),
            &ConvertLimits::default(),
            &mut load.clone(),
            &options,
        )
        .unwrap();
        assert_eq!(textured.texture_emissive.len(), 1);
        assert_eq!(textured.asset_files.len(), 1);
        assert!(
            !textured
                .model
                .warnings
                .iter()
                .any(|warning| warning.contains("textures are dropped"))
        );
        for value in [-0.1, 1.1] {
            doc["materials"][0]["emissiveFactor"] = json!([value, 0.0, 0.0]);
            assert!(
                convert_gltf_with_options(
                    &serde_json::to_vec(&doc).unwrap(),
                    &ConvertLimits::default(),
                    &mut load.clone(),
                    &options
                )
                .is_err()
            );
        }
    }

    #[test]
    fn indexed_quad_with_normals_uvs_and_material() {
        let (doc, bin) = quad();
        let model = convert(&doc, &bin).unwrap();
        let (vertices, triangles) = indexed(&model, 0);
        assert_eq!(triangles, [[0, 1, 2], [0, 2, 3]]);
        assert_eq!(vertices[2].position, [1.0, 1.0, 0.0]);
        assert!(vertices.iter().all(|v| v.normal == [0.0, 0.0, 1.0]));
        assert_eq!(model.mesh_uvs.len(), 1);
        assert_eq!(model.mesh_uvs[0].mesh, "mesh0_p0");
        assert_eq!(
            model.mesh_uvs[0].uv,
            [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]
        );
        let material = &model.materials[0];
        assert_eq!(model.objects[0].material, material.id);
        assert!((material.base_rgba[0] - 1.0).abs() < 1.0e-6);
        assert!((material.base_rgba[1] - 0.735_357).abs() < 1.0e-4); // sRGB(0.5)
        assert_eq!(material.base_rgba[3], 0.25);
        assert_eq!(material.diffuse, 0.75);
        assert!((material.specular_rgb[0] - 0.28).abs() < 1.0e-6);
        assert!((material.shininess - 30.0).abs() < 1.0e-9); // 2 / 0.5^4 - 2
        assert_eq!(material.cull, CullMode3d::None);
        match material.alpha {
            AlphaMode3d::Mask { cutoff } => assert!((cutoff - 0.3).abs() < 1.0e-6),
            other => panic!("unexpected alpha mode {other:?}"),
        }
        assert!(model.warnings.is_empty(), "{:?}", model.warnings);
    }

    fn hierarchy_doc(parent_matrix: [f32; 16], child_rotation: [f32; 4]) -> Value {
        let mut doc = triangle_doc();
        doc["nodes"] = json!([
            {"matrix": parent_matrix, "children": [1]},
            {"mesh": 0, "translation": [1.0, 0.0, 0.0], "rotation": child_rotation}
        ]);
        doc
    }

    #[test]
    fn matrix_parent_and_trs_child_flatten_to_one_world_transform() {
        // Parent: uniform scale 2, translation (1, 2, 3). Child: +1 on X, 90 degrees about Z.
        let parent = [
            2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 1.0, 2.0, 3.0, 1.0,
        ];
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let model = convert(
            &hierarchy_doc(parent, [0.0, 0.0, half, half]),
            &triangle_bin(),
        )
        .unwrap();
        assert_eq!(model.objects.len(), 1);
        assert_eq!(model.objects[0].id, "node1_p0");
        let transform = model.objects[0].transform;
        assert!(close(&transform.translation, &[3.0, 2.0, 3.0]));
        assert!(close(&transform.scale, &[2.0, 2.0, 2.0]));
        let h = std::f64::consts::FRAC_1_SQRT_2;
        assert!(close(&transform.rotation_xyzw, &[0.0, 0.0, h, h]));
        // Local (-1,0,0),(1,0,0),(0,1,0) -> rotated (0,-1,0),(0,1,0),(-1,0,0) -> x2 + (3,2,3).
        let bounds = model.world_bounds.unwrap();
        assert!(close(&bounds.min.map(f64::from), &[1.0, 0.0, 3.0]));
        assert!(close(&bounds.max.map(f64::from), &[3.0, 4.0, 3.0]));
    }

    #[test]
    fn mirrored_and_sheared_world_transforms() {
        let mirror = [
            -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let model = convert(
            &hierarchy_doc(mirror, [0.0, 0.0, 0.0, 1.0]),
            &triangle_bin(),
        )
        .unwrap();
        let transform = model.objects[0].transform;
        assert!(close(&transform.scale, &[-1.0, 1.0, 1.0]));
        assert!(close(&transform.rotation_xyzw, &[0.0, 0.0, 0.0, 1.0]));
        assert!(close(&transform.translation, &[-1.0, 0.0, 0.0]));

        // Non-uniform parent scale above a 45 degree child rotation shears.
        let stretch = [
            2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let (s, c) = (22.5f32.to_radians().sin(), 22.5f32.to_radians().cos());
        let error =
            convert(&hierarchy_doc(stretch, [0.0, 0.0, s, c]), &triangle_bin()).unwrap_err();
        assert!(matches!(error, ImportError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("shear"));
    }

    fn glb(json: &Value, bin: &[u8]) -> Vec<u8> {
        let mut json = serde_json::to_vec(json).unwrap();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let mut bin = bin.to_vec();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut out = b"glTF".to_vec();
        out.extend(2u32.to_le_bytes());
        out.extend((total as u32).to_le_bytes());
        out.extend((json.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(json);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(bin);
        out
    }

    #[test]
    fn glb_container_uses_the_binary_chunk() {
        let mut doc = triangle_doc();
        doc["buffers"] = json!([{"byteLength": 42}]);
        let bytes = glb(&doc, &triangle_bin());
        let model = convert_gltf(&bytes, &ConvertLimits::default(), &mut no_external).unwrap();
        assert_eq!(indexed(&model, 0).1, [[0, 1, 2]]);

        // Truncating the container must fail cleanly, at any cut.
        for cut in [bytes.len() - 1, bytes.len() - 44, 20, 12, 5] {
            assert!(
                convert_gltf(&bytes[..cut], &ConvertLimits::default(), &mut no_external).is_err()
            );
        }
        // A GLB whose JSON declares a BIN buffer but ships none.
        let mut no_bin = glb(&doc, &[]);
        no_bin.truncate(no_bin.len() - 8);
        let total = no_bin.len() as u32;
        no_bin[8..12].copy_from_slice(&total.to_le_bytes());
        assert!(convert_gltf(&no_bin, &ConvertLimits::default(), &mut no_external).is_err());
    }

    #[test]
    fn accessors_outside_their_buffers_are_rejected() {
        type DocCase = (&'static str, fn(&mut Value));
        let bin = triangle_bin();
        let cases: [DocCase; 6] = [
            ("count", |doc| {
                doc["accessors"][0]["count"] = json!(4);
            }),
            ("accessor offset", |doc| {
                doc["accessors"][1]["byteOffset"] = json!(2);
            }),
            ("view length", |doc| {
                doc["bufferViews"][1]["byteLength"] = json!(4000);
            }),
            ("view offset", |doc| {
                doc["bufferViews"][0]["byteOffset"] = json!(u64::MAX);
            }),
            ("stride", |doc| {
                doc["bufferViews"][0]["byteStride"] = json!(16);
            }),
            ("buffer length", |doc| {
                doc["buffers"][0]["byteLength"] = json!(4096);
            }),
        ];
        for (name, mutate) in cases {
            let mut doc = triangle_doc();
            mutate(&mut doc);
            assert!(convert(&doc, &bin).is_err(), "{name} should be rejected");
        }
        // An index that points past the vertex table.
        let mut bin = triangle_bin();
        bin[40] = 9;
        let error = convert(&triangle_doc(), &bin).unwrap_err();
        assert!(error.to_string().contains("triangle index"), "{error}");
    }

    #[test]
    fn cyclic_shared_and_deep_nodes_are_rejected() {
        let mut doc = triangle_doc();
        doc["nodes"] = json!([{"children": [1]}, {"mesh": 0, "children": [0]}]);
        let error = convert(&doc, &triangle_bin()).unwrap_err();
        assert!(error.to_string().contains("more than once"), "{error}");

        doc["nodes"] = json!([{"children": [0]}]);
        assert!(convert(&doc, &triangle_bin()).is_err());

        doc["nodes"] = json!([{"children": [1, 2]}, {"children": [2]}, {"mesh": 0}]);
        assert!(convert(&doc, &triangle_bin()).is_err());

        let mut nodes: Vec<Value> = (1..=5).map(|next| json!({"children": [next]})).collect();
        nodes.push(json!({"mesh": 0}));
        doc["nodes"] = json!(nodes);
        assert!(convert(&doc, &triangle_bin()).is_ok());
        let limits = ConvertLimits {
            max_depth: 4,
            ..ConvertLimits::default()
        };
        let error = convert_with(&doc, &triangle_bin(), &limits).unwrap_err();
        assert!(matches!(error, ImportError::Limit(_)), "{error}");
        let limits = ConvertLimits {
            max_nodes: 5,
            ..ConvertLimits::default()
        };
        assert!(matches!(
            convert_with(&doc, &triangle_bin(), &limits).unwrap_err(),
            ImportError::Limit(_)
        ));
    }

    #[test]
    fn oversized_counts_fail_before_allocation() {
        let limit = |error: ImportError| assert!(matches!(error, ImportError::Limit(_)), "{error}");
        let mut doc = triangle_doc();
        doc["accessors"][0]["count"] = json!(4_000_000_000u64);
        limit(convert(&doc, &triangle_bin()).unwrap_err());
        let mut doc = triangle_doc();
        doc["accessors"][1]["count"] = json!(3_000_000_000u64);
        limit(convert(&doc, &triangle_bin()).unwrap_err());

        let tight = |source: SourceLimits3d| ConvertLimits {
            source,
            ..ConvertLimits::default()
        };
        let doc = triangle_doc();
        limit(
            convert_with(
                &doc,
                &triangle_bin(),
                &tight(SourceLimits3d {
                    max_declared_vertices: 2,
                    ..SourceLimits3d::default()
                }),
            )
            .unwrap_err(),
        );
        limit(
            convert_with(
                &doc,
                &triangle_bin(),
                &tight(SourceLimits3d {
                    max_declared_triangles: 0,
                    ..SourceLimits3d::default()
                }),
            )
            .unwrap_err(),
        );
        limit(
            convert_with(
                &doc,
                &triangle_bin(),
                &ConvertLimits {
                    max_buffer_bytes: 41,
                    ..ConvertLimits::default()
                },
            )
            .unwrap_err(),
        );
        assert!(matches!(
            convert_with(
                &doc,
                &triangle_bin(),
                &ConvertLimits {
                    max_bytes: 10,
                    ..ConvertLimits::default()
                },
            )
            .unwrap_err(),
            ImportError::TooLarge { .. }
        ));
    }

    #[test]
    fn unsupported_features_are_named() {
        let unsupported = |doc: &Value, needle: &str| {
            let error = convert(doc, &triangle_bin()).unwrap_err();
            assert!(matches!(error, ImportError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains(needle), "{error}");
        };
        let mut doc = triangle_doc();
        doc["meshes"][0]["primitives"][0]["mode"] = json!(1);
        unsupported(&doc, "mode");

        let mut doc = triangle_doc();
        doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 0}]);
        unsupported(&doc, "morph");

        let mut doc = triangle_doc();
        doc["accessors"][0]["sparse"] = json!({
            "count": 1,
            "indices": {"bufferView": 1, "componentType": 5123},
            "values": {"bufferView": 0}
        });
        unsupported(&doc, "sparse");

        let mut doc = triangle_doc();
        doc["animations"] = json!([{
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
            "samplers": [{"input": 0, "output": 0}]
        }]);
        unsupported(&doc, "animations");

        let mut doc = triangle_doc();
        doc["extensionsUsed"] = json!(["KHR_draco_mesh_compression"]);
        unsupported(&doc, "draco");

        let mut doc = triangle_doc();
        doc["extensionsUsed"] = json!(["KHR_texture_basisu"]);
        unsupported(&doc, "basisu");

        // Quantized (non-float) positions.
        let mut doc = triangle_doc();
        doc["accessors"][0]["componentType"] = json!(5123);
        unsupported(&doc, "float");

        for uri in ["../mesh.bin", "/etc/passwd", "https://example.com/mesh.bin"] {
            let mut doc = triangle_doc();
            doc["buffers"][0]["uri"] = json!(uri);
            unsupported(&doc, "relative path");
        }
    }

    #[test]
    fn cameras_are_ignored_with_a_warning() {
        let mut doc = triangle_doc();
        doc["cameras"] = json!([{
            "type": "perspective",
            "perspective": {"yfov": 0.8, "znear": 0.1}
        }]);
        doc["nodes"][0]["camera"] = json!(0);
        let model = convert(&doc, &triangle_bin()).unwrap();
        assert!(model.warnings.iter().any(|w| w.contains("cameras")));
    }
    #[test]
    fn advanced_missing_normals_expand_vertices_per_face() {
        let mut doc = triangle_doc();
        let mut bin = f32s(&[0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1.]);
        for index in [0_u16, 1, 2, 0, 3, 1] {
            bin.extend(index.to_le_bytes());
        }
        let color_offset = bin.len();
        bin.extend(f32s(&[
            0.25, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0,
        ]));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"][0]["byteLength"] = json!(48);
        doc["bufferViews"][1]["byteOffset"] = json!(48);
        doc["bufferViews"][1]["byteLength"] = json!(12);
        doc["accessors"][0]["count"] = json!(4);
        doc["accessors"][1]["count"] = json!(6);
        doc["bufferViews"]
            .as_array_mut()
            .unwrap()
            .push(json!({"buffer":0,"byteOffset":color_offset,"byteLength":48}));
        doc["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bufferView":2,"componentType":5126,"count":4,"type":"VEC3"}));
        doc["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(2);
        let bytes = serde_json::to_vec(&doc).unwrap();
        let opts = GltfImportOptions {
            animation: GltfAnimationSelection::Rest,
            ..GltfImportOptions::default()
        };
        let converted = convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &opts,
        )
        .unwrap();
        let (vertices, triangles) = indexed(&converted.model, 0);
        assert_eq!(vertices.len(), 6);
        assert_eq!(triangles, [[0, 1, 2], [3, 4, 5]]);
        assert!(close(&vertices[0].normal, &[0., 0., 1.]));
        assert!(close(&vertices[3].normal, &[0., 1., 0.]));
        // The same original vertex keeps its linear-to-sRGB color after deindexing.
        assert!((vertices[0].color[0] - 0.5370987).abs() < 1e-6);
        assert_eq!(vertices[0].color, vertices[3].color);
        assert_eq!(vertices[1].color, vertices[5].color);
        let mut tight = ConvertLimits::default();
        tight.source.max_declared_vertices = 5;
        assert!(matches!(
            convert_gltf_with_options(&bytes, &tight, &mut |_| Ok(bin.clone()), &opts),
            Err(ImportError::Limit(_))
        ));
    }

    #[test]
    fn advanced_samples_selected_clip_at_declared_integer_frames() {
        let mut doc = triangle_doc();
        let mut bin = triangle_bin();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let time_offset = bin.len();
        bin.extend(f32s(&[0., 1.]));
        let value_offset = bin.len();
        bin.extend(f32s(&[0., 0., 0., 2., 0., 0.]));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":time_offset,"byteLength":8}),
            json!({"buffer":0,"byteOffset":value_offset,"byteLength":24}),
        ]);
        doc["accessors"].as_array_mut().unwrap().extend([
            json!({"bufferView":2,"componentType":5126,"count":2,"type":"SCALAR","min":[0.0],"max":[1.0]}),
            json!({"bufferView":3,"componentType":5126,"count":2,"type":"VEC3"})
        ]);
        doc["animations"] = json!([{"name":"move","channels":[{"sampler":0,
            "target":{"node":0,"path":"translation"}}],"samplers":[{"input":2,"output":3,"interpolation":"LINEAR"}]}]);
        let bytes = serde_json::to_vec(&doc).unwrap();
        let opts = GltfImportOptions {
            metallic_roughness_pbr: false,
            scene_lights: false,
            animation: GltfAnimationSelection::Index(0),
            fps: rve_scene::FrameRate {
                numerator: 2,
                denominator: 1,
            },
            max_frames: 3,
        };
        let result = convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &opts,
        )
        .unwrap();
        let info = result.animation.as_ref().unwrap();
        assert_eq!(
            (info.index, info.output_frames, info.name.as_deref()),
            (0, 3, Some("move"))
        );
        let track = result.model.objects[0]
            .animations
            .translation
            .iter()
            .find(|t| t.axis == rve_scene::scene3d::Axis3d::X)
            .unwrap();
        assert_eq!(
            track.keyframes.iter().map(|k| k.value).collect::<Vec<_>>(),
            [0.0, 1.0, 2.0]
        );
        let too_small = GltfImportOptions {
            max_frames: 2,
            ..opts
        };
        assert!(matches!(
            convert_gltf_with_options(
                &bytes,
                &ConvertLimits::default(),
                &mut |_| Ok(bin.clone()),
                &too_small
            ),
            Err(ImportError::Limit(_))
        ));
        let rest = GltfImportOptions {
            animation: GltfAnimationSelection::Rest,
            ..opts
        };
        let rest = convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &rest,
        )
        .unwrap();
        assert!(rest.animation.is_none());
        assert!(rest.model.objects[0].animations.translation.is_empty());
    }

    #[test]
    fn khr_emissive_strength_unlit_texture_transform_and_rest_morph_targets_import_cleanly() {
        let mut doc = triangle_doc();
        doc["extensionsUsed"] = json!([
            "KHR_materials_emissive_strength",
            "KHR_materials_unlit",
            "KHR_texture_transform"
        ]);
        doc["materials"] = json!([
            {
                "emissiveFactor": [0.2, 0.4, 0.1],
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.8, 0.8, 0.8, 1.0],
                    "metallicFactor": 0.0,
                    "roughnessFactor": 0.5
                },
                "extensions": {
                    "KHR_materials_emissive_strength": { "emissiveStrength": 2.0 }
                }
            },
            {
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.25, 0.5, 0.75, 1.0]
                },
                "extensions": {
                    "KHR_materials_unlit": {}
                }
            }
        ]);
        // Add a rest morph target shifting all vertices by +1 on Y with weight 0.5.
        doc["meshes"][0]["weights"] = json!([0.5]);
        doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 0}]);
        let bytes = serde_json::to_vec(&doc).unwrap();
        let bin = triangle_bin();
        let opts = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..GltfImportOptions::default()
        };
        let converted = convert_gltf_with_options(
            &bytes,
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &opts,
        )
        .unwrap();
        let mat0 = converted.model.materials[0].pbr.unwrap();
        assert!((mat0.emissive_rgb[0] - 0.4).abs() < 1e-5);
        assert!((mat0.emissive_rgb[1] - 0.8).abs() < 1e-5);
        assert!((mat0.emissive_rgb[2] - 0.2).abs() < 1e-5);
        let mat1 = converted.model.materials[1].pbr.unwrap();
        assert!((mat1.emissive_rgb[0] - 0.25).abs() < 1e-5);
        assert!((mat1.emissive_rgb[1] - 0.5).abs() < 1e-5);
        assert!((mat1.emissive_rgb[2] - 0.75).abs() < 1e-5);
        // Morph target weight 0.5 scaled positions by 1.5x (self-delta).
        let rve_scene::scene3d::MeshSource3d::Indexed { vertices, .. } =
            &converted.model.meshes[0].source
        else {
            panic!("expected indexed mesh");
        };
        assert!((vertices[1].position[0] - 1.5).abs() < 1e-5);
        // Shared topology with two independent rest expressions.
        doc["nodes"] = json!([{"mesh":0},{"mesh":0,"weights":[0.25]}]);
        doc["scenes"] = json!([{"nodes":[0,1]}]);
        let model = convert_gltf_with_options(
            &serde_json::to_vec(&doc).unwrap(),
            &ConvertLimits::default(),
            &mut |_| Ok(bin.clone()),
            &opts,
        )
        .unwrap()
        .model;
        assert_ne!(model.objects[0].mesh, model.objects[1].mesh);
        for object in &model.objects {
            let mesh = model.meshes.iter().find(|m| m.id == object.mesh).unwrap();
            let MeshSource3d::Indexed { vertices, .. } = &mesh.source else {
                panic!()
            };
            let expected = if mesh.id.ends_with("_node1") {
                1.25
            } else {
                1.5
            };
            assert!((vertices[1].position[0] - expected).abs() < 1e-5);
        }
    }
}
