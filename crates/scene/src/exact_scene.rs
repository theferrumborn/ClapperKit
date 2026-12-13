//! Bounded byte ingestion with a versioned, isolated decimal decoding policy.

use super::{ResourceLimits, Scene};
use serde::Deserialize;
use std::{error::Error, fmt};

/// A scene byte stream could not be admitted or decoded.
#[derive(Debug)]
pub enum SceneParseError {
    TooLarge,
    Legacy(serde_json::Error),
    Exact(serde_json_exact::Error),
    Invalid(String),
}

impl fmt::Display for SceneParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => formatter.write_str("scene exceeds its byte budget"),
            Self::Legacy(error) => write!(formatter, "{error}"),
            Self::Exact(error) => write!(formatter, "{error}"),
            Self::Invalid(error) => formatter.write_str(error),
        }
    }
}

impl Error for SceneParseError {}

#[derive(Deserialize)]
struct VersionProbe {
    schema_version: u32,
}

// Preserve field presence while discarding all numbers. This wire-only probe
// prevents a frozen version from accepting the new key even when it is empty.
#[derive(Deserialize)]
struct LegacyTextureProbe {
    #[serde(default, deserialize_with = "present")]
    metallic_roughness: bool,
    #[serde(default, deserialize_with = "present")]
    emissive: bool,
    #[serde(default, deserialize_with = "present")]
    normal_maps: bool,
    #[serde(default)]
    mesh_uvs: Vec<LegacyMeshUvProbe>,
}

#[derive(Deserialize)]
struct LegacyMeshUvProbe {
    #[serde(default, deserialize_with = "present")]
    tangents: bool,
}

fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer)?;
    Ok(true)
}

#[derive(Deserialize)]
struct LegacyLightProbe {
    #[serde(default, deserialize_with = "present")]
    position_tracks: bool,
}

#[derive(Deserialize)]
struct LegacyNativeSceneProbe {
    #[serde(default)]
    lights: Vec<LegacyLightProbe>,
}

#[derive(Deserialize)]
struct LegacyContentProbe {
    textures: Option<LegacyTextureProbe>,
    scene: Option<LegacyNativeSceneProbe>,
}

#[derive(Deserialize)]
struct LegacyMaskProbe {
    content: LegacyContentProbe,
}

#[derive(Deserialize)]
struct LegacyLayerProbe {
    content: LegacyContentProbe,
    mask: Option<LegacyMaskProbe>,
}

#[derive(Deserialize)]
struct LegacyCompositionProbe {
    #[serde(default)]
    layers: Vec<LegacyLayerProbe>,
}

#[derive(Deserialize)]
struct LegacySceneProbe {
    #[serde(default)]
    layers: Vec<LegacyLayerProbe>,
    #[serde(default)]
    compositions: Vec<LegacyCompositionProbe>,
}

impl LegacyLayerProbe {
    fn has_scene35_fields(&self) -> bool {
        let has_field = |content: &LegacyContentProbe| {
            content.textures.as_ref().is_some_and(|textures| {
                textures.metallic_roughness
                    || textures.emissive
                    || textures.normal_maps
                    || textures.mesh_uvs.iter().any(|uv| uv.tangents)
            }) || content
                .scene
                .as_ref()
                .is_some_and(|scene| scene.lights.iter().any(|light| light.position_tracks))
        };
        has_field(&self.content)
            || self
                .mask
                .as_ref()
                .is_some_and(|mask| has_field(&mask.content))
    }
}

/// Decode scene bytes, using the existing default scene byte budget.
///
/// Scene1–19 preserve the historical JSON number parser. Scene20–34 require
/// this byte entry point because decoding through an intermediate JSON value
/// would lose the original decimal tokens before its exact policy is applied.
pub fn parse_scene_bytes(bytes: &[u8]) -> Result<Scene, SceneParseError> {
    parse_scene_bytes_with_limit(bytes, ResourceLimits::default().max_scene_bytes)
}

/// Decode bounded typed JSON with the Scene20+ exact numeric policy.
pub fn parse_exact_typed_json<T: serde::Serialize + serde::de::DeserializeOwned>(
    bytes: &[u8],
    limit: u64,
) -> Result<T, SceneParseError> {
    if u64::try_from(bytes.len()).map_or(true, |length| length > limit) {
        return Err(SceneParseError::TooLarge);
    }
    super::exact_numbers::decode_typed(bytes, limit)
}

/// Decode scene bytes under the caller's already-established byte budget.
pub fn parse_scene_bytes_with_limit(bytes: &[u8], limit: u64) -> Result<Scene, SceneParseError> {
    if u64::try_from(bytes.len()).map_or(true, |size| size > limit) {
        return Err(SceneParseError::TooLarge);
    }
    // Serde rejects duplicate schema_version fields; unknown values are skipped
    // without materializing an intermediate tree or interpreting their numbers.
    let version: VersionProbe = serde_json::from_slice(bytes).map_err(SceneParseError::Legacy)?;
    if matches!(version.schema_version, 21..=34) {
        let scene: LegacySceneProbe =
            serde_json::from_slice(bytes).map_err(SceneParseError::Legacy)?;
        if scene
            .layers
            .iter()
            .any(LegacyLayerProbe::has_scene35_fields)
            || scene.compositions.iter().any(|composition| {
                composition
                    .layers
                    .iter()
                    .any(LegacyLayerProbe::has_scene35_fields)
            })
        {
            return Err(SceneParseError::Invalid(
                "material textures, tangents and light position tracks require schema v35".into(),
            ));
        }
    }
    // Scene20 and later preserve exact typed numeric tokens rather than using a legacy Value.
    if matches!(version.schema_version, 20..=35) {
        // Deserialize the typed wire graph directly so no legacy Value can round
        // decimal tokens before the isolated parser sees them.
        super::exact_numbers::decode_exact(bytes, limit)
    } else {
        serde_json::from_slice(bytes).map_err(SceneParseError::Legacy)
    }
}
