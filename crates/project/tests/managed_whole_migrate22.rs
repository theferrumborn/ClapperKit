//! Source-aware Scene22 migration retains the original whole-scene Compiler1 receipt.
use rve_project::style::{
    RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, compile_managed_scene,
    migrate_managed_scene_to_scene22, prepare_managed_recompose, verify_managed_scene,
};

fn source() -> RecipeSourceEnvelope {
    let definition: RecipeDefinition =
        serde_json::from_slice(include_bytes!("../../../presets/recipes/held-ink-v1.json"))
            .unwrap();
    let request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/held-ink-recipes/harbor.request.json"
    ))
    .unwrap();
    RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition,
        request,
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    })
}

fn hash(source: &RecipeSourceEnvelope) -> String {
    blake3::hash(&serde_json::to_vec(source).unwrap())
        .to_hex()
        .to_string()
}

#[test]
fn whole_scene22_migration_retains_identity_receipt_and_exact_roundtrip() {
    let source = source();
    let digest = hash(&source);
    let compiled = compile_managed_scene(&source, &digest).unwrap();
    for version in 17..=21 {
        let mut original = compiled.clone();
        original.schema_version = version;
        let before = serde_json::to_vec(&original).unwrap();
        let migrated = migrate_managed_scene_to_scene22(&original, &source, &digest).unwrap();
        assert_eq!(migrated.schema_version, 22);
        assert_eq!(migrated.authoring, original.authoring);
        // A source-aware transition changes only the explicit scene version.
        let mut expected = original.clone();
        expected.schema_version = 22;
        assert_eq!(
            serde_json::to_vec(&migrated).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        verify_managed_scene(&migrated, &source, &digest).unwrap();
        let encoded = serde_json::to_vec(&migrated).unwrap();
        let reopened = rve_scene::parse_scene_bytes(&encoded).unwrap();
        assert_eq!(encoded, serde_json::to_vec(&reopened).unwrap());
        verify_managed_scene(&reopened, &source, &digest).unwrap();
        assert_eq!(serde_json::to_vec(&original).unwrap(), before);
    }
}

#[test]
fn scene22_recomposition_verifies_identity_and_rejects_tampering() {
    let source = source();
    let digest = hash(&source);
    let original = compile_managed_scene(&source, &digest).unwrap();
    let migrated = migrate_managed_scene_to_scene22(&original, &source, &digest).unwrap();
    assert!(migrate_managed_scene_to_scene22(&original, &source, &"0".repeat(64)).is_err());
    let mut altered = original.clone();
    altered.layers[0].transform.x += 1.0;
    assert!(migrate_managed_scene_to_scene22(&altered, &source, &digest).is_err());
    let mut forged = migrated.clone();
    forged.authoring.as_mut().unwrap().storage_hash = "0".repeat(64);
    assert!(verify_managed_scene(&forged, &source, &digest).is_err());

    let mut replacement = source.clone();
    replacement
        .recipe
        .request
        .content
        .text
        .insert("title".into(), "REVISED HARBOR".into());
    let next_hash = hash(&replacement);
    let next =
        prepare_managed_recompose(&migrated, &source, &digest, &replacement, &next_hash).unwrap();
    assert_eq!(next.schema_version, 22);
    verify_managed_scene(&next, &replacement, &next_hash).unwrap();
    assert_ne!(next.authoring.as_ref().unwrap().storage_hash, digest);
    // Changing the instance identity never converts an existing owned scene into a different owner.
    replacement.recipe.request.instance_id = "another-owner".into();
    assert!(
        prepare_managed_recompose(
            &migrated,
            &source,
            &digest,
            &replacement,
            &hash(&replacement)
        )
        .is_err()
    );
    assert!(migrate_managed_scene_to_scene22(&migrated, &source, &digest).is_err());
}
