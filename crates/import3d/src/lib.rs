//! Bounded glTF 2.0 inspection and conversion for the native 3D authoring path.
//!
//! Conversion returns native geometry, material bindings and captured image
//! bytes. The caller owns camera setup, rendering and atomic publication.

mod convert;
pub mod fit;
pub mod placement;
pub mod prepared;
mod staged;
pub use convert::textures::{CapturedTextures, ImportedImage};
pub use convert::{
    ConvertLimits, ConvertedModel, GltfAnimationInfo, GltfAnimationSelection, GltfConversion,
    GltfImportOptions, convert_gltf, convert_gltf_with_options,
};
pub use staged::{
    MAX_STAGED_GLB_BYTES, inspect_embedded_glb, inspect_embedded_glb_with_scene_lights,
};

use serde::Serialize;
use std::fmt;
use std::fs::File;
use std::io::{Read, Take};
use std::path::Path;

pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("model exceeds the {max} byte inspection limit")]
    TooLarge { max: u64 },
    #[error("invalid glTF: {0}")]
    Parse(String),
    #[error("unsupported glTF feature: {0}")]
    Unsupported(String),
    #[error("model exceeds an import limit: {0}")]
    Limit(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Bounds3 {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Bounds3 {
    fn union(&mut self, other: Self) {
        for axis in 0..3 {
            self.min[axis] = self.min[axis].min(other.min[axis]);
            self.max[axis] = self.max[axis].max(other.max[axis]);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportReport {
    /// `glb` or `gltf`.
    pub container: &'static str,
    pub bytes: u64,
    pub blake3: String,
    pub nodes: usize,
    pub meshes: usize,
    pub primitives: usize,
    pub vertex_references: u64,
    pub triangles: u64,
    pub materials: usize,
    pub textures: usize,
    pub images: usize,
    pub cameras: usize,
    pub skins: usize,
    pub animations: usize,
    /// Bounds of POSITION accessor min/max values in mesh-local space. Node
    /// transforms are not folded in at inspection time.
    pub mesh_local_bounds: Option<Bounds3>,
    pub extensions_used: Vec<String>,
    pub extensions_required: Vec<String>,
    pub warnings: Vec<String>,
    pub unsupported: Vec<String>,
}

impl ImportReport {
    pub fn is_supported(&self) -> bool {
        self.unsupported.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnimationClipSummary {
    pub index: u32,
    pub name: Option<String>,
    pub channels: usize,
    pub samplers: usize,
}

/// List selectable clips in source order without loading referenced buffers or sampling poses.
pub fn inspect_animation_clips(bytes: &[u8]) -> Result<Vec<AnimationClipSummary>, ImportError> {
    let model = parse(bytes)?;
    let clips = model.document.animations();
    // The list is displayed by the editor. Selecting an individual clip does not require listing it.
    if clips.len() > 4096 {
        return Err(ImportError::Limit(
            "clip listing exceeds 4096 entries".into(),
        ));
    }
    Ok(clips
        .map(|clip| AnimationClipSummary {
            index: clip.index() as u32,
            name: clip.name().map(str::to_owned),
            channels: clip.channels().count(),
            samplers: clip.samplers().count(),
        })
        .collect())
}

pub fn inspect_path(path: &Path) -> Result<ImportReport, ImportError> {
    inspect_path_with_limit(path, DEFAULT_MAX_BYTES)
}

pub fn inspect_path_with_limit(path: &Path, max_bytes: u64) -> Result<ImportReport, ImportError> {
    inspect_bytes(&read_bounded(path, max_bytes)?)
}

/// Read a whole file, refusing anything longer than `max_bytes`.
pub fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ImportError> {
    let metadata = std::fs::metadata(path).map_err(|source| ImportError::Io {
        path: path.display().to_string(),
        source,
    })?;
    if metadata.len() > max_bytes {
        return Err(ImportError::TooLarge { max: max_bytes });
    }
    let file = File::open(path).map_err(|source| ImportError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut limited: Take<File> = file.take(max_bytes.saturating_add(1));
    limited
        .read_to_end(&mut bytes)
        .map_err(|source| ImportError::Io {
            path: path.display().to_string(),
            source,
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(ImportError::TooLarge { max: max_bytes });
    }
    Ok(bytes)
}

pub fn inspect_bytes(bytes: &[u8]) -> Result<ImportReport, ImportError> {
    let container = if bytes.starts_with(b"glTF") {
        "glb"
    } else {
        "gltf"
    };
    let gltf = parse(bytes)?;
    let document = &gltf.document;

    let mut primitives = 0usize;
    let mut vertex_references = 0u64;
    let mut triangles = 0u64;
    let mut bounds: Option<Bounds3> = None;
    let mut warnings = Vec::new();
    let mut unsupported = Vec::new();

    for mesh in document.meshes() {
        for primitive in mesh.primitives() {
            primitives += 1;
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                warnings.push(format!(
                    "mesh '{}' primitive {:?} is not triangles",
                    mesh.name().unwrap_or("<unnamed>"),
                    primitive.mode()
                ));
                continue;
            }
            if let Some(position) = primitive.get(&gltf::Semantic::Positions) {
                vertex_references = vertex_references.saturating_add(position.count() as u64);
                if let (Some(min), Some(max)) = (position.min(), position.max()) {
                    if let (Some(min), Some(max)) = (vec3(min), vec3(max)) {
                        let current = Bounds3 { min, max };
                        bounds = Some(match bounds {
                            Some(mut bounds) => {
                                bounds.union(current);
                                bounds
                            }
                            None => current,
                        });
                    } else {
                        warnings.push(format!(
                            "mesh '{}' has malformed POSITION bounds",
                            mesh.name().unwrap_or("<unnamed>")
                        ));
                    }
                }
                if let Some(indices) = primitive.indices() {
                    triangles = triangles.saturating_add((indices.count() / 3) as u64);
                } else {
                    triangles = triangles.saturating_add((position.count() / 3) as u64);
                }
            }
        }
    }

    let extensions_used: Vec<String> = document
        .extensions_used()
        .map(ToString::to_string)
        .collect();
    let extensions_required: Vec<String> = document
        .extensions_required()
        .map(ToString::to_string)
        .collect();
    for extension in &extensions_required {
        if extension.contains("draco")
            || extension.contains("meshopt")
            || extension.contains("texture_basisu")
        {
            unsupported.push(format!("compressed geometry/texture extension {extension}"));
        }
    }
    for extension in &extensions_used {
        if extension.contains("draco")
            || extension.contains("meshopt")
            || extension.contains("texture_basisu")
        {
            warnings.push(format!(
                "extension {extension} is present; compressed data is not expanded by inspect"
            ));
        }
    }
    for skin in document.skins() {
        warnings.push(format!(
            "skin '{}' is present; use model import to evaluate supported joint palettes",
            skin.name().unwrap_or("<unnamed>")
        ));
    }
    for animation in document.animations() {
        warnings.push(format!(
            "animation '{}' is present; model import can select a clip or the rest pose",
            animation.name().unwrap_or("<unnamed>")
        ));
    }
    for _texture in document.textures() {
        let _source = _texture.source();
    }

    let mut digest = blake3::Hasher::new();
    digest.update(bytes);

    Ok(ImportReport {
        container,
        bytes: bytes.len() as u64,
        blake3: digest.finalize().to_hex().to_string(),
        nodes: document.nodes().count(),
        meshes: document.meshes().count(),
        primitives,
        vertex_references,
        triangles,
        materials: document.materials().count(),
        textures: document.textures().count(),
        images: document.images().count(),
        cameras: document.cameras().count(),
        skins: document.skins().count(),
        animations: document.animations().count(),
        mesh_local_bounds: bounds,
        extensions_used,
        extensions_required,
        warnings,
        unsupported,
    })
}

pub(crate) fn parse(bytes: &[u8]) -> Result<gltf::Gltf, ImportError> {
    fn classify(error: gltf::Error) -> ImportError {
        let message = error.to_string();
        if message.contains("Unsupported extension") {
            ImportError::Unsupported(message)
        } else {
            ImportError::Parse(message)
        }
    }
    let original_error = match gltf::Gltf::from_slice(bytes) {
        Ok(gltf) => return Ok(gltf),
        Err(error) => error,
    };
    // Only gltf-json's missing spot object needs a second parse of the input.
    if !matches!(&original_error, gltf::Error::Validation(errors) if errors.iter().any(|(path, kind)|
        matches!(kind, gltf::json::validation::Error::Missing) && path.as_str().ends_with(".spot")))
    {
        return Err(classify(original_error));
    }
    // gltf-json 1.4 rejects an omitted spot object although the Khronos schema
    // permits it. Identify missing fields from the original JSON, then validate
    // the typed document normally after applying the specification's defaults.
    let unvalidated = gltf::Gltf::from_slice_without_validation(bytes).map_err(classify)?;
    let json_bytes = if bytes.starts_with(b"glTF") {
        match gltf::binary::Glb::from_slice(bytes) {
            Ok(glb) => glb.json,
            Err(_) => return Err(classify(original_error)),
        }
    } else {
        std::borrow::Cow::Borrowed(bytes)
    };
    let raw: serde_json::Value = serde_json::from_slice(&json_bytes)
        .map_err(|error| ImportError::Parse(error.to_string()))?;
    let source_lights = raw
        .get("extensions")
        .and_then(|value| value.get("KHR_lights_punctual"))
        .and_then(|value| value.get("lights"))
        .and_then(serde_json::Value::as_array);
    let mut root = unvalidated.document.into_json();
    let lights = root
        .extensions
        .as_mut()
        .and_then(|extensions| extensions.khr_lights_punctual.as_mut())
        .map(|extension| &mut extension.lights);
    let (Some(source_lights), Some(lights)) = (source_lights, lights) else {
        return Err(classify(original_error));
    };
    let mut filled = false;
    for (raw_light, light) in source_lights.iter().zip(lights) {
        if raw_light.get("type").and_then(serde_json::Value::as_str) == Some("spot")
            && raw_light.get("spot").is_none()
        {
            light.spot = Some(gltf::json::extensions::scene::khr_lights_punctual::Spot {
                inner_cone_angle: 0.0,
                outer_cone_angle: std::f32::consts::FRAC_PI_4,
            });
            filled = true;
        }
    }
    if !filled {
        return Err(classify(original_error));
    }
    let document = gltf::Document::from_json(root).map_err(classify)?;
    Ok(gltf::Gltf {
        document,
        blob: unvalidated.blob,
    })
}

fn vec3(value: gltf::json::Value) -> Option<[f32; 3]> {
    let array = value.as_array()?;
    if array.len() < 3 {
        return None;
    }
    let x = array[0].as_f64()? as f32;
    let y = array[1].as_f64()? as f32;
    let z = array[2].as_f64()? as f32;
    let values = [x, y, z];
    values
        .iter()
        .all(|value| value.is_finite())
        .then_some(values)
}

impl fmt::Display for Bounds3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{:.3}, {:.3}, {:.3}]..[{:.3}, {:.3}, {:.3}]",
            self.min[0], self.min[1], self.min[2], self.max[0], self.max[1], self.max[2]
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINI: &[u8] = br#"{
      "asset": {"version": "2.0"},
      "nodes": [{"mesh": 0, "name": "triangle"}],
      "meshes": [{"name": "triangle", "primitives": [{
        "attributes": {"POSITION": 0},
        "indices": 1,
        "mode": 4
      }]}],
      "accessors": [
        {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
         "min": [-1, 0, 0], "max": [1, 1, 0]},
        {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
      ],
      "bufferViews": [
        {"buffer": 0, "byteLength": 36},
        {"buffer": 0, "byteOffset": 36, "byteLength": 6}
      ],
      "buffers": [{"byteLength": 42}]
    }"#;

    #[test]
    fn reports_counts_bounds_and_digest() {
        let report = inspect_bytes(MINI).unwrap();
        assert_eq!(report.container, "gltf");
        assert_eq!(report.nodes, 1);
        assert_eq!(report.meshes, 1);
        assert_eq!(report.primitives, 1);
        assert_eq!(report.vertex_references, 3);
        assert_eq!(report.triangles, 1);
        assert_eq!(
            report.mesh_local_bounds,
            Some(Bounds3 {
                min: [-1.0, 0.0, 0.0],
                max: [1.0, 1.0, 0.0]
            })
        );
        assert_eq!(report.blake3.len(), 64);
        assert!(report.is_supported());
    }

    #[test]
    fn rejects_non_gltf_bytes() {
        let error = inspect_bytes(b"not a model").unwrap_err();
        assert!(matches!(error, ImportError::Parse(_)));
    }

    #[test]
    fn clip_listing_keeps_source_order_and_does_not_need_external_buffers() {
        let model = include_bytes!("../../../examples/horseback-3d/assets/quaternius-horse.glb");
        let clips = inspect_animation_clips(model).unwrap();
        assert!(clips.len() >= 2);
        assert_eq!(clips[0].name.as_deref(), Some("Attack_Headbutt"));
        assert_eq!(clips[1].name.as_deref(), Some("Attack_Kick"));
        assert!(
            clips
                .iter()
                .enumerate()
                .all(|(i, c)| c.index as usize == i && c.channels > 0 && c.samplers > 0)
        );
        // A document with no clips needs no BIN chunk or file resolver for this operation.
        assert!(inspect_animation_clips(MINI).unwrap().is_empty());
    }

    #[test]
    fn rejects_required_compression_extensions() {
        let source = br#"{
          "asset": {"version": "2.0"},
          "extensionsRequired": ["KHR_draco_mesh_compression"],
          "extensionsUsed": ["KHR_draco_mesh_compression"]
        }"#;
        let error = inspect_bytes(source).unwrap_err();
        assert!(matches!(error, ImportError::Unsupported(_)));
        assert!(error.to_string().contains("Unsupported extension"));
    }
}
