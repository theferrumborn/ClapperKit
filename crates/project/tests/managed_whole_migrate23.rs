//! Source-aware Scene23 migration retains the original whole-scene Compiler1 receipt.
use rve_project::style::{
    RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, compile_managed_scene,
    migrate_managed_scene_to_scene23, prepare_managed_recompose, verify_managed_scene,
};
use rve_render::{Backend, Renderer};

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
fn whole_scene23_migration_retains_identity_receipt_and_exact_roundtrip() {
    let source = source();
    let digest = hash(&source);
    let compiled = compile_managed_scene(&source, &digest).unwrap();
    for version in 17..=22 {
        let mut original = compiled.clone();
        original.schema_version = version;
        let before = serde_json::to_vec(&original).unwrap();
        let migrated = migrate_managed_scene_to_scene23(&original, &source, &digest).unwrap();
        assert_eq!(migrated.schema_version, 23);
        assert_eq!(migrated.authoring, original.authoring);
        // A source-aware transition changes only the explicit scene version.
        let mut expected = original.clone();
        expected.schema_version = 23;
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
fn scene23_recomposition_verifies_identity_and_rejects_tampering() {
    let source = source();
    let digest = hash(&source);
    let original = compile_managed_scene(&source, &digest).unwrap();
    let migrated = migrate_managed_scene_to_scene23(&original, &source, &digest).unwrap();
    assert!(migrate_managed_scene_to_scene23(&original, &source, &"0".repeat(64)).is_err());
    let mut altered = original.clone();
    altered.layers[0].transform.x += 1.0;
    assert!(migrate_managed_scene_to_scene23(&altered, &source, &digest).is_err());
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
    assert_eq!(next.schema_version, 23);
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
    assert!(migrate_managed_scene_to_scene23(&migrated, &source, &digest).is_err());
}

#[test]
fn scene23_migration_preserves_rendered_frames_and_recomposition_changes_text() {
    let source = source();
    let digest = hash(&source);
    let original = compile_managed_scene(&source, &digest).unwrap();
    let migrated = migrate_managed_scene_to_scene23(&original, &source, &digest).unwrap();
    // Render the reopened exact-format Scene23 document, rather than only its in-memory clone.
    let reopened = rve_scene::parse_scene_bytes(&serde_json::to_vec(&migrated).unwrap()).unwrap();
    verify_managed_scene(&reopened, &source, &digest).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut before = Renderer::new_with_backend(&original, &root, Backend::Cpu).unwrap();
    let mut after = Renderer::new_with_backend(&reopened, &root, Backend::Cpu).unwrap();
    let mut rendered = Vec::new();
    for frame in [0, 145, 299] {
        let old = before.render(&original, frame).unwrap();
        let new = after.render(&reopened, frame).unwrap();
        assert_eq!(old.rgba.len(), 640 * 360 * 4);
        assert_eq!(new.rgba, old.rgba, "migration changed frame {frame}");
        rendered.push(new.rgba);
    }
    // A real animated, nonuniform image must be exercised by the equality check.
    assert_ne!(rendered[0], rendered[1]);
    assert!(
        rendered[1]
            .chunks_exact(4)
            .any(|pixel| pixel != &rendered[1][..4])
    );

    let mut replacement = source.clone();
    replacement
        .recipe
        .request
        .content
        .text
        .insert("title".into(), "REVISED HARBOR".into());
    let replacement_hash = hash(&replacement);
    let recomposed =
        prepare_managed_recompose(&reopened, &source, &digest, &replacement, &replacement_hash)
            .unwrap();
    verify_managed_scene(&recomposed, &replacement, &replacement_hash).unwrap();
    let mut revised = Renderer::new_with_backend(&recomposed, &root, Backend::Cpu).unwrap();
    assert_ne!(revised.render(&recomposed, 145).unwrap().rgba, rendered[1]);
    // A source change cannot pass ownership verification with its old storage hash.
    assert!(verify_managed_scene(&reopened, &replacement, &digest).is_err());
}
