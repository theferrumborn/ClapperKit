//! Render-level checks for source-verified Scene23 managed-instance migration.

use rve_project::style::{
    RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, attach_managed_instance,
    compile_managed_scene, migrate_managed_instances_to_scene23, prepare_instance_theme,
    recompose_managed_instance, verify_managed_instance,
};
use rve_render::{Backend, Renderer};
use rve_scene::{Content, Scene};
use std::{collections::BTreeMap, path::Path};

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

fn render(scene: &Scene, frame: u64) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // The explicit GPU run uses the same fixture and equality checks as CPU.
    let backend = if std::env::var_os("RVE_INSTANCE23_TEST_GPU").is_some() {
        Backend::Gpu
    } else {
        Backend::Cpu
    };
    Renderer::new_with_backend(scene, &root, backend)
        .unwrap()
        .render(scene, frame)
        .unwrap()
        .rgba
}

#[test]
fn scene23_instance_migration_and_textured_recompose_preserve_pixels() {
    let source = source();
    let digest = hash(&source);
    let mut host = compile_managed_scene(&source, &digest).unwrap();
    host.authoring = None;
    host.authoring_instances.clear();
    host.schema_version = 22;
    host.layers.clear();
    host.compositions.clear();
    host.background = [0.0; 4];
    host.seed ^= 0x7edc_3456;
    let original = attach_managed_instance(&host, &source, &digest).unwrap();
    let instance = source.recipe.request.instance_id.clone();
    let migrated =
        migrate_managed_instances_to_scene23(&original, &[(source.clone(), digest.clone())])
            .unwrap();
    let reopened = rve_scene::parse_scene_bytes(&serde_json::to_vec(&migrated).unwrap()).unwrap();
    verify_managed_instance(&reopened, &instance, &source, &digest).unwrap();

    let mut snapshots = Vec::new();
    for frame in [0, 145, 299] {
        let before = render(&original, frame);
        let after = render(&reopened, frame);
        assert_eq!(before, after, "migration changed frame {frame}");
        snapshots.push(after);
    }
    // Require a visible, animated fixture so identical empty outputs cannot pass.
    assert_ne!(snapshots[0], snapshots[1]);
    assert!(
        snapshots[1]
            .chunks_exact(4)
            .any(|p| p != &snapshots[1][..4])
    );

    let mut textured = reopened.clone();
    let mut native = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-textured/scene.json"
    ))
    .unwrap();
    native.assets[0].path = "examples/native3d-textured/pattern.png".into();
    textured.assets.extend(native.assets);
    textured.layers.extend(native.layers);
    textured.validate().unwrap();
    assert!(matches!(
        textured.layers.last().unwrap().content,
        Content::Scene3dTextured { .. }
    ));
    // Prove the added textured geometry contributes to the actual composite.
    assert_ne!(render(&reopened, 145), render(&textured, 145));

    // Recomposition with identical sources must preserve the complete composite.
    let same = recompose_managed_instance(&textured, &instance, &source, &digest, &source, &digest)
        .unwrap();
    assert_eq!(same.assets, textured.assets);
    assert_eq!(same.layers.last(), textured.layers.last());
    for frame in [0, 145, 299] {
        assert_eq!(render(&textured, frame), render(&same, frame));
    }

    let mut replacement = source.clone();
    replacement
        .recipe
        .request
        .content
        .text
        .insert("title".into(), "SCENE 23 REVISED".into());
    let next_hash = hash(&replacement);
    let revised = recompose_managed_instance(
        &textured,
        &instance,
        &source,
        &digest,
        &replacement,
        &next_hash,
    )
    .unwrap();
    assert_eq!(revised.assets, textured.assets);
    assert_eq!(revised.layers.last(), textured.layers.last());
    verify_managed_instance(&revised, &instance, &replacement, &next_hash).unwrap();
    assert_ne!(render(&textured, 145), render(&revised, 145));
    assert!(
        recompose_managed_instance(
            &textured,
            &instance,
            &source,
            &"0".repeat(64),
            &replacement,
            &next_hash,
        )
        .is_err()
    );
}

#[test]
fn scene23_attach_and_theme_preserve_other_composite_pixels() {
    let first = source();
    let first_hash = hash(&first);
    let mut second = first.clone();
    second.recipe.request.instance_id = "island".into();
    second
        .recipe
        .request
        .content
        .text
        .insert("title".into(), "ISLAND / INK".into());
    let second_hash = hash(&second);
    let mut empty = compile_managed_scene(&first, &first_hash).unwrap();
    empty.authoring = None;
    empty.authoring_instances.clear();
    empty.schema_version = 23;
    empty.layers.clear();
    empty.compositions.clear();
    empty.background = [0.0; 4];
    empty.seed ^= 0x7edc_3456;
    let first_scene = attach_managed_instance(&empty, &first, &first_hash).unwrap();
    let mut textured = first_scene.clone();
    let mut native = rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/native3d-textured/scene.json"
    ))
    .unwrap();
    native.assets[0].path = "examples/native3d-textured/pattern.png".into();
    textured.assets.extend(native.assets);
    textured.layers.extend(native.layers);
    textured.validate().unwrap();
    let original_bytes = serde_json::to_vec(&textured).unwrap();
    let baseline = render(&textured, 145);
    // Confirm the unrelated native textured layer changes the composite.
    assert_ne!(baseline, render(&first_scene, 145));
    let attached = attach_managed_instance(&textured, &second, &second_hash).unwrap();
    assert_eq!(serde_json::to_vec(&textured).unwrap(), original_bytes);
    verify_managed_instance(&attached, "harbor", &first, &first_hash).unwrap();
    verify_managed_instance(&attached, "island", &second, &second_hash).unwrap();
    assert_ne!(
        render(&attached, 145),
        baseline,
        "new instance must be visible"
    );
    let owner = attached
        .authoring_instances
        .iter()
        .find(|i| i.instance_id == "island")
        .unwrap()
        .owner_layer_id
        .clone();
    let without_island = |scene: &Scene| {
        let mut isolated = scene.clone();
        // Drop only the selected root layer/receipt; its unreferenced definitions remain inert.
        isolated.layers.retain(|layer| layer.id != owner);
        isolated
            .authoring_instances
            .retain(|item| item.instance_id != "island");
        isolated.validate().unwrap();
        isolated
    };
    for frame in [0, 145, 299] {
        assert_eq!(
            render(&textured, frame),
            render(&without_island(&attached), frame),
            "attach changed unrelated pixels at {frame}"
        );
    }
    let updates = BTreeMap::from([("accent".to_string(), [0.05, 0.2, 0.9, 1.0])]);
    let theme =
        prepare_instance_theme(&attached, "island", &second, &second_hash, &updates).unwrap();
    verify_managed_instance(&theme.scene, "harbor", &first, &first_hash).unwrap();
    verify_managed_instance(&theme.scene, "island", &theme.source, &theme.storage_hash).unwrap();
    assert_ne!(
        render(&attached, 145),
        render(&theme.scene, 145),
        "theme must visibly change its instance"
    );
    for frame in [0, 145, 299] {
        assert_eq!(
            render(&without_island(&attached), frame),
            render(&without_island(&theme.scene), frame),
            "theme changed unrelated pixels at {frame}"
        );
    }
    assert_eq!(theme.scene.assets, textured.assets);
    assert!(
        prepare_instance_theme(&attached, "island", &second, &"0".repeat(64), &updates).is_err()
    );
    assert!(attach_managed_instance(&textured, &second, &"0".repeat(64)).is_err());
}
