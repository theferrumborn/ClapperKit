//! Source-aware Scene22 migration keeps ownership and unrelated host data intact.
use rve_project::style::{
    RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, attach_managed_instance,
    compile_managed_scene, migrate_managed_instances_to_scene19,
    migrate_managed_instances_to_scene22, verify_managed_instance,
};
use rve_scene::{Scene, parse_scene_bytes};
use serde_json::json;

fn source(id: &str) -> RecipeSourceEnvelope {
    let definition: RecipeDefinition =
        serde_json::from_slice(include_bytes!("../../../presets/recipes/held-ink-v1.json"))
            .unwrap();
    let mut request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/held-ink-recipes/harbor.request.json"
    ))
    .unwrap();
    request.instance_id = id.into();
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

fn host(source: &RecipeSourceEnvelope, version: u32) -> Scene {
    let mut scene = compile_managed_scene(source, &hash(source)).unwrap();
    scene.schema_version = version;
    scene.authoring = None;
    scene.authoring_instances.clear();
    scene.compositions.clear();
    // This unrelated manual layer must survive every migration without normalization.
    scene.layers = vec![serde_json::from_value(json!({
        "id":"manual", "content":{"type":"circle","radius":8},
        "color":[0.2,0.5,0.8,1], "transform":{"x":1.25,"y":2.5,"scale_x":1,"scale_y":1,"rotation_degrees":0}
    })).unwrap()];
    scene.validate().unwrap();
    scene
}

fn persisted(scene: &Scene) -> Scene {
    let bytes = serde_json::to_vec(scene).unwrap();
    let reread = parse_scene_bytes(&bytes).unwrap();
    assert_eq!(bytes, serde_json::to_vec(&reread).unwrap());
    reread
}

#[test]
fn scene18_through_21_migrate_with_verified_ownership_and_preserved_manual_content() {
    let source = source("overlay");
    let digest = hash(&source);
    let sources = [(source.clone(), digest.clone())];
    for version in 18..=21 {
        let attached = attach_managed_instance(&host(&source, version), &source, &digest).unwrap();
        let before = serde_json::to_vec(&attached).unwrap();
        let baseline = if version == 18 {
            // Scene18 deliberately uses the established namespaced-font transition first.
            migrate_managed_instances_to_scene19(&attached, &sources).unwrap()
        } else {
            attached.clone()
        };
        let migrated =
            persisted(&migrate_managed_instances_to_scene22(&attached, &sources).unwrap());
        let mut expected = baseline;
        expected.schema_version = 22;
        assert_eq!(migrated, expected);
        assert_eq!(serde_json::to_vec(&attached).unwrap(), before);
        verify_managed_instance(&migrated, "overlay", &source, &digest).unwrap();
        // Generic migration still cannot bypass the source-aware ownership requirement.
        assert!(rve_scene::migrate_to_v22(&attached).is_err());
    }
}

#[test]
fn missing_duplicate_wrong_and_tampered_sources_fail_without_mutating_input() {
    let a = source("first");
    let b = source("second");
    let ah = hash(&a);
    let bh = hash(&b);
    let one = attach_managed_instance(&host(&a, 21), &a, &ah).unwrap();
    let both = attach_managed_instance(&one, &b, &bh).unwrap();
    let before = serde_json::to_vec(&both).unwrap();
    let mut altered_source = a.clone();
    altered_source
        .recipe
        .request
        .content
        .text
        .insert("title".into(), "Changed source".into());
    for sources in [
        vec![(a.clone(), ah.clone())],
        vec![(a.clone(), ah.clone()), (a.clone(), ah.clone())],
        vec![(a.clone(), "0".repeat(64)), (b.clone(), bh.clone())],
        // Keeping the old claimed hash cannot authorize different source bytes.
        vec![(altered_source, ah.clone()), (b.clone(), bh.clone())],
    ] {
        assert!(migrate_managed_instances_to_scene22(&both, &sources).is_err());
        assert_eq!(serde_json::to_vec(&both).unwrap(), before);
    }
    let mut tampered = both.clone();
    let owner = tampered.authoring_instances[0].owner_layer_id.clone();
    tampered
        .layers
        .iter_mut()
        .find(|layer| layer.id == owner)
        .unwrap()
        .transform
        .x += 1.0;
    assert!(migrate_managed_instances_to_scene22(&tampered, &[(a, ah), (b, bh)]).is_err());
    assert_eq!(serde_json::to_vec(&both).unwrap(), before);
    assert!(migrate_managed_instances_to_scene22(&host(&source("empty"), 21), &[]).is_err());
}
