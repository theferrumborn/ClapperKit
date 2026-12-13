//! Versioned, read-only coverage catalogue; an entry is not an executable recipe.

use super::{Capability, runtime_capabilities, supported_capabilities};
use crate::ProjectError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StyleCatalogue {
    #[schemars(range(min = 2, max = 2))]
    pub catalogue_version: u32,
    pub revision: String,
    pub scope_notice: String,
    pub capabilities: Vec<CapabilityRecord>,
    pub references: Vec<ReferenceIdentity>,
    pub styles: Vec<StyleCatalogueEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StyleCatalogueEntry {
    pub id: String,
    pub revision: u32,
    pub name: String,
    pub scope: CatalogueScope,
    pub description: String,
    pub required_capabilities: Vec<Capability>,
    pub missing_capabilities: Vec<Capability>,
    pub input_roles: Vec<InputRole>,
    pub minimum_scene_version: Option<u32>,
    pub aspect_ratios: AspectRatioSupport,
    pub recipe: Option<RecipeSummary>,
    pub status: StyleStatus,
    pub lineage: Vec<ReferenceFamily>,
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogueScope {
    #[serde(rename = "mg_styles_15")]
    MgStyles15,
    MasterFamily,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputRole {
    Text,
    Font,
    ImageAsset,
    SvgAsset,
    NumericSeries,
    Character,
    WordCues,
    AudioTrack,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AspectRatioSupport {
    // Intended formats are authoring goals; only separately tested formats become verified.
    pub intended: Vec<AspectRatio>,
    pub verified: Vec<AspectRatio>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AspectRatio {
    #[serde(rename = "landscape_16_9")]
    Landscape16By9,
    #[serde(rename = "portrait_9_16")]
    Portrait9By16,
    #[serde(rename = "square_1_1")]
    Square1By1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeSummary {
    pub id: String,
    pub revision: u32,
    pub source_hash: String,
    pub compiler_version: String,
    // A callable recipe supplies a typed parameter schema; planned entries have no recipe object.
    pub parameters: Vec<CatalogueParameter>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CatalogueParameter {
    Number {
        id: String,
        description: String,
        minimum: f64,
        maximum: f64,
        default: f64,
    },
    Integer {
        id: String,
        description: String,
        minimum: i64,
        maximum: i64,
        default: i64,
    },
    Boolean {
        id: String,
        description: String,
        default: bool,
    },
    Choice {
        id: String,
        description: String,
        values: Vec<String>,
        default: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StyleStatus {
    pub availability: Availability,
    pub runtime_verified: Verification,
    pub benchmarked: Verification,
    pub human_reviewed: Verification,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Planned,
    Blocked,
    Implemented,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub state: VerificationState,
    pub evidence: Vec<VerificationEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerificationState {
    Pending,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerificationEvidence {
    // Evidence is a repository-relative receipt, not a URL to execute or fetch during rendering.
    pub path: String,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapabilityRecord {
    pub id: Capability,
    // Runtime support and compiler syntax are separate: manual rig/camera scenes already render.
    pub availability: Availability,
    pub compiler_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ReferenceFamily {
    #[serde(rename = "awesome-opus5-5-videos")]
    AwesomeOpusVideos,
    #[serde(rename = "lemo-opuscar")]
    LemoOpuscar,
    #[serde(rename = "pdoom-video")]
    PdoomVideo,
    #[serde(rename = "PDoomVideo")]
    JohnHeibelPdoomVideo,
    #[serde(rename = "mg-styles-15")]
    MgStyles15,
    #[serde(rename = "ClaudeAnimationBase")]
    ClaudeAnimationBase,
    #[serde(rename = "awesome-claude-5-5-videos")]
    AwesomeClaudeVideos,
    #[serde(rename = "opus-video-prompts")]
    OpusVideoPrompts,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenceIdentity {
    pub id: ReferenceFamily,
    pub repository: String,
    pub rights_scope: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogueSource {
    catalogue_version: u32,
    revision: String,
    scope_notice: String,
    styles: Vec<StyleCatalogueEntry>,
}

/// Return coverage goals separately from implemented compiler/runtime primitives.
pub fn catalogue_v2() -> Result<StyleCatalogue, ProjectError> {
    let source: CatalogueSource =
        serde_json::from_str(include_str!("../../../../presets/styles-v2.json"))?;
    let implemented = runtime_capabilities();
    let compiler = supported_capabilities();
    let catalogue = StyleCatalogue {
        catalogue_version: source.catalogue_version,
        revision: source.revision,
        scope_notice: source.scope_notice,
        capabilities: all_capabilities()
            .iter()
            .map(|id| CapabilityRecord {
                id: *id,
                availability: if implemented.contains(id) {
                    Availability::Implemented
                } else {
                    Availability::Planned
                },
                compiler_available: compiler.contains(id),
            })
            .collect(),
        references: reference_identities(),
        styles: source.styles,
    };
    validate_catalogue(&catalogue, &implemented)?;
    Ok(catalogue)
}

pub fn catalogue_schema() -> serde_json::Value {
    // The read-only output contract has its own version, independent of Scene and recipe inputs.
    serde_json::to_value(schemars::schema_for!(StyleCatalogue))
        .expect("static catalogue schema serializes")
}

fn all_capabilities() -> &'static [Capability] {
    use Capability::*;
    &[
        Shapes,
        Vectors,
        Text,
        ClusterMotion,
        Karaoke,
        NestedComposition,
        Camera2d5,
        Rigs,
        Particles,
        Materials,
        LiquidFields,
        TemporalExposure,
        ColorTokens,
        ContentSubstitution,
        DataCharts,
        TransformTracks,
        Images,
        Svg,
        LineBoil,
        BrushPaint,
        AlphaOutline,
        PixelSampling,
        PaletteCycle,
        AudioEnvelopeDriver,
        GlyphDistanceField,
        Native3d,
        ProceduralTexture,
    ]
}

fn reference_identities() -> Vec<ReferenceIdentity> {
    use ReferenceFamily::*;
    [
        (AwesomeOpusVideos, "yihui-dev/awesome-opus5-5-videos"),
        (LemoOpuscar, "lemomo-ai/lemo-opuscar"),
        (PdoomVideo, "mexicat/pdoom-video"),
        (JohnHeibelPdoomVideo, "JohnHeibel/PDoomVideo"),
        (MgStyles15, "Vincentwei1021/mg-styles-15"),
        (ClaudeAnimationBase, "JohnHeibel/ClaudeAnimationBase"),
        (AwesomeClaudeVideos, "athemeroy/awesome-claude-5-5-videos"),
        (OpusVideoPrompts, "joeseesun/opus-video-prompts"),
    ]
    .into_iter()
    .map(|(id, repository)| ReferenceIdentity {
        id,
        repository: format!("https://github.com/{repository}"),
        rights_scope: "Research lineage only; repository identity grants no rights to linked code, prompts, music, fonts, artwork or creator media. See research/references.md.".into(),
    })
    .collect()
}

fn validate_catalogue(
    catalogue: &StyleCatalogue,
    implemented: &[Capability],
) -> Result<(), ProjectError> {
    let invalid = |message: String| ProjectError::Invalid(format!("style catalogue: {message}"));
    if catalogue.catalogue_version != 2 || catalogue.styles.len() > 64 {
        return Err(invalid("unsupported version or entry budget".into()));
    }
    let mut ids = BTreeSet::new();
    for entry in &catalogue.styles {
        if entry.id.is_empty()
            || entry.id.len() > 128
            || !entry
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !ids.insert(entry.id.as_str())
            || entry.revision == 0
            || entry.lineage.is_empty()
        {
            return Err(invalid("invalid or duplicate entry identity".into()));
        }
        let missing = entry
            .required_capabilities
            .iter()
            .filter(|capability| !implemented.contains(capability))
            .copied()
            .collect::<Vec<_>>();
        if missing != entry.missing_capabilities {
            return Err(invalid(format!(
                "{} has stale missing capabilities",
                entry.id
            )));
        }
        if !missing.is_empty() && entry.status.availability != Availability::Blocked {
            return Err(invalid(format!(
                "{} requires an absent primitive",
                entry.id
            )));
        }
        if entry
            .minimum_scene_version
            .is_some_and(|version| !(1..=rve_scene::SCHEMA_VERSION).contains(&version))
        {
            return Err(invalid(format!(
                "{} advertises an unpublished scene version",
                entry.id
            )));
        }
        if entry.status.availability == Availability::Implemented && entry.recipe.is_none() {
            return Err(invalid(format!("{} has no callable recipe", entry.id)));
        }
        if let Some(recipe) = &entry.recipe {
            if recipe.id.is_empty()
                || recipe.revision == 0
                || recipe.compiler_version.is_empty()
                || recipe.source_hash.len() != 64
                || !recipe
                    .source_hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                || recipe.parameters.len() > 64
            {
                return Err(invalid(format!("{} has invalid recipe identity", entry.id)));
            }
            validate_parameters(&recipe.parameters).map_err(|message| {
                invalid(format!("{} has invalid parameters: {message}", entry.id))
            })?;
        }
        for verification in [
            &entry.status.runtime_verified,
            &entry.status.benchmarked,
            &entry.status.human_reviewed,
        ] {
            if verification.state == VerificationState::Passed
                && (entry.recipe.is_none()
                    || entry.status.availability != Availability::Implemented
                    || verification.evidence.is_empty())
            {
                return Err(invalid(format!(
                    "{} claims verification without receipts",
                    entry.id
                )));
            }
            if verification.evidence.iter().any(|evidence| {
                evidence.path.is_empty()
                    || evidence.path.starts_with('/')
                    || evidence.path.split('/').any(|part| part == "..")
                    || evidence.scope.is_empty()
            }) {
                return Err(invalid(format!(
                    "{} has invalid evidence identity",
                    entry.id
                )));
            }
        }
        if entry.status.benchmarked.state == VerificationState::Passed
            && entry.status.runtime_verified.state != VerificationState::Passed
        {
            return Err(invalid(format!(
                "{} benchmarks an unverified recipe",
                entry.id
            )));
        }
        if entry.recipe.is_none() && !entry.aspect_ratios.verified.is_empty() {
            return Err(invalid(format!(
                "{} has no recipe for verified formats",
                entry.id
            )));
        }
    }
    Ok(())
}

fn validate_parameters(parameters: &[CatalogueParameter]) -> Result<(), &'static str> {
    let mut ids = BTreeSet::new();
    for parameter in parameters {
        let id = match parameter {
            CatalogueParameter::Number {
                id,
                minimum,
                maximum,
                default,
                ..
            } => {
                if !minimum.is_finite()
                    || !maximum.is_finite()
                    || !default.is_finite()
                    || minimum > maximum
                    || !(minimum..=maximum).contains(&default)
                {
                    return Err("number bounds/default");
                }
                id
            }
            CatalogueParameter::Integer {
                id,
                minimum,
                maximum,
                default,
                ..
            } => {
                if minimum > maximum || !(minimum..=maximum).contains(&default) {
                    return Err("integer bounds/default");
                }
                id
            }
            CatalogueParameter::Boolean { id, .. } => id,
            CatalogueParameter::Choice {
                id,
                values,
                default,
                ..
            } => {
                if values.is_empty()
                    || values.len() > 256
                    || !values.contains(default)
                    || values.iter().any(|value| value.is_empty())
                    || values.iter().collect::<BTreeSet<_>>().len() != values.len()
                {
                    return Err("choice values/default");
                }
                id
            }
        };
        if id.is_empty() || id.len() > 128 || !ids.insert(id.as_str()) {
            return Err("parameter identity");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_taxonomy_keeps_recipe_and_primitive_status_separate() {
        let catalogue = catalogue_v2().unwrap();
        assert_eq!(catalogue.styles.len(), 24);
        assert_eq!(
            catalogue
                .styles
                .iter()
                .filter(|entry| entry.scope == CatalogueScope::MgStyles15)
                .count(),
            15
        );
        assert_eq!(catalogue.references.len(), 8);
        assert_eq!(catalogue.capabilities.len(), all_capabilities().len());
        assert!(catalogue.capabilities.iter().any(|capability| {
            capability.id == Capability::Text
                && capability.availability == Availability::Implemented
                && capability.compiler_available
        }));
        assert!(catalogue.capabilities.iter().any(|capability| {
            capability.id == Capability::Rigs
                && capability.availability == Availability::Implemented
                && !capability.compiler_available
        }));
        assert!(catalogue.styles.iter().all(|entry| {
            entry.recipe.is_none()
                && entry.status.availability != Availability::Implemented
                && entry.status.runtime_verified.state == VerificationState::Pending
                && entry.status.benchmarked.state == VerificationState::Pending
                && entry.status.human_reviewed.state == VerificationState::Pending
                && entry.aspect_ratios.verified.is_empty()
        }));
        let value = serde_json::to_value(&catalogue).unwrap();
        assert_eq!(
            serde_json::from_value::<StyleCatalogue>(value).unwrap(),
            catalogue
        );
    }

    #[test]
    fn rejects_stale_capabilities_and_unsubstantiated_passes() {
        let mut catalogue = catalogue_v2().unwrap();
        let implemented = runtime_capabilities();
        let blocked = catalogue
            .styles
            .iter_mut()
            .find(|entry| !entry.missing_capabilities.is_empty())
            .unwrap();
        blocked.missing_capabilities.clear();
        assert!(validate_catalogue(&catalogue, &implemented).is_err());
        let mut catalogue = catalogue_v2().unwrap();
        catalogue.styles[0].status.human_reviewed.state = VerificationState::Passed;
        assert!(validate_catalogue(&catalogue, &implemented).is_err());
        let mut catalogue = catalogue_v2().unwrap();
        catalogue.styles[0].status.availability = Availability::Implemented;
        assert!(validate_catalogue(&catalogue, &implemented).is_err());
    }
}
