//! Managed authoring preparation; persistence and locking remain the caller's responsibility.
use super::{
    LiquidTimingInput, MAX_SOURCE_BYTES, RecipeBuild, RecipeError, RecipeReceipt,
    RecipeSourceEnvelope, TimingSource, compile, compile_with_boil_and_timing,
    compile_with_combined_timing, compile_with_liquid_timing, compile_with_liquid_timing_v2,
    compile_with_timing,
};
use rve_scene::{AuthoringBinding, AuthoringReceipt, ResourceLimits, Scene};
use serde::Serialize;
use std::io::{self, Write};
use thiserror::Error;

/// A rejected preparation never modifies the scene or any stored source.
#[derive(Debug, Error)]
pub enum ManagedRecipeError {
    #[error("recipe compilation: {0}")]
    Compile(#[from] RecipeError),
    #[error("serialized managed input exceeds its byte limit or is invalid")]
    InvalidEncoding,
    #[error("stored recipe source hash does not match its envelope")]
    SourceMismatch,
    #[error("scene has no managed authoring receipt")]
    NotManaged,
    #[error("current scene or its authoring receipt differs from the verified source")]
    SceneModified,
    #[error("recomposition must retain the recipe and instance identity")]
    IdentityChanged,
    #[error("managed scene failed validation")]
    InvalidScene,
}

struct BoundedBytes {
    bytes: Vec<u8>,
    maximum: usize,
}

impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("managed serialization limit exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn bytes<T: Serialize>(value: &T, maximum: usize) -> Result<Vec<u8>, ManagedRecipeError> {
    let mut output = BoundedBytes {
        bytes: Vec::new(),
        maximum,
    };
    serde_json::to_writer(&mut output, value).map_err(|_| ManagedRecipeError::InvalidEncoding)?;
    Ok(output.bytes)
}

fn scene_bytes(scene: &Scene) -> Result<Vec<u8>, ManagedRecipeError> {
    let max = usize::try_from(ResourceLimits::default().max_scene_bytes)
        .map_err(|_| ManagedRecipeError::InvalidEncoding)?;
    bytes(scene, max)
}

fn validate_source(envelope: &RecipeSourceEnvelope, hash: &str) -> Result<(), ManagedRecipeError> {
    let encoded = bytes(envelope, MAX_SOURCE_BYTES)?;
    // The store keys exact canonical envelope bytes, independently of compiler receipt hashes.
    if blake3::hash(&encoded).to_hex().as_str() != hash {
        return Err(ManagedRecipeError::SourceMismatch);
    }
    let decoded: RecipeSourceEnvelope =
        serde_json::from_slice(&encoded).map_err(|_| ManagedRecipeError::InvalidEncoding)?;
    if decoded != *envelope {
        return Err(ManagedRecipeError::InvalidEncoding);
    }
    Ok(())
}

fn compile_input(input: &RecipeBuild) -> Result<(Scene, RecipeReceipt), ManagedRecipeError> {
    let liquid = match (&input.liquid_timing, &input.liquid_timing_v2) {
        (Some(_), Some(_)) => return Err(ManagedRecipeError::InvalidEncoding),
        (Some(value), None) => Some(LiquidTimingInput::V1(value.clone())),
        (None, Some(value)) => Some(LiquidTimingInput::V2(value.clone())),
        (None, None) => None,
    };
    let timing = match (&input.timing, &liquid) {
        (None, None) => TimingSource::None,
        (Some(vector), None) => TimingSource::Vector(vector),
        (None, Some(LiquidTimingInput::V1(value))) => TimingSource::Liquid(value),
        (None, Some(LiquidTimingInput::V2(value))) => TimingSource::LiquidV2(value),
        (Some(vector), Some(liquid)) => TimingSource::Combined(vector, liquid),
    };
    if let Some(boil) = &input.boil {
        let result = compile_with_boil_and_timing(&input.definition, &input.request, boil, timing)?;
        return Ok((result.scene, result.compiler1_receipt));
    }
    let result = match timing {
        TimingSource::None => compile(&input.definition, &input.request)?,
        TimingSource::Vector(overlay) => {
            compile_with_timing(&input.definition, &input.request, overlay)?.result
        }
        TimingSource::Liquid(overlay) => {
            compile_with_liquid_timing(&input.definition, &input.request, overlay)?.result
        }
        TimingSource::LiquidV2(overlay) => {
            compile_with_liquid_timing_v2(&input.definition, &input.request, overlay)?.result
        }
        TimingSource::Combined(vector, liquid) => {
            compile_with_combined_timing(&input.definition, &input.request, vector, liquid)?.result
        }
    };
    Ok((result.scene, result.receipt))
}

/// Compile a verified envelope to Scene17 with an independent whole-scene ownership digest.
pub fn compile_managed_scene(
    envelope: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    validate_source(envelope, storage_hash)?;
    let (mut scene, receipt) = compile_input(&envelope.recipe)?;
    // The ownership digest covers the complete Scene17 without recursively including itself.
    scene.schema_version = 17;
    scene.authoring = None;
    let canonical = scene_bytes(&scene)?;
    let mut scene: Scene =
        serde_json::from_slice(&canonical).map_err(|_| ManagedRecipeError::InvalidEncoding)?;
    let canonical = scene_bytes(&scene)?;
    let managed_scene_digest = blake3::hash(&canonical).to_hex().to_string();
    scene.authoring = Some(AuthoringReceipt {
        recipe_id: receipt.recipe.id,
        recipe_revision: receipt.recipe.revision,
        instance_id: receipt.instance_id,
        compiler_version: receipt.compiler_version,
        storage_hash: storage_hash.to_owned(),
        compiler_source_hash: receipt.source_hash,
        compiler_generated_digest: receipt.generated_members_digest,
        managed_scene_digest,
        bindings: receipt
            .bindings
            .into_iter()
            .map(|binding| AuthoringBinding {
                role: binding.role,
                member_id: binding.member_id,
            })
            .collect(),
    });
    scene
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    // Enforce the actual persisted size, including ownership metadata.
    let _ = scene_bytes(&scene)?;
    Ok(scene)
}

/// Recompile the source and compare the complete scene and receipt using exact JSON bytes.
pub fn verify_managed_scene(
    current: &Scene,
    envelope: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<(), ManagedRecipeError> {
    if current.authoring.is_none() {
        return Err(ManagedRecipeError::NotManaged);
    }
    let mut expected = compile_managed_scene(envelope, storage_hash)?;
    // Exact-decimal scenes can own only the unchanged Compiler1 scene, with the legacy
    // Scene17 digest retaining its original documented meaning.
    if (20..=rve_scene::SCHEMA_VERSION).contains(&current.schema_version) {
        expected.schema_version = current.schema_version;
    }
    // Byte comparison also distinguishes signed zero, which floating-point PartialEq does not.
    if scene_bytes(current)? != scene_bytes(&expected)? {
        return Err(ManagedRecipeError::SceneModified);
    }
    Ok(())
}

/// Prepare a full replacement only after verifying current ownership and stable identity.
pub fn prepare_managed_recompose(
    current: &Scene,
    old: &RecipeSourceEnvelope,
    old_storage_hash: &str,
    new: &RecipeSourceEnvelope,
    new_storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    verify_managed_scene(current, old, old_storage_hash)?;
    if old.recipe.request.recipe.id != new.recipe.request.recipe.id
        || old.recipe.request.instance_id != new.recipe.request.instance_id
    {
        return Err(ManagedRecipeError::IdentityChanged);
    }
    let mut replacement = compile_managed_scene(new, new_storage_hash)?;
    if (20..=rve_scene::SCHEMA_VERSION).contains(&current.schema_version) {
        // Recomposition retains the explicit exact-decimal scene contract.
        replacement.schema_version = current.schema_version;
        verify_stable_scene20(&replacement)?;
    }
    Ok(replacement)
}

fn verify_stable_scene20(scene: &Scene) -> Result<(), ManagedRecipeError> {
    let serialized = scene_bytes(scene)?;
    let reread = rve_scene::parse_scene_bytes(&serialized)
        .map_err(|_| ManagedRecipeError::InvalidEncoding)?;
    if serialized != scene_bytes(&reread)? {
        return Err(ManagedRecipeError::InvalidEncoding);
    }
    reread
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)
}

/// Upgrade a verified whole-scene Compiler1 document without changing its receipt.
///
/// The receipt continues to attest the canonical Scene17 compiler output. The
/// new scene differs from that output only in its version and therefore enables
/// Scene20 byte parsing without claiming a different compiler or source.
pub fn migrate_managed_scene_to_scene20(
    current: &Scene,
    source: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    if !matches!(current.schema_version, 17..=19) || current.authoring.is_none() {
        return Err(ManagedRecipeError::NotManaged);
    }
    let mut expected = compile_managed_scene(source, storage_hash)?;
    // Previously created v18/v19 documents are accepted only if their entire
    // graph and receipt still equal the original source apart from the version.
    expected.schema_version = current.schema_version;
    if scene_bytes(current)? != scene_bytes(&expected)? {
        return Err(ManagedRecipeError::SceneModified);
    }
    let mut migrated = current.clone();
    migrated.schema_version = 20;
    migrated
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    verify_stable_scene20(&migrated)?;
    verify_managed_scene(&migrated, source, storage_hash)?;
    Ok(migrated)
}

/// Upgrade a source-verified whole-scene owner while retaining its original receipt.
pub fn migrate_managed_scene_to_scene21(
    current: &Scene,
    source: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    if !matches!(current.schema_version, 17..=20) || current.authoring.is_none() {
        return Err(ManagedRecipeError::NotManaged);
    }
    let mut expected = compile_managed_scene(source, storage_hash)?;
    expected.schema_version = current.schema_version;
    if scene_bytes(current)? != scene_bytes(&expected)? {
        return Err(ManagedRecipeError::SceneModified);
    }
    let mut migrated = current.clone();
    migrated.schema_version = 21;
    migrated
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    verify_stable_scene20(&migrated)?;
    verify_managed_scene(&migrated, source, storage_hash)?;
    Ok(migrated)
}

/// Upgrade a source-verified whole-scene owner to Scene22 without changing its receipt.
pub fn migrate_managed_scene_to_scene22(
    current: &Scene,
    source: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    if !matches!(current.schema_version, 17..=21) || current.authoring.is_none() {
        return Err(ManagedRecipeError::NotManaged);
    }
    let mut expected = compile_managed_scene(source, storage_hash)?;
    // Historical receipts attest the original Compiler1 output; only the scene version may differ.
    expected.schema_version = current.schema_version;
    if scene_bytes(current)? != scene_bytes(&expected)? {
        return Err(ManagedRecipeError::SceneModified);
    }
    let mut migrated = current.clone();
    migrated.schema_version = 22;
    migrated
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    verify_stable_scene20(&migrated)?;
    // Verify the output too so the new version cannot weaken whole-scene ownership.
    verify_managed_scene(&migrated, source, storage_hash)?;
    Ok(migrated)
}

/// Upgrade an unchanged, source-verified Compiler1 whole scene to Scene23.
pub fn migrate_managed_scene_to_scene23(
    current: &Scene,
    source: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    if !matches!(current.schema_version, 17..=22) || current.authoring.is_none() {
        return Err(ManagedRecipeError::NotManaged);
    }
    let mut expected = compile_managed_scene(source, storage_hash)?;
    // The original Compiler1 receipt still attests its unchanged Scene17 output.
    expected.schema_version = current.schema_version;
    if scene_bytes(current)? != scene_bytes(&expected)? {
        return Err(ManagedRecipeError::SceneModified);
    }
    let mut migrated = current.clone();
    migrated.schema_version = 23;
    migrated
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    verify_stable_scene20(&migrated)?;
    verify_managed_scene(&migrated, source, storage_hash)?;
    Ok(migrated)
}

/// Upgrade an unchanged, source-verified Compiler1 whole scene to Scene28.
///
/// The ownership receipt continues to attest the original canonical Scene17
/// output. Changes to any owned scene content require a source-aware recompose
/// or an explicit detach; changing the scene version does not authorize them.
pub fn migrate_managed_scene_to_scene28(
    current: &Scene,
    source: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    if !matches!(current.schema_version, 17..=27) || current.authoring.is_none() {
        return Err(ManagedRecipeError::NotManaged);
    }
    let mut expected = compile_managed_scene(source, storage_hash)?;
    // The only accepted difference from the Compiler1 output is its scene version.
    expected.schema_version = current.schema_version;
    if scene_bytes(current)? != scene_bytes(&expected)? {
        return Err(ManagedRecipeError::SceneModified);
    }
    let mut migrated = current.clone();
    migrated.schema_version = 28;
    migrated
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    // Modern scenes must also survive the exact-number decoder without byte drift.
    verify_stable_scene20(&migrated)?;
    verify_managed_scene(&migrated, source, storage_hash)?;
    Ok(migrated)
}

/// Upgrade a verified whole-scene recipe while retaining its Compiler1 receipt.
pub fn migrate_managed_scene_to_current(
    current: &Scene,
    source: &RecipeSourceEnvelope,
    storage_hash: &str,
) -> Result<Scene, ManagedRecipeError> {
    // Verify the complete owned scene and source before changing version metadata.
    if current.schema_version < 20 {
        let current = migrate_managed_scene_to_scene20(current, source, storage_hash)?;
        return migrate_managed_scene_to_current(&current, source, storage_hash);
    }
    verify_managed_scene(current, source, storage_hash)?;
    let mut migrated = current.clone();
    migrated.schema_version = rve_scene::SCHEMA_VERSION;
    migrated
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    verify_stable_scene20(&migrated)?;
    verify_managed_scene(&migrated, source, storage_hash)?;
    Ok(migrated)
}

/// Drop ownership without changing the version, visual contents, IDs or timing.
pub fn detach_managed_scene(scene: &Scene) -> Result<Scene, ManagedRecipeError> {
    if scene.authoring.is_none() {
        return Err(ManagedRecipeError::NotManaged);
    }
    let mut detached = scene.clone();
    detached.authoring = None;
    detached
        .validate()
        .map_err(|_| ManagedRecipeError::InvalidScene)?;
    Ok(detached)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{BoilOverlay, RecipeDefinition, RecipeRequest, RecipeTimingOverlay};

    fn held(with_boil: bool, with_timing: bool) -> RecipeSourceEnvelope {
        let definition: RecipeDefinition =
            serde_json::from_str(include_str!("../../../../presets/recipes/held-ink-v1.json"))
                .unwrap();
        let mut request: RecipeRequest = serde_json::from_str(include_str!(
            "../../../../examples/held-ink-recipes/harbor.request.json"
        ))
        .unwrap();
        request.theme.get_mut("background").unwrap()[0] = 0.0;
        request.timeline.events.insert("start".into(), 10);
        request.timeline.events.insert("end".into(), 80);
        let timing: RecipeTimingOverlay = serde_json::from_str(
            r#"{"timing_version":1,"bindings":[{"role_path":["buoy","held-wake"],"start":{"type":"event","name":"start"},"end":{"type":"event","name":"end"}}]}"#,
        )
        .unwrap();
        let boil: BoilOverlay = serde_json::from_str(include_str!(
            "../../../../examples/held-ink-recipes/harbor.boil.json"
        ))
        .unwrap();
        RecipeSourceEnvelope::compiler1(RecipeBuild {
            definition,
            request,
            timing: with_timing.then_some(timing),
            liquid_timing: None,
            liquid_timing_v2: None,
            boil: with_boil.then_some(boil),
        })
    }

    fn hash(source: &RecipeSourceEnvelope) -> String {
        blake3::hash(&bytes(source, MAX_SOURCE_BYTES).unwrap())
            .to_hex()
            .to_string()
    }

    #[test]
    fn current_migration_keeps_receipt_and_rejects_modified_source() {
        let source = held(true, true);
        let storage = hash(&source);
        let original = compile_managed_scene(&source, &storage).unwrap();
        for version in [17, 20, 28, rve_scene::SCHEMA_VERSION] {
            let mut old = original.clone();
            old.schema_version = version;
            let migrated = migrate_managed_scene_to_current(&old, &source, &storage).unwrap();
            assert_eq!(migrated.schema_version, rve_scene::SCHEMA_VERSION);
            assert_eq!(migrated.authoring, old.authoring);
            verify_managed_scene(&migrated, &source, &storage).unwrap();
            let replacement =
                prepare_managed_recompose(&migrated, &source, &storage, &source, &storage).unwrap();
            assert_eq!(replacement.schema_version, rve_scene::SCHEMA_VERSION);
            assert!(migrate_managed_scene_to_current(&old, &source, &"0".repeat(64)).is_err());
            let mut modified = old.clone();
            modified.name.push('!');
            assert!(migrate_managed_scene_to_current(&modified, &source, &storage).is_err());
        }
    }

    #[test]
    fn scene21_managed_migration_verifies_source_and_retains_receipt() {
        let source = held(true, true);
        let storage = hash(&source);
        let original = compile_managed_scene(&source, &storage).unwrap();
        for version in 17..=20 {
            let mut old = original.clone();
            old.schema_version = version;
            let migrated = migrate_managed_scene_to_scene21(&old, &source, &storage).unwrap();
            assert_eq!(migrated.schema_version, 21);
            assert_eq!(migrated.authoring, old.authoring);
            verify_managed_scene(&migrated, &source, &storage).unwrap();
            assert!(migrate_managed_scene_to_scene21(&old, &source, &"0".repeat(64)).is_err());
        }
    }

    #[test]
    fn whole_scene_migration_preserves_cpu_and_metal_pixels() {
        use rve_render::{Backend, RenderError, Renderer};
        let source = held(true, true);
        let storage = hash(&source);
        let original = compile_managed_scene(&source, &storage).unwrap();
        let migrated = migrate_managed_scene_to_scene20(&original, &source, &storage).unwrap();
        let reopened = rve_scene::parse_scene_bytes(&scene_bytes(&migrated).unwrap()).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for backend in [Backend::Cpu, Backend::Gpu] {
            let mut before = match Renderer::new_with_backend(&original, &root, backend) {
                Ok(renderer) => renderer,
                Err(RenderError::GpuFeatureDisabled)
                    if std::env::var_os("RVE_REQUIRE_SUBTREE_GPU").is_none() =>
                {
                    continue;
                }
                Err(error) => panic!("GPU verification failed: {error}"),
            };
            let mut after = Renderer::new_with_backend(&reopened, &root, backend).unwrap();
            for frame in [0, 145] {
                // Migration changes metadata only; the selected raw frame bytes must match.
                assert_eq!(
                    before.render(&original, frame).unwrap().rgba,
                    after.render(&reopened, frame).unwrap().rgba
                );
            }
        }
    }

    #[test]
    fn whole_scene_migration_keeps_compiler1_receipt_and_version_on_recompose() {
        let source = held(true, true);
        let storage = hash(&source);
        let original = compile_managed_scene(&source, &storage).unwrap();
        let receipt = original.authoring.clone();
        for version in 17..=19 {
            let mut old = original.clone();
            // Scene18/19 may be legacy files produced before migration was guarded.
            old.schema_version = version;
            let migrated = migrate_managed_scene_to_scene20(&old, &source, &storage).unwrap();
            assert_eq!(migrated.schema_version, 20);
            assert_eq!(migrated.authoring, receipt);
            let mut back = migrated.clone();
            back.schema_version = version;
            assert_eq!(scene_bytes(&back).unwrap(), scene_bytes(&old).unwrap());
            let reread = rve_scene::parse_scene_bytes(&scene_bytes(&migrated).unwrap()).unwrap();
            verify_managed_scene(&reread, &source, &storage).unwrap();
            let mut updated_source = source.clone();
            updated_source.recipe.request.name = "New title".into();
            let updated_hash = hash(&updated_source);
            let replacement = prepare_managed_recompose(
                &reread,
                &source,
                &storage,
                &updated_source,
                &updated_hash,
            )
            .unwrap();
            assert_eq!(replacement.schema_version, 20);
            verify_managed_scene(&replacement, &updated_source, &updated_hash).unwrap();
        }
        let mut changed = original.clone();
        changed.name.push('!');
        assert!(matches!(
            migrate_managed_scene_to_scene20(&changed, &source, &storage),
            Err(ManagedRecipeError::SceneModified)
        ));
        assert!(matches!(
            migrate_managed_scene_to_scene20(&original, &source, &"0".repeat(64)),
            Err(ManagedRecipeError::SourceMismatch)
        ));
    }

    #[test]
    fn managed_plain_and_timed_boil_verify_exact_scene_receipts_and_detach() {
        for (boil, timed) in [(false, false), (false, true), (true, false), (true, true)] {
            let source = held(boil, timed);
            let storage = hash(&source);
            let scene = compile_managed_scene(&source, &storage).unwrap();
            assert_eq!(scene.schema_version, 17);
            let receipt = scene.authoring.as_ref().unwrap();
            assert_eq!(receipt.storage_hash, storage);
            assert_ne!(receipt.storage_hash, receipt.compiler_source_hash);
            let mut without = scene.clone();
            without.authoring = None;
            assert_eq!(
                receipt.managed_scene_digest,
                blake3::hash(&scene_bytes(&without).unwrap())
                    .to_hex()
                    .to_string()
            );
            let persisted: Scene = serde_json::from_slice(&scene_bytes(&scene).unwrap()).unwrap();
            verify_managed_scene(&persisted, &source, &storage).unwrap();
            let detached = detach_managed_scene(&persisted).unwrap();
            assert_eq!(
                scene_bytes(&detached).unwrap(),
                scene_bytes(&without).unwrap()
            );
            assert_eq!(detached.schema_version, 17);
            assert!(matches!(
                verify_managed_scene(&detached, &source, &storage),
                Err(ManagedRecipeError::NotManaged)
            ));
        }
    }

    #[test]
    fn recompose_rejects_forged_sources_receipts_and_manual_edits() {
        let old = held(true, true);
        let old_hash = hash(&old);
        let scene = compile_managed_scene(&old, &old_hash).unwrap();
        let mut new = old.clone();
        new.recipe.request.name = "New title".into();
        let new_hash = hash(&new);
        let replaced = prepare_managed_recompose(&scene, &old, &old_hash, &new, &new_hash).unwrap();
        assert_eq!(replaced.name, "New title");
        verify_managed_scene(&replaced, &new, &new_hash).unwrap();
        assert!(matches!(
            verify_managed_scene(&scene, &old, &new_hash),
            Err(ManagedRecipeError::SourceMismatch)
        ));
        let mut edited = scene.clone();
        edited.name.push('!');
        assert!(matches!(
            prepare_managed_recompose(&edited, &old, &old_hash, &new, &new_hash),
            Err(ManagedRecipeError::SceneModified)
        ));
        let mut negative_zero = scene.clone();
        assert_eq!(negative_zero.background[0].to_bits(), 0.0_f32.to_bits());
        negative_zero.background[0] = -0.0;
        assert_eq!(negative_zero, scene);
        assert!(matches!(
            verify_managed_scene(&negative_zero, &old, &old_hash),
            Err(ManagedRecipeError::SceneModified)
        ));
        let mut forged = scene.clone();
        forged.authoring.as_mut().unwrap().compiler_source_hash = "0".repeat(64);
        assert!(matches!(
            verify_managed_scene(&forged, &old, &old_hash),
            Err(ManagedRecipeError::SceneModified)
        ));
        new.recipe.request.instance_id.push_str("-other");
        let other_hash = hash(&new);
        assert!(matches!(
            prepare_managed_recompose(&scene, &old, &old_hash, &new, &other_hash),
            Err(ManagedRecipeError::IdentityChanged)
        ));
    }

    #[test]
    fn independent_liquid_timing_versions_compile_and_verify() {
        let definition = super::super::parse_definition(include_bytes!(
            "../../../../presets/recipes/liquid-study-v1.json"
        ))
        .unwrap();
        let mut request = super::super::parse_request(include_bytes!(
            "../../../../examples/liquid-recipes/tidal.request.json"
        ))
        .unwrap();
        request.timeline.events.extend([
            ("first".into(), 40),
            ("second".into(), 80),
            ("third".into(), 140),
        ]);
        let v1 = super::super::parse_liquid_timing_overlay(br#"{"timing_version":1,"bindings":[{"role_path":["flow"],"frames":[{"type":"frame","frame":0},{"type":"event","name":"first"},{"type":"event","name":"second"},{"type":"event","name":"third"}]}]}"#).unwrap();
        let v2 = super::super::parse_liquid_timing_overlay_v2(br#"{"timing_version":2,"bindings":[{"role_path":["flow"],"blob_index":0,"property":"x","frames":[{"type":"frame","frame":0},{"type":"event","name":"first"},{"type":"event","name":"second"},{"type":"event","name":"third"}]}]}"#).unwrap();
        let make = |liquid_timing, liquid_timing_v2| {
            RecipeSourceEnvelope::compiler1(RecipeBuild {
                definition: definition.clone(),
                request: request.clone(),
                timing: None,
                liquid_timing,
                liquid_timing_v2,
                boil: None,
            })
        };
        let first = make(Some(v1.clone()), None);
        let second = make(None, Some(v2.clone()));
        for source in [&first, &second] {
            let storage = hash(source);
            let scene = compile_managed_scene(source, &storage).unwrap();
            verify_managed_scene(&scene, source, &storage).unwrap();
        }
        let duplicate = make(Some(v1), Some(v2));
        assert!(matches!(
            compile_managed_scene(&duplicate, &hash(&duplicate)),
            Err(ManagedRecipeError::InvalidEncoding)
        ));
    }

    #[test]
    fn combined_vector_and_liquid_timing_compile_together() {
        use crate::style::{RecipeContent, RecipeNode};
        use serde_json::json;
        let mut definition = super::super::parse_definition(include_bytes!(
            "../../../../presets/recipes/liquid-study-v1.json"
        ))
        .unwrap();
        let mut trace = definition
            .nodes
            .iter()
            .find_map(|node| match node {
                RecipeNode::Layer { layer } if layer.role == "flow" => Some(layer.clone()),
                _ => None,
            })
            .unwrap();
        trace.role = "trace".into();
        trace.content = RecipeContent::Vector {
            shape: serde_json::from_value(json!({
                "source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[10,0]}]}},
                "fill":false,"stroke":{"width":1},"reveal":{"keyframes":[
                    {"frame":0,"range":{"start":0,"end":0}},
                    {"frame":250,"range":{"start":0,"end":1}}]}
            }))
            .unwrap(),
        };
        definition.nodes.push(RecipeNode::Layer { layer: trace });
        let mut request = super::super::parse_request(include_bytes!(
            "../../../../examples/liquid-recipes/tidal-blob-timed.request.json"
        ))
        .unwrap();
        request
            .timeline
            .events
            .extend([("draw_start".into(), 10), ("draw_end".into(), 100)]);
        let timing = super::super::parse_timing_overlay(br#"{"timing_version":1,"bindings":[{"role_path":["trace"],"start":{"type":"event","name":"draw_start"},"end":{"type":"event","name":"draw_end"}}]}"#).unwrap();
        let liquid = super::super::parse_liquid_timing_overlay(include_bytes!(
            "../../../../presets/recipes/liquid-study-timing-v1.json"
        ))
        .unwrap();
        let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
            definition,
            request,
            timing: Some(timing),
            liquid_timing: Some(liquid),
            liquid_timing_v2: None,
            boil: None,
        });
        let storage = hash(&source);
        let scene = compile_managed_scene(&source, &storage).unwrap();
        verify_managed_scene(&scene, &source, &storage).unwrap();
    }
}
